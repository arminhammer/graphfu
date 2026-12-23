//! Octolinear metro routing: multi-obstacle visibility shortcuts and corner chamfers.
use crate::num::Cast as _;
use crate::num::Portable;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use super::{
    MIN_ARROW_RUN, Point, Rect, container_header_obstacle, is_ancestor_or_same, shrink_rect,
};
use crate::layout::{EdgeLayout, LayoutResult, NodeLayout};

const MAX_LOCAL_OBSTACLES: usize = 16;
const CORNER_PAD: f64 = 8.0;
const BEND_COST_PX: f64 = 8.0;
const WIRE_CLEARANCE_PX: f64 = 3.0;

fn bounds(a: Point, b: Point) -> Rect {
    Rect::new(
        a.x.min(b.x),
        a.y.min(b.y),
        (a.x - b.x).abs(),
        (a.y - b.y).abs(),
    )
}

fn orient(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn on_segment(p: Point, a: Point, b: Point) -> bool {
    p.x >= a.x.min(b.x) - 1e-6
        && p.x <= a.x.max(b.x) + 1e-6
        && p.y >= a.y.min(b.y) - 1e-6
        && p.y <= a.y.max(b.y) + 1e-6
}

fn point_to_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-9 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len_sq).clamp(0.0, 1.0);
    p.distance(Point::new(a.x + dx * t, a.y + dy * t))
}

fn segment_intersects_rect(a: Point, b: Point, r: Rect) -> bool {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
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
        } else {
            let ratio = q / p;
            if p < 0.0 {
                t0 = t0.max(ratio);
            } else {
                t1 = t1.min(ratio);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    if !bounds(a, b).overlaps_with_margin(bounds(c, d), 1e-4) {
        return false;
    }
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
        && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
    {
        return true;
    }
    (o1.abs() <= 1e-6 && on_segment(c, a, b))
        || (o2.abs() <= 1e-6 && on_segment(d, a, b))
        || (o3.abs() <= 1e-6 && on_segment(a, c, d))
        || (o4.abs() <= 1e-6 && on_segment(b, c, d))
}

fn segments_cross_or_touch(a: Point, b: Point, c: Point, d: Point, tol: f64) -> bool {
    if !bounds(a, b).overlaps_with_margin(bounds(c, d), tol) {
        return false;
    }
    if segments_cross(a, b, c, d) {
        return true;
    }
    point_to_segment_distance(a, c, d) < tol
        || point_to_segment_distance(b, c, d) < tol
        || point_to_segment_distance(c, a, b) < tol
        || point_to_segment_distance(d, a, b) < tol
}

fn is_orthogonal_segment(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= 1e-4 || (a.y - b.y).abs() <= 1e-4
}

fn is_octolinear_segment(a: Point, b: Point) -> bool {
    let dx = (a.x - b.x).abs();
    let dy = (a.y - b.y).abs();
    dx <= 1e-4 || dy <= 1e-4 || (dx - dy).abs() <= 1e-3
}

fn simplify_octolinear_polyline(pts: &[Point]) -> Vec<Point> {
    let mut dedup: Vec<Point> = Vec::with_capacity(pts.len());
    for &p in pts {
        if dedup.last().is_none_or(|prev| prev.distance(p) > 1e-4) {
            dedup.push(p);
        }
    }
    let mut out: Vec<Point> = Vec::with_capacity(dedup.len());
    for p in dedup {
        while let (Some(&a), Some(&b)) = (
            out.len().checked_sub(2).and_then(|i| out.get(i)),
            out.last(),
        ) {
            let ux = b.x - a.x;
            let uy = b.y - a.y;
            let vx = p.x - b.x;
            let vy = p.y - b.y;
            let la = ux.det_hypot(uy);
            let lb = vx.det_hypot(vy);
            if la > 1e-6 && lb > 1e-6 {
                let cross = (ux * vy - uy * vx).abs();
                let dot = ux * vx + uy * vy;
                if cross <= 1e-3 * la * lb && dot > 0.0 {
                    out.pop();
                    continue;
                }
            }
            break;
        }
        out.push(p);
    }
    out
}

fn polyline_length(pts: &[Point]) -> f64 {
    pts.windows(2)
        .filter_map(|w| {
            let [a, b] = *w else { return None };
            Some(a.distance(b))
        })
        .sum()
}

fn polyline_self_intersects(pts: &[Point]) -> bool {
    let seg_count = pts.len().saturating_sub(1);
    for i in 0..seg_count {
        let (Some(&a0), Some(&a1)) = (pts.get(i), pts.get(i.saturating_add(1))) else {
            continue;
        };
        for j in i.saturating_add(2)..seg_count {
            let (Some(&b0), Some(&b1)) = (pts.get(j), pts.get(j.saturating_add(1))) else {
                continue;
            };
            if segments_cross(a0, a1, b0, b1) {
                return true;
            }
        }
    }
    false
}

fn obstacles_for_edge(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    node_boxes: &BTreeMap<&str, Rect>,
    edges: &[EdgeLayout],
    edge_index: usize,
) -> Vec<Rect> {
    let Some(edge) = edges.get(edge_index) else {
        return Vec::new();
    };
    let src_id = edge.source.node_id.as_str();
    let dst_id = edge.target.node_id.as_str();
    let src_bbox = node_boxes.get(src_id).copied().unwrap_or_default();
    let dst_bbox = node_boxes.get(dst_id).copied().unwrap_or_default();
    let related = is_ancestor_or_same(parent_of, src_id, dst_id)
        || is_ancestor_or_same(parent_of, dst_id, src_id);

    let mut obstacles = Vec::with_capacity(nodes.len().saturating_add(edges.len()));
    for node in nodes {
        if node.id == src_id || node.id == dst_id {
            continue;
        }
        if node.is_container {
            let encloses_src = is_ancestor_or_same(parent_of, src_id, &node.id);
            let encloses_dst = is_ancestor_or_same(parent_of, dst_id, &node.id);
            if !encloses_src && !encloses_dst {
                obstacles.push(node.bbox.expand(3.0));
                continue;
            }
            if let Some(hdr) = container_header_obstacle(node)
                && !hdr.overlaps_with_margin(src_bbox, -1.0)
                && !hdr.overlaps_with_margin(dst_bbox, -1.0)
            {
                obstacles.push(hdr.expand(3.0));
            }
            if encloses_src && encloses_dst {
                let b = node.bbox;
                obstacles.extend([
                    Rect::new(b.x - 1.0, b.y, 2.0, b.height),
                    Rect::new(b.right() - 1.0, b.y, 2.0, b.height),
                    Rect::new(b.x, b.y - 1.0, b.width, 2.0),
                    Rect::new(b.x, b.bottom() - 1.0, b.width, 2.0),
                ]);
            }
        } else {
            let expanded = node.bbox.expand(4.0);
            obstacles.push(
                if expanded.overlaps_with_margin(src_bbox, -1.0)
                    || expanded.overlaps_with_margin(dst_bbox, -1.0)
                {
                    node.bbox.expand(2.0)
                } else {
                    expanded
                },
            );
        }
    }
    if !related {
        if let Some(inner_s) = shrink_rect(src_bbox, 3.0) {
            obstacles.push(inner_s);
        }
        if let Some(inner_d) = shrink_rect(dst_bbox, 3.0) {
            obstacles.push(inner_d);
        }
    }
    for (idx, other) in edges.iter().enumerate() {
        if idx != edge_index
            && let Some(lbl) = crate::hops::label_box(other)
        {
            obstacles.push(lbl.expand(3.0));
        }
    }
    obstacles
}

fn segment_clear(
    a: Point,
    b: Point,
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    skip_edge: usize,
    skip_pair: Option<(usize, usize)>,
) -> bool {
    if a.distance(b) <= 1e-4 {
        return true;
    }
    if obstacles.iter().any(|r| segment_intersects_rect(a, b, *r)) {
        return false;
    }
    !wire_segments.iter().enumerate().any(|(e_idx, segs)| {
        segs.iter().enumerate().any(|(s_idx, &(c, d))| {
            let ignored =
                e_idx == skip_edge && skip_pair.is_some_and(|(s0, s1)| s_idx == s0 || s_idx == s1);
            !ignored && segments_cross_or_touch(a, b, c, d, WIRE_CLEARANCE_PX)
        })
    })
}

fn octolinear_bridges(a: Point, b: Point, centered_splits: bool) -> Vec<Vec<Point>> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let ax = dx.abs();
    let ay = dy.abs();
    if ax <= 1e-4 || ay <= 1e-4 || (ax - ay).abs() <= 1e-3 {
        return vec![vec![a, b]];
    }
    let diag = ax.min(ay);
    let sx = dx.signum() * diag;
    let sy = dy.signum() * diag;
    let mut candidates = vec![
        vec![a, Point::new(a.x + sx, a.y + sy), b],
        vec![a, Point::new(b.x - sx, b.y - sy), b],
    ];
    if centered_splits {
        let rem_x = dx - sx;
        let rem_y = dy - sy;
        for frac in [0.5_f64, 0.25, 0.75] {
            let m1 = Point::new(a.x + rem_x * frac, a.y + rem_y * frac);
            let m2 = Point::new(m1.x + sx, m1.y + sy);
            candidates.push(vec![a, m1, m2, b]);
        }
    }
    candidates
}

fn bridge_clear_cost(
    bridge: &[Point],
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    edge_index: usize,
) -> Option<f64> {
    let mut len = 0.0_f64;
    for w in bridge.windows(2) {
        let [u, v] = *w else { continue };
        if !is_octolinear_segment(u, v)
            || !segment_clear(u, v, obstacles, wire_segments, edge_index, None)
        {
            return None;
        }
        len += u.distance(v);
    }
    let bends = (bridge.len().saturating_sub(2)).to_f64();
    Some(len + bends * BEND_COST_PX)
}

#[derive(Clone, Copy)]
struct HeapItem {
    cost: f64,
    node: usize,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.node == other.node
    }
}
impl Eq for HeapItem {}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| self.node.cmp(&other.node))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn point_inside_any(pt: Point, obstacles: &[Rect]) -> bool {
    obstacles.iter().any(|r| {
        pt.x >= r.x - 1e-4
            && pt.x <= r.right() + 1e-4
            && pt.y >= r.y - 1e-4
            && pt.y <= r.bottom() + 1e-4
    })
}

fn non_reversing_start(a: Point, b: Point, forward_dir: Point) -> bool {
    let d = a.distance(b);
    if d <= 1e-4 {
        return true;
    }
    ((b.x - a.x) * forward_dir.x + (b.y - a.y) * forward_dir.y) >= -1e-4 * d
}

fn validate_octolinear_route(
    pts: &[Point],
    base_len: f64,
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    edge_index: usize,
) -> Option<(f64, Vec<Point>)> {
    let interior = pts.get(1..pts.len().saturating_sub(1))?;
    for w in interior.windows(2) {
        let [u, v] = *w else { continue };
        if !is_octolinear_segment(u, v)
            || !segment_clear(u, v, obstacles, wire_segments, edge_index, None)
        {
            return None;
        }
    }
    let candidate = simplify_octolinear_polyline(pts);
    let n = candidate.len();
    if n < 3 || polyline_self_intersects(&candidate) {
        return None;
    }
    let (Some(&p0), Some(&p1), Some(&p_prev), Some(&p_end)) = (
        candidate.first(),
        candidate.get(1),
        candidate.get(n.saturating_sub(2)),
        candidate.last(),
    ) else {
        return None;
    };
    if !is_orthogonal_segment(p0, p1)
        || p0.manhattan(p1) + 1e-4 < MIN_ARROW_RUN
        || !is_orthogonal_segment(p_prev, p_end)
        || p_prev.manhattan(p_end) + 1e-4 < MIN_ARROW_RUN
    {
        return None;
    }
    if candidate
        .windows(2)
        .any(|w| matches!(*w, [u, v] if !is_octolinear_segment(u, v)))
    {
        return None;
    }
    let len = polyline_length(&candidate);
    (len + 2.0 < base_len).then_some((len, candidate))
}

#[expect(
    clippy::too_many_arguments,
    reason = "local 8-direction visibility Dijkstra binds anchors, terminal vectors, obstacles, and live wires"
)]
fn visibility_octolinear_dijkstra(
    p_start: Point,
    s_anchor: Point,
    s_dir: Point,
    e_anchor: Point,
    e_dir: Point,
    p_end: Point,
    base_len: f64,
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    edge_index: usize,
) -> Option<Vec<Point>> {
    let window = bounds(s_anchor, e_anchor).expand(96.0);
    let mid = Point::new(
        f64::midpoint(s_anchor.x, e_anchor.x),
        f64::midpoint(s_anchor.y, e_anchor.y),
    );
    let mut local: Vec<Rect> = obstacles
        .iter()
        .copied()
        .filter(|r| r.overlaps_with_margin(window, 0.0))
        .collect();
    local.sort_by(|a, b| {
        a.center()
            .distance(mid)
            .total_cmp(&b.center().distance(mid))
    });
    local.truncate(MAX_LOCAL_OBSTACLES);

    let mut nodes = vec![s_anchor, e_anchor];
    let mut push_wp = |pt: Point| {
        if !point_inside_any(pt, obstacles) && nodes.iter().all(|p| p.distance(pt) > 2.0) {
            nodes.push(pt);
        }
    };
    push_wp(Point::new(s_anchor.x, e_anchor.y));
    push_wp(Point::new(e_anchor.x, s_anchor.y));
    for r in local {
        let re = r.expand(CORNER_PAD);
        for c in [
            Point::new(re.x, re.y),
            Point::new(re.right(), re.y),
            Point::new(re.right(), re.bottom()),
            Point::new(re.x, re.bottom()),
        ] {
            push_wp(c);
        }
    }

    let n = nodes.len();
    let mut dist = vec![f64::INFINITY; n];
    let mut prev: Vec<Option<(usize, Vec<Point>)>> = vec![None; n];
    if let Some(d0) = dist.first_mut() {
        *d0 = 0.0;
    }
    let mut heap = BinaryHeap::from([HeapItem { cost: 0.0, node: 0 }]);

    while let Some(HeapItem { cost, node: u }) = heap.pop() {
        if u == 1 {
            break;
        }
        if cost > dist.get(u).copied().unwrap_or(f64::INFINITY) + 1e-6 {
            continue;
        }
        let Some(&pu) = nodes.get(u) else { continue };
        for v in 1..n {
            if u == v {
                continue;
            }
            let Some(&pv) = nodes.get(v) else { continue };
            let mut best_bridge: Option<(f64, Vec<Point>)> = None;
            for bridge in octolinear_bridges(pu, pv, false) {
                let Some(&first_after) = bridge.get(1) else {
                    continue;
                };
                let Some(&last_before) = bridge.len().checked_sub(2).and_then(|i| bridge.get(i))
                else {
                    continue;
                };
                if u == 0 && !non_reversing_start(pu, first_after, s_dir) {
                    continue;
                }
                if v == 1 && !non_reversing_start(pv, last_before, e_dir) {
                    continue;
                }
                let Some(seg_cost) =
                    bridge_clear_cost(&bridge, obstacles, wire_segments, edge_index)
                else {
                    continue;
                };
                if best_bridge
                    .as_ref()
                    .is_none_or(|(best_c, _)| seg_cost < *best_c)
                {
                    best_bridge = Some((seg_cost, bridge));
                }
            }
            let Some((step_cost, bridge)) = best_bridge else {
                continue;
            };
            let next_cost = cost + step_cost;
            if next_cost + 1e-6 < dist.get(v).copied().unwrap_or(f64::INFINITY) {
                if let Some(slot) = dist.get_mut(v) {
                    *slot = next_cost;
                }
                if let Some(slot) = prev.get_mut(v) {
                    *slot = Some((u, bridge));
                }
                heap.push(HeapItem {
                    cost: next_cost,
                    node: v,
                });
            }
        }
    }

    if !dist.get(1).copied().is_some_and(f64::is_finite) {
        return None;
    }
    let mut chunks: Vec<Vec<Point>> = Vec::new();
    let mut cur = 1_usize;
    while cur != 0 {
        let (p, bridge) = prev.get(cur).and_then(Option::as_ref)?;
        chunks.push(bridge.clone());
        cur = *p;
    }
    chunks.reverse();
    let mut route = vec![p_start, s_anchor];
    for chunk in chunks {
        route.extend(chunk.into_iter().skip(1));
    }
    route.push(p_end);
    validate_octolinear_route(&route, base_len, obstacles, wire_segments, edge_index)
        .map(|(_, cand)| cand)
}

fn try_octolinear_route(
    polyline: &[Point],
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    edge_index: usize,
) -> Option<Vec<Point>> {
    let n = polyline.len();
    if n < 3 {
        return None;
    }
    let (Some(&p_start), Some(&p1), Some(&p_prev), Some(&p_end)) = (
        polyline.first(),
        polyline.get(1),
        polyline.get(n.saturating_sub(2)),
        polyline.last(),
    ) else {
        return None;
    };
    if !is_orthogonal_segment(p_start, p1) || !is_orthogonal_segment(p_prev, p_end) {
        return None;
    }
    let len_s = p_start.manhattan(p1);
    let len_e = p_prev.manhattan(p_end);
    if len_s + 1e-4 < MIN_ARROW_RUN || len_e + 1e-4 < MIN_ARROW_RUN {
        return None;
    }
    let s_dir = Point::new((p1.x - p_start.x) / len_s, (p1.y - p_start.y) / len_s);
    let e_dir = Point::new((p_prev.x - p_end.x) / len_e, (p_prev.y - p_end.y) / len_e);
    let base_len = polyline_length(polyline);

    let term_s = MIN_ARROW_RUN.max(16.0).min(len_s);
    let term_e = MIN_ARROW_RUN.max(16.0).min(len_e);
    let s_anchor = Point::new(p_start.x + s_dir.x * term_s, p_start.y + s_dir.y * term_s);
    let e_anchor = Point::new(p_end.x + e_dir.x * term_e, p_end.y + e_dir.y * term_e);
    if s_anchor.distance(e_anchor) <= 4.0 {
        return None;
    }

    let mut best_direct: Option<(f64, Vec<Point>)> = None;
    for bridge in octolinear_bridges(s_anchor, e_anchor, true) {
        let Some(&first_after) = bridge.get(1) else {
            continue;
        };
        let Some(&last_before) = bridge.len().checked_sub(2).and_then(|i| bridge.get(i)) else {
            continue;
        };
        if !non_reversing_start(s_anchor, first_after, s_dir)
            || !non_reversing_start(e_anchor, last_before, e_dir)
        {
            continue;
        }
        let mut route = Vec::with_capacity(bridge.len().saturating_add(2));
        route.push(p_start);
        route.extend(bridge);
        route.push(p_end);
        if let Some((len, cand)) =
            validate_octolinear_route(&route, base_len, obstacles, wire_segments, edge_index)
            && best_direct.as_ref().is_none_or(|(bl, _)| len < *bl)
        {
            best_direct = Some((len, cand));
        }
    }
    if let Some((_, cand)) = best_direct {
        return Some(cand);
    }

    visibility_octolinear_dijkstra(
        p_start,
        s_anchor,
        s_dir,
        e_anchor,
        e_dir,
        p_end,
        base_len,
        obstacles,
        wire_segments,
        edge_index,
    )
}

fn chamfer_corners(
    polyline: &[Point],
    obstacles: &[Rect],
    wire_segments: &[Vec<(Point, Point)>],
    edge_index: usize,
) -> Option<Vec<Point>> {
    if polyline.len() < 3 {
        return None;
    }
    let mut route = Vec::new();
    route.extend(polyline.first().copied());
    let mut changed = false;
    for (turn, window) in polyline.windows(3).enumerate() {
        let [a, b, c] = *window else { continue };
        let (ax, ay) = (a.x - b.x, a.y - b.y);
        let (cx, cy) = (c.x - b.x, c.y - b.y);
        let (before, after) = (a.manhattan(b), c.manhattan(b));
        let mut cut = 120.0_f64.min(before * 0.5).min(after * 0.5);
        if turn == 0 {
            cut = cut.min(before - MIN_ARROW_RUN);
        }
        if turn.saturating_add(3) == polyline.len() {
            cut = cut.min(after - MIN_ARROW_RUN);
        }
        if before <= 1e-6 || after <= 1e-6 || (ax * cx + ay * cy).abs() > 0.001 {
            cut = 0.0;
        }
        let diagonal = std::iter::successors(Some(cut), |cut| Some(cut * 0.5))
            .take_while(|&cut| cut >= 8.0)
            .find_map(|cut| {
                let start = Point::new(b.x + ax / before * cut, b.y + ay / before * cut);
                let end = Point::new(b.x + cx / after * cut, b.y + cy / after * cut);
                segment_clear(
                    start,
                    end,
                    obstacles,
                    wire_segments,
                    edge_index,
                    Some((turn, turn.saturating_add(1))),
                )
                .then_some([start, end])
            });
        if let Some(pair) = diagonal {
            changed = true;
            route.extend(pair);
        } else {
            route.push(b);
        }
    }
    if !changed {
        return None;
    }
    route.extend(polyline.last().copied());
    let clean = simplify_octolinear_polyline(&route);
    (clean.len() >= 2).then_some(clean)
}

fn to_segments(pts: &[Point]) -> Vec<(Point, Point)> {
    pts.windows(2)
        .filter_map(|w| {
            let [a, b] = *w else { return None };
            Some((a, b))
        })
        .collect()
}

/// Convert unobstructed orthogonal routes into obstacle-aware octolinear metro polylines.
pub(crate) fn shorten(layout: &mut LayoutResult) {
    let parent_of: BTreeMap<&str, Option<&str>> = layout
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let node_boxes: BTreeMap<&str, Rect> = layout
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.bbox))
        .collect();
    let per_edge_obstacles: Vec<Vec<Rect>> = (0..layout.edges.len())
        .map(|i| obstacles_for_edge(&layout.nodes, &parent_of, &node_boxes, &layout.edges, i))
        .collect();
    let mut wire_segments: Vec<Vec<(Point, Point)>> = layout
        .edges
        .iter()
        .map(|e| to_segments(&e.polyline))
        .collect();

    for index in 0..layout.edges.len() {
        let Some(edge) = layout.edges.get(index) else {
            continue;
        };
        if edge.polyline.len() < 3 || edge.source.node_id == edge.target.node_id {
            continue;
        }
        let obstacles = per_edge_obstacles.get(index).map_or(&[][..], Vec::as_slice);
        let updated = try_octolinear_route(&edge.polyline, obstacles, &wire_segments, index)
            .or_else(|| chamfer_corners(&edge.polyline, obstacles, &wire_segments, index));
        if let Some(route) = updated {
            if let Some(segs) = wire_segments.get_mut(index) {
                *segs = to_segments(&route);
            }
            if let Some(edge_mut) = layout.edges.get_mut(index) {
                edge_mut.polyline = route;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, NodeShape, VisualStyle};
    use crate::layout::{EdgeLayout, StrategyKind, scorer};

    fn make_node(id: &str, bbox: Rect) -> NodeLayout {
        NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container: false,
            label: id.to_owned(),
            shape: NodeShape::Rectangle,
            bbox,
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }
    }

    fn make_edge(id: &str, src: &str, dst: &str, polyline: Vec<Point>) -> EdgeLayout {
        EdgeLayout {
            id: id.to_owned(),
            source: EndpointRef::node(src),
            target: EndpointRef::node(dst),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline,
            style: EdgeVisualStyle::default(),
        }
    }

    #[test]
    fn metro_threads_octolinear_diagonal_between_two_staggered_obstacles() {
        // Orthogonal perimeter route goes right past both staggered blocks before turning down;
        // centered-split octolinear bridge threads a 45-degree diagonal cleanly between them.
        let poly = vec![
            Point::new(80.0, 20.0),
            Point::new(340.0, 20.0),
            Point::new(340.0, 140.0),
        ];
        let base_len = polyline_length(&poly);
        let mut layout = LayoutResult {
            winning_strategy: StrategyKind::Layered,
            canvas: Rect::new(0.0, 0.0, 460.0, 260.0),
            nodes: vec![
                make_node("src", Rect::new(20.0, 0.0, 60.0, 40.0)),
                make_node("dst", Rect::new(310.0, 140.0, 60.0, 40.0)),
                make_node("obs1", Rect::new(90.0, 60.0, 60.0, 60.0)),
                make_node("obs2", Rect::new(250.0, 40.0, 60.0, 60.0)),
            ],
            ports: Vec::new(),
            edges: vec![make_edge("e0", "src", "dst", poly)],
            portfolio_score: 0.0,
        };
        shorten(&mut layout);
        let pts = &layout.edges[0].polyline;
        assert!(
            pts.windows(2).any(|w| {
                let dx = (w[0].x - w[1].x).abs();
                let dy = (w[0].y - w[1].y).abs();
                dx >= 8.0 && (dx - dy).abs() <= 1e-3
            }),
            "expected 45-degree segment in {pts:?}"
        );
        assert!(
            polyline_length(pts) < base_len - 5.0,
            "expected strictly shorter metro route: {pts:?}"
        );
        let n = pts.len();
        assert!(is_orthogonal_segment(pts[0], pts[1]) && pts[0].manhattan(pts[1]) >= MIN_ARROW_RUN);
        assert!(
            is_orthogonal_segment(pts[n - 2], pts[n - 1])
                && pts[n - 2].manhattan(pts[n - 1]) >= MIN_ARROW_RUN
        );
        let defects = scorer::defect_vector(&layout.nodes, &layout.edges);
        assert_eq!(defects[1], 0, "unexpected edge-node hit in {pts:?}");
    }

    #[test]
    fn metro_routes_around_two_blocking_obstacles_via_octolinear_waypoints() {
        // Both diag-first, ortho-first, and centered splits between s_anchor and e_anchor collide
        // with the two wide staggered barriers; visibility Dijkstra finds an octolinear path around them.
        let poly = vec![
            Point::new(80.0, 20.0),
            Point::new(380.0, 20.0),
            Point::new(380.0, 280.0),
        ];
        let base_len = polyline_length(&poly);
        let mut layout = LayoutResult {
            winning_strategy: StrategyKind::Layered,
            canvas: Rect::new(0.0, 0.0, 460.0, 340.0),
            nodes: vec![
                make_node("src", Rect::new(20.0, 0.0, 60.0, 40.0)),
                make_node("dst", Rect::new(350.0, 280.0, 60.0, 40.0)),
                make_node("bar1", Rect::new(95.0, 70.0, 140.0, 60.0)),
                make_node("bar2", Rect::new(190.0, 170.0, 140.0, 60.0)),
            ],
            ports: Vec::new(),
            edges: vec![make_edge("e0", "src", "dst", poly)],
            portfolio_score: 0.0,
        };
        shorten(&mut layout);
        let pts = &layout.edges[0].polyline;
        assert!(
            pts.windows(2).all(|w| is_octolinear_segment(w[0], w[1])),
            "non-octolinear segment in {pts:?}"
        );
        assert!(
            pts.windows(2).any(|w| {
                let dx = (w[0].x - w[1].x).abs();
                let dy = (w[0].y - w[1].y).abs();
                dx >= 8.0 && (dx - dy).abs() <= 1e-3
            }),
            "expected octolinear shortcut in {pts:?}"
        );
        assert!(
            polyline_length(pts) < base_len - 5.0,
            "expected shorter multi-obstacle route: {pts:?}"
        );
        let n = pts.len();
        assert!(is_orthogonal_segment(pts[0], pts[1]) && pts[0].manhattan(pts[1]) >= MIN_ARROW_RUN);
        assert!(
            is_orthogonal_segment(pts[n - 2], pts[n - 1])
                && pts[n - 2].manhattan(pts[n - 1]) >= MIN_ARROW_RUN
        );
        let defects = scorer::defect_vector(&layout.nodes, &layout.edges);
        assert_eq!(defects[1], 0, "unexpected edge-node hit in {pts:?}");
    }
}
