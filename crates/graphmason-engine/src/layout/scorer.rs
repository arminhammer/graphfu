//! Multi-objective portfolio candidate scorer aligned with analyzer aesthetics.

use std::collections::{BTreeMap, BTreeSet};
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

    #[expect(clippy::cast_precision_loss, reason = "overlap count fits in f64")]
    {
        score -= (count_leaf_overlaps(&leaves) as f64) * 28.0;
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
            directed_total += 1;
            if moves_along_direction(sc, dc, direction) {
                consistent += 1;
            }
        }
        if si != di {
            segs.push((si, di, sc, dc));
        }
    }

    let straight_crossings = count_straight_crossings(&segs);
    #[expect(clippy::cast_precision_loss, reason = "crossing count fits in f64")]
    {
        let denom_edges = doc.edges.len().max(1) as f64;
        let cross_pen = (35.0 * (straight_crossings as f64 / denom_edges)).min(35.0)
            + (straight_crossings as f64) * 0.25;
        score -= cross_pen;
    }

    if directed_total > 0 {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let consistency = (consistent as f64) / (directed_total as f64);
        score -= (1.0 - consistency) * 16.0;
    }

    if !doc.edges.is_empty() {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let mean_len = total_manhattan / (doc.edges.len() as f64);
        score -= (mean_len / 48.0).min(18.0);
    }

    score -= aspect_and_whitespace_penalty(nodes, &[], &leaves, target_ar);
    score -= grid_track_penalty(&leaves);
    score
}

fn count_straight_crossings(segs: &[(usize, usize, Point, Point)]) -> usize {
    let mut count = 0_usize;
    for (i, &(sa, da, a1, a2)) in segs.iter().enumerate() {
        let (ax0, ax1) = (a1.x.min(a2.x), a1.x.max(a2.x));
        let (ay0, ay1) = (a1.y.min(a2.y), a1.y.max(a2.y));
        for &(sb, db, b1, b2) in segs.iter().skip(i + 1) {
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
                count += 1;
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

/// Unclamped multi-objective ranking score used by `PortfolioEngine` to avoid saturation on large graphs.
#[must_use]
pub fn rank_routed_candidate(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    let mut score = 100.0_f64;

    #[expect(clippy::cast_precision_loss, reason = "defect counts fit in f64")]
    {
        score -= (count_leaf_overlaps(&leaves) as f64) * 30.0;
    }

    let pair_metrics = count_edge_crossings_and_collinear(edges);
    // Crossings that the renderer will bridge with a line hop cost a fraction of a real crossing.
    let bridged: usize = crate::hops::plan_hops_for(nodes, edges, HOP_RADIUS, 0.0)
        .iter()
        .flatten()
        .flatten()
        .map(|h| h.members)
        .sum::<usize>()
        .min(pair_metrics.crossings);
    let edge_node_hits = count_edge_node_hits(nodes, edges);
    let label_hits = count_label_overlaps_estimate(nodes, edges);
    let label_count = edges
        .iter()
        .filter(|e| e.label.is_some() && e.label_pos.is_some())
        .count()
        + nodes
            .iter()
            .filter(|n| n.is_container && !n.label.is_empty())
            .count();

    #[expect(
        clippy::cast_precision_loss,
        reason = "crossing/overlap counts fit in f64"
    )]
    {
        let denom_edges = edges.len().max(1) as f64;
        let denom_labels = label_count.max(1) as f64;
        let effective_crossings =
            (pair_metrics.crossings - bridged) as f64 + BRIDGED_CROSSING_WEIGHT * (bridged as f64);
        let cross_ratio = effective_crossings / denom_edges;
        let cross_pen = 35.0 * cross_ratio.min(1.0)
            + 12.0 * (cross_ratio - 1.0).max(0.0)
            + effective_crossings * 0.35;
        let col_pen = (18.0 * (pair_metrics.col_pairs as f64 / denom_edges)
            + 3.5 * (pair_metrics.col_pairs.min(3) as f64)
            + pair_metrics.collinear_px * 0.025)
            .min(24.0);
        let crowd_pen = (4.0 * (pair_metrics.crowded_pairs as f64 / denom_edges)
            + 1.25 * (pair_metrics.crowded_pairs.min(4) as f64))
            .min(6.0);
        let edge_node_pen = (22.0 * (edge_node_hits as f64 / denom_edges)
            + 6.0 * (edge_node_hits.min(4) as f64)
            + (edge_node_hits as f64) * 1.5)
            .min(40.0);
        let label_pen = (14.0 * (label_hits as f64 / denom_labels)
            + 2.5 * (label_hits.min(6) as f64)
            + (label_hits as f64) * 0.5)
            .min(25.0);
        score -= cross_pen + col_pen + crowd_pen + edge_node_pen + label_pen;
    }

    let mut total_bends = 0_usize;
    let mut total_len = 0.0_f64;
    let mut detour_sum = 0.0_f64;
    let mut detour_count = 0_usize;

    for edge in edges {
        total_bends += edge.polyline.len().saturating_sub(2);
        let mut edge_len = 0.0_f64;
        for win in edge.polyline.windows(2) {
            if let (Some(&a), Some(&b)) = (win.first(), win.get(1)) {
                edge_len += (b.x - a.x).hypot(b.y - a.y);
            }
        }
        total_len += edge_len;
        if let (Some(&first), Some(&last)) = (edge.polyline.first(), edge.polyline.last()) {
            let span = (last.x - first.x).hypot(last.y - first.y);
            if span > 1.0 {
                detour_sum += (edge_len / span - 1.0).max(0.0);
                detour_count += 1;
            }
        }
    }

    if let Some(consistency) = scope_aware_flow_consistency(nodes, edges, direction) {
        score -= (1.0 - consistency) * 14.0;
    }

    if !edges.is_empty() {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let denom = edges.len() as f64;
        #[expect(clippy::cast_precision_loss, reason = "bends fit in f64")]
        let mean_bends = (total_bends as f64) / denom;
        let mean_len = total_len / denom;
        let bend_score = 1.0 / (1.0 + mean_bends / 2.0);
        score -= 6.0 * (1.0 - bend_score);

        let char_size = leaf_characteristic_size(&leaves);
        #[expect(clippy::cast_precision_loss, reason = "detour count fits in f64")]
        let mean_detour_excess = if detour_count == 0 {
            0.0
        } else {
            detour_sum / (detour_count as f64)
        };
        let relative_span = (mean_len / (2.0 * char_size) - 1.0).max(0.0);
        let edge_length_score = 1.0 / (1.0 + 0.5 * mean_detour_excess + 0.5 * relative_span);
        score -= 8.0 * (1.0 - edge_length_score);
    }

    let (cw, ch) = canvas_extent(nodes, edges);
    score -= aspect_and_whitespace_penalty(nodes, edges, &leaves, target_ar);
    score -= grid_track_penalty(&leaves);
    score -= compactness_penalty(nodes, edges, &leaves);
    score -= legibility_penalty(nodes, cw, ch);
    score
}

/// Base line-hop radius assumed when ranking (matches `SvgRenderOptions::edge_hop_radius`).
const HOP_RADIUS: f64 = 5.0;
/// Fraction of a real crossing charged for a hop-bridged crossing (matches the analyzer).
const BRIDGED_CROSSING_WEIGHT: f64 = 0.2;
/// Node-area density at which the density term saturates (matches the analyzer).
const TARGET_NODE_AREA_RATIO: f64 = 0.16;
/// Mean-edge-length / `sqrt(canvas area)` below which the economy term saturates.
const ECONOMY_FLOOR: f64 = 0.12;
/// Ratio span over which the economy term falls from `1.0` to `0.0`.
const ECONOMY_SPAN: f64 = 0.28;
/// Assumed viewport extent (in px) applied symmetrically to both width and height when checking
/// text legibility (matches the analyzer).
const LEGIBILITY_VIEW_EXTENT_PX: f64 = 1200.0;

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
    if x0 > x1 || y0 > y1 {
        return (48.0, 48.0);
    }
    (((x1 - x0) + 48.0).max(1.0), ((y1 - y0) + 48.0).max(1.0))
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

fn legibility_penalty(nodes: &[NodeLayout], cw: f64, ch: f64) -> f64 {
    let mut font_sizes: Vec<f64> = nodes
        .iter()
        .filter(|n| !n.label.is_empty())
        .map(|n| n.style.font_size.unwrap_or(14.0))
        .collect();
    if font_sizes.is_empty() {
        return 0.0;
    }
    font_sizes.sort_by(f64::total_cmp);
    let median_font = font_sizes
        .get(font_sizes.len() / 2)
        .copied()
        .unwrap_or(14.0);
    let scale = (LEGIBILITY_VIEW_EXTENT_PX / cw.max(ch).max(1.0)).min(1.0);
    let effective = median_font * scale;
    let leg = ((effective - 5.0) / 6.0).clamp(0.0, 1.0);
    10.0 * (1.0 - leg)
}

/// Mirror of the analyzer's `compactness_score` penalty (`14 * (1 - compactness)`), computed from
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
                Some((b.x - a.x).hypot(b.y - a.y))
            })
            .sum::<f64>();
    }
    let leaf_area: f64 = leaves.iter().map(|n| n.bbox.area()).sum();
    let density = (leaf_area / area / TARGET_NODE_AREA_RATIO).clamp(0.0, 1.0);
    let economy = if edges.is_empty() {
        1.0
    } else {
        #[expect(clippy::cast_precision_loss, reason = "edge count fits in f64")]
        let mean_len = total_len / (edges.len() as f64);
        1.0 - ((mean_len / area.sqrt() - ECONOMY_FLOOR) / ECONOMY_SPAN).clamp(0.0, 1.0)
    };
    14.0 * (1.0 - (density * economy).sqrt())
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
        count_edge_crossings_and_collinear(edges).col_pairs,
        count_label_overlaps_estimate(nodes, edges),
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
        for b in leaves.iter().skip(i + 1) {
            if a.bbox.overlaps_with_margin(b.bbox, -1e-3) {
                count += 1;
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
    collinear_px: f64,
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

fn scope_aware_flow_consistency(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
) -> Option<f64> {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut by_scope: BTreeMap<Option<&str>, Vec<(Point, Point)>> = BTreeMap::new();
    let mut total = 0_usize;

    for edge in edges {
        if !edge.directed || edge.bidirectional {
            continue;
        }
        let (Some(&first), Some(&last)) = (edge.polyline.first(), edge.polyline.last()) else {
            continue;
        };
        let scope = lca_container_str(
            &parent_of,
            edge.source.node_id.as_str(),
            edge.target.node_id.as_str(),
        );
        by_scope.entry(scope).or_default().push((first, last));
        total += 1;
    }

    if total == 0 {
        return None;
    }

    let mut consistent = 0_usize;
    for (scope, pairs) in by_scope {
        let best = if scope.is_some() && pairs.len() >= 2 {
            [
                FlowDirection::Down,
                FlowDirection::Right,
                FlowDirection::Up,
                FlowDirection::Left,
            ]
            .into_iter()
            .map(|dir| {
                pairs
                    .iter()
                    .filter(|&&(a, b)| moves_along_direction(a, b, dir))
                    .count()
            })
            .max()
            .unwrap_or(0)
        } else {
            pairs
                .iter()
                .filter(|&&(a, b)| moves_along_direction(a, b, direction))
                .count()
        };
        consistent += best;
    }

    #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
    Some((consistent as f64) / (total as f64))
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
    let len_a = vax.hypot(vay);
    let len_b = vbx.hypot(vby);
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
        let orig_idx = if from_start { k } else { n_segs - 1 - k };
        let (Some(&raw_first), Some(&raw_second)) = (pts.get(orig_idx), pts.get(orig_idx + 1))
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
        let len = dx.hypot(dy);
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
        && a.target.node_id != b.target.node_id
        && a.source.node_id != b.target.node_id
        && a.target.node_id != b.source.node_id
        && a.polyline
            .first()
            .zip(b.polyline.first())
            .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
    if same_src {
        return Some((true, true));
    }
    let same_dst = a.target.node_id == b.target.node_id
        && a.source.node_id != b.source.node_id
        && a.source.node_id != b.target.node_id
        && a.target.node_id != b.source.node_id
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
                ka += 1;
                continue;
            }
            if b1 <= a0 + 0.5 && (a0 - b1).abs() <= 10.0 && sb.p1.distance(sa.p0) <= 12.0 {
                kb += 1;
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
            ka += 1;
            kb += 1;
        } else if a1 < b1 {
            ka += 1;
        } else {
            kb += 1;
        }
    }

    (trunk_len >= 4.0 && min_a <= max_a && min_b <= max_b).then_some((min_a..=max_a, min_b..=max_b))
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
                    hits += 1;
                }
            } else {
                let x = a1.x;
                let y = b1.y;
                if x > b1.x.min(b2.x) + 1.0
                    && x < b1.x.max(b2.x) - 1.0
                    && y > a1.y.min(a2.y) + 1.0
                    && y < a1.y.max(a2.y) - 1.0
                {
                    hits += 1;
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
    let mut collinear = 0.0_f64;
    let mut crowded_pairs = 0_usize;

    for (i, ea) in edges.iter().enumerate() {
        let Some(raw_a) = raw_boxes.get(i).and_then(|b| *b) else {
            continue;
        };
        let trim_a = trimmed.get(i).map_or(&[][..], Vec::as_slice);
        let tbox_a = trimmed_boxes.get(i).and_then(|b| *b);
        for (j, eb) in edges.iter().enumerate().skip(i + 1) {
            if let Some(raw_b) = raw_boxes.get(j).and_then(|b| *b)
                && raw_a.overlaps_with_margin(raw_b, 2.0)
            {
                crossings += raw_pair_crossings(ea, eb);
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
                col_pairs += 1;
                collinear += pair_collinear_px;
            } else if pair_crowded_px >= NEAR_PARALLEL_MIN_LEN_PX {
                crowded_pairs += 1;
            }
        }
    }

    EdgePairMetrics {
        crossings,
        col_pairs,
        collinear_px: collinear,
        crowded_pairs,
    }
}

struct LabelHitBox {
    edge_idx: usize,
    padded: Rect,
    raw: Rect,
}

fn count_label_overlaps_estimate(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let label_boxes: Vec<LabelHitBox> = edges
        .iter()
        .enumerate()
        .filter_map(|(idx, edge)| {
            let text = edge.label.as_deref()?;
            let pos = edge.label_pos?;
            let (w, h) = crate::layout::sizing::estimate_text_box(text, 11.5);
            Some(LabelHitBox {
                edge_idx: idx,
                padded: Rect::new(
                    pos.x - w * 0.5 - 3.0,
                    pos.y - h * 0.5 - 2.0,
                    w + 6.0,
                    h + 4.0,
                ),
                raw: Rect::new(pos.x - w * 0.5, pos.y - h * 0.5, w, h),
            })
        })
        .collect();
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut hits = 0_usize;

    for (pos_idx, label) in label_boxes.iter().enumerate() {
        for other in label_boxes.iter().skip(pos_idx + 1) {
            if label.padded.overlaps_with_margin(other.padded, -1.0) {
                hits += 1;
            }
        }
        let Some(owner) = edges.get(label.edge_idx) else {
            continue;
        };
        let src = owner.source.node_id.as_str();
        let dst = owner.target.node_id.as_str();
        for node in nodes {
            if node.is_container {
                let encloses_endpoint =
                    crate::layout::routing::is_ancestor_or_same(&parent_of, src, node.id.as_str())
                        || crate::layout::routing::is_ancestor_or_same(
                            &parent_of,
                            dst,
                            node.id.as_str(),
                        );
                if encloses_endpoint {
                    let header_hit = super::routing::container_header_obstacle(node)
                        .is_some_and(|header| label.padded.overlaps_with_margin(header, -0.5));
                    let inside_frame = label.raw.x > node.bbox.x
                        && label.raw.right() < node.bbox.right()
                        && label.raw.y > node.bbox.y
                        && label.raw.bottom() < node.bbox.bottom();
                    let border_hit =
                        !inside_frame && label.raw.overlaps_with_margin(node.bbox, 0.0);
                    if header_hit || border_hit {
                        hits += 1;
                    }
                } else if label.padded.overlaps_with_margin(node.bbox, -0.5) {
                    hits += 1;
                }
            } else if label.padded.overlaps_with_margin(node.bbox, -0.5) {
                hits += 1;
            }
        }
        for (other_idx, other_edge) in edges.iter().enumerate() {
            if other_idx == label.edge_idx {
                continue;
            }
            if other_edge
                .polyline
                .windows(2)
                .any(|win| match (win.first(), win.get(1)) {
                    (Some(&a), Some(&b)) => segment_hits_rect(a, b, label.padded),
                    _ => false,
                })
            {
                hits += 1;
            }
        }
    }

    for container in nodes
        .iter()
        .filter(|n| n.is_container && !n.label.is_empty())
    {
        let text = super::sizing::clean_display_text(NodeShape::Text, &container.label);
        let (tw, th) = super::sizing::estimate_text_box(&text, 13.0);
        let hdr_rect = Rect::new(container.bbox.x + 12.0, container.bbox.y + 7.0, tw, th);
        if hdr_rect.right() > container.bbox.right() - 2.0 {
            hits += 1;
        }
        for other in nodes {
            if !other.is_container && hdr_rect.overlaps_with_margin(other.bbox, -1.0) {
                hits += 1;
            }
        }
    }

    hits
}

fn count_edge_node_hits(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let mut hits = 0;
    visit_edge_node_hits(nodes, edges, |_, _| hits += 1);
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
                if related || node.bbox.width <= 16.0 || node.bbox.height <= 16.0 {
                    continue;
                }
                Rect::new(
                    node.bbox.x + 6.0,
                    node.bbox.y + 6.0,
                    node.bbox.width - 12.0,
                    node.bbox.height - 12.0,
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

fn aspect_and_whitespace_penalty(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    leaves: &[&NodeLayout],
    target_ar: Option<f64>,
) -> f64 {
    if leaves.is_empty() {
        return 0.0;
    }
    let mut bbox = Rect::default();
    let mut first = true;
    let mut leaf_area = 0.0_f64;
    for node in leaves {
        leaf_area += node.bbox.area();
        if first {
            bbox = node.bbox;
            first = false;
        } else {
            let nx = bbox.x.min(node.bbox.x);
            let ny = bbox.y.min(node.bbox.y);
            let nr = bbox.right().max(node.bbox.right());
            let nb = bbox.bottom().max(node.bbox.bottom());
            bbox = Rect::new(nx, ny, nr - nx, nb - ny);
        }
    }
    let (cw, ch) = canvas_extent(nodes, edges);
    let ar = (cw / ch.max(1.0)).clamp(0.1, 10.0);
    let ar_err = target_ar.map_or_else(
        || ((cw.max(ch) / cw.min(ch).max(1.0)) / 1.45).ln().max(0.0),
        |target| (ar / target.clamp(0.2, 5.0)).ln().abs(),
    );
    let ar_pen = 12.0 * (1.0 - 1.0 / (1.0 + ar_err));
    let occ = (leaf_area / bbox.area().max(1.0)).clamp(0.0, 1.0);
    let ws_pen = ((1.0 - occ) * 6.0).min(6.0);

    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut container_sparsity_pen = 0.0_f64;
    for container in nodes.iter().filter(|n| n.is_container) {
        let mut child_count = 0_usize;
        let mut child_area = 0.0_f64;
        for leaf in leaves {
            if crate::layout::routing::is_ancestor_or_same(
                &parent_of,
                leaf.id.as_str(),
                container.id.as_str(),
            ) {
                child_count += 1;
                child_area += leaf.bbox.area();
            }
        }
        if child_count >= 2 {
            let c_occ = (child_area / container.bbox.area().max(1.0)).clamp(0.0, 1.0);
            if c_occ < 0.14 {
                container_sparsity_pen += (0.14 - c_occ) * 24.0;
            }
        }
    }

    ar_pen + ws_pen + container_sparsity_pen.min(6.0)
}

fn grid_track_penalty(leaves: &[&NodeLayout]) -> f64 {
    if leaves.len() <= 2 {
        return 0.0;
    }
    let mut xs: BTreeSet<i64> = BTreeSet::new();
    let mut ys: BTreeSet<i64> = BTreeSet::new();
    for node in leaves {
        let c = node.bbox.center();
        #[expect(clippy::cast_possible_truncation, reason = "track bucketing by 10px")]
        {
            xs.insert((c.x / 10.0).round() as i64);
            ys.insert((c.y / 10.0).round() as i64);
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "counts fit in f64")]
    let tracks = (xs.len() + ys.len()) as f64;
    #[expect(clippy::cast_precision_loss, reason = "node count fits in f64")]
    let n = leaves.len() as f64;
    let excess = (tracks - 2.0 * n.sqrt()).max(0.0);
    (excess * 0.45).min(6.0)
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
        assert!(legibility_penalty(&tall_nodes, tall_w, tall_h) > 9.9);
        assert!(
            legibility_penalty(&balanced_nodes, bal_w, bal_h)
                < legibility_penalty(&tall_nodes, tall_w, tall_h) - 3.0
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
    fn defect_vector_checks_container_border_labels_and_shared_bus_forks() {
        // 1) Enclosing container border straddling label vs cleanly inside vs outside.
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
        assert_eq!(defect_vector(&frame_nodes, &[e_border.clone()])[3], 1);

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
}
