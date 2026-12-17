//! Geometric layout-quality scoring over an [`ExtractedScene`].

use crate::num::Cast as _;
use std::ops::RangeInclusive;

use crate::analyzer::aesthetic_metrics::{DiagramAestheticMetrics, compute_aesthetic_metrics};
use crate::analyzer::extract::{ExtractedEdge, ExtractedLabel, ExtractedNode, ExtractedScene};
use crate::analyzer::geg_metrics::{GegMetrics, compute_geg_metrics};
use crate::analyzer::geometry::{
    Point, Rect, collinear_overlap_length, count_bends, orthogonality_ratio,
    point_to_polyline_distance, polyline_length, segment_intersection, segment_intersects_rect,
    trim_polyline_ends,
};
use crate::analyzer::{AnalyzeConfig, LayoutQualityReport};

const EDGE_TRIM_PX: f64 = 6.0;
const OWN_LEAF_TRIM_PX: f64 = 12.0;
const COLLINEAR_WIDTH_TOL_PX: f64 = 3.0;
const NEAR_PARALLEL_WIDTH_TOL_PX: f64 = 8.0;
/// A crossing is "bridged" when a collapsed line hop centre lies within this distance of it.
const HOP_MATCH_RADIUS_PX: f64 = 4.0;
const NEAR_PARALLEL_MIN_LEN_PX: f64 = 18.0;
const MIN_CROSSING_ANGLE_DEG: f64 = 2.5;
const BUS_END_PROXIMITY_PX: f64 = 8.0;
const BUS_CURVE_EXEMPT_RADIUS_PX: f64 = 18.0;
const BUS_CURVE_EXEMPT_MAX_ANGLE_DEG: f64 = 35.0;

fn shares_resolved_node(a: &ExtractedEdge, b: &ExtractedEdge) -> bool {
    let a_eps = [a.source_node, a.target_node];
    let b_eps = [b.source_node, b.target_node];
    a_eps
        .into_iter()
        .flatten()
        .any(|id_a| b_eps.into_iter().flatten().any(|id_b| id_a == id_b))
}

fn near_edge_endpoint(edge: &ExtractedEdge, pt: Point, tol: f64) -> bool {
    edge.points.first().is_some_and(|p| p.distance(pt) <= tol)
        || edge.points.last().is_some_and(|p| p.distance(pt) <= tol)
}

fn is_ancestor(nodes: &[ExtractedNode], mut cur: usize, ancestor: usize) -> bool {
    for _ in 0..nodes.len() {
        let Some(node) = nodes.get(cur) else {
            return false;
        };
        let Some(p) = node.parent else {
            return false;
        };
        if p == ancestor {
            return true;
        }
        cur = p;
    }
    false
}

fn is_ancestor_pair(nodes: &[ExtractedNode], a: usize, b: usize) -> bool {
    a == b || is_ancestor(nodes, a, b) || is_ancestor(nodes, b, a)
}

struct EdgePairStats {
    crossings: usize,
    bridged_crossings: usize,
    crossing_angles: Vec<f64>,
    collinear_overlaps: usize,
    collinear_length: f64,
    near_parallel_overlaps: usize,
}

struct DirectedSeg {
    orig_idx: usize,
    p0: Point,
    p1: Point,
    len: f64,
    ux: f64,
    uy: f64,
}

struct BusTrunk {
    segs_a: RangeInclusive<usize>,
    segs_b: RangeInclusive<usize>,
    trunk_points: Vec<Point>,
}

impl BusTrunk {
    fn contains_pair(&self, seg_a: usize, seg_b: usize) -> bool {
        self.segs_a.contains(&seg_a) && self.segs_b.contains(&seg_b)
    }
}

fn shared_bus_end(a: &ExtractedEdge, b: &ExtractedEdge) -> Option<(bool, bool)> {
    let share_src = a.source_node.is_some()
        && a.source_node == b.source_node
        && ![&a.source_node, &a.target_node].contains(&&b.target_node)
        && a.target_node != b.source_node
        && a.points
            .first()
            .zip(b.points.first())
            .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
    if share_src {
        return Some((true, true));
    }
    let share_dst = a.target_node.is_some()
        && a.target_node == b.target_node
        && ![&a.source_node, &a.target_node].contains(&&b.source_node)
        && a.source_node != a.target_node
        && a.points
            .last()
            .zip(b.points.last())
            .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
    if share_dst {
        return Some((false, false));
    }
    if !a.is_directed && !b.is_directed {
        let a_src_b_dst = a.source_node.is_some()
            && a.source_node == b.target_node
            && a.target_node != b.source_node
            && a.points
                .first()
                .zip(b.points.last())
                .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
        if a_src_b_dst {
            return Some((true, false));
        }
        let a_dst_b_src = a.target_node.is_some()
            && a.target_node == b.source_node
            && a.source_node != b.target_node
            && a.points
                .last()
                .zip(b.points.first())
                .is_some_and(|(pa, pb)| pa.distance(*pb) <= BUS_END_PROXIMITY_PX);
        if a_dst_b_src {
            return Some((false, true));
        }
    }
    None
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
        let (Some(&raw_a), Some(&raw_b)) = (pts.get(orig_idx), pts.get(orig_idx.saturating_add(1)))
        else {
            continue;
        };
        let (p0, p1) = if from_start {
            (raw_a, raw_b)
        } else {
            (raw_b, raw_a)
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

fn shared_bus_trunk_bounds(
    a: &[Point],
    b: &[Point],
    a_at_start: bool,
    b_at_start: bool,
) -> Option<BusTrunk> {
    let segs_a = directed_segments_from_end(a, a_at_start);
    let segs_b = directed_segments_from_end(b, b_at_start);
    let (Some(sa0), Some(sb0)) = (segs_a.first(), segs_b.first()) else {
        return None;
    };
    if sa0.p0.distance(sb0.p0) > 12.0 {
        return None;
    }

    let origin = sa0.p0;
    let tol = COLLINEAR_WIDTH_TOL_PX + 1.0;
    let mut ka = 0_usize;
    let mut kb = 0_usize;
    let mut min_a = usize::MAX;
    let mut max_a = 0_usize;
    let mut min_b = usize::MAX;
    let mut max_b = 0_usize;
    let mut trunk_len = 0.0_f64;
    let mut trunk_points = Vec::new();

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

        if trunk_points.is_empty() {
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
        let pt_first_lo = sa.p0.lerp(sa.p1, t_first_lo);
        let pt_first_hi = sa.p0.lerp(sa.p1, t_first_hi);
        let pt_second_lo = sb.p0.lerp(sb.p1, t_second_lo);
        let pt_second_hi = sb.p0.lerp(sb.p1, t_second_hi);
        if pt_first_lo.distance(pt_second_lo) > tol || pt_first_hi.distance(pt_second_hi) > tol {
            break;
        }

        if trunk_points.is_empty() {
            trunk_points.push(pt_first_lo);
        }
        trunk_points.push(pt_first_hi);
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

    if trunk_len < 4.0 || min_a > max_a || min_b > max_b {
        return None;
    }
    Some(BusTrunk {
        segs_a: min_a..=max_a,
        segs_b: min_b..=max_b,
        trunk_points,
    })
}

fn measure_edge_crossings(
    edges: &[ExtractedEdge],
    raw_boxes: &[Option<Rect>],
) -> (usize, usize, Vec<f64>) {
    let mut crossings = 0_usize;
    let mut bridged = 0_usize;
    let mut crossing_angles = Vec::new();

    for i in 0..edges.len() {
        let (Some(edge_a), Some(Some(box_a))) = (edges.get(i), raw_boxes.get(i)) else {
            continue;
        };
        let expanded_a = box_a.expanded(4.0);
        for j in i.saturating_add(1)..edges.len() {
            let (Some(edge_b), Some(Some(box_b))) = (edges.get(j), raw_boxes.get(j)) else {
                continue;
            };
            if expanded_a.intersection_rect(box_b.expanded(4.0)).is_none() {
                continue;
            }
            let shared_node = shares_resolved_node(edge_a, edge_b);
            let bus_trunk = shared_bus_end(edge_a, edge_b).and_then(|(a_s, b_s)| {
                shared_bus_trunk_bounds(&edge_a.points, &edge_b.points, a_s, b_s)
            });
            let mut pair_hits: Vec<(Point, f64)> = Vec::new();

            for seg_a in edge_a.points.windows(2) {
                let [a1, a2] = *seg_a else {
                    continue;
                };
                for seg_b in edge_b.points.windows(2) {
                    let [b1, b2] = *seg_b else {
                        continue;
                    };
                    if let Some((hit, angle)) = segment_intersection(a1, a2, b1, b2) {
                        if angle < MIN_CROSSING_ANGLE_DEG {
                            continue;
                        }
                        let endpoint_contact = shared_node
                            && (near_edge_endpoint(edge_a, hit, 4.0)
                                || near_edge_endpoint(edge_b, hit, 4.0));
                        let touching_tip = near_edge_endpoint(edge_a, hit, 2.5)
                            && near_edge_endpoint(edge_b, hit, 2.5);
                        let bus_fillet_graze = bus_trunk.as_ref().is_some_and(|trunk| {
                            angle < BUS_CURVE_EXEMPT_MAX_ANGLE_DEG
                                && point_to_polyline_distance(hit, &trunk.trunk_points)
                                    <= BUS_CURVE_EXEMPT_RADIUS_PX
                        });
                        if endpoint_contact || touching_tip || bus_fillet_graze {
                            continue;
                        }
                        if !pair_hits.iter().any(|(p, _)| p.distance(hit) <= 3.0) {
                            pair_hits.push((hit, angle));
                        }
                    }
                }
            }

            for (hit, angle) in pair_hits {
                let is_bridged = edge_a
                    .hops
                    .iter()
                    .chain(edge_b.hops.iter())
                    .any(|h| h.distance(hit) <= HOP_MATCH_RADIUS_PX)
                    || edge_a
                        .hop_spans
                        .iter()
                        .chain(edge_b.hop_spans.iter())
                        .any(|&span| {
                            point_to_polyline_distance(hit, &<[_; 2]>::from(span))
                                <= HOP_MATCH_RADIUS_PX
                        });
                if is_bridged {
                    bridged = bridged.saturating_add(1);
                } else {
                    crossings = crossings.saturating_add(1);
                    crossing_angles.push(angle);
                }
            }
        }
    }

    (crossings, bridged, crossing_angles)
}

fn measure_collinear_and_crowding(
    edges: &[ExtractedEdge],
    trimmed: &[Vec<Point>],
    trimmed_boxes: &[Option<Rect>],
) -> (usize, f64, usize) {
    let mut collinear_overlaps = 0_usize;
    let mut collinear_length = 0.0;
    let mut near_parallel_overlaps = 0_usize;

    for i in 0..trimmed.len() {
        let (Some(edge_a), Some(pts_a), Some(Some(box_a))) =
            (edges.get(i), trimmed.get(i), trimmed_boxes.get(i))
        else {
            continue;
        };
        let expanded_a = box_a.expanded(NEAR_PARALLEL_WIDTH_TOL_PX + 1.0);
        for j in i.saturating_add(1)..trimmed.len() {
            let (Some(edge_b), Some(pts_b), Some(Some(box_b))) =
                (edges.get(j), trimmed.get(j), trimmed_boxes.get(j))
            else {
                continue;
            };
            if expanded_a
                .intersection_rect(box_b.expanded(NEAR_PARALLEL_WIDTH_TOL_PX + 1.0))
                .is_none()
            {
                continue;
            }
            let bus_trunk = shared_bus_end(edge_a, edge_b)
                .and_then(|(a_s, b_s)| shared_bus_trunk_bounds(pts_a, pts_b, a_s, b_s));
            let mut pair_collinear = 0.0;
            let mut pair_crowded = 0.0;
            for (seg_a_idx, seg_a) in pts_a.windows(2).enumerate() {
                let [a1, a2] = *seg_a else {
                    continue;
                };
                for (seg_b_idx, seg_b) in pts_b.windows(2).enumerate() {
                    let [b1, b2] = *seg_b else {
                        continue;
                    };
                    if bus_trunk
                        .as_ref()
                        .is_some_and(|trunk| trunk.contains_pair(seg_a_idx, seg_b_idx))
                    {
                        continue;
                    }
                    let strict = collinear_overlap_length(a1, a2, b1, b2, COLLINEAR_WIDTH_TOL_PX);
                    let wide = collinear_overlap_length(a1, a2, b1, b2, NEAR_PARALLEL_WIDTH_TOL_PX);
                    pair_collinear += strict;
                    pair_crowded += (wide - strict).max(0.0);
                }
            }
            if pair_collinear > 0.0 {
                collinear_overlaps = collinear_overlaps.saturating_add(1);
                collinear_length += pair_collinear;
            } else if pair_crowded >= NEAR_PARALLEL_MIN_LEN_PX {
                near_parallel_overlaps = near_parallel_overlaps.saturating_add(1);
            }
        }
    }

    (collinear_overlaps, collinear_length, near_parallel_overlaps)
}

fn measure_edge_pair_metrics(
    edges: &[ExtractedEdge],
    raw_boxes: &[Option<Rect>],
    trimmed: &[Vec<Point>],
    trimmed_boxes: &[Option<Rect>],
) -> EdgePairStats {
    let (crossings, bridged_crossings, crossing_angles) = measure_edge_crossings(edges, raw_boxes);
    let (collinear_overlaps, collinear_length, near_parallel_overlaps) =
        measure_collinear_and_crowding(edges, trimmed, trimmed_boxes);

    EdgePairStats {
        crossings,
        bridged_crossings,
        crossing_angles,
        collinear_overlaps,
        collinear_length,
        near_parallel_overlaps,
    }
}

fn point_in_rect(pt: Point, r: Rect) -> bool {
    pt.x >= r.min_x && pt.x <= r.max_x && pt.y >= r.min_y && pt.y <= r.max_y
}

fn edge_related_to_container(
    nodes: &[ExtractedNode],
    edge: &ExtractedEdge,
    container: &ExtractedNode,
) -> bool {
    if edge.source_node == Some(container.id) || edge.target_node == Some(container.id) {
        return true;
    }
    if edge
        .source_node
        .is_some_and(|s| is_ancestor(nodes, s, container.id))
        || edge
            .target_node
            .is_some_and(|t| is_ancestor(nodes, t, container.id))
    {
        return true;
    }
    let exp = container.bbox.expanded(6.0);
    edge.points.first().is_some_and(|&p| point_in_rect(p, exp))
        || edge.points.last().is_some_and(|&p| point_in_rect(p, exp))
}

fn container_header_cut(
    pts: &[Point],
    container: &ExtractedNode,
    labels: &[ExtractedLabel],
) -> bool {
    let header_max_y = (container.bbox.min_y + 28.0).min(container.bbox.max_y - 1.0);
    let header_strip = Rect::new(
        container.bbox.min_x + 2.0,
        container.bbox.min_y + 1.0,
        container.bbox.max_x - 2.0,
        header_max_y,
    );
    let Some(header_lbl) = labels.iter().find(|lbl| {
        lbl.owner_node == Some(container.id)
            && lbl.bbox.min_y >= container.bbox.min_y - 2.0
            && lbl.bbox.max_y <= container.bbox.min_y + 32.0
    }) else {
        return false;
    };
    let title_zone = Rect::new(
        (header_lbl.bbox.min_x - 2.0).max(container.bbox.min_x + 1.0),
        container.bbox.min_y + 1.0,
        (header_lbl.bbox.max_x + 2.0).min(container.bbox.max_x - 1.0),
        header_max_y,
    );
    pts.windows(2).any(|w| {
        let [a, b] = *w else {
            return false;
        };
        if segment_intersects_rect(a, b, title_zone) {
            return true;
        }
        let is_horizontal_run = (a.y - b.y).abs() <= 4.0 && (a.x - b.x).abs() >= 12.0;
        is_horizontal_run && segment_intersects_rect(a, b, header_strip)
    })
}

/// Test the open intervals between boundary intersections. A terminal run through
/// the empty corner of a diamond can enter its bounding box without entering its fill.
fn enters_contour(a: Point, b: Point, outline: &[Point]) -> bool {
    if outline.is_empty() {
        return true;
    }
    let sides = outline
        .iter()
        .copied()
        .zip(outline.iter().copied().cycle().skip(1));
    let length = a.distance(b);
    if length < 1e-6 {
        return false;
    }
    let mut cuts = vec![0.0, 1.0];
    cuts.extend(sides.clone().filter_map(|(p, q)| {
        segment_intersection(a, b, p, q).map(|(hit, _)| a.distance(hit) / length)
    }));
    cuts.sort_by(f64::total_cmp);
    cuts.windows(2).any(|pair| {
        let [lo, hi] = *pair else { return false };
        if (hi - lo) * length < 0.05 {
            return false;
        }
        let mid = a.lerp(b, f64::midpoint(lo, hi));
        sides
            .clone()
            .filter(|(p, q)| {
                (p.y > mid.y) != (q.y > mid.y)
                    && mid.x < p.x + (q.x - p.x) * (mid.y - p.y) / (q.y - p.y)
            })
            .count()
            % 2
            == 1
    })
}

fn measure_edge_node_overlaps(
    edges: &[ExtractedEdge],
    trimmed: &[Vec<Point>],
    nodes: &[ExtractedNode],
    labels: &[ExtractedLabel],
) -> usize {
    let mut overlaps = 0_usize;
    for (edge, pts) in edges.iter().zip(trimmed) {
        for node in nodes {
            if node.is_container {
                if edge_related_to_container(nodes, edge, node) {
                    if container_header_cut(pts, node, labels) {
                        overlaps = overlaps.saturating_add(1);
                    }
                    continue;
                }
                if let Some(inner) = node.bbox.shrunk(2.0)
                    && pts
                        .windows(2)
                        .any(|w| matches!(*w, [a, b] if segment_intersects_rect(a, b, inner)))
                {
                    overlaps = overlaps.saturating_add(1);
                }
                continue;
            }

            let is_own = edge.source_node == Some(node.id) || edge.target_node == Some(node.id);
            if is_own {
                if let Some(inner) = node.bbox.shrunk(6.0) {
                    let deep_trimmed = trim_polyline_ends(&edge.points, OWN_LEAF_TRIM_PX);
                    if deep_trimmed
                        .windows(2)
                        .any(|w| matches!(*w, [a, b] if segment_intersects_rect(a, b, inner) && enters_contour(a,b,&node.outline)))
                    {
                        overlaps = overlaps.saturating_add(1);
                    }
                }
                continue;
            }

            if (edge.source_node.is_none()
                && edge
                    .points
                    .first()
                    .is_some_and(|p| node.bbox.distance_to_point(*p) <= 6.0))
                || (edge.target_node.is_none()
                    && edge
                        .points
                        .last()
                        .is_some_and(|p| node.bbox.distance_to_point(*p) <= 6.0))
            {
                continue;
            }

            if let Some(inner) = node.bbox.shrunk(1.5)
                && pts.windows(2).any(|w| {
                    matches!(*w, [a, b] if segment_intersects_rect(a, b, inner)
                        && enters_contour(a, b, &node.outline))
                })
            {
                overlaps = overlaps.saturating_add(1);
            }
        }
    }
    overlaps
}

fn measure_node_overlaps(nodes: &[ExtractedNode]) -> usize {
    let mut overlaps = 0_usize;
    for i in 0..nodes.len() {
        let Some(a) = nodes.get(i) else {
            continue;
        };
        for j in i.saturating_add(1)..nodes.len() {
            let Some(b) = nodes.get(j) else {
                continue;
            };
            if is_ancestor_pair(nodes, i, j) {
                continue;
            }
            if let Some(inter) = a.bbox.intersection_rect(b.bbox) {
                let min_area = a.bbox.area().min(b.bbox.area());
                if inter.width() > 2.0 && inter.height() > 2.0 && inter.area() > 0.04 * min_area {
                    overlaps = overlaps.saturating_add(1);
                }
            }
        }
    }
    overlaps
}

fn measure_label_overlaps(scene: &ExtractedScene, trimmed: &[Vec<Point>]) -> (usize, usize, usize) {
    let label_overlaps = count_label_pair_overlaps(scene);
    let label_edge_overlaps = count_label_edge_overlaps(scene, trimmed);
    let label_node_overlaps = count_label_node_overlaps(scene);
    (label_overlaps, label_edge_overlaps, label_node_overlaps)
}

fn count_label_pair_overlaps(scene: &ExtractedScene) -> usize {
    let mut label_overlaps = 0_usize;
    for i in 0..scene.labels.len() {
        let Some(a) = scene.labels.get(i) else {
            continue;
        };
        for j in i.saturating_add(1)..scene.labels.len() {
            let Some(b) = scene.labels.get(j) else {
                continue;
            };
            if let Some(inter) = a.bbox.intersection_rect(b.bbox) {
                let min_area = a.bbox.area().min(b.bbox.area());
                if inter.width() > 2.0 && inter.height() > 2.0 && inter.area() > 0.05 * min_area {
                    label_overlaps = label_overlaps.saturating_add(1);
                }
            }
        }
    }
    label_overlaps
}

fn count_label_edge_overlaps(scene: &ExtractedScene, trimmed: &[Vec<Point>]) -> usize {
    let mut overlaps = 0_usize;
    for label in &scene.labels {
        let Some(inner_non_owner) = label.bbox.shrunk(1.5) else {
            continue;
        };
        let inner_owner = label.bbox.shrunk(2.0).unwrap_or(inner_non_owner);
        for (e_idx, (edge, pts)) in scene.edges.iter().zip(trimmed).enumerate() {
            if label.owner_edge == Some(e_idx) {
                if label.has_backdrop || edge.has_edge_mask {
                    continue;
                }
                if pts
                    .windows(2)
                    .any(|w| matches!(*w, [a, b] if segment_intersects_rect(a, b, inner_owner)))
                {
                    overlaps = overlaps.saturating_add(1);
                }
                continue;
            }
            if pts
                .windows(2)
                .any(|w| matches!(*w, [a, b] if segment_intersects_rect(a, b, inner_non_owner)))
            {
                overlaps = overlaps.saturating_add(1);
            }
        }
    }
    overlaps
}

fn is_external_caption(label: Rect, owner: Rect, x_pad: f64, width_slack: f64) -> bool {
    let vertically_above = label.max_y <= owner.min_y + 4.0 && owner.min_y - label.max_y <= 28.0;
    let vertically_below = label.min_y >= owner.max_y - 4.0 && label.min_y - owner.max_y <= 28.0;
    let centered = (label.center().x - owner.center().x).abs() <= owner.width() * 0.5 + x_pad;
    let compact_width = label.width() <= owner.width() + width_slack;
    (vertically_above || vertically_below) && centered && compact_width
}

fn count_label_node_overlaps(scene: &ExtractedScene) -> usize {
    let mut overlaps = 0_usize;
    let cw = scene.canvas_width.max(1.0);
    let ch = scene.canvas_height.max(1.0);

    for label in &scene.labels {
        if label.bbox.min_x < -2.0
            || label.bbox.min_y < -2.0
            || label.bbox.max_x > cw + 2.0
            || label.bbox.max_y > ch + 2.0
        {
            overlaps = overlaps.saturating_add(1);
        }

        if let Some(owner_id) = label.owner_node
            && let Some(owner) = scene.nodes.get(owner_id)
        {
            if owner.is_container {
                if !is_external_caption(label.bbox, owner.bbox, 24.0, 48.0) {
                    let allowed = owner.bbox.expanded(4.0);
                    if label.bbox.min_x < allowed.min_x
                        || label.bbox.max_x > allowed.max_x
                        || label.bbox.min_y < allowed.min_y
                        || label.bbox.max_y > allowed.max_y
                    {
                        overlaps = overlaps.saturating_add(1);
                    }
                }
                if let Some(inner_lbl) = label.bbox.shrunk(1.5) {
                    for node in &scene.nodes {
                        if node.id == owner_id {
                            continue;
                        }
                        if node.is_container
                            && (is_ancestor(&scene.nodes, node.id, owner_id)
                                || is_ancestor(&scene.nodes, owner_id, node.id))
                        {
                            continue;
                        }
                        if let Some(inner_node) = node.bbox.shrunk(1.0)
                            && inner_lbl.intersection_rect(inner_node).is_some()
                        {
                            overlaps = overlaps.saturating_add(1);
                        }
                    }
                }
                continue;
            }

            if !is_external_caption(label.bbox, owner.bbox, 24.0, 72.0) {
                let allowed = owner.bbox.expanded(6.0);
                if label.bbox.min_x < allowed.min_x
                    || label.bbox.max_x > allowed.max_x
                    || label.bbox.min_y < allowed.min_y
                    || label.bbox.max_y > allowed.max_y
                {
                    overlaps = overlaps.saturating_add(1);
                }
            }
            if let Some(inner_lbl) = label.bbox.shrunk(1.5) {
                for node in &scene.nodes {
                    if node.id != owner_id
                        && !node.is_container
                        && let Some(inner_node) = node.bbox.shrunk(1.0)
                        && inner_lbl.intersection_rect(inner_node).is_some()
                    {
                        overlaps = overlaps.saturating_add(1);
                    }
                }
            }
            continue;
        }

        let Some(inner_lbl) = label.bbox.shrunk(1.0) else {
            continue;
        };
        for node in &scene.nodes {
            if !node.is_container {
                if let Some(inner_node) = node.bbox.shrunk(1.0)
                    && inner_lbl.intersection_rect(inner_node).is_some()
                {
                    overlaps = overlaps.saturating_add(1);
                }
                continue;
            }
            if let Some(e_idx) = label.owner_edge
                && let Some(edge) = scene.edges.get(e_idx)
                && !edge_related_to_container(&scene.nodes, edge, node)
                && let Some(inner_node) = node.bbox.shrunk(1.0)
                && inner_lbl.intersection_rect(inner_node).is_some()
            {
                overlaps = overlaps.saturating_add(1);
            }
        }
    }
    overlaps
}

struct ScoreInputs<'a> {
    detected_nodes: usize,
    detected_edges: usize,
    detected_labels: usize,
    pair_stats: &'a EdgePairStats,
    edge_node_overlaps: usize,
    node_overlaps: usize,
    label_overlaps: usize,
    label_edge_overlaps: usize,
    label_node_overlaps: usize,
    min_crossing_angle_deg: Option<f64>,
    geg: &'a GegMetrics,
    aesthetics: &'a DiagramAestheticMetrics,
    compactness_score: f64,
    legibility_score: f64,
}

/// The rank penalties the analyzer subtracts from `100`, one per readability criterion. The
/// engine's ranker (`graphfu_engine::layout::scorer::RankTerms`) mirrors these field by field.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RankTerms {
    /// Edge crossings (hop-bridged ones at [`crate::analyzer::BRIDGED_CROSSING_WEIGHT`]).
    pub crossings: f64,
    /// Collinear edge overlaps.
    pub collinear: f64,
    /// Edges cutting through nodes.
    pub edge_node: f64,
    /// Overlapping leaf nodes.
    pub node_overlap: f64,
    /// Label collisions with labels, edges and nodes.
    pub labels: f64,
    /// Sharp crossing angles.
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
    /// Wasted whitespace.
    pub whitespace: f64,
    /// Sparse canvas and long edges relative to it.
    pub compactness: f64,
    /// Text too small at viewing size.
    pub legibility: f64,
    /// Stress, neighbourhood preservation and edge-length deviation.
    pub geg: f64,
}

impl RankTerms {
    /// Each term with its name, in a stable order.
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

fn compute_rank_terms(inputs: &ScoreInputs<'_>) -> RankTerms {
    if inputs.detected_nodes == 0 && inputs.detected_edges == 0 {
        return RankTerms::default();
    }

    let denom_edges = inputs.detected_edges.max(1).to_f64();
    let denom_nodes = inputs.detected_nodes.max(1).to_f64();
    let denom_labels = inputs.detected_labels.max(1).to_f64();

    let weighted_crossings = inputs.pair_stats.crossings.to_f64()
        + crate::analyzer::BRIDGED_CROSSING_WEIGHT * inputs.pair_stats.bridged_crossings.to_f64();
    let crossing_pen = (35.0 * (weighted_crossings / denom_edges)).min(35.0);
    let collinear_pen = (18.0 * (inputs.pair_stats.collinear_overlaps.to_f64() / denom_edges)
        + 3.5 * (inputs.pair_stats.collinear_overlaps.min(3).to_f64()))
    .min(20.0);
    let edge_node_pen = (22.0 * (inputs.edge_node_overlaps.to_f64() / denom_edges)
        + 6.0 * (inputs.edge_node_overlaps.min(4).to_f64()))
    .min(34.0);
    let node_pen = (23.0 * (inputs.node_overlaps.to_f64() / denom_nodes)
        + 4.5 * (inputs.node_overlaps.min(3).to_f64()))
    .min(28.0);
    let total_label_defects = inputs
        .label_overlaps
        .saturating_add(inputs.label_edge_overlaps)
        .saturating_add(inputs.label_node_overlaps);
    let label_pen = (14.0 * (total_label_defects.to_f64() / denom_labels)
        + 2.5 * (total_label_defects.min(6).to_f64()))
    .min(22.0);
    let angle_pen = inputs
        .min_crossing_angle_deg
        .map_or(0.0, |a| if a < 45.0 { (45.0 - a) * 0.18 } else { 0.0 });
    // Ordered parallel "metro line" bundles are intentional: crowding is only a mild nudge.
    let crowding_pen = (4.0 * (inputs.pair_stats.near_parallel_overlaps.to_f64() / denom_edges)
        + 1.0 * (inputs.pair_stats.near_parallel_overlaps.min(4).to_f64()))
    .min(5.0);

    let flow_pen = 12.0 * (1.0 - inputs.aesthetics.directed_flow_consistency);
    let bend_pen = 6.0 * (1.0 - inputs.aesthetics.bend_score);
    let length_pen = 8.0 * (1.0 - inputs.aesthetics.edge_length_score);
    let grid_pen = 5.5 * (1.0 - inputs.aesthetics.grid_alignment_score);
    let aspect_pen = 12.0 * (1.0 - inputs.aesthetics.aspect_ratio_score);
    let whitespace_pen = 4.0 * ((inputs.aesthetics.wasted_whitespace_ratio - 0.40).max(0.0) / 0.60);
    let compactness_pen = COMPACTNESS_WEIGHT * (1.0 - inputs.compactness_score);
    let legibility_pen = LEGIBILITY_WEIGHT * (1.0 - inputs.legibility_score);
    let geg_pen = if inputs.detected_nodes >= 4 && inputs.detected_edges >= 2 {
        let triad = (inputs.geg.kruskal_stress
            + inputs.geg.neighborhood_preservation
            + inputs.geg.edge_length_deviation)
            / 3.0;
        8.0 * (1.0 - triad)
    } else {
        0.0
    };

    RankTerms {
        crossings: crossing_pen,
        collinear: collinear_pen,
        edge_node: edge_node_pen,
        node_overlap: node_pen,
        labels: label_pen,
        crossing_angle: angle_pen,
        crowding: crowding_pen,
        flow: flow_pen,
        bends: bend_pen,
        edge_length: length_pen,
        grid: grid_pen,
        aspect: aspect_pen,
        whitespace: whitespace_pen,
        compactness: compactness_pen,
        legibility: legibility_pen,
        geg: geg_pen,
    }
}

/// Node-area density at which the density term saturates at `1.0`.
const TARGET_NODE_AREA_RATIO: f64 = 0.16;
/// Node-area density at which the density term reaches `0.0`. Density is scored on a log scale
/// between this and [`TARGET_NODE_AREA_RATIO`], so halving it costs the same at any size: on a
/// linear scale a sparse drawing barely paid for doubling its canvas, and the stage 5 blind review
/// preferred the denser drawing of `0038` and `0050` that the analyzer scored lower.
const SPARSE_NODE_AREA_RATIO: f64 = 0.025;
/// Weight of the compactness penalty, refit with [`SPARSE_NODE_AREA_RATIO`] on the recorded
/// preferences (`tests/fixtures/preferences`).
const COMPACTNESS_WEIGHT: f64 = 18.0;
/// Mean-edge-length / `sqrt(canvas area)` below which the economy term saturates at `1.0`.
const ECONOMY_FLOOR: f64 = 0.12;
/// Ratio span over which the economy term falls from `1.0` to `0.0`.
const ECONOMY_SPAN: f64 = 0.28;

/// Node-area density in `0.0..=1.0` on a log scale from [`SPARSE_NODE_AREA_RATIO`] to
/// [`TARGET_NODE_AREA_RATIO`].
fn log_density(node_area_ratio: f64) -> f64 {
    ((node_area_ratio.max(1e-9) / SPARSE_NODE_AREA_RATIO).ln()
        / (TARGET_NODE_AREA_RATIO / SPARSE_NODE_AREA_RATIO).ln())
    .clamp(0.0, 1.0)
}

/// Compactness in `0.0..=1.0`: geometric mean of node-area density and edge economy.
fn compute_compactness(node_area_ratio: f64, edge_length_ratio: f64, detected_edges: usize) -> f64 {
    let density = log_density(node_area_ratio);
    let economy = if detected_edges == 0 {
        1.0
    } else {
        1.0 - ((edge_length_ratio - ECONOMY_FLOOR) / ECONOMY_SPAN).clamp(0.0, 1.0)
    };
    (density * economy).sqrt()
}

/// Fraction of the canvas covered by leaf node boxes.
fn leaf_area_ratio(scene: &ExtractedScene, canvas_area: f64) -> f64 {
    let leaf_area: f64 = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox.area())
        .sum();
    (leaf_area / canvas_area).clamp(0.0, 1.0)
}

/// Effective text size at viewing size (`px`) where legibility reaches zero.
const ILLEGIBLE_TEXT_PX: f64 = 1.0;
/// Effective text size (`px`) at which legibility saturates.
const LEGIBLE_TEXT_PX: f64 = 11.0;
/// Rank points a drawing loses when its text is illegible at viewing size.
const LEGIBILITY_WEIGHT: f64 = 25.0;
/// Label bbox height is roughly `1.2x` the font size.
const LABEL_HEIGHT_PER_FONT_PX: f64 = 1.2;

/// `(effective_text_px, legibility_score)` for a canvas fit inside `view_extent` along both width
/// and height (scaled down only).
fn compute_legibility(
    labels: &[ExtractedLabel],
    canvas_width: f64,
    canvas_height: f64,
    view_extent: f64,
) -> (f64, f64) {
    let mut heights: Vec<f64> = labels.iter().map(|l| l.bbox.height()).collect();
    if heights.is_empty() {
        return (0.0, 1.0);
    }
    heights.sort_by(f64::total_cmp);
    let median = heights.get(heights.len() / 2).copied().unwrap_or(0.0);
    let scale = (view_extent / canvas_width.max(canvas_height).max(1.0)).min(1.0);
    let effective = median / LABEL_HEIGHT_PER_FONT_PX * scale;
    (effective, legibility_from_effective_px(effective))
}

/// Legibility in `[0, 1]` from the effective text size: log-scaled between
/// [`ILLEGIBLE_TEXT_PX`] and [`LEGIBLE_TEXT_PX`], so halving the text size costs the same at every
/// size. A linear ramp from 5 px saturated at zero for every large diagram and could not tell a
/// compact drawing from a skyscraper twice its height (blind review, `0048` and `0049`).
fn legibility_from_effective_px(effective: f64) -> f64 {
    ((effective.max(1e-6) / ILLEGIBLE_TEXT_PX).ln() / (LEGIBLE_TEXT_PX / ILLEGIBLE_TEXT_PX).ln())
        .clamp(0.0, 1.0)
}

/// Compute a full [`LayoutQualityReport`] from an [`ExtractedScene`].
#[must_use]
pub fn score_scene(scene: &ExtractedScene, config: &AnalyzeConfig) -> LayoutQualityReport {
    score_scene_with_rank(scene, config).0
}

pub(crate) fn score_scene_with_rank(
    scene: &ExtractedScene,
    config: &AnalyzeConfig,
) -> (LayoutQualityReport, f64) {
    let (report, terms) = score_scene_with_terms(scene, config);
    (report, terms.score())
}

pub(crate) fn score_scene_with_terms(
    scene: &ExtractedScene,
    config: &AnalyzeConfig,
) -> (LayoutQualityReport, RankTerms) {
    let cw = scene.canvas_width.max(1.0);
    let ch = scene.canvas_height.max(1.0);
    let aspect_ratio = cw.max(ch) / cw.min(ch);

    let detected_nodes = scene.nodes.iter().filter(|n| !n.is_container).count();
    let detected_containers = scene.nodes.iter().filter(|n| n.is_container).count();
    let detected_edges = scene.edges.len();
    let detected_labels = scene.labels.len();

    let raw_boxes: Vec<Option<Rect>> = scene
        .edges
        .iter()
        .map(|e| Rect::from_points(&e.points))
        .collect();
    let trimmed: Vec<Vec<Point>> = scene
        .edges
        .iter()
        .map(|e| trim_polyline_ends(&e.points, EDGE_TRIM_PX))
        .collect();
    let trimmed_boxes: Vec<Option<Rect>> =
        trimmed.iter().map(|pts| Rect::from_points(pts)).collect();

    let pair_stats = measure_edge_pair_metrics(&scene.edges, &raw_boxes, &trimmed, &trimmed_boxes);
    let edge_node_overlaps =
        measure_edge_node_overlaps(&scene.edges, &trimmed, &scene.nodes, &scene.labels);
    let node_overlaps = measure_node_overlaps(&scene.nodes);
    let (label_overlaps, label_edge_overlaps, label_node_overlaps) =
        measure_label_overlaps(scene, &trimmed);

    let min_crossing_angle_deg = pair_stats
        .crossing_angles
        .iter()
        .copied()
        .min_by(f64::total_cmp);
    let mean_crossing_angle_deg = if pair_stats.crossing_angles.is_empty() {
        None
    } else {
        Some(
            pair_stats.crossing_angles.iter().sum::<f64>()
                / pair_stats.crossing_angles.len().to_f64(),
        )
    };

    let mut total_edge_length = 0.0;
    let mut ortho_weighted = 0.0;
    let mut total_edge_bends = 0_usize;
    let mut edge_lengths = Vec::with_capacity(scene.edges.len());
    for edge in &scene.edges {
        let len = polyline_length(&edge.points);
        edge_lengths.push(len);
        total_edge_length += len;
        ortho_weighted += len * orthogonality_ratio(&edge.points);
        total_edge_bends = total_edge_bends.saturating_add(count_bends(&edge.points));
    }

    let geg = compute_geg_metrics(scene, &edge_lengths, pair_stats.crossings);

    let mean_edge_length = if detected_edges == 0 {
        0.0
    } else {
        total_edge_length / detected_edges.to_f64()
    };
    let mean_edge_bends = if detected_edges == 0 {
        0.0
    } else {
        total_edge_bends.to_f64() / detected_edges.to_f64()
    };
    let orthogonality_ratio = if total_edge_length <= 1e-9 {
        1.0
    } else {
        ortho_weighted / total_edge_length
    };

    let node_area_ratio = leaf_area_ratio(scene, cw * ch);

    let aesthetics = compute_aesthetic_metrics(
        scene,
        &edge_lengths,
        mean_edge_length,
        mean_edge_bends,
        config,
    );

    let edge_length_ratio = mean_edge_length / (cw * ch).sqrt();
    let compactness_score = compute_compactness(node_area_ratio, edge_length_ratio, detected_edges);

    let (effective_text_px, legibility_score) =
        compute_legibility(&scene.labels, cw, ch, config.target_view_width);

    let rank_terms = compute_rank_terms(&ScoreInputs {
        detected_nodes,
        detected_edges,
        detected_labels,
        pair_stats: &pair_stats,
        edge_node_overlaps,
        node_overlaps,
        label_overlaps,
        label_edge_overlaps,
        label_node_overlaps,
        min_crossing_angle_deg,
        geg: &geg,
        aesthetics: &aesthetics,
        compactness_score,
        legibility_score,
    });

    let report = LayoutQualityReport {
        patterns: crate::analyzer::patterns::measure(scene, config),
        source: None,
        dialect: scene.dialect,
        mode_used: scene.mode_used,
        canvas_width: cw,
        canvas_height: ch,
        aspect_ratio,
        detected_nodes,
        detected_containers,
        detected_edges,
        detected_labels,
        edge_crossings: pair_stats.crossings,
        edge_hops: pair_stats.bridged_crossings,
        collinear_edge_overlaps: pair_stats.collinear_overlaps,
        collinear_overlap_length: pair_stats.collinear_length,
        min_crossing_angle_deg,
        mean_crossing_angle_deg,
        edge_node_overlaps,
        node_overlaps,
        label_overlaps,
        label_edge_overlaps,
        label_node_overlaps,
        total_edge_length,
        mean_edge_length,
        total_edge_bends,
        mean_edge_bends,
        orthogonality_ratio,
        node_area_ratio,
        kruskal_stress: geg.kruskal_stress,
        edge_length_deviation: geg.edge_length_deviation,
        node_resolution: geg.node_resolution,
        node_uniformity: geg.node_uniformity,
        neighborhood_preservation: geg.neighborhood_preservation,
        edge_crossings_score: geg.edge_crossings_score,
        dag_likeness: aesthetics.dag_likeness,
        raw_flow_consistency: aesthetics.raw_flow_consistency,
        directed_flow_consistency: aesthetics.directed_flow_consistency,
        bend_score: aesthetics.bend_score,
        edge_length_score: aesthetics.edge_length_score,
        distinct_x_tracks: aesthetics.distinct_x_tracks,
        distinct_y_tracks: aesthetics.distinct_y_tracks,
        grid_alignment_score: aesthetics.grid_alignment_score,
        aspect_ratio_error: aesthetics.aspect_ratio_error,
        aspect_ratio_score: aesthetics.aspect_ratio_score,
        wasted_whitespace_ratio: aesthetics.wasted_whitespace_ratio,
        whitespace_efficiency: aesthetics.whitespace_efficiency,
        edge_length_ratio,
        compactness_score,
        effective_text_px,
        legibility_score,
        overall_score: rank_terms.score().clamp(0.0, 100.0),
    };
    (report, rank_terms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::AnalyzeError;
    use crate::analyzer::{AnalysisMode, AnalyzeConfig, SvgDialect, analyze_svg_str};

    #[test]
    fn shared_endpoint_edges_and_nested_containers_do_not_trigger_false_overlaps() {
        let scene = ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Generic,
            canvas_width: 400.0,
            canvas_height: 300.0,
            nodes: vec![
                ExtractedNode {
                    outline: Vec::new(),
                    id: 0,
                    key: None,
                    bbox: Rect::new(20.0, 20.0, 380.0, 280.0),
                    is_container: true,
                    parent: None,
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 1,
                    key: None,
                    bbox: Rect::new(40.0, 40.0, 120.0, 90.0),
                    is_container: false,
                    parent: Some(0),
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 2,
                    key: None,
                    bbox: Rect::new(260.0, 40.0, 340.0, 90.0),
                    is_container: false,
                    parent: Some(0),
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 3,
                    key: None,
                    bbox: Rect::new(260.0, 180.0, 340.0, 230.0),
                    is_container: false,
                    parent: Some(0),
                },
            ],
            edges: vec![
                ExtractedEdge {
                    points: vec![Point::new(120.0, 65.0), Point::new(260.0, 65.0)],
                    source_node: Some(1),
                    target_node: Some(2),
                    is_directed: false,
                    has_edge_mask: false,
                    hops: Vec::new(),
                    hop_spans: Vec::new(),
                },
                ExtractedEdge {
                    points: vec![Point::new(120.0, 65.0), Point::new(260.0, 205.0)],
                    source_node: Some(1),
                    target_node: Some(3),
                    is_directed: false,
                    has_edge_mask: false,
                    hops: Vec::new(),
                    hop_spans: Vec::new(),
                },
            ],
            labels: Vec::new(),
        };

        let report = score_scene(&scene, &AnalyzeConfig::default());
        assert_eq!(report.detected_nodes, 3);
        assert_eq!(report.detected_containers, 1);
        assert_eq!(report.edge_crossings, 0);
        assert_eq!(report.node_overlaps, 0);
        assert_eq!(report.edge_node_overlaps, 0);
        // Sparse 3-node scene on a large canvas: compactness legitimately costs its full weight
        // (`COMPACTNESS_WEIGHT`, the edges are too long for any economy credit), nothing else.
        assert!(report.overall_score >= 75.0, "{report:?}");
    }

    #[test]
    fn analyze_svg_str_handles_empty_canvas_and_rejects_invalid_input() {
        let empty = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"/>"#;
        let report = analyze_svg_str(empty, &AnalyzeConfig::default()).unwrap();
        assert_eq!(report.detected_nodes, 0);
        assert_eq!(report.detected_edges, 0);
        assert!((report.overall_score - 100.0).abs() < 1e-6);

        assert!(matches!(
            analyze_svg_str("<not-xml", &AnalyzeConfig::default()),
            Err(AnalyzeError::SvgParse(_))
        ));
    }

    #[test]
    fn near_endpoint_transverse_crossings_are_counted_without_false_incident_hits() {
        // Non-incident edge (2 -> 3) crosses (0 -> 1) 2.0 px before (0 -> 1)'s end,
        // while (0 -> 1) and (0 -> 4) share source node 0 cleanly at their origin.
        let scene = ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Generic,
            canvas_width: 300.0,
            canvas_height: 300.0,
            nodes: vec![
                ExtractedNode {
                    outline: Vec::new(),
                    id: 0,
                    key: None,
                    bbox: Rect::new(10.0, 90.0, 40.0, 120.0),
                    is_container: false,
                    parent: None,
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 1,
                    key: None,
                    bbox: Rect::new(180.0, 90.0, 210.0, 120.0),
                    is_container: false,
                    parent: None,
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 2,
                    key: None,
                    bbox: Rect::new(160.0, 20.0, 190.0, 50.0),
                    is_container: false,
                    parent: None,
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 3,
                    key: None,
                    bbox: Rect::new(160.0, 160.0, 190.0, 190.0),
                    is_container: false,
                    parent: None,
                },
                ExtractedNode {
                    outline: Vec::new(),
                    id: 4,
                    key: None,
                    bbox: Rect::new(10.0, 200.0, 40.0, 230.0),
                    is_container: false,
                    parent: None,
                },
            ],
            edges: vec![
                ExtractedEdge {
                    points: vec![Point::new(40.0, 105.0), Point::new(178.0, 105.0)],
                    source_node: Some(0),
                    target_node: Some(1),
                    is_directed: false,
                    has_edge_mask: false,
                    hops: Vec::new(),
                    hop_spans: Vec::new(),
                },
                ExtractedEdge {
                    points: vec![Point::new(176.0, 50.0), Point::new(176.0, 160.0)],
                    source_node: Some(2),
                    target_node: Some(3),
                    is_directed: false,
                    has_edge_mask: false,
                    hops: Vec::new(),
                    hop_spans: Vec::new(),
                },
                ExtractedEdge {
                    points: vec![Point::new(40.0, 105.0), Point::new(25.0, 200.0)],
                    source_node: Some(0),
                    target_node: Some(4),
                    is_directed: false,
                    has_edge_mask: false,
                    hops: Vec::new(),
                    hop_spans: Vec::new(),
                },
            ],
            labels: Vec::new(),
        };

        let report = score_scene(&scene, &AnalyzeConfig::default());
        assert_eq!(report.edge_crossings, 1);
    }

    #[test]
    fn tightly_nested_containers_do_not_trigger_false_node_overlaps() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphfu-engine" viewBox="0 0 240 240" width="240" height="240">
  <rect width="240" height="240" fill="#ffffff" />
  <g data-container-id="c0">
    <rect x="20" y="20" width="200" height="200" fill="#f8fafc" stroke="#94a3b8" stroke-width="1.5" />
  </g>
  <g data-container-id="c0.c1">
    <rect x="25" y="25" width="190" height="190" fill="#f1f5f9" stroke="#94a3b8" stroke-width="1.5" />
  </g>
  <g data-node-id="c0.c1.a">
    <rect x="40" y="45" width="70" height="40" fill="#ffffff" stroke="#334155" stroke-width="1.5" />
  </g>
  <g data-node-id="c0.c1.b">
    <rect x="130" y="140" width="70" height="40" fill="#ffffff" stroke="#334155" stroke-width="1.5" />
  </g>
</svg>"##;
        let report = analyze_svg_str(svg, &AnalyzeConfig::default()).unwrap();
        assert_eq!(report.detected_containers, 2);
        assert_eq!(report.detected_nodes, 2);
        assert_eq!(report.node_overlaps, 0, "{report:?}");
    }

    #[test]
    fn container_header_overflow_and_edge_header_cut_are_penalized_while_external_captions_and_masks_pass()
     {
        // 1) Overflowing container header + edge cutting container header strip (stays inside canvas)
        let header_defect_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphfu-engine" viewBox="0 0 600 240" width="600" height="240">
  <rect width="600" height="240" fill="#ffffff" />
  <g data-container-id="c0">
    <rect x="20" y="30" width="140" height="180" fill="#f8fafc" stroke="#94a3b8" stroke-width="1.5" />
    <text x="32" y="48" font-size="14" font-weight="600" fill="#0f172a">Very Long Container Header Title Overflowing Right</text>
  </g>
  <g data-node-id="c0.a">
    <rect x="50" y="70" width="80" height="40" fill="#ffffff" stroke="#334155" stroke-width="1.5" />
  </g>
  <g data-node-id="top">
    <rect x="50" y="4" width="80" height="20" fill="#ffffff" stroke="#334155" stroke-width="1.5" />
  </g>
  <g data-edge-id="e0" data-edge-src="c0.a" data-edge-dst="top" data-edge-directed="true">
    <path d="M 90 70 L 90 24" fill="none" stroke="#475569" stroke-width="1.5" />
  </g>
</svg>"##;
        let bad = analyze_svg_str(header_defect_svg, &AnalyzeConfig::default()).unwrap();
        assert!(
            bad.label_node_overlaps >= 1,
            "expected overflowing container header to flag label_node_overlaps: {bad:?}"
        );
        assert!(
            bad.edge_node_overlaps >= 1,
            "expected edge slicing through c0 header bar to flag edge_node_overlaps: {bad:?}"
        );

        // 2) Clean D2-style external caption above person node + masked own edge label
        let d2_clean_svg = r##"<svg class="d2-svg" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 200" width="320" height="200">
  <rect width="320" height="200" fill="#ffffff" />
  <mask id="d2-mask-1" maskUnits="userSpaceOnUse" x="0" y="0" width="320" height="200">
    <rect x="0" y="0" width="320" height="200" fill="#ffffff" />
    <rect x="130" y="88" width="60" height="24" fill="#000000" />
  </mask>
  <g class="c3Jj"><g class="shape"><rect x="30" y="75" width="50" height="50" fill="#e3e9fd" stroke="#0d32b2" /></g><text x="55" y="64" text-anchor="middle" font-size="14">User01</text></g>
  <g class="ZHN0"><g class="shape"><rect x="240" y="75" width="50" height="50" fill="#e3e9fd" stroke="#0d32b2" /></g><text x="265" y="105" text-anchor="middle" font-size="14">Worker</text></g>
  <g class="KHNyYyAtJmd0OyBkc3QpWzBd"><path class="connection" d="M 80 100 L 240 100" fill="none" stroke="#0d32b2" stroke-width="2" mask="url(#d2-mask-1)" /><text x="160" y="105" text-anchor="middle" font-size="14">Create</text></g>
</svg>"##;
        let good = analyze_svg_str(d2_clean_svg, &AnalyzeConfig::default()).unwrap();
        assert_eq!(good.label_node_overlaps, 0, "{good:?}");
        assert_eq!(good.label_edge_overlaps, 0, "{good:?}");
    }

    #[test]
    fn near_parallel_crowding_scores_lower_than_spaced_parallel_tracks() {
        let mk_parallel_svg = |gap: f64| -> String {
            let y2 = 60.0 + gap;
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphfu-engine" viewBox="0 0 360 160" width="360" height="160">
  <rect width="360" height="160" fill="#ffffff" />
  <g data-node-id="a"><rect x="20" y="40" width="60" height="60" fill="#fff" stroke="#334155" /></g>
  <g data-node-id="b"><rect x="280" y="40" width="60" height="60" fill="#fff" stroke="#334155" /></g>
  <g data-node-id="c"><rect x="20" y="110" width="60" height="40" fill="#fff" stroke="#334155" /></g>
  <g data-node-id="d"><rect x="280" y="110" width="60" height="40" fill="#fff" stroke="#334155" /></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true"><path d="M 80 60 L 280 60" fill="none" stroke="#475569" stroke-width="1.5" /></g>
  <g data-edge-id="e1" data-edge-src="c" data-edge-dst="d" data-edge-directed="true"><path d="M 80 120 L 110 120 L 110 {y2:.1} L 250 {y2:.1} L 250 120 L 280 120" fill="none" stroke="#475569" stroke-width="1.5" /></g>
</svg>"##
            )
        };
        let crowded = analyze_svg_str(&mk_parallel_svg(4.5), &AnalyzeConfig::default()).unwrap();
        let spaced = analyze_svg_str(&mk_parallel_svg(14.0), &AnalyzeConfig::default()).unwrap();
        assert!(
            crowded.overall_score + 3.0 < spaced.overall_score,
            "crowded ({}) should score meaningfully below spaced ({})",
            crowded.overall_score,
            spaced.overall_score
        );
    }

    #[test]
    fn shared_bus_exempts_clean_forks_but_flags_reoverlap_and_opposite_direction() {
        let node = |id: usize, x: f64, y: f64| ExtractedNode {
            id,
            key: None,
            bbox: Rect::new(x, y, x + 40.0, y + 40.0),
            outline: Vec::new(),
            is_container: false,
            parent: None,
        };
        let edge = |src: usize, dst: usize, pts: Vec<Point>| ExtractedEdge {
            points: pts,
            source_node: Some(src),
            target_node: Some(dst),
            is_directed: true,
            has_edge_mask: false,
            hops: Vec::new(),
            hop_spans: Vec::new(),
        };

        // 1) Shared source fork that diverges and then re-overlaps downstream must still flag.
        let reoverlap = ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 400.0,
            canvas_height: 300.0,
            nodes: vec![
                node(0, 20.0, 100.0),
                node(1, 320.0, 40.0),
                node(2, 320.0, 200.0),
            ],
            edges: vec![
                edge(
                    0,
                    1,
                    vec![
                        Point::new(60.0, 120.0),
                        Point::new(100.0, 120.0),
                        Point::new(100.0, 60.0),
                        Point::new(260.0, 60.0),
                        Point::new(320.0, 60.0),
                    ],
                ),
                edge(
                    0,
                    2,
                    vec![
                        Point::new(60.0, 120.0),
                        Point::new(100.0, 120.0),
                        Point::new(100.0, 180.0),
                        Point::new(160.0, 180.0),
                        Point::new(160.0, 60.0),
                        Point::new(260.0, 60.0),
                        Point::new(260.0, 220.0),
                        Point::new(320.0, 220.0),
                    ],
                ),
            ],
            labels: Vec::new(),
        };
        let rep_reov = score_scene(&reoverlap, &AnalyzeConfig::default());
        assert_eq!(rep_reov.collinear_edge_overlaps, 1, "{rep_reov:?}");

        // 2) Parallel edges between same endpoints (A -> B and B -> A) are never exempted.
        let opposite = ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 300.0,
            canvas_height: 120.0,
            nodes: vec![node(0, 20.0, 40.0), node(1, 240.0, 40.0)],
            edges: vec![
                edge(0, 1, vec![Point::new(60.0, 60.0), Point::new(240.0, 60.0)]),
                edge(1, 0, vec![Point::new(240.0, 60.0), Point::new(60.0, 60.0)]),
            ],
            labels: Vec::new(),
        };
        let rep_opp = score_scene(&opposite, &AnalyzeConfig::default());
        assert_eq!(rep_opp.collinear_edge_overlaps, 1, "{rep_opp:?}");
    }

    #[test]
    fn tall_narrow_vertical_canvas_is_penalized_same_as_wide_canvas_for_legibility() {
        let mk_svg = |w: f64, h: f64, by: f64, bx: f64| -> String {
            let bxc = bx + 60.0;
            let byc = by + 29.0;
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphfu-engine" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="0" y="0" width="{w}" height="{h}" fill="#ffffff"/>
  <g data-node-id="a"><rect x="40" y="40" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="100" y="69" text-anchor="middle" font-size="13">Alpha</text></g>
  <g data-node-id="b"><rect x="{bx}" y="{by}" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="{bxc}" y="{byc}" text-anchor="middle" font-size="13">Beta</text></g>
</svg>"##
            )
        };
        let cfg = AnalyzeConfig::default();
        let compact = analyze_svg_str(&mk_svg(460.0, 460.0, 140.0, 40.0), &cfg).unwrap();
        let wide = analyze_svg_str(&mk_svg(9200.0, 460.0, 40.0, 9040.0), &cfg).unwrap();
        let tall = analyze_svg_str(&mk_svg(460.0, 9200.0, 9040.0, 40.0), &cfg).unwrap();

        assert!(compact.legibility_score >= 0.99, "{compact:?}");
        assert!(wide.legibility_score <= 0.3, "{wide:?}");
        // Below the readable range, a drawing half as long is still more legible.
        let half = analyze_svg_str(&mk_svg(4600.0, 460.0, 40.0, 4440.0), &cfg).unwrap();
        assert!(
            half.legibility_score > wide.legibility_score + 0.2,
            "half ({}) vs wide ({})",
            half.legibility_score,
            wide.legibility_score
        );
        assert!(
            (tall.effective_text_px - wide.effective_text_px).abs() < 1e-6,
            "tall ({}) should match wide ({})",
            tall.effective_text_px,
            wide.effective_text_px
        );
        assert!(
            (tall.legibility_score - wide.legibility_score).abs() < 1e-6,
            "tall ({}) should match wide ({})",
            tall.legibility_score,
            wide.legibility_score
        );
        assert!(tall.overall_score < compact.overall_score);
    }
}
