//! Recursive compound layout orchestration and multi-strategy portfolio engine.

mod branches;
pub mod compact;
pub mod grid;
pub mod layered;
mod layered_classic;
pub mod layering;
pub mod nudge;
pub mod routing;
pub mod scorer;
pub mod sizing;
pub mod stress;
pub mod tree;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::LayoutError;
use crate::ir::{
    ContainerSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, NodeSpec,
    PinnedPosition, Point, PortSide, Rect, VisualStyle,
};
use crate::layout::layered::{PlaceEdge, PlaceItem};

/// Placement strategy executed by [`PortfolioEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrategyKind {
    /// Race all five strategies and pick the highest multi-objective score.
    #[default]
    Auto,
    /// Compound Sugiyama layered orthogonal strategy.
    Layered,
    /// Symmetric orthogonal Reingold-Tilford tree and balanced hub-star strategy.
    OrthoTree,
    /// Aspect-ratio-aware grid packing strategy.
    GridPack,
    /// Stress majorization with VPSC overlap removal and track snapping.
    ConstrainedStress,
    /// HOLA/ARCOL tree-peeling + stress core + cardinal subtree reattachment.
    HolaArcol,
}

/// Directions available for the final routed edges.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoutingStyle {
    /// Horizontal and vertical runs.
    #[default]
    Orthogonal,
    /// Also permit unobstructed 45-degree runs.
    Octolinear,
}

/// Configuration parameters controlling [`PortfolioEngine`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent, serialized layout switch the portfolio races"
)]
pub struct LayoutConfig {
    /// Shorten unobstructed orthogonal corners with 45-degree tracks after selection.
    #[serde(default)]
    pub routing_style: RoutingStyle,
    /// Selected placement strategy or [`StrategyKind::Auto`] portfolio racing.
    pub strategy: StrategyKind,
    /// Optional target `width / height` aspect ratio.
    pub target_aspect_ratio: Option<f64>,
    /// Minimum spacing between sibling nodes in the same layer/row.
    pub node_spacing: f64,
    /// Minimum spacing between adjacent layers in layered mode.
    pub layer_spacing: f64,
    /// Inner padding inside containers.
    pub container_padding: f64,
    /// Height reserved for container header titles.
    pub container_header_height: f64,
    /// Extra height reserved along a container's bottom edge, below its padding, for views
    /// that draw titles there and hang labels below their blocks.
    #[serde(default)]
    pub container_footer_height: f64,
    /// Spacing multipliers raced by [`PortfolioEngine`] in auto mode (`1.0` = the spacing values
    /// above). Tighter scales produce denser layouts; the ranker keeps one only when routing stays
    /// clean. Use `vec![1.0]` to disable the race.
    #[serde(default = "default_spacing_scales")]
    pub spacing_scales: Vec<f64>,
    /// Slide sibling blocks together after placement (see [`compact::pack_blocks`]). Raced as a
    /// variant by [`PortfolioEngine`]; the ranker keeps it only when routing stays clean.
    #[serde(default)]
    pub pack_blocks: bool,
    /// Channel growth factor for [`compact::pack_blocks`]; larger keeps more room for the edges
    /// between neighbours. The portfolio races several values.
    #[serde(default = "default_pack_channel")]
    pub pack_channel: f64,
    /// Layer the `Layered` strategy with network simplex (minimum total edge span) instead of
    /// longest-path plus a tightening heuristic. Raced as a variant by [`PortfolioEngine`].
    #[serde(default)]
    pub simplex_layering: bool,
    /// Place the `Layered` strategy with the classic Brandes-Kopf compaction (see
    /// `layered_classic`) instead of the audited one. Raced as a variant by [`PortfolioEngine`],
    /// which keeps whichever placement scores better.
    #[serde(default)]
    pub classic_placement: bool,
    /// Whether the portfolio also races block-packed and network-simplex-layered variants of every spacing scale.
    #[serde(default = "default_true")]
    pub race_structure_variants: bool,
}

const fn default_pack_channel() -> f64 {
    4.0
}

const fn default_true() -> bool {
    true
}

/// Channel factors raced for block packing (tight to roomy).
const PACK_CHANNELS: [f64; 3] = [3.0, 4.0, 6.0];

fn default_spacing_scales() -> Vec<f64> {
    vec![1.0, 0.8, 0.64]
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            routing_style: RoutingStyle::Orthogonal,
            strategy: StrategyKind::Auto,
            target_aspect_ratio: Some(1.35),
            node_spacing: 44.0,
            layer_spacing: 64.0,
            container_padding: 28.0,
            container_header_height: 36.0,
            container_footer_height: 0.0,
            spacing_scales: default_spacing_scales(),
            pack_blocks: false,
            pack_channel: default_pack_channel(),
            simplex_layering: false,
            classic_placement: false,
            race_structure_variants: true,
        }
    }
}

impl LayoutConfig {
    /// Copy of this config with node/layer spacing scaled by `scale` (container padding shrinks
    /// more gently so titles and borders stay legible).
    #[must_use]
    pub fn with_spacing_scale(&self, scale: f64) -> Self {
        Self {
            node_spacing: self.node_spacing * scale,
            layer_spacing: self.layer_spacing * scale,
            container_padding: self.container_padding * scale.max(0.8),
            ..self.clone()
        }
    }

    /// Configs to race: one per spacing scale, the unmodified `1.0` baseline first.
    fn race_variants(&self) -> Vec<(bool, Self)> {
        let mut scales = if self.spacing_scales.is_empty() {
            vec![1.0]
        } else {
            self.spacing_scales.clone()
        };
        if !scales.iter().any(|s| (*s - 1.0).abs() < 1e-9) {
            scales.insert(0, 1.0);
        }
        let mut out: Vec<(bool, Self)> = Vec::with_capacity(scales.len() * 4);
        for scale in scales {
            let is_unit = (scale - 1.0).abs() < 1e-9;
            let base = self.with_spacing_scale(scale);
            let packs: Vec<(bool, f64)> =
                if self.race_structure_variants && !self.pack_blocks && is_unit {
                    std::iter::once((false, self.pack_channel))
                        .chain(PACK_CHANNELS.iter().map(|&c| (true, c)))
                        .collect()
                } else {
                    vec![(self.pack_blocks, self.pack_channel)]
                };
            let simplexes: &[bool] = if self.race_structure_variants && !self.simplex_layering {
                &[false, true]
            } else {
                &[self.simplex_layering]
            };
            for &(pack_blocks, pack_channel) in &packs {
                for &simplex_layering in simplexes {
                    let is_base = is_unit
                        && pack_blocks == self.pack_blocks
                        && simplex_layering == self.simplex_layering
                        && (pack_blocks
                            || packs
                                .first()
                                .is_some_and(|p| *p == (pack_blocks, pack_channel)));
                    out.push((
                        is_base,
                        Self {
                            pack_blocks,
                            pack_channel,
                            simplex_layering,
                            ..base.clone()
                        },
                    ));
                }
            }
        }
        if self.race_structure_variants && !self.classic_placement {
            let classic: Vec<(bool, Self)> = out
                .iter()
                .map(|(is_base, variant)| {
                    (
                        *is_base,
                        Self {
                            classic_placement: true,
                            ..variant.clone()
                        },
                    )
                })
                .collect();
            out.extend(classic);
        }
        out.sort_by_key(|(is_baseline, _)| !*is_baseline);
        out
    }
}

/// Positioned node or container in global layout coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeLayout {
    /// Hierarchical node/container identifier.
    pub id: String,
    /// Parent container ID if nested.
    pub parent_id: Option<String>,
    /// True if this item represents a grouping container.
    pub is_container: bool,
    /// Display label.
    pub label: String,
    /// Geometry shape (`Rectangle` for containers).
    pub shape: crate::ir::NodeShape,
    /// Final bounding box in global coordinates.
    pub bbox: Rect,
    /// Structured lines (SQL columns / class members).
    pub detail_lines: Vec<String>,
    /// Resolved visual styling hints.
    pub style: VisualStyle,
}

/// Positioned border port attached to an owner node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortLayout {
    /// Owner node ID.
    pub node_id: String,
    /// Port ID relative to owner.
    pub port_id: String,
    /// Border side on which the port sits.
    pub side: PortSide,
    /// Exact border coordinate in global space.
    pub position: Point,
}

/// Routed orthogonal edge geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeLayout {
    /// Unique edge ID.
    pub id: String,
    /// Source endpoint.
    pub source: EndpointRef,
    /// Target endpoint.
    pub target: EndpointRef,
    /// Optional edge label.
    pub label: Option<String>,
    /// Suggested midpoint coordinate for edge label placement.
    pub label_pos: Option<Point>,
    /// True when directed.
    pub directed: bool,
    /// True when arrows appear on both ends.
    pub bidirectional: bool,
    /// Orthogonal polyline vertices (`src -> ... -> dst`).
    pub polyline: Vec<Point>,
    /// Edge visual style hints.
    pub style: EdgeVisualStyle,
}

/// Complete laid-out diagram geometry ready for SVG rendering or scoring.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutResult {
    /// Strategy that won the portfolio selection (or explicit strategy requested).
    pub winning_strategy: StrategyKind,
    /// Total outer canvas bounding box (`x = 0, y = 0`).
    pub canvas: Rect,
    /// Placed containers and leaf nodes.
    pub nodes: Vec<NodeLayout>,
    /// Placed node border ports.
    pub ports: Vec<PortLayout>,
    /// Routed orthogonal edges.
    pub edges: Vec<EdgeLayout>,
    /// Multi-objective score computed by [`scorer::score_routed_candidate`].
    pub portfolio_score: f64,
}

/// Core layout engine trait.
pub trait LayoutEngine {
    /// Compute deterministic compound geometry and orthogonal edge routes for `doc`.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::InvalidGraph`] or [`LayoutError::LayoutFailed`] on invalid input.
    fn layout(
        &self,
        doc: &GraphDocument,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError>;
}

/// Pure-Rust Mixture-of-Experts portfolio layout engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct PortfolioEngine;

impl LayoutEngine for PortfolioEngine {
    fn layout(
        &self,
        doc: &GraphDocument,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        let mut winner = Self::orthogonal_candidates(doc, config, |_, _, _| {})?;
        if config.routing_style == RoutingStyle::Octolinear {
            routing::metro::shorten(&mut winner);
        }
        Ok(winner)
    }
}

impl PortfolioEngine {
    /// Run the normal portfolio and observe each routed candidate before selection.
    ///
    /// # Errors
    /// Returns a layout error if the portfolio cannot produce a drawing.
    pub fn layout_with_candidates(
        &self,
        doc: &GraphDocument,
        config: &LayoutConfig,
        mut observe: impl FnMut(&LayoutConfig, f64, &LayoutResult),
    ) -> Result<LayoutResult, LayoutError> {
        if config.routing_style == RoutingStyle::Orthogonal {
            return Self::orthogonal_candidates(doc, config, observe);
        }
        let mut winner = Self::orthogonal_candidates(doc, config, |variant, rank, result| {
            let mut metro = result.clone();
            routing::metro::shorten(&mut metro);
            observe(variant, rank, &metro);
        })?;
        routing::metro::shorten(&mut winner);
        Ok(winner)
    }

    fn orthogonal_candidates(
        doc: &GraphDocument,
        config: &LayoutConfig,
        mut observe: impl FnMut(&LayoutConfig, f64, &LayoutResult),
    ) -> Result<LayoutResult, LayoutError> {
        let leaf_count = doc.leaf_node_count();
        let node_specs = collect_node_spec_map(doc);

        if config.strategy != StrategyKind::Auto {
            let (rank, result) = execute_single_strategy(doc, &node_specs, config.strategy, config);
            observe(config, rank, &result);
            return Ok(result);
        }

        let candidates = [
            StrategyKind::Layered,
            StrategyKind::OrthoTree,
            StrategyKind::GridPack,
            StrategyKind::ConstrainedStress,
            StrategyKind::HolaArcol,
        ];

        if leaf_count <= 40 {
            let mut winning_config = config.clone();
            let mut best: Option<(f64, LayoutResult)> = None;
            let mut baseline_defects: Option<[usize; 4]> = None;
            for (is_baseline, variant) in config.race_variants() {
                if !is_baseline && baseline_defects.is_none() {
                    baseline_defects = best
                        .as_ref()
                        .map(|(_, l)| scorer::defect_vector(&l.nodes, &l.edges));
                }
                for strat in candidates {
                    if variant.classic_placement && strat != StrategyKind::Layered {
                        continue;
                    }
                    let cand = execute_single_strategy(doc, &node_specs, strat, &variant);
                    observe(&variant, cand.0, &cand.1);
                    let accepted = if is_baseline {
                        beats_incumbent(&cand, best.as_ref(), false)
                    } else {
                        beats_incumbent_against_baseline(&cand, best.as_ref(), baseline_defects)
                    };
                    if accepted {
                        winning_config.clone_from(&variant);
                        best = Some(cand);
                    }
                }
            }
            return best
                .map(|winner| {
                    let base =
                        repair_detours(doc, &node_specs, &winning_config, winner, &mut observe);
                    let raced = race_branch_rows(
                        doc,
                        &node_specs,
                        config,
                        &winning_config,
                        base,
                        &mut observe,
                    );
                    relieve_labels(doc, &node_specs, config, raced, &mut observe)
                })
                .ok_or_else(|| LayoutError::LayoutFailed {
                    message: "portfolio failed to produce any candidate".to_owned(),
                });
        }

        // Fast pruning for large graphs (> 40 leaves): route top-2 plus Layered (or top-3) by unclamped score.
        let mut ranked: Vec<(f64, StrategyKind, Vec<NodeLayout>)> =
            Vec::with_capacity(candidates.len());
        for strat in candidates {
            let placed = place_document(
                doc,
                &node_specs,
                strat,
                config,
                &compact::GapOverrides::default(),
            );
            let p_score = scorer::score_placement_only(
                &placed,
                doc,
                doc.direction,
                config.target_aspect_ratio,
            );
            ranked.push((p_score, strat, placed));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut selected: Vec<(StrategyKind, Vec<NodeLayout>)> = Vec::with_capacity(3);
        let mut deferred: Vec<(StrategyKind, Vec<NodeLayout>)> = Vec::with_capacity(3);
        let mut has_layered = false;
        for (idx, (_, strat, nodes)) in ranked.into_iter().enumerate() {
            if idx < 2 {
                if strat == StrategyKind::Layered {
                    has_layered = true;
                }
                selected.push((strat, nodes));
            } else {
                deferred.push((strat, nodes));
            }
        }
        if has_layered {
            if let Some(third) = deferred.into_iter().next() {
                selected.push(third);
            }
        } else if let Some(pos) = deferred
            .iter()
            .position(|(s, _)| *s == StrategyKind::Layered)
        {
            selected.push(deferred.swap_remove(pos));
        } else if let Some(third) = deferred.into_iter().next() {
            selected.push(third);
        }

        let mut best: Option<(f64, LayoutResult)> = None;
        // Settle the unraced winner across all selected strategies first, so every variant is
        // gated against it rather than against a weaker strategy's baseline that a later
        // baseline would have replaced.
        let mut strategies = Vec::with_capacity(selected.len());
        for (strat, nodes) in selected {
            let cand = finish_routing_result(doc, &node_specs, strat, nodes, config);
            observe(config, cand.0, &cand.1);
            let replace = best.as_ref().is_none_or(|(best_r, _)| cand.0 > *best_r);
            if replace {
                best = Some(cand);
            }
            strategies.push(strat);
        }
        let baseline_defects = best
            .as_ref()
            .map(|(_, layout)| scorer::defect_vector(&layout.nodes, &layout.edges));
        for strat in strategies {
            for (_, variant) in config.race_variants().into_iter().filter(|(base, v)| {
                (!*base || v.classic_placement)
                    && (!v.classic_placement || strat == StrategyKind::Layered)
            }) {
                let cand = execute_single_strategy(doc, &node_specs, strat, &variant);
                observe(&variant, cand.0, &cand.1);
                if beats_incumbent_against_baseline(&cand, best.as_ref(), baseline_defects) {
                    best = Some(cand);
                }
            }
        }
        best.map(|(_, r)| r)
            .ok_or_else(|| LayoutError::LayoutFailed {
                message: "portfolio failed to produce any candidate".to_owned(),
            })
    }
}

/// How much rank (of 100) a roomier drawing may lose against the winner to clear label collisions.
const LABEL_RELIEF_MAX_LOSS: f64 = 12.0;

/// Spacing scales tried, roomiest last, when edge labels collide with what is around them.
const LABEL_RELIEF_SCALES: [f64; 4] = [1.25, 1.6, 2.0, 2.6];

/// Give edge labels room. Spacing is only ever raced tighter, so a long caption on a short edge
/// can land on a neighbouring node. When the winner has label collisions, redraw it with the
/// strategy that won at roomier spacing and keep the first drawing without any, as long as it
/// has no worse defects of the other kinds and ranks at most [`LABEL_RELIEF_MAX_LOSS`] lower
/// (looser is rarely worth a muddled drawing). If none is clean, the one with the fewest wins.
/// Only small diagrams are relieved: the large ones are scored too coarsely to tell.
fn relieve_labels(
    doc: &GraphDocument,
    specs: &BTreeMap<String, &NodeSpec>,
    config: &LayoutConfig,
    winner: LayoutResult,
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> LayoutResult {
    let defects = |result: &LayoutResult| scorer::defect_vector(&result.nodes, &result.edges);
    let original = defects(&winner);
    if original[3] == 0 || config.strategy != StrategyKind::Auto || doc.pinned_node_count() > 0 {
        return winner;
    }
    let mut best: Option<(usize, LayoutResult)> = None;
    let mut best_hits = original[3];
    let placements: &[bool] = if winner.winning_strategy == StrategyKind::Layered
        && config.race_structure_variants
        && !config.classic_placement
    {
        &[false, true]
    } else {
        &[config.classic_placement]
    };
    for (scale, &classic_placement) in LABEL_RELIEF_SCALES
        .into_iter()
        .flat_map(|scale| placements.iter().map(move |c| (scale, c)))
    {
        let variant = LayoutConfig {
            classic_placement,
            ..config.with_spacing_scale(scale)
        };
        let cand = execute_single_strategy(doc, specs, winner.winning_strategy, &variant);
        observe(&variant, cand.0, &cand.1);
        let found = defects(&cand.1);
        let no_worse =
            found[0] <= original[0] && found[1] <= original[1] && found[2] <= original[2];
        let ranked = cand.0 >= winner.portfolio_score - LABEL_RELIEF_MAX_LOSS;
        if no_worse && ranked && found[3] < best_hits {
            best_hits = found[3];
            best = Some((found[3], cand.1));
            if best_hits == 0 {
                break;
            }
        }
    }
    best.map_or(winner, |(_, result)| result)
}

/// Whether a race candidate satisfies the portfolio defect gate relative to the unraced baseline.
fn passes_race_gate(cand_defects: [usize; 4], baseline_defects: [usize; 4]) -> bool {
    if cand_defects[0] != 0 || cand_defects[1] != 0 || cand_defects[2] > baseline_defects[2] {
        return false;
    }
    // Eliminating severe defects present in the unraced baseline (leaf overlaps or edges
    // cutting nodes) takes precedence over a soft estimated label-collision difference;
    // otherwise require no worse label collisions than the unraced baseline.
    baseline_defects[0] > 0 || baseline_defects[1] > 0 || cand_defects[3] <= baseline_defects[3]
}

/// Whether `cand` should replace `best` during portfolio variant racing when checked against
/// the unraced `baseline_defects`.
fn beats_incumbent_against_baseline(
    cand: &(f64, LayoutResult),
    best: Option<&(f64, LayoutResult)>,
    baseline_defects: Option<[usize; 4]>,
) -> bool {
    let Some((best_rank, _)) = best else {
        return true;
    };
    if cand.0 <= *best_rank {
        return false;
    }
    baseline_defects.is_none_or(|base_def| {
        passes_race_gate(
            scorer::defect_vector(&cand.1.nodes, &cand.1.edges),
            base_def,
        )
    })
}

/// Whether `cand` should replace `best`: it must rank higher, and a `gated` variant (tighter
/// spacing) must also have no severe defects and be no worse than the incumbent
/// in the softer kinds.
fn beats_incumbent(
    cand: &(f64, LayoutResult),
    best: Option<&(f64, LayoutResult)>,
    gated: bool,
) -> bool {
    let Some((best_rank, best_layout)) = best else {
        return true;
    };
    if cand.0 <= *best_rank {
        return false;
    }
    if !gated {
        return true;
    }
    let cand_defects = scorer::defect_vector(&cand.1.nodes, &cand.1.edges);
    let best_defects = scorer::defect_vector(&best_layout.nodes, &best_layout.edges);
    // Severe defects (leaf overlaps, edges through nodes) must be absent outright; softer ones
    // (collinear pairs, label collisions) must not exceed the incumbent's.
    cand_defects[0] == 0
        && cand_defects[1] == 0
        && cand_defects[2] <= best_defects[2]
        && cand_defects[3] <= best_defects[3]
}

fn execute_single_strategy(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
) -> (f64, LayoutResult) {
    const REPAIR_PASSES: usize = 2;
    let mut gaps = compact::GapOverrides::default();
    let route = |gaps: &compact::GapOverrides, fallback: bool| {
        let nodes = place_document(doc, node_specs, strategy, config, gaps);
        finish_routing(doc, node_specs, strategy, nodes, config, fallback)
    };
    if !config.pack_blocks {
        return route(&gaps, true);
    }

    // The repair passes widen the gaps that edges cut through, so they search on the standard
    // routes: the hardened fallback would hide exactly the hits they need to see. Only the
    // packing they settle on is routed with the fallback.
    let original = route(&gaps, false);
    let mut settled = compact::GapOverrides::default();
    let mut current: Option<(f64, LayoutResult)> = None;
    for _ in 0..REPAIR_PASSES {
        let cur = current.as_ref().map_or(&original.1, |c| &c.1);
        let reserved = gaps.reserve_tracks(cur);
        if !gaps.widen_for_hits(cur, config.layer_spacing) && !reserved {
            break;
        }
        let retry = route(&gaps, false);
        if beats_incumbent(&retry, Some(&original), true) {
            settled = gaps;
            break;
        }
        current = Some(retry);
    }
    route(&settled, true)
}

/// Extra Manhattan distance from reversals along either axis.
fn route_distances(edge: &EdgeLayout) -> (f64, f64) {
    let length = edge
        .polyline
        .windows(2)
        .filter_map(|s| s.first().zip(s.last()))
        .map(|(a, b)| a.manhattan(*b))
        .sum::<f64>();
    let span = edge
        .polyline
        .first()
        .zip(edge.polyline.last())
        .map_or(0.0, |(a, b)| a.manhattan(*b));
    (
        length,
        if edge.directed && !edge.bidirectional {
            length - span
        } else {
            0.0
        },
    )
}

fn total_distances(layout: &LayoutResult) -> (f64, f64) {
    layout
        .edges
        .iter()
        .map(route_distances)
        .fold((0.0, 0.0), |(length, detour), (l, d)| {
            (length + l, detour + d)
        })
}

// A single bounded post-selection trial family for small diagrams. Keep container
// geometry fixed and move only unconstrained leaves inside their existing scope.
fn repair_detours(
    doc: &GraphDocument,
    specs: &BTreeMap<String, &NodeSpec>,
    config: &LayoutConfig,
    original: (f64, LayoutResult),
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> LayoutResult {
    fn has_grid(container: &ContainerSpec) -> bool {
        container.grid.is_some() || container.containers.iter().any(has_grid)
    }
    if doc.containers.iter().any(has_grid) || doc.pinned_node_count() > 0 {
        return original.1;
    }
    let base = &original.1;
    let mut edges: Vec<_> = base
        .edges
        .iter()
        .map(|e| (route_distances(e).1, e))
        .filter(|(detour, _)| *detour >= routing::MIN_ARROW_RUN)
        .collect();
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut best = None;
    let mut distances = total_distances(base);
    for (_, edge) in edges.into_iter().take(3) {
        for (moving, fixed) in [(&edge.source, &edge.target), (&edge.target, &edge.source)] {
            let Some(spec) = specs.get(&moving.node_id) else {
                continue;
            };
            if spec.pinned.is_some() || spec.near.is_some() || moving.node_id == fixed.node_id {
                continue;
            }
            let Some((index, node)) = base
                .nodes
                .iter()
                .enumerate()
                .find(|(_, n)| n.id == moving.node_id)
            else {
                continue;
            };
            let Some(peer) = base.nodes.iter().find(|n| n.id == fixed.node_id) else {
                continue;
            };
            let bounds = node
                .parent_id
                .as_ref()
                .and_then(|id| base.nodes.iter().find(|n| n.id == *id))
                .map(|n| n.bbox);
            for (horizontal, fraction) in [(true, 1.0), (false, 1.0), (true, 0.5), (false, 0.5)] {
                let mut rect = node.bbox;
                if horizontal {
                    rect.x += fraction * (peer.bbox.center().x - rect.center().x);
                } else {
                    rect.y += fraction * (peer.bbox.center().y - rect.center().y);
                }
                if rect == node.bbox
                    || bounds.is_some_and(|b| {
                        rect.x < b.x + config.container_padding
                            || rect.right() > b.right() - config.container_padding
                            || rect.y < b.y + config.container_header_height
                            || rect.bottom() > b.bottom() - config.container_padding
                    })
                    || base.nodes.iter().any(|n| {
                        n.id != node.id
                            && n.parent_id == node.parent_id
                            && rect.overlaps_with_margin(n.bbox, config.pack_channel)
                    })
                {
                    continue;
                }
                let mut nodes = base.nodes.clone();
                let Some(n) = nodes.get_mut(index) else {
                    continue;
                };
                n.bbox = rect;
                let trial = finish_routing_result(doc, specs, base.winning_strategy, nodes, config);
                observe(config, trial.0, &trial.1);
                let cost = total_distances(&trial.1);
                if cost.0 < distances.0
                    && cost.1 < distances.1
                    && scorer::crossings(&trial.1.edges) <= scorer::crossings(&base.edges)
                    && beats_incumbent(&trial, Some(best.as_ref().unwrap_or(&original)), true)
                {
                    distances = cost;
                    best = Some(trial);
                }
            }
        }
    }
    best.unwrap_or(original).1
}

fn race_branch_rows(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    config: &LayoutConfig,
    winning_config: &LayoutConfig,
    base: LayoutResult,
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> LayoutResult {
    if !config.race_structure_variants || doc.containers.is_empty() || doc.pinned_node_count() != 0
    {
        return base;
    }
    let rank = scorer::rank_routed_candidate(
        &base.nodes,
        &base.edges,
        doc.direction,
        winning_config.target_aspect_ratio,
    );
    let strategy = base.winning_strategy;
    let mut incumbent = (rank, base);
    // Compare the existing outer arrangement with a layered layout of
    // the frames. Both use the same local branch geometry.
    for scale in std::iter::once(1.0).chain(
        config
            .spacing_scales
            .iter()
            .copied()
            .filter(|s| (*s - 1.0).abs() >= 1e-9),
    ) {
        let variant = LayoutConfig {
            pack_blocks: winning_config.pack_blocks,
            simplex_layering: winning_config.simplex_layering,
            pack_channel: winning_config.pack_channel,
            classic_placement: winning_config.classic_placement,
            ..config.with_spacing_scale(scale)
        };
        for clear_header in [false, true] {
            let Some(trial_doc) =
                branches::trial_document(doc, &incumbent.1, &variant, clear_header)
            else {
                continue;
            };
            for strat in [
                Some(strategy),
                (strategy != StrategyKind::Layered).then_some(StrategyKind::Layered),
            ]
            .into_iter()
            .flatten()
            {
                let trial = execute_single_strategy(&trial_doc, node_specs, strat, &variant);
                observe(&variant, trial.0, &trial.1);
                if beats_incumbent(&trial, Some(&incumbent), true) {
                    incumbent = trial;
                }
            }
        }
    }
    incumbent.1
}

/// Route every edge, preferring [`routing::RoutingMode::Standard`]. The hardened router removes
/// edges that cut through nodes, but on layouts that were already clean it only makes the drawing
/// longer and more tangled, so it is used only when it cuts fewer nodes than the standard routes.
fn route_with_fallback(
    nodes: &[NodeLayout],
    ports: &[PortLayout],
    edge_specs: &[crate::ir::EdgeSpec],
    fallback: bool,
) -> (Vec<EdgeLayout>, bool) {
    let route = |mode| {
        routing::with_routing_mode(mode, || {
            let mut edges = routing::route_edges(nodes, ports, edge_specs);
            routing::enforce_min_arrow_runs(&mut edges, nodes, routing::MIN_ARROW_RUN);
            routing::clear_header_lanes(&mut edges, nodes);
            edges
        })
    };
    let standard = route(routing::RoutingMode::Standard);
    let standard_hits = scorer::defect_vector(nodes, &standard)[1];
    if standard_hits == 0 || !fallback {
        return (standard, false);
    }
    let hardened = route(routing::RoutingMode::Hardened);
    if scorer::defect_vector(nodes, &hardened)[1] < standard_hits {
        (hardened, true)
    } else {
        (standard, false)
    }
}

/// Rank handicap for drawings made with the Phase 7C machinery (hardened routing, audited
/// Brandes-Kopf placement). The ranker and the analyzer disagree by about a point on close
/// calls; without the handicap those calls drifted to the new drawings and lost score on 0036,
/// 0041 and 0044.
const NOVEL_DRAWING_MARGIN: f64 = 1.0;

fn finish_routing_result(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    nodes: Vec<NodeLayout>,
    config: &LayoutConfig,
) -> (f64, LayoutResult) {
    finish_routing(doc, node_specs, strategy, nodes, config, true)
}

/// Route `nodes` and rank the drawing; `fallback` allows [`route_with_fallback`]'s hardened
/// router, otherwise only the standard routes are drawn.
fn finish_routing(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    mut nodes: Vec<NodeLayout>,
    config: &LayoutConfig,
    fallback: bool,
) -> (f64, LayoutResult) {
    shift_into_outer_margin(&mut nodes, 24.0);
    let mut ports = routing::place_ports(node_specs, &nodes);
    let (mut edges, hardened) = route_with_fallback(&nodes, &ports, &doc.edges, fallback);

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for n in &nodes {
        min_x = min_x.min(n.bbox.x);
        min_y = min_y.min(n.bbox.y);
        max_x = max_x.max(n.bbox.right());
        max_y = max_y.max(n.bbox.bottom());
    }
    for e in &edges {
        for pt in &e.polyline {
            min_x = min_x.min(pt.x);
            min_y = min_y.min(pt.y);
            max_x = max_x.max(pt.x);
            max_y = max_y.max(pt.y);
        }
        if let (Some(lp), Some(lbl)) = (e.label_pos, e.label.as_deref()) {
            let (lw, lh) = sizing::estimate_text_box(lbl, 11.5);
            min_x = min_x.min(lp.x - lw * 0.5 - 6.0);
            min_y = min_y.min(lp.y - lh * 0.5 - 6.0);
            max_x = max_x.max(lp.x + lw * 0.5 + 6.0);
            max_y = max_y.max(lp.y + lh * 0.5 + 6.0);
        }
    }

    let canvas = if min_x.is_finite() {
        let pad = 24.0;
        let shift_x = if min_x < pad { pad - min_x } else { 0.0 };
        let shift_y = if min_y < pad { pad - min_y } else { 0.0 };
        if shift_x > 0.0 || shift_y > 0.0 {
            for n in &mut nodes {
                n.bbox.x += shift_x;
                n.bbox.y += shift_y;
            }
            for p in &mut ports {
                p.position.x += shift_x;
                p.position.y += shift_y;
            }
            for e in &mut edges {
                for pt in &mut e.polyline {
                    pt.x += shift_x;
                    pt.y += shift_y;
                }
                if let Some(lp) = &mut e.label_pos {
                    lp.x += shift_x;
                    lp.y += shift_y;
                }
            }
        }
        let width = (max_x + shift_x + pad).max(160.0);
        let height = (max_y + shift_y + pad).max(120.0);
        Rect::new(0.0, 0.0, width, height)
    } else {
        Rect::new(0.0, 0.0, 320.0, 200.0)
    };

    let rank =
        scorer::rank_routed_candidate(&nodes, &edges, doc.direction, config.target_aspect_ratio);
    let portfolio_score = rank.clamp(0.0, 100.0);
    // Rank drawings that needed the hardened router or the audited placement a little lower, so
    // they replace a classic drawing only when they are clearly better, not on ranker noise.
    let novel = hardened || (strategy == StrategyKind::Layered && !config.classic_placement);

    (
        if novel {
            rank - NOVEL_DRAWING_MARGIN
        } else {
            rank
        },
        LayoutResult {
            winning_strategy: strategy,
            canvas,
            nodes,
            ports,
            edges,
            portfolio_score,
        },
    )
}

fn shift_into_outer_margin(nodes: &mut [NodeLayout], margin: f64) {
    let min_x = nodes.iter().map(|n| n.bbox.x).fold(f64::INFINITY, f64::min);
    let min_y = nodes.iter().map(|n| n.bbox.y).fold(f64::INFINITY, f64::min);
    if min_x.is_finite() && min_y.is_finite() {
        let dx = margin - min_x;
        let dy = margin - min_y;
        for n in nodes {
            n.bbox.x += dx;
            n.bbox.y += dy;
        }
    }
}

fn collect_node_spec_map(doc: &GraphDocument) -> BTreeMap<String, &NodeSpec> {
    let mut map = BTreeMap::new();
    for n in doc.all_leaf_nodes() {
        map.insert(n.id.clone(), n);
    }
    map
}

struct SolvedScope {
    width: f64,
    height: f64,
    nodes: Vec<NodeLayout>,
}

fn is_isolated_near_title(node: &NodeSpec, doc: &GraphDocument) -> bool {
    if node.shape != crate::ir::NodeShape::Text || node.pinned.is_some() {
        return false;
    }
    let Some(near) = node.near.as_deref() else {
        return false;
    };
    let lower = near.to_ascii_lowercase();
    if !(lower.contains("top") || lower.contains("bottom")) {
        return false;
    }
    !doc.edges
        .iter()
        .any(|e| e.source.node_id == node.id || e.target.node_id == node.id)
}

fn place_document(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
    gaps: &compact::GapOverrides,
) -> Vec<NodeLayout> {
    let (floating_titles, body_root_nodes): (Vec<NodeSpec>, Vec<NodeSpec>) = doc
        .root_nodes
        .iter()
        .cloned()
        .partition(|n| is_isolated_near_title(n, doc));

    let scope = solve_scope_with_2d(
        None,
        &body_root_nodes,
        &doc.containers,
        doc.direction,
        None,
        strategy,
        config,
        gaps,
        &doc.edges,
        node_specs,
        false,
    );
    let mut nodes = scope.nodes;
    refine_containers_top_down(doc, &mut nodes, config);
    if floating_titles.is_empty() {
        return nodes;
    }

    let min_x = nodes.iter().map(|n| n.bbox.x).fold(0.0_f64, f64::min);
    let max_x = nodes
        .iter()
        .map(|n| n.bbox.right())
        .fold(320.0_f64, f64::max);
    let mut top_y = nodes.iter().map(|n| n.bbox.y).fold(0.0_f64, f64::min);
    let mut bottom_y = nodes
        .iter()
        .map(|n| n.bbox.bottom())
        .fold(0.0_f64, f64::max);
    let cx = f64::midpoint(min_x, max_x);

    for title_node in floating_titles {
        let (w, h) = sizing::compute_node_size(&title_node);
        let is_bottom = title_node
            .near
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains("bottom"));
        let x = cx - w * 0.5;
        let y = if is_bottom {
            let cur = bottom_y + 18.0;
            bottom_y = cur + h;
            cur
        } else {
            let cur = top_y - h - 18.0;
            top_y = cur;
            cur
        };
        nodes.push(NodeLayout {
            id: title_node.id,
            parent_id: None,
            is_container: false,
            label: title_node.label,
            shape: title_node.shape,
            bbox: Rect::new(x, y, w, h),
            detail_lines: title_node.detail_lines,
            style: title_node.style,
        });
    }

    nodes
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive placement passes the shared gap overrides"
)]
fn solve_container(
    container: &ContainerSpec,
    parent_id: Option<&str>,
    inherited_dir: FlowDirection,
    strategy: StrategyKind,
    config: &LayoutConfig,
    gaps: &compact::GapOverrides,
    all_edges: &[crate::ir::EdgeSpec],
    node_specs: &BTreeMap<String, &NodeSpec>,
) -> SolvedScope {
    let dir = container.direction.unwrap_or(inherited_dir);
    let inner_strategy = if container.grid.is_some() {
        StrategyKind::GridPack
    } else {
        strategy
    };
    let allow_2d_flip = container.direction.is_none()
        && container.grid.is_none()
        && inner_strategy != StrategyKind::GridPack;
    let mut solved = solve_scope_with_2d(
        Some(container.id.as_str()),
        &container.nodes,
        &container.containers,
        dir,
        container.grid,
        inner_strategy,
        config,
        gaps,
        all_edges,
        node_specs,
        allow_2d_flip,
    );

    let pad = config.container_padding;
    let clean_label = sizing::clean_display_text(crate::ir::NodeShape::Text, &container.label);
    let (label_w, label_h) = sizing::estimate_text_box(&clean_label, 14.0);
    let header_h = if container.label.is_empty() {
        12.0
    } else {
        config.container_header_height.max(label_h + 14.0)
    };
    let min_w = label_w + pad * 2.0 + 16.0;

    let total_w = (solved.width + pad * 2.0).max(min_w).max(140.0);
    let total_h = (solved.height + header_h + pad * 2.0 + config.container_footer_height).max(88.0);

    for node in &mut solved.nodes {
        node.bbox.x += pad;
        node.bbox.y += header_h + pad * 0.5;
    }

    let mut out = Vec::with_capacity(solved.nodes.len() + 1);
    out.push(NodeLayout {
        id: container.id.clone(),
        parent_id: parent_id.map(str::to_owned),
        is_container: true,
        label: container.label.clone(),
        shape: crate::ir::NodeShape::Rectangle,
        bbox: Rect::new(0.0, 0.0, total_w, total_h),
        detail_lines: Vec::new(),
        style: container.style.clone(),
    });
    out.extend(solved.nodes);

    SolvedScope {
        width: total_w,
        height: total_h,
        nodes: out,
    }
}

struct SiblingItem {
    id: String,
    width: f64,
    height: f64,
    pinned: Option<PinnedPosition>,
    is_virtual: bool,
    descendants: Vec<NodeLayout>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive scope carries parent, children, 2D flip allowance, and layout parameters"
)]
fn solve_scope_with_2d(
    parent_id: Option<&str>,
    leaf_nodes: &[NodeSpec],
    child_containers: &[ContainerSpec],
    direction: FlowDirection,
    grid: Option<crate::ir::GridSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
    gaps: &compact::GapOverrides,
    all_edges: &[crate::ir::EdgeSpec],
    node_specs: &BTreeMap<String, &NodeSpec>,
    allow_2d_flip: bool,
) -> SolvedScope {
    let mut siblings = Vec::with_capacity(leaf_nodes.len() + child_containers.len() + 2);

    for leaf in leaf_nodes {
        let (w, h) = sizing::compute_node_size(leaf);
        let nl = NodeLayout {
            id: leaf.id.clone(),
            parent_id: parent_id.map(str::to_owned),
            is_container: false,
            label: leaf.label.clone(),
            shape: leaf.shape,
            bbox: Rect::new(0.0, 0.0, w, h),
            detail_lines: leaf.detail_lines.clone(),
            style: leaf.style.clone(),
        };
        siblings.push(SiblingItem {
            id: leaf.id.clone(),
            width: w,
            height: h,
            pinned: leaf.pinned,
            is_virtual: false,
            descendants: vec![nl],
        });
    }

    for cont in child_containers {
        let sub = solve_container(
            cont, parent_id, direction, strategy, config, gaps, all_edges, node_specs,
        );
        siblings.push(SiblingItem {
            id: cont.id.clone(),
            width: sub.width,
            height: sub.height,
            pinned: cont.pinned,
            is_virtual: false,
            descendants: sub.nodes,
        });
    }

    if siblings.is_empty() {
        return SolvedScope {
            width: 120.0,
            height: 72.0,
            nodes: Vec::new(),
        };
    }

    let real_count = siblings.len();
    let mut local_edges = lift_edges_to_siblings(&siblings, all_edges, node_specs);
    let has_pins = siblings.iter().any(|s| {
        s.pinned
            .is_some_and(|p| p.left.is_some() || p.top.is_some())
    });
    if parent_id.is_some() && !has_pins && grid.is_none() && strategy != StrategyKind::GridPack {
        append_virtual_boundary_anchors(&mut siblings, &mut local_edges, all_edges);
    }

    let mut origins = place_siblings(&siblings, &local_edges, direction, grid, strategy, config);
    let mut placed_dir = direction;
    if allow_2d_flip && !has_pins && real_count >= 2 {
        let ortho_dir = match direction {
            FlowDirection::Down | FlowDirection::Up => FlowDirection::Right,
            FlowDirection::Right | FlowDirection::Left => FlowDirection::Down,
        };
        let ortho_origins =
            place_siblings(&siblings, &local_edges, ortho_dir, grid, strategy, config);
        if score_container_orientation(&siblings, &ortho_origins, &local_edges, ortho_dir) + 0.15
            < score_container_orientation(&siblings, &origins, &local_edges, direction)
        {
            origins = ortho_origins;
            placed_dir = ortho_dir;
        }
    }
    if config.pack_blocks && !has_pins && grid.is_none() && real_count >= 2 {
        let items: Vec<PlaceItem> = siblings
            .iter()
            .map(|s| PlaceItem {
                width: s.width,
                height: s.height,
            })
            .collect();
        let fixed: Vec<bool> = siblings.iter().map(|s| s.is_virtual).collect();
        compact::pack_with_min_gaps(
            &items,
            &mut origins,
            &local_edges,
            placed_dir,
            config.layer_spacing,
            &fixed,
            config.pack_channel,
            |a, b, axis| {
                siblings
                    .get(a)
                    .zip(siblings.get(b))
                    .map_or(0.0, |(a, b)| gaps.minimum(&a.id, &b.id, axis))
            },
        );
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (sib, pt) in siblings.iter().zip(origins.iter()) {
        if sib.is_virtual {
            continue;
        }
        min_x = min_x.min(pt.x);
        min_y = min_y.min(pt.y);
        max_x = max_x.max(pt.x + sib.width);
        max_y = max_y.max(pt.y + sib.height);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 0.0;
        max_y = 0.0;
    }

    let mut all_nodes = Vec::new();
    for (sib, pt) in siblings.into_iter().zip(origins) {
        if sib.is_virtual {
            continue;
        }
        let dx = pt.x - min_x;
        let dy = pt.y - min_y;
        for mut desc in sib.descendants {
            desc.bbox.x += dx;
            desc.bbox.y += dy;
            all_nodes.push(desc);
        }
    }

    SolvedScope {
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
        nodes: all_nodes,
    }
}

fn score_container_orientation(
    siblings: &[SiblingItem],
    origins: &[Point],
    local_edges: &[PlaceEdge],
    dir: FlowDirection,
) -> f64 {
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (sib, pt) in siblings.iter().zip(origins.iter()) {
        if sib.is_virtual {
            continue;
        }
        min_x = min_x.min(pt.x);
        min_y = min_y.min(pt.y);
        max_x = max_x.max(pt.x + sib.width);
        max_y = max_y.max(pt.y + sib.height);
    }
    let w = (max_x - min_x).max(1.0);
    let h = (max_y - min_y).max(1.0);
    let ar = (w / h).max(h / w);
    let ar_cost = ((ar / 1.45).ln().max(0.0)) * 3.2;
    let size_cost = (w * h).sqrt() / 180.0;

    let mut internal_dir = 0_usize;
    let mut aligned = 0_usize;
    for edge in local_edges {
        if !edge.directed {
            continue;
        }
        let (Some(sa), Some(sb)) = (siblings.get(edge.src), siblings.get(edge.dst)) else {
            continue;
        };
        if sa.is_virtual || sb.is_virtual {
            continue;
        }
        let (Some(pa), Some(pb)) = (origins.get(edge.src), origins.get(edge.dst)) else {
            continue;
        };
        internal_dir += 1;
        let ax = pa.x + sa.width * 0.5;
        let ay = pa.y + sa.height * 0.5;
        let bx = pb.x + sb.width * 0.5;
        let by = pb.y + sb.height * 0.5;
        let ok = match dir {
            FlowDirection::Down => by > ay + 4.0,
            FlowDirection::Up => by < ay - 4.0,
            FlowDirection::Right => bx > ax + 4.0,
            FlowDirection::Left => bx < ax - 4.0,
        };
        if ok {
            aligned += 1;
        }
    }
    let misalign_cost = if internal_dir == 0 {
        0.0
    } else {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let ratio = (aligned as f64) / (internal_dir as f64);
        (1.0 - ratio) * 1.5
    };

    ar_cost + size_cost + misalign_cost
}

fn append_virtual_boundary_anchors(
    siblings: &mut Vec<SiblingItem>,
    local_edges: &mut Vec<PlaceEdge>,
    all_edges: &[crate::ir::EdgeSpec],
) {
    let mut inside_map: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, sib) in siblings.iter().enumerate() {
        inside_map.insert(sib.id.as_str(), idx);
        for desc in &sib.descendants {
            inside_map.insert(desc.id.as_str(), idx);
        }
    }

    // Group external endpoints by top-level external root and incoming/outgoing role (capped at 4).
    let base_len = siblings.len();
    let mut anchors: BTreeMap<(bool, String), usize> = BTreeMap::new();
    let mut extra_sibs: Vec<SiblingItem> = Vec::new();
    for edge in all_edges {
        let s_in = inside_map.get(edge.source.node_id.as_str()).copied();
        let d_in = inside_map.get(edge.target.node_id.as_str()).copied();
        match (s_in, d_in) {
            (None, Some(dst_idx)) => {
                let ext_root = edge
                    .source
                    .node_id
                    .split('.')
                    .next()
                    .unwrap_or("ext")
                    .to_owned();
                let anchor_idx = if let Some(&existing) = anchors.get(&(true, ext_root.clone())) {
                    existing
                } else if anchors.len() < 4 {
                    let idx = base_len + extra_sibs.len();
                    extra_sibs.push(SiblingItem {
                        id: format!("__virt_in_{ext_root}"),
                        width: 1.0,
                        height: 1.0,
                        pinned: None,
                        is_virtual: true,
                        descendants: Vec::new(),
                    });
                    anchors.insert((true, ext_root), idx);
                    idx
                } else {
                    continue;
                };
                local_edges.push(PlaceEdge::new(anchor_idx, dst_idx, true));
            }
            (Some(src_idx), None) => {
                let ext_root = edge
                    .target
                    .node_id
                    .split('.')
                    .next()
                    .unwrap_or("ext")
                    .to_owned();
                let anchor_idx = if let Some(&existing) = anchors.get(&(false, ext_root.clone())) {
                    existing
                } else if anchors.len() < 4 {
                    let idx = base_len + extra_sibs.len();
                    extra_sibs.push(SiblingItem {
                        id: format!("__virt_out_{ext_root}"),
                        width: 1.0,
                        height: 1.0,
                        pinned: None,
                        is_virtual: true,
                        descendants: Vec::new(),
                    });
                    anchors.insert((false, ext_root), idx);
                    idx
                } else {
                    continue;
                };
                local_edges.push(PlaceEdge::new(src_idx, anchor_idx, true));
            }
            _ => {}
        }
    }
    siblings.extend(extra_sibs);
}

fn lift_edges_to_siblings(
    siblings: &[SiblingItem],
    all_edges: &[crate::ir::EdgeSpec],
    node_specs: &BTreeMap<String, &NodeSpec>,
) -> Vec<PlaceEdge> {
    let mut map: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, sib) in siblings.iter().enumerate() {
        map.insert(sib.id.as_str(), idx);
        for desc in &sib.descendants {
            map.insert(desc.id.as_str(), idx);
        }
    }

    let port_order_of = |ep: &EndpointRef| -> Option<i32> {
        let pid = ep.port_id.as_deref()?;
        let spec = node_specs.get(ep.node_id.as_str())?;
        spec.ports
            .iter()
            .find(|p| p.id == pid)
            .and_then(|p| i32::try_from(p.order).ok())
    };

    let mut out = Vec::new();
    for edge in all_edges {
        if let (Some(&s), Some(&d)) = (
            map.get(edge.source.node_id.as_str()),
            map.get(edge.target.node_id.as_str()),
        ) && s != d
        {
            out.push(PlaceEdge {
                src: s,
                dst: d,
                directed: edge.directed && !edge.bidirectional,
                src_order: port_order_of(&edge.source),
                dst_order: port_order_of(&edge.target),
            });
        }
    }
    out
}

fn run_expert_placement(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    grid: Option<crate::ir::GridSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
) -> Vec<Point> {
    match strategy {
        StrategyKind::Auto | StrategyKind::Layered if config.classic_placement => {
            layered_classic::layout_layered(
                items,
                edges,
                direction,
                config.node_spacing,
                config.layer_spacing,
                config.target_aspect_ratio,
                config.simplex_layering,
            )
        }
        StrategyKind::Auto | StrategyKind::Layered => layered::layout_layered(
            items,
            edges,
            direction,
            config.node_spacing,
            config.layer_spacing,
            config.target_aspect_ratio,
            config.simplex_layering,
        ),
        StrategyKind::OrthoTree => tree::layout_ortho_tree(
            items,
            edges,
            direction,
            config.target_aspect_ratio,
            config.node_spacing,
            config.layer_spacing,
        ),
        StrategyKind::GridPack => grid::layout_grid_pack(
            items,
            edges,
            grid,
            config.target_aspect_ratio,
            direction,
            config.node_spacing,
        ),
        StrategyKind::ConstrainedStress => stress::layout_constrained_stress(
            items,
            edges,
            direction,
            config.target_aspect_ratio,
            config.node_spacing,
        ),
        StrategyKind::HolaArcol => stress::layout_hola_arcol(
            items,
            edges,
            direction,
            config.target_aspect_ratio,
            config.node_spacing,
        ),
    }
}

fn place_siblings(
    siblings: &[SiblingItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    grid: Option<crate::ir::GridSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
) -> Vec<Point> {
    let n = siblings.len();
    let has_pins = siblings.iter().any(|s| {
        s.pinned
            .is_some_and(|p| p.left.is_some() || p.top.is_some())
    });

    if !has_pins {
        let items: Vec<PlaceItem> = siblings
            .iter()
            .map(|s| PlaceItem {
                width: s.width,
                height: s.height,
            })
            .collect();
        return run_expert_placement(&items, edges, direction, grid, strategy, config);
    }

    let mut pinned_indices = Vec::new();
    let mut unpinned_indices = Vec::new();
    for (idx, sib) in siblings.iter().enumerate() {
        if sib
            .pinned
            .is_some_and(|p| p.left.is_some() || p.top.is_some())
        {
            pinned_indices.push(idx);
        } else {
            unpinned_indices.push(idx);
        }
    }

    let mut origins = vec![Point::new(0.0, 0.0); n];
    let mut pinned_rects = Vec::with_capacity(pinned_indices.len());
    let mut p_min_x = f64::INFINITY;
    let mut p_min_y = f64::INFINITY;
    let mut p_max_x = f64::NEG_INFINITY;
    let mut p_max_y = f64::NEG_INFINITY;

    for (order, &idx) in pinned_indices.iter().enumerate() {
        let Some(sib) = siblings.get(idx) else {
            continue;
        };
        let pin = sib.pinned.unwrap_or_default();
        #[expect(clippy::cast_precision_loss, reason = "order fits in f64")]
        let x = pin.left.unwrap_or((order as f64) * 160.0);
        let y = pin.top.unwrap_or(0.0);
        if let Some(slot) = origins.get_mut(idx) {
            *slot = Point::new(x, y);
        }
        let rect = Rect::new(x, y, sib.width, sib.height);
        pinned_rects.push(rect);
        p_min_x = p_min_x.min(rect.x);
        p_min_y = p_min_y.min(rect.y);
        p_max_x = p_max_x.max(rect.right());
        p_max_y = p_max_y.max(rect.bottom());
    }

    if unpinned_indices.is_empty() {
        return origins;
    }

    let mut remap = vec![None; n];
    let mut sub_items = Vec::with_capacity(unpinned_indices.len());
    for (local_i, &orig_i) in unpinned_indices.iter().enumerate() {
        if let Some(slot) = remap.get_mut(orig_i) {
            *slot = Some(local_i);
        }
        if let Some(sib) = siblings.get(orig_i) {
            sub_items.push(PlaceItem {
                width: sib.width,
                height: sib.height,
            });
        }
    }
    let sub_edges: Vec<PlaceEdge> = edges
        .iter()
        .filter_map(|e| {
            let s = remap.get(e.src).copied().flatten()?;
            let d = remap.get(e.dst).copied().flatten()?;
            Some(PlaceEdge {
                src: s,
                dst: d,
                directed: e.directed,
                src_order: e.src_order,
                dst_order: e.dst_order,
            })
        })
        .collect();

    let mut sub_pos =
        run_expert_placement(&sub_items, &sub_edges, direction, grid, strategy, config);
    let uw = sub_items
        .iter()
        .zip(sub_pos.iter())
        .map(|(it, p)| p.x + it.width)
        .fold(0.0_f64, f64::max);
    let uh = sub_items
        .iter()
        .zip(sub_pos.iter())
        .map(|(it, p)| p.y + it.height)
        .fold(0.0_f64, f64::max);

    // Try placing unpinned cluster centered inside pinned frame first; if it hits any pinned box
    // and cannot fit comfortably inside, start cleanly below `p_max_y + gap`.
    let cx = f64::midpoint(p_min_x, p_max_x);
    let cy = f64::midpoint(p_min_y, p_max_y);
    let center_shift = Point::new(cx - uw * 0.5, cy - uh * 0.5);
    let fits_center = sub_items.iter().zip(sub_pos.iter()).all(|(it, p)| {
        let cand = Rect::new(
            p.x + center_shift.x,
            p.y + center_shift.y,
            it.width,
            it.height,
        );
        !pinned_rects
            .iter()
            .any(|pr| cand.overlaps_with_margin(*pr, config.node_spacing * 0.5))
    });

    let base_shift = if fits_center {
        center_shift
    } else {
        Point::new(p_min_x, p_max_y + config.node_spacing)
    };
    for p in &mut sub_pos {
        p.x += base_shift.x;
        p.y += base_shift.y;
    }

    push_unpinned_clear(&pinned_rects, &sub_items, &mut sub_pos, config.node_spacing);

    for (&orig_i, pt) in unpinned_indices.iter().zip(sub_pos) {
        if let Some(slot) = origins.get_mut(orig_i) {
            *slot = pt;
        }
    }

    origins
}

fn push_unpinned_clear(pinned: &[Rect], items: &[PlaceItem], origins: &mut [Point], gap: f64) {
    for _pass in 0..16 {
        let mut changed = false;
        for (i, item) in items.iter().enumerate() {
            let Some(pt) = origins.get(i).copied() else {
                continue;
            };
            let mut r = Rect::new(pt.x, pt.y, item.width, item.height);
            for pr in pinned {
                if r.overlaps_with_margin(*pr, gap * 0.5) {
                    r.y = pr.bottom() + gap;
                    changed = true;
                }
            }
            if let Some(slot) = origins.get_mut(i) {
                *slot = Point::new(r.x, r.y);
            }
        }
        if !changed {
            break;
        }
    }
}

fn collect_pinned_ids(doc: &GraphDocument) -> std::collections::BTreeSet<String> {
    fn visit_container(c: &ContainerSpec, out: &mut std::collections::BTreeSet<String>) {
        if c.pinned.is_some() {
            out.insert(c.id.clone());
        }
        for n in &c.nodes {
            if n.pinned.is_some() {
                out.insert(n.id.clone());
            }
        }
        for sub in &c.containers {
            visit_container(sub, out);
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for n in &doc.root_nodes {
        if n.pinned.is_some() {
            out.insert(n.id.clone());
        }
    }
    for c in &doc.containers {
        visit_container(c, &mut out);
    }
    out
}

struct StraightGraph {
    centers: Vec<Point>,
    edge_pairs: Vec<(usize, usize)>,
    incident: Vec<Vec<usize>>,
    edge_stamp: Vec<u32>,
    cur_stamp: u32,
}

impl StraightGraph {
    fn new(nodes: &[NodeLayout], edges: &[crate::ir::EdgeSpec]) -> Self {
        let by_id: BTreeMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let centers: Vec<Point> = nodes.iter().map(|n| n.bbox.center()).collect();
        let mut edge_pairs = Vec::with_capacity(edges.len());
        let mut incident: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for e in edges {
            let (Some(&si), Some(&di)) = (
                by_id.get(e.source.node_id.as_str()),
                by_id.get(e.target.node_id.as_str()),
            ) else {
                continue;
            };
            if si == di {
                continue;
            }
            let e_idx = edge_pairs.len();
            edge_pairs.push((si, di));
            if let Some(v) = incident.get_mut(si) {
                v.push(e_idx);
            }
            if let Some(v) = incident.get_mut(di) {
                v.push(e_idx);
            }
        }
        let edge_stamp = vec![0_u32; edge_pairs.len()];
        Self {
            centers,
            edge_pairs,
            incident,
            edge_stamp,
            cur_stamp: 0,
        }
    }
}

fn refine_containers_top_down(
    doc: &GraphDocument,
    nodes: &mut [NodeLayout],
    config: &LayoutConfig,
) {
    if nodes.len() > 300 || doc.edges.len() > 420 {
        return;
    }
    let pinned_ids = collect_pinned_ids(doc);
    let container_order = sorted_containers_shallow_first(nodes);
    let mut sg = StraightGraph::new(nodes, &doc.edges);

    for c_idx in container_order {
        let Some(c_id) = nodes.get(c_idx).map(|n| n.id.clone()) else {
            continue;
        };
        let Some(c_bbox) = nodes.get(c_idx).map(|n| n.bbox) else {
            continue;
        };
        let direct: Vec<usize> = nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| (n.parent_id.as_deref() == Some(c_id.as_str())).then_some(i))
            .collect();
        if direct.len() < 2
            || direct
                .iter()
                .any(|&di| nodes.get(di).is_some_and(|n| pinned_ids.contains(&n.id)))
        {
            continue;
        }

        let subtrees: Vec<Vec<usize>> = direct
            .iter()
            .map(|&di| collect_subtree_indices(nodes, di))
            .collect();
        let all_desc: std::collections::BTreeSet<String> = subtrees
            .iter()
            .flatten()
            .filter_map(|&idx| nodes.get(idx).map(|n| n.id.clone()))
            .collect();
        let has_external = doc.edges.iter().any(|e| {
            let s_in = all_desc.contains(&e.source.node_id);
            let d_in = all_desc.contains(&e.target.node_id);
            s_in != d_in
        });
        if !has_external {
            continue;
        }

        try_mirror_container_axis(nodes, &mut sg, &direct, &subtrees, true);
        try_mirror_container_axis(nodes, &mut sg, &direct, &subtrees, false);
        try_swap_container_subtrees(
            nodes,
            &mut sg,
            c_bbox,
            &direct,
            &subtrees,
            config.container_padding,
        );
    }
}

fn sorted_containers_shallow_first(nodes: &[NodeLayout]) -> Vec<usize> {
    let parent_map: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut with_depth: Vec<(usize, usize)> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.is_container)
        .map(|(idx, n)| {
            let mut d = 0_usize;
            let mut cur = n.parent_id.as_deref();
            while let Some(pid) = cur {
                d += 1;
                cur = parent_map.get(pid).copied().flatten();
                if d > nodes.len() {
                    break;
                }
            }
            (d, idx)
        })
        .collect();
    with_depth.sort_unstable();
    with_depth.into_iter().map(|(_, idx)| idx).collect()
}

fn collect_subtree_indices(nodes: &[NodeLayout], root_idx: usize) -> Vec<usize> {
    let mut out = vec![root_idx];
    let Some(root) = nodes.get(root_idx) else {
        return out;
    };
    if !root.is_container {
        return out;
    }
    let mut in_tree: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    in_tree.insert(root.id.as_str());
    loop {
        let mut added = false;
        for (i, n) in nodes.iter().enumerate() {
            if !in_tree.contains(n.id.as_str())
                && n.parent_id.as_deref().is_some_and(|p| in_tree.contains(p))
            {
                in_tree.insert(n.id.as_str());
                out.push(i);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    out
}

fn translate_subtree(
    nodes: &mut [NodeLayout],
    centers: &mut [Point],
    indices: &[usize],
    dx: f64,
    dy: f64,
) {
    for &idx in indices {
        if let Some(n) = nodes.get_mut(idx) {
            n.bbox.x += dx;
            n.bbox.y += dy;
            if let Some(c) = centers.get_mut(idx) {
                *c = n.bbox.center();
            }
        }
    }
}

fn affected_straight_cost(moved_nodes: &[usize], sg: &mut StraightGraph) -> (usize, f64) {
    sg.cur_stamp = sg.cur_stamp.wrapping_add(1);
    if sg.cur_stamp == 0 {
        sg.edge_stamp.fill(0);
        sg.cur_stamp = 1;
    }
    let stamp = sg.cur_stamp;
    let mut moved_edges: Vec<usize> = Vec::new();
    for &ni in moved_nodes {
        if let Some(inc) = sg.incident.get(ni) {
            for &ei in inc {
                if let Some(slot) = sg.edge_stamp.get_mut(ei)
                    && *slot != stamp
                {
                    *slot = stamp;
                    moved_edges.push(ei);
                }
            }
        }
    }

    let mut cross = 0_usize;
    let mut len_sum = 0.0_f64;
    let orient = |p: Point, q: Point, r: Point| -> f64 {
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
    };

    for &ea in &moved_edges {
        let Some(&(sa, da)) = sg.edge_pairs.get(ea) else {
            continue;
        };
        let (Some(&a1), Some(&a2)) = (sg.centers.get(sa), sg.centers.get(da)) else {
            continue;
        };
        len_sum += a1.manhattan(a2);
        let (ax0, ax1) = (a1.x.min(a2.x), a1.x.max(a2.x));
        let (ay0, ay1) = (a1.y.min(a2.y), a1.y.max(a2.y));

        for (eb, &(sb, db)) in sg.edge_pairs.iter().enumerate() {
            if sg.edge_stamp.get(eb).copied().unwrap_or(0) == stamp && ea >= eb {
                continue;
            }
            if sa == sb || sa == db || da == sb || da == db {
                continue;
            }
            let (Some(&b1), Some(&b2)) = (sg.centers.get(sb), sg.centers.get(db)) else {
                continue;
            };
            if ax1 <= b1.x.min(b2.x)
                || b1.x.max(b2.x) <= ax0
                || ay1 <= b1.y.min(b2.y)
                || b1.y.max(b2.y) <= ay0
            {
                continue;
            }
            let o1 = orient(a1, a2, b1);
            let o2 = orient(a1, a2, b2);
            let o3 = orient(b1, b2, a1);
            let o4 = orient(b1, b2, a2);
            if ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
                && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
            {
                cross += 1;
            }
        }
    }
    (cross, len_sum)
}

fn try_mirror_container_axis(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    direct: &[usize],
    subtrees: &[Vec<usize>],
    horizontal: bool,
) {
    let mut min_c = f64::INFINITY;
    let mut max_c = f64::NEG_INFINITY;
    for &di in direct {
        if let Some(n) = nodes.get(di) {
            if horizontal {
                min_c = min_c.min(n.bbox.x);
                max_c = max_c.max(n.bbox.right());
            } else {
                min_c = min_c.min(n.bbox.y);
                max_c = max_c.max(n.bbox.bottom());
            }
        }
    }
    if !min_c.is_finite() {
        return;
    }

    let moved_all: Vec<usize> = subtrees.iter().flatten().copied().collect();
    let before = affected_straight_cost(&moved_all, sg);
    let mut shifts: Vec<(f64, f64)> = Vec::with_capacity(direct.len());
    for (&di, tree) in direct.iter().zip(subtrees.iter()) {
        let Some(b) = nodes.get(di).map(|n| n.bbox) else {
            shifts.push((0.0, 0.0));
            continue;
        };
        let (dx, dy) = if horizontal {
            let new_x = min_c + (max_c - b.right());
            (new_x - b.x, 0.0)
        } else {
            let new_y = min_c + (max_c - b.bottom());
            (0.0, new_y - b.y)
        };
        translate_subtree(nodes, &mut sg.centers, tree, dx, dy);
        shifts.push((dx, dy));
    }

    let after = affected_straight_cost(&moved_all, sg);
    let strictly_better = after.0 < before.0 || (after.0 == before.0 && after.1 + 1.0 < before.1);
    if !strictly_better {
        for (tree, (dx, dy)) in subtrees.iter().zip(shifts) {
            translate_subtree(nodes, &mut sg.centers, tree, -dx, -dy);
        }
    }
}

fn try_swap_container_subtrees(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    direct: &[usize],
    subtrees: &[Vec<usize>],
    pad: f64,
) {
    let inner_y = direct
        .iter()
        .filter_map(|&di| nodes.get(di).map(|n| n.bbox.y))
        .fold(f64::INFINITY, f64::min);
    let inner_bottom = c_bbox.bottom() - pad * 0.4;
    let inner_left = c_bbox.x + pad * 0.4;
    let inner_right = c_bbox.right() - pad * 0.4;
    let in_bounds = |r: Rect| -> bool {
        r.x >= inner_left
            && r.right() <= inner_right
            && r.y >= inner_y - 1.0
            && r.bottom() <= inner_bottom
    };

    for i in 0..direct.len() {
        let j_end = if direct.len() > 16 {
            (i + 6).min(direct.len())
        } else {
            direct.len()
        };
        for j in (i + 1)..j_end {
            let (Some(bi), Some(bj)) = (
                direct.get(i).and_then(|&d| nodes.get(d)).map(|n| n.bbox),
                direct.get(j).and_then(|&d| nodes.get(d)).map(|n| n.bbox),
            ) else {
                continue;
            };
            let ci = bi.center();
            let cj = bj.center();

            // 1) Try exact row/column repacking when direct children share a row or column track,
            // preserving unequal item dimensions without overlap.
            let same_row = (ci.y - cj.y).abs() <= 28.0;
            let same_col = (ci.x - cj.x).abs() <= 28.0;
            if (same_row || same_col)
                && try_repack_axis_swap(nodes, sg, direct, subtrees, i, j, same_row, &in_bounds)
            {
                continue;
            }

            // 2) Fallback: centered rigid swap for equal-sized or general diagonal pairs.
            let cand_i = Rect::new(
                cj.x - bi.width * 0.5,
                cj.y - bi.height * 0.5,
                bi.width,
                bi.height,
            );
            let cand_j = Rect::new(
                ci.x - bj.width * 0.5,
                ci.y - bj.height * 0.5,
                bj.width,
                bj.height,
            );
            if !in_bounds(cand_i) || !in_bounds(cand_j) || cand_i.overlaps_with_margin(cand_j, 8.0)
            {
                continue;
            }
            let hits_other = direct.iter().enumerate().any(|(k, &dk)| {
                k != i
                    && k != j
                    && nodes.get(dk).is_some_and(|nk| {
                        cand_i.overlaps_with_margin(nk.bbox, 8.0)
                            || cand_j.overlaps_with_margin(nk.bbox, 8.0)
                    })
            });
            if hits_other {
                continue;
            }

            let (Some(ti), Some(tj)) = (subtrees.get(i), subtrees.get(j)) else {
                continue;
            };
            let mut moved_pair = Vec::with_capacity(ti.len() + tj.len());
            moved_pair.extend_from_slice(ti);
            moved_pair.extend_from_slice(tj);

            let before = affected_straight_cost(&moved_pair, sg);
            let (dxi, dyi) = (cand_i.x - bi.x, cand_i.y - bi.y);
            let (dxj, dyj) = (cand_j.x - bj.x, cand_j.y - bj.y);
            translate_subtree(nodes, &mut sg.centers, ti, dxi, dyi);
            translate_subtree(nodes, &mut sg.centers, tj, dxj, dyj);
            let after = affected_straight_cost(&moved_pair, sg);
            if !(after.0 < before.0 || (after.0 == before.0 && after.1 + 1.0 < before.1)) {
                translate_subtree(nodes, &mut sg.centers, ti, -dxi, -dyi);
                translate_subtree(nodes, &mut sg.centers, tj, -dxj, -dyj);
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "axis repack check swaps row/col sibling order safely"
)]
fn try_repack_axis_swap<F: Fn(Rect) -> bool>(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    direct: &[usize],
    subtrees: &[Vec<usize>],
    idx_a: usize,
    idx_b: usize,
    horizontal: bool,
    in_bounds: &F,
) -> bool {
    let (Some(ba), Some(bb)) = (
        direct
            .get(idx_a)
            .and_then(|&d| nodes.get(d))
            .map(|n| n.bbox),
        direct
            .get(idx_b)
            .and_then(|&d| nodes.get(d))
            .map(|n| n.bbox),
    ) else {
        return false;
    };
    let ref_cross = if horizontal {
        f64::midpoint(ba.center().y, bb.center().y)
    } else {
        f64::midpoint(ba.center().x, bb.center().x)
    };

    // Collect every sibling sharing this same row/col band.
    let mut track: Vec<usize> = (0..direct.len())
        .filter(|&k| {
            direct.get(k).and_then(|&d| nodes.get(d)).is_some_and(|nk| {
                let c = nk.bbox.center();
                if horizontal {
                    (c.y - ref_cross).abs() <= 28.0
                } else {
                    (c.x - ref_cross).abs() <= 28.0
                }
            })
        })
        .collect();
    if track.len() < 2 {
        return false;
    }
    track.sort_by(|&a, &b| {
        let va = direct
            .get(a)
            .and_then(|&d| nodes.get(d))
            .map_or(0.0, |n| if horizontal { n.bbox.x } else { n.bbox.y });
        let vb = direct
            .get(b)
            .and_then(|&d| nodes.get(d))
            .map_or(0.0, |n| if horizontal { n.bbox.x } else { n.bbox.y });
        va.total_cmp(&vb)
    });

    let Some(pos_a) = track.iter().position(|&k| k == idx_a) else {
        return false;
    };
    let Some(pos_b) = track.iter().position(|&k| k == idx_b) else {
        return false;
    };

    // Preserve original gaps along the track axis while exchanging `idx_a` and `idx_b`.
    let orig_rects: Vec<Rect> = track
        .iter()
        .filter_map(|&k| direct.get(k).and_then(|&d| nodes.get(d)).map(|n| n.bbox))
        .collect();
    if orig_rects.len() != track.len() {
        return false;
    }
    let mut gaps = Vec::with_capacity(track.len().saturating_sub(1));
    for w in orig_rects.windows(2) {
        if let [ra, rb] = *w {
            gaps.push(if horizontal {
                (rb.x - ra.right()).max(8.0)
            } else {
                (rb.y - ra.bottom()).max(8.0)
            });
        }
    }

    let mut swapped_track = track.clone();
    swapped_track.swap(pos_a, pos_b);

    let start_pos = orig_rects
        .first()
        .map_or(0.0, |r| if horizontal { r.x } else { r.y });
    let mut cursor = start_pos;
    let mut cand_moves: Vec<(usize, f64, f64, Rect)> = Vec::with_capacity(swapped_track.len());
    for (slot, &sib_i) in swapped_track.iter().enumerate() {
        let Some(old_r) = direct
            .get(sib_i)
            .and_then(|&d| nodes.get(d))
            .map(|n| n.bbox)
        else {
            return false;
        };
        let (cand_r, dx, dy) = if horizontal {
            let cy = orig_rects
                .get(slot)
                .map_or(old_r.center().y, |r| r.center().y);
            let ny = cy - old_r.height * 0.5;
            let nr = Rect::new(cursor, ny, old_r.width, old_r.height);
            cursor += old_r.width + gaps.get(slot).copied().unwrap_or(0.0);
            (nr, nr.x - old_r.x, nr.y - old_r.y)
        } else {
            let cx = orig_rects
                .get(slot)
                .map_or(old_r.center().x, |r| r.center().x);
            let nx = cx - old_r.width * 0.5;
            let nr = Rect::new(nx, cursor, old_r.width, old_r.height);
            cursor += old_r.height + gaps.get(slot).copied().unwrap_or(0.0);
            (nr, nr.x - old_r.x, nr.y - old_r.y)
        };
        if !in_bounds(cand_r) {
            return false;
        }
        cand_moves.push((sib_i, dx, dy, cand_r));
    }

    // Ensure swapped track elements don't overlap siblings outside the track.
    for (k, &dk) in direct.iter().enumerate() {
        if track.contains(&k) {
            continue;
        }
        if let Some(nk) = nodes.get(dk)
            && cand_moves
                .iter()
                .any(|(_, _, _, nr)| nr.overlaps_with_margin(nk.bbox, 6.0))
        {
            return false;
        }
    }

    let mut moved_track: Vec<usize> = Vec::new();
    for &(sib_i, _, _, _) in &cand_moves {
        if let Some(tree) = subtrees.get(sib_i) {
            moved_track.extend_from_slice(tree);
        }
    }

    let before = affected_straight_cost(&moved_track, sg);
    for &(sib_i, dx, dy, _) in &cand_moves {
        if let Some(tree) = subtrees.get(sib_i) {
            translate_subtree(nodes, &mut sg.centers, tree, dx, dy);
        }
    }
    let after = affected_straight_cost(&moved_track, sg);
    let improved = after.0 < before.0 || (after.0 == before.0 && after.1 + 1.0 < before.1);
    if !improved {
        for &(sib_i, dx, dy, _) in &cand_moves {
            if let Some(tree) = subtrees.get(sib_i) {
                translate_subtree(nodes, &mut sg.centers, tree, -dx, -dy);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::passes_race_gate;

    #[test]
    fn race_gate_checks_baseline_and_allows_clearing_severe_defects() {
        assert!(!passes_race_gate([1, 0, 0, 0], [0, 0, 0, 0]));
        assert!(!passes_race_gate([0, 1, 0, 0], [0, 0, 0, 0]));
        assert!(!passes_race_gate([0, 0, 3, 0], [0, 0, 2, 0]));
        assert!(!passes_race_gate([0, 0, 1, 2], [0, 0, 1, 1]));
        assert!(passes_race_gate([0, 0, 2, 1], [0, 1, 3, 0]));
        assert!(passes_race_gate([0, 0, 1, 2], [0, 0, 4, 3]));
    }
}
