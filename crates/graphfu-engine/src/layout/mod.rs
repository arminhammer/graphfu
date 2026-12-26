//! Recursive compound layout orchestration and multi-strategy portfolio engine.

use crate::num::Cast as _;
use crate::num::Portable;
mod branches;
mod centre;
pub mod compact;
pub(crate) mod end_labels;
pub mod grid;
pub mod hierarchy;
mod hierarchy_classic;
pub mod layered;
mod layered_classic;
pub mod layering;
pub mod nudge;
mod route_cache;
pub mod routing;
pub mod scorer;
pub mod sizing;
pub mod stable;
pub mod stress;
mod stress_classic;
pub mod tree;

use rayon::prelude::*;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::LayoutError;
use crate::ir::{
    ContainerSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, NodeSpec,
    PinnedPosition, Point, PortSide, Rect, VisualStyle,
};
use crate::layout::layered::{PlaceEdge, PlaceItem};
use crate::layout::route_cache::Routing;

/// Placement strategy executed by [`PortfolioEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[non_exhaustive]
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
#[non_exhaustive]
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
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct LayoutConfig {
    /// Shorten unobstructed orthogonal corners with 45-degree tracks after selection.
    #[serde(default)]
    pub routing_style: RoutingStyle,
    /// Selected placement strategy or [`StrategyKind::Auto`] portfolio racing.
    pub strategy: StrategyKind,
    /// Optional target `width / height` aspect ratio. When set, placement shapes toward it and the
    /// ranker charges deviation from it; when unset, placement shapes toward
    /// [`DEFAULT_SHAPING_ASPECT_RATIO`] and the ranker only charges drawings outside the analyzer's
    /// tolerance band (long side more than 1.45x the short side).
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
    /// `layered_classic`) instead of the audited one, and the `ConstrainedStress` and `HolaArcol`
    /// strategies with their placement from before the feedback-aware rewrite (see
    /// `stress_classic`). Raced as a variant by [`PortfolioEngine`], which keeps whichever
    /// placement scores better.
    #[serde(default)]
    pub classic_placement: bool,
    /// Use Stage 2's container handling (see `hierarchy_classic`): its container reordering,
    /// boundary anchors grouped by external root, and routing without container border ports.
    #[serde(default)]
    pub classic_hierarchy: bool,
    /// Use Stage 4's router and node sizing: per-cluster bus ordering, angle-sorted face slots,
    /// its side choice and arrow-run sliding, no bend budgets or late collinear cleanup, and no
    /// hub growth for implicit ports. Raced as a variant by [`PortfolioEngine`], which keeps
    /// whichever drawing ranks better.
    #[serde(default)]
    pub classic_routing: bool,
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
            target_aspect_ratio: None,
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
            classic_hierarchy: false,
            classic_routing: false,
            race_structure_variants: true,
        }
    }
}

/// Aspect ratio placement strategies shape toward when no target is configured.
pub const DEFAULT_SHAPING_ASPECT_RATIO: f64 = 1.35;

impl LayoutConfig {
    /// The aspect ratio placement shapes toward: the configured target, else
    /// [`DEFAULT_SHAPING_ASPECT_RATIO`].
    #[must_use]
    pub fn shaping_aspect_ratio(&self) -> Option<f64> {
        self.target_aspect_ratio
            .or(Some(DEFAULT_SHAPING_ASPECT_RATIO))
    }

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

    /// Whether `variant` draws at this config's spacing (spacing scale `1.0`).
    fn same_spacing(&self, variant: &Self) -> bool {
        (variant.node_spacing - self.node_spacing).abs() < 1e-9
            && (variant.layer_spacing - self.layer_spacing).abs() < 1e-9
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
        let mut out: Vec<(bool, Self)> = Vec::with_capacity(scales.len().saturating_mul(4));
        for scale in scales {
            let is_unit = (scale - 1.0).abs() < 1e-9;
            let base = self.with_spacing_scale(scale);
            let packs: Vec<(bool, f64)> =
                if self.race_structure_variants && !self.pack_blocks && is_unit {
                    std::iter::once((false, self.pack_channel))
                        .chain(PACK_CHANNELS.iter().map(|&c| {
                            // A caller's wider channel holds in every variant.
                            let wider = self.pack_channel > default_pack_channel();
                            (true, if wider { self.pack_channel } else { c })
                        }))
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
        if self.race_structure_variants && !self.classic_hierarchy {
            let classic: Vec<(bool, Self)> = out
                .iter()
                .map(|(is_base, variant)| {
                    (
                        *is_base,
                        Self {
                            classic_hierarchy: true,
                            ..variant.clone()
                        },
                    )
                })
                .collect();
            out.extend(classic);
        }
        if self.race_structure_variants && !self.classic_routing {
            let classic: Vec<(bool, Self)> = out
                .iter()
                .map(|(is_base, variant)| {
                    (
                        *is_base,
                        Self {
                            classic_routing: true,
                            ..variant.clone()
                        },
                    )
                })
                .collect();
            out.extend(classic);
        }
        // Baselines first, then the other drawings at the requested spacing, then the spacing
        // race: tighter and looser variants are gated against every unscaled drawing.
        out.sort_by_key(|(is_baseline, variant)| (!*is_baseline, !self.same_spacing(variant)));
        out
    }
}

/// Positioned node or container in global layout coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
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
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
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
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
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
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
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
    /// Returns [`LayoutError`] when no candidate drawing is accepted.
    fn layout(
        &self,
        doc: &GraphDocument,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError>;
}

/// Pure-Rust Mixture-of-Experts portfolio layout engine.
#[derive(Debug, Default, Clone, Copy)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct PortfolioEngine;

impl LayoutEngine for PortfolioEngine {
    fn layout(
        &self,
        doc: &GraphDocument,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        let mut winner = Self::orthogonal_candidates(doc, config, |_, _, _| {})?;
        if config.container_footer_height <= 1e-6 && config.container_header_height > 1e-6 {
            centre::centre_ends(&mut winner);
        } else {
            centre::level_leaves(&mut winner);
            centre::reveal_plate_ends(&mut winner);
        }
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
        let diagram_mode =
            config.container_footer_height <= 1e-6 && config.container_header_height > 1e-6;
        if config.routing_style == RoutingStyle::Orthogonal {
            let mut winner = Self::orthogonal_candidates(doc, config, observe)?;
            if diagram_mode {
                centre::centre_ends(&mut winner);
            } else {
                centre::level_leaves(&mut winner);
                centre::reveal_plate_ends(&mut winner);
            }
            return Ok(winner);
        }
        let mut winner = Self::orthogonal_candidates(doc, config, |variant, rank, result| {
            let mut metro = result.clone();
            routing::metro::shorten(&mut metro);
            observe(variant, rank, &metro);
        })?;
        if diagram_mode {
            centre::centre_ends(&mut winner);
        } else {
            centre::level_leaves(&mut winner);
            centre::reveal_plate_ends(&mut winner);
        }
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
        let routing = Routing::new(&node_specs);

        if config.strategy != StrategyKind::Auto {
            let (rank, result) = execute_single_strategy(doc, &routing, config.strategy, config);
            observe(config, rank, &result);
            if config.pack_blocks {
                let compacted = try_klau_mutzel_compact(doc, (rank, result), config);
                if compacted.0 > rank {
                    observe(config, compacted.0, &compacted.1);
                }
                return Ok(compacted.1);
            }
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
            return race_small(doc, &routing, config, candidates, &mut observe);
        }

        // Each router races on its own: node sizing differs between them, so the strategies
        // worth routing are picked under each one's sizing (`0027` loses `HolaArcol` otherwise).
        let mut best = race_large(doc, &routing, config, candidates, &mut observe);
        if config.race_structure_variants && !config.classic_routing {
            let classic = LayoutConfig {
                classic_routing: true,
                ..config.clone()
            };
            if let Some(found) = race_large(doc, &routing, &classic, candidates, &mut observe)
                && best.as_ref().is_none_or(|b| found.0 > b.0)
            {
                best = Some(found);
            }
        }
        best.map(|(_, r)| r).ok_or_else(LayoutError::no_candidate)
    }
}

/// The large-diagram race (more than 40 leaves) under one router (`config.classic_routing`):
/// route the strategies whose placements score best, race their variants, then compact each
/// strategy's best drawings.
fn race_large(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    config: &LayoutConfig,
    candidates: [StrategyKind; 5],
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> Option<(f64, LayoutResult)> {
    let classic = LayoutConfig {
        classic_placement: true,
        ..config.clone()
    };
    let selected = place_large_race_entries(doc, routing.specs, config, candidates);
    // The strategies each view races.
    let view_strategies: [Vec<StrategyKind>; 2] = [0, 1].map(|view| {
        selected
            .iter()
            .filter(|e| e.3.get(view).copied().unwrap_or(false))
            .map(|e| e.0)
            .collect()
    });
    let views_of = |strat: StrategyKind, variant: &LayoutConfig| -> [bool; 2] {
        let [classic_view, full_view] = view_strategies.each_ref().map(|s| s.contains(&strat));
        [
            classic_view && !uses_rewritten_stress(strat, variant),
            full_view,
        ]
    };

    // Per view (incumbent, unraced defects): views race apart so rewritten stress experts can't gate out
    // the drawings the classic placements would have won with (`0033`).
    let mut best: [Option<(f64, LayoutResult)>; 2] = [None, None];
    // Settle the unraced winner across all strategies first, so every variant is gated against it.
    let mut strategies = Vec::with_capacity(selected.len());
    let mut baseline_defects: [Option<[usize; 4]>; 2] = [None, None];
    // Each strategy's best gated drawings, for compaction once the race is run.
    let mut per_strategy: Vec<(StrategyKind, f64, LayoutConfig, LayoutResult)> = Vec::new();
    for (strat, classic_placement, nodes, in_views) in selected {
        let cfg = if classic_placement { &classic } else { config };
        let cand = finish_routing_result(doc, routing, strat, nodes, cfg);
        observe(cfg, cand.0, &cand.1);
        keep_compaction_finalist(
            &mut per_strategy,
            (strat, cand.0, cfg.clone(), cand.1.clone()),
        );
        for ((view_best, view_defects), _) in best
            .iter_mut()
            .zip(baseline_defects.iter_mut())
            .zip(in_views)
            .filter(|(_, in_view)| *in_view)
        {
            if view_best
                .as_ref()
                .is_none_or(|(best_r, _)| cand.0 > *best_r)
            {
                *view_defects = Some(scorer::defect_vector(&cand.1.nodes, &cand.1.edges));
                *view_best = Some(cand.clone());
            }
        }
        if !strategies.contains(&strat) {
            strategies.push(strat);
        }
    }
    let compete = |cand: &(f64, LayoutResult),
                   views: [bool; 2],
                   best: &mut [Option<(f64, LayoutResult)>; 2]|
     -> bool {
        let mut gated = false;
        for ((view_best, view_defects), _) in best
            .iter_mut()
            .zip(baseline_defects)
            .zip(views)
            .filter(|(_, in_view)| *in_view)
        {
            gated |= view_defects.is_none_or(|base| {
                passes_race_gate(scorer::defect_vector(&cand.1.nodes, &cand.1.edges), base)
            });
            if beats_incumbent_raced(cand, view_best.as_ref(), view_defects) {
                *view_best = Some(cand.clone());
            }
        }
        gated
    };
    let mut jobs: Vec<(StrategyKind, LayoutConfig)> = Vec::new();
    for strat in strategies {
        for (_, variant) in config.race_variants().into_iter().filter(|(base, v)| {
            v.classic_routing == config.classic_routing
                && (!*base || v.classic_placement || v.classic_hierarchy)
                && (!v.classic_placement || has_classic_placement(strat))
                && (!v.classic_hierarchy || !doc.containers.is_empty())
        }) {
            if views_of(strat, &variant).contains(&true) {
                jobs.push((strat, variant));
            }
        }
    }
    let drawn: Vec<_> = jobs
        .par_iter()
        .map(|(s, v)| execute_single_strategy(doc, routing, *s, v))
        .collect();
    for ((strat, variant), cand) in jobs.into_iter().zip(drawn) {
        observe(&variant, cand.0, &cand.1);
        if compete(&cand, views_of(strat, &variant), &mut best) {
            keep_compaction_finalist(&mut per_strategy, (strat, cand.0, variant, cand.1));
        }
    }
    let tight: Vec<_> = per_strategy
        .par_iter()
        .map(|(_, rank, variant, result)| {
            try_klau_mutzel_compact(doc, (*rank, result.clone()), variant)
        })
        .collect();
    for ((strat, rank, variant, _), compacted) in per_strategy.into_iter().zip(tight) {
        if compacted.0 > rank {
            observe(&variant, compacted.0, &compacted.1);
            compete(&compacted, views_of(strat, &variant), &mut best);
        }
    }
    match best.into() {
        (Some(a), Some(b)) => Some(if b.0 > a.0 { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// A large-race entry: a strategy's placement (`classic_placement` or not) and the views
/// (`[classic, full]`) that picked it for routing.
type LargeRaceEntry = (StrategyKind, bool, Vec<NodeLayout>, [bool; 2]);

/// Place every strategy for the large race and pick the ones to route.
fn place_large_race_entries(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    config: &LayoutConfig,
    candidates: [StrategyKind; 5],
) -> Vec<LargeRaceEntry> {
    // Large graphs: route the union of top picks under both stress placements, so a rewritten expert
    // cannot push a strategy out of the race (`0036` loses `OrthoTree` otherwise).
    let classic = LayoutConfig {
        classic_placement: true,
        ..config.clone()
    };
    let mut placed: Vec<(f64, StrategyKind, bool, Vec<NodeLayout>)> = Vec::new();
    for strat in candidates {
        let placements: &[bool] = if config.race_structure_variants
            && !config.classic_placement
            && strat != StrategyKind::Layered
            && has_classic_placement(strat)
        {
            &[false, true]
        } else {
            &[config.classic_placement]
        };
        for &classic_placement in placements {
            let cfg = if classic_placement { &classic } else { config };
            let nodes = place_document(
                doc,
                node_specs,
                strat,
                cfg,
                &compact::GapOverrides::default(),
            );
            let p_score = scorer::score_placement_only(
                &nodes,
                doc,
                doc.direction,
                config.shaping_aspect_ratio(),
            );
            placed.push((p_score, strat, classic_placement, nodes));
        }
    }
    // Entry indices each view picks: `0` the classic placements' view, `1` the rewritten one's.
    let mut view_picks: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
    for (classic_view, picks) in [true, false].into_iter().zip(view_picks.iter_mut()) {
        let view: Vec<(usize, f64, StrategyKind)> = placed
            .iter()
            .enumerate()
            .filter(|(_, (_, strat, classic_placement, _))| {
                !has_classic_placement(*strat)
                    || *strat == StrategyKind::Layered
                    || *classic_placement == classic_view
                    || config.classic_placement
            })
            .map(|(i, (score, strat, _, _))| (i, *score, *strat))
            .collect();
        *picks = pick_large_race_strategies(view);
    }
    let mut selected: Vec<(StrategyKind, bool, Vec<NodeLayout>, [bool; 2])> = Vec::with_capacity(4);
    for (i, (_, strat, classic_placement, nodes)) in placed.into_iter().enumerate() {
        let in_views = view_picks.each_ref().map(|picks| picks.contains(&i));
        if in_views.contains(&true) {
            selected.push((strat, classic_placement, nodes, in_views));
        }
    }
    selected
}

/// The large race's strategy pick from `(index, placement score, strategy)` entries: the top
/// two by score plus `Layered`, or the top three when `Layered` is among the top two.
fn pick_large_race_strategies(mut view: Vec<(usize, f64, StrategyKind)>) -> Vec<usize> {
    view.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picked: Vec<usize> = view.iter().take(2).map(|e| e.0).collect();
    let rest = view.get(2..).unwrap_or_default();
    let has_layered = view.iter().take(2).any(|e| e.2 == StrategyKind::Layered);
    let third = if has_layered {
        rest.first()
    } else {
        rest.iter()
            .find(|e| e.2 == StrategyKind::Layered)
            .or_else(|| rest.first())
    };
    picked.extend(third.map(|e| e.0));
    picked
}

/// The small-diagram race (at most 40 leaves): every strategy under every race variant, the
/// winner under each hierarchy handling repaired and re-raced, then spacing relief and
/// compaction.
fn race_small(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    config: &LayoutConfig,
    candidates: [StrategyKind; 5],
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> Result<LayoutResult, LayoutError> {
    // Winner per hierarchy and router, with and without the rewritten stress experts; repairs re-race
    // from each, as second place can end up first (`queue_workers`, `0020`).
    let mut slots: [[Option<(f64, LayoutResult, LayoutConfig)>; 4]; 2] = Default::default();
    let mut best: Option<(f64, LayoutResult)> = None;
    // Best drawing and defects per router and view at the requested spacing: each spacing race is
    // gated against its own router's unscaled winner.
    let mut baseline_floor: [[DefectFloor; 2]; 2] = Default::default();
    // Each strategy's best eligible drawings and the variants that drew them.
    let mut finalists: Vec<(StrategyKind, f64, LayoutConfig, LayoutResult)> = Vec::new();
    let variants = config.race_variants();
    let jobs: Vec<(StrategyKind, &LayoutConfig)> = variants
        .iter()
        .filter(|(_, v)| !(v.classic_hierarchy && doc.containers.is_empty()))
        .flat_map(|(_, v)| {
            candidates
                .into_iter()
                .filter(|s| !v.classic_placement || has_classic_placement(*s))
                .map(move |s| (s, v))
        })
        .collect();
    let mut drawn = jobs
        .par_iter()
        .map(|&(s, v)| execute_single_strategy(doc, routing, s, v))
        .collect::<Vec<_>>()
        .into_iter();
    for (is_baseline, variant) in variants.iter().cloned() {
        if variant.classic_hierarchy && doc.containers.is_empty() {
            continue;
        }
        let view_defects = baseline_floor.map(|floor| family_floor(&floor, &variant));
        for strat in candidates {
            if variant.classic_placement && !has_classic_placement(strat) {
                continue;
            }
            let Some(cand) = drawn.next() else {
                continue;
            };
            observe(&variant, cand.0, &cand.1);
            let defects = scorer::defect_vector(&cand.1.nodes, &cand.1.edges);
            let mut eligible_anywhere = false;
            for &view in race_views(strat, &variant) {
                let (Some(slots), Some(floors), Some(&baseline_defects)) = (
                    slots.get_mut(view),
                    baseline_floor.get_mut(view),
                    view_defects.get(view),
                ) else {
                    continue;
                };
                let eligible = is_baseline
                    || baseline_defects.is_none_or(|base| passes_race_gate(defects, base));
                eligible_anywhere |= eligible;
                if eligible
                    && config.same_spacing(&variant)
                    && let Some(floor) = floors.get_mut(usize::from(variant.classic_routing))
                    && floor.is_none_or(|(rank, _)| cand.0 > rank)
                {
                    *floor = Some((cand.0, defects));
                }
                let accepts = |incumbent: Option<&(f64, LayoutResult)>| {
                    if is_baseline {
                        beats_incumbent(&cand, incumbent, false)
                    } else {
                        beats_incumbent_raced(&cand, incumbent, baseline_defects)
                    }
                };
                if accepts(best.as_ref()) {
                    best = Some((cand.0, cand.1.clone()));
                }
                let slot = race_slot(slots, &variant);
                let held = slot
                    .as_ref()
                    .map(|(rank, result, _)| (*rank, result.clone()));
                if accepts(held.as_ref()) {
                    *slot = Some((cand.0, cand.1.clone(), variant.clone()));
                }
            }
            if eligible_anywhere {
                keep_compaction_finalist(&mut finalists, (strat, cand.0, variant.clone(), cand.1));
            }
        }
    }
    // Compact each strategy's best drawings (Klau-Mutzel, on the routed geometry); a tighter
    // drawing that keeps every defect count competes for its hierarchy handling's slot.
    let tight: Vec<_> = finalists
        .par_iter()
        .map(|(_, rank, variant, result)| {
            try_klau_mutzel_compact(doc, (*rank, result.clone()), variant)
        })
        .collect();
    for ((strat, rank, variant, _), compacted) in finalists.iter().zip(tight) {
        if compacted.0 <= *rank {
            continue;
        }
        observe(variant, compacted.0, &compacted.1);
        for &view in race_views(*strat, variant) {
            let (Some(slots), Some(floors)) = (slots.get_mut(view), baseline_floor.get(view))
            else {
                continue;
            };
            let slot = race_slot(slots, variant);
            let held = slot
                .as_ref()
                .map(|(rank, result, _)| (*rank, result.clone()));
            if beats_incumbent_raced(&compacted, held.as_ref(), family_floor(floors, variant)) {
                *slot = Some((compacted.0, compacted.1.clone(), variant.clone()));
            }
        }
    }
    // Each view's slots are repaired and re-raced with branch rows, a slot both views agree on
    // once, and each view keeps its own winner.
    let mut followed: Vec<(u64, StrategyKind, LayoutResult)> = Vec::new();
    let mut winners: [Option<(LayoutResult, LayoutConfig)>; 2] = [None, None];
    for (view_slots, view_winner) in slots.into_iter().zip(winners.iter_mut()) {
        for (rank, result, winning_config) in view_slots.into_iter().flatten() {
            let key = (rank.to_bits(), result.winning_strategy);
            let raced = if let Some((_, _, done)) =
                followed.iter().find(|(r, s, _)| (*r, *s) == key)
            {
                done.clone()
            } else {
                let base = repair_detours(doc, routing, &winning_config, (rank, result), observe);
                let raced = race_branch_rows(doc, routing, config, &winning_config, base, observe);
                followed.push((key.0, key.1, raced.clone()));
                raced
            };
            if view_winner
                .as_ref()
                .is_none_or(|(w, _)| raced.portfolio_score > w.portfolio_score)
            {
                *view_winner = Some((raced, winning_config));
            }
        }
    }
    finalists.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut roomier: Vec<(StrategyKind, f64, bool, bool)> = Vec::new();
    for (strat, rank, variant, _) in &finalists {
        let key = (variant.classic_hierarchy, variant.classic_routing);
        if !roomier
            .iter()
            .any(|(s, _, h, r)| s == strat && (*h, *r) == key)
        {
            roomier.push((*strat, *rank, key.0, key.1));
        }
    }
    finish_view_winners(doc, routing, config, &roomier, winners, observe)
        .ok_or_else(LayoutError::no_candidate)
}

/// Run the roomier race and the final compaction from each view's winner (`[classic, full]`)
/// and keep the best-ranked result: a roomier drawing that only wins once compacted is lost if a
/// rewritten expert's drawing outranks it first (`0020`).
fn finish_view_winners(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    config: &LayoutConfig,
    roomier: &[(StrategyKind, f64, bool, bool)],
    winners: [Option<(LayoutResult, LayoutConfig)>; 2],
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> Option<LayoutResult> {
    let [classic_winner, full_winner] = winners;
    let same_winner = classic_winner
        .as_ref()
        .zip(full_winner.as_ref())
        .is_some_and(|((a, _), (b, _))| {
            a.portfolio_score.to_bits() == b.portfolio_score.to_bits()
                && a.winning_strategy == b.winning_strategy
        });
    let mut finished: Option<LayoutResult> = None;
    for (classic_view, (winner, winning_config)) in classic_winner
        .map(|w| (true, w))
        .into_iter()
        .chain(full_winner.filter(|_| !same_winner).map(|w| (false, w)))
    {
        let roomy = race_roomier(doc, routing, config, roomier, winner, classic_view, observe);
        // The follow-up passes move nodes and reroute, which can open new slack.
        let rank = roomy.portfolio_score;
        let compacted = try_klau_mutzel_compact(doc, (rank, roomy), &winning_config);
        if compacted.0 > rank {
            observe(&winning_config, compacted.0, &compacted.1);
        }
        let done = compacted.1;
        if finished
            .as_ref()
            .is_none_or(|f| done.portfolio_score > f.portfolio_score)
        {
            finished = Some(done);
        }
    }
    finished
}

/// The race slot for one hierarchy handling and router: each pairing gets its own repair,
/// branch-row race and compaction, so neither is judged before its follow-up passes run.
const fn race_slot<'a, T>(
    slots: &'a mut [Option<T>; 4],
    variant: &LayoutConfig,
) -> &'a mut Option<T> {
    let [new_new, new_classic, classic_new, classic_classic] = slots;
    match (variant.classic_hierarchy, variant.classic_routing) {
        (false, false) => new_new,
        (false, true) => new_classic,
        (true, false) => classic_new,
        (true, true) => classic_classic,
    }
}

/// Drawings per strategy kept for compaction after the race. Compaction can only tighten the
/// drawing it is given, and near-tied runners-up often compact where the leader cannot (one more
/// label collision blocks it), so the top two of each strategy are tried rather than the leader
/// alone (`0045`).
const COMPACTION_FINALISTS: usize = 2;

/// Add `entry` to `list`, keeping only the [`COMPACTION_FINALISTS`] best-ranked per strategy,
/// router, and stress placement (so the rewritten experts cannot crowd out the classic ones).
fn keep_compaction_finalist(
    list: &mut Vec<(StrategyKind, f64, LayoutConfig, LayoutResult)>,
    entry: (StrategyKind, f64, LayoutConfig, LayoutResult),
) {
    let key_of = |f: &(StrategyKind, f64, LayoutConfig, LayoutResult)| {
        (f.0, f.2.classic_routing, uses_rewritten_stress(f.0, &f.2))
    };
    let key = key_of(&entry);
    list.push(entry);
    let mut same: Vec<usize> = (0..list.len())
        .filter(|&i| list.get(i).is_some_and(|f| key_of(f) == key))
        .collect();
    same.sort_by(|&a, &b| {
        let rank = |i: usize| list.get(i).map_or(f64::NEG_INFINITY, |f| f.1);
        rank(b).total_cmp(&rank(a)).then(a.cmp(&b))
    });
    let mut drop: Vec<usize> = same.into_iter().skip(COMPACTION_FINALISTS).collect();
    drop.sort_unstable_by(|a, b| b.cmp(a));
    for i in drop {
        list.remove(i);
    }
}

/// Spacing scales tried, roomiest last, by [`race_roomier`].
const ROOMIER_SCALES: [f64; 4] = [1.25, 1.6, 2.0, 2.6];

/// Race roomier spacing. The main race only ever tightens spacing, so a long caption on a short
/// edge can land on a neighbouring node, and a grid or tree that needs air never gets it. Redraw
/// every strategy's best raced variant (`finalists`, by strategy with its hierarchy handling) at
/// [`ROOMIER_SCALES`] of the requested spacing and keep the best-ranked drawing that outranks the
/// winner with no worse severe defects. The ranker charges label collisions by the analyzer's
/// rules, so it weighs a cleared caption against the looser drawing itself; earlier this pass ran
/// only for the winner's strategy when its labels collided and kept the fewest collisions
/// regardless of rank, which overruled the ranker (`0019`) and missed roomier runners-up (`0018`).
/// Only small diagrams take this pass: the large ones are scored too coarsely to tell. In the
/// small race's classic view (`classic_view`) the stress experts are redrawn with their classic
/// placement only.
fn race_roomier(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    config: &LayoutConfig,
    finalists: &[(StrategyKind, f64, bool, bool)],
    winner: LayoutResult,
    classic_view: bool,
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> LayoutResult {
    if config.strategy != StrategyKind::Auto || doc.pinned_node_count() > 0 {
        return winner;
    }
    let original = scorer::defect_vector(&winner.nodes, &winner.edges);
    let rewritten = LayoutConfig {
        classic_placement: false,
        ..config.clone()
    };
    let mut best: Option<(f64, LayoutResult)> = None;
    let mut jobs: Vec<(StrategyKind, LayoutConfig)> = Vec::new();
    for &(strategy, _, classic_hierarchy, classic_routing) in finalists {
        let placements: &[bool] = if classic_view && uses_rewritten_stress(strategy, &rewritten) {
            &[true]
        } else if has_classic_placement(strategy)
            && config.race_structure_variants
            && !config.classic_placement
        {
            &[false, true]
        } else {
            &[config.classic_placement]
        };
        for (scale, &classic_placement) in ROOMIER_SCALES
            .into_iter()
            .flat_map(|scale| placements.iter().map(move |c| (scale, c)))
        {
            let variant = LayoutConfig {
                classic_placement,
                classic_hierarchy,
                classic_routing,
                ..config.with_spacing_scale(scale)
            };
            jobs.push((strategy, variant));
        }
    }
    let drawn: Vec<_> = jobs
        .par_iter()
        .map(|(s, v)| execute_single_strategy(doc, routing, *s, v))
        .collect();
    for ((_, variant), cand) in jobs.iter().zip(drawn) {
        observe(variant, cand.0, &cand.1);
        let found = scorer::defect_vector(&cand.1.nodes, &cand.1.edges);
        let no_worse =
            found[0] <= original[0] && found[1] <= original[1] && found[2] <= original[2];
        let to_beat = best
            .as_ref()
            .map_or(winner.portfolio_score, |(rank, _)| *rank);
        if no_worse && cand.0 > to_beat {
            best = Some(cand);
        }
    }
    best.map_or(winner, |(_, result)| result)
}

/// A router's best-ranked unscaled drawing in the small race, with its defect vector.
type DefectFloor = Option<(f64, [usize; 4])>;

/// The defects of the unraced winner of `variant`'s router, which its raced variants are gated
/// against.
fn family_floor(floors: &[DefectFloor; 2], variant: &LayoutConfig) -> Option<[usize; 4]> {
    floors
        .get(usize::from(variant.classic_routing))
        .copied()
        .flatten()
        .map(|(_, defects)| defects)
}

/// Whether a race candidate satisfies the portfolio defect gate against the unraced
/// `baseline_defects`: no leaf overlaps, no edge through a node, and no more collinear runs than
/// the baseline (tighter spacing stacks wires, which the race BDD forbids). Label collisions are
/// left to the ranker, which charges them by the analyzer's rules; gating them overruled the
/// ranker and kept drawings the analyzer and the blind review both scored lower (`0049`). Canvas
/// growth is left to the ranker too: a cap at `1.5x` the unraced winner's area blocked raced
/// drawings far better than a cramped unraced one (`0032` `40.3 -> 24.5`, `0038`, `0050`).
const fn passes_race_gate(cand_defects: [usize; 4], baseline_defects: [usize; 4]) -> bool {
    cand_defects[0] == 0 && cand_defects[1] == 0 && cand_defects[2] <= baseline_defects[2]
}

/// Whether a raced variant `cand` should replace `best`: it must rank higher and pass the race
/// gate ([`passes_race_gate`]) against the unraced `baseline_defects`.
fn beats_incumbent_raced(
    cand: &(f64, LayoutResult),
    best: Option<&(f64, LayoutResult)>,
    baseline_defects: Option<[usize; 4]>,
) -> bool {
    let Some((best_rank, _)) = best else {
        return true;
    };
    cand.0 > *best_rank
        && baseline_defects.is_none_or(|base| {
            passes_race_gate(scorer::defect_vector(&cand.1.nodes, &cand.1.edges), base)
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
    routing: &Routing<'_>,
    strategy: StrategyKind,
    config: &LayoutConfig,
) -> (f64, LayoutResult) {
    const REPAIR_PASSES: usize = 2;
    let mut gaps = compact::GapOverrides::default();
    let route = |gaps: &compact::GapOverrides, fallback: bool| {
        let nodes = place_document(doc, routing.specs, strategy, config, gaps);
        finish_routing(doc, routing, strategy, nodes, config, fallback)
    };
    if !config.pack_blocks {
        return route(&gaps, true);
    }

    // Repair passes search on standard routes, since the hardened fallback hides the hits they widen
    // for; only the final packing uses the fallback.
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
    routing: &Routing<'_>,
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
            let Some(spec) = routing.specs.get(&moving.node_id) else {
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
                        let elev = if n.is_container {
                            n.style.elevation.unwrap_or(0.0).max(0.0)
                        } else {
                            0.0
                        };
                        let margin = if elev > 0.0 {
                            config.node_spacing * 0.45
                        } else {
                            config.pack_channel
                        };
                        n.id != node.id
                            && n.parent_id == node.parent_id
                            && rect.overlaps_with_margin(elevated_bbox(n), margin)
                    })
                {
                    continue;
                }
                let mut nodes = base.nodes.clone();
                let Some(n) = nodes.get_mut(index) else {
                    continue;
                };
                n.bbox = rect;
                let trial =
                    finish_routing_result(doc, routing, base.winning_strategy, nodes, config);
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
    routing: &Routing<'_>,
    config: &LayoutConfig,
    winning_config: &LayoutConfig,
    base: LayoutResult,
    observe: &mut impl FnMut(&LayoutConfig, f64, &LayoutResult),
) -> LayoutResult {
    if !config.race_structure_variants
        || (doc.containers.is_empty() && doc.root_nodes.len() < 4)
        || doc.pinned_node_count() != 0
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
            classic_hierarchy: winning_config.classic_hierarchy,
            classic_routing: winning_config.classic_routing,
            ..config.with_spacing_scale(scale)
        };
        for clear_header in [false, true] {
            let Some(trial_doc) =
                branches::trial_document(doc, &incumbent.1, &variant, clear_header)
            else {
                continue;
            };
            // Cached drawings belong to one document, and this is another.
            let trial_routing = Routing::new(routing.specs);
            for strat in [
                Some(strategy),
                (strategy != StrategyKind::Layered).then_some(StrategyKind::Layered),
            ]
            .into_iter()
            .flatten()
            {
                let trial = execute_single_strategy(&trial_doc, &trial_routing, strat, &variant);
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
    border_plans: &[hierarchy::EdgeBorderPlan],
    fallback: bool,
) -> Vec<EdgeLayout> {
    let route = |mode| {
        routing::with_routing_mode(mode, || {
            let mut edges =
                routing::route_edges_with_border_ports(nodes, ports, edge_specs, border_plans);
            routing::enforce_min_arrow_runs(&mut edges, nodes, routing::MIN_ARROW_RUN);
            routing::clear_header_lanes(&mut edges, nodes);
            edges
        })
    };
    let standard = route(routing::RoutingMode::Standard);
    let standard_hits = scorer::defect_vector(nodes, &standard)[1];
    if standard_hits == 0 || !fallback {
        return standard;
    }
    let hardened = route(routing::RoutingMode::Hardened);
    if scorer::defect_vector(nodes, &hardened)[1] < standard_hits {
        hardened
    } else {
        standard
    }
}

fn short_arrow_runs(edges: &[EdgeLayout]) -> usize {
    let seg_len = |a: Point, b: Point| a.manhattan(b);
    let mut short = 0_usize;
    for edge in edges {
        let n = edge.polyline.len();
        if n < 2 {
            continue;
        }
        if edge.directed
            && let (Some(&a), Some(&b)) = (
                edge.polyline.get(n.saturating_sub(2)),
                edge.polyline.get(n.saturating_sub(1)),
            )
            && seg_len(a, b) < routing::MIN_ARROW_RUN
        {
            short = short.saturating_add(1);
        }
        if edge.bidirectional
            && let (Some(&a), Some(&b)) = (edge.polyline.first(), edge.polyline.get(1))
            && seg_len(a, b) < routing::MIN_ARROW_RUN
        {
            short = short.saturating_add(1);
        }
    }
    short
}

#[derive(Clone, Copy)]
struct CompactBaseline {
    defects: [usize; 4],
    cross: usize,
    short: usize,
    rank: f64,
}

fn try_klau_mutzel_axes(
    doc: &GraphDocument,
    base: &LayoutResult,
    config: &LayoutConfig,
    axes: &[bool],
    baseline: CompactBaseline,
) -> Option<(f64, LayoutResult)> {
    let (mut c_nodes, mut c_ports, mut c_edges) =
        routing::with_classic_routing(config.classic_routing, || {
            compact::klau_mutzel::compact_routed_layout_axes(
                doc,
                &base.nodes,
                &base.ports,
                &base.edges,
                config,
                axes,
            )
        })?;
    let canvas = normalize_canvas(&mut c_nodes, &mut c_ports, &mut c_edges);

    let c_defects = scorer::defect_vector(&c_nodes, &c_edges);
    let c_cross = scorer::crossings(&c_edges);
    let c_short = short_arrow_runs(&c_edges);
    let c_rank = scorer::rank_routed_candidate(
        &c_nodes,
        &c_edges,
        doc.direction,
        config.target_aspect_ratio,
    );
    if c_defects[0] <= baseline.defects[0]
        && c_defects[1] <= baseline.defects[1]
        && c_defects[2] <= baseline.defects[2]
        && c_defects[3] <= baseline.defects[3]
        && c_cross <= baseline.cross
        && c_short <= baseline.short
        && c_rank > baseline.rank
    {
        return Some((
            c_rank,
            LayoutResult {
                winning_strategy: base.winning_strategy,
                canvas,
                nodes: c_nodes,
                ports: c_ports,
                edges: c_edges,
                portfolio_score: c_rank.clamp(0.0, 100.0),
            },
        ));
    }
    None
}

fn try_klau_mutzel_compact(
    doc: &GraphDocument,
    base: (f64, LayoutResult),
    config: &LayoutConfig,
) -> (f64, LayoutResult) {
    let baseline = CompactBaseline {
        defects: scorer::defect_vector(&base.1.nodes, &base.1.edges),
        cross: scorer::crossings(&base.1.edges),
        short: short_arrow_runs(&base.1.edges),
        rank: scorer::rank_routed_candidate(
            &base.1.nodes,
            &base.1.edges,
            doc.direction,
            config.target_aspect_ratio,
        ),
    };
    if let Some(both) = try_klau_mutzel_axes(doc, &base.1, config, &[true, false], baseline) {
        return both;
    }
    let x_only = try_klau_mutzel_axes(doc, &base.1, config, &[true], baseline);
    let y_only = try_klau_mutzel_axes(doc, &base.1, config, &[false], baseline);
    match (x_only, y_only) {
        (Some(x), Some(y)) => {
            if x.0 >= y.0 {
                x
            } else {
                y
            }
        }
        (Some(x), None) => x,
        (None, Some(y)) => y,
        (None, None) => base,
    }
}

fn finish_routing_result(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    strategy: StrategyKind,
    nodes: Vec<NodeLayout>,
    config: &LayoutConfig,
) -> (f64, LayoutResult) {
    finish_routing(doc, routing, strategy, nodes, config, true)
}

/// Route `nodes` and rank the drawing; `fallback` allows [`route_with_fallback`]'s hardened
/// router, otherwise only the standard routes are drawn.
fn finish_routing(
    doc: &GraphDocument,
    routing: &Routing<'_>,
    strategy: StrategyKind,
    mut nodes: Vec<NodeLayout>,
    config: &LayoutConfig,
    fallback: bool,
) -> (f64, LayoutResult) {
    shift_into_outer_margin(&mut nodes, 24.0);
    // Everything below depends only on these and the document. Floats print exactly, so equal
    // keys mean equal inputs.
    let key = format!(
        "{:?}",
        (
            config.classic_hierarchy,
            config.classic_routing,
            fallback,
            config.target_aspect_ratio,
            &nodes
        )
    );
    let (rank, mut result) = routing.get_or_route(key, || {
        route_and_rank(doc, routing.specs, strategy, nodes, config, fallback)
    });
    result.winning_strategy = strategy;
    (rank, result)
}

/// The uncached body of [`finish_routing`]; `nodes` are already inside the outer margin.
fn route_and_rank(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    mut nodes: Vec<NodeLayout>,
    config: &LayoutConfig,
    fallback: bool,
) -> (f64, LayoutResult) {
    let mut ports = routing::place_ports(node_specs, &nodes);
    let border_plans = if config.classic_hierarchy {
        vec![hierarchy::EdgeBorderPlan::default(); doc.edges.len()]
    } else {
        hierarchy::assign_container_border_ports(&nodes, &doc.edges)
    };
    let mut edges = routing::with_classic_routing(config.classic_routing, || {
        route_with_fallback(&nodes, &ports, &doc.edges, &border_plans, fallback)
    });

    let canvas = normalize_canvas(&mut nodes, &mut ports, &mut edges);
    let rank =
        scorer::rank_routed_candidate(&nodes, &edges, doc.direction, config.target_aspect_ratio);
    let portfolio_score = rank.clamp(0.0, 100.0);
    (
        rank,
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

fn normalize_canvas(
    nodes: &mut [NodeLayout],
    ports: &mut [PortLayout],
    edges: &mut [EdgeLayout],
) -> Rect {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for n in nodes.iter() {
        min_x = min_x.min(n.bbox.x);
        min_y = min_y.min(n.bbox.y);
        max_x = max_x.max(n.bbox.right());
        max_y = max_y.max(n.bbox.bottom());
    }
    for e in edges.iter() {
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

    if min_x.is_finite() {
        let pad = 24.0;
        let shift_x = if min_x < pad { pad - min_x } else { 0.0 };
        let shift_y = if min_y < pad { pad - min_y } else { 0.0 };
        if shift_x > 0.0 || shift_y > 0.0 {
            for n in nodes {
                n.bbox.x += shift_x;
                n.bbox.y += shift_y;
            }
            for p in ports {
                p.position.x += shift_x;
                p.position.y += shift_y;
            }
            for e in edges {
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
    }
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

/// Place `doc` with `strategy`. For the stress experts [`LayoutConfig::classic_placement`]
/// selects their classic placement (see `stress_classic`) alone: any layered scope inside them
/// keeps the audited layered placement, as it had before the feedback-aware rewrite.
fn place_document(
    doc: &GraphDocument,
    node_specs: &BTreeMap<String, &NodeSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
    gaps: &compact::GapOverrides,
) -> Vec<NodeLayout> {
    let classic_stress = config.classic_placement
        && matches!(
            strategy,
            StrategyKind::ConstrainedStress | StrategyKind::HolaArcol
        );
    if classic_stress {
        let config = LayoutConfig {
            classic_placement: false,
            ..config.clone()
        };
        stress_classic::with_classic_stress(true, || {
            place_document_with(doc, node_specs, strategy, &config, gaps)
        })
    } else {
        stress_classic::with_classic_stress(false, || {
            place_document_with(doc, node_specs, strategy, config, gaps)
        })
    }
}

fn place_document_with(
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
    if config.classic_hierarchy {
        hierarchy_classic::refine_containers_top_down(doc, &mut nodes, config);
    } else {
        hierarchy::refine_hierarchy_ordering(doc, &mut nodes, config);
    }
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

fn collect_container_subtree_ids<'a>(
    container: &'a ContainerSpec,
    out: &mut std::collections::BTreeSet<&'a str>,
) {
    out.insert(container.id.as_str());
    for node in &container.nodes {
        out.insert(node.id.as_str());
    }
    for sub in &container.containers {
        collect_container_subtree_ids(sub, out);
    }
}

fn count_container_border_edges(
    container: &ContainerSpec,
    all_edges: &[crate::ir::EdgeSpec],
) -> usize {
    let mut inside = std::collections::BTreeSet::new();
    collect_container_subtree_ids(container, &mut inside);
    all_edges
        .iter()
        .filter(|e| {
            inside.contains(e.source.node_id.as_str()) != inside.contains(e.target.node_id.as_str())
        })
        .count()
}

/// The room a container keeps around its children, and the smallest size it is drawn at.
#[derive(Debug, Clone, Copy)]
struct ContainerBox {
    side_pad: f64,
    top_pad: f64,
    vertical_pad: f64,
    header: f64,
    footer: f64,
    min_width: f64,
    min_height: f64,
}

impl ContainerBox {
    const fn left(&self) -> f64 {
        self.side_pad
    }

    fn top(&self) -> f64 {
        self.header + self.top_pad
    }

    const fn right(&self) -> f64 {
        self.side_pad
    }

    fn bottom(&self) -> f64 {
        self.vertical_pad - self.top_pad + self.footer
    }

    /// The container's size around content of `width` by `height`.
    fn around(&self, width: f64, height: f64) -> (f64, f64) {
        (
            (width + self.side_pad * 2.0).max(self.min_width),
            (height + self.header + self.vertical_pad + self.footer).max(self.min_height),
        )
    }
}

fn container_box(
    container: &ContainerSpec,
    config: &LayoutConfig,
    all_edges: &[crate::ir::EdgeSpec],
) -> ContainerBox {
    let is_diagram_mode =
        config.container_footer_height <= 1e-6 && config.container_header_height > 1e-6;
    let clean_label = sizing::clean_display_text(crate::ir::NodeShape::Text, &container.label);
    let (label_w, label_h) = sizing::estimate_text_box(&clean_label, 14.0);
    let child_count = container
        .nodes
        .len()
        .saturating_add(container.containers.len());
    let border_edges = if is_diagram_mode && child_count <= 1 {
        count_container_border_edges(container, all_edges)
    } else {
        usize::MAX
    };
    let (side_pad, top_pad, vertical_pad, header_h, min_w, min_box_w, min_box_h) =
        if is_diagram_mode && child_count <= 1 && border_edges <= 2 {
            let side_pad = (14.0 + 1.5 * border_edges.to_f64()).min(config.container_padding);
            let header_h = if container.label.is_empty() {
                10.0
            } else {
                (label_h + 14.0)
                    .max(30.0)
                    .min(config.container_header_height.max(label_h + 14.0))
            };
            let top_pad = (side_pad * 0.45).clamp(10.0, config.container_padding * 0.5);
            let bottom_pad = side_pad.clamp(14.0, config.container_padding);
            let min_w = label_w + side_pad * 2.0 + 12.0;
            (
                side_pad,
                top_pad,
                top_pad + bottom_pad,
                header_h,
                min_w,
                120.0,
                76.0,
            )
        } else {
            let pad = config.container_padding;
            let header_h = if container.label.is_empty() {
                12.0
            } else {
                config.container_header_height.max(label_h + 14.0)
            };
            let min_w = label_w + pad * 2.0 + 16.0;
            (pad, pad * 0.5, pad * 2.0, header_h, min_w, 140.0, 88.0)
        };

    ContainerBox {
        side_pad,
        top_pad,
        vertical_pad,
        header: header_h,
        footer: config.container_footer_height,
        min_width: min_w.max(min_box_w),
        min_height: min_box_h,
    }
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

    let room = container_box(container, config, all_edges);
    let (total_w, total_h) = room.around(solved.width, solved.height);

    for node in &mut solved.nodes {
        node.bbox.x += room.side_pad;
        node.bbox.y += room.header + room.top_pad;
    }

    let mut out = Vec::with_capacity(solved.nodes.len().saturating_add(1));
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

/// Floor footprint of `node`, including the hanging right and front walls of an elevated
/// container (`style.elevation > 0`).
pub(crate) fn elevated_bbox(node: &NodeLayout) -> Rect {
    let elev = if node.is_container {
        node.style.elevation.unwrap_or(0.0).max(0.0)
    } else {
        0.0
    };
    Rect::new(
        node.bbox.x,
        node.bbox.y,
        node.bbox.width + elev,
        node.bbox.height + elev,
    )
}

struct SiblingItem {
    id: String,
    width: f64,
    height: f64,
    apron: f64,
    pinned: Option<PinnedPosition>,
    is_virtual: bool,
    descendants: Vec<NodeLayout>,
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "recursive scope carries parent, children, 2D flip allowance, and layout parameters, \
              and runs each placement pass over them in turn"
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
    let mut siblings = Vec::with_capacity(
        leaf_nodes
            .len()
            .saturating_add(child_containers.len())
            .saturating_add(2),
    );

    for leaf in leaf_nodes {
        let (w, h) = if config.classic_routing {
            sizing::compute_node_size(leaf)
        } else {
            sizing::compute_node_size_for_edges(leaf, all_edges, direction)
        };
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
            apron: 0.0,
            pinned: leaf.pinned,
            is_virtual: false,
            descendants: vec![nl],
        });
    }

    for cont in child_containers {
        let sub = solve_container(
            cont, parent_id, direction, strategy, config, gaps, all_edges, node_specs,
        );
        let elev = cont.style.elevation.unwrap_or(0.0).max(0.0);
        let apron = (elev * 0.9).min(28.0);
        siblings.push(SiblingItem {
            id: cont.id.clone(),
            width: sub.width + elev + apron,
            height: sub.height + elev + apron,
            apron,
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
    if let Some(pid) = parent_id
        && !has_pins
        && grid.is_none()
        && strategy != StrategyKind::GridPack
    {
        if config.classic_hierarchy {
            hierarchy_classic::append_virtual_boundary_anchors(
                &mut siblings,
                &mut local_edges,
                all_edges,
            );
        } else {
            append_virtual_boundary_anchors(pid, &mut siblings, &mut local_edges, all_edges);
        }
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
    try_macro_layered_composition(
        &siblings,
        &local_edges,
        direction,
        allow_2d_flip,
        grid,
        strategy,
        config,
        !child_containers.is_empty()
            && !has_pins
            && grid.is_none()
            && (2..=12).contains(&real_count),
        &mut origins,
        &mut placed_dir,
    );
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
        max_x = max_x.max(pt.x + sib.width - sib.apron);
        max_y = max_y.max(pt.y + sib.height - sib.apron);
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

#[expect(
    clippy::too_many_arguments,
    reason = "macro composition compares layered candidates against severely elongated placements"
)]
fn try_macro_layered_composition(
    siblings: &[SiblingItem],
    local_edges: &[PlaceEdge],
    direction: FlowDirection,
    allow_2d_flip: bool,
    grid: Option<crate::ir::GridSpec>,
    strategy: StrategyKind,
    config: &LayoutConfig,
    eligible: bool,
    origins: &mut Vec<Point>,
    placed_dir: &mut FlowDirection,
) {
    if !eligible
        || !matches!(
            strategy,
            StrategyKind::ConstrainedStress | StrategyKind::HolaArcol
        )
    {
        return;
    }
    let aspect_of = |pts: &[Point]| -> f64 {
        let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
        let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (sib, pt) in siblings.iter().zip(pts.iter()) {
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
        (w / h).max(h / w)
    };
    let cur_ar = aspect_of(origins);
    if cur_ar <= 2.2 {
        return;
    }
    let ortho_dir = match direction {
        FlowDirection::Down | FlowDirection::Up => FlowDirection::Right,
        FlowDirection::Right | FlowDirection::Left => FlowDirection::Down,
    };
    let dirs = if allow_2d_flip {
        vec![direction, ortho_dir]
    } else {
        vec![direction]
    };
    let mut best_cand: Option<(f64, Vec<Point>, FlowDirection)> = None;
    for cand_dir in dirs {
        let cand_origins = place_siblings(
            siblings,
            local_edges,
            cand_dir,
            grid,
            StrategyKind::Layered,
            config,
        );
        let cand_ar = aspect_of(&cand_origins);
        if cand_ar < cur_ar * 0.75
            && cand_ar <= 2.2
            && best_cand.as_ref().is_none_or(|(ar, _, _)| cand_ar < *ar)
        {
            best_cand = Some((cand_ar, cand_origins, cand_dir));
        }
    }
    if let Some((_, best_origins, best_dir)) = best_cand {
        *origins = best_origins;
        *placed_dir = best_dir;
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
        max_x = max_x.max(pt.x + sib.width - sib.apron);
        max_y = max_y.max(pt.y + sib.height - sib.apron);
    }
    let w = (max_x - min_x).max(1.0);
    let h = (max_y - min_y).max(1.0);
    let ar = (w / h).max(h / w);
    let ar_cost = ((ar / 1.45).det_ln().max(0.0)) * 3.2;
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
        internal_dir = internal_dir.saturating_add(1);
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
            aligned = aligned.saturating_add(1);
        }
    }
    let misalign_cost = if internal_dir == 0 {
        0.0
    } else {
        let ratio = aligned.to_f64() / internal_dir.to_f64();
        (1.0 - ratio) * 1.5
    };

    ar_cost + size_cost + misalign_cost
}

fn external_peer_key(scope_parent: &str, ext_id: &str) -> String {
    let scope_segs: Vec<&str> = scope_parent.split('.').collect();
    let ext_segs: Vec<&str> = ext_id.split('.').collect();
    let mut k = 0_usize;
    while k < scope_segs.len() && k < ext_segs.len() && scope_segs.get(k) == ext_segs.get(k) {
        k = k.saturating_add(1);
    }
    ext_segs
        .get(..=k)
        .filter(|_| k < ext_segs.len())
        .map_or_else(|| ext_id.to_owned(), |prefix| prefix.join("."))
}

fn append_virtual_boundary_anchors(
    scope_parent: &str,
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

    // Group external endpoints by nearest divergent ancestor below LCA (capped at top 6 by degree).
    let mut raw_links: Vec<(bool, usize, String)> = Vec::new();
    let mut counts: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for edge in all_edges {
        let s_in = inside_map.get(edge.source.node_id.as_str()).copied();
        let d_in = inside_map.get(edge.target.node_id.as_str()).copied();
        match (s_in, d_in) {
            (None, Some(dst_idx)) => {
                if edge.source.node_id == scope_parent {
                    continue;
                }
                let peer = external_peer_key(scope_parent, &edge.source.node_id);
                {
                    let slot = &mut *counts.entry((true, peer.clone())).or_insert(0);
                    *slot = slot.saturating_add(1);
                };
                raw_links.push((true, dst_idx, peer));
            }
            (Some(src_idx), None) => {
                if edge.target.node_id == scope_parent {
                    continue;
                }
                let peer = external_peer_key(scope_parent, &edge.target.node_id);
                {
                    let slot = &mut *counts.entry((false, peer.clone())).or_insert(0);
                    *slot = slot.saturating_add(1);
                };
                raw_links.push((false, src_idx, peer));
            }
            _ => {}
        }
    }

    let mut ranked: Vec<(usize, bool, String)> = counts
        .into_iter()
        .map(|((is_in, peer), cnt)| (cnt, is_in, peer))
        .collect();
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let base_len = siblings.len();
    let mut anchors: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for (_, is_in, peer) in ranked.into_iter().take(6) {
        let idx = base_len.saturating_add(anchors.len());
        let prefix = if is_in { "__virt_in_" } else { "__virt_out_" };
        siblings.push(SiblingItem {
            id: format!("{prefix}{peer}"),
            width: 1.0,
            height: 1.0,
            apron: 0.0,
            pinned: None,
            is_virtual: true,
            descendants: Vec::new(),
        });
        anchors.insert((is_in, peer), idx);
    }

    for (is_in, internal_idx, peer) in raw_links {
        let Some(&anchor_idx) = anchors.get(&(is_in, peer)) else {
            continue;
        };
        if is_in {
            local_edges.push(PlaceEdge::new(anchor_idx, internal_idx, true));
        } else {
            local_edges.push(PlaceEdge::new(internal_idx, anchor_idx, true));
        }
    }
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

/// Whether `strategy` under `variant` runs the feedback-aware stress rewrite rather than the
/// classic stress placement (see `stress_classic`).
const fn uses_rewritten_stress(strategy: StrategyKind, variant: &LayoutConfig) -> bool {
    matches!(
        strategy,
        StrategyKind::ConstrainedStress | StrategyKind::HolaArcol
    ) && !variant.classic_placement
}

/// The small race's views a candidate competes in: `0` holds every candidate but the rewritten
/// stress experts, `1` holds every candidate.
const fn race_views(strategy: StrategyKind, variant: &LayoutConfig) -> &'static [usize] {
    if uses_rewritten_stress(strategy, variant) {
        &[1]
    } else {
        &[0, 1]
    }
}

/// Whether `strategy` keeps a classic placement for [`LayoutConfig::classic_placement`] to race.
const fn has_classic_placement(strategy: StrategyKind) -> bool {
    matches!(
        strategy,
        StrategyKind::Layered | StrategyKind::ConstrainedStress | StrategyKind::HolaArcol
    )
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
                config.shaping_aspect_ratio(),
                config.simplex_layering,
            )
        }
        StrategyKind::Auto | StrategyKind::Layered => layered::layout_layered(
            items,
            edges,
            direction,
            config.node_spacing,
            config.layer_spacing,
            config.shaping_aspect_ratio(),
            config.simplex_layering,
        ),
        StrategyKind::OrthoTree => tree::layout_ortho_tree(
            items,
            edges,
            direction,
            config.shaping_aspect_ratio(),
            config.node_spacing,
            config.layer_spacing,
        ),
        StrategyKind::GridPack => grid::layout_grid_pack(
            items,
            edges,
            grid,
            config.shaping_aspect_ratio(),
            direction,
            config.node_spacing,
        ),
        StrategyKind::ConstrainedStress if stress_classic::active() => {
            stress_classic::layout_constrained_stress(
                items,
                edges,
                direction,
                config.shaping_aspect_ratio(),
                config.node_spacing,
            )
        }
        StrategyKind::HolaArcol if stress_classic::active() => stress_classic::layout_hola_arcol(
            items,
            edges,
            direction,
            config.shaping_aspect_ratio(),
            config.node_spacing,
        ),
        StrategyKind::ConstrainedStress => stress::layout_constrained_stress(
            items,
            edges,
            direction,
            config.shaping_aspect_ratio(),
            config.node_spacing,
        ),
        StrategyKind::HolaArcol => stress::layout_hola_arcol(
            items,
            edges,
            direction,
            config.shaping_aspect_ratio(),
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
        let x = pin.left.unwrap_or_else(|| order.to_f64() * 160.0);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::NodeShape;

    #[test]
    fn container_compaction_shrinks_nested_single_child_wrappers_preserving_headers() {
        let leaf = NodeSpec {
            id: "outer.inner.leaf".to_owned(),
            label: "pod".to_owned(),
            shape: NodeShape::Rectangle,
            width: Some(100.0),
            height: Some(50.0),
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        let inner = ContainerSpec {
            id: "outer.inner".to_owned(),
            label: "Inner".to_owned(),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: vec![leaf],
            containers: Vec::new(),
        };
        let outer = ContainerSpec {
            id: "outer".to_owned(),
            label: "Outer".to_owned(),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: Vec::new(),
            containers: vec![inner],
        };
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Down,
            root_nodes: Vec::new(),
            containers: vec![outer],
            edges: Vec::new(),
        };

        let result = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .expect("nested single-child container layout succeeds");
        let outer_node = result
            .nodes
            .iter()
            .find(|n| n.id == "outer")
            .expect("outer");
        let inner_node = result
            .nodes
            .iter()
            .find(|n| n.id == "outer.inner")
            .expect("inner");
        let leaf_node = result
            .nodes
            .iter()
            .find(|n| n.id == "outer.inner.leaf")
            .expect("leaf");

        // Compact zero-border wrappers use 14px side padding rather than legacy 28px/level.
        assert!(
            inner_node.bbox.width < 132.0,
            "expected compact inner width < 132, got {:?}",
            inner_node.bbox
        );
        assert!(
            outer_node.bbox.width < 162.0,
            "expected compact outer width < 162, got {:?}",
            outer_node.bbox
        );
        // Header clearance (>= 30px) is strictly preserved above children.
        assert!(
            inner_node.bbox.y >= outer_node.bbox.y + 30.0,
            "inner clipped outer header: outer={:?}, inner={:?}",
            outer_node.bbox,
            inner_node.bbox
        );
        assert!(
            leaf_node.bbox.y >= inner_node.bbox.y + 30.0,
            "leaf clipped inner header: inner={:?}, leaf={:?}",
            inner_node.bbox,
            leaf_node.bbox
        );
    }

    #[test]
    fn race_gate_rejects_severe_defects_and_extra_collinear_runs() {
        assert!(!passes_race_gate([1, 0, 0, 0], [0, 0, 0, 0]));
        assert!(!passes_race_gate([0, 1, 0, 0], [0, 0, 0, 0]));
        assert!(!passes_race_gate([0, 0, 3, 0], [0, 0, 2, 0]));
        // Label collisions are priced by the ranker, not gated.
        assert!(passes_race_gate([0, 0, 1, 2], [0, 0, 1, 0]));
    }
}
