//! Symmetric Orthogonal Tree expert (`OrthoTree`) with Reingold-Tilford contours
//! and balanced hub-star wrapping.

use crate::num::Cast as _;
use std::collections::VecDeque;

use crate::ir::{FlowDirection, Point};
use crate::layout::layered::{PlaceEdge, PlaceItem};

/// Lay out hierarchical/tree-dominated or star graphs orthogonally with balanced contours.
#[must_use]
pub fn layout_ortho_tree(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    node_gap: f64,
    layer_gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![Point::new(0.0, 0.0)];
    }

    let comps = split_components(n, edges);
    if comps.len() > 1 {
        return layout_tree_components_shelf(
            items, edges, &comps, direction, target_ar, node_gap, layer_gap,
        );
    }

    layout_single_tree_component(items, edges, direction, target_ar, node_gap, layer_gap)
}

/// Lay out an explicitly rooted subtree (`root` in `0..items.len()`), returning
/// `(top_left_origins, width, height)` in global `direction` coordinates starting at `(0, 0)`.
#[must_use]
pub fn layout_rooted_subtree(
    items: &[PlaceItem],
    children: &[Vec<usize>],
    root: usize,
    direction: FlowDirection,
    node_gap: f64,
    layer_gap: f64,
) -> (Vec<Point>, f64, f64) {
    let n = items.len();
    if n == 0 || root >= n {
        return (Vec::new(), 0.0, 0.0);
    }
    let horizontal_flow = matches!(direction, FlowDirection::Right | FlowDirection::Left);

    let sub = build_subtree_box(
        items,
        children,
        root,
        horizontal_flow,
        node_gap,
        layer_gap,
        Some(1.35),
    );

    let mut origins = vec![Point::new(0.0, 0.0); n];
    for &(v, sec_center, prim_top) in &sub.nodes {
        if let Some(it) = items.get(v) {
            let pt = if horizontal_flow {
                Point::new(prim_top, sec_center - it.height * 0.5)
            } else {
                Point::new(sec_center - it.width * 0.5, prim_top)
            };
            if let Some(slot) = origins.get_mut(v) {
                *slot = pt;
            }
        }
    }

    let oriented = orient_for_direction(items, &origins, direction);
    let mut w = 0.0_f64;
    let mut h = 0.0_f64;
    for (it, &pt) in items.iter().zip(oriented.iter()) {
        w = w.max(pt.x + it.width);
        h = h.max(pt.y + it.height);
    }
    (oriented, w, h)
}

fn layout_tree_components_shelf(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    comps: &[Vec<usize>],
    direction: FlowDirection,
    target_ar: Option<f64>,
    node_gap: f64,
    layer_gap: f64,
) -> Vec<Point> {
    let n = items.len();
    let mut remap = vec![usize::MAX; n];
    let mut blocks: Vec<(Vec<usize>, Vec<Point>, f64, f64)> = Vec::with_capacity(comps.len());

    for comp in comps {
        let mut sub_items = Vec::with_capacity(comp.len());
        for (local_i, &orig_i) in comp.iter().enumerate() {
            if let Some(slot) = remap.get_mut(orig_i) {
                *slot = local_i;
            }
            if let Some(it) = items.get(orig_i) {
                sub_items.push(it.clone());
            }
        }
        let sub_edges: Vec<PlaceEdge> = edges
            .iter()
            .filter_map(|e| {
                let s = remap.get(e.src).copied().unwrap_or(usize::MAX);
                let d = remap.get(e.dst).copied().unwrap_or(usize::MAX);
                if s < comp.len() && d < comp.len() {
                    Some(PlaceEdge::new(s, d, e.directed))
                } else {
                    None
                }
            })
            .collect();
        for &orig_i in comp {
            if let Some(slot) = remap.get_mut(orig_i) {
                *slot = usize::MAX;
            }
        }

        let sub_pos = layout_single_tree_component(
            &sub_items, &sub_edges, direction, target_ar, node_gap, layer_gap,
        );
        let (mut bw, mut bh) = (0.0_f64, 0.0_f64);
        for (it, &pt) in sub_items.iter().zip(sub_pos.iter()) {
            bw = bw.max(pt.x + it.width);
            bh = bh.max(pt.y + it.height);
        }
        blocks.push((comp.clone(), sub_pos, bw, bh));
    }

    blocks.sort_by(|a, b| {
        b.0.len()
            .cmp(&a.0.len())
            .then_with(|| (b.2 * b.3).total_cmp(&(a.2 * a.3)))
    });
    crate::layout::layered::pack_component_blocks(&blocks, n, node_gap * 1.25, target_ar)
}

fn layout_single_tree_component(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    node_gap: f64,
    layer_gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![Point::new(0.0, 0.0)];
    }

    let root = choose_tree_root(n, edges);
    let children = build_spanning_tree(n, edges, root);
    let horizontal_flow = matches!(direction, FlowDirection::Right | FlowDirection::Left);

    let sub = build_subtree_box(
        items,
        &children,
        root,
        horizontal_flow,
        node_gap,
        layer_gap,
        target_ar,
    );

    let mut origins = vec![Point::new(0.0, 0.0); n];
    for &(v, sec_center, prim_top) in &sub.nodes {
        if let Some(it) = items.get(v) {
            let pt = if horizontal_flow {
                Point::new(prim_top, sec_center - it.height * 0.5)
            } else {
                Point::new(sec_center - it.width * 0.5, prim_top)
            };
            if let Some(slot) = origins.get_mut(v) {
                *slot = pt;
            }
        }
    }

    orient_for_direction(items, &origins, direction)
}

fn choose_tree_root(n: usize, edges: &[PlaceEdge]) -> usize {
    let mut in_deg = vec![0_usize; n];
    let mut out_deg = vec![0_usize; n];
    let mut tot_deg = vec![0_usize; n];

    for e in edges {
        if e.src >= n || e.dst >= n || e.src == e.dst {
            continue;
        }
        if let Some(d) = tot_deg.get_mut(e.src) {
            *d = d.saturating_add(1);
        }
        if let Some(d) = tot_deg.get_mut(e.dst) {
            *d = d.saturating_add(1);
        }
        if e.directed {
            if let Some(d) = out_deg.get_mut(e.src) {
                *d = d.saturating_add(1);
            }
            if let Some(d) = in_deg.get_mut(e.dst) {
                *d = d.saturating_add(1);
            }
        }
    }

    // Prefer source roots (in_deg == 0) with highest out-degree/total-degree, else max hub degree.
    let zero_in = (0..n)
        .filter(|&i| in_deg.get(i).copied().unwrap_or(1) == 0)
        .max_by(|&a, &b| {
            let oa = out_deg.get(a).copied().unwrap_or(0);
            let ob = out_deg.get(b).copied().unwrap_or(0);
            oa.cmp(&ob)
                .then_with(|| {
                    tot_deg
                        .get(a)
                        .copied()
                        .unwrap_or(0)
                        .cmp(&tot_deg.get(b).copied().unwrap_or(0))
                })
                .then_with(|| b.cmp(&a))
        });

    if let Some(r) = zero_in
        && out_deg.get(r).copied().unwrap_or(0) > 0
    {
        return r;
    }

    (0..n)
        .max_by(|&a, &b| {
            let ta = tot_deg.get(a).copied().unwrap_or(0);
            let tb = tot_deg.get(b).copied().unwrap_or(0);
            ta.cmp(&tb).then_with(|| b.cmp(&a))
        })
        .unwrap_or(0)
}

fn build_spanning_tree(n: usize, edges: &[PlaceEdge], root: usize) -> Vec<Vec<usize>> {
    let mut dir_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut undir_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if e.src >= n || e.dst >= n || e.src == e.dst {
            continue;
        }
        if let Some(a) = dir_adj.get_mut(e.src)
            && !a.contains(&e.dst)
        {
            a.push(e.dst);
        }
        if let Some(a) = undir_adj.get_mut(e.src)
            && !a.contains(&e.dst)
        {
            a.push(e.dst);
        }
        if let Some(b) = undir_adj.get_mut(e.dst)
            && !b.contains(&e.src)
        {
            b.push(e.src);
        }
    }

    let mut visited = vec![false; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut queue = VecDeque::new();

    if let Some(v) = visited.get_mut(root) {
        *v = true;
    }
    queue.push_back(root);

    while let Some(u) = queue.pop_front() {
        if let Some(dnbrs) = dir_adj.get(u) {
            for &v in dnbrs {
                if !visited.get(v).copied().unwrap_or(true) {
                    if let Some(flag) = visited.get_mut(v) {
                        *flag = true;
                    }
                    if let Some(ch) = children.get_mut(u) {
                        ch.push(v);
                    }
                    queue.push_back(v);
                }
            }
        }
        if let Some(unbrs) = undir_adj.get(u) {
            for &v in unbrs {
                if !visited.get(v).copied().unwrap_or(true) {
                    if let Some(flag) = visited.get_mut(v) {
                        *flag = true;
                    }
                    if let Some(ch) = children.get_mut(u) {
                        ch.push(v);
                    }
                    queue.push_back(v);
                }
            }
        }
    }

    children
}

#[derive(Clone, Copy)]
struct PlacedRect {
    sec_lo: f64,
    sec_hi: f64,
    prim_lo: f64,
    prim_hi: f64,
}

struct SubtreeBox {
    /// Placed bounding intervals in local `(sec, prim)` coordinates.
    rects: Vec<PlacedRect>,
    /// Placed vertices `(idx, sec_center, prim_top)`.
    nodes: Vec<(usize, f64, f64)>,
}

fn build_subtree_box(
    items: &[PlaceItem],
    children: &[Vec<usize>],
    root: usize,
    horizontal_flow: bool,
    node_gap: f64,
    layer_gap: f64,
    target_ar: Option<f64>,
) -> SubtreeBox {
    let it = items.get(root);
    let root_sec = it.map_or(96.0, |i| if horizontal_flow { i.height } else { i.width });
    let root_prim = it.map_or(44.0, |i| if horizontal_flow { i.width } else { i.height });

    let root_children = children.get(root).map_or(&[][..], Vec::as_slice);
    if root_children.is_empty() {
        return SubtreeBox {
            rects: vec![PlacedRect {
                sec_lo: 0.0,
                sec_hi: root_sec,
                prim_lo: 0.0,
                prim_hi: root_prim,
            }],
            nodes: vec![(root, root_sec * 0.5, 0.0)],
        };
    }

    // Special compact star/hub grid wrapping when `root` fans out into `>= 6` direct leaf nodes.
    let all_direct_leaves = root_children.len() >= 6
        && root_children
            .iter()
            .all(|&c| children.get(c).is_none_or(Vec::is_empty));
    if all_direct_leaves {
        return layout_wrapped_leaf_hub(
            items,
            root,
            root_sec,
            root_prim,
            root_children,
            horizontal_flow,
            node_gap,
            layer_gap,
            target_ar.unwrap_or(1.35),
        );
    }

    let sub_boxes: Vec<SubtreeBox> = root_children
        .iter()
        .map(|&c| {
            build_subtree_box(
                items,
                children,
                c,
                horizontal_flow,
                node_gap,
                layer_gap,
                target_ar,
            )
        })
        .collect();

    let mut merged_rects: Vec<PlacedRect> = Vec::new();
    let mut child_shifts: Vec<f64> = vec![0.0; sub_boxes.len()];
    let prim_pad = node_gap * 0.5;

    for (k, sub) in sub_boxes.iter().enumerate() {
        let mut req_shift = 0.0_f64;
        if k > 0 {
            for &a in &merged_rects {
                for &b in &sub.rects {
                    if a.prim_lo < b.prim_hi + prim_pad && b.prim_lo < a.prim_hi + prim_pad {
                        req_shift = req_shift.max(a.sec_hi + node_gap - b.sec_lo);
                    }
                }
            }
        }
        let min_b_sec = sub
            .rects
            .iter()
            .map(|r| r.sec_lo)
            .fold(f64::INFINITY, f64::min);
        if min_b_sec.is_finite() {
            req_shift = req_shift.max(-min_b_sec);
        }
        if let Some(s) = child_shifts.get_mut(k) {
            *s = req_shift;
        }
        for &r in &sub.rects {
            merged_rects.push(PlacedRect {
                sec_lo: r.sec_lo + req_shift,
                sec_hi: r.sec_hi + req_shift,
                prim_lo: r.prim_lo,
                prim_hi: r.prim_hi,
            });
        }
    }

    let first_center = sub_boxes
        .first()
        .and_then(|s| s.nodes.first())
        .map_or(root_sec * 0.5, |&(_, c, _)| c)
        + child_shifts.first().copied().unwrap_or(0.0);
    let last_center = sub_boxes
        .last()
        .and_then(|s| s.nodes.first())
        .map_or(root_sec * 0.5, |&(_, c, _)| c)
        + child_shifts.last().copied().unwrap_or(0.0);
    let desired_root_center = f64::midpoint(first_center, last_center);
    let root_left = desired_root_center - root_sec * 0.5;
    let global_shift = if root_left < 0.0 { -root_left } else { 0.0 };

    let prim_offset = root_prim + layer_gap;
    let mut out_rects = Vec::with_capacity(merged_rects.len().saturating_add(1));
    let root_l = root_left + global_shift;
    out_rects.push(PlacedRect {
        sec_lo: root_l,
        sec_hi: root_l + root_sec,
        prim_lo: 0.0,
        prim_hi: root_prim,
    });
    for r in merged_rects {
        out_rects.push(PlacedRect {
            sec_lo: r.sec_lo + global_shift,
            sec_hi: r.sec_hi + global_shift,
            prim_lo: r.prim_lo + prim_offset,
            prim_hi: r.prim_hi + prim_offset,
        });
    }

    let mut nodes = Vec::new();
    nodes.push((root, desired_root_center + global_shift, 0.0));
    for (sub, shift) in sub_boxes.into_iter().zip(child_shifts) {
        let total_s = shift + global_shift;
        for (v, sec_c, prim_p) in sub.nodes {
            nodes.push((v, sec_c + total_s, prim_offset + prim_p));
        }
    }

    SubtreeBox {
        rects: out_rects,
        nodes,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "hub-star grid wrapping carries node sizes and target aspect ratio"
)]
fn layout_wrapped_leaf_hub(
    items: &[PlaceItem],
    root: usize,
    root_sec: f64,
    root_prim: f64,
    leaves: &[usize],
    horizontal_flow: bool,
    node_gap: f64,
    layer_gap: f64,
    target_ar: f64,
) -> SubtreeBox {
    let m = leaves.len();
    let cols = (m.to_f64() * target_ar.clamp(0.6, 2.0))
        .sqrt()
        .ceil()
        .clamp(2.0, 5.0)
        .to_usize();
    let cols = cols.min(m).max(2);
    let rows = m.div_ceil(cols);

    let mut col_w = vec![0.0_f64; cols];
    let mut row_h = vec![0.0_f64; rows];
    for (idx, &v) in leaves.iter().enumerate() {
        let c = idx.checked_rem(cols).unwrap_or(0);
        let r = idx.checked_div(cols).unwrap_or(0);
        if let Some(it) = items.get(v) {
            let (s_dim, p_dim) = if horizontal_flow {
                (it.height, it.width)
            } else {
                (it.width, it.height)
            };
            if let Some(cw) = col_w.get_mut(c) {
                *cw = (*cw).max(s_dim);
            }
            if let Some(rh) = row_h.get_mut(r) {
                *rh = (*rh).max(p_dim);
            }
        }
    }

    let mut col_center = vec![0.0_f64; cols];
    let mut sec_acc = 0.0_f64;
    for c in 0..cols {
        let cw = col_w.get(c).copied().unwrap_or(96.0);
        if let Some(cc) = col_center.get_mut(c) {
            *cc = sec_acc + cw * 0.5;
        }
        sec_acc += cw + node_gap;
    }
    let grid_sec = (sec_acc - node_gap).max(root_sec);
    let hub_center = grid_sec * 0.5;
    let shift_grid = (hub_center - (sec_acc - node_gap) * 0.5).max(0.0);

    let mut row_top = vec![0.0_f64; rows];
    let mut prim_acc = root_prim + layer_gap;
    for r in 0..rows {
        if let Some(rt) = row_top.get_mut(r) {
            *rt = prim_acc;
        }
        prim_acc += row_h.get(r).copied().unwrap_or(44.0) + node_gap * 0.85;
    }

    let mut nodes = Vec::with_capacity(m.saturating_add(1));
    let mut rects = Vec::with_capacity(m.saturating_add(1));
    nodes.push((root, hub_center, 0.0));
    rects.push(PlacedRect {
        sec_lo: hub_center - root_sec * 0.5,
        sec_hi: hub_center + root_sec * 0.5,
        prim_lo: 0.0,
        prim_hi: root_prim,
    });

    for (idx, &v) in leaves.iter().enumerate() {
        let c = idx.checked_rem(cols).unwrap_or(0);
        let r = idx.checked_div(cols).unwrap_or(0);
        let sc = col_center.get(c).copied().unwrap_or(hub_center) + shift_grid;
        let pt = row_top.get(r).copied().unwrap_or(root_prim + layer_gap);
        let (s_dim, p_dim) = items.get(v).map_or((96.0, 44.0), |it| {
            if horizontal_flow {
                (it.height, it.width)
            } else {
                (it.width, it.height)
            }
        });
        nodes.push((v, sc, pt));
        rects.push(PlacedRect {
            sec_lo: sc - s_dim * 0.5,
            sec_hi: sc + s_dim * 0.5,
            prim_lo: pt,
            prim_hi: pt + p_dim,
        });
    }

    SubtreeBox { rects, nodes }
}

fn split_components(n: usize, edges: &[PlaceEdge]) -> Vec<Vec<usize>> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if e.src >= n || e.dst >= n || e.src == e.dst {
            continue;
        }
        if let Some(a) = adj.get_mut(e.src) {
            a.push(e.dst);
        }
        if let Some(b) = adj.get_mut(e.dst) {
            b.push(e.src);
        }
    }
    let mut seen = vec![false; n];
    let mut comps = Vec::new();
    for start in 0..n {
        if seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        if let Some(f) = seen.get_mut(start) {
            *f = true;
        }
        let mut comp = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back(start);
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            if let Some(nbrs) = adj.get(u) {
                for &v in nbrs {
                    if !seen.get(v).copied().unwrap_or(true) {
                        if let Some(f) = seen.get_mut(v) {
                            *f = true;
                        }
                        queue.push_back(v);
                    }
                }
            }
        }
        comp.sort_unstable();
        comps.push(comp);
    }
    comps
}

fn orient_for_direction(
    items: &[PlaceItem],
    origins: &[Point],
    direction: FlowDirection,
) -> Vec<Point> {
    if origins.is_empty() {
        return Vec::new();
    }
    let max_x = items
        .iter()
        .zip(origins.iter())
        .map(|(it, p)| p.x + it.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = items
        .iter()
        .zip(origins.iter())
        .map(|(it, p)| p.y + it.height)
        .fold(f64::NEG_INFINITY, f64::max);

    let mut adjusted = Vec::with_capacity(origins.len());
    for (it, &pt) in items.iter().zip(origins.iter()) {
        let flipped = match direction {
            FlowDirection::Down | FlowDirection::Right => pt,
            FlowDirection::Up => Point::new(pt.x, max_y - (pt.y + it.height)),
            FlowDirection::Left => Point::new(max_x - (pt.x + it.width), pt.y),
        };
        adjusted.push(flipped);
    }

    let min_x = adjusted.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let min_y = adjusted.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    adjusted
        .into_iter()
        .map(|p| Point::new(p.x - min_x, p.y - min_y))
        .collect()
}
