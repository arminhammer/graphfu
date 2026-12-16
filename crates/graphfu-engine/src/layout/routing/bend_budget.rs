//! Generalized per-edge local bend budgets and terminal arrow-run completion.

use std::collections::BTreeMap;

use crate::ir::{NodeShape, Point, PortSide, Rect};
use crate::layout::nudge::{collect_local_segments, measure_route_defects};
use crate::layout::{EdgeLayout, NodeLayout};

use super::{
    EdgeEndpointPlan, MIN_ARROW_RUN, Segment, anchor_side, choose_preferred_sides,
    collect_edge_obstacles, place_edge_labels, points_outward, route_single_edge,
    satisfies_border_plan, segment_interaction_metrics, segment_obstacle_penalty,
    simplify_orthogonal_polyline, step_outward,
};

const LOCAL_NEIGHBOR_SPAN: f64 = 300.0;
const ALL_SIDES: [PortSide; 4] = [
    PortSide::Top,
    PortSide::Bottom,
    PortSide::Left,
    PortSide::Right,
];

struct CandContext<'a> {
    obstacles: &'a [Rect],
    others: &'a [Segment],
    col_lanes: &'a [f64],
    row_lanes: &'a [f64],
}

/// Reroute excessive bends or long detours on local leaf-to-leaf neighbors (`<= 300 px` center
/// distance) when a cleaner route exists within `<= 2` bends that preserves obstacles,
/// crossings, collinearity, container border crossings, and minimum arrow runs.
pub(super) fn enforce_per_edge_bend_budgets(
    plans: &[EdgeEndpointPlan<'_>],
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    if plans.len() != routed.len() {
        return;
    }
    for (idx, plan) in plans.iter().enumerate() {
        let Some(cur_edge) = routed.get(idx).cloned() else {
            continue;
        };
        if cur_edge.source.node_id == cur_edge.target.node_id {
            continue;
        }
        let (Some(src), Some(dst)) = (
            node_map
                .get(cur_edge.source.node_id.as_str())
                .and_then(|&i| nodes.get(i)),
            node_map
                .get(cur_edge.target.node_id.as_str())
                .and_then(|&i| nodes.get(i)),
        ) else {
            continue;
        };
        if src.is_container || dst.is_container {
            continue;
        }
        let span = src.bbox.center().manhattan(dst.bbox.center());
        if span > LOCAL_NEIGHBOR_SPAN {
            continue;
        }

        let obstacles = collect_edge_obstacles(
            nodes,
            parent_of,
            cur_edge.source.node_id.as_str(),
            cur_edge.target.node_id.as_str(),
            src.bbox,
            dst.bbox,
        );
        let win = src.bbox.union(dst.bbox).expand(120.0);
        let others = collect_local_segments(routed, idx, win);
        let cur = measure_route_defects(&cur_edge.polyline, &obstacles, &others);
        if !(cur.3 > 2 || (cur.3 >= 2 && cur.4 > span * 1.45)) {
            continue;
        }
        let (col_lanes, row_lanes) = collect_lanes(&others);
        let ctx = CandContext {
            obstacles: &obstacles,
            others: &others,
            col_lanes: &col_lanes,
            row_lanes: &row_lanes,
        };
        let cur_border_ok = plan
            .border_plan
            .is_some_and(|bp| cur.0 == 0 && satisfies_border_plan(&cur_edge.polyline, bp));

        let (Some(&cur_src_pt), Some(&cur_dst_pt)) =
            (cur_edge.polyline.first(), cur_edge.polyline.last())
        else {
            continue;
        };
        let s_opts = legal_anchors(
            src,
            plan.src_side,
            cur_src_pt,
            plan.src_port.is_some(),
            choose_preferred_sides(src.bbox, dst.bbox).0,
            routed,
            idx,
        );
        let d_opts = legal_anchors(
            dst,
            plan.dst_side,
            cur_dst_pt,
            plan.dst_port.is_some(),
            choose_preferred_sides(src.bbox, dst.bbox).1,
            routed,
            idx,
        );

        let mut best_poly: Option<Vec<Point>> = None;
        let mut best_score = cur;
        for &(s_side, s_pt) in &s_opts {
            for &(d_side, d_pt) in &d_opts {
                let mut tries = Vec::new();
                collect_direct_and_routed(s_pt, s_side, d_pt, d_side, &ctx, &mut tries);
                for cand in tries {
                    if cur_border_ok
                        && let Some(bp) = plan.border_plan
                        && !satisfies_border_plan(&cand, bp)
                    {
                        continue;
                    }
                    if !outward_and_arrows_valid(
                        &cand,
                        s_side,
                        d_side,
                        cur_edge.directed,
                        cur_edge.bidirectional,
                        MIN_ARROW_RUN,
                    ) {
                        continue;
                    }
                    let sc = measure_route_defects(&cand, &obstacles, &others);
                    if sc.0 != 0 || sc.1 > cur.1 || sc.2 > cur.2 + 0.5 {
                        continue;
                    }
                    let strictly_better = (sc.3 < best_score.3 && sc.4 <= cur.4 + 24.0)
                        || (sc.3 == best_score.3 && sc.4 + 16.0 < best_score.4);
                    let beats_same_tier = best_poly.is_none() && strictly_better
                        || best_poly.is_some()
                            && ((sc.1, sc.3, sc.4) < (best_score.1, best_score.3, best_score.4));
                    if (sc.3 <= 2) && strictly_better && beats_same_tier {
                        best_score = sc;
                        best_poly = Some(cand);
                    }
                }
            }
        }
        if let Some(poly) = best_poly
            && let Some(slot) = routed.get_mut(idx)
        {
            slot.polyline = poly;
        }
    }
}

/// Complete arrowhead straight runs across all directed/bidirectional edges, upgrading
/// tight 4-point Z-edges, multi-bend hooks, and tight 2-point stubs that the slide pass cannot fix.
pub(super) fn complete_arrow_runs(edges: &mut [EdgeLayout], nodes: &[NodeLayout], min_run: f64) {
    let node_map: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();

    // Pass 1: slide penultimate run where absorbed by an earlier parallel run.
    for idx in 0..edges.len() {
        let Some(cur) = edges.get(idx).cloned() else {
            continue;
        };
        let obstacles = edge_obstacles(&cur, nodes, &node_map, &parent_of);
        let win = polyline_win(&cur.polyline).expand(120.0);
        let others = collect_local_segments(edges, idx, win);
        let mut pts = cur.polyline.clone();
        let mut updated = false;
        if cur.directed
            && slide_end_run_checked(&mut pts, min_run, cur.bidirectional, &obstacles, &others)
        {
            updated = true;
        }
        if cur.bidirectional {
            pts.reverse();
            if slide_end_run_checked(&mut pts, min_run, true, &obstacles, &others) {
                updated = true;
            }
            pts.reverse();
        }
        if updated && let Some(slot) = edges.get_mut(idx) {
            slot.polyline = pts;
        }
    }

    // Pass 2: reroute tight Z-edges, cramped multi-bend hooks, and 2-point stubs on unported leaves.
    let mut labeled_changed = false;
    for idx in 0..edges.len() {
        let Some(cur) = edges.get(idx).cloned() else {
            continue;
        };
        if !cur.directed && !cur.bidirectional {
            continue;
        }
        if cur.source.node_id == cur.target.node_id || arrows_meet_min(&cur, min_run) {
            continue;
        }
        let (Some(src), Some(dst)) = (
            node_map
                .get(cur.source.node_id.as_str())
                .and_then(|&i| nodes.get(i)),
            node_map
                .get(cur.target.node_id.as_str())
                .and_then(|&i| nodes.get(i)),
        ) else {
            continue;
        };
        let obstacles = collect_edge_obstacles(
            nodes,
            &parent_of,
            cur.source.node_id.as_str(),
            cur.target.node_id.as_str(),
            src.bbox,
            dst.bbox,
        );
        let others = collect_local_segments(edges, idx, src.bbox.union(dst.bbox).expand(160.0));
        let (col_lanes, row_lanes) = collect_lanes(&others);
        let ctx = CandContext {
            obstacles: &obstacles,
            others: &others,
            col_lanes: &col_lanes,
            row_lanes: &row_lanes,
        };
        let replacement = if cur.polyline.len() >= 4 {
            complete_multi_seg_edge(&cur, src, dst, &ctx, edges, idx, min_run)
        } else if cur.polyline.len() == 2 {
            complete_two_point_stub(&cur, src, dst, &ctx, edges, idx, min_run)
        } else {
            None
        };
        if let Some(poly) = replacement {
            if cur.label.is_some() {
                labeled_changed = true;
            }
            if let Some(slot) = edges.get_mut(idx) {
                slot.polyline = poly;
            }
        }
    }
    if labeled_changed {
        place_edge_labels(nodes, &parent_of, edges);
    }
}

fn edge_obstacles(
    edge: &EdgeLayout,
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
) -> Vec<Rect> {
    let src_bbox = node_map
        .get(edge.source.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or(Rect::default(), |n| n.bbox);
    let dst_bbox = node_map
        .get(edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or(Rect::default(), |n| n.bbox);
    collect_edge_obstacles(
        nodes,
        parent_of,
        edge.source.node_id.as_str(),
        edge.target.node_id.as_str(),
        src_bbox,
        dst_bbox,
    )
}

fn polyline_win(pts: &[Point]) -> Rect {
    let Some(&first) = pts.first() else {
        return Rect::default();
    };
    let mut r = Rect::new(first.x, first.y, 0.0, 0.0);
    for &p in pts.iter().skip(1) {
        r = r.union(Rect::new(p.x, p.y, 0.0, 0.0));
    }
    r
}

fn collect_lanes(segs: &[Segment]) -> (Vec<f64>, Vec<f64>) {
    let mut cols = Vec::new();
    let mut rows = Vec::new();
    for &seg in segs {
        if seg.is_horizontal() {
            rows.push(seg.a.y);
        } else {
            cols.push(seg.a.x);
        }
    }
    (cols, rows)
}

fn arrows_meet_min(edge: &EdgeLayout, min_run: f64) -> bool {
    let start_ok = !edge.bidirectional
        || edge
            .polyline
            .first_chunk::<2>()
            .is_some_and(|&[p0, p1]| p0.manhattan(p1) + 0.01 >= min_run);
    let end_ok = !edge.directed
        || edge
            .polyline
            .last_chunk::<2>()
            .is_some_and(|&[p2, p1]| p2.manhattan(p1) + 0.01 >= min_run);
    start_ok && end_ok
}

fn slide_end_run_checked(
    pts: &mut [Point],
    min_run: f64,
    start_has_arrow: bool,
    obstacles: &[Rect],
    others: &[Segment],
) -> bool {
    let n = pts.len();
    if n < 4 {
        return false;
    }
    let (Some(&p4), Some(&p3), Some(&p2), Some(&p1)) = (
        pts.get(n - 4),
        pts.get(n - 3),
        pts.get(n - 2),
        pts.get(n - 1),
    ) else {
        return false;
    };
    let horizontal = (p2.y - p1.y).abs() < 1e-6;
    let vertical = (p2.x - p1.x).abs() < 1e-6;
    if horizontal == vertical {
        return false;
    }
    let run = p2.manhattan(p1);
    if run + 0.01 >= min_run {
        return false;
    }
    let delta = min_run - run;
    let (ux, uy) = if horizontal {
        ((p2.x - p1.x).signum(), 0.0)
    } else {
        (0.0, (p2.y - p1.y).signum())
    };
    let n3 = Point::new(p3.x + ux * delta, p3.y + uy * delta);
    let n2 = Point::new(p2.x + ux * delta, p2.y + uy * delta);
    let before = (p3.x - p4.x) * ux + (p3.y - p4.y) * uy;
    let after = (n3.x - p4.x) * ux + (n3.y - p4.y) * uy;
    let min_absorb = if n == 4 && start_has_arrow {
        min_run
    } else {
        4.5
    };
    if after * before <= 0.0 || after.abs() < min_absorb {
        return false;
    }
    let tri_hits = |a: Point, b: Point, c: Point, d: Point| {
        [
            Segment { a, b },
            Segment { a: b, b: c },
            Segment { a: c, b: d },
        ]
    };
    let old_segs = tri_hits(p4, p3, p2, p1);
    let new_segs = tri_hits(p4, n3, n2, p1);
    let obs_before: f64 = old_segs
        .into_iter()
        .map(|s| segment_obstacle_penalty(s, obstacles))
        .sum();
    let obs_after: f64 = new_segs
        .into_iter()
        .map(|s| segment_obstacle_penalty(s, obstacles))
        .sum();
    if obs_after > obs_before + 0.01 {
        return false;
    }
    let col_before: f64 = old_segs
        .into_iter()
        .map(|s| segment_interaction_metrics(s, others).1)
        .sum();
    let col_after: f64 = new_segs
        .into_iter()
        .map(|s| segment_interaction_metrics(s, others).1)
        .sum();
    if col_after > col_before + 0.5 {
        return false;
    }
    if let Some(slot) = pts.get_mut(n - 3) {
        *slot = n3;
    }
    if let Some(slot) = pts.get_mut(n - 2) {
        *slot = n2;
    }
    true
}

fn legal_anchors(
    node: &NodeLayout,
    cur_side: PortSide,
    cur_pt: Point,
    is_ported: bool,
    preferred: PortSide,
    routed: &[EdgeLayout],
    skip_idx: usize,
) -> Vec<(PortSide, Point)> {
    if is_ported {
        if node.shape == NodeShape::SqlTable {
            let flipped = if cur_side == PortSide::Left {
                (PortSide::Right, Point::new(node.bbox.right(), cur_pt.y))
            } else {
                (PortSide::Left, Point::new(node.bbox.x, cur_pt.y))
            };
            return vec![(cur_side, cur_pt), flipped];
        }
        return vec![(cur_side, cur_pt)];
    }
    let mut sides = Vec::with_capacity(4);
    for side in [
        cur_side,
        preferred,
        PortSide::Top,
        PortSide::Bottom,
        PortSide::Left,
        PortSide::Right,
    ] {
        if !sides.contains(&side) {
            sides.push(side);
        }
    }
    sides
        .into_iter()
        .map(|side| {
            (
                side,
                stagger_face_point_avoiding(node.bbox, side, &node.id, routed, skip_idx),
            )
        })
        .collect()
}

fn stagger_face_point_avoiding(
    bbox: Rect,
    side: PortSide,
    node_id: &str,
    routed: &[EdgeLayout],
    skip_idx: usize,
) -> Point {
    let mut existing = Vec::new();
    for (idx, edge) in routed.iter().enumerate() {
        if idx == skip_idx {
            continue;
        }
        if edge.source.node_id == node_id
            && let Some(&pt) = edge.polyline.first()
            && point_on_face(bbox, side, pt)
        {
            existing.push(pt);
        }
        if edge.target.node_id == node_id
            && let Some(&pt) = edge.polyline.last()
            && point_on_face(bbox, side, pt)
        {
            existing.push(pt);
        }
    }
    let mut best_pt = face_frac_point(bbox, side, 0.5);
    let mut best_clear = -1.0_f64;
    for frac in [0.5, 0.32, 0.68, 0.22, 0.78] {
        let cand = face_frac_point(bbox, side, frac);
        let clr = if existing.is_empty() {
            f64::INFINITY
        } else {
            existing
                .iter()
                .map(|&p| p.manhattan(cand))
                .fold(f64::INFINITY, f64::min)
        };
        if clr > best_clear {
            best_clear = clr;
            best_pt = cand;
        }
    }
    best_pt
}

fn point_on_face(bbox: Rect, side: PortSide, pt: Point) -> bool {
    match side {
        PortSide::Top => (pt.y - bbox.y).abs() <= 2.0,
        PortSide::Bottom => (pt.y - bbox.bottom()).abs() <= 2.0,
        PortSide::Left => (pt.x - bbox.x).abs() <= 2.0,
        PortSide::Right => (pt.x - bbox.right()).abs() <= 2.0,
    }
}

fn face_frac_point(bbox: Rect, side: PortSide, frac: f64) -> Point {
    match side {
        PortSide::Top => Point::new(bbox.x + bbox.width * frac, bbox.y),
        PortSide::Bottom => Point::new(bbox.x + bbox.width * frac, bbox.bottom()),
        PortSide::Left => Point::new(bbox.x, bbox.y + bbox.height * frac),
        PortSide::Right => Point::new(bbox.right(), bbox.y + bbox.height * frac),
    }
}

fn outward_and_arrows_valid(
    poly: &[Point],
    src_side: PortSide,
    dst_side: PortSide,
    directed: bool,
    bidirectional: bool,
    min_run: f64,
) -> bool {
    let (Some(&[s0, s1]), Some(&[d0, d1])) = (poly.first_chunk(), poly.last_chunk()) else {
        return false;
    };
    if !points_outward(s0, s1, src_side) || !points_outward(d1, d0, dst_side) {
        return false;
    }
    let start_ok = !bidirectional || s0.manhattan(s1) + 0.01 >= min_run;
    let end_ok = !directed || d0.manhattan(d1) + 0.01 >= min_run;
    start_ok && end_ok
}

fn collect_direct_and_routed(
    src_pt: Point,
    src_side: PortSide,
    dst_pt: Point,
    dst_side: PortSide,
    ctx: &CandContext<'_>,
    out: &mut Vec<Vec<Point>>,
) {
    let s_horiz = matches!(src_side, PortSide::Left | PortSide::Right);
    let d_horiz = matches!(dst_side, PortSide::Left | PortSide::Right);
    if s_horiz == d_horiz && s_horiz && (src_pt.y - dst_pt.y).abs() <= 1.0 {
        out.push(vec![src_pt, Point::new(dst_pt.x, src_pt.y)]);
    } else if s_horiz == d_horiz && !s_horiz && (src_pt.x - dst_pt.x).abs() <= 1.0 {
        out.push(vec![src_pt, Point::new(src_pt.x, dst_pt.y)]);
    }
    if s_horiz == d_horiz {
        for frac in [0.5, 0.33, 0.67] {
            let z = if s_horiz {
                let mx = src_pt.x + (dst_pt.x - src_pt.x) * frac;
                vec![
                    src_pt,
                    Point::new(mx, src_pt.y),
                    Point::new(mx, dst_pt.y),
                    dst_pt,
                ]
            } else {
                let my = src_pt.y + (dst_pt.y - src_pt.y) * frac;
                vec![
                    src_pt,
                    Point::new(src_pt.x, my),
                    Point::new(dst_pt.x, my),
                    dst_pt,
                ]
            };
            out.push(simplify_orthogonal_polyline(&z));
        }
    } else {
        let corner = if s_horiz {
            Point::new(dst_pt.x, src_pt.y)
        } else {
            Point::new(src_pt.x, dst_pt.y)
        };
        out.push(simplify_orthogonal_polyline(&[src_pt, corner, dst_pt]));
    }
    out.push(simplify_orthogonal_polyline(&route_single_edge(
        src_pt,
        src_side,
        dst_pt,
        dst_side,
        ctx.obstacles,
        ctx.others,
        ctx.col_lanes,
        ctx.row_lanes,
    )));
}

fn ordered_perp_faces(cur_side: PortSide, owner: Rect, peer: Point) -> [PortSide; 4] {
    let horiz = matches!(cur_side, PortSide::Left | PortSide::Right);
    let first_pair = if horiz {
        if peer.y <= owner.center().y {
            [PortSide::Top, PortSide::Bottom]
        } else {
            [PortSide::Bottom, PortSide::Top]
        }
    } else if peer.x <= owner.center().x {
        [PortSide::Left, PortSide::Right]
    } else {
        [PortSide::Right, PortSide::Left]
    };
    let opp = match cur_side {
        PortSide::Left => PortSide::Right,
        PortSide::Right => PortSide::Left,
        PortSide::Top => PortSide::Bottom,
        PortSide::Bottom => PortSide::Top,
    };
    [first_pair[0], first_pair[1], opp, cur_side]
}

fn complete_multi_seg_edge(
    cur: &EdgeLayout,
    src: &NodeLayout,
    dst: &NodeLayout,
    ctx: &CandContext<'_>,
    routed: &[EdgeLayout],
    idx: usize,
    min_run: f64,
) -> Option<Vec<Point>> {
    let (&src_pt, &dst_pt) = (cur.polyline.first()?, cur.polyline.last()?);
    let s_side = anchor_side(src_pt, src.bbox);
    let d_side = anchor_side(dst_pt, dst.bbox);
    let cur_sc = measure_route_defects(&cur.polyline, ctx.obstacles, ctx.others);
    let dst_short = cur.directed
        && cur
            .polyline
            .last_chunk::<2>()
            .is_some_and(|&[a, b]| a.manhattan(b) + 0.01 < min_run);
    let src_short = cur.bidirectional
        && cur
            .polyline
            .first_chunk::<2>()
            .is_some_and(|&[a, b]| a.manhattan(b) + 0.01 < min_run);

    let mut pairs: Vec<(PortSide, Point, PortSide, Point)> = Vec::new();
    if dst_short && !dst.is_container && cur.target.port_id.is_none() {
        for alt_d in ordered_perp_faces(d_side, dst.bbox, src_pt) {
            for frac in [0.5, 0.32, 0.68] {
                pairs.push((
                    s_side,
                    src_pt,
                    alt_d,
                    face_frac_point(dst.bbox, alt_d, frac),
                ));
            }
        }
    }
    if src_short && !src.is_container && cur.source.port_id.is_none() {
        for alt_s in ordered_perp_faces(s_side, src.bbox, dst_pt) {
            for frac in [0.5, 0.32, 0.68] {
                pairs.push((
                    alt_s,
                    face_frac_point(src.bbox, alt_s, frac),
                    d_side,
                    dst_pt,
                ));
            }
        }
    }
    if cur.polyline.len() == 4
        && !src.is_container
        && !dst.is_container
        && cur.source.port_id.is_none()
        && cur.target.port_id.is_none()
    {
        for alt_s in ALL_SIDES {
            for alt_d in ALL_SIDES {
                if (alt_s, alt_d) != (s_side, d_side) {
                    pairs.push((
                        alt_s,
                        stagger_face_point_avoiding(src.bbox, alt_s, &src.id, routed, idx),
                        alt_d,
                        stagger_face_point_avoiding(dst.bbox, alt_d, &dst.id, routed, idx),
                    ));
                }
            }
        }
    }

    pick_best_arrow_completion(
        cur,
        src.is_container,
        dst.is_container,
        &pairs,
        ctx,
        cur_sc,
        min_run,
        cur_sc.4 + 140.0,
    )
}

type StubRank = (usize, usize, usize, f64);
type ArrowRank = (usize, usize, usize, usize, f64);

fn complete_two_point_stub(
    cur: &EdgeLayout,
    src: &NodeLayout,
    dst: &NodeLayout,
    ctx: &CandContext<'_>,
    routed: &[EdgeLayout],
    idx: usize,
    min_run: f64,
) -> Option<Vec<Point>> {
    if src.is_container
        || dst.is_container
        || cur.source.port_id.is_some()
        || cur.target.port_id.is_some()
    {
        return None;
    }
    let (&a, &b) = (cur.polyline.first()?, cur.polyline.last()?);
    let horizontal = (a.y - b.y).abs() < 1e-4;
    let face_pairs = if horizontal {
        [
            (PortSide::Top, PortSide::Top),
            (PortSide::Bottom, PortSide::Bottom),
        ]
    } else {
        [
            (PortSide::Left, PortSide::Left),
            (PortSide::Right, PortSide::Right),
        ]
    };
    let cur_sc = measure_route_defects(&cur.polyline, ctx.obstacles, ctx.others);
    let mut best: Option<(StubRank, Vec<Point>)> = None;
    let max_len = src.bbox.width.max(src.bbox.height) + dst.bbox.width.max(dst.bbox.height) + 120.0;

    for (fs, fd) in face_pairs {
        let s_pt = stagger_face_point_avoiding(src.bbox, fs, &src.id, routed, idx);
        let d_pt = stagger_face_point_avoiding(dst.bbox, fd, &dst.id, routed, idx);
        let mut cands = Vec::new();
        for clear in [18.0_f64, 26.0] {
            let s_out = step_outward(s_pt, fs, clear);
            let d_out = step_outward(d_pt, fd, clear);
            let c_route = if horizontal {
                let y = if fs == PortSide::Top {
                    s_out.y.min(d_out.y)
                } else {
                    s_out.y.max(d_out.y)
                };
                vec![s_pt, Point::new(s_pt.x, y), Point::new(d_pt.x, y), d_pt]
            } else {
                let x = if fs == PortSide::Left {
                    s_out.x.min(d_out.x)
                } else {
                    s_out.x.max(d_out.x)
                };
                vec![s_pt, Point::new(x, s_pt.y), Point::new(x, d_pt.y), d_pt]
            };
            cands.push(simplify_orthogonal_polyline(&c_route));
        }
        cands.push(simplify_orthogonal_polyline(&route_single_edge(
            s_pt,
            fs,
            d_pt,
            fd,
            ctx.obstacles,
            ctx.others,
            ctx.col_lanes,
            ctx.row_lanes,
        )));

        for cand in cands {
            if !outward_and_arrows_valid(&cand, fs, fd, cur.directed, cur.bidirectional, min_run) {
                continue;
            }
            let sc = measure_route_defects(&cand, ctx.obstacles, ctx.others);
            if sc.0 == 0 && sc.1 <= cur_sc.1 && sc.2 <= 0.5 && sc.4 <= max_len {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "non-negative collinear length fits in usize"
                )]
                let col_key = (sc.2 * 10.0) as usize;
                let rank: StubRank = (sc.1, col_key, sc.3, sc.4);
                if best.as_ref().is_none_or(|(b_rk, _)| rank < *b_rk) {
                    best = Some((rank, cand));
                }
            }
        }
    }
    best.map(|(_, poly)| poly)
}

#[expect(
    clippy::too_many_arguments,
    reason = "evaluates arrow-run completion candidates under obstacle and defect limits"
)]
fn pick_best_arrow_completion(
    cur: &EdgeLayout,
    src_is_container: bool,
    dst_is_container: bool,
    pairs: &[(PortSide, Point, PortSide, Point)],
    ctx: &CandContext<'_>,
    cur_sc: (usize, usize, f64, usize, f64),
    min_run: f64,
    max_len: f64,
) -> Option<Vec<Point>> {
    let mut best: Option<(ArrowRank, Vec<Point>)> = None;
    for &(s_side, s_pt, d_side, d_pt) in pairs {
        let mut cands = Vec::new();
        collect_direct_and_routed(s_pt, s_side, d_pt, d_side, ctx, &mut cands);
        for cand in cands {
            let (Some(&[s0, s1]), Some(&[d0, d1])) = (cand.first_chunk(), cand.last_chunk()) else {
                continue;
            };
            if (!src_is_container && !points_outward(s0, s1, s_side))
                || (!dst_is_container && !points_outward(d1, d0, d_side))
            {
                continue;
            }
            let start_ok = !cur.bidirectional || s0.manhattan(s1) + 0.01 >= min_run;
            let end_ok = !cur.directed || d0.manhattan(d1) + 0.01 >= min_run;
            if !start_ok || !end_ok {
                continue;
            }
            let sc = measure_route_defects(&cand, ctx.obstacles, ctx.others);
            let obs_ok = if cur_sc.0 == 0 {
                sc.0 == 0
            } else {
                sc.0 <= cur_sc.0
            };
            if obs_ok && sc.1 <= cur_sc.1 && sc.2 <= cur_sc.2 + 0.5 && sc.4 <= max_len {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "collinear length rank is small positive"
                )]
                let col_key = sc.2.round() as usize;
                let rk = (sc.0, sc.1, col_key, sc.3, sc.4);
                if best.as_ref().is_none_or(|(b_rk, _)| rk < *b_rk) {
                    best = Some((rk, cand));
                }
            }
        }
    }
    best.map(|(_, poly)| poly)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, VisualStyle};
    use crate::layout::routing::enforce_min_arrow_runs;

    fn leaf(id: &str, bbox: Rect) -> NodeLayout {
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

    #[test]
    fn enforce_min_arrow_runs_fixes_tight_four_point_z_and_two_point_stub() {
        let nodes = vec![
            leaf("a", Rect::new(100.0, 100.0, 100.0, 50.0)),
            leaf("b", Rect::new(212.0, 200.0, 100.0, 50.0)),
            leaf("c", Rect::new(100.0, 350.0, 100.0, 50.0)),
            leaf("d", Rect::new(209.0, 350.0, 100.0, 50.0)),
        ];
        let mut edges = vec![
            // Tight 4-point Z edge whose last run is only 4px.
            EdgeLayout {
                id: "z".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(200.0, 125.0),
                    Point::new(208.0, 125.0),
                    Point::new(208.0, 225.0),
                    Point::new(212.0, 225.0),
                ],
                style: EdgeVisualStyle::default(),
            },
            // Tight 2-point horizontal stub of only 9px.
            EdgeLayout {
                id: "stub".to_owned(),
                source: EndpointRef::node("c"),
                target: EndpointRef::node("d"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![Point::new(200.0, 375.0), Point::new(209.0, 375.0)],
                style: EdgeVisualStyle::default(),
            },
        ];

        enforce_min_arrow_runs(&mut edges, &nodes, MIN_ARROW_RUN);
        for edge in &edges {
            let &[p2, p1] = edge.polyline.last_chunk().expect("last segment");
            assert!(
                p2.manhattan(p1) >= MIN_ARROW_RUN - 0.01,
                "edge {} still ends in short run {:?}: {:?}",
                edge.id,
                p2.manhattan(p1),
                edge.polyline
            );
        }
    }

    #[test]
    fn bend_budget_reroutes_excessive_local_detour_within_two_bends() {
        let nodes = vec![
            leaf("s", Rect::new(40.0, 100.0, 80.0, 50.0)),
            leaf("d", Rect::new(180.0, 180.0, 80.0, 50.0)),
        ];
        let edges = [crate::ir::EdgeSpec {
            id: "e0".to_owned(),
            source: EndpointRef::node("s"),
            target: EndpointRef::node("d"),
            label: None,
            directed: true,
            bidirectional: false,
            style: EdgeVisualStyle::default(),
        }];
        let mut routed = vec![EdgeLayout {
            id: "e0".to_owned(),
            source: EndpointRef::node("s"),
            target: EndpointRef::node("d"),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: vec![
                Point::new(40.0, 125.0),
                Point::new(10.0, 125.0),
                Point::new(10.0, 40.0),
                Point::new(300.0, 40.0),
                Point::new(300.0, 205.0),
                Point::new(260.0, 205.0),
            ],
            style: EdgeVisualStyle::default(),
        }];
        let node_map = BTreeMap::from([("s", 0_usize), ("d", 1_usize)]);
        let parent_of = BTreeMap::from([("s", None), ("d", None)]);
        let plans = vec![EdgeEndpointPlan {
            edge: &edges[0],
            src_port: None,
            dst_port: None,
            src_pt_override: None,
            dst_pt_override: None,
            src_side: PortSide::Left,
            dst_side: PortSide::Right,
            src_slot: 0,
            dst_slot: 0,
            direct_coord: None,
            border_plan: None,
            clear_fan_lane: true,
        }];
        enforce_per_edge_bend_budgets(&plans, &nodes, &node_map, &parent_of, &mut routed);
        assert!(
            routed[0].polyline.len() - 2 <= 2,
            "expected <= 2 bends, got {:?}",
            routed[0].polyline
        );
    }
}
