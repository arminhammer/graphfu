//! WueOrtho-inspired post-routing channel nudging, jog collapse, and rip-up-and-reroute.

use crate::num::Cast as _;
use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{NodeShape, Point, PortSide, Rect};
use crate::layout::routing::{
    EdgeEndpointPlan, MIN_ARROW_RUN, Segment, collect_edge_obstacles, route_single_edge,
    satisfies_border_plan, segment_interaction_metrics, segment_obstacle_penalty,
    simplify_orthogonal_polyline,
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

struct ClusterPlan {
    horizontal: bool,
    group: Vec<SegRef>,
    track_coords: Vec<f64>,
    win: Rect,
}

/// Separate overlapping or nearly overlapping interior orthogonal segments across distinct edges,
/// using two alternating global multi-corridor MLCM sweeps across coupled horizontal and
/// vertical bundles.
pub(crate) fn separate_parallel_channels(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    let by_id: BTreeMap<&str, &NodeLayout> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    if crate::layout::routing::classic_routing() {
        separate_axis_channels_classic(nodes, parent_of, &by_id, routed, true);
        separate_axis_channels_classic(nodes, parent_of, &by_id, routed, false);
        return;
    }
    let mut plans = Vec::new();
    collect_axis_cluster_plans(nodes, parent_of, &by_id, routed, true, &mut plans);
    collect_axis_cluster_plans(nodes, parent_of, &by_id, routed, false, &mut plans);
    if plans.is_empty() {
        return;
    }

    // Prioritize larger shared bundles first, deterministic tiebreak by axis and span.
    plans.sort_by(|a, b| {
        b.group
            .len()
            .cmp(&a.group.len())
            .then_with(|| a.horizontal.cmp(&b.horizontal))
    });

    let seg_to_cluster = index_cluster_segments(&plans);
    // Commit initial uniform track coordinates so coupled perpendicular clusters start separated,
    // then jointly unwind coupled multi-corridor components before local MLCM polish sweeps.
    for plan in &plans {
        commit_cluster_tracks(nodes, parent_of, &by_id, routed, plan);
    }
    optimize_coupled_components(
        nodes,
        parent_of,
        &by_id,
        &mut plans,
        &seg_to_cluster,
        routed,
    );

    let sweeps = if plans.len() >= 2 { 2 } else { 1 };
    for sweep in 0..sweeps {
        let mut any_changed = false;
        for (c_idx, plan) in plans.iter_mut().enumerate() {
            let group_keys: BTreeSet<(usize, usize)> = plan
                .group
                .iter()
                .flat_map(|sr| {
                    [
                        sr.seg_idx.checked_sub(1).map(|i| (sr.edge_idx, i)),
                        Some((sr.edge_idx, sr.seg_idx)),
                        Some((sr.edge_idx, sr.seg_idx.saturating_add(1))),
                    ]
                    .into_iter()
                    .flatten()
                })
                .collect();
            let other_segs = collect_non_cluster_segments(routed, &group_keys, plan.win);
            if optimize_bus_order_global_mlcm(
                &mut plan.group,
                routed,
                &plan.track_coords,
                plan.horizontal,
                &other_segs,
                &seg_to_cluster,
                c_idx,
            ) {
                any_changed = true;
            }
            commit_cluster_tracks(nodes, parent_of, &by_id, routed, plan);
        }
        if !any_changed && sweep > 0 {
            break;
        }
    }
}

fn separate_axis_channels_classic(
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
        for seg_idx in 1..len.saturating_sub(2) {
            let (Some(&a), Some(&b)) = (
                edge.polyline.get(seg_idx),
                edge.polyline.get(seg_idx.saturating_add(1)),
            ) else {
                continue;
            };
            let is_h = (a.y - b.y).abs() <= 1e-4;
            if is_h != horizontal || a.manhattan(b) < 2.0 {
                continue;
            }
            let prev_pt = edge
                .polyline
                .get(seg_idx.saturating_sub(1))
                .copied()
                .unwrap_or(a);
            let next_pt = edge
                .polyline
                .get(seg_idx.saturating_add(2))
                .copied()
                .unwrap_or(b);
            let dir_bias = if horizontal {
                delta_sign(a.y - prev_pt.y).saturating_add(delta_sign(next_pt.y - b.y))
            } else {
                delta_sign(a.x - prev_pt.x).saturating_add(delta_sign(next_pt.x - b.x))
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
        let mut j = i.saturating_add(1);
        while j < items.len() {
            let (Some(&prev), Some(&cur)) = (items.get(j.saturating_sub(1)), items.get(j)) else {
                break;
            };
            if (cur.coord - prev.coord).abs() <= 12.0 && (cur.coord - anchor_coord).abs() <= 56.0 {
                j = j.saturating_add(1);
            } else {
                break;
            }
        }
        if j.saturating_sub(i) >= 2
            && let Some(cluster) = items.get(i..j)
        {
            apply_cluster_spacing_classic(nodes, parent_of, by_id, routed, cluster, horizontal);
        }
        i = j;
    }
}

fn apply_cluster_spacing_classic(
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
    let group_len_f = group.len().max(1).to_f64();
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
            let offset = (rank.to_f64() - (k - 1.0) * 0.5) * step;
            (center + offset).clamp(band_lo, band_hi)
        })
        .collect();

    optimize_bus_order_mlcm_classic(&mut group, routed, &track_coords, horizontal);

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
            edge.polyline
                .get(seg_ref.seg_idx.saturating_add(1))
                .copied(),
            edge.polyline
                .get(seg_ref.seg_idx.saturating_add(2))
                .copied(),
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
            let before_hits = seg_hits(p0, p1)
                .saturating_add(seg_hits(p1, p2))
                .saturating_add(seg_hits(p2, p3));
            let (mut q1, mut q2) = (p1, p2);
            if horizontal {
                q1.y = new_coord;
                q2.y = new_coord;
            } else {
                q1.x = new_coord;
                q2.x = new_coord;
            }
            let after_hits = seg_hits(p0, q1)
                .saturating_add(seg_hits(q1, q2))
                .saturating_add(seg_hits(q2, p3));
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
        if let Some(p2_mut) = edge.polyline.get_mut(seg_ref.seg_idx.saturating_add(1)) {
            if horizontal {
                p2_mut.y = new_coord;
            } else {
                p2_mut.x = new_coord;
            }
        }
    }
}

fn motif_pair_crossings_classic(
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
        let b = edge.polyline.get(sr.seg_idx.saturating_add(1)).copied()?;
        let next = edge.polyline.get(sr.seg_idx.saturating_add(2)).copied()?;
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
                hits = hits.saturating_add(1);
            }
        }
    }
    hits
}

/// Metro-line crossing minimization over small parallel bus bundles.
fn optimize_bus_order_mlcm_classic(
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
            for j in i.saturating_add(1)..m {
                let (Some(rj), Some(&cj)) = (ord.get(j), tracks.get(j)) else {
                    continue;
                };
                total = total.saturating_add(motif_pair_crossings_classic(
                    ri, ci, rj, cj, routed, horizontal,
                ));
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
        for i in 0..m.saturating_sub(1) {
            group.swap(i, i.saturating_add(1));
            let trial = count_all(group);
            if trial < best_cross {
                best_cross = trial;
                improved = true;
            } else {
                group.swap(i, i.saturating_add(1));
            }
        }
        if !improved || best_cross == 0 {
            break;
        }
    }
}

fn corner_inverts_axes(poly: &[Point], s_idx: usize, adj_off: i8, horiz_s: bool) -> bool {
    let Some(next_s) = s_idx.checked_add_signed(isize::from(adj_off)) else {
        return false;
    };
    let (Some(&a0), Some(&a1), Some(&b0), Some(&b1)) = (
        poly.get(s_idx),
        poly.get(s_idx.saturating_add(1)),
        poly.get(next_s),
        poly.get(next_s.saturating_add(1)),
    ) else {
        return false;
    };
    let (dx_h, dy_v) = if horiz_s {
        (delta_sign(a1.x - a0.x), delta_sign(b1.y - b0.y))
    } else {
        (delta_sign(b1.x - b0.x), delta_sign(a1.y - a0.y))
    };
    dx_h.saturating_mul(dy_v) > 0
}

fn coupled_components(
    plans: &[ClusterPlan],
    seg_to_cluster: &BTreeMap<(usize, usize), usize>,
    routed: &[EdgeLayout],
) -> Vec<Vec<(usize, bool)>> {
    let n = plans.len();
    let mut adj: Vec<Vec<(usize, bool)>> = vec![Vec::new(); n];
    for (c_idx, plan) in plans.iter().enumerate() {
        let mut counts: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        for sr in &plan.group {
            let Some(edge) = routed.get(sr.edge_idx) else {
                continue;
            };
            for adj_off in [-1_i8, 1_i8] {
                let Some(ns) = sr.seg_idx.checked_add_signed(isize::from(adj_off)) else {
                    continue;
                };
                if let Some(&nbr) = seg_to_cluster.get(&(sr.edge_idx, ns))
                    && nbr != c_idx
                    && let Some(other_plan) = plans.get(nbr)
                    && other_plan.horizontal != plan.horizontal
                {
                    let inv =
                        corner_inverts_axes(&edge.polyline, sr.seg_idx, adj_off, plan.horizontal);
                    let entry = counts.entry(nbr).or_insert((0, 0));
                    if inv {
                        entry.1 = entry.1.saturating_add(1);
                    } else {
                        entry.0 = entry.0.saturating_add(1);
                    }
                }
            }
        }
        if let Some(list) = adj.get_mut(c_idx) {
            for (nbr, (same, inv)) in counts {
                list.push((nbr, inv > same));
            }
        }
    }

    let mut seen = vec![false; n];
    let mut components = Vec::new();
    for start in 0..n {
        if seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        let mut queue = vec![(start, false)];
        let mut comp = Vec::new();
        if let Some(slot) = seen.get_mut(start) {
            *slot = true;
        }
        let mut head = 0_usize;
        while let Some(&(cur, flip)) = queue.get(head) {
            head = head.saturating_add(1);
            comp.push((cur, flip));
            if let Some(nbrs) = adj.get(cur) {
                for &(nbr, rel_inv) in nbrs {
                    if !seen.get(nbr).copied().unwrap_or(true) {
                        if let Some(slot) = seen.get_mut(nbr) {
                            *slot = true;
                        }
                        queue.push((nbr, flip ^ rel_inv));
                    }
                }
            }
        }
        if comp.len() >= 2 {
            components.push(comp);
        }
    }
    components
}

fn component_crossings(
    comp_clusters: &[(usize, bool)],
    plans: &[ClusterPlan],
    comp_win: Rect,
    routed: &[EdgeLayout],
) -> usize {
    let mut edge_set = BTreeSet::new();
    for &(c_idx, _) in comp_clusters {
        if let Some(plan) = plans.get(c_idx) {
            for sr in &plan.group {
                edge_set.insert(sr.edge_idx);
            }
        }
    }
    let mut total = 0_usize;
    for &e_idx in &edge_set {
        let Some(edge) = routed.get(e_idx) else {
            continue;
        };
        let others = collect_local_segments(routed, e_idx, comp_win);
        let (_, cross, _, _, _) = measure_route_defects(&edge.polyline, &[], &others);
        total = total.saturating_add(cross);
    }
    total
}

fn apply_component_order(
    edge_rank: &BTreeMap<usize, usize>,
    comp_clusters: &[(usize, bool)],
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    plans: &mut [ClusterPlan],
    routed: &mut [EdgeLayout],
) {
    for &(c_idx, flip) in comp_clusters {
        let Some(plan) = plans.get_mut(c_idx) else {
            continue;
        };
        plan.group.sort_by(|a, b| {
            let ra = edge_rank.get(&a.edge_idx).copied().unwrap_or(usize::MAX);
            let rb = edge_rank.get(&b.edge_idx).copied().unwrap_or(usize::MAX);
            let ord = if flip { rb.cmp(&ra) } else { ra.cmp(&rb) };
            ord.then_with(|| a.seg_idx.cmp(&b.seg_idx))
        });
        commit_cluster_tracks(nodes, parent_of, by_id, routed, plan);
    }
}

fn optimize_coupled_components(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    plans: &mut [ClusterPlan],
    seg_to_cluster: &BTreeMap<(usize, usize), usize>,
    routed: &mut [EdgeLayout],
) {
    let components = coupled_components(plans, seg_to_cluster, routed);
    for comp in components {
        let mut edge_order: Vec<usize> = Vec::new();
        let mut comp_win: Option<Rect> = None;
        for &(c_idx, _) in &comp {
            if let Some(plan) = plans.get(c_idx) {
                comp_win = Some(comp_win.map_or(plan.win, |w| w.union(plan.win)));
                for sr in &plan.group {
                    if !edge_order.contains(&sr.edge_idx) {
                        edge_order.push(sr.edge_idx);
                    }
                }
            }
        }
        let Some(win) = comp_win else {
            continue;
        };
        if !(2..=20).contains(&edge_order.len()) {
            continue;
        }
        let rank_map = |ord: &[usize]| -> BTreeMap<usize, usize> {
            ord.iter().enumerate().map(|(r, &e)| (e, r)).collect()
        };
        apply_component_order(
            &rank_map(&edge_order),
            &comp,
            nodes,
            parent_of,
            by_id,
            plans,
            routed,
        );
        let mut best_cross = component_crossings(&comp, plans, win, routed);
        if best_cross == 0 {
            continue;
        }
        let m = edge_order.len();
        for _pass in 0..4 {
            let mut improved = false;
            for i in 0..m.saturating_sub(1) {
                edge_order.swap(i, i.saturating_add(1));
                apply_component_order(
                    &rank_map(&edge_order),
                    &comp,
                    nodes,
                    parent_of,
                    by_id,
                    plans,
                    routed,
                );
                let trial = component_crossings(&comp, plans, win, routed);
                if trial < best_cross {
                    best_cross = trial;
                    improved = true;
                } else {
                    edge_order.swap(i, i.saturating_add(1));
                    apply_component_order(
                        &rank_map(&edge_order),
                        &comp,
                        nodes,
                        parent_of,
                        by_id,
                        plans,
                        routed,
                    );
                }
            }
            if !improved || best_cross == 0 {
                break;
            }
        }
        if best_cross > 0 && m <= 12 {
            for i in 0..m {
                for j in i.saturating_add(2)..m {
                    edge_order.swap(i, j);
                    apply_component_order(
                        &rank_map(&edge_order),
                        &comp,
                        nodes,
                        parent_of,
                        by_id,
                        plans,
                        routed,
                    );
                    let trial = component_crossings(&comp, plans, win, routed);
                    if trial < best_cross {
                        best_cross = trial;
                    } else {
                        edge_order.swap(i, j);
                        apply_component_order(
                            &rank_map(&edge_order),
                            &comp,
                            nodes,
                            parent_of,
                            by_id,
                            plans,
                            routed,
                        );
                    }
                }
            }
        }
    }
}

fn index_cluster_segments(plans: &[ClusterPlan]) -> BTreeMap<(usize, usize), usize> {
    let mut map = BTreeMap::new();
    for (c_idx, plan) in plans.iter().enumerate() {
        for sr in &plan.group {
            map.insert((sr.edge_idx, sr.seg_idx), c_idx);
        }
    }
    map
}

fn collect_non_cluster_segments(
    routed: &[EdgeLayout],
    skip: &BTreeSet<(usize, usize)>,
    win: Rect,
) -> Vec<Segment> {
    let mut out = Vec::new();
    for (edge_idx, edge) in routed.iter().enumerate() {
        for (seg_idx, w) in edge.polyline.windows(2).enumerate() {
            if skip.contains(&(edge_idx, seg_idx)) {
                continue;
            }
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

fn collect_axis_cluster_plans(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &[EdgeLayout],
    horizontal: bool,
    out: &mut Vec<ClusterPlan>,
) {
    let mut items: Vec<SegRef> = Vec::new();
    for (edge_idx, edge) in routed.iter().enumerate() {
        let len = edge.polyline.len();
        if len < 4 {
            continue;
        }
        // Only shift strictly interior segments (`1 .. len - 2`) so endpoints stay pinned on borders.
        for seg_idx in 1..len.saturating_sub(2) {
            let (Some(&a), Some(&b)) = (
                edge.polyline.get(seg_idx),
                edge.polyline.get(seg_idx.saturating_add(1)),
            ) else {
                continue;
            };
            let is_h = (a.y - b.y).abs() <= 1e-4;
            if is_h != horizontal || a.manhattan(b) < 2.0 {
                continue;
            }
            let prev_pt = edge
                .polyline
                .get(seg_idx.saturating_sub(1))
                .copied()
                .unwrap_or(a);
            let next_pt = edge
                .polyline
                .get(seg_idx.saturating_add(2))
                .copied()
                .unwrap_or(b);
            let dir_bias = if horizontal {
                delta_sign(a.y - prev_pt.y).saturating_add(delta_sign(next_pt.y - b.y))
            } else {
                delta_sign(a.x - prev_pt.x).saturating_add(delta_sign(next_pt.x - b.x))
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
        let mut j = i.saturating_add(1);
        while j < items.len() {
            let (Some(&prev), Some(&cur)) = (items.get(j.saturating_sub(1)), items.get(j)) else {
                break;
            };
            if (cur.coord - prev.coord).abs() <= 12.0 && (cur.coord - anchor_coord).abs() <= 56.0 {
                j = j.saturating_add(1);
            } else {
                break;
            }
        }
        if j.saturating_sub(i) >= 2
            && let Some(cluster) = items.get(i..j)
            && let Some(plan) =
                build_cluster_plan(nodes, parent_of, by_id, routed, cluster, horizontal)
        {
            out.push(plan);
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

fn build_cluster_plan(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &[EdgeLayout],
    cluster: &[SegRef],
    horizontal: bool,
) -> Option<ClusterPlan> {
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
        return None;
    }

    let mut group: Vec<SegRef> = active_indices
        .into_iter()
        .filter_map(|idx| cluster.get(idx).copied())
        .collect();
    let group_len_f = group.len().max(1).to_f64();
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
        return None;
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
            let offset = (rank.to_f64() - (k - 1.0) * 0.5) * step;
            (center + offset).clamp(band_lo, band_hi)
        })
        .collect();
    let win = if horizontal {
        Rect::new(
            u_lo - 24.0,
            band_lo - 24.0,
            (u_hi - u_lo).max(0.0) + 48.0,
            (band_hi - band_lo).max(0.0) + 48.0,
        )
    } else {
        Rect::new(
            band_lo - 24.0,
            u_lo - 24.0,
            (band_hi - band_lo).max(0.0) + 48.0,
            (u_hi - u_lo).max(0.0) + 48.0,
        )
    };

    Some(ClusterPlan {
        horizontal,
        group,
        track_coords,
        win,
    })
}

fn commit_cluster_tracks(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    routed: &mut [EdgeLayout],
    plan: &ClusterPlan,
) {
    let horizontal = plan.horizontal;
    for (seg_ref, &new_coord) in plan.group.iter().zip(plan.track_coords.iter()) {
        let Some(edge) = routed.get_mut(seg_ref.edge_idx) else {
            continue;
        };
        let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
            seg_ref
                .seg_idx
                .checked_sub(1)
                .and_then(|i| edge.polyline.get(i).copied()),
            edge.polyline.get(seg_ref.seg_idx).copied(),
            edge.polyline
                .get(seg_ref.seg_idx.saturating_add(1))
                .copied(),
            edge.polyline
                .get(seg_ref.seg_idx.saturating_add(2))
                .copied(),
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
            let before_hits = seg_hits(p0, p1)
                .saturating_add(seg_hits(p1, p2))
                .saturating_add(seg_hits(p2, p3));
            let (mut q1, mut q2) = (p1, p2);
            if horizontal {
                q1.y = new_coord;
                q2.y = new_coord;
            } else {
                q1.x = new_coord;
                q2.x = new_coord;
            }
            let after_hits = seg_hits(p0, q1)
                .saturating_add(seg_hits(q1, q2))
                .saturating_add(seg_hits(q2, p3));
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
        if let Some(p2_mut) = edge.polyline.get_mut(seg_ref.seg_idx.saturating_add(1)) {
            if horizontal {
                p2_mut.y = new_coord;
            } else {
                p2_mut.x = new_coord;
            }
        }
    }
}

fn motif_segs(
    sr: &SegRef,
    coord: f64,
    routed: &[EdgeLayout],
    horizontal: bool,
) -> Option<[(Point, Point); 3]> {
    let edge = routed.get(sr.edge_idx)?;
    let prev = edge.polyline.get(sr.seg_idx.checked_sub(1)?).copied()?;
    let a = edge.polyline.get(sr.seg_idx).copied()?;
    let b = edge.polyline.get(sr.seg_idx.saturating_add(1)).copied()?;
    let next = edge.polyline.get(sr.seg_idx.saturating_add(2)).copied()?;
    let (a_new, b_new) = if horizontal {
        (Point::new(a.x, coord), Point::new(b.x, coord))
    } else {
        (Point::new(coord, a.y), Point::new(coord, b.y))
    };
    Some([(prev, a_new), (a_new, b_new), (b_new, next)])
}

fn count_orthogonal_seg_crossings(sa: &[(Point, Point); 3], sb: &[(Point, Point); 3]) -> usize {
    let mut hits = 0_usize;
    for &(p1, p2) in sa {
        let h1 = (p1.y - p2.y).abs() <= 1e-4;
        for &(q1, q2) in sb {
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
                hits = hits.saturating_add(1);
            }
        }
    }
    hits
}

fn count_seg_external_crossings(sa: &[(Point, Point); 3], others: &[Segment]) -> usize {
    let mut hits = 0_usize;
    for &(p1, p2) in sa {
        let h1 = (p1.y - p2.y).abs() <= 1e-4;
        for other in others {
            let (q1, q2) = (other.a, other.b);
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
                hits = hits.saturating_add(1);
            }
        }
    }
    hits
}

fn elbow_inversion_pair(
    first: (&SegRef, f64),
    second: (&SegRef, f64),
    routed: &[EdgeLayout],
    horizontal: bool,
    seg_to_cluster: &BTreeMap<(usize, usize), usize>,
    cur_cluster: usize,
) -> usize {
    let (ra, ca) = first;
    let (rb, cb) = second;
    let (Some(ea), Some(eb)) = (routed.get(ra.edge_idx), routed.get(rb.edge_idx)) else {
        return 0;
    };
    let mut inv = 0_usize;
    for adj_off in [-1_i8, 1_i8] {
        let Some(na) = ra.seg_idx.checked_add_signed(isize::from(adj_off)) else {
            continue;
        };
        let Some(nb) = rb.seg_idx.checked_add_signed(isize::from(adj_off)) else {
            continue;
        };
        let (Some(&first_nbr), Some(&second_nbr)) = (
            seg_to_cluster.get(&(ra.edge_idx, na)),
            seg_to_cluster.get(&(rb.edge_idx, nb)),
        ) else {
            continue;
        };
        if first_nbr != second_nbr || first_nbr == cur_cluster {
            continue;
        }
        let (Some(&s_a0), Some(&s_a1), Some(&t_b0), Some(&t_b1)) = (
            ea.polyline.get(na),
            ea.polyline.get(na.saturating_add(1)),
            eb.polyline.get(nb),
            eb.polyline.get(nb.saturating_add(1)),
        ) else {
            continue;
        };
        let (nbr_coord_a, nbr_coord_b) = if horizontal {
            (s_a0.x, t_b0.x)
        } else {
            (s_a0.y, t_b0.y)
        };
        let dir_a = if horizontal {
            delta_sign((s_a1.y - s_a0.y) * f64::from(adj_off))
        } else {
            delta_sign((s_a1.x - s_a0.x) * f64::from(adj_off))
        };
        let dir_b = if horizontal {
            delta_sign((t_b1.y - t_b0.y) * f64::from(adj_off))
        } else {
            delta_sign((t_b1.x - t_b0.x) * f64::from(adj_off))
        };
        if dir_a != 0 && dir_a == dir_b {
            let cur_diff = cb - ca;
            let nbr_diff = nbr_coord_b - nbr_coord_a;
            if cur_diff.abs() > 0.5 && nbr_diff.abs() > 0.5 {
                let is_exit = adj_off > 0;
                // Concentric elbow: turning in positive perp direction matches opposite track order on exit.
                let expect_same_sign = if is_exit { dir_a < 0 } else { dir_a > 0 };
                let same_sign = (cur_diff > 0.0) == (nbr_diff > 0.0);
                if same_sign != expect_same_sign {
                    inv = inv.saturating_add(1);
                }
            }
        }
    }
    inv
}

/// Global multi-corridor metro-line crossing minimization over parallel bus bundles.
fn optimize_bus_order_global_mlcm(
    group: &mut [SegRef],
    routed: &[EdgeLayout],
    tracks: &[f64],
    horizontal: bool,
    other_segs: &[Segment],
    seg_to_cluster: &BTreeMap<(usize, usize), usize>,
    cur_cluster: usize,
) -> bool {
    let m = group.len();
    if !(2..=24).contains(&m) || tracks.len() < m {
        return false;
    }
    let check_ext = m <= 16 && other_segs.len() <= 80;
    let score_order = |ord: &[SegRef]| -> (usize, usize, usize) {
        let mut internal = 0_usize;
        let mut external = 0_usize;
        let mut elbow_inv = 0_usize;
        for i in 0..m {
            let (Some(ri), Some(&ci)) = (ord.get(i), tracks.get(i)) else {
                continue;
            };
            let Some(si) = motif_segs(ri, ci, routed, horizontal) else {
                continue;
            };
            if check_ext {
                external = external.saturating_add(count_seg_external_crossings(&si, other_segs));
            }
            for j in i.saturating_add(1)..m {
                let (Some(rj), Some(&cj)) = (ord.get(j), tracks.get(j)) else {
                    continue;
                };
                if let Some(sj) = motif_segs(rj, cj, routed, horizontal) {
                    internal = internal.saturating_add(count_orthogonal_seg_crossings(&si, &sj));
                }
                elbow_inv = elbow_inv.saturating_add(elbow_inversion_pair(
                    (ri, ci),
                    (rj, cj),
                    routed,
                    horizontal,
                    seg_to_cluster,
                    cur_cluster,
                ));
            }
        }
        (internal, external, elbow_inv)
    };

    let initial = score_order(group);
    let mut best = initial;
    if best == (0, 0, 0) {
        return false;
    }

    for _pass in 0..4 {
        let mut improved = false;
        for i in 0..m.saturating_sub(1) {
            group.swap(i, i.saturating_add(1));
            let trial = score_order(group);
            if trial < best {
                best = trial;
                improved = true;
            } else {
                group.swap(i, i.saturating_add(1));
            }
        }
        if !improved || best == (0, 0, 0) {
            break;
        }
    }

    if m <= 12 && (best.0 > 0 || best.2 > 0) {
        for i in 0..m {
            for j in i.saturating_add(2)..m {
                group.swap(i, j);
                let trial = score_order(group);
                if trial < best {
                    best = trial;
                } else {
                    group.swap(i, j);
                }
            }
        }
    }

    best < initial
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
        if sr.seg_idx.saturating_add(2) == len.saturating_sub(1)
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

#[derive(Clone, Copy)]
struct AxisSegScan {
    edge_idx: usize,
    seg_idx: usize,
    coord: f64,
    span_lo: f64,
    span_hi: f64,
    is_interior: bool,
}

fn collect_collinear_interior_targets(routed: &[EdgeLayout]) -> BTreeSet<(usize, usize)> {
    const PAIR_COORD_TOL: f64 = 3.2;
    const PAIR_MIN_OVERLAP: f64 = 5.5;
    let mut by_axis: [Vec<AxisSegScan>; 2] = [Vec::new(), Vec::new()];
    for (edge_idx, edge) in routed.iter().enumerate() {
        let len = edge.polyline.len();
        if len < 2 {
            continue;
        }
        for (seg_idx, w) in edge.polyline.windows(2).enumerate() {
            let [a, b] = *w else {
                continue;
            };
            let is_h = (a.y - b.y).abs() <= 1e-4;
            let is_v = (a.x - b.x).abs() <= 1e-4;
            if is_h == is_v || a.manhattan(b) < 2.0 {
                continue;
            }
            let (coord, span_lo, span_hi) = if is_h {
                (a.y, a.x.min(b.x), a.x.max(b.x))
            } else {
                (a.x, a.y.min(b.y), a.y.max(b.y))
            };
            let bucket = usize::from(is_h);
            if let Some(list) = by_axis.get_mut(bucket) {
                list.push(AxisSegScan {
                    edge_idx,
                    seg_idx,
                    coord,
                    span_lo,
                    span_hi,
                    is_interior: seg_idx >= 1 && seg_idx.saturating_add(2) < len,
                });
            }
        }
    }

    let mut targets = BTreeSet::new();
    for mut items in by_axis {
        items.sort_by(|a, b| a.coord.total_cmp(&b.coord));
        for (i, &first) in items.iter().enumerate() {
            for &second in items.iter().skip(i.saturating_add(1)) {
                if second.coord - first.coord > PAIR_COORD_TOL {
                    break;
                }
                if first.edge_idx == second.edge_idx || (!first.is_interior && !second.is_interior)
                {
                    continue;
                }
                let overlap = first.span_hi.min(second.span_hi) - first.span_lo.max(second.span_lo);
                if overlap >= PAIR_MIN_OVERLAP {
                    if first.is_interior {
                        targets.insert((first.edge_idx, first.seg_idx));
                    }
                    if second.is_interior {
                        targets.insert((second.edge_idx, second.seg_idx));
                    }
                }
            }
        }
    }
    targets
}

fn tri_window_rect(pts: [Point; 4], pad: f64) -> Rect {
    let [p0, _, _, _] = pts;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (p0.x, p0.x, p0.y, p0.y);
    for p in pts {
        min_x = min_x.min(p.x);
        max_x = max_x.max(p.x);
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    Rect::new(
        min_x - pad,
        min_y - pad,
        (max_x - min_x) + 2.0 * pad,
        (max_y - min_y) + 2.0 * pad,
    )
}

fn tri_metrics_with_collinear_tol(
    segs: [Segment; 3],
    obstacles: &[Rect],
    others: &[Segment],
    collinear_tol: f64,
) -> (f64, usize, f64) {
    let mut obs = 0.0_f64;
    let mut cross = 0_usize;
    let mut colin = 0.0_f64;
    for s in segs {
        obs += segment_obstacle_penalty(s, obstacles);
        let (c, _) = segment_interaction_metrics(s, others);
        cross = cross.saturating_add(c);
        let s_h = s.is_horizontal();
        let (s_lo, s_hi, s_c) = if s_h {
            (s.a.x.min(s.b.x), s.a.x.max(s.b.x), s.a.y)
        } else {
            (s.a.y.min(s.b.y), s.a.y.max(s.b.y), s.a.x)
        };
        for o in others {
            if o.is_horizontal() != s_h {
                continue;
            }
            let (o_lo, o_hi, o_c) = if s_h {
                (o.a.x.min(o.b.x), o.a.x.max(o.b.x), o.a.y)
            } else {
                (o.a.y.min(o.b.y), o.a.y.max(o.b.y), o.a.x)
            };
            if (s_c - o_c).abs() <= collinear_tol {
                let ov = (s_hi.min(o_hi) - s_lo.max(o_lo)).max(0.0);
                if ov > 1.0 {
                    colin += ov;
                }
            }
        }
    }
    (obs, cross, colin)
}

fn min_frame_clearance(nodes: &[NodeLayout], a: Point, b: Point, horizontal: bool) -> f64 {
    let (fixed, lo, hi) = if horizontal {
        (a.y, a.x.min(b.x), a.x.max(b.x))
    } else {
        (a.x, a.y.min(b.y), a.y.max(b.y))
    };
    nodes
        .iter()
        .filter(|n| n.is_container)
        .flat_map(|n| {
            let bounds = n.bbox;
            let (start, end, sides) = if horizontal {
                let header_end = if n.label.is_empty() {
                    bounds.y
                } else {
                    (bounds.y + 28.0).min(bounds.bottom())
                };
                (
                    bounds.x,
                    bounds.right(),
                    [fixed.clamp(bounds.y, header_end), bounds.bottom()],
                )
            } else {
                (bounds.y, bounds.bottom(), [bounds.x, bounds.right()])
            };
            sides
                .into_iter()
                .filter(move |_| hi.min(end) - lo.max(start) > 8.0)
        })
        .map(|side| (side - fixed).abs())
        .fold(f64::INFINITY, f64::min)
}

#[derive(Clone, Copy)]
struct ShiftCandidate {
    partial: bool,
    cross: usize,
    colin: f64,
    dist: f64,
    q1: Point,
    q2: Point,
}

impl ShiftCandidate {
    fn beats(&self, cur: &Self) -> bool {
        (self.partial, self.cross) < (cur.partial, cur.cross)
            || ((self.partial, self.cross) == (cur.partial, cur.cross)
                && (self.colin + 0.5 < cur.colin
                    || ((self.colin - cur.colin).abs() <= 0.5 && self.dist < cur.dist)))
    }
}

fn shift_collinear_interior_segment(
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    by_id: &BTreeMap<&str, &NodeLayout>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
    (edge_idx, seg_idx): (usize, usize),
) -> bool {
    const COLLINEAR_CHECK_TOL: f64 = 3.5;
    const SHIFT_DELTAS: [f64; 10] = [6.0, -6.0, 9.0, -9.0, 12.0, -12.0, 16.0, -16.0, 22.0, -22.0];

    let Some(edge) = routed.get(edge_idx).cloned() else {
        return false;
    };
    let len = edge.polyline.len();
    if seg_idx == 0 || seg_idx.saturating_add(2) >= len {
        return false;
    }
    let (Some(&p0), Some(&p1), Some(&p2), Some(&p3)) = (
        edge.polyline.get(seg_idx.saturating_sub(1)),
        edge.polyline.get(seg_idx),
        edge.polyline.get(seg_idx.saturating_add(1)),
        edge.polyline.get(seg_idx.saturating_add(2)),
    ) else {
        return false;
    };
    let horizontal = (p1.y - p2.y).abs() <= 1e-4;
    let vertical = (p1.x - p2.x).abs() <= 1e-4;
    if horizontal == vertical {
        return false;
    }
    let (lead, trail, base_coord) = if horizontal {
        (p1.y - p0.y, p3.y - p2.y, p1.y)
    } else {
        (p1.x - p0.x, p3.x - p2.x, p1.x)
    };
    if lead.abs() <= 0.5 || trail.abs() <= 0.5 {
        return false;
    }

    let tri_win = tri_window_rect([p0, p1, p2, p3], 48.0);
    let others = collect_local_segments(routed, edge_idx, tri_win);
    let obstacles = edge_obstacles_by_edge(&edge, nodes, node_map, parent_of);
    let old_segs = [
        Segment { a: p0, b: p1 },
        Segment { a: p1, b: p2 },
        Segment { a: p2, b: p3 },
    ];
    let (obs_before, cross_before, colin_before) =
        tri_metrics_with_collinear_tol(old_segs, &obstacles, &others, COLLINEAR_CHECK_TOL);
    if colin_before < 5.5 {
        return false;
    }

    let frame_clear_before = min_frame_clearance(nodes, p1, p2, horizontal);
    let (mut band_lo, mut band_hi) = (f64::NEG_INFINITY, f64::INFINITY);
    if seg_idx == 1
        && let Some(src) = by_id.get(edge.source.node_id.as_str())
    {
        clamp_stub_for_box(src.bbox, p0, horizontal, &mut band_lo, &mut band_hi);
    }
    if seg_idx.saturating_add(2) == len.saturating_sub(1)
        && let Some(dst) = by_id.get(edge.target.node_id.as_str())
    {
        clamp_stub_for_box(dst.bbox, p3, horizontal, &mut band_lo, &mut band_hi);
    }
    let start_floor = if seg_idx == 1 {
        lead.abs().min(if edge.bidirectional {
            MIN_ARROW_RUN
        } else {
            5.0
        })
    } else {
        4.0
    };
    let end_floor = if seg_idx.saturating_add(2) == len.saturating_sub(1) {
        trail
            .abs()
            .min(if edge.directed { MIN_ARROW_RUN } else { 5.0 })
    } else {
        4.0
    };

    let mut best: Option<ShiftCandidate> = None;
    for delta in SHIFT_DELTAS {
        let new_coord = base_coord + delta;
        if new_coord < band_lo
            || new_coord > band_hi
            || (lead + delta) * lead <= 0.0
            || (trail - delta) * trail <= 0.0
            || (lead + delta).abs() < start_floor
            || (trail - delta).abs() < end_floor
        {
            continue;
        }
        let (q1, q2) = if horizontal {
            (Point::new(p1.x, new_coord), Point::new(p2.x, new_coord))
        } else {
            (Point::new(new_coord, p1.y), Point::new(new_coord, p2.y))
        };
        if frame_clear_before >= 8.0 && min_frame_clearance(nodes, q1, q2, horizontal) < 8.0 {
            continue;
        }
        let new_segs = [
            Segment { a: p0, b: q1 },
            Segment { a: q1, b: q2 },
            Segment { a: q2, b: p3 },
        ];
        let (obs_after, cross_after, colin_after) =
            tri_metrics_with_collinear_tol(new_segs, &obstacles, &others, COLLINEAR_CHECK_TOL);
        if obs_after > obs_before + 0.01 {
            continue;
        }
        let full_clear = colin_after <= 0.5;
        let extra_cross = cross_after.saturating_sub(cross_before);
        // Allow either strictly less collinearity without adding crossings, or full elimination
        // at the cost of at most one clean perpendicular crossing (degenerate Z/U crossing).
        let allowed = (extra_cross == 0 && colin_after + 0.5 < colin_before)
            || (full_clear && extra_cross <= 1);
        if !allowed {
            continue;
        }
        let cand = ShiftCandidate {
            partial: !full_clear,
            cross: cross_after,
            colin: colin_after,
            dist: delta.abs(),
            q1,
            q2,
        };
        if best.as_ref().is_none_or(|cur| cand.beats(cur)) {
            best = Some(cand);
        }
    }

    if let Some(chosen) = best
        && let Some(slot) = routed.get_mut(edge_idx)
    {
        if let Some(m1) = slot.polyline.get_mut(seg_idx) {
            *m1 = chosen.q1;
        }
        if let Some(m2) = slot.polyline.get_mut(seg_idx.saturating_add(1)) {
            *m2 = chosen.q2;
        }
        return true;
    }
    false
}

/// Separate any residual post-frame collinear track overlaps without worsening obstacles,
/// crossings, terminal arrow runs, or container border clearances.
pub(crate) fn resolve_remaining_collinear_tracks(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    routed: &mut [EdgeLayout],
) {
    if routed.len() <= 1 {
        return;
    }
    let node_map: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let by_id: BTreeMap<&str, &NodeLayout> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    for _pass in 0..2 {
        let targets = collect_collinear_interior_targets(routed);
        if targets.is_empty() {
            break;
        }
        let mut any_moved = false;
        for target in targets {
            if shift_collinear_interior_segment(nodes, &node_map, &by_id, parent_of, routed, target)
            {
                any_moved = true;
            }
        }
        if !any_moved {
            break;
        }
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
            .map_or_else(Rect::default, |n| n.bbox);
        let dst_bbox = nodes
            .iter()
            .find(|n| n.id == edge_snap.target.node_id)
            .map_or_else(Rect::default, |n| n.bbox);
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
        while idx.saturating_add(3) < poly.len() {
            let (Some(&p0), Some(&p1), Some(&p2), Some(&p3)) = (
                poly.get(idx),
                poly.get(idx.saturating_add(1)),
                poly.get(idx.saturating_add(2)),
                poly.get(idx.saturating_add(3)),
            ) else {
                break;
            };
            let p1_h = (p1.y - p2.y).abs() <= 1e-4;
            let p0_h = (p0.y - p1.y).abs() <= 1e-4;
            let p2_h = (p2.y - p3.y).abs() <= 1e-4;
            if p0_h == p2_h && p1_h != p0_h && p1.manhattan(p2) <= 26.0 {
                let mut candidates: Vec<Vec<Point>> = Vec::with_capacity(2);
                if let (Some(head), Some(tail)) =
                    (poly.get(..idx), poly.get(idx.saturating_add(3)..))
                {
                    let mut cand_a =
                        Vec::with_capacity(head.len().saturating_add(tail.len()).saturating_add(1));
                    cand_a.extend_from_slice(head);
                    cand_a.push(if p0_h {
                        Point::new(p0.x, p3.y)
                    } else {
                        Point::new(p3.x, p0.y)
                    });
                    cand_a.extend_from_slice(tail);
                    candidates.push(cand_a);
                }
                if idx.saturating_add(3) < poly.len().saturating_sub(1)
                    && let (Some(head), Some(tail)) =
                        (poly.get(..=idx), poly.get(idx.saturating_add(4)..))
                {
                    let mut cand_b =
                        Vec::with_capacity(head.len().saturating_add(tail.len()).saturating_add(1));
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
            idx = idx.saturating_add(1);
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
            .map_or_else(Rect::default, |n| n.bbox);
        let dst_bbox = node_map
            .get(edge.target.node_id.as_str())
            .and_then(|&i| nodes.get(i))
            .map_or_else(Rect::default, |n| n.bbox);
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
        let src_bbox = src_node.map_or_else(Rect::default, |n| n.bbox);
        let dst_bbox = dst_node.map_or_else(Rect::default, |n| n.bbox);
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
                && cand_score.1.saturating_add(1) >= cur_score.1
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
        .map_or_else(Rect::default, |n| n.bbox);
    let dst_bbox = node_map
        .get(edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or_else(Rect::default, |n| n.bbox);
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
                obs = obs.saturating_add(1);
            }
            let (c, col) = segment_interaction_metrics(seg, others);
            crossings = crossings.saturating_add(c);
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

    #[test]
    fn global_mlcm_unwinds_coupled_two_corridor_bundle() {
        // 4 parallel edges run through H1 -> V1 -> H2 in a twisted initial order.
        let nodes = vec![
            leaf("s0", Rect::new(0.0, 20.0, 40.0, 20.0)),
            leaf("s1", Rect::new(0.0, 60.0, 40.0, 20.0)),
            leaf("s2", Rect::new(0.0, 100.0, 40.0, 20.0)),
            leaf("s3", Rect::new(0.0, 140.0, 40.0, 20.0)),
            leaf("t0", Rect::new(400.0, 220.0, 40.0, 20.0)),
            leaf("t1", Rect::new(400.0, 260.0, 40.0, 20.0)),
            leaf("t2", Rect::new(400.0, 300.0, 40.0, 20.0)),
            leaf("t3", Rect::new(400.0, 340.0, 40.0, 20.0)),
        ];
        let parent_of: BTreeMap<&str, Option<&str>> =
            nodes.iter().map(|n| (n.id.as_str(), None)).collect();
        let make_poly = |sy: f64, h1y: f64, vx: f64, h2y: f64, ty: f64| {
            vec![
                Point::new(40.0, sy),
                Point::new(80.0, sy),
                Point::new(80.0, h1y),
                Point::new(vx, h1y),
                Point::new(vx, h2y),
                Point::new(360.0, h2y),
                Point::new(360.0, ty),
                Point::new(400.0, ty),
            ]
        };
        let specs = [
            (0, 30.0, 86.0, 212.0, 286.0, 230.0),
            (1, 70.0, 80.0, 206.0, 280.0, 270.0),
            (2, 110.0, 92.0, 200.0, 292.0, 310.0),
            (3, 150.0, 74.0, 194.0, 274.0, 350.0),
        ];
        let mut routed: Vec<EdgeLayout> = specs
            .into_iter()
            .map(|(i, sy, h1y, vx, h2y, ty)| EdgeLayout {
                id: format!("e{i}"),
                source: EndpointRef::node(format!("s{i}")),
                target: EndpointRef::node(format!("t{i}")),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: make_poly(sy, h1y, vx, h2y, ty),
                style: EdgeVisualStyle::default(),
            })
            .collect();

        separate_parallel_channels(&nodes, &parent_of, &mut routed);

        let mut total_crossings = 0_usize;
        for (idx, edge) in routed.iter().enumerate() {
            let others = collect_local_segments(&routed, idx, Rect::new(0.0, 0.0, 500.0, 400.0));
            let (_, cross, _, _, _) = measure_route_defects(&edge.polyline, &[], &others);
            total_crossings += cross;
        }
        assert_eq!(
            total_crossings, 0,
            "coupled bundle kept crossings: {routed:?}"
        );
    }

    #[test]
    fn resolve_remaining_collinear_tracks_separates_post_frame_interior_overlap() {
        let nodes = vec![
            leaf("s0", Rect::new(0.0, 20.0, 40.0, 40.0)),
            leaf("t0", Rect::new(220.0, 20.0, 40.0, 40.0)),
            leaf("s1", Rect::new(0.0, 120.0, 40.0, 40.0)),
            leaf("t1", Rect::new(220.0, 120.0, 40.0, 40.0)),
        ];
        let parent_of: BTreeMap<&str, Option<&str>> =
            nodes.iter().map(|n| (n.id.as_str(), None)).collect();
        let mut routed = vec![
            EdgeLayout {
                id: "e0".to_owned(),
                source: EndpointRef::node("s0"),
                target: EndpointRef::node("t0"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(20.0, 60.0),
                    Point::new(20.0, 90.0),
                    Point::new(240.0, 90.0),
                    Point::new(240.0, 60.0),
                ],
                style: EdgeVisualStyle::default(),
            },
            EdgeLayout {
                id: "e1".to_owned(),
                source: EndpointRef::node("s1"),
                target: EndpointRef::node("t1"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(20.0, 120.0),
                    Point::new(20.0, 90.0),
                    Point::new(240.0, 90.0),
                    Point::new(240.0, 120.0),
                ],
                style: EdgeVisualStyle::default(),
            },
        ];

        resolve_remaining_collinear_tracks(&nodes, &parent_of, &mut routed);

        let sep = (routed[0].polyline[1].y - routed[1].polyline[1].y).abs();
        assert!(
            sep >= 6.0,
            "expected >= 6px separation after post-frame pass, got {sep}: {routed:?}"
        );
    }

    #[test]
    fn resolve_remaining_collinear_tracks_untangles_degenerate_z_crossing() {
        let nodes = vec![
            leaf("a0", Rect::new(0.0, 0.0, 40.0, 40.0)),
            leaf("a1", Rect::new(200.0, 120.0, 40.0, 40.0)),
            leaf("b0", Rect::new(200.0, 30.0, 40.0, 40.0)),
            leaf("b1", Rect::new(0.0, 70.0, 40.0, 40.0)),
        ];
        let parent_of: BTreeMap<&str, Option<&str>> =
            nodes.iter().map(|n| (n.id.as_str(), None)).collect();
        let mut routed = vec![
            EdgeLayout {
                id: "ea".to_owned(),
                source: EndpointRef::node("a0"),
                target: EndpointRef::node("a1"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(40.0, 20.0),
                    Point::new(120.0, 20.0),
                    Point::new(120.0, 140.0),
                    Point::new(200.0, 140.0),
                ],
                style: EdgeVisualStyle::default(),
            },
            EdgeLayout {
                id: "eb".to_owned(),
                source: EndpointRef::node("b0"),
                target: EndpointRef::node("b1"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(200.0, 50.0),
                    Point::new(120.0, 50.0),
                    Point::new(120.0, 90.0),
                    Point::new(40.0, 90.0),
                ],
                style: EdgeVisualStyle::default(),
            },
        ];

        resolve_remaining_collinear_tracks(&nodes, &parent_of, &mut routed);

        let sep = (routed[0].polyline[1].x - routed[1].polyline[1].x).abs();
        assert!(
            sep >= 6.0,
            "expected degenerate Z crossing separated by >= 6px, got {sep}: {routed:?}"
        );
        let others = collect_local_segments(&routed, 0, Rect::new(0.0, 0.0, 300.0, 200.0));
        let (_, _, colin, _, _) = measure_route_defects(&routed[0].polyline, &[], &others);
        assert!(
            colin <= 0.5,
            "expected zero collinearity after untangling, got {colin}: {routed:?}"
        );
    }
}
