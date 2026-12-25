//! Stage 2's container handling, kept verbatim so the portfolio can race it against the
//! cross-hierarchy ordering and border-port routing in [`super::hierarchy`]
//! ([`super::LayoutConfig::classic_hierarchy`]). The ranker, which agrees with the analyzer,
//! picks whichever drawing is better per diagram.

use std::collections::BTreeMap;

use super::{LayoutConfig, NodeLayout, PlaceEdge, SiblingItem};
use crate::ir::{ContainerSpec, GraphDocument, Point, Rect};

pub(super) fn append_virtual_boundary_anchors(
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
                    let idx = base_len.saturating_add(extra_sibs.len());
                    extra_sibs.push(SiblingItem {
                        id: format!("__virt_in_{ext_root}"),
                        width: 1.0,
                        height: 1.0,
                        apron: 0.0,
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
                    let idx = base_len.saturating_add(extra_sibs.len());
                    extra_sibs.push(SiblingItem {
                        id: format!("__virt_out_{ext_root}"),
                        width: 1.0,
                        height: 1.0,
                        apron: 0.0,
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

pub(super) fn refine_containers_top_down(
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

fn affected_straight_cost(
    moved_nodes: &[usize],
    sg: &mut StraightGraph,
    max_crossings: usize,
) -> (usize, f64) {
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
                    return (cross, f64::INFINITY);
                }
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
    let before = affected_straight_cost(&moved_all, sg, usize::MAX);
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

    let after = affected_straight_cost(&moved_all, sg, before.0);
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
            i.saturating_add(6).min(direct.len())
        } else {
            direct.len()
        };
        for j in i.saturating_add(1)..j_end {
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
            let mut moved_pair = Vec::with_capacity(ti.len().saturating_add(tj.len()));
            moved_pair.extend_from_slice(ti);
            moved_pair.extend_from_slice(tj);

            let before = affected_straight_cost(&moved_pair, sg, usize::MAX);
            let (dxi, dyi) = (cand_i.x - bi.x, cand_i.y - bi.y);
            let (dxj, dyj) = (cand_j.x - bj.x, cand_j.y - bj.y);
            translate_subtree(nodes, &mut sg.centers, ti, dxi, dyi);
            translate_subtree(nodes, &mut sg.centers, tj, dxj, dyj);
            let after = affected_straight_cost(&moved_pair, sg, before.0);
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

    let before = affected_straight_cost(&moved_track, sg, usize::MAX);
    for &(sib_i, dx, dy, _) in &cand_moves {
        if let Some(tree) = subtrees.get(sib_i) {
            translate_subtree(nodes, &mut sg.centers, tree, dx, dy);
        }
    }
    let after = affected_straight_cost(&moved_track, sg, before.0);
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
