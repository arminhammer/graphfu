//! Cross-hierarchy container refinement and placer-assigned container border ports (Phase 7F).

use crate::num::Cast as _;
use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{EdgeSpec, GraphDocument, Point, PortSide, Rect};
use crate::layout::routing::container_header_obstacle;
use crate::layout::{LayoutConfig, NodeLayout};

/// A placer-assigned attachment point on a container's facing border.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ContainerBorderPort {
    /// Container node ID whose border this port sits on.
    pub container_id: String,
    /// Container perimeter bounding box.
    pub container_bbox: Rect,
    /// Border face facing the opposite endpoint's scope.
    pub side: PortSide,
    /// Ordered coordinate on the container's perimeter.
    pub position: Point,
}

/// Placer-assigned container border ports for one edge.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct EdgeBorderPlan {
    /// Outgoing border port on the outermost exited container (if any).
    pub src_border: Option<ContainerBorderPort>,
    /// Incoming border port on the outermost entered container (if any).
    pub dst_border: Option<ContainerBorderPort>,
    /// True when the sibling scopes are cleanly separated along only one axis (strictly side-by-side or stacked).
    pub strictly_facing: bool,
}

type HierarchyCost = (usize, usize, f64);

struct StraightGraph {
    centers: Vec<Point>,
    edge_pairs: Vec<(usize, usize)>,
    incident: Vec<Vec<usize>>,
    edge_stamp: Vec<u32>,
    cur_stamp: u32,
}

impl StraightGraph {
    fn new(nodes: &[NodeLayout], edges: &[EdgeSpec]) -> Self {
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

/// Refine nested container child orderings top-down using straight crossings and container-border
/// crossing inversions.
pub(crate) fn refine_hierarchy_ordering(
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

    for _sweep in 0..2 {
        let mut sweep_changed = false;
        for &c_idx in &container_order {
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
            let in_c: Vec<bool> = {
                let mut mask = vec![false; nodes.len()];
                for &idx in subtrees.iter().flatten() {
                    if let Some(slot) = mask.get_mut(idx) {
                        *slot = true;
                    }
                }
                mask
            };
            let border_edges: Vec<(usize, usize)> = sg
                .edge_pairs
                .iter()
                .filter_map(|&(sa, da)| {
                    let s_in = in_c.get(sa).copied().unwrap_or(false);
                    let d_in = in_c.get(da).copied().unwrap_or(false);
                    if s_in == d_in {
                        None
                    } else if s_in {
                        Some((sa, da))
                    } else {
                        Some((da, sa))
                    }
                })
                .collect();
            if border_edges.is_empty() {
                continue;
            }

            sweep_changed |= try_mirror_container_axis(
                nodes,
                &mut sg,
                c_bbox,
                &border_edges,
                &direct,
                &subtrees,
                true,
            );
            sweep_changed |= try_mirror_container_axis(
                nodes,
                &mut sg,
                c_bbox,
                &border_edges,
                &direct,
                &subtrees,
                false,
            );
            sweep_changed |= try_barycenter_sort_tracks(
                nodes,
                &mut sg,
                c_bbox,
                &border_edges,
                &in_c,
                &direct,
                &subtrees,
                config.container_padding,
            );
            for _pass in 0..2 {
                if !try_swap_container_subtrees(
                    nodes,
                    &mut sg,
                    c_bbox,
                    &border_edges,
                    &direct,
                    &subtrees,
                    config.container_padding,
                ) {
                    break;
                }
                sweep_changed = true;
            }
        }
        if !sweep_changed {
            break;
        }
    }
}

fn collect_pinned_ids(doc: &GraphDocument) -> BTreeSet<String> {
    fn visit_container(c: &crate::ir::ContainerSpec, out: &mut BTreeSet<String>) {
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
    let mut out = BTreeSet::new();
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
                d = d.saturating_add(1);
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
    let mut in_tree: BTreeSet<&str> = BTreeSet::new();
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

fn cost_strictly_better(after: HierarchyCost, before: HierarchyCost) -> bool {
    after.0 < before.0
        || (after.0 == before.0 && after.1 < before.1)
        || (after.0 == before.0 && after.1 == before.1 && after.2 + 1.0 < before.2)
}

const fn side_index(side: PortSide) -> usize {
    match side {
        PortSide::Left => 0,
        PortSide::Right => 1,
        PortSide::Top => 2,
        PortSide::Bottom => 3,
    }
}

fn container_border_inversions(
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    sg: &StraightGraph,
) -> usize {
    let center = c_bbox.center();
    let mut by_face: [Vec<(f64, f64)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for &(in_idx, ext_idx) in border_edges {
        let (Some(&ic), Some(&ec)) = (sg.centers.get(in_idx), sg.centers.get(ext_idx)) else {
            continue;
        };
        let face = if ec.x < c_bbox.x && ec.y >= c_bbox.y && ec.y <= c_bbox.bottom() {
            PortSide::Left
        } else if ec.x > c_bbox.right() && ec.y >= c_bbox.y && ec.y <= c_bbox.bottom() {
            PortSide::Right
        } else if ec.y < c_bbox.y && ec.x >= c_bbox.x && ec.x <= c_bbox.right() {
            PortSide::Top
        } else if ec.y > c_bbox.bottom() && ec.x >= c_bbox.x && ec.x <= c_bbox.right() {
            PortSide::Bottom
        } else if (ec.x - center.x).abs() >= (ec.y - center.y).abs() {
            if ec.x < center.x {
                PortSide::Left
            } else {
                PortSide::Right
            }
        } else if ec.y < center.y {
            PortSide::Top
        } else {
            PortSide::Bottom
        };
        let pair = match face {
            PortSide::Left | PortSide::Right => (ic.y, ec.y),
            PortSide::Top | PortSide::Bottom => (ic.x, ec.x),
        };
        if let Some(bucket) = by_face.get_mut(side_index(face)) {
            bucket.push(pair);
        }
    }

    let mut inversions = 0_usize;
    for pairs in &by_face {
        for i in 0..pairs.len() {
            let Some(&a) = pairs.get(i) else { continue };
            for &b in pairs.get(i.saturating_add(1)..).unwrap_or(&[]) {
                if (a.0 - b.0) * (a.1 - b.1) < -1.0 {
                    inversions = inversions.saturating_add(1);
                }
            }
        }
    }
    inversions
}

fn affected_hierarchy_cost(
    moved_nodes: &[usize],
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    sg: &mut StraightGraph,
    max_crossings: usize,
) -> HierarchyCost {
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
                cross = cross.saturating_add(1);
                // Already worse than the caller's bound, whatever the other terms are.
                if cross > max_crossings {
                    return (cross, usize::MAX, f64::INFINITY);
                }
            }
        }
    }
    let inversions = container_border_inversions(c_bbox, border_edges, sg);
    (cross, inversions, len_sum)
}

fn try_mirror_container_axis(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    direct: &[usize],
    subtrees: &[Vec<usize>],
    horizontal: bool,
) -> bool {
    let mut min_c = f64::INFINITY;
    let mut max_c = f64::NEG_INFINITY;
    for &di in direct {
        if let Some(n) = nodes.get(di) {
            let eb = super::elevated_bbox(n);
            if horizontal {
                min_c = min_c.min(eb.x);
                max_c = max_c.max(eb.right());
            } else {
                min_c = min_c.min(eb.y);
                max_c = max_c.max(eb.bottom());
            }
        }
    }
    if !min_c.is_finite() {
        return false;
    }

    let moved_all: Vec<usize> = subtrees.iter().flatten().copied().collect();
    let before = affected_hierarchy_cost(&moved_all, c_bbox, border_edges, sg, usize::MAX);
    let mut shifts: Vec<(f64, f64)> = Vec::with_capacity(direct.len());
    for (&di, tree) in direct.iter().zip(subtrees.iter()) {
        let Some(b) = nodes.get(di).map(super::elevated_bbox) else {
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

    let after = affected_hierarchy_cost(&moved_all, c_bbox, border_edges, sg, before.0);
    if cost_strictly_better(after, before) {
        true
    } else {
        for (tree, (dx, dy)) in subtrees.iter().zip(shifts) {
            translate_subtree(nodes, &mut sg.centers, tree, -dx, -dy);
        }
        false
    }
}

fn container_inner_bounds(nodes: &[NodeLayout], direct: &[usize], c_bbox: Rect, pad: f64) -> Rect {
    let inner_y = direct
        .iter()
        .filter_map(|&di| nodes.get(di).map(|n| n.bbox.y))
        .fold(f64::INFINITY, f64::min);
    let top = inner_y - 1.0;
    let bottom = c_bbox.bottom() - pad * 0.4;
    let left = c_bbox.x + pad * 0.4;
    let right = c_bbox.right() - pad * 0.4;
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

fn collect_axis_bands(nodes: &[NodeLayout], direct: &[usize], horizontal: bool) -> Vec<Vec<usize>> {
    let coord = |k: usize| -> f64 {
        direct.get(k).and_then(|&d| nodes.get(d)).map_or(0.0, |n| {
            if horizontal {
                n.bbox.center().y
            } else {
                n.bbox.center().x
            }
        })
    };
    let sort_coord = |k: usize| -> f64 {
        direct
            .get(k)
            .and_then(|&d| nodes.get(d))
            .map_or(0.0, |n| if horizontal { n.bbox.x } else { n.bbox.y })
    };
    let mut order: Vec<usize> = (0..direct.len()).collect();
    order.sort_by(|&a, &b| coord(a).total_cmp(&coord(b)));

    let mut bands = Vec::new();
    let mut i = 0_usize;
    while i < order.len() {
        let anchor = order.get(i).map_or(0.0, |&k| coord(k));
        let mut j = i.saturating_add(1);
        while j < order.len() {
            let cy = order.get(j).map_or(anchor, |&k| coord(k));
            if (cy - anchor).abs() <= 28.0 {
                j = j.saturating_add(1);
            } else {
                break;
            }
        }
        if j.saturating_sub(i) >= 2
            && let Some(slice) = order.get(i..j)
        {
            let mut track = slice.to_vec();
            track.sort_by(|&a, &b| sort_coord(a).total_cmp(&sort_coord(b)));
            bands.push(track);
        }
        i = j;
    }
    bands
}

#[expect(
    clippy::too_many_arguments,
    reason = "barycenter track sorting operates over container bounds and border edges"
)]
fn try_barycenter_sort_tracks(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    in_c: &[bool],
    direct: &[usize],
    subtrees: &[Vec<usize>],
    pad: f64,
) -> bool {
    let bounds = container_inner_bounds(nodes, direct, c_bbox, pad);
    let in_bounds = |r: Rect| {
        r.x >= bounds.x
            && r.right() <= bounds.right()
            && r.y >= bounds.y
            && r.bottom() <= bounds.bottom()
    };
    let mut changed = false;

    for horizontal in [true, false] {
        let bands = collect_axis_bands(nodes, direct, horizontal);
        for track in bands {
            let mut in_track = vec![false; nodes.len()];
            for &sib_i in &track {
                if let Some(tree) = subtrees.get(sib_i) {
                    for &ni in tree {
                        if let Some(slot) = in_track.get_mut(ni) {
                            *slot = true;
                        }
                    }
                }
            }

            let mut scored: Vec<(f64, usize, usize)> = Vec::with_capacity(track.len());
            for (slot, &sib_i) in track.iter().enumerate() {
                let mut tree_set = vec![false; nodes.len()];
                if let Some(tree) = subtrees.get(sib_i) {
                    for &ni in tree {
                        if let Some(s) = tree_set.get_mut(ni) {
                            *s = true;
                        }
                    }
                }
                let mut sum = 0.0_f64;
                let mut w_sum = 0.0_f64;
                if let Some(tree) = subtrees.get(sib_i) {
                    for &ni in tree {
                        let Some(edge_list) = sg.incident.get(ni) else {
                            continue;
                        };
                        for &ei in edge_list {
                            let Some(&(sa, da)) = sg.edge_pairs.get(ei) else {
                                continue;
                            };
                            let peer = if sa == ni { da } else { sa };
                            if tree_set.get(peer).copied().unwrap_or(false) {
                                continue;
                            }
                            let Some(&pc) = sg.centers.get(peer) else {
                                continue;
                            };
                            let weight = if !in_c.get(peer).copied().unwrap_or(false) {
                                2.0
                            } else if !in_track.get(peer).copied().unwrap_or(false) {
                                1.0
                            } else {
                                0.5
                            };
                            let val = if horizontal { pc.x } else { pc.y };
                            sum += weight * val;
                            w_sum += weight;
                        }
                    }
                }
                let own_center = direct
                    .get(sib_i)
                    .and_then(|&d| nodes.get(d))
                    .map_or(0.0, |n| {
                        let c = n.bbox.center();
                        if horizontal { c.x } else { c.y }
                    });
                let bary = if w_sum > 0.0 { sum / w_sum } else { own_center };
                scored.push((bary, slot, sib_i));
            }
            scored.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let sorted_track: Vec<usize> = scored.into_iter().map(|(_, _, sib_i)| sib_i).collect();
            if sorted_track != track
                && try_commit_track_permutation(
                    nodes,
                    sg,
                    c_bbox,
                    border_edges,
                    direct,
                    subtrees,
                    &track,
                    &sorted_track,
                    horizontal,
                    &in_bounds,
                )
            {
                changed = true;
            }
        }
    }
    changed
}

fn try_swap_container_subtrees(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    direct: &[usize],
    subtrees: &[Vec<usize>],
    pad: f64,
) -> bool {
    let bounds = container_inner_bounds(nodes, direct, c_bbox, pad);
    let in_bounds = |r: Rect| {
        r.x >= bounds.x
            && r.right() <= bounds.right()
            && r.y >= bounds.y
            && r.bottom() <= bounds.bottom()
    };
    let mut changed = false;

    for i in 0..direct.len() {
        for j in i.saturating_add(1)..direct.len() {
            let (Some(bi), Some(bj)) = (
                direct
                    .get(i)
                    .and_then(|&d| nodes.get(d))
                    .map(super::elevated_bbox),
                direct
                    .get(j)
                    .and_then(|&d| nodes.get(d))
                    .map(super::elevated_bbox),
            ) else {
                continue;
            };
            let ci = bi.center();
            let cj = bj.center();

            // 1) Try exact row/column repacking when direct children share a row or column track,
            // preserving unequal item dimensions without overlap.
            let same_row = (ci.y - cj.y).abs() <= 28.0;
            let same_col = (ci.x - cj.x).abs() <= 28.0;
            if same_row || same_col {
                if try_repack_axis_swap(
                    nodes,
                    sg,
                    c_bbox,
                    border_edges,
                    direct,
                    subtrees,
                    i,
                    j,
                    same_row,
                    &in_bounds,
                ) {
                    changed = true;
                }
                continue;
            }

            if direct.len() > 16 && j >= i.saturating_add(6) {
                continue;
            }

            // 2) Fallback: centered rigid swap for general diagonal pairs.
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
                        let eb = super::elevated_bbox(nk);
                        cand_i.overlaps_with_margin(eb, 8.0) || cand_j.overlaps_with_margin(eb, 8.0)
                    })
            });
            if hits_other {
                continue;
            }

            let (Some(ti), Some(tj)) = (subtrees.get(i), subtrees.get(j)) else {
                continue;
            };
            let mut moved_pair = Vec::with_capacity(ti.len().saturating_add(tj.len()));
            moved_pair.extend_from_slice(ti);
            moved_pair.extend_from_slice(tj);

            let before = affected_hierarchy_cost(&moved_pair, c_bbox, border_edges, sg, usize::MAX);
            let (dxi, dyi) = (cand_i.x - bi.x, cand_i.y - bi.y);
            let (dxj, dyj) = (cand_j.x - bj.x, cand_j.y - bj.y);
            translate_subtree(nodes, &mut sg.centers, ti, dxi, dyi);
            translate_subtree(nodes, &mut sg.centers, tj, dxj, dyj);
            let after = affected_hierarchy_cost(&moved_pair, c_bbox, border_edges, sg, before.0);
            if cost_strictly_better(after, before) {
                changed = true;
            } else {
                translate_subtree(nodes, &mut sg.centers, ti, -dxi, -dyi);
                translate_subtree(nodes, &mut sg.centers, tj, -dxj, -dyj);
            }
        }
    }
    changed
}

#[expect(
    clippy::too_many_arguments,
    reason = "axis repack check swaps row/col sibling order safely"
)]
fn try_repack_axis_swap<F: Fn(Rect) -> bool>(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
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
    if track.len() < 2 || track.len() > 24 {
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
    let mut swapped_track = track.clone();
    swapped_track.swap(pos_a, pos_b);

    try_commit_track_permutation(
        nodes,
        sg,
        c_bbox,
        border_edges,
        direct,
        subtrees,
        &track,
        &swapped_track,
        horizontal,
        in_bounds,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "commits validated track permutation when crossings or border inversions improve"
)]
fn try_commit_track_permutation<F: Fn(Rect) -> bool>(
    nodes: &mut [NodeLayout],
    sg: &mut StraightGraph,
    c_bbox: Rect,
    border_edges: &[(usize, usize)],
    direct: &[usize],
    subtrees: &[Vec<usize>],
    orig_track: &[usize],
    new_track: &[usize],
    horizontal: bool,
    in_bounds: &F,
) -> bool {
    let orig_rects: Vec<Rect> = orig_track
        .iter()
        .filter_map(|&k| {
            direct
                .get(k)
                .and_then(|&d| nodes.get(d))
                .map(super::elevated_bbox)
        })
        .collect();
    if orig_rects.len() != orig_track.len() || new_track.len() != orig_track.len() {
        return false;
    }
    let mut gaps = Vec::with_capacity(orig_track.len().saturating_sub(1));
    for w in orig_rects.windows(2) {
        if let [ra, rb] = *w {
            gaps.push(if horizontal {
                (rb.x - ra.right()).max(8.0)
            } else {
                (rb.y - ra.bottom()).max(8.0)
            });
        }
    }

    let start_pos = orig_rects
        .first()
        .map_or(0.0, |r| if horizontal { r.x } else { r.y });
    let mut cursor = start_pos;
    let mut cand_moves: Vec<(usize, f64, f64, Rect)> = Vec::with_capacity(new_track.len());
    for (slot, &sib_i) in new_track.iter().enumerate() {
        let Some(old_r) = direct
            .get(sib_i)
            .and_then(|&d| nodes.get(d))
            .map(super::elevated_bbox)
        else {
            return false;
        };
        let (cand_r, dx, dy) = if horizontal {
            let cy = orig_rects
                .get(slot)
                .map_or_else(|| old_r.center().y, |r| r.center().y);
            let ny = cy - old_r.height * 0.5;
            let nr = Rect::new(cursor, ny, old_r.width, old_r.height);
            cursor += old_r.width + gaps.get(slot).copied().unwrap_or(0.0);
            (nr, nr.x - old_r.x, nr.y - old_r.y)
        } else {
            let cx = orig_rects
                .get(slot)
                .map_or_else(|| old_r.center().x, |r| r.center().x);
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

    for (k, &dk) in direct.iter().enumerate() {
        if orig_track.contains(&k) {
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

    let before = affected_hierarchy_cost(&moved_track, c_bbox, border_edges, sg, usize::MAX);
    for &(sib_i, dx, dy, _) in &cand_moves {
        if let Some(tree) = subtrees.get(sib_i) {
            translate_subtree(nodes, &mut sg.centers, tree, dx, dy);
        }
    }
    let after = affected_hierarchy_cost(&moved_track, c_bbox, border_edges, sg, before.0);
    let improved = cost_strictly_better(after, before);
    if !improved {
        for &(sib_i, dx, dy, _) in &cand_moves {
            if let Some(tree) = subtrees.get(sib_i) {
                translate_subtree(nodes, &mut sg.centers, tree, -dx, -dy);
            }
        }
    }
    improved
}

fn ancestry_outer_to_inner<'a>(
    start: &'a str,
    parent_of: &BTreeMap<&'a str, Option<&'a str>>,
) -> Vec<&'a str> {
    let mut chain = Vec::new();
    let mut cur = Some(start);
    for _ in 0..=parent_of.len() {
        let Some(id) = cur else {
            break;
        };
        chain.push(id);
        cur = parent_of.get(id).copied().flatten();
    }
    chain.reverse();
    chain
}

fn facing_container_sides(
    sb: Rect,
    db: Rect,
    sc: Point,
    dc: Point,
) -> Option<(PortSide, PortSide, bool)> {
    let sep_x = (db.x - sb.right()).max(sb.x - db.right());
    let sep_y = (db.y - sb.bottom()).max(sb.y - db.bottom());
    if sep_x >= -1.0 && sep_y < -1.0 {
        Some(if db.x >= sb.right() - 1.0 {
            (PortSide::Right, PortSide::Left, true)
        } else {
            (PortSide::Left, PortSide::Right, true)
        })
    } else if sep_y >= -1.0 && sep_x < -1.0 {
        Some(if db.y >= sb.bottom() - 1.0 {
            (PortSide::Bottom, PortSide::Top, true)
        } else {
            (PortSide::Top, PortSide::Bottom, true)
        })
    } else if sep_x >= -1.0 && sep_y >= -1.0 {
        if (dc.x - sc.x).abs() >= (dc.y - sc.y).abs() {
            Some(if db.x >= sb.right() - 1.0 {
                (PortSide::Right, PortSide::Left, false)
            } else {
                (PortSide::Left, PortSide::Right, false)
            })
        } else {
            Some(if db.y >= sb.bottom() - 1.0 {
                (PortSide::Bottom, PortSide::Top, false)
            } else {
                (PortSide::Top, PortSide::Bottom, false)
            })
        }
    } else {
        None
    }
}

fn legal_face_span(cont: &NodeLayout, side: PortSide) -> (f64, f64) {
    match side {
        PortSide::Top => {
            let default_lo = cont.bbox.x + 16.0;
            let hi = (cont.bbox.right() - 16.0).max(default_lo + 2.0);
            let lo = container_header_obstacle(cont).map_or(default_lo, |hdr| {
                let past = hdr.right() + 10.0;
                if past + 8.0 <= hi { past } else { default_lo }
            });
            if lo <= hi {
                (lo, hi)
            } else {
                let cx = cont.bbox.center().x;
                (cx - 2.0, cx + 2.0)
            }
        }
        PortSide::Bottom => {
            let lo = cont.bbox.x + 16.0;
            let hi = cont.bbox.right() - 16.0;
            if lo <= hi {
                (lo, hi)
            } else {
                let cx = cont.bbox.center().x;
                (cx - 2.0, cx + 2.0)
            }
        }
        PortSide::Left | PortSide::Right => {
            let lo = if !cont.label.is_empty() && cont.bbox.height > 72.0 {
                cont.bbox.y + 36.0
            } else {
                cont.bbox.y + 16.0
            };
            let hi = cont.bbox.bottom() - 16.0;
            if lo <= hi {
                (lo, hi)
            } else {
                let cy = cont.bbox.center().y;
                (cy - 2.0, cy + 2.0)
            }
        }
    }
}

struct PendingBorderPort {
    edge_idx: usize,
    is_src: bool,
    own_proj: f64,
    peer_proj: f64,
    desired: f64,
}

/// Assign ordered placer-derived border ports on facing container boundaries for inter-container edges.
#[must_use]
pub fn assign_container_border_ports(
    nodes: &[NodeLayout],
    edges: &[EdgeSpec],
) -> Vec<EdgeBorderPlan> {
    let mut plans = vec![EdgeBorderPlan::default(); edges.len()];
    let by_id: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();

    let mut groups: BTreeMap<(usize, usize), (PortSide, Vec<PendingBorderPort>)> = BTreeMap::new();
    for (edge_idx, edge) in edges.iter().enumerate() {
        let (Some(&si), Some(&di)) = (
            by_id.get(edge.source.node_id.as_str()),
            by_id.get(edge.target.node_id.as_str()),
        ) else {
            continue;
        };
        if si == di {
            continue;
        }
        let (Some(src_n), Some(dst_n)) = (nodes.get(si), nodes.get(di)) else {
            continue;
        };
        let sa = ancestry_outer_to_inner(&src_n.id, &parent_of);
        let da = ancestry_outer_to_inner(&dst_n.id, &parent_of);
        let mut lca = 0_usize;
        while lca < sa.len() && lca < da.len() && sa.get(lca) == da.get(lca) {
            lca = lca.saturating_add(1);
        }
        let (Some(&sb_id), Some(&db_id)) = (sa.get(lca), da.get(lca)) else {
            continue;
        };
        let (Some(&sbi), Some(&dbi)) = (by_id.get(sb_id), by_id.get(db_id)) else {
            continue;
        };
        let (Some(src_block), Some(dst_block)) = (nodes.get(sbi), nodes.get(dbi)) else {
            continue;
        };
        if !src_block.is_container && !dst_block.is_container {
            continue;
        }
        let sc = src_n.bbox.center();
        let dc = dst_n.bbox.center();
        let Some((s_face, d_face, strictly_facing)) =
            facing_container_sides(src_block.bbox, dst_block.bbox, sc, dc)
        else {
            continue;
        };
        if let Some(plan_slot) = plans.get_mut(edge_idx) {
            plan_slot.strictly_facing = strictly_facing;
        }
        let proj = |pt: Point, face: PortSide| match face {
            PortSide::Left | PortSide::Right => pt.y,
            PortSide::Top | PortSide::Bottom => pt.x,
        };
        if src_block.is_container {
            let own = proj(sc, s_face);
            let peer = proj(dc, s_face);
            groups
                .entry((sbi, side_index(s_face)))
                .or_insert_with(|| (s_face, Vec::new()))
                .1
                .push(PendingBorderPort {
                    edge_idx,
                    is_src: true,
                    own_proj: own,
                    peer_proj: peer,
                    desired: 0.7 * own + 0.3 * peer,
                });
        }
        if dst_block.is_container {
            let own = proj(dc, d_face);
            let peer = proj(sc, d_face);
            groups
                .entry((dbi, side_index(d_face)))
                .or_insert_with(|| (d_face, Vec::new()))
                .1
                .push(PendingBorderPort {
                    edge_idx,
                    is_src: false,
                    own_proj: own,
                    peer_proj: peer,
                    desired: 0.7 * own + 0.3 * peer,
                });
        }
    }

    for ((c_idx, _), (side, mut items)) in groups {
        let Some(cont) = nodes.get(c_idx) else {
            continue;
        };
        let (lo, hi) = legal_face_span(cont, side);
        items.sort_by(|a, b| {
            a.own_proj
                .total_cmp(&b.own_proj)
                .then_with(|| a.peer_proj.total_cmp(&b.peer_proj))
                .then_with(|| a.edge_idx.cmp(&b.edge_idx))
        });

        let k = items.len();
        let span = (hi - lo).max(0.0);
        let step = if k <= 1 {
            0.0
        } else {
            let raw = (span / k.to_f64()).clamp(6.0, 14.0);
            raw.min(span / (k.saturating_sub(1).to_f64()))
        };

        let mut coords: Vec<f64> = items.iter().map(|it| it.desired.clamp(lo, hi)).collect();
        for i in 1..k {
            let prev = coords.get(i.saturating_sub(1)).copied();
            if let (Some(p), Some(cur)) = (prev, coords.get_mut(i)) {
                *cur = (*cur).max(p + step);
            }
        }
        if let Some(last) = coords.last_mut() {
            *last = (*last).min(hi);
        }
        for i in (0..k.saturating_sub(1)).rev() {
            let next = coords.get(i.saturating_add(1)).copied();
            if let (Some(nx), Some(cur)) = (next, coords.get_mut(i)) {
                *cur = (*cur).min(nx - step).clamp(lo, hi);
            }
        }

        for (item, coord) in items.into_iter().zip(coords) {
            let coord = coord.clamp(lo, hi);
            let pos = match side {
                PortSide::Left => Point::new(cont.bbox.x, coord),
                PortSide::Right => Point::new(cont.bbox.right(), coord),
                PortSide::Top => Point::new(coord, cont.bbox.y),
                PortSide::Bottom => Point::new(coord, cont.bbox.bottom()),
            };
            let bp = ContainerBorderPort {
                container_id: cont.id.clone(),
                container_bbox: cont.bbox,
                side,
                position: pos,
            };
            if let Some(slot) = plans.get_mut(item.edge_idx) {
                if item.is_src {
                    slot.src_border = Some(bp);
                } else {
                    slot.dst_border = Some(bp);
                }
            }
        }
    }

    plans
}

/// Check whether `polyline` exits (when `outgoing`) or enters (when `!outgoing`) `container_bbox`
/// across the specified `expected_side` border face.
pub(crate) fn crosses_border_on_side(
    polyline: &[Point],
    container_bbox: Rect,
    expected_side: PortSide,
    outgoing: bool,
) -> bool {
    let n = polyline.len();
    if n < 2 {
        return false;
    }
    let in_box = |p: Point| {
        p.x >= container_bbox.x - 0.5
            && p.x <= container_bbox.right() + 0.5
            && p.y >= container_bbox.y - 0.5
            && p.y <= container_bbox.bottom() + 0.5
    };
    let on_span_y = |y: f64| y >= container_bbox.y - 0.5 && y <= container_bbox.bottom() + 0.5;
    let on_span_x = |x: f64| x >= container_bbox.x - 0.5 && x <= container_bbox.right() + 0.5;

    for step in 0..n.saturating_sub(1) {
        let (from, to) = if outgoing {
            let (Some(&a), Some(&b)) = (polyline.get(step), polyline.get(step.saturating_add(1)))
            else {
                continue;
            };
            (a, b)
        } else {
            let idx = n.saturating_sub(1).saturating_sub(step);
            let (Some(&b), Some(&a)) = (polyline.get(idx), polyline.get(idx.saturating_sub(1)))
            else {
                continue;
            };
            (b, a)
        };
        if !in_box(from) || in_box(to) {
            continue;
        }
        let exited = if (from.y - to.y).abs() <= 1e-3 {
            if to.x > container_bbox.right() + 0.5 && on_span_y(from.y) {
                Some(PortSide::Right)
            } else if to.x < container_bbox.x - 0.5 && on_span_y(from.y) {
                Some(PortSide::Left)
            } else {
                None
            }
        } else if (from.x - to.x).abs() <= 1e-3 {
            if to.y > container_bbox.bottom() + 0.5 && on_span_x(from.x) {
                Some(PortSide::Bottom)
            } else if to.y < container_bbox.y - 0.5 && on_span_x(from.x) {
                Some(PortSide::Top)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(side) = exited {
            return side == expected_side;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EndpointRef, NodeShape, VisualStyle};

    fn test_node(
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

    fn test_edge(id: &str, src: &str, dst: &str) -> EdgeSpec {
        EdgeSpec {
            id: id.to_owned(),
            source: EndpointRef::node(src),
            target: EndpointRef::node(dst),
            label: None,
            directed: true,
            bidirectional: false,
            style: crate::ir::EdgeVisualStyle::default(),
        }
    }

    #[test]
    fn barycenter_refinement_untangles_inverted_inter_container_order() {
        // Two side-by-side containers with three vertically stacked children each whose edges
        // are inverted (`a1->b3`, `a2->b2`, `a3->b1`).
        let mut nodes = vec![
            test_node(
                "left",
                None,
                true,
                Rect::new(0.0, 0.0, 140.0, 260.0),
                "Left",
            ),
            test_node(
                "left.a1",
                Some("left"),
                false,
                Rect::new(20.0, 40.0, 100.0, 40.0),
                "a1",
            ),
            test_node(
                "left.a2",
                Some("left"),
                false,
                Rect::new(20.0, 110.0, 100.0, 40.0),
                "a2",
            ),
            test_node(
                "left.a3",
                Some("left"),
                false,
                Rect::new(20.0, 180.0, 100.0, 40.0),
                "a3",
            ),
            test_node(
                "right",
                None,
                true,
                Rect::new(260.0, 0.0, 140.0, 260.0),
                "Right",
            ),
            test_node(
                "right.b1",
                Some("right"),
                false,
                Rect::new(280.0, 40.0, 100.0, 40.0),
                "b1",
            ),
            test_node(
                "right.b2",
                Some("right"),
                false,
                Rect::new(280.0, 110.0, 100.0, 40.0),
                "b2",
            ),
            test_node(
                "right.b3",
                Some("right"),
                false,
                Rect::new(280.0, 180.0, 100.0, 40.0),
                "b3",
            ),
        ];
        let doc = GraphDocument {
            edges: vec![
                test_edge("e0", "left.a1", "right.b3"),
                test_edge("e1", "left.a2", "right.b2"),
                test_edge("e2", "left.a3", "right.b1"),
            ],
            ..GraphDocument::default()
        };
        refine_hierarchy_ordering(&doc, &mut nodes, &LayoutConfig::default());
        let a1_y = nodes[1].bbox.y;
        let a3_y = nodes[3].bbox.y;
        let b1_y = nodes[5].bbox.y;
        let b3_y = nodes[7].bbox.y;
        assert!(
            (a1_y - b3_y).abs() <= 1.0 && (a3_y - b1_y).abs() <= 1.0,
            "expected inverted cross-container peers aligned on y: a1={a1_y}, a3={a3_y}, b1={b1_y}, b3={b3_y}"
        );
    }

    #[test]
    fn assign_container_border_ports_picks_facing_sides_and_avoids_header() {
        let nodes = vec![
            test_node("top", None, true, Rect::new(0.0, 0.0, 220.0, 120.0), "Top"),
            test_node(
                "top.a",
                Some("top"),
                false,
                Rect::new(20.0, 50.0, 60.0, 40.0),
                "a",
            ),
            test_node(
                "bot",
                None,
                true,
                Rect::new(0.0, 200.0, 220.0, 120.0),
                "Service Group Header",
            ),
            test_node(
                "bot.b",
                Some("bot"),
                false,
                Rect::new(20.0, 250.0, 60.0, 40.0),
                "b",
            ),
        ];
        let edges = vec![test_edge("e0", "top.a", "bot.b")];
        let plans = assign_container_border_ports(&nodes, &edges);
        let sb = plans[0].src_border.as_ref().expect("src border");
        let db = plans[0].dst_border.as_ref().expect("dst border");
        assert_eq!(sb.side, PortSide::Bottom);
        assert_eq!(db.side, PortSide::Top);
        let hdr = container_header_obstacle(&nodes[2]).expect("header");
        assert!(
            db.position.x >= hdr.right() + 9.0,
            "top border port {} must clear header obstacle right edge {}",
            db.position.x,
            hdr.right()
        );
    }

    #[test]
    fn assign_container_border_ports_orders_parallel_channels_monotonically() {
        let nodes = vec![
            test_node("c0", None, true, Rect::new(0.0, 0.0, 160.0, 280.0), "Left"),
            test_node(
                "c0.a1",
                Some("c0"),
                false,
                Rect::new(20.0, 50.0, 80.0, 40.0),
                "a1",
            ),
            test_node(
                "c0.a2",
                Some("c0"),
                false,
                Rect::new(20.0, 130.0, 80.0, 40.0),
                "a2",
            ),
            test_node(
                "c0.a3",
                Some("c0"),
                false,
                Rect::new(20.0, 210.0, 80.0, 40.0),
                "a3",
            ),
            test_node(
                "c1",
                None,
                true,
                Rect::new(260.0, 0.0, 160.0, 280.0),
                "Right",
            ),
            test_node(
                "c1.b1",
                Some("c1"),
                false,
                Rect::new(300.0, 50.0, 80.0, 40.0),
                "b1",
            ),
            test_node(
                "c1.b2",
                Some("c1"),
                false,
                Rect::new(300.0, 130.0, 80.0, 40.0),
                "b2",
            ),
            test_node(
                "c1.b3",
                Some("c1"),
                false,
                Rect::new(300.0, 210.0, 80.0, 40.0),
                "b3",
            ),
        ];
        let edges = vec![
            test_edge("e2", "c0.a3", "c1.b3"),
            test_edge("e0", "c0.a1", "c1.b1"),
            test_edge("e1", "c0.a2", "c1.b2"),
        ];
        let plans = assign_container_border_ports(&nodes, &edges);
        let ys: Vec<f64> = [1, 2, 0]
            .into_iter()
            .map(|i| plans[i].src_border.as_ref().unwrap().position.y)
            .collect();
        assert!(
            ys[0] + 6.0 <= ys[1] && ys[1] + 6.0 <= ys[2],
            "ports must be ordered and >=6px apart: {ys:?}"
        );
    }
}
