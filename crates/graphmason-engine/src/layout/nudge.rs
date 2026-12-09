//! WueOrtho-inspired post-routing channel nudging, jog collapse, and rip-up-and-reroute.

use std::collections::BTreeMap;

use crate::ir::{NodeShape, Point, PortSide, Rect};
use crate::layout::routing::{
    EdgeEndpointPlan, Segment, collect_edge_obstacles, route_single_edge, satisfies_border_plan,
    segment_interaction_metrics, segment_obstacle_penalty, simplify_orthogonal_polyline,
};
use crate::layout::{EdgeLayout, NodeLayout};

#[derive(Debug, Clone, Copy)]
struct SegRef {
    edge_idx: usize,
    seg_idx: usize,
    coord: f64,
    span_lo: f64,
    span_hi: f64,
    dir_bias: i8,
}

/// Separate overlapping or nearly overlapping interior orthogonal segments across distinct edges.
pub(crate) fn separate_parallel_channels(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    let by_id: BTreeMap<&str, &NodeLayout> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    separate_axis_channels(nodes, parent_of, &by_id, routed, true);
    separate_axis_channels(nodes, parent_of, &by_id, routed, false);
}

fn separate_axis_channels(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &mut [EdgeLayout],
    horizontal: bool,
) {
    let mut items: Vec<SegRef> = Vec::new();
    for (edge_idx, edge) in routed.iter().enumerate() {
        let len = edge.polyline.len();
        if len < 4 {
            continue;
        }
        // Only shift strictly interior segments (`1 .. len - 2`) so endpoints stay pinned on borders.
        for seg_idx in 1..(len - 2) {
            let (Some(&a), Some(&b)) = (edge.polyline.get(seg_idx), edge.polyline.get(seg_idx + 1))
            else {
                continue;
            };
            let is_h = (a.y - b.y).abs() <= 1e-4;
            if is_h != horizontal || a.manhattan(b) < 2.0 {
                continue;
            }
            let prev_pt = edge.polyline.get(seg_idx - 1).copied().unwrap_or(a);
            let next_pt = edge.polyline.get(seg_idx + 2).copied().unwrap_or(b);
            let dir_bias = if horizontal {
                delta_sign(a.y - prev_pt.y) + delta_sign(next_pt.y - b.y)
            } else {
                delta_sign(a.x - prev_pt.x) + delta_sign(next_pt.x - b.x)
            };
            let (coord, span_lo, span_hi) = if horizontal {
                (a.y, a.x.min(b.x), a.x.max(b.x))
            } else {
                (a.x, a.y.min(b.y), a.y.max(b.y))
            };
            items.push(SegRef {
                edge_idx,
                seg_idx,
                coord,
                span_lo,
                span_hi,
                dir_bias,
            });
        }
    }

    if items.len() < 2 {
        return;
    }
    items.sort_by(|a, b| {
        a.coord
            .total_cmp(&b.coord)
            .then_with(|| a.span_lo.total_cmp(&b.span_lo))
    });

    let mut i = 0_usize;
    while i < items.len() {
        let anchor_coord = items.get(i).map_or(0.0, |s| s.coord);
        let mut j = i + 1;
        while j < items.len() {
            let (Some(&prev), Some(&cur)) = (items.get(j - 1), items.get(j)) else {
                break;
            };
            if (cur.coord - prev.coord).abs() <= 12.0 && (cur.coord - anchor_coord).abs() <= 56.0 {
                j += 1;
            } else {
                break;
            }
        }
        if j - i >= 2
            && let Some(cluster) = items.get(i..j)
        {
            apply_cluster_spacing(nodes, parent_of, by_id, routed, cluster, horizontal);
        }
        i = j;
    }
}

fn delta_sign(d: f64) -> i8 {
    if d > 0.5 {
        1
    } else if d < -0.5 {
        -1
    } else {
        0
    }
}

fn apply_cluster_spacing(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &mut [EdgeLayout],
    cluster: &[SegRef],
    horizontal: bool,
) {
    let mut active_indices: Vec<usize> = Vec::new();
    for (idx, &item) in cluster.iter().enumerate() {
        let overlaps_other = cluster.iter().enumerate().any(|(o_idx, &other)| {
            o_idx != idx
                && other.edge_idx != item.edge_idx
                && item.span_lo <= other.span_hi + 4.0
                && other.span_lo <= item.span_hi + 4.0
        });
        if overlaps_other {
            active_indices.push(idx);
        }
    }
    if active_indices.len() < 2 {
        return;
    }

    let mut group: Vec<SegRef> = active_indices
        .into_iter()
        .filter_map(|idx| cluster.get(idx).copied())
        .collect();
    #[expect(clippy::cast_precision_loss, reason = "group count fits in f64")]
    let group_len_f = group.len().max(1) as f64;
    let mean_coord = group.iter().map(|s| s.coord).sum::<f64>() / group_len_f;
    let u_lo = group
        .iter()
        .map(|s| s.span_lo)
        .fold(f64::INFINITY, f64::min);
    let u_hi = group
        .iter()
        .map(|s| s.span_hi)
        .fold(f64::NEG_INFINITY, f64::max);

    let (mut band_lo, mut band_hi) = compute_clearance_band(
        nodes, parent_of, routed, &group, mean_coord, u_lo, u_hi, horizontal,
    );
    clamp_endpoint_stub_margins(
        by_id,
        routed,
        &group,
        horizontal,
        &mut band_lo,
        &mut band_hi,
    );

    if band_hi - band_lo < 4.0 {
        return;
    }

    group.sort_by(|a, b| {
        a.dir_bias
            .cmp(&b.dir_bias)
            .then_with(|| a.coord.total_cmp(&b.coord))
            .then_with(|| a.edge_idx.cmp(&b.edge_idx))
    });

    let k = group_len_f;
    let step = ((band_hi - band_lo) / k).clamp(5.0, 11.0);
    let half_span = (k - 1.0) * 0.5 * step;
    let center = mean_coord.clamp(
        band_lo + half_span,
        (band_hi - half_span).max(band_lo + half_span),
    );
    let track_coords: Vec<f64> = (0..group.len())
        .map(|rank| {
            #[expect(clippy::cast_precision_loss, reason = "rank fits in f64")]
            let offset = ((rank as f64) - (k - 1.0) * 0.5) * step;
            (center + offset).clamp(band_lo, band_hi)
        })
        .collect();

    optimize_bus_order_mlcm(&mut group, routed, &track_coords, horizontal);

    for (seg_ref, &new_coord) in group.into_iter().zip(track_coords.iter()) {
        let Some(edge) = routed.get_mut(seg_ref.edge_idx) else {
            continue;
        };
        let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
            seg_ref
                .seg_idx
                .checked_sub(1)
                .and_then(|i| edge.polyline.get(i).copied()),
            edge.polyline.get(seg_ref.seg_idx).copied(),
            edge.polyline.get(seg_ref.seg_idx + 1).copied(),
            edge.polyline.get(seg_ref.seg_idx + 2).copied(),
        ) else {
            continue;
        };
        // Hardened routing refuses a nudge that would push the segment into more obstacles.
        if crate::layout::routing::hardened()
            && let (Some(src_n), Some(dst_n)) = (
                by_id.get(edge.source.node_id.as_str()),
                by_id.get(edge.target.node_id.as_str()),
            )
        {
            let obstacles = collect_edge_obstacles(
                nodes,
                parent_of,
                &edge.source.node_id,
                &edge.target.node_id,
                src_n.bbox,
                dst_n.bbox,
            );
            let seg_hits = |a: Point, b: Point| -> usize {
                obstacles
                    .iter()
                    .filter(|obs| {
                        segment_obstacle_penalty(Segment { a, b }, std::slice::from_ref(obs)) > 0.0
                    })
                    .count()
            };
            let before_hits = seg_hits(p0, p1) + seg_hits(p1, p2) + seg_hits(p2, p3);
            let (mut q1, mut q2) = (p1, p2);
            if horizontal {
                q1.y = new_coord;
                q2.y = new_coord;
            } else {
                q1.x = new_coord;
                q2.x = new_coord;
            }
            let after_hits = seg_hits(p0, q1) + seg_hits(q1, q2) + seg_hits(q2, p3);
            if after_hits > before_hits {
                continue;
            }
        }
        if let Some(p1_mut) = edge.polyline.get_mut(seg_ref.seg_idx) {
            if horizontal {
                p1_mut.y = new_coord;
            } else {
                p1_mut.x = new_coord;
            }
        }
        if let Some(p2_mut) = edge.polyline.get_mut(seg_ref.seg_idx + 1) {
            if horizontal {
                p2_mut.y = new_coord;
            } else {
                p2_mut.x = new_coord;
            }
        }
    }
}

fn motif_pair_crossings(
    ra: &SegRef,
    coord_a: f64,
    rb: &SegRef,
    coord_b: f64,
    routed: &[EdgeLayout],
    horizontal: bool,
) -> usize {
    let segs_for = |sr: &SegRef, coord: f64| -> Option<[(Point, Point); 3]> {
        let edge = routed.get(sr.edge_idx)?;
        let prev = edge.polyline.get(sr.seg_idx.checked_sub(1)?).copied()?;
        let a = edge.polyline.get(sr.seg_idx).copied()?;
        let b = edge.polyline.get(sr.seg_idx + 1).copied()?;
        let next = edge.polyline.get(sr.seg_idx + 2).copied()?;
        let (a_new, b_new) = if horizontal {
            (Point::new(a.x, coord), Point::new(b.x, coord))
        } else {
            (Point::new(coord, a.y), Point::new(coord, b.y))
        };
        Some([(prev, a_new), (a_new, b_new), (b_new, next)])
    };
    let (Some(sa), Some(sb)) = (segs_for(ra, coord_a), segs_for(rb, coord_b)) else {
        return 0;
    };
    let mut hits = 0_usize;
    for &(p1, p2) in &sa {
        let h1 = (p1.y - p2.y).abs() <= 1e-4;
        for &(q1, q2) in &sb {
            let h2 = (q1.y - q2.y).abs() <= 1e-4;
            if h1 == h2 {
                continue;
            }
            let (hx1, hx2, hy, vx, vy1, vy2) = if h1 {
                (
                    p1.x.min(p2.x),
                    p1.x.max(p2.x),
                    p1.y,
                    q1.x,
                    q1.y.min(q2.y),
                    q1.y.max(q2.y),
                )
            } else {
                (
                    q1.x.min(q2.x),
                    q1.x.max(q2.x),
                    q1.y,
                    p1.x,
                    p1.y.min(p2.y),
                    p1.y.max(p2.y),
                )
            };
            if vx > hx1 + 0.5 && vx < hx2 - 0.5 && hy > vy1 + 0.5 && hy < vy2 - 0.5 {
                hits += 1;
            }
        }
    }
    hits
}

/// Metro-line crossing minimization over small parallel bus bundles.
fn optimize_bus_order_mlcm(
    group: &mut [SegRef],
    routed: &[EdgeLayout],
    tracks: &[f64],
    horizontal: bool,
) {
    let m = group.len();
    if !(2..=10).contains(&m) || tracks.len() < m {
        return;
    }
    let count_all = |ord: &[SegRef]| -> usize {
        let mut total = 0_usize;
        for i in 0..m {
            let (Some(ri), Some(&ci)) = (ord.get(i), tracks.get(i)) else {
                continue;
            };
            for j in (i + 1)..m {
                let (Some(rj), Some(&cj)) = (ord.get(j), tracks.get(j)) else {
                    continue;
                };
                total += motif_pair_crossings(ri, ci, rj, cj, routed, horizontal);
            }
        }
        total
    };
    let mut best_cross = count_all(group);
    if best_cross == 0 {
        return;
    }
    for _pass in 0..4 {
        let mut improved = false;
        for i in 0..(m - 1) {
            group.swap(i, i + 1);
            let trial = count_all(group);
            if trial < best_cross {
                best_cross = trial;
                improved = true;
            } else {
                group.swap(i, i + 1);
            }
        }
        if !improved || best_cross == 0 {
            break;
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "clearance band scan checks obstacle intervals against span"
)]
fn compute_clearance_band(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &[EdgeLayout],
    group: &[SegRef],
    mean_coord: f64,
    u_lo: f64,
    u_hi: f64,
    horizontal: bool,
) -> (f64, f64) {
    let mut lo = mean_coord - 56.0;
    let mut hi = mean_coord + 56.0;

    for node in nodes {
        let mut bbox_opt = Some(node.bbox);
        if node.is_container {
            let enclosed_any = group.iter().any(|sr| {
                let Some(edge) = routed.get(sr.edge_idx) else {
                    return false;
                };
                let src = edge.source.node_id.as_str();
                let dst = edge.target.node_id.as_str();
                crate::layout::routing::is_ancestor_or_same(parent_of, src, node.id.as_str())
                    || crate::layout::routing::is_ancestor_or_same(parent_of, dst, node.id.as_str())
            });
            if enclosed_any {
                bbox_opt = crate::layout::routing::container_header_obstacle(node);
            }
        } else {
            let hard = crate::layout::routing::hardened();
            let endpoint_of = |sr: &SegRef| {
                routed
                    .get(sr.edge_idx)
                    .is_some_and(|e| node.id == e.source.node_id || node.id == e.target.node_id)
            };
            // Hardened routing still clears a node the group only partly ends at.
            let endpoint_of_all = if hard {
                group.iter().all(endpoint_of)
            } else {
                group.iter().any(endpoint_of)
            };
            if endpoint_of_all {
                bbox_opt = None;
            }
        }
        let Some(b) = bbox_opt else {
            continue;
        };
        let overlaps_span = if horizontal {
            b.right() > u_lo + 2.0 && b.x < u_hi - 2.0
        } else {
            b.bottom() > u_lo + 2.0 && b.y < u_hi - 2.0
        };
        if !overlaps_span {
            continue;
        }
        let (obs_min, obs_max) = if horizontal {
            (b.y, b.bottom())
        } else {
            (b.x, b.right())
        };
        if crate::layout::routing::hardened() {
            // Clamp away from an obstacle straddling the mean on whichever side it mostly lies.
            if obs_max <= mean_coord
                || (obs_min < mean_coord && obs_max - mean_coord < mean_coord - obs_min)
            {
                lo = lo.max(obs_max + 4.0);
            } else {
                hi = hi.min(obs_min - 4.0);
            }
        } else if obs_max <= mean_coord {
            lo = lo.max(obs_max + 4.0);
        } else if obs_min >= mean_coord {
            hi = hi.min(obs_min - 4.0);
        }
    }
    (lo, hi)
}

fn clamp_endpoint_stub_margins(
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &[EdgeLayout],
    group: &[SegRef],
    horizontal: bool,
    band_lo: &mut f64,
    band_hi: &mut f64,
) {
    for sr in group {
        let Some(edge) = routed.get(sr.edge_idx) else {
            continue;
        };
        let len = edge.polyline.len();
        if sr.seg_idx == 1
            && let Some(&p0) = edge.polyline.first()
            && let Some(src) = by_id.get(edge.source.node_id.as_str())
        {
            clamp_stub_for_box(src.bbox, p0, horizontal, band_lo, band_hi);
        }
        if sr.seg_idx + 2 == len - 1
            && let Some(&p_last) = edge.polyline.last()
            && let Some(dst) = by_id.get(edge.target.node_id.as_str())
        {
            clamp_stub_for_box(dst.bbox, p_last, horizontal, band_lo, band_hi);
        }
    }
}

fn clamp_stub_for_box(
    bbox: Rect,
    anchor: Point,
    moved_is_horizontal: bool,
    band_lo: &mut f64,
    band_hi: &mut f64,
) {
    if moved_is_horizontal {
        if (anchor.y - bbox.y).abs() <= 1.5 {
            *band_hi = (*band_hi).min(bbox.y - 5.0);
        } else if (anchor.y - bbox.bottom()).abs() <= 1.5 {
            *band_lo = (*band_lo).max(bbox.bottom() + 5.0);
        }
    } else if (anchor.x - bbox.x).abs() <= 1.5 {
        *band_hi = (*band_hi).min(bbox.x - 5.0);
    } else if (anchor.x - bbox.right()).abs() <= 1.5 {
        *band_lo = (*band_lo).max(bbox.right() + 5.0);
    }
}

/// Remove unnecessary small interior Z-jogs (`<= 26px`) when flattening creates 0 new defects.
pub(crate) fn collapse_redundant_jogs(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    for edge_idx in 0..routed.len() {
        let Some(edge_snap) = routed.get(edge_idx).cloned() else {
            continue;
        };
        if edge_snap.polyline.len() < 5 || edge_snap.source.node_id == edge_snap.target.node_id {
            continue;
        }
        let src_bbox = nodes
            .iter()
            .find(|n| n.id == edge_snap.source.node_id)
            .map_or(Rect::default(), |n| n.bbox);
        let dst_bbox = nodes
            .iter()
            .find(|n| n.id == edge_snap.target.node_id)
            .map_or(Rect::default(), |n| n.bbox);
        let obstacles = collect_edge_obstacles(
            nodes,
            parent_of,
            edge_snap.source.node_id.as_str(),
            edge_snap.target.node_id.as_str(),
            src_bbox,
            dst_bbox,
        );
        let other_segs =
            collect_local_segments(routed, edge_idx, src_bbox.union(dst_bbox).expand(120.0));

        let mut poly = edge_snap.polyline;
        let mut idx = 1_usize;
        while idx + 3 < poly.len() {
            let (Some(&p0), Some(&p1), Some(&p2), Some(&p3)) = (
                poly.get(idx),
                poly.get(idx + 1),
                poly.get(idx + 2),
                poly.get(idx + 3),
            ) else {
                break;
            };
            let p1_h = (p1.y - p2.y).abs() <= 1e-4;
            let p0_h = (p0.y - p1.y).abs() <= 1e-4;
            let p2_h = (p2.y - p3.y).abs() <= 1e-4;
            if p0_h == p2_h && p1_h != p0_h && p1.manhattan(p2) <= 26.0 {
                let mut candidates: Vec<Vec<Point>> = Vec::with_capacity(2);
                if let (Some(head), Some(tail)) = (poly.get(..idx), poly.get(idx + 3..)) {
                    let mut cand_a = Vec::with_capacity(head.len() + tail.len() + 1);
                    cand_a.extend_from_slice(head);
                    cand_a.push(if p0_h {
                        Point::new(p0.x, p3.y)
                    } else {
                        Point::new(p3.x, p0.y)
                    });
                    cand_a.extend_from_slice(tail);
                    candidates.push(cand_a);
                }
                if idx + 3 < poly.len() - 1
                    && let (Some(head), Some(tail)) = (poly.get(..=idx), poly.get(idx + 4..))
                {
                    let mut cand_b = Vec::with_capacity(head.len() + tail.len() + 1);
                    cand_b.extend_from_slice(head);
                    cand_b.push(if p0_h {
                        Point::new(p3.x, p0.y)
                    } else {
                        Point::new(p0.x, p3.y)
                    });
                    cand_b.extend_from_slice(tail);
                    candidates.push(cand_b);
                }

                let mut improved_poly = None;
                for cand in candidates {
                    let simplified = simplify_orthogonal_polyline(&cand);
                    if simplified.len() < poly.len()
                        && route_is_better_or_equal(&simplified, &poly, &obstacles, &other_segs)
                    {
                        improved_poly = Some(simplified);
                        break;
                    }
                }
                if let Some(next_poly) = improved_poly {
                    poly = next_poly;
                    continue;
                }
            }
            idx += 1;
        }
        if let Some(slot) = routed.get_mut(edge_idx) {
            slot.polyline = poly;
        }
    }
}

/// Rip-up and re-route edges with obstacle intrusions, multiple crossings, or heavy collinearity.
pub(crate) fn rip_up_and_reroute(
    plans: &[EdgeEndpointPlan<'_>],
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    if routed.len() <= 1 || plans.len() != routed.len() {
        return;
    }

    let mut defect_rank: Vec<(usize, usize, f64, usize)> = Vec::new();
    for (idx, edge) in routed.iter().enumerate() {
        if edge.source.node_id == edge.target.node_id {
            continue;
        }
        let obstacles = edge_obstacles_by_edge(edge, nodes, node_map, parent_of);
        let src_bbox = node_map
            .get(edge.source.node_id.as_str())
            .and_then(|&i| nodes.get(i))
            .map_or(Rect::default(), |n| n.bbox);
        let dst_bbox = node_map
            .get(edge.target.node_id.as_str())
            .and_then(|&i| nodes.get(i))
            .map_or(Rect::default(), |n| n.bbox);
        let others = collect_local_segments(routed, idx, src_bbox.union(dst_bbox).expand(120.0));
        let (obs, cross, colin, _, _) = measure_route_defects(&edge.polyline, &obstacles, &others);
        if obs > 0 || cross >= 2 || colin > 12.0 {
            defect_rank.push((obs, cross, colin, idx));
        }
    }
    defect_rank.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.total_cmp(&a.2))
    });

    let max_reroutes = if routed.len() > 140 { 16 } else { 24 };
    // Hardened routing keeps rerouting past the cap while edges still cut nodes.
    let hard = crate::layout::routing::hardened();
    for (_, _, _, idx) in defect_rank
        .into_iter()
        .enumerate()
        .take_while(|&(i, (obs, _, _, _))| (hard && obs > 0) || i < max_reroutes)
        .map(|(_, item)| item)
    {
        let Some(plan) = plans.get(idx) else {
            continue;
        };
        let Some(cur_edge) = routed.get(idx).cloned() else {
            continue;
        };
        let obstacles = edge_obstacles_by_edge(&cur_edge, nodes, node_map, parent_of);
        let src_node = node_map
            .get(cur_edge.source.node_id.as_str())
            .and_then(|&i| nodes.get(i));
        let dst_node = node_map
            .get(cur_edge.target.node_id.as_str())
            .and_then(|&i| nodes.get(i));
        let src_bbox = src_node.map_or(Rect::default(), |n| n.bbox);
        let dst_bbox = dst_node.map_or(Rect::default(), |n| n.bbox);
        let others = collect_local_segments(routed, idx, src_bbox.union(dst_bbox).expand(120.0));
        let (col_lanes, row_lanes) = collect_lanes(&others);

        let cur_score = measure_route_defects(&cur_edge.polyline, &obstacles, &others);
        let (Some(&cur_src_pt), Some(&cur_dst_pt)) =
            (cur_edge.polyline.first(), cur_edge.polyline.last())
        else {
            continue;
        };

        let mut candidates: Vec<(PortSide, PortSide, Point, Point)> =
            vec![(plan.src_side, plan.dst_side, cur_src_pt, cur_dst_pt)];

        if plan.src_port.is_none() && plan.dst_port.is_none() {
            for (s_side, d_side) in
                alternate_side_pairs(src_bbox, dst_bbox, plan.src_side, plan.dst_side)
            {
                let sp = stagger_alternate_face_point(
                    src_bbox,
                    s_side,
                    cur_edge.source.node_id.as_str(),
                    routed,
                    idx,
                );
                let dp = stagger_alternate_face_point(
                    dst_bbox,
                    d_side,
                    cur_edge.target.node_id.as_str(),
                    routed,
                    idx,
                );
                candidates.push((s_side, d_side, sp, dp));
            }
        } else {
            let src_sql =
                plan.src_port.is_some() && src_node.is_some_and(|n| n.shape == NodeShape::SqlTable);
            let dst_sql =
                plan.dst_port.is_some() && dst_node.is_some_and(|n| n.shape == NodeShape::SqlTable);
            if src_sql {
                let (fs, fp) = flip_lr_point(src_bbox, cur_src_pt);
                candidates.push((fs, plan.dst_side, fp, cur_dst_pt));
            }
            if dst_sql {
                let (fd, fp) = flip_lr_point(dst_bbox, cur_dst_pt);
                candidates.push((plan.src_side, fd, cur_src_pt, fp));
            }
            if src_sql && dst_sql {
                let (fs, fsp) = flip_lr_point(src_bbox, cur_src_pt);
                let (fd, fdp) = flip_lr_point(dst_bbox, cur_dst_pt);
                candidates.push((fs, fd, fsp, fdp));
            }
        }

        let cur_border_ok = plan
            .border_plan
            .is_some_and(|bp| cur_score.0 == 0 && satisfies_border_plan(&cur_edge.polyline, bp));
        let mut best_poly = cur_edge.polyline;
        let mut best_score = cur_score;
        for (s_side, d_side, s_pt, d_pt) in candidates {
            let cand_poly = route_single_edge(
                s_pt, s_side, d_pt, d_side, &obstacles, &others, &col_lanes, &row_lanes,
            );
            let cand_score = measure_route_defects(&cand_poly, &obstacles, &others);
            if cur_border_ok
                && let Some(bp) = plan.border_plan
                && !satisfies_border_plan(&cand_poly, bp)
                && cand_score.1 + 1 >= cur_score.1
            {
                continue;
            }
            if strictly_better_route(cand_score, best_score) {
                best_score = cand_score;
                best_poly = cand_poly;
            }
        }

        if let Some(slot) = routed.get_mut(idx) {
            slot.polyline = best_poly;
        }
    }
}

fn edge_obstacles_by_edge(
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

pub(super) fn collect_local_segments(
    routed: &[EdgeLayout],
    skip_idx: usize,
    win: Rect,
) -> Vec<Segment> {
    let mut out = Vec::new();
    for (idx, e) in routed.iter().enumerate() {
        if idx == skip_idx {
            continue;
        }
        for w in e.polyline.windows(2) {
            if let [a, b] = *w
                && a.x.max(b.x) >= win.x
                && a.x.min(b.x) <= win.right()
                && a.y.max(b.y) >= win.y
                && a.y.min(b.y) <= win.bottom()
            {
                out.push(Segment { a, b });
            }
        }
    }
    out
}

fn collect_lanes(segs: &[Segment]) -> (Vec<f64>, Vec<f64>) {
    let mut cols = Vec::new();
    let mut rows = Vec::new();
    for &s in segs {
        if s.is_horizontal() {
            rows.push(s.a.y);
        } else {
            cols.push(s.a.x);
        }
    }
    (cols, rows)
}

pub(super) fn measure_route_defects(
    poly: &[Point],
    obstacles: &[Rect],
    others: &[Segment],
) -> (usize, usize, f64, usize, f64) {
    let mut obs = 0_usize;
    let mut crossings = 0_usize;
    let mut collinear = 0.0_f64;
    let mut total_len = 0.0_f64;
    for w in poly.windows(2) {
        if let [a, b] = *w {
            let seg = Segment { a, b };
            total_len += a.manhattan(b);
            if segment_obstacle_penalty(seg, obstacles) > 0.0 {
                obs += 1;
            }
            let (c, col) = segment_interaction_metrics(seg, others);
            crossings += c;
            collinear += col;
        }
    }
    let bends = poly.len().saturating_sub(2);
    (obs, crossings, collinear, bends, total_len)
}

fn route_is_better_or_equal(
    cand: &[Point],
    cur: &[Point],
    obstacles: &[Rect],
    others: &[Segment],
) -> bool {
    let ca = measure_route_defects(cand, obstacles, others);
    let cu = measure_route_defects(cur, obstacles, others);
    ca.0 <= cu.0 && ca.1 <= cu.1 && ca.2 <= cu.2 + 2.0
}

fn strictly_better_route(
    cand: (usize, usize, f64, usize, f64),
    cur: (usize, usize, f64, usize, f64),
) -> bool {
    if cand.0 != cur.0 {
        return cand.0 < cur.0;
    }
    if cand.1 != cur.1 {
        return cand.1 < cur.1;
    }
    if (cand.2 - cur.2).abs() > 4.0 {
        return cand.2 < cur.2;
    }
    if cand.3 != cur.3 {
        return cand.3 < cur.3;
    }
    cand.4 + 2.0 < cur.4
}

fn alternate_side_pairs(
    src: Rect,
    dst: Rect,
    cur_s: PortSide,
    cur_d: PortSide,
) -> Vec<(PortSide, PortSide)> {
    let sc = src.center();
    let dc = dst.center();
    let dx = dc.x - sc.x;
    let dy = dc.y - sc.y;
    let horiz_s = if dx >= 0.0 {
        PortSide::Right
    } else {
        PortSide::Left
    };
    let vert_s = if dy >= 0.0 {
        PortSide::Bottom
    } else {
        PortSide::Top
    };
    let horiz_d = if dx >= 0.0 {
        PortSide::Left
    } else {
        PortSide::Right
    };
    let vert_d = if dy >= 0.0 {
        PortSide::Top
    } else {
        PortSide::Bottom
    };

    [
        (vert_s, vert_d),
        (horiz_s, horiz_d),
        (vert_s, horiz_d),
        (horiz_s, vert_d),
    ]
    .into_iter()
    .filter(|&(s, d)| (s, d) != (cur_s, cur_d))
    .take(2)
    .collect()
}

fn flip_lr_point(bbox: Rect, cur_pt: Point) -> (PortSide, Point) {
    if cur_pt.x <= bbox.center().x {
        (PortSide::Right, Point::new(bbox.right(), cur_pt.y))
    } else {
        (PortSide::Left, Point::new(bbox.x, cur_pt.y))
    }
}

fn stagger_alternate_face_point(
    bbox: Rect,
    side: PortSide,
    node_id: &str,
    routed: &[EdgeLayout],
    skip_idx: usize,
) -> Point {
    let mut existing: Vec<Point> = Vec::new();
    for (i, e) in routed.iter().enumerate() {
        if i == skip_idx {
            continue;
        }
        if e.source.node_id == node_id
            && let Some(&pt) = e.polyline.first()
            && point_on_face(bbox, side, pt)
        {
            existing.push(pt);
        }
        if e.target.node_id == node_id
            && let Some(&pt) = e.polyline.last()
            && point_on_face(bbox, side, pt)
        {
            existing.push(pt);
        }
    }

    let fracs = [0.5_f64, 0.32, 0.68, 0.22, 0.78];
    let mut best_pt = face_point_at_frac(bbox, side, 0.5);
    let mut best_clearance = -1.0_f64;
    for frac in fracs {
        let cand = face_point_at_frac(bbox, side, frac);
        let clearance = if existing.is_empty() {
            f64::INFINITY
        } else {
            existing
                .iter()
                .map(|&p| p.manhattan(cand))
                .fold(f64::INFINITY, f64::min)
        };
        if clearance > best_clearance {
            best_clearance = clearance;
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

fn face_point_at_frac(bbox: Rect, side: PortSide, frac: f64) -> Point {
    match side {
        PortSide::Top => Point::new(bbox.x + bbox.width * frac, bbox.y),
        PortSide::Bottom => Point::new(bbox.x + bbox.width * frac, bbox.bottom()),
        PortSide::Left => Point::new(bbox.x, bbox.y + bbox.height * frac),
        PortSide::Right => Point::new(bbox.right(), bbox.y + bbox.height * frac),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, NodeShape, Point, Rect, VisualStyle};
    use crate::layout::routing::{Segment, collect_edge_obstacles, segment_obstacle_penalty};
    use crate::layout::{EdgeLayout, NodeLayout};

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
    fn separate_parallel_channels_never_pushes_passing_edge_into_sibling_endpoint() {
        let nodes = vec![
            leaf("a", Rect::new(0.0, 0.0, 40.0, 10.0)),
            leaf("b", Rect::new(300.0, 0.0, 40.0, 10.0)),
            leaf("c", Rect::new(0.0, 80.0, 40.0, 40.0)),
            leaf("x", Rect::new(120.0, 31.0, 80.0, 28.0)),
        ];
        let parent_of: BTreeMap<&str, Option<&str>> =
            nodes.iter().map(|n| (n.id.as_str(), None)).collect();

        let mut routed = vec![
            EdgeLayout {
                id: "c_to_x".to_owned(),
                source: EndpointRef::node("c"),
                target: EndpointRef::node("x"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(40.0, 100.0),
                    Point::new(60.0, 100.0),
                    Point::new(60.0, 29.0),
                    Point::new(220.0, 29.0),
                    Point::new(220.0, 45.0),
                    Point::new(200.0, 45.0),
                ],
                style: EdgeVisualStyle::default(),
            },
            EdgeLayout {
                id: "a_to_b".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(20.0, 10.0),
                    Point::new(20.0, 29.0),
                    Point::new(320.0, 29.0),
                    Point::new(320.0, 10.0),
                ],
                style: EdgeVisualStyle::default(),
            },
        ];

        separate_parallel_channels(&nodes, &parent_of, &mut routed);

        let a_to_b = &routed[1];
        let obstacles =
            collect_edge_obstacles(&nodes, &parent_of, "a", "b", nodes[0].bbox, nodes[1].bbox);
        let hits: usize = a_to_b
            .polyline
            .windows(2)
            .filter(|w| segment_obstacle_penalty(Segment { a: w[0], b: w[1] }, &obstacles) > 0.0)
            .count();
        assert_eq!(
            hits, 0,
            "passing edge a->b was pushed into sibling box x: {:?}",
            a_to_b.polyline
        );
    }
}
