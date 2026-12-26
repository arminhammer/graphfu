//! Multi-objective portfolio candidate scorer aligned with analyzer aesthetics.

use crate::num::Cast as _;
use crate::num::Portable;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::ir::{FlowDirection, GraphDocument, NodeShape, Point, Rect};
use crate::layout::{EdgeLayout, NodeLayout};

/// Fast placement-only heuristic score used when pruning large graphs (`> 40` leaf nodes).
#[must_use]
pub fn score_placement_only(
    nodes: &[NodeLayout],
    doc: &GraphDocument,
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    let by_id: BTreeMap<&str, (usize, &NodeLayout)> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), (i, n)))
        .collect();
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    let mut score = 100.0_f64;

    {
        score -= (count_leaf_overlaps(&leaves).to_f64()) * 28.0;
    }

    let mut consistent = 0_usize;
    let mut directed_total = 0_usize;
    let mut total_manhattan = 0.0_f64;
    let mut segs: Vec<(usize, usize, Point, Point)> = Vec::with_capacity(doc.edges.len());

    for edge in &doc.edges {
        let Some(&(si, src)) = by_id.get(edge.source.node_id.as_str()) else {
            continue;
        };
        let Some(&(di, dst)) = by_id.get(edge.target.node_id.as_str()) else {
            continue;
        };
        let sc = src.bbox.center();
        let dc = dst.bbox.center();
        total_manhattan += sc.manhattan(dc);
        if edge.directed && !edge.bidirectional {
            directed_total = directed_total.saturating_add(1);
            if moves_along_direction(sc, dc, direction) {
                consistent = consistent.saturating_add(1);
            }
        }
        if si != di {
            segs.push((si, di, sc, dc));
        }
    }

    let straight_crossings = count_straight_crossings(&segs);
    {
        let denom_edges = doc.edges.len().max(1).to_f64();
        let cross_pen = (35.0 * (straight_crossings.to_f64() / denom_edges)).min(35.0)
            + straight_crossings.to_f64() * 0.25;
        score -= cross_pen;
    }

    if directed_total > 0 {
        let consistency = consistent.to_f64() / directed_total.to_f64();
        score -= (1.0 - consistency) * 16.0;
    }

    if !doc.edges.is_empty() {
        let mean_len = total_manhattan / doc.edges.len().to_f64();
        score -= (mean_len / 48.0).min(18.0);
    }

    let (cw, ch) = canvas_extent(nodes, &[]);
    score -= aspect_penalty(cw, ch, target_ar) + whitespace_penalty(nodes, &[], &leaves);
    score -= grid_track_penalty(&leaves);
    score
}

fn count_straight_crossings(segs: &[(usize, usize, Point, Point)]) -> usize {
    let mut count = 0_usize;
    for (i, &(sa, da, a1, a2)) in segs.iter().enumerate() {
        let (ax0, ax1) = (a1.x.min(a2.x), a1.x.max(a2.x));
        let (ay0, ay1) = (a1.y.min(a2.y), a1.y.max(a2.y));
        for &(sb, db, b1, b2) in segs.iter().skip(i.saturating_add(1)) {
            if sa == sb || sa == db || da == sb || da == db {
                continue;
            }
            if ax1 <= b1.x.min(b2.x)
                || b1.x.max(b2.x) <= ax0
                || ay1 <= b1.y.min(b2.y)
                || b1.y.max(b2.y) <= ay0
            {
                continue;
            }
            if segments_cross_strict(a1, a2, b1, b2) {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

fn segments_cross_strict(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
    let orient = |p: Point, q: Point, r: Point| -> f64 {
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
    };
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
        && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
}

/// The engine's rank penalties.
///
/// The rank penalties the engine subtracts from `100`, one per readability criterion. Field for
/// field the same criteria as the analyzer's `graphfu_eval::analyzer::score::RankTerms`, computed
/// from the engine's own geometry instead of a rendered SVG.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct RankTerms {
    /// Edge crossings (hop-bridged ones at a fraction).
    pub crossings: f64,
    /// Collinear edge overlaps.
    pub collinear: f64,
    /// Edges cutting through nodes.
    pub edge_node: f64,
    /// Overlapping leaf nodes.
    pub node_overlap: f64,
    /// Label collisions.
    pub labels: f64,
    /// Sharp crossing angles (orthogonal routes cross at right angles).
    pub crossing_angle: f64,
    /// Near-parallel crowded edge pairs.
    pub crowding: f64,
    /// Edges against the flow direction.
    pub flow: f64,
    /// Bends per edge.
    pub bends: f64,
    /// Long or detouring edges.
    pub edge_length: f64,
    /// Nodes off shared tracks.
    pub grid: f64,
    /// Canvas aspect ratio off target.
    pub aspect: f64,
    /// Wasted whitespace, including sparse containers.
    pub whitespace: f64,
    /// Sparse canvas and long edges relative to it.
    pub compactness: f64,
    /// Text too small at viewing size.
    pub legibility: f64,
    /// Stress, neighbourhood preservation and edge-length deviation.
    pub geg: f64,
}

impl RankTerms {
    /// Each term with its name, in the analyzer's order.
    #[must_use]
    pub const fn named(&self) -> [(&'static str, f64); 16] {
        [
            ("crossings", self.crossings),
            ("collinear", self.collinear),
            ("edge_node", self.edge_node),
            ("node_overlap", self.node_overlap),
            ("labels", self.labels),
            ("crossing_angle", self.crossing_angle),
            ("crowding", self.crowding),
            ("flow", self.flow),
            ("bends", self.bends),
            ("edge_length", self.edge_length),
            ("grid", self.grid),
            ("aspect", self.aspect),
            ("whitespace", self.whitespace),
            ("compactness", self.compactness),
            ("legibility", self.legibility),
            ("geg", self.geg),
        ]
    }

    /// The unclamped rank score: `100` minus every term.
    #[must_use]
    pub fn score(&self) -> f64 {
        100.0 - self.named().iter().map(|(_, v)| v).sum::<f64>()
    }
}

/// Unclamped multi-objective ranking score used by `PortfolioEngine` to avoid saturation on large graphs.
#[must_use]
pub fn rank_routed_candidate(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    rank_terms(nodes, edges, direction, target_ar).score()
}

/// The per-criterion penalties behind [`rank_routed_candidate`].
#[must_use]
pub fn rank_terms(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> RankTerms {
    // A `shape: text` node renders as bare text: the analyzer sees a label, not a node.
    let leaves: Vec<&NodeLayout> = nodes
        .iter()
        .filter(|n| !n.is_container && n.shape != NodeShape::Text)
        .collect();
    let mut terms = RankTerms::default();

    {
        terms.node_overlap = (count_leaf_overlaps(&leaves).to_f64()) * 30.0;
    }

    // Judge edge pairs as painted, ending on shape outlines rather than routing anchors (`0045`).
    let painted = crate::svg::attachments::paint_edges(nodes, edges);
    let pair_metrics = count_edge_crossings_and_collinear(&painted);
    // Crossings that the renderer will bridge with a line hop cost a fraction of a real crossing.
    let (real_crossings, bridged) = measure_crossings(nodes, &painted);
    let edge_node_hits = count_edge_node_hits(nodes, edges);
    let label_hits = count_label_defects(nodes, edges);
    // Every text element the renderer emits, as the analyzer counts them: edge labels, node and
    // container titles, and detail rows.
    let label_count = edges
        .iter()
        .filter(|e| e.label.is_some() && e.label_pos.is_some())
        .count()
        .saturating_add(
            nodes
                .iter()
                .map(|n| usize::from(!n.label.is_empty()).saturating_add(n.detail_lines.len()))
                .sum::<usize>(),
        );

    {
        let denom_edges = edges.len().max(1).to_f64();
        let denom_labels = label_count.max(1).to_f64();
        let effective_crossings =
            real_crossings.to_f64() + BRIDGED_CROSSING_WEIGHT * bridged.to_f64();
        // The analyzer's formulas and caps (`graphfu_eval::analyzer::score::compute_rank_terms`).
        let cross_pen = (35.0 * (effective_crossings / denom_edges)).min(35.0);
        let col_pen = (18.0 * (pair_metrics.col_pairs.to_f64() / denom_edges)
            + 3.5 * (pair_metrics.col_pairs.min(3).to_f64()))
        .min(20.0);
        let crowd_pen = (4.0 * (pair_metrics.crowded_pairs.to_f64() / denom_edges)
            + 1.0 * (pair_metrics.crowded_pairs.min(4).to_f64()))
        .min(5.0);
        let edge_node_pen = (22.0 * (edge_node_hits.to_f64() / denom_edges)
            + 6.0 * (edge_node_hits.min(4).to_f64()))
        .min(34.0);
        let label_pen = (14.0 * (label_hits.to_f64() / denom_labels)
            + 2.5 * (label_hits.min(6).to_f64()))
        .min(22.0);
        terms.crossings = cross_pen;
        terms.collinear = col_pen;
        terms.crowding = crowd_pen;
        terms.edge_node = edge_node_pen;
        terms.labels = label_pen;
    }

    let mut total_bends = 0_usize;
    let mut total_len = 0.0_f64;
    let mut detour_sum = 0.0_f64;
    let mut detour_count = 0_usize;

    for edge in edges {
        total_bends = total_bends.saturating_add(count_bends(&edge.polyline));
        let mut edge_len = 0.0_f64;
        for win in edge.polyline.windows(2) {
            if let (Some(&a), Some(&b)) = (win.first(), win.get(1)) {
                edge_len += (b.x - a.x).det_hypot(b.y - a.y);
            }
        }
        total_len += edge_len;
        if let (Some(&first), Some(&last)) = (edge.polyline.first(), edge.polyline.last()) {
            let span = (last.x - first.x).det_hypot(last.y - first.y);
            if span > 1.0 {
                detour_sum += (edge_len / span - 1.0).max(0.0);
                detour_count = detour_count.saturating_add(1);
            }
        }
    }

    if let Some(consistency) = scope_aware_flow_consistency(nodes, edges, direction) {
        terms.flow = (1.0 - consistency) * 12.0;
    }

    if !edges.is_empty() {
        let denom = edges.len().to_f64();
        let mean_bends = total_bends.to_f64() / denom;
        let mean_len = total_len / denom;
        let bend_score = 1.0 / (1.0 + mean_bends / 2.0);
        terms.bends = 6.0 * (1.0 - bend_score);

        let char_size = leaf_characteristic_size(&leaves);
        let mean_detour_excess = if detour_count == 0 {
            0.0
        } else {
            detour_sum / detour_count.to_f64()
        };
        let relative_span = (mean_len / (2.0 * char_size) - 1.0).max(0.0);
        let edge_length_score = 1.0 / (1.0 + 0.5 * mean_detour_excess + 0.5 * relative_span);
        terms.edge_length = 8.0 * (1.0 - edge_length_score);
    }

    let (cw, ch) = canvas_extent(nodes, edges);
    terms.aspect = aspect_penalty(cw, ch, target_ar);
    terms.whitespace = whitespace_penalty(nodes, edges, &leaves);
    terms.grid = grid_track_penalty(&leaves);
    terms.compactness = compactness_penalty(nodes, edges, &leaves);
    terms.legibility = legibility_penalty(nodes, edges, cw, ch);
    terms
}

/// Base line-hop radius assumed when ranking (matches `SvgRenderOptions::edge_hop_radius`).
pub(super) const HOP_RADIUS: f64 = 5.0;
/// Fraction of a real crossing charged for a hop-bridged crossing (matches the analyzer).
const BRIDGED_CROSSING_WEIGHT: f64 = 0.2;
/// Node-area density at which the density term saturates (matches the analyzer).
const TARGET_NODE_AREA_RATIO: f64 = 0.16;
/// Node-area density at which the log-scaled density term reaches zero (matches the analyzer).
const SPARSE_NODE_AREA_RATIO: f64 = 0.025;
/// Weight of the compactness penalty (matches the analyzer).
const COMPACTNESS_WEIGHT: f64 = 18.0;
/// Mean-edge-length / `sqrt(canvas area)` below which the economy term saturates.
const ECONOMY_FLOOR: f64 = 0.12;
/// Ratio span over which the economy term falls from `1.0` to `0.0`.
const ECONOMY_SPAN: f64 = 0.28;
/// Assumed viewport extent (in px) applied symmetrically to both width and height when checking
/// text legibility (matches the analyzer).
const LEGIBILITY_VIEW_EXTENT_PX: f64 = 1200.0;
/// Effective text size (`px`) at which legibility reaches zero (matches the analyzer).
const ILLEGIBLE_TEXT_PX: f64 = 1.0;
/// Effective text size (`px`) at which legibility saturates (matches the analyzer).
const LEGIBLE_TEXT_PX: f64 = 11.0;
/// Rank points lost for illegible text (matches the analyzer).
const LEGIBILITY_WEIGHT: f64 = 25.0;
/// Cells per side of the whitespace occupancy grid (matches the analyzer).
const OCCUPANCY_GRID_DIM: usize = 32;

/// Edge label boxes as the renderer pads them (11.5px text, 6px around).
fn edge_label_boxes(edges: &[EdgeLayout]) -> impl Iterator<Item = Rect> + '_ {
    edges.iter().filter_map(|e| {
        let (lp, lbl) = (e.label_pos?, e.label.as_deref()?);
        let (lw, lh) = super::sizing::estimate_text_box(lbl, 11.5);
        Some(Rect::new(
            lp.x - lw * 0.5 - 6.0,
            lp.y - lh * 0.5 - 6.0,
            lw + 12.0,
            lh + 12.0,
        ))
    })
}

fn canvas_extent(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> (f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for n in nodes {
        x0 = x0.min(n.bbox.x);
        y0 = y0.min(n.bbox.y);
        x1 = x1.max(n.bbox.right());
        y1 = y1.max(n.bbox.bottom());
    }
    for e in edges {
        for p in &e.polyline {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
    }
    for r in edge_label_boxes(edges) {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.right());
        y1 = y1.max(r.bottom());
    }
    if x0 > x1 || y0 > y1 {
        return (160.0, 120.0);
    }
    // The renderer's canvas: content plus a 24px margin each side, at least 160x120.
    (((x1 - x0) + 48.0).max(160.0), ((y1 - y0) + 48.0).max(120.0))
}

fn leaf_characteristic_size(leaves: &[&NodeLayout]) -> f64 {
    let mut sizes: Vec<f64> = leaves
        .iter()
        .filter_map(|n| {
            let area = n.bbox.area();
            (area > 1e-6).then(|| area.sqrt())
        })
        .collect();
    if sizes.is_empty() {
        return 48.0;
    }
    sizes.sort_by(f64::total_cmp);
    sizes
        .get(sizes.len() / 2)
        .copied()
        .unwrap_or(48.0)
        .max(16.0)
}

/// Mirrors the analyzer's legibility: the median rendered text size, scaled to fit a
/// [`LEGIBILITY_VIEW_EXTENT_PX`] view, log-scaled from 1px (illegible) to 11px.
fn legibility_penalty(nodes: &[NodeLayout], edges: &[EdgeLayout], cw: f64, ch: f64) -> f64 {
    let lines = |text: &str| text.replace("\\n", "\n").lines().count().max(1);
    let mut sizes: Vec<f64> = Vec::new();
    for n in nodes.iter().filter(|n| !n.label.is_empty()) {
        if n.is_container {
            sizes.push(13.0);
        } else {
            let font = n.style.font_size.unwrap_or(13.5);
            sizes.extend(std::iter::repeat_n(font, lines(&n.label)));
        }
        sizes.extend(std::iter::repeat_n(11.5, n.detail_lines.len()));
    }
    for label in edges.iter().filter_map(|e| e.label.as_deref()) {
        sizes.extend(std::iter::repeat_n(11.5, lines(label)));
    }
    if sizes.is_empty() {
        return 0.0;
    }
    sizes.sort_by(f64::total_cmp);
    let median = sizes.get(sizes.len() / 2).copied().unwrap_or(13.5);
    let scale = (LEGIBILITY_VIEW_EXTENT_PX / cw.max(ch).max(1.0)).min(1.0);
    let effective = (median * scale).max(1e-6);
    let leg = ((effective / ILLEGIBLE_TEXT_PX).det_ln()
        / (LEGIBLE_TEXT_PX / ILLEGIBLE_TEXT_PX).det_ln())
    .clamp(0.0, 1.0);
    LEGIBILITY_WEIGHT * (1.0 - leg)
}

/// Mirror of the analyzer's `compactness_score` penalty (`18 * (1 - compactness)`), computed from
/// the node/edge extent plus the renderer's outer margin.
fn compactness_penalty(nodes: &[NodeLayout], edges: &[EdgeLayout], leaves: &[&NodeLayout]) -> f64 {
    if leaves.is_empty() {
        return 0.0;
    }
    let (cw, ch) = canvas_extent(nodes, edges);
    let area = cw * ch;
    let mut total_len = 0.0_f64;
    for e in edges {
        total_len += e
            .polyline
            .windows(2)
            .filter_map(|w| {
                let (a, b) = (w.first()?, w.get(1)?);
                Some((b.x - a.x).det_hypot(b.y - a.y))
            })
            .sum::<f64>();
    }
    let leaf_area: f64 = leaves.iter().map(|n| n.bbox.area()).sum();
    let density = ((leaf_area / area).max(1e-9) / SPARSE_NODE_AREA_RATIO).det_ln()
        / (TARGET_NODE_AREA_RATIO / SPARSE_NODE_AREA_RATIO).det_ln();
    let density = density.clamp(0.0, 1.0);
    let economy = if edges.is_empty() {
        1.0
    } else {
        let mean_len = total_len / edges.len().to_f64();
        1.0 - ((mean_len / area.sqrt() - ECONOMY_FLOOR) / ECONOMY_SPAN).clamp(0.0, 1.0)
    };
    COMPACTNESS_WEIGHT * (1.0 - (density * economy).sqrt())
}

/// Hard routing defects in a candidate, by kind: `[leaf overlaps, edges cutting through nodes,
/// collinear edge pairs, estimated label collisions]`.
///
/// Used as a gate (not a weighted term): a denser candidate may only displace a cleaner one if it
/// is no worse in *every* kind, so compactness can neither add defects nor trade one for another.
#[must_use]
pub fn defect_vector(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> [usize; 4] {
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    [
        count_leaf_overlaps(&leaves),
        count_edge_node_hits(nodes, edges),
        count_edge_crossings_and_collinear(&crate::svg::attachments::paint_edges(nodes, edges))
            .col_pairs,
        count_label_defects(nodes, edges),
    ]
}

/// Complete multi-objective score combining topology, geometry, routing, and diagram aesthetics.
#[must_use]
pub fn score_routed_candidate(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    rank_routed_candidate(nodes, edges, direction, target_ar).clamp(0.0, 100.0)
}

fn count_leaf_overlaps(leaves: &[&NodeLayout]) -> usize {
    let mut count = 0_usize;
    for (i, a) in leaves.iter().enumerate() {
        for b in leaves.iter().skip(i.saturating_add(1)) {
            if a.bbox.overlaps_with_margin(b.bbox, -1e-3) {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

fn moves_along_direction(a: Point, b: Point, dir: FlowDirection) -> bool {
    match dir {
        FlowDirection::Down => b.y > a.y + 4.0,
        FlowDirection::Up => b.y < a.y - 4.0,
        FlowDirection::Right => b.x > a.x + 4.0,
        FlowDirection::Left => b.x < a.x - 4.0,
    }
}

struct EdgePairMetrics {
    crossings: usize,
    col_pairs: usize,
    crowded_pairs: usize,
}

fn lca_container_str<'a>(
    parent_of: &BTreeMap<&'a str, Option<&'a str>>,
    src: &str,
    dst: &str,
) -> Option<&'a str> {
    let mut s_anc: Vec<&'a str> = Vec::new();
    let mut cur = parent_of.get(src).copied().flatten();
    for _ in 0..parent_of.len() {
        let Some(p) = cur else {
            break;
        };
        s_anc.push(p);
        cur = parent_of.get(p).copied().flatten();
    }

    let mut cur_t = parent_of.get(dst).copied().flatten();
    for _ in 0..parent_of.len() {
        let Some(p) = cur_t else {
            break;
        };
        if s_anc.contains(&p) {
            return Some(p);
        }
        cur_t = parent_of.get(p).copied().flatten();
    }
    None
}

/// The analyzer's directed-flow consistency (`compute_flow_consistency`): the share of directed
/// edges whose node-center vector points along the flow direction, judged per container scope
/// (a container with two or more internal edges may pick its own orientation), then scaled by how
/// DAG-like the graph is, so a cyclic graph is not charged for back edges it cannot avoid. The
/// root scope uses the document's declared direction.
fn scope_aware_flow_consistency(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
) -> Option<f64> {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let centers: BTreeMap<&str, Point> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.bbox.center()))
        .collect();
    let mut by_scope: BTreeMap<Option<&str>, Vec<(Point, Point)>> = BTreeMap::new();
    let mut directed_pairs: Vec<(&str, &str)> = Vec::new();
    let mut non_self = 0_usize;

    for edge in edges {
        let (src, dst) = (edge.source.node_id.as_str(), edge.target.node_id.as_str());
        if src == dst {
            continue;
        }
        non_self = non_self.saturating_add(1);
        // The analyzer reads any arrowhead as direction, source to target, so a two-headed edge
        // counts as directed there too.
        if !edge.directed && !edge.bidirectional {
            continue;
        }
        let (Some(&first), Some(&last)) = (edge.polyline.first(), edge.polyline.last()) else {
            continue;
        };
        let a = centers.get(src).copied().unwrap_or(first);
        let b = centers.get(dst).copied().unwrap_or(last);
        by_scope
            .entry(lca_container_str(&parent_of, src, dst))
            .or_default()
            .push((a, b));
        directed_pairs.push((src, dst));
    }

    if directed_pairs.is_empty() {
        return None;
    }

    let aligned = |pairs: &[(Point, Point)], dir: FlowDirection| {
        pairs
            .iter()
            .filter(|&&(a, b)| match dir {
                FlowDirection::Down => b.y - a.y > 1.0,
                FlowDirection::Up => a.y - b.y > 1.0,
                FlowDirection::Right => b.x - a.x > 1.0,
                FlowDirection::Left => a.x - b.x > 1.0,
            })
            .count()
    };
    let mut consistent = 0_usize;
    for (scope, pairs) in &by_scope {
        consistent = consistent.saturating_add(if scope.is_some() && pairs.len() >= 2 {
            [
                FlowDirection::Down,
                FlowDirection::Right,
                FlowDirection::Up,
                FlowDirection::Left,
            ]
            .into_iter()
            .map(|dir| aligned(pairs, dir))
            .max()
            .unwrap_or(0)
        } else {
            aligned(pairs, direction)
        });
    }

    {
        let dir_count = directed_pairs.len().to_f64();
        let raw = consistent.to_f64() / dir_count;
        let acyclic_ratio = greedy_forward_edges(&directed_pairs).to_f64() / dir_count;
        let dir_share = dir_count / non_self.max(1).to_f64();
        let dag_likeness = (dir_share * (2.0 * acyclic_ratio - 1.0).max(0.0)).clamp(0.0, 1.0);
        Some((1.0 - dag_likeness * (1.0 - raw)).clamp(0.0, 1.0))
    }
}

/// Edges that point forward in an Eades-Lin-Smyth greedy vertex order (the complement of a
/// small feedback arc set).
fn greedy_forward_edges(pairs: &[(&str, &str)]) -> usize {
    let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
    for &(a, b) in pairs {
        let next = ids.len();
        ids.entry(a).or_insert(next);
        let next = ids.len();
        ids.entry(b).or_insert(next);
    }
    let n = ids.len();
    let edges: Vec<(usize, usize)> = pairs
        .iter()
        .filter_map(|&(a, b)| Some((*ids.get(a)?, *ids.get(b)?)))
        .filter(|(u, v)| u != v)
        .collect();
    let mut active = vec![true; n];
    let degree = |active: &[bool], v: usize| {
        let live = |&&(u, w): &&(usize, usize)| {
            active.get(u).copied().unwrap_or(false) && active.get(w).copied().unwrap_or(false)
        };
        let out = edges.iter().filter(live).filter(|e| e.0 == v).count();
        let inn = edges.iter().filter(live).filter(|e| e.1 == v).count();
        (inn, out)
    };
    let (mut left, mut right) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let mut remaining = n;
    while remaining > 0 {
        let mut removed = true;
        while removed {
            removed = false;
            for v in 0..n {
                if !active.get(v).copied().unwrap_or(false) {
                    continue;
                }
                let (inn, out) = degree(&active, v);
                if out == 0 {
                    right.push(v);
                } else if inn == 0 {
                    left.push(v);
                } else {
                    continue;
                }
                if let Some(slot) = active.get_mut(v) {
                    *slot = false;
                }
                remaining = remaining.saturating_sub(1);
                removed = true;
            }
        }
        if remaining == 0 {
            break;
        }
        let pick = (0..n)
            .filter(|&v| active.get(v).copied().unwrap_or(false))
            .max_by_key(|&v| {
                let (inn, out) = degree(&active, v);
                (
                    out.cast_signed().saturating_sub(inn.cast_signed()),
                    std::cmp::Reverse(v),
                )
            });
        if let Some(v) = pick {
            left.push(v);
            if let Some(slot) = active.get_mut(v) {
                *slot = false;
            }
            remaining = remaining.saturating_sub(1);
        }
    }
    let mut pos = vec![0_usize; n];
    for (i, &v) in left.iter().chain(right.iter().rev()).enumerate() {
        if let Some(slot) = pos.get_mut(v) {
            *slot = i;
        }
    }
    edges
        .iter()
        .filter(|&&(u, v)| pos.get(u) < pos.get(v))
        .count()
}

pub(super) fn crossings(edges: &[EdgeLayout]) -> usize {
    count_edge_crossings_and_collinear(edges).crossings
}

fn lerp_pt(a: Point, b: Point, t: f64) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

fn push_distinct_pt(pts: &mut Vec<Point>, p: Point) {
    if pts.last().is_none_or(|prev| prev.distance(p) > 1e-6) {
        pts.push(p);
    }
}

fn polyline_bbox(points: &[Point]) -> Option<Rect> {
    let xs = points.iter().map(|p| p.x);
    let ys = points.iter().map(|p| p.y);
    let min_x = xs.clone().reduce(f64::min)?;
    let max_x = xs.reduce(f64::max)?;
    let min_y = ys.clone().reduce(f64::min)?;
    let max_y = ys.reduce(f64::max)?;
    Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

fn trim_polyline_ends(points: &[Point], trim_px: f64) -> Vec<Point> {
    let total: f64 = points
        .windows(2)
        .filter_map(|w| Some(w.first()?.distance(*w.get(1)?)))
        .sum();
    if points.len() < 2 || total <= 1e-6 {
        return points.to_vec();
    }
    let cut = trim_px.min(0.15 * total);
    if cut <= 1e-6 {
        return points.to_vec();
    }
    let end_dist = total - cut;
    let mut acc = 0.0;
    let mut trimmed = Vec::with_capacity(points.len());

    for win in points.windows(2) {
        let (Some(&a), Some(&b)) = (win.first(), win.get(1)) else {
            continue;
        };
        let seg_len = a.distance(b);
        if seg_len <= 1e-9 {
            continue;
        }
        let next_acc = acc + seg_len;
        if next_acc <= cut {
            acc = next_acc;
            continue;
        }
        if acc < cut {
            let t0 = (cut - acc) / seg_len;
            push_distinct_pt(&mut trimmed, lerp_pt(a, b, t0));
        } else if trimmed.is_empty() {
            trimmed.push(a);
        }
        if next_acc >= end_dist {
            let t1 = (end_dist - acc) / seg_len;
            push_distinct_pt(&mut trimmed, lerp_pt(a, b, t1));
            break;
        }
        push_distinct_pt(&mut trimmed, b);
        acc = next_acc;
    }

    if trimmed.len() < 2 {
        points.to_vec()
    } else {
        trimmed
    }
}

fn collinear_overlap_len(a1: Point, a2: Point, b1: Point, b2: Point, width_tol: f64) -> f64 {
    const PARALLEL_SIN_EPS: f64 = 0.02;
    const MIN_COLLINEAR_OVERLAP_PX: f64 = 6.0;
    let vax = a2.x - a1.x;
    let vay = a2.y - a1.y;
    let vbx = b2.x - b1.x;
    let vby = b2.y - b1.y;
    let len_a = vax.det_hypot(vay);
    let len_b = vbx.det_hypot(vby);
    if len_a <= 1e-3 || len_b <= 1e-3 {
        return 0.0;
    }
    let uax = vax / len_a;
    let uay = vay / len_a;
    let ubx = vbx / len_b;
    let uby = vby / len_b;
    if (uax * uby - uay * ubx).abs() >= PARALLEL_SIN_EPS {
        return 0.0;
    }
    let perp = ((b1.x - a1.x) * uay - (b1.y - a1.y) * uax).abs();
    if perp > width_tol {
        return 0.0;
    }
    let p0 = (b1.x - a1.x) * uax + (b1.y - a1.y) * uay;
    let p1 = (b2.x - a1.x) * uax + (b2.y - a1.y) * uay;
    let lo = p0.min(p1).max(0.0);
    let hi = p0.max(p1).min(len_a);
    let overlap = (hi - lo).max(0.0);
    if overlap >= MIN_COLLINEAR_OVERLAP_PX {
        overlap
    } else {
        0.0
    }
}

struct DirectedSeg {
    orig_idx: usize,
    p0: Point,
    p1: Point,
    len: f64,
    ux: f64,
    uy: f64,
}

fn directed_segments_from_end(pts: &[Point], from_start: bool) -> Vec<DirectedSeg> {
    let n_segs = pts.len().saturating_sub(1);
    let mut out = Vec::with_capacity(n_segs);
    for k in 0..n_segs {
        let orig_idx = if from_start {
            k
        } else {
            n_segs.saturating_sub(1).saturating_sub(k)
        };
        let (Some(&raw_first), Some(&raw_second)) =
            (pts.get(orig_idx), pts.get(orig_idx.saturating_add(1)))
        else {
            continue;
        };
        let (p0, p1) = if from_start {
            (raw_first, raw_second)
        } else {
            (raw_second, raw_first)
        };
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = dx.det_hypot(dy);
        if len > 1e-6 {
            out.push(DirectedSeg {
                orig_idx,
                p0,
                p1,
                len,
                ux: dx / len,
                uy: dy / len,
            });
        }
    }
    out
}

fn shared_bus_end(a: &EdgeLayout, b: &EdgeLayout) -> Option<(bool, bool)> {
    const BUS_END_PROXIMITY_PX: f64 = 8.0;
    let same_src = a.source.node_id == b.source.node_id
        && ![&a.source.node_id, &a.target.node_id].contains(&&b.target.node_id)
        && a.target.node_id != b.source.node_id
        && a.polyline
            .first()
            .zip(b.polyline.first())
            .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
    if same_src {
        return Some((true, true));
    }
    let same_dst = a.target.node_id == b.target.node_id
        && ![&a.source.node_id, &a.target.node_id].contains(&&b.source.node_id)
        && a.source.node_id != a.target.node_id
        && a.polyline
            .last()
            .zip(b.polyline.last())
            .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
    if same_dst {
        return Some((false, false));
    }
    if !a.directed && !b.directed {
        let src_to_dst = a.source.node_id == b.target.node_id
            && a.target.node_id != b.source.node_id
            && a.polyline
                .first()
                .zip(b.polyline.last())
                .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
        if src_to_dst {
            return Some((true, false));
        }
        let dst_to_src = a.target.node_id == b.source.node_id
            && a.source.node_id != b.target.node_id
            && a.polyline
                .last()
                .zip(b.polyline.first())
                .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
        if dst_to_src {
            return Some((false, true));
        }
    }
    None
}

fn shared_bus_trunk_ranges(
    pts_a: &[Point],
    pts_b: &[Point],
    a_from_start: bool,
    b_from_start: bool,
) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
    let segs_a = directed_segments_from_end(pts_a, a_from_start);
    let segs_b = directed_segments_from_end(pts_b, b_from_start);
    let (Some(sa0), Some(sb0)) = (segs_a.first(), segs_b.first()) else {
        return None;
    };
    if sa0.p0.distance(sb0.p0) > 12.0 {
        return None;
    }

    let origin = sa0.p0;
    let tol = 4.0_f64;
    let mut ka = 0_usize;
    let mut kb = 0_usize;
    let mut min_a = usize::MAX;
    let mut max_a = 0_usize;
    let mut min_b = usize::MAX;
    let mut max_b = 0_usize;
    let mut trunk_len = 0.0_f64;
    let mut started = false;

    while let (Some(sa), Some(sb)) = (segs_a.get(ka), segs_b.get(kb)) {
        let cross = (sa.ux * sb.uy - sa.uy * sb.ux).abs();
        let dot = sa.ux * sb.ux + sa.uy * sb.uy;
        if cross >= 0.08 || dot <= 0.0 {
            break;
        }
        let a0 = (sa.p0.x - origin.x) * sa.ux + (sa.p0.y - origin.y) * sa.uy;
        let a1 = a0 + sa.len;
        let b0 = (sb.p0.x - origin.x) * sa.ux + (sb.p0.y - origin.y) * sa.uy;
        let b1 = (sb.p1.x - origin.x) * sa.ux + (sb.p1.y - origin.y) * sa.uy;
        if b1 <= b0 + 1e-6 {
            break;
        }

        if !started {
            if a1 <= b0 + 0.5 && (b0 - a1).abs() <= 10.0 && sa.p1.distance(sb.p0) <= 12.0 {
                ka = ka.saturating_add(1);
                continue;
            }
            if b1 <= a0 + 0.5 && (a0 - b1).abs() <= 10.0 && sb.p1.distance(sa.p0) <= 12.0 {
                kb = kb.saturating_add(1);
                continue;
            }
        }

        let ov_lo = a0.max(b0);
        let ov_hi = a1.min(b1);
        if ov_hi <= ov_lo + 1e-3 {
            break;
        }
        let t_first_lo = ((ov_lo - a0) / sa.len).clamp(0.0, 1.0);
        let t_first_hi = ((ov_hi - a0) / sa.len).clamp(0.0, 1.0);
        let t_second_lo = ((ov_lo - b0) / (b1 - b0)).clamp(0.0, 1.0);
        let t_second_hi = ((ov_hi - b0) / (b1 - b0)).clamp(0.0, 1.0);
        if lerp_pt(sa.p0, sa.p1, t_first_lo).distance(lerp_pt(sb.p0, sb.p1, t_second_lo)) > tol
            || lerp_pt(sa.p0, sa.p1, t_first_hi).distance(lerp_pt(sb.p0, sb.p1, t_second_hi)) > tol
        {
            break;
        }

        started = true;
        trunk_len += ov_hi - ov_lo;
        min_a = min_a.min(sa.orig_idx);
        max_a = max_a.max(sa.orig_idx);
        min_b = min_b.min(sb.orig_idx);
        max_b = max_b.max(sb.orig_idx);

        if (a1 - b1).abs() <= 1.0 {
            ka = ka.saturating_add(1);
            kb = kb.saturating_add(1);
        } else if a1 < b1 {
            ka = ka.saturating_add(1);
        } else {
            kb = kb.saturating_add(1);
        }
    }

    (trunk_len >= 4.0 && min_a <= max_a && min_b <= max_b).then_some((min_a..=max_a, min_b..=max_b))
}

/// Interior turns of at least 25 degrees after a 2px Douglas-Peucker simplification, as the
/// analyzer counts bends (`graphfu_eval::analyzer::geometry::count_bends`), so collinear
/// waypoints and sub-pixel jogs are not bends.
fn count_bends(points: &[Point]) -> usize {
    let mut simplified = Vec::with_capacity(points.len());
    simplify_rdp(points, 2.0, &mut simplified);
    simplified
        .windows(3)
        .filter(|w| {
            let [a, b, c] = **w else {
                return false;
            };
            let (v1x, v1y, v2x, v2y) = (b.x - a.x, b.y - a.y, c.x - b.x, c.y - b.y);
            let (l1, l2) = (v1x.det_hypot(v1y), v2x.det_hypot(v2y));
            l1 > 1e-6
                && l2 > 1e-6
                && ((v1x * v2x + v1y * v2y) / (l1 * l2))
                    .clamp(-1.0, 1.0)
                    .det_acos()
                    .to_degrees()
                    >= 25.0
        })
        .count()
}

/// Douglas-Peucker simplification of `points` (perpendicular distance to the chord), appended
/// to `out`.
fn simplify_rdp(points: &[Point], epsilon: f64, out: &mut Vec<Point>) {
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
        return;
    };
    let (dx, dy) = (last.x - first.x, last.y - first.y);
    let len = dx.det_hypot(dy);
    let mut split = None;
    let mut max_dist = epsilon;
    for (idx, p) in points
        .iter()
        .enumerate()
        .skip(1)
        .take(points.len().saturating_sub(2))
    {
        let dist = if len <= 1e-9 {
            p.distance(first)
        } else {
            (dx * (p.y - first.y) - dy * (p.x - first.x)).abs() / len
        };
        if dist > max_dist {
            max_dist = dist;
            split = Some(idx);
        }
    }
    if let Some(idx) = split {
        simplify_rdp(points.get(..=idx).unwrap_or_default(), epsilon, out);
        out.pop();
        simplify_rdp(points.get(idx..).unwrap_or_default(), epsilon, out);
    } else {
        out.push(first);
        if points.len() > 1 {
            out.push(last);
        }
    }
}

/// Hop centers within this distance of a crossing bridge it (matches the analyzer).
const HOP_MATCH_RADIUS_PX: f64 = 4.0;
/// Intersections shallower than this are grazes, not crossings (matches the analyzer).
const MIN_CROSSING_ANGLE_DEG: f64 = 2.5;
/// Shallow intersections this close to a shared bus trunk are fillet grazes (matches the analyzer).
const BUS_CURVE_EXEMPT_RADIUS_PX: f64 = 18.0;
/// Maximum angle of a bus fillet graze (matches the analyzer).
const BUS_CURVE_EXEMPT_MAX_ANGLE_DEG: f64 = 35.0;

/// Proper intersection of two segments: the hit point and the acute angle between them (degrees).
fn segment_hit(a1: Point, a2: Point, b1: Point, b2: Point) -> Option<(Point, f64)> {
    let (vax, vay) = (a2.x - a1.x, a2.y - a1.y);
    let (vbx, vby) = (b2.x - b1.x, b2.y - b1.y);
    let len_a = vax.det_hypot(vay);
    let len_b = vbx.det_hypot(vby);
    if len_a <= 1e-6 || len_b <= 1e-6 {
        return None;
    }
    let denom = vax * vby - vay * vbx;
    if denom.abs() <= 1e-6 * len_a * len_b {
        return None;
    }
    let (dx, dy) = (b1.x - a1.x, b1.y - a1.y);
    let t = (dx * vby - dy * vbx) / denom;
    let u = (dx * vay - dy * vax) / denom;
    let unit = -1e-6..=1.0 + 1e-6;
    if !unit.contains(&t) || !unit.contains(&u) {
        return None;
    }
    let t = t.clamp(0.0, 1.0);
    let hit = Point::new(a1.x + vax * t, a1.y + vay * t);
    let cos = ((vax * vbx + vay * vby) / (len_a * len_b))
        .abs()
        .clamp(0.0, 1.0);
    Some((hit, cos.det_acos().to_degrees()))
}

fn near_polyline_end(points: &[Point], pt: Point, tol: f64) -> bool {
    points.first().is_some_and(|p| p.distance(pt) <= tol)
        || points.last().is_some_and(|p| p.distance(pt) <= tol)
}

fn distance_to_polyline(pt: Point, points: &[Point]) -> f64 {
    points
        .windows(2)
        .filter_map(|w| Some(point_segment_distance(pt, *w.first()?, *w.get(1)?)))
        .fold(f64::INFINITY, f64::min)
}

fn point_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (vx, vy) = (b.x - a.x, b.y - a.y);
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq <= 1e-12 {
        0.0
    } else {
        (((p.x - a.x) * vx + (p.y - a.y) * vy) / len_sq).clamp(0.0, 1.0)
    };
    p.distance(Point::new(a.x + vx * t, a.y + vy * t))
}

/// `(real, hop_bridged)` edge crossings by the analyzer's rules
/// (`graphfu_eval::analyzer::score::measure_edge_crossings`): every proper intersection of any
/// angle counts once per pair location, except contact at a shared endpoint, touching tips and
/// shallow grazes against a shared bus trunk. A crossing within [`HOP_MATCH_RADIUS_PX`] of a hop
/// the renderer will draw is bridged.
fn measure_crossings(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> (usize, usize) {
    // Each hop's baseline span: a merged hop bridges every crossing under its arch, as the
    // analyzer reads it (`collapse_hops_with_spans`), not only the one at its centre.
    let hop_spans: Vec<Vec<(Point, Point)>> =
        crate::hops::plan_hops_for(nodes, edges, HOP_RADIUS, 0.0)
            .iter()
            .zip(edges)
            .map(|(segs, edge)| {
                segs.iter()
                    .zip(edge.polyline.iter().zip(edge.polyline.iter().skip(1)))
                    .flat_map(|(hops, (&a, &b))| {
                        let len = a.distance(b).max(1e-9);
                        let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
                        hops.iter().map(move |h| {
                            (
                                Point::new(h.center.x - ux * h.rx, h.center.y - uy * h.rx),
                                Point::new(h.center.x + ux * h.rx, h.center.y + uy * h.rx),
                            )
                        })
                    })
                    .collect()
            })
            .collect();
    let boxes: Vec<Option<Rect>> = edges.iter().map(|e| polyline_bbox(&e.polyline)).collect();
    let mut real = 0_usize;
    let mut bridged = 0_usize;
    for (i, ea) in edges.iter().enumerate() {
        let Some(box_a) = boxes.get(i).and_then(|b| *b) else {
            continue;
        };
        for (j, eb) in edges.iter().enumerate().skip(i.saturating_add(1)) {
            let Some(box_b) = boxes.get(j).and_then(|b| *b) else {
                continue;
            };
            if !box_a.overlaps_with_margin(box_b, 8.0) {
                continue;
            }
            let (pa, pb) = (ea.polyline.as_slice(), eb.polyline.as_slice());
            let shared_node = [&ea.source.node_id, &ea.target.node_id]
                .iter()
                .any(|id| **id == eb.source.node_id || **id == eb.target.node_id);
            let trunk: Option<Vec<Point>> = shared_bus_end(ea, eb).and_then(|(a_s, b_s)| {
                let (ra, _) = shared_bus_trunk_ranges(pa, pb, a_s, b_s)?;
                Some(
                    pa.get(
                        *ra.start()
                            ..=(*ra.end())
                                .saturating_add(1)
                                .min(pa.len().saturating_sub(1)),
                    )?
                    .to_vec(),
                )
            });
            let mut hits: Vec<Point> = Vec::new();
            for wa in pa.windows(2) {
                let (Some(&a1), Some(&a2)) = (wa.first(), wa.get(1)) else {
                    continue;
                };
                for wb in pb.windows(2) {
                    let (Some(&b1), Some(&b2)) = (wb.first(), wb.get(1)) else {
                        continue;
                    };
                    let Some((hit, angle)) = segment_hit(a1, a2, b1, b2) else {
                        continue;
                    };
                    if angle < MIN_CROSSING_ANGLE_DEG {
                        continue;
                    }
                    let endpoint_contact = shared_node
                        && (near_polyline_end(pa, hit, 4.0) || near_polyline_end(pb, hit, 4.0));
                    let touching_tip =
                        near_polyline_end(pa, hit, 2.5) && near_polyline_end(pb, hit, 2.5);
                    let bus_graze = trunk.as_ref().is_some_and(|t| {
                        angle < BUS_CURVE_EXEMPT_MAX_ANGLE_DEG
                            && distance_to_polyline(hit, t) <= BUS_CURVE_EXEMPT_RADIUS_PX
                    });
                    if endpoint_contact || touching_tip || bus_graze {
                        continue;
                    }
                    if !hits.iter().any(|p| p.distance(hit) <= 3.0) {
                        hits.push(hit);
                    }
                }
            }
            for hit in hits {
                let is_bridged = [i, j].iter().any(|&k| {
                    hop_spans.get(k).is_some_and(|hs| {
                        hs.iter().any(|&span| {
                            distance_to_polyline(hit, &<[_; 2]>::from(span)) <= HOP_MATCH_RADIUS_PX
                        })
                    })
                });
                if is_bridged {
                    bridged = bridged.saturating_add(1);
                } else {
                    real = real.saturating_add(1);
                }
            }
        }
    }
    (real, bridged)
}

fn raw_pair_crossings(ea: &EdgeLayout, eb: &EdgeLayout) -> usize {
    let mut hits = 0_usize;
    for wa in ea.polyline.windows(2) {
        let (Some(&a1), Some(&a2)) = (wa.first(), wa.get(1)) else {
            continue;
        };
        let ah = (a1.y - a2.y).abs() <= 1e-4;
        for wb in eb.polyline.windows(2) {
            let (Some(&b1), Some(&b2)) = (wb.first(), wb.get(1)) else {
                continue;
            };
            let bh = (b1.y - b2.y).abs() <= 1e-4;
            if ah == bh {
                continue;
            }
            if ah {
                let y = a1.y;
                let x = b1.x;
                if x > a1.x.min(a2.x) + 1.0
                    && x < a1.x.max(a2.x) - 1.0
                    && y > b1.y.min(b2.y) + 1.0
                    && y < b1.y.max(b2.y) - 1.0
                {
                    hits = hits.saturating_add(1);
                }
            } else {
                let x = a1.x;
                let y = b1.y;
                if x > b1.x.min(b2.x) + 1.0
                    && x < b1.x.max(b2.x) - 1.0
                    && y > a1.y.min(a2.y) + 1.0
                    && y < a1.y.max(a2.y) - 1.0
                {
                    hits = hits.saturating_add(1);
                }
            }
        }
    }
    hits
}

fn count_edge_crossings_and_collinear(edges: &[EdgeLayout]) -> EdgePairMetrics {
    const EDGE_TRIM_PX: f64 = 6.0;
    const COLLINEAR_WIDTH_TOL_PX: f64 = 3.0;
    const NEAR_PARALLEL_WIDTH_TOL_PX: f64 = 8.0;
    const NEAR_PARALLEL_MIN_LEN_PX: f64 = 18.0;

    let raw_boxes: Vec<Option<Rect>> = edges.iter().map(|e| polyline_bbox(&e.polyline)).collect();
    let trimmed: Vec<Vec<Point>> = edges
        .iter()
        .map(|e| trim_polyline_ends(&e.polyline, EDGE_TRIM_PX))
        .collect();
    let trimmed_boxes: Vec<Option<Rect>> = trimmed.iter().map(|p| polyline_bbox(p)).collect();

    let mut crossings = 0_usize;
    let mut col_pairs = 0_usize;
    let mut crowded_pairs = 0_usize;

    for (i, ea) in edges.iter().enumerate() {
        let Some(raw_a) = raw_boxes.get(i).and_then(|b| *b) else {
            continue;
        };
        let trim_a = trimmed.get(i).map_or(&[][..], Vec::as_slice);
        let tbox_a = trimmed_boxes.get(i).and_then(|b| *b);
        for (j, eb) in edges.iter().enumerate().skip(i.saturating_add(1)) {
            if let Some(raw_b) = raw_boxes.get(j).and_then(|b| *b)
                && raw_a.overlaps_with_margin(raw_b, 2.0)
            {
                crossings = crossings.saturating_add(raw_pair_crossings(ea, eb));
            }

            let (Some(ba), Some(bb)) = (tbox_a, trimmed_boxes.get(j).and_then(|b| *b)) else {
                continue;
            };
            if !ba.overlaps_with_margin(bb, NEAR_PARALLEL_WIDTH_TOL_PX + 1.0) {
                continue;
            }
            let trim_b = trimmed.get(j).map_or(&[][..], Vec::as_slice);
            let bus_trunk = shared_bus_end(ea, eb)
                .and_then(|(a_s, b_s)| shared_bus_trunk_ranges(trim_a, trim_b, a_s, b_s));
            let mut pair_collinear_px = 0.0_f64;
            let mut pair_crowded_px = 0.0_f64;
            for (seg_a_idx, wa) in trim_a.windows(2).enumerate() {
                let (Some(&a1), Some(&a2)) = (wa.first(), wa.get(1)) else {
                    continue;
                };
                for (seg_b_idx, wb) in trim_b.windows(2).enumerate() {
                    let (Some(&b1), Some(&b2)) = (wb.first(), wb.get(1)) else {
                        continue;
                    };
                    if bus_trunk
                        .as_ref()
                        .is_some_and(|(ra, rb)| ra.contains(&seg_a_idx) && rb.contains(&seg_b_idx))
                    {
                        continue;
                    }
                    let strict = collinear_overlap_len(a1, a2, b1, b2, COLLINEAR_WIDTH_TOL_PX);
                    let wide = collinear_overlap_len(a1, a2, b1, b2, NEAR_PARALLEL_WIDTH_TOL_PX);
                    pair_collinear_px += strict;
                    pair_crowded_px += (wide - strict).max(0.0);
                }
            }
            if pair_collinear_px > 0.0 {
                col_pairs = col_pairs.saturating_add(1);
            } else if pair_crowded_px >= NEAR_PARALLEL_MIN_LEN_PX {
                crowded_pairs = crowded_pairs.saturating_add(1);
            }
        }
    }

    EdgePairMetrics {
        crossings,
        col_pairs,
        crowded_pairs,
    }
}

/// Advance widths (per 1000 em) of printable ASCII in the metric-compatible Arial/Helvetica/
/// Liberation Sans regular face, from `' '` to `'~'`.
const SANS_REGULAR_ADVANCE: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// [`SANS_REGULAR_ADVANCE`] for the bold face (weights 600 and up).
const SANS_BOLD_ADVANCE: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// Ascent and descent of that face, in em: a rendered line's box spans this much around its
/// baseline.
pub(crate) const SANS_ASCENT: f64 = 0.905;
const SANS_DESCENT: f64 = 0.212;

/// Text box as the analyzer measures rendered text: the summed glyph advances of the widest line
/// in the sans face the renderer's font stack resolves to (Arial metrics; other characters at the
/// width of a digit), and one line's ascent plus descent with `line_gap` per further line. The
/// layout estimate ([`super::sizing::estimate_text_box`]) charges every character alike, so it
/// undersizes captions of wide letters (`webhook`) by an eighth and lets the ranker miss their
/// collisions.
pub(crate) fn rendered_text_box(
    text: &str,
    font_size: f64,
    bold: bool,
    line_gap: f64,
) -> (f64, f64) {
    let table = if bold {
        &SANS_BOLD_ADVANCE
    } else {
        &SANS_REGULAR_ADVANCE
    };
    let advance = |c: char| {
        u32::from(c)
            .checked_sub(0x20)
            .and_then(|i| table.get(usize::try_from(i).ok()?))
            .copied()
            .unwrap_or_else(|| if super::sizing::is_wide(c) { 1000 } else { 556 })
    };
    let widest = text
        .lines()
        .map(|line| line.chars().map(|c| u32::from(advance(c))).sum::<u32>())
        .max()
        .unwrap_or(0);
    let lines = text.lines().count().max(1).to_f64();
    (
        f64::from(widest) * font_size / 1000.0,
        (lines - 1.0) * line_gap + (SANS_ASCENT + SANS_DESCENT) * font_size,
    )
}

/// The text boxes of leaf captions as the renderer draws them (centred in the node's caption
/// frame). They sit inside their own node, so they only meet other labels and edges; the analyzer
/// counts an edge label laid over a caption both on the node and on the caption.
fn leaf_caption_boxes(nodes: &[NodeLayout]) -> Vec<Rect> {
    nodes
        .iter()
        .filter(|n| {
            !n.is_container
                && !n.label.trim().is_empty()
                && (!matches!(n.shape, NodeShape::SqlTable | NodeShape::Class)
                    || n.detail_lines.is_empty())
        })
        .map(|leaf| {
            let caption = crate::svg::leaf_caption(leaf);
            let (w, h) = rendered_text_box(
                &caption.text,
                caption.font_size,
                caption.bold,
                caption.line_height(),
            );
            Rect::new(
                caption.frame.center().x - w * 0.5,
                caption.first_baseline() - SANS_ASCENT * caption.font_size,
                w,
                h,
            )
        })
        .collect()
}

/// `r` inset by `m` on every side, unless nothing would be left.
fn shrink(r: Rect, m: f64) -> Option<Rect> {
    (r.width > 2.0 * m && r.height > 2.0 * m)
        .then(|| Rect::new(r.x + m, r.y + m, r.width - 2.0 * m, r.height - 2.0 * m))
}

/// The overlap of two boxes.
fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// Label collisions counted the analyzer's way (`count_label_pair_overlaps`,
/// `count_label_edge_overlaps`, `count_label_node_overlaps`) on the unpadded text boxes: label
/// pairs overlapping by more than 5% of the smaller one, labels crossed by an edge other than
/// their own, edge labels on a leaf or on a container the edge does not belong to, and container
/// titles that overflow their frame or sit on a node.
fn count_label_defects(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    // (box, owning edge, owning container)
    let mut labels: Vec<(Rect, Option<usize>, Option<&NodeLayout>)> = Vec::new();
    for (idx, edge) in edges.iter().enumerate() {
        if let (Some(text), Some(pos)) = (edge.label.as_deref(), edge.label_pos) {
            let (w, h) = rendered_text_box(text, 11.5, false, 14.0);
            labels.push((
                Rect::new(pos.x - w * 0.5, pos.y - h * 0.5, w, h),
                Some(idx),
                None,
            ));
        }
    }
    for c in nodes
        .iter()
        .filter(|n| n.is_container && !n.label.is_empty())
    {
        let text = super::sizing::clean_display_text(NodeShape::Text, &c.label);
        let (tw, th) = rendered_text_box(&text, 13.0, true, 15.5);
        // The renderer sets the first baseline 20px below the frame's top edge.
        labels.push((
            Rect::new(
                c.bbox.x + 12.0,
                c.bbox.y + 20.0 - SANS_ASCENT * 13.0,
                tw,
                th,
            ),
            None,
            Some(c),
        ));
    }

    let captions = leaf_caption_boxes(nodes);

    // The analyzer tests labels against the painted edges trimmed 6px at both ends (arrowheads
    // and ports).
    let trimmed: Vec<Vec<Point>> = crate::svg::attachments::paint_edges(nodes, edges)
        .iter()
        .map(|e| trim_polyline_ends(&e.polyline, 6.0))
        .collect();
    let mut hits = 0_usize;
    let all_boxes: Vec<Rect> = labels
        .iter()
        .map(|&(r, _, _)| r)
        .chain(captions.iter().copied())
        .collect();
    for (i, &a) in all_boxes.iter().enumerate() {
        for &b in all_boxes.iter().skip(i.saturating_add(1)) {
            if let Some(inter) = intersection(a, b)
                && inter.width > 2.0
                && inter.height > 2.0
                && inter.area() > 0.05 * a.area().min(b.area())
            {
                hits = hits.saturating_add(1);
            }
        }
    }
    for &caption in &captions {
        if let Some(inner) = shrink(caption, 1.5) {
            hits = hits.saturating_add(
                trimmed
                    .iter()
                    .filter(|pts| {
                        pts.windows(2)
                            .any(|w| matches!(*w, [a, b] if segment_clips_rect(a, b, inner)))
                    })
                    .count(),
            );
        }
    }
    for &(bbox, owner_edge, owner_node) in &labels {
        if let Some(inner) = shrink(bbox, 1.5) {
            // The renderer haloes edge labels, so only other edges count against them.
            hits = hits.saturating_add(
                trimmed
                    .iter()
                    .enumerate()
                    .filter(|&(e_idx, pts)| {
                        Some(e_idx) != owner_edge
                            && pts
                                .windows(2)
                                .any(|w| matches!(*w, [a, b] if segment_clips_rect(a, b, inner)))
                    })
                    .count(),
            );
        }
        if let Some(container) = owner_node {
            let allowed = container.bbox.expand(4.0);
            if bbox.x < allowed.x
                || bbox.right() > allowed.right()
                || bbox.y < allowed.y
                || bbox.bottom() > allowed.bottom()
            {
                hits = hits.saturating_add(1);
            }
            let Some(inner) = shrink(bbox, 1.5) else {
                continue;
            };
            for node in nodes.iter().filter(|n| n.id != container.id) {
                let related = node.is_container
                    && (crate::layout::routing::is_ancestor_or_same(
                        &parent_of,
                        container.id.as_str(),
                        node.id.as_str(),
                    ) || crate::layout::routing::is_ancestor_or_same(
                        &parent_of,
                        node.id.as_str(),
                        container.id.as_str(),
                    ));
                if !related
                    && shrink(node.bbox, 1.0)
                        .and_then(|n| intersection(inner, n))
                        .is_some()
                {
                    hits = hits.saturating_add(1);
                }
            }
            continue;
        }
        let (Some(inner), Some(edge)) = (shrink(bbox, 1.0), owner_edge.and_then(|i| edges.get(i)))
        else {
            continue;
        };
        let (src, dst) = (edge.source.node_id.as_str(), edge.target.node_id.as_str());
        for node in nodes {
            if node.is_container {
                let related =
                    crate::layout::routing::is_ancestor_or_same(&parent_of, src, node.id.as_str())
                        || crate::layout::routing::is_ancestor_or_same(
                            &parent_of,
                            dst,
                            node.id.as_str(),
                        );
                if related {
                    continue;
                }
            }
            if shrink(node.bbox, 1.0)
                .and_then(|n| intersection(inner, n))
                .is_some()
            {
                hits = hits.saturating_add(1);
            }
        }
    }
    hits
}

fn count_edge_node_hits(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let mut hits = 0_usize;
    visit_edge_node_hits(nodes, edges, |_, _| hits = hits.saturating_add(1));
    hits
}

pub(super) fn visit_edge_node_hits<'a>(
    nodes: &'a [NodeLayout],
    edges: &[EdgeLayout],
    mut visit: impl FnMut(&EdgeLayout, &'a NodeLayout),
) {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();

    for edge in edges {
        let src = edge.source.node_id.as_str();
        let dst = edge.target.node_id.as_str();
        let related = crate::layout::routing::is_ancestor_or_same(&parent_of, src, dst)
            || crate::layout::routing::is_ancestor_or_same(&parent_of, dst, src);

        for node in nodes {
            let is_endpoint = node.id == src || node.id == dst;
            let obstacle_rect = if is_endpoint {
                if related || node.bbox.width <= 12.0 || node.bbox.height <= 12.0 {
                    continue;
                }
                // `segment_hits_rect` adds a 1px interior margin, so a 5px inset gives the analyzer's
                // 6px own-leaf margin.
                Rect::new(
                    node.bbox.x + 5.0,
                    node.bbox.y + 5.0,
                    node.bbox.width - 10.0,
                    node.bbox.height - 10.0,
                )
            } else if node.is_container {
                let encloses_endpoint =
                    crate::layout::routing::is_ancestor_or_same(&parent_of, src, node.id.as_str())
                        || crate::layout::routing::is_ancestor_or_same(
                            &parent_of,
                            dst,
                            node.id.as_str(),
                        );
                if encloses_endpoint {
                    if !node.label.is_empty() && container_header_cut(node, edge) {
                        visit(edge, node);
                    }
                    continue;
                }
                node.bbox
            } else {
                node.bbox
            };

            if edge
                .polyline
                .windows(2)
                .any(|win| match (win.first(), win.get(1)) {
                    (Some(&a), Some(&b)) => segment_hits_rect(a, b, obstacle_rect),
                    _ => false,
                })
            {
                visit(edge, node);
            }
        }
    }
}

fn container_header_cut(container: &NodeLayout, edge: &EdgeLayout) -> bool {
    let text = crate::layout::sizing::clean_display_text(NodeShape::Text, &container.label);
    let (tw, _) = crate::layout::sizing::estimate_text_box(&text, 13.0);
    // Matches the analyzer's `min_y + 1 ..= min_y + 28` strip; `segment_hits_rect` insets by 1px,
    // so `title_zone` is expanded by >1px on all sides to strictly cover `dx >= container.x + 10`.
    let h_strip = 28.0_f64.min((container.bbox.height - 2.0).max(1.0));
    let header_strip = Rect::new(
        container.bbox.x + 2.0,
        container.bbox.y + 1.0,
        (container.bbox.width - 4.0).max(1.0),
        h_strip,
    );
    let max_title_w = (container.bbox.width - 9.5).max(1.0);
    let title_zone = Rect::new(
        container.bbox.x + 8.5,
        container.bbox.y,
        (tw + 9.0).min(max_title_w),
        (h_strip + 2.0).min(container.bbox.height),
    );
    edge.polyline.windows(2).any(|win| {
        let (Some(&a), Some(&b)) = (win.first(), win.get(1)) else {
            return false;
        };
        if segment_hits_rect(a, b, title_zone) {
            return true;
        }
        let is_horiz = (a.y - b.y).abs() <= 4.0 && (a.x - b.x).abs() >= 12.0;
        is_horiz
            && a.y >= header_strip.y - 0.01
            && a.y <= header_strip.bottom() - 1.0 + 0.01
            && a.x.max(b.x) >= header_strip.x
            && a.x.min(b.x) <= header_strip.right()
    })
}

/// The analyzer's inclusive Liang-Barsky test: whether segment `a`-`b` touches the closed rect.
pub(crate) fn segment_clips_rect(a: Point, b: Point, r: Rect) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.x - r.x),
        (dx, r.right() - a.x),
        (-dy, a.y - r.y),
        (dy, r.bottom() - a.y),
    ] {
        if p.abs() <= 1e-9 {
            if q < 0.0 {
                return false;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    t0 <= t1
}

pub(crate) fn segment_hits_rect(a: Point, b: Point, r: Rect) -> bool {
    let min_x = a.x.min(b.x);
    let max_x = a.x.max(b.x);
    let min_y = a.y.min(b.y);
    let max_y = a.y.max(b.y);
    if (a.y - b.y).abs() <= 1e-4 {
        a.y > r.y + 1.0 && a.y < r.bottom() - 1.0 && max_x > r.x + 1.0 && min_x < r.right() - 1.0
    } else {
        a.x > r.x + 1.0 && a.x < r.right() - 1.0 && max_y > r.y + 1.0 && min_y < r.bottom() - 1.0
    }
}

/// The analyzer's aspect term: `12 * (1 - 1 / (1 + error))`.
fn aspect_penalty(cw: f64, ch: f64, target_ar: Option<f64>) -> f64 {
    let ar_err = target_ar.filter(|t| t.is_finite() && *t > 0.0).map_or_else(
        || {
            ((cw.max(ch) / cw.min(ch).max(1.0)) / 1.45)
                .det_ln()
                .max(0.0)
        },
        |target| ((cw / ch.max(1.0)) / target).det_ln().abs(),
    );
    12.0 * (1.0 - 1.0 / (1.0 + ar_err))
}

/// The analyzer's whitespace term over a 32x32 occupancy grid of the canvas: a cell counts fully
/// when a padded leaf or label touches it and a quarter when only an edge passes through it;
/// `4 * max(0, wasted - 0.4) / 0.6`.
fn whitespace_penalty(nodes: &[NodeLayout], edges: &[EdgeLayout], leaves: &[&NodeLayout]) -> f64 {
    if leaves.is_empty() && edges.is_empty() {
        return 0.0;
    }
    let (cw, ch) = canvas_extent(nodes, edges);
    let (mut x0, mut y0) = (f64::MAX, f64::MAX);
    for n in nodes {
        x0 = x0.min(n.bbox.x);
        y0 = y0.min(n.bbox.y);
    }
    for p in edges.iter().flat_map(|e| &e.polyline) {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
    }
    for r in edge_label_boxes(edges) {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
    }
    let origin = Point::new(x0 - 24.0, y0 - 24.0);
    let char_size = leaf_characteristic_size(leaves);
    let node_pad = (0.14 * char_size).clamp(6.0, 16.0);
    let solid: Vec<Rect> = leaves
        .iter()
        .map(|n| n.bbox.expand(node_pad))
        .chain(edge_label_boxes(edges).map(|r| r.expand(-2.0)))
        .chain(
            nodes
                .iter()
                .filter(|n| !n.is_container && n.shape == NodeShape::Text)
                .map(|n| n.bbox),
        )
        .chain(
            nodes
                .iter()
                .filter(|n| n.is_container && !n.label.is_empty())
                .map(|c| {
                    let (tw, th) = super::sizing::estimate_text_box(&c.label, 13.0);
                    Rect::new(c.bbox.x + 12.0, c.bbox.y + 7.0, tw, th).expand(4.0)
                }),
        )
        .collect();
    let edge_boxes: Vec<Option<Rect>> = edges
        .iter()
        .map(|e| polyline_bbox(&e.polyline).map(|r| r.expand(6.0)))
        .collect();
    let cell_w = cw / OCCUPANCY_GRID_DIM.to_f64();
    let cell_h = ch / OCCUPANCY_GRID_DIM.to_f64();
    let mut occupied = 0.0_f64;
    for row in 0..OCCUPANCY_GRID_DIM {
        for col in 0..OCCUPANCY_GRID_DIM {
            let cell = Rect::new(
                origin.x + col.to_f64() * cell_w,
                origin.y + row.to_f64() * cell_h,
                cell_w,
                cell_h,
            );
            if solid.iter().any(|r| cell.overlaps_with_margin(*r, 0.0)) {
                occupied += 1.0;
                continue;
            }
            let probe = cell.expand(6.0);
            let edge_hit = edges.iter().zip(&edge_boxes).any(|(e, b)| {
                b.is_some_and(|b| cell.overlaps_with_margin(b, 0.0))
                    && e.polyline
                        .windows(2)
                        .any(|w| matches!(*w, [a, b] if segment_touches_rect(a, b, probe)))
            });
            if edge_hit {
                occupied += 0.25;
            }
        }
    }
    let total = (OCCUPANCY_GRID_DIM * OCCUPANCY_GRID_DIM).to_f64();
    let wasted = 1.0 - (occupied / total).clamp(0.0, 1.0);
    4.0 * ((wasted - 0.40).max(0.0) / 0.60)
}

/// Whether segment `a-b` touches `r` (Liang-Barsky clip).
fn segment_touches_rect(a: Point, b: Point, r: Rect) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.x - r.x),
        (dx, r.right() - a.x),
        (-dy, a.y - r.y),
        (dy, r.bottom() - a.y),
    ] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    t0 <= t1
}

/// The analyzer's grid term: `5.5 * (1 - alignment)`, where alignment compares the x and y
/// tracks the leaf centres cluster into (tolerance from the characteristic leaf size) with the
/// fewest a grid of that many nodes could use.
fn grid_track_penalty(leaves: &[&NodeLayout]) -> f64 {
    fn tracks(mut coords: Vec<f64>, tol: f64) -> usize {
        coords.sort_by(f64::total_cmp);
        let mut iter = coords.into_iter();
        let Some(first) = iter.next() else {
            return 0;
        };
        let (mut count, mut sum, mut members) = (1_usize, first, 1_usize);
        for v in iter {
            if (v - sum / members.to_f64()).abs() <= tol {
                sum += v;
                members = members.saturating_add(1);
            } else {
                count = count.saturating_add(1);
                sum = v;
                members = 1;
            }
        }
        count
    }
    let n = leaves.len();
    if n <= 1 {
        return 0.0;
    }
    let tol = (0.08 * leaf_characteristic_size(leaves)).clamp(4.0, 12.0);
    let tx = tracks(leaves.iter().map(|l| l.bbox.center().x).collect(), tol);
    let ty = tracks(leaves.iter().map(|l| l.bbox.center().y).collect(), tol);
    let t_min = (1..=n)
        .map(|r| r.saturating_add(n.div_ceil(r)))
        .min()
        .unwrap_or(2);
    let denom = n.saturating_mul(2).saturating_sub(t_min).max(1).to_f64();
    let numer = n
        .saturating_mul(2)
        .saturating_sub(tx.saturating_add(ty))
        .to_f64();
    5.5 * (1.0 - (numer / denom).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, NodeShape, VisualStyle};

    fn make_node(
        id: &str,
        parent_id: Option<&str>,
        is_container: bool,
        bbox: Rect,
        label: &str,
    ) -> NodeLayout {
        NodeLayout {
            id: id.to_owned(),
            parent_id: parent_id.map(str::to_owned),
            is_container,
            label: label.to_owned(),
            shape: NodeShape::Rectangle,
            bbox,
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }
    }

    fn make_edge(id: &str, src: &str, dst: &str, pts: Vec<Point>) -> EdgeLayout {
        EdgeLayout {
            id: id.to_owned(),
            source: EndpointRef {
                node_id: src.to_owned(),
                port_id: None,
            },
            target: EndpointRef {
                node_id: dst.to_owned(),
                port_id: None,
            },
            label: None,
            directed: true,
            bidirectional: false,
            polyline: pts,
            label_pos: None,
            style: EdgeVisualStyle::default(),
        }
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one scenario per defect class")]
    fn scorer_penalizes_near_parallel_crowding_and_header_defects_and_allows_2d_subflow() {
        // 1) Near-parallel crowding (4.5px vs 14px)
        let n_base = vec![
            make_node("a", None, false, Rect::new(20.0, 40.0, 60.0, 50.0), "A"),
            make_node("b", None, false, Rect::new(280.0, 40.0, 60.0, 50.0), "B"),
            make_node("c", None, false, Rect::new(20.0, 110.0, 60.0, 40.0), "C"),
            make_node("d", None, false, Rect::new(280.0, 110.0, 60.0, 40.0), "D"),
        ];
        let e_crowded = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(80.0, 60.0), Point::new(280.0, 60.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![
                    Point::new(80.0, 120.0),
                    Point::new(110.0, 120.0),
                    Point::new(110.0, 64.5),
                    Point::new(250.0, 64.5),
                    Point::new(250.0, 120.0),
                    Point::new(280.0, 120.0),
                ],
            ),
        ];
        let e_spaced = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(80.0, 60.0), Point::new(280.0, 60.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![
                    Point::new(80.0, 120.0),
                    Point::new(110.0, 120.0),
                    Point::new(110.0, 74.0),
                    Point::new(250.0, 74.0),
                    Point::new(250.0, 120.0),
                    Point::new(280.0, 120.0),
                ],
            ),
        ];
        let s_crowded =
            score_routed_candidate(&n_base, &e_crowded, FlowDirection::Right, Some(1.35));
        let s_spaced = score_routed_candidate(&n_base, &e_spaced, FlowDirection::Right, Some(1.35));
        assert!(
            s_crowded + 3.0 < s_spaced,
            "expected crowded ({s_crowded}) + 3 < spaced ({s_spaced})"
        );

        // 2) Container header overflow + edge header cut vs clean vertical exit
        let n_bad_hdr = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(20.0, 40.0, 140.0, 140.0),
                "Extremely Long Container Title Overflowing",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(50.0, 90.0, 80.0, 40.0),
                "A",
            ),
            make_node("top", None, false, Rect::new(50.0, 0.0, 80.0, 24.0), "Top"),
        ];
        let e_hdr = vec![make_edge(
            "e0",
            "c0.a",
            "top",
            vec![Point::new(90.0, 90.0), Point::new(90.0, 24.0)],
        )];
        let n_clean_hdr = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(20.0, 40.0, 200.0, 140.0),
                "Core",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(100.0, 90.0, 80.0, 40.0),
                "A",
            ),
            make_node("top", None, false, Rect::new(100.0, 0.0, 80.0, 24.0), "Top"),
        ];
        let e_clean_hdr = vec![make_edge(
            "e0",
            "c0.a",
            "top",
            vec![Point::new(140.0, 90.0), Point::new(140.0, 24.0)],
        )];
        let s_bad_hdr = score_routed_candidate(&n_bad_hdr, &e_hdr, FlowDirection::Up, Some(1.35));
        let s_clean_hdr =
            score_routed_candidate(&n_clean_hdr, &e_clean_hdr, FlowDirection::Up, Some(1.35));
        assert!(
            s_bad_hdr + 5.0 < s_clean_hdr,
            "expected header defects ({s_bad_hdr}) + 5 < clean ({s_clean_hdr})"
        );

        // 3) Scope-aware 2D sub-container horizontal flow inside vertical diagram
        let n_2d = vec![
            make_node(
                "top",
                None,
                false,
                Rect::new(150.0, 10.0, 80.0, 40.0),
                "Top",
            ),
            make_node("c", None, true, Rect::new(20.0, 80.0, 360.0, 100.0), "Row"),
            make_node(
                "c.a",
                Some("c"),
                false,
                Rect::new(40.0, 115.0, 80.0, 40.0),
                "A",
            ),
            make_node(
                "c.b",
                Some("c"),
                false,
                Rect::new(160.0, 115.0, 80.0, 40.0),
                "B",
            ),
            make_node(
                "c.c",
                Some("c"),
                false,
                Rect::new(280.0, 115.0, 80.0, 40.0),
                "C",
            ),
            make_node(
                "bot",
                None,
                false,
                Rect::new(150.0, 220.0, 80.0, 40.0),
                "Bot",
            ),
        ];
        let e_2d = vec![
            make_edge(
                "e0",
                "top",
                "c.a",
                vec![Point::new(190.0, 50.0), Point::new(80.0, 115.0)],
            ),
            make_edge(
                "e1",
                "c.a",
                "c.b",
                vec![Point::new(120.0, 135.0), Point::new(160.0, 135.0)],
            ),
            make_edge(
                "e2",
                "c.b",
                "c.c",
                vec![Point::new(240.0, 135.0), Point::new(280.0, 135.0)],
            ),
            make_edge(
                "e3",
                "c.c",
                "bot",
                vec![Point::new(320.0, 155.0), Point::new(190.0, 220.0)],
            ),
        ];
        let s_2d = score_routed_candidate(&n_2d, &e_2d, FlowDirection::Down, Some(1.35));
        // Compactness is scored separately; this test is about the flow penalty only.
        let compactness = compactness_penalty(
            &n_2d,
            &e_2d,
            &n_2d.iter().filter(|n| !n.is_container).collect::<Vec<_>>(),
        );
        // If horizontal sub-flow were penalized globally at 14 pts * 0.5 = 7 pts, it would score < 90.
        assert!(
            s_2d + compactness >= 90.0,
            "expected scope-aware 2D container flow to score >= 90 before compactness, got {}",
            s_2d + compactness
        );
    }

    #[test]
    fn scorer_prefers_balanced_ar_over_tall_narrow() {
        // Balanced aspect ratio (~1.44) beats tall/narrow (~4.28) with identical edge lengths.
        let balanced_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 80.0, 50.0), "A"),
            make_node("b", None, false, Rect::new(0.0, 150.0, 80.0, 50.0), "B"),
            make_node("c", None, false, Rect::new(230.0, 0.0, 80.0, 50.0), "C"),
            make_node("d", None, false, Rect::new(230.0, 150.0, 80.0, 50.0), "D"),
        ];
        let balanced_edges = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(40.0, 50.0), Point::new(40.0, 150.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![Point::new(270.0, 50.0), Point::new(270.0, 150.0)],
            ),
        ];
        let tall_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 80.0, 50.0), "A"),
            make_node("b", None, false, Rect::new(0.0, 150.0, 80.0, 50.0), "B"),
            make_node("c", None, false, Rect::new(0.0, 300.0, 80.0, 50.0), "C"),
            make_node("d", None, false, Rect::new(0.0, 450.0, 80.0, 50.0), "D"),
        ];
        let tall_edges = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(40.0, 50.0), Point::new(40.0, 150.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![Point::new(40.0, 350.0), Point::new(40.0, 450.0)],
            ),
        ];
        let s_balanced =
            rank_routed_candidate(&balanced_nodes, &balanced_edges, FlowDirection::Down, None);
        let s_tall = rank_routed_candidate(&tall_nodes, &tall_edges, FlowDirection::Down, None);
        assert!(
            s_balanced > s_tall,
            "balanced AR ({s_balanced:.2}) should beat tall AR ({s_tall:.2})"
        );
    }

    #[test]
    fn scorer_prioritizes_large_graph_labels_over_minor_crossings() {
        // On a large graph (40+ edges), avoiding 5 label overlaps outweighs 2 extra crossings.
        let mut lg_nodes = Vec::new();
        for idx in 0..42_u32 {
            let row = f64::from(idx / 6);
            let col = f64::from(idx % 6);
            lg_nodes.push(make_node(
                &format!("n{idx}"),
                None,
                false,
                Rect::new(col * 140.0, row * 120.0, 80.0, 40.0),
                &format!("N{idx}"),
            ));
        }
        let mut clean_lbl_edges = Vec::new();
        for i in 0..21_usize {
            let a = i * 2;
            let b = a + 1;
            let mut e_hi = make_edge(
                &format!("e{i}a"),
                &format!("n{a}"),
                &format!("n{b}"),
                vec![
                    Point::new(lg_nodes[a].bbox.right(), lg_nodes[a].bbox.center().y - 10.0),
                    Point::new(lg_nodes[b].bbox.x, lg_nodes[b].bbox.center().y - 10.0),
                ],
            );
            let y_sep = lg_nodes[a].bbox.center().y + 30.0;
            let x0 = lg_nodes[a].bbox.right();
            let x1 = lg_nodes[b].bbox.x;
            let e_lo = make_edge(
                &format!("e{i}b"),
                &format!("n{a}"),
                &format!("n{b}"),
                vec![
                    Point::new(x0, lg_nodes[a].bbox.center().y + 10.0),
                    Point::new(x0 + 10.0, y_sep),
                    Point::new(x1 - 10.0, y_sep),
                    Point::new(x1, lg_nodes[b].bbox.center().y + 10.0),
                ],
            );
            // Cross the first two pairs only in `clean_lbl_edges`.
            if i < 2 {
                let cx = f64::midpoint(x0, x1);
                e_hi.polyline = vec![
                    Point::new(x0, lg_nodes[a].bbox.center().y - 10.0),
                    Point::new(cx, y_sep + 8.0),
                    Point::new(x1, lg_nodes[b].bbox.center().y - 10.0),
                ];
            }
            if i < 5 {
                e_hi.label = Some(format!("lbl{i}"));
                e_hi.label_pos = Some(Point::new(
                    f64::midpoint(x0, x1),
                    lg_nodes[a].bbox.center().y - 26.0,
                ));
            }
            clean_lbl_edges.push(e_hi);
            clean_lbl_edges.push(e_lo);
        }
        let mut dirty_lbl_edges = clean_lbl_edges.clone();
        for i in 0..2_usize {
            // Undo the 2 crossings in `dirty_lbl_edges`.
            let a = i * 2;
            let b = a + 1;
            dirty_lbl_edges[i * 2].polyline = vec![
                Point::new(lg_nodes[a].bbox.right(), lg_nodes[a].bbox.center().y - 10.0),
                Point::new(lg_nodes[b].bbox.x, lg_nodes[b].bbox.center().y - 10.0),
            ];
        }
        for i in 0..5_usize {
            // Slide those 5 labels directly over target nodes.
            let b = i * 2 + 1;
            dirty_lbl_edges[i * 2].label_pos = Some(lg_nodes[b].bbox.center());
        }
        let s_clean_lbl =
            rank_routed_candidate(&lg_nodes, &clean_lbl_edges, FlowDirection::Right, None);
        let s_dirty_lbl =
            rank_routed_candidate(&lg_nodes, &dirty_lbl_edges, FlowDirection::Right, None);
        assert!(
            s_clean_lbl > s_dirty_lbl,
            "0 label overlaps + 2 crossings ({s_clean_lbl:.2}) should beat 5 label overlaps + 0 crossings ({s_dirty_lbl:.2})"
        );
    }

    #[test]
    fn scorer_does_not_trade_many_crossings_for_one_label_on_large_graph() {
        // On a large graph (120+ edges), eliminating 18+ crossings must outweigh 1 minor label hit.
        let mut nodes = Vec::new();
        for idx in 0..128_u32 {
            let row = f64::from(idx / 8);
            let col = f64::from(idx % 8);
            nodes.push(make_node(
                &format!("n{idx}"),
                None,
                false,
                Rect::new(col * 180.0, row * 160.0, 80.0, 40.0),
                &format!("N{idx}"),
            ));
        }

        let mut base_edges = Vec::new();
        for i in 0..64_usize {
            let a = i * 2;
            let b = a + 1;
            let x0 = nodes[a].bbox.right();
            let x1 = nodes[b].bbox.x;
            let cx = f64::midpoint(x0, x1);
            let y_top = nodes[a].bbox.center().y - 10.0;
            let y_sep = y_top + 39.0;

            let mut e_hi = make_edge(
                &format!("e{i}a"),
                &format!("n{a}"),
                &format!("n{b}"),
                vec![
                    Point::new(x0, y_top),
                    Point::new(cx, y_top),
                    Point::new(cx, y_top - 42.0),
                    Point::new(x1 - 4.0, y_top - 42.0),
                    Point::new(x1 - 4.0, y_top),
                    Point::new(x1, y_top),
                ],
            );
            let e_lo = make_edge(
                &format!("e{i}b"),
                &format!("n{a}"),
                &format!("n{b}"),
                vec![
                    Point::new(x0, nodes[a].bbox.center().y + 10.0),
                    Point::new(x0 + 10.0, y_sep),
                    Point::new(x1 - 10.0, y_sep),
                    Point::new(x1, nodes[b].bbox.center().y + 10.0),
                ],
            );
            if i < 24 {
                e_hi.label = Some(format!("lbl{i}"));
                e_hi.label_pos = Some(Point::new(cx, y_top - 26.0));
            }
            base_edges.push(e_hi);
            base_edges.push(e_lo);
        }

        // Candidate A: 0 crossings, 1 label overlap (single label overlaps target node).
        let mut one_lbl_edges = base_edges.clone();
        one_lbl_edges[0].label_pos = Some(nodes[1].bbox.center());

        // Candidate B: 18 orthogonal unbridged crossings (3px from corner so hops don't mask them),
        // 0 label overlaps.
        let mut many_cross_edges = base_edges;
        for i in 0..18_usize {
            let a = i * 2;
            let b = a + 1;
            let x0 = nodes[a].bbox.right();
            let x1 = nodes[b].bbox.x;
            let cx = f64::midpoint(x0, x1);
            let y_top = nodes[a].bbox.center().y - 10.0;
            many_cross_edges[i * 2].polyline = vec![
                Point::new(x0, y_top),
                Point::new(cx, y_top),
                Point::new(cx, y_top + 42.0),
                Point::new(x1 - 4.0, y_top + 42.0),
                Point::new(x1 - 4.0, y_top),
                Point::new(x1, y_top),
            ];
        }
        assert_eq!(
            count_edge_crossings_and_collinear(&many_cross_edges).crossings,
            18
        );

        let s_one_lbl = rank_routed_candidate(&nodes, &one_lbl_edges, FlowDirection::Right, None);
        let s_many_cross =
            rank_routed_candidate(&nodes, &many_cross_edges, FlowDirection::Right, None);
        assert!(
            s_one_lbl > s_many_cross + 3.0,
            "0 crossings + 1 label overlap ({s_one_lbl:.2}) should handily beat 18 crossings + 0 label overlaps ({s_many_cross:.2})"
        );
    }

    #[test]
    fn scorer_penalizes_sprawling_unreadable_canvas() {
        // Legible compact canvas (cw <= 1200) beats sprawling unreadable canvas (cw > 4000).
        let leg_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 100.0, 50.0), "Alpha"),
            make_node("b", None, false, Rect::new(220.0, 0.0, 100.0, 50.0), "Beta"),
        ];
        let leg_edges = vec![make_edge(
            "e0",
            "a",
            "b",
            vec![Point::new(100.0, 25.0), Point::new(220.0, 25.0)],
        )];
        let sprawl_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 100.0, 50.0), "Alpha"),
            make_node(
                "b",
                None,
                false,
                Rect::new(4300.0, 0.0, 100.0, 50.0),
                "Beta",
            ),
        ];
        let sprawl_edges = vec![make_edge(
            "e0",
            "a",
            "b",
            vec![Point::new(100.0, 25.0), Point::new(4300.0, 25.0)],
        )];
        let s_leg = rank_routed_candidate(&leg_nodes, &leg_edges, FlowDirection::Right, None);
        let s_sprawl =
            rank_routed_candidate(&sprawl_nodes, &sprawl_edges, FlowDirection::Right, None);
        assert!(
            s_leg > s_sprawl + 15.0,
            "legible compact canvas ({s_leg:.2}) should handily beat sprawling canvas ({s_sprawl:.2})"
        );
    }

    #[test]
    fn scorer_penalizes_tall_narrow_vertical_sprawl() {
        // Symmetrical 2D legibility: a tall narrow vertical tower (`cw=700, ch=3800`) gets
        // penalized for legibility and loses cleanly to a balanced 2D layout (`cw=1560, ch=1690`).
        let balanced_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 160.0, 80.0), "Alpha"),
            make_node(
                "b",
                None,
                false,
                Rect::new(1352.0, 0.0, 160.0, 80.0),
                "Beta",
            ),
            make_node(
                "c",
                None,
                false,
                Rect::new(0.0, 1562.0, 160.0, 80.0),
                "Gamma",
            ),
            make_node(
                "d",
                None,
                false,
                Rect::new(1352.0, 1562.0, 160.0, 80.0),
                "Delta",
            ),
        ];
        let balanced_edges = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(160.0, 40.0), Point::new(1352.0, 40.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![Point::new(160.0, 1602.0), Point::new(1352.0, 1602.0)],
            ),
        ];

        let tall_nodes = vec![
            make_node("a", None, false, Rect::new(0.0, 0.0, 160.0, 80.0), "Alpha"),
            make_node("b", None, false, Rect::new(492.0, 0.0, 160.0, 80.0), "Beta"),
            make_node(
                "c",
                None,
                false,
                Rect::new(0.0, 3672.0, 160.0, 80.0),
                "Gamma",
            ),
            make_node(
                "d",
                None,
                false,
                Rect::new(492.0, 3672.0, 160.0, 80.0),
                "Delta",
            ),
        ];
        let tall_edges = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(160.0, 40.0), Point::new(492.0, 40.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![Point::new(160.0, 3712.0), Point::new(492.0, 3712.0)],
            ),
        ];

        let (bal_w, bal_h) = canvas_extent(&balanced_nodes, &balanced_edges);
        let (tall_w, tall_h) = canvas_extent(&tall_nodes, &tall_edges);
        assert!(legibility_penalty(&tall_nodes, &tall_edges, tall_w, tall_h) > 8.0);
        assert!(
            legibility_penalty(&balanced_nodes, &balanced_edges, bal_w, bal_h)
                < legibility_penalty(&tall_nodes, &tall_edges, tall_w, tall_h) - 3.0
        );

        let s_bal =
            rank_routed_candidate(&balanced_nodes, &balanced_edges, FlowDirection::Down, None);
        let s_tall = rank_routed_candidate(&tall_nodes, &tall_edges, FlowDirection::Down, None);
        assert!(
            s_bal > s_tall + 5.0,
            "balanced 2D layout ({s_bal:.2}) should handily beat tall skyscraper ({s_tall:.2})"
        );
    }

    #[test]
    fn defect_vector_checks_edge_labels_and_shared_bus_forks() {
        // 1) Edge labels follow the analyzer: straddling the border of a container the edge
        // leaves is fine, covering an unrelated node is a collision.
        let frame_nodes = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(0.0, 0.0, 220.0, 200.0),
                "Worker",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(30.0, 80.0, 60.0, 40.0),
                "A",
            ),
            make_node(
                "out",
                None,
                false,
                Rect::new(300.0, 80.0, 60.0, 40.0),
                "Out",
            ),
        ];
        let mut e_border = make_edge(
            "e0",
            "c0.a",
            "out",
            vec![Point::new(90.0, 100.0), Point::new(300.0, 100.0)],
        );
        e_border.label = Some("Fetch Task".to_owned());
        e_border.label_pos = Some(Point::new(220.0, 100.0));
        assert_eq!(defect_vector(&frame_nodes, &[e_border.clone()])[3], 0);

        let mut e_on_node = e_border.clone();
        e_on_node.label_pos = Some(Point::new(320.0, 100.0));
        // On the node and on its "Out" caption: one label-node and one label-label overlap.
        assert_eq!(defect_vector(&frame_nodes, &[e_on_node])[3], 2);

        let mut e_inside = e_border.clone();
        e_inside.label_pos = Some(Point::new(150.0, 100.0));
        assert_eq!(defect_vector(&frame_nodes, &[e_inside])[3], 0);

        let mut e_outside = e_border;
        e_outside.label_pos = Some(Point::new(265.0, 150.0));
        assert_eq!(defect_vector(&frame_nodes, &[e_outside])[3], 0);

        // 2) Shared-endpoint bus fork does not inflate defect_vector[2], whereas a re-overlap does.
        let fork_nodes = vec![
            make_node("s", None, false, Rect::new(0.0, 80.0, 40.0, 40.0), "S"),
            make_node("t1", None, false, Rect::new(260.0, 20.0, 40.0, 40.0), "T1"),
            make_node("t2", None, false, Rect::new(260.0, 140.0, 40.0, 40.0), "T2"),
        ];
        let fork_edges = vec![
            make_edge(
                "f1",
                "s",
                "t1",
                vec![
                    Point::new(40.0, 100.0),
                    Point::new(120.0, 100.0),
                    Point::new(120.0, 40.0),
                    Point::new(260.0, 40.0),
                ],
            ),
            make_edge(
                "f2",
                "s",
                "t2",
                vec![
                    Point::new(40.0, 100.0),
                    Point::new(120.0, 100.0),
                    Point::new(120.0, 160.0),
                    Point::new(260.0, 160.0),
                ],
            ),
        ];
        assert_eq!(defect_vector(&fork_nodes, &fork_edges)[2], 0);

        let reoverlap_edges = vec![
            make_edge(
                "r1",
                "s",
                "t1",
                vec![
                    Point::new(40.0, 100.0),
                    Point::new(100.0, 100.0),
                    Point::new(100.0, 40.0),
                    Point::new(260.0, 40.0),
                ],
            ),
            make_edge(
                "r2",
                "s",
                "t2",
                vec![
                    Point::new(40.0, 100.0),
                    Point::new(100.0, 100.0),
                    Point::new(100.0, 140.0),
                    Point::new(150.0, 140.0),
                    Point::new(150.0, 40.0),
                    Point::new(230.0, 40.0),
                    Point::new(230.0, 160.0),
                    Point::new(260.0, 160.0),
                ],
            ),
        ];
        assert_eq!(defect_vector(&fork_nodes, &reoverlap_edges)[2], 1);

        // 3) Vertical wire at container.x + 10.0 across container title header is flagged.
        let hdr_nodes = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(100.0, 100.0, 220.0, 200.0),
                "Edge Ingress",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(140.0, 180.0, 60.0, 40.0),
                "A",
            ),
            make_node("out", None, false, Rect::new(80.0, 20.0, 60.0, 40.0), "Out"),
        ];
        let e_hdr = make_edge(
            "e_hdr",
            "out",
            "c0.a",
            vec![
                Point::new(110.0, 60.0),
                Point::new(110.0, 200.0),
                Point::new(140.0, 200.0),
            ],
        );
        assert_eq!(defect_vector(&hdr_nodes, &[e_hdr])[1], 1);
    }

    #[test]
    fn defect_vector_detects_own_endpoint_interior_cut_at_six_px() {
        // Reproduces the 0018.d2 pattern where an orthogonal detour cuts ~6.2px into its own
        // SqlTable endpoint bbox and must register as an edge-node overlap.
        let mut src = make_node(
            "c2.n16",
            None,
            false,
            Rect::new(1288.08, 459.40, 267.50, 156.00),
            "c2.n16",
        );
        src.shape = NodeShape::SqlTable;
        let mut dst = make_node(
            "c2.n14",
            None,
            false,
            Rect::new(1010.77, 371.20, 267.50, 112.00),
            "c2.n14",
        );
        dst.shape = NodeShape::SqlTable;
        let nodes = vec![src, dst];
        let edges = vec![make_edge(
            "e4",
            "c2.n16",
            "c2.n14",
            vec![
                Point::new(1288.08, 532.73),
                Point::new(1282.08, 532.73),
                Point::new(1282.08, 477.97),
                Point::new(1294.28, 477.97),
                Point::new(1294.28, 423.20),
                Point::new(1278.28, 423.20),
            ],
        )];
        assert!(defect_vector(&nodes, &edges)[1] >= 1);
    }

    #[test]
    fn edge_label_on_a_leaf_caption_counts_on_the_node_and_on_the_caption() {
        // 0021.d2: an edge label parked on "API Gateway 16" is a label-node overlap and a
        // label-label overlap for the analyzer, so the ranker must count both.
        let gateway = make_node(
            "gw",
            None,
            false,
            Rect::new(1550.0, 240.0, 132.0, 56.0),
            "API Gateway 16",
        );
        let a = make_node("a", None, false, Rect::new(100.0, 600.0, 120.0, 56.0), "a");
        let b = make_node("b", None, false, Rect::new(400.0, 600.0, 120.0, 56.0), "b");
        let mut edge = make_edge(
            "e",
            "a",
            "b",
            vec![Point::new(220.0, 628.0), Point::new(400.0, 628.0)],
        );
        edge.label = Some("emit event".to_owned());
        edge.label_pos = Some(Point::new(1616.0, 266.0));
        let nodes = vec![gateway, a, b];
        assert_eq!(count_label_defects(&nodes, std::slice::from_ref(&edge)), 2);

        edge.label_pos = Some(Point::new(310.0, 560.0));
        assert_eq!(count_label_defects(&nodes, &[edge]), 0);
    }
}
