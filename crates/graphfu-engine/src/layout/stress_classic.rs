//! Constrained stress and HOLA/ARCOL placement as they were before Phase 7D's feedback-aware
//! rewrite, kept so the portfolio can race both and keep the better-scoring drawing.
//!
//! The rewrite in [`super::stress`] (feedback-edge breaking, acyclic depth seeding, size-aware
//! ideals, largest-first subtree attachment) opens cyclic cores that the classic stress folds
//! over, but on some diagrams the classic placement draws a cleaner picture. Rather than trade
//! one set of diagrams for another, [`super::LayoutConfig::classic_placement`] selects this copy
//! for the stress experts, as it does [`super::layered_classic`] for the layered expert.

use std::cell::Cell;
use std::collections::VecDeque;

use crate::ir::{FlowDirection, Point, Rect};
use crate::layout::layered::{PlaceEdge, PlaceItem};

thread_local! {
    static CLASSIC_STRESS: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with the stress experts placing through this module rather than [`super::stress`].
/// Restores the previous setting afterwards.
pub(crate) fn with_classic_stress<T>(classic: bool, f: impl FnOnce() -> T) -> T {
    let prev = CLASSIC_STRESS.with(|m| m.replace(classic));
    let out = f();
    CLASSIC_STRESS.with(|m| m.set(prev));
    out
}

/// Whether the stress experts currently place through this module (see [`with_classic_stress`]).
pub(crate) fn active() -> bool {
    CLASSIC_STRESS.with(Cell::get)
}

/// Stress-majorization layout with component shelf-packing, flow backbone, ACA, and 1D VPSC.
#[must_use]
pub(super) fn layout_constrained_stress(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![Point::new(0.0, 0.0)];
    }

    let comps = connected_components(n, edges);
    if comps.len() > 1 {
        return layout_multi_component_shelf(
            items,
            edges,
            &comps,
            direction,
            target_ar,
            gap,
            layout_single_stress_component,
        );
    }

    layout_single_stress_component(items, edges, direction, target_ar, gap)
}

/// HOLA/ARCOL tree-peeling + AR stress core + cardinal subtree reattachment + VPSC/ACA.
#[must_use]
pub(super) fn layout_hola_arcol(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n <= 3 || edges.is_empty() {
        return layout_constrained_stress(items, edges, direction, target_ar, gap);
    }

    let components = connected_components(n, edges);
    if components.len() > 1 {
        return layout_multi_component_shelf(
            items,
            edges,
            &components,
            direction,
            target_ar,
            gap,
            layout_hola_arcol,
        );
    }

    let (core_nodes, peel_children) = peel_maximal_subtrees(n, edges);
    let has_any_peeled = peel_children.iter().any(|ch| !ch.is_empty());
    if core_nodes.len() <= 1 {
        // Pure tree graph: delegate cleanly to symmetric Reingold-Tilford tree layout.
        return crate::layout::tree::layout_ortho_tree(
            items,
            edges,
            direction,
            target_ar,
            gap,
            gap * 1.35,
        );
    }
    if !has_any_peeled {
        return layout_constrained_stress(items, edges, direction, target_ar, gap);
    }

    let mut core_remap = vec![None; n];
    let mut core_items = Vec::with_capacity(core_nodes.len());
    for (local_i, &orig_i) in core_nodes.iter().enumerate() {
        if let Some(slot) = core_remap.get_mut(orig_i) {
            *slot = Some(local_i);
        }
        if let Some(it) = items.get(orig_i) {
            core_items.push(it.clone());
        }
    }
    let core_edges: Vec<PlaceEdge> = edges
        .iter()
        .filter_map(|e| {
            let s = core_remap.get(e.src).copied().flatten()?;
            let d = core_remap.get(e.dst).copied().flatten()?;
            Some(PlaceEdge {
                src: s,
                dst: d,
                directed: e.directed,
                src_order: e.src_order,
                dst_order: e.dst_order,
            })
        })
        .collect();

    let core_origins =
        layout_constrained_stress(&core_items, &core_edges, direction, target_ar, gap * 1.25);

    let mut centers = vec![Point::new(0.0, 0.0); n];
    let mut placed_boxes: Vec<Rect> = Vec::with_capacity(n);
    for (local_i, &orig_i) in core_nodes.iter().enumerate() {
        if let (Some(&orig), Some(it), Some(dst)) = (
            core_origins.get(local_i),
            core_items.get(local_i),
            centers.get_mut(orig_i),
        ) {
            *dst = Point::new(orig.x + it.width * 0.5, orig.y + it.height * 0.5);
            placed_boxes.push(Rect::new(orig.x, orig.y, it.width, it.height));
        }
    }

    let core_center = mean_core_center(&core_nodes, &centers);
    attach_peeled_subtrees(
        items,
        &core_nodes,
        &peel_children,
        core_center,
        target_ar.unwrap_or(1.35),
        gap,
        &mut placed_boxes,
        &mut centers,
    );

    separate_and_normalize(items, edges, &mut centers, gap)
}

fn layout_multi_component_shelf(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    comps: &[Vec<usize>],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
    place: impl Fn(&[PlaceItem], &[PlaceEdge], FlowDirection, Option<f64>, f64) -> Vec<Point>,
) -> Vec<Point> {
    let n = items.len();
    let mut comp_boxes: Vec<(Vec<usize>, Vec<Point>, f64, f64)> = Vec::with_capacity(comps.len());

    let mut remap = vec![usize::MAX; n];
    for comp in comps {
        let mut sub_items = Vec::with_capacity(comp.len());
        for (local_i, &orig_i) in comp.iter().enumerate() {
            if let Some(r) = remap.get_mut(orig_i) {
                *r = local_i;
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
                    Some(PlaceEdge {
                        src: s,
                        dst: d,
                        directed: e.directed,
                        src_order: e.src_order,
                        dst_order: e.dst_order,
                    })
                } else {
                    None
                }
            })
            .collect();
        for &orig_i in comp {
            if let Some(r) = remap.get_mut(orig_i) {
                *r = usize::MAX;
            }
        }

        let sub_pos = place(&sub_items, &sub_edges, direction, target_ar, gap);
        let (mut w, mut h) = (0.0_f64, 0.0_f64);
        for (it, pt) in sub_items.iter().zip(sub_pos.iter()) {
            w = w.max(pt.x + it.width);
            h = h.max(pt.y + it.height);
        }
        comp_boxes.push((comp.clone(), sub_pos, w, h));
    }

    comp_boxes.sort_by(|a, b| {
        b.0.len()
            .cmp(&a.0.len())
            .then_with(|| (b.2 * b.3).total_cmp(&(a.2 * a.3)))
    });
    crate::layout::layered::pack_component_blocks(&comp_boxes, n, gap * 1.35, target_ar)
}

fn layout_single_stress_component(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
) -> Vec<Point> {
    let n = items.len();
    #[expect(clippy::cast_precision_loss, reason = "item count fits in f64")]
    let count_f = n.max(1) as f64;
    let avg_w = items.iter().map(|i| i.width).sum::<f64>() / count_f;
    let avg_h = items.iter().map(|i| i.height).sum::<f64>() / count_f;
    let unit_len = (avg_w + gap).max(avg_h + gap).max(120.0);

    let dist = all_pairs_shortest_paths(n, edges);
    let mut centers = seed_stress_positions(items, edges, direction, unit_len);

    let sweeps = if n > 80 { 22 } else { 40 };
    for _ in 0..sweeps {
        let mut next = centers.clone();
        for i in 0..n {
            let mut weighted_x = 0.0_f64;
            let mut weighted_y = 0.0_f64;
            let mut sum_w = 0.0_f64;
            let ci = centers.get(i).copied().unwrap_or_default();

            for j in 0..n {
                if i == j {
                    continue;
                }
                let d_hop = dist.get(i * n + j).copied().unwrap_or(1).max(1);
                #[expect(clippy::cast_precision_loss, reason = "graph distance fits in f64")]
                let ideal = (d_hop as f64) * unit_len;
                let w = 1.0 / (ideal * ideal);
                let cj = centers.get(j).copied().unwrap_or_default();
                let dx = ci.x - cj.x;
                let dy = ci.y - cj.y;
                let cur_d = dx.hypot(dy).max(1e-3);

                weighted_x += w * (cj.x + ideal * (dx / cur_d));
                weighted_y += w * (cj.y + ideal * (dy / cur_d));
                sum_w += w;
            }

            if sum_w > 0.0
                && let Some(slot) = next.get_mut(i)
            {
                *slot = Point::new(weighted_x / sum_w, weighted_y / sum_w);
            }
        }
        apply_flow_and_ar_pull(edges, direction, target_ar, unit_len, &mut next);
        centers = next;
    }

    separate_and_normalize(items, edges, &mut centers, gap)
}

fn apply_flow_and_ar_pull(
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    unit_len: f64,
    centers: &mut [Point],
) {
    for edge in edges {
        if !edge.directed || edge.src == edge.dst {
            continue;
        }
        let (Some(cs), Some(cd)) = (
            centers.get(edge.src).copied(),
            centers.get(edge.dst).copied(),
        ) else {
            continue;
        };
        let pull = 0.14;
        match direction {
            FlowDirection::Down if cd.y < cs.y + unit_len * 0.45 => {
                let delta = (cs.y + unit_len * 0.55 - cd.y) * pull;
                if let Some(p) = centers.get_mut(edge.src) {
                    p.y -= delta * 0.5;
                }
                if let Some(p) = centers.get_mut(edge.dst) {
                    p.y += delta * 0.5;
                }
            }
            FlowDirection::Up if cd.y > cs.y - unit_len * 0.45 => {
                let delta = (cd.y - (cs.y - unit_len * 0.55)) * pull;
                if let Some(p) = centers.get_mut(edge.src) {
                    p.y += delta * 0.5;
                }
                if let Some(p) = centers.get_mut(edge.dst) {
                    p.y -= delta * 0.5;
                }
            }
            FlowDirection::Right if cd.x < cs.x + unit_len * 0.45 => {
                let delta = (cs.x + unit_len * 0.55 - cd.x) * pull;
                if let Some(p) = centers.get_mut(edge.src) {
                    p.x -= delta * 0.5;
                }
                if let Some(p) = centers.get_mut(edge.dst) {
                    p.x += delta * 0.5;
                }
            }
            FlowDirection::Left if cd.x > cs.x - unit_len * 0.45 => {
                let delta = (cd.x - (cs.x - unit_len * 0.55)) * pull;
                if let Some(p) = centers.get_mut(edge.src) {
                    p.x += delta * 0.5;
                }
                if let Some(p) = centers.get_mut(edge.dst) {
                    p.x -= delta * 0.5;
                }
            }
            FlowDirection::Down
            | FlowDirection::Up
            | FlowDirection::Right
            | FlowDirection::Left => {}
        }
    }

    if let Some(ar) = target_ar.filter(|v| v.is_finite() && *v > 0.2)
        && centers.len() >= 4
    {
        let min_x = centers.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let max_x = centers
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = centers.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let max_y = centers
            .iter()
            .map(|p| p.y)
            .fold(f64::NEG_INFINITY, f64::max);
        let w = (max_x - min_x).max(1.0);
        let h = (max_y - min_y).max(1.0);
        let cur_ar = w / h;
        let ratio = (ar / cur_ar).clamp(0.85, 1.18);
        let cx = f64::midpoint(min_x, max_x);
        let cy = f64::midpoint(min_y, max_y);
        let sx = ratio.sqrt();
        let sy = 1.0 / sx;
        for pt in centers.iter_mut() {
            pt.x = cx + (pt.x - cx) * (0.85 + 0.15 * sx);
            pt.y = cy + (pt.y - cy) * (0.85 + 0.15 * sy);
        }
    }
}

fn seed_stress_positions(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    unit_len: f64,
) -> Vec<Point> {
    let n = items.len();
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "node count grid sqrt fits cleanly in usize"
    )]
    let cols = (n as f64).sqrt().ceil() as usize;
    let cols = cols.max(1);

    let mut depth = vec![0_usize; n];
    for _pass in 0..n.min(8) {
        for e in edges {
            if e.directed && e.src < n && e.dst < n {
                let d_src = depth.get(e.src).copied().unwrap_or(0);
                if let Some(d_dst) = depth.get_mut(e.dst) {
                    *d_dst = (*d_dst).max(d_src + 1);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(n);
    for (idx, _) in items.iter().enumerate() {
        let d = depth.get(idx).copied().unwrap_or(0);
        #[expect(clippy::cast_precision_loss, reason = "grid indices fit in f64")]
        let col_x = ((idx % cols) as f64) * unit_len * 0.9;
        #[expect(clippy::cast_precision_loss, reason = "grid indices fit in f64")]
        let row_y = ((d as f64) + ((idx / cols) as f64) * 0.25) * unit_len * 0.9;
        let pt = match direction {
            FlowDirection::Down => Point::new(col_x, row_y),
            FlowDirection::Up => Point::new(col_x, -row_y),
            FlowDirection::Right => Point::new(row_y, col_x),
            FlowDirection::Left => Point::new(-row_y, col_x),
        };
        out.push(pt);
    }
    out
}

fn connected_components(n: usize, edges: &[PlaceEdge]) -> Vec<Vec<usize>> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if e.src < n && e.dst < n && e.src != e.dst {
            if let Some(a) = adj.get_mut(e.src) {
                a.push(e.dst);
            }
            if let Some(b) = adj.get_mut(e.dst) {
                b.push(e.src);
            }
        }
    }
    let mut visited = vec![false; n];
    let mut comps = Vec::new();
    for start in 0..n {
        if visited.get(start).copied().unwrap_or(true) {
            continue;
        }
        let mut comp = Vec::new();
        let mut queue = VecDeque::new();
        if let Some(v) = visited.get_mut(start) {
            *v = true;
        }
        queue.push_back(start);
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            if let Some(nbrs) = adj.get(u) {
                for &v in nbrs {
                    if !visited.get(v).copied().unwrap_or(true) {
                        if let Some(flag) = visited.get_mut(v) {
                            *flag = true;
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

fn all_pairs_shortest_paths(n: usize, edges: &[PlaceEdge]) -> Vec<usize> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if e.src < n && e.dst < n && e.src != e.dst {
            if let Some(a) = adj.get_mut(e.src) {
                a.push(e.dst);
            }
            if let Some(b) = adj.get_mut(e.dst) {
                b.push(e.src);
            }
        }
    }

    let mut dist = vec![n; n * n];
    let mut queue = VecDeque::new();
    for src in 0..n {
        if let Some(d) = dist.get_mut(src * n + src) {
            *d = 0;
        }
        queue.clear();
        queue.push_back(src);
        while let Some(u) = queue.pop_front() {
            let du = dist.get(src * n + u).copied().unwrap_or(n);
            if let Some(nbrs) = adj.get(u) {
                for &v in nbrs {
                    if let Some(dv) = dist.get_mut(src * n + v)
                        && *dv > du + 1
                    {
                        *dv = du + 1;
                        queue.push_back(v);
                    }
                }
            }
        }
    }
    dist
}

fn peel_maximal_subtrees(n: usize, edges: &[PlaceEdge]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if e.src < n && e.dst < n && e.src != e.dst {
            if let Some(a) = adj.get_mut(e.src)
                && !a.contains(&e.dst)
            {
                a.push(e.dst);
            }
            if let Some(b) = adj.get_mut(e.dst)
                && !b.contains(&e.src)
            {
                b.push(e.src);
            }
        }
    }

    let mut active = vec![true; n];
    let mut deg: Vec<usize> = adj.iter().map(Vec::len).collect();
    let mut queue = VecDeque::new();
    for (idx, &d) in deg.iter().enumerate() {
        if d == 1 {
            queue.push_back(idx);
        }
    }

    let mut peel_children: Vec<Vec<usize>> = vec![Vec::new(); n];
    while let Some(leaf) = queue.pop_front() {
        if !active.get(leaf).copied().unwrap_or(false) || deg.get(leaf).copied().unwrap_or(0) != 1 {
            continue;
        }
        let parent = adj.get(leaf).and_then(|nbrs| {
            nbrs.iter()
                .find(|&&u| active.get(u).copied().unwrap_or(false))
                .copied()
        });
        let Some(parent) = parent else {
            continue;
        };
        if let Some(a) = active.get_mut(leaf) {
            *a = false;
        }
        if let Some(pc) = peel_children.get_mut(parent) {
            pc.push(leaf);
        }
        if let Some(pd) = deg.get_mut(parent) {
            *pd = pd.saturating_sub(1);
            if *pd == 1 {
                queue.push_back(parent);
            }
        }
    }

    let core: Vec<usize> = (0..n)
        .filter(|&i| active.get(i).copied().unwrap_or(false))
        .collect();
    (core, peel_children)
}

fn mean_core_center(core: &[usize], centers: &[Point]) -> Point {
    if core.is_empty() {
        return Point::new(0.0, 0.0);
    }
    let mut sx = 0.0_f64;
    let mut sy = 0.0_f64;
    for &c in core {
        if let Some(pt) = centers.get(c) {
            sx += pt.x;
            sy += pt.y;
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "core size fits in f64")]
    let denom = core.len() as f64;
    Point::new(sx / denom, sy / denom)
}

#[expect(
    clippy::too_many_arguments,
    reason = "cardinal subtree attachment inspects core layout, bounds, and target AR"
)]
fn attach_peeled_subtrees(
    items: &[PlaceItem],
    core_nodes: &[usize],
    peel_children: &[Vec<usize>],
    core_center: Point,
    target_ar: f64,
    gap: f64,
    placed_boxes: &mut Vec<Rect>,
    centers: &mut [Point],
) {
    for &anchor in core_nodes {
        if peel_children.get(anchor).is_none_or(Vec::is_empty) {
            continue;
        }

        // Collect all nodes belonging to the subtree rooted at `anchor`.
        let mut sub_origs = Vec::new();
        let mut q = VecDeque::new();
        sub_origs.push(anchor);
        q.push_back(anchor);
        while let Some(u) = q.pop_front() {
            if let Some(ch) = peel_children.get(u) {
                for &c in ch {
                    sub_origs.push(c);
                    q.push_back(c);
                }
            }
        }
        if sub_origs.len() <= 1 {
            continue;
        }

        let mut local_map: Vec<Option<usize>> = vec![None; items.len()];
        let mut sub_items = Vec::with_capacity(sub_origs.len());
        for (li, &oi) in sub_origs.iter().enumerate() {
            if let Some(slot) = local_map.get_mut(oi) {
                *slot = Some(li);
            }
            if let Some(it) = items.get(oi) {
                sub_items.push(it.clone());
            }
        }
        let mut sub_children = vec![Vec::new(); sub_origs.len()];
        for (li, &oi) in sub_origs.iter().enumerate() {
            if let Some(ch) = peel_children.get(oi) {
                for &c_orig in ch {
                    if let Some(ci) = local_map.get(c_orig).copied().flatten()
                        && let Some(row) = sub_children.get_mut(li)
                    {
                        row.push(ci);
                    }
                }
            }
        }

        let anchor_center = centers.get(anchor).copied().unwrap_or_default();
        let mut cur_bounds = bounding_rect(placed_boxes);

        let dirs = [
            FlowDirection::Down,
            FlowDirection::Up,
            FlowDirection::Right,
            FlowDirection::Left,
        ];
        let mut best_positions: Option<Vec<(usize, Point, Rect)>> = None;
        let mut best_cost = f64::INFINITY;

        for dir in dirs {
            let (sub_origins, _, _) = crate::layout::tree::layout_rooted_subtree(
                &sub_items,
                &sub_children,
                0,
                dir,
                gap * 0.9,
                gap * 1.15,
            );
            let (Some(root_orig), Some(root_item)) = (sub_origins.first(), sub_items.first())
            else {
                continue;
            };
            let root_c = Point::new(
                root_orig.x + root_item.width * 0.5,
                root_orig.y + root_item.height * 0.5,
            );
            let dx = anchor_center.x - root_c.x;
            let dy = anchor_center.y - root_c.y;

            let mut moved_rects: Vec<(usize, Point, Rect)> =
                Vec::with_capacity(sub_origs.len().saturating_sub(1));
            let mut next_bounds = cur_bounds;
            let mut overlap_area = 0.0_f64;

            for li in 1..sub_origs.len() {
                let (Some(&orig_idx), Some(&pt), Some(it)) =
                    (sub_origs.get(li), sub_origins.get(li), sub_items.get(li))
                else {
                    continue;
                };
                let gx = pt.x + dx;
                let gy = pt.y + dy;
                let rect = Rect::new(gx, gy, it.width, it.height);
                next_bounds = union_rect(next_bounds, rect);
                for pb in placed_boxes.iter() {
                    let ox = (rect.right().min(pb.right()) - rect.x.max(pb.x)).max(0.0);
                    let oy = (rect.bottom().min(pb.bottom()) - rect.y.max(pb.y)).max(0.0);
                    overlap_area += ox * oy;
                }
                moved_rects.push((
                    orig_idx,
                    Point::new(gx + it.width * 0.5, gy + it.height * 0.5),
                    rect,
                ));
            }

            let out_bias = exterior_preference_cost(anchor_center, core_center, dir);
            let new_ar = (next_bounds.width / next_bounds.height.max(1.0)).clamp(0.1, 10.0);
            let ar_err = (new_ar / target_ar.clamp(0.2, 5.0)).ln().abs();
            let cost = overlap_area * 10.0 + ar_err * 800.0 + out_bias;

            if cost < best_cost {
                best_cost = cost;
                best_positions = Some(moved_rects);
            }
        }

        if let Some(chosen) = best_positions {
            for (orig_idx, c_pt, rect) in chosen {
                if let Some(slot) = centers.get_mut(orig_idx) {
                    *slot = c_pt;
                }
                cur_bounds = union_rect(cur_bounds, rect);
                placed_boxes.push(rect);
            }
        }
    }
}

fn exterior_preference_cost(anchor: Point, core_center: Point, dir: FlowDirection) -> f64 {
    let dx = anchor.x - core_center.x;
    let dy = anchor.y - core_center.y;
    match dir {
        FlowDirection::Down => {
            if dy >= 0.0 {
                0.0
            } else {
                120.0
            }
        }
        FlowDirection::Up => {
            if dy <= 0.0 {
                0.0
            } else {
                120.0
            }
        }
        FlowDirection::Right => {
            if dx >= 0.0 {
                0.0
            } else {
                120.0
            }
        }
        FlowDirection::Left => {
            if dx <= 0.0 {
                0.0
            } else {
                120.0
            }
        }
    }
}

fn bounding_rect(rects: &[Rect]) -> Rect {
    let Some(&first) = rects.first() else {
        return Rect::default();
    };
    rects
        .iter()
        .skip(1)
        .fold(first, |acc, &r| union_rect(acc, r))
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = a.right().max(b.right());
    let max_y = a.bottom().max(b.bottom());
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

/// 1D VPSC overlap projection on X then Y, Adaptive Constrained Alignment (ACA),
/// and final safety normalization starting at `(0.0, 0.0)`.
#[must_use]
fn separate_and_normalize(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    centers: &mut [Point],
    gap: f64,
) -> Vec<Point> {
    vpsc_separate_axis(items, centers, gap, true);
    vpsc_separate_axis(items, centers, gap, false);
    ensure_strict_2d_non_overlap(items, centers, gap);
    apply_aca_orthogonal_snapping(items, edges, centers);
    snap_near_tracks_safely(items, centers, 14.0);

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut origins = Vec::with_capacity(items.len());
    for (it, &c) in items.iter().zip(centers.iter()) {
        let ox = c.x - it.width * 0.5;
        let oy = c.y - it.height * 0.5;
        min_x = min_x.min(ox);
        min_y = min_y.min(oy);
        origins.push(Point::new(ox, oy));
    }
    if min_x.is_finite() && min_y.is_finite() {
        for p in &mut origins {
            p.x -= min_x;
            p.y -= min_y;
        }
    }
    origins
}

fn vpsc_separate_axis(items: &[PlaceItem], centers: &mut [Point], gap: f64, horizontal: bool) {
    #[derive(Clone)]
    struct Block {
        anchor: f64,
        members: Vec<(usize, f64)>,
        desired_sum: f64,
        offset_sum: f64,
    }
    impl Block {
        fn pos_of(&self, local_offset: f64) -> f64 {
            self.anchor + local_offset
        }
    }

    let n = items.len();
    if n < 2 {
        return;
    }

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        let va = centers
            .get(a)
            .map_or(0.0, |p| if horizontal { p.x } else { p.y });
        let vb = centers
            .get(b)
            .map_or(0.0, |p| if horizontal { p.x } else { p.y });
        va.total_cmp(&vb)
    });

    let desired: Vec<f64> = centers
        .iter()
        .map(|p| if horizontal { p.x } else { p.y })
        .collect();
    let perp: Vec<f64> = centers
        .iter()
        .map(|p| if horizontal { p.y } else { p.x })
        .collect();
    let p_size = |i: usize| -> f64 {
        items
            .get(i)
            .map_or(80.0, |it| if horizontal { it.width } else { it.height })
    };
    let q_size = |i: usize| -> f64 {
        items
            .get(i)
            .map_or(44.0, |it| if horizontal { it.height } else { it.width })
    };

    let mut blocks: Vec<Block> = Vec::with_capacity(n);
    let mut block_of: Vec<usize> = vec![0; n];

    for &v in &order {
        let dv = desired.get(v).copied().unwrap_or(0.0);
        let b_idx = blocks.len();
        blocks.push(Block {
            anchor: dv,
            members: vec![(v, 0.0)],
            desired_sum: dv,
            offset_sum: 0.0,
        });
        if let Some(slot) = block_of.get_mut(v) {
            *slot = b_idx;
        }

        // Check earlier items overlapping perpendicularly and merge if violated.
        for _merge_pass in 0..8 {
            let cur_b_idx = block_of.get(v).copied().unwrap_or(b_idx);
            let cur_anchor = blocks.get(cur_b_idx).map_or(dv, |b| b.anchor);
            let v_off = blocks
                .get(cur_b_idx)
                .and_then(|b| b.members.iter().find(|&&(id, _)| id == v))
                .map_or(0.0, |&(_, off)| off);
            let v_pos = cur_anchor + v_off;

            let mut best_pred_block: Option<(usize, f64)> = None;
            let mut best_req_delta = 0.0_f64;

            for &u in &order {
                if u == v {
                    break;
                }
                let ub = block_of.get(u).copied().unwrap_or(0);
                if ub == cur_b_idx {
                    continue;
                }
                let perp_dist = (perp.get(u).copied().unwrap_or(0.0)
                    - perp.get(v).copied().unwrap_or(0.0))
                .abs();
                let perp_req = f64::midpoint(q_size(u), q_size(v)) + gap * 0.55;
                if perp_dist >= perp_req {
                    continue;
                }
                let (Some(u_block), Some(u_off)) = (
                    blocks.get(ub),
                    blocks
                        .get(ub)
                        .and_then(|b| b.members.iter().find(|&&(id, _)| id == u))
                        .map(|&(_, off)| off),
                ) else {
                    continue;
                };
                let u_pos = u_block.pos_of(u_off);
                let req_sep = f64::midpoint(p_size(u), p_size(v)) + gap;
                let violation = (u_pos + req_sep) - v_pos;
                if violation > 0.5 && violation > best_req_delta {
                    best_req_delta = violation;
                    best_pred_block = Some((ub, (u_off + req_sep) - v_off));
                }
            }

            let Some((pred_b_idx, shift_offset)) = best_pred_block else {
                break;
            };
            if let Some(cur_block) = blocks.get(cur_b_idx).cloned()
                && let Some(pred_b) = blocks.get_mut(pred_b_idx)
            {
                for &(id, off) in &cur_block.members {
                    let new_off = off + shift_offset;
                    pred_b.members.push((id, new_off));
                    pred_b.offset_sum += new_off;
                    if let Some(slot) = block_of.get_mut(id) {
                        *slot = pred_b_idx;
                    }
                }
                pred_b.desired_sum += cur_block.desired_sum;
                #[expect(clippy::cast_precision_loss, reason = "block count fits in f64")]
                let m_len = pred_b.members.len() as f64;
                pred_b.anchor = (pred_b.desired_sum - pred_b.offset_sum) / m_len;
            }
        }
    }

    for (i, c) in centers.iter_mut().enumerate() {
        let b_idx = block_of.get(i).copied().unwrap_or(0);
        if let Some(b) = blocks.get(b_idx)
            && let Some(&(_, off)) = b.members.iter().find(|&&(id, _)| id == i)
        {
            let pos = b.pos_of(off);
            if horizontal {
                c.x = pos;
            } else {
                c.y = pos;
            }
        }
    }
}

fn ensure_strict_2d_non_overlap(items: &[PlaceItem], centers: &mut [Point], gap: f64) {
    let n = items.len();
    for _pass in 0..14 {
        let mut moved = false;
        for i in 0..n {
            for j in (i + 1)..n {
                let (Some(it_i), Some(it_j)) = (items.get(i), items.get(j)) else {
                    continue;
                };
                let (Some(ci), Some(cj)) = (centers.get(i).copied(), centers.get(j).copied())
                else {
                    continue;
                };
                let req_x = f64::midpoint(it_i.width, it_j.width) + gap;
                let req_y = f64::midpoint(it_i.height, it_j.height) + gap;
                let dx = cj.x - ci.x;
                let dy = cj.y - ci.y;
                let ox = req_x - dx.abs();
                let oy = req_y - dy.abs();
                if ox > 0.5 && oy > 0.5 {
                    moved = true;
                    if ox <= oy {
                        let sign = if dx >= 0.0 { 1.0 } else { -1.0 };
                        let push = ox * 0.52;
                        if let Some(p) = centers.get_mut(i) {
                            p.x -= sign * push;
                        }
                        if let Some(p) = centers.get_mut(j) {
                            p.x += sign * push;
                        }
                    } else {
                        let sign = if dy >= 0.0 { 1.0 } else { -1.0 };
                        let push = oy * 0.52;
                        if let Some(p) = centers.get_mut(i) {
                            p.y -= sign * push;
                        }
                        if let Some(p) = centers.get_mut(j) {
                            p.y += sign * push;
                        }
                    }
                }
            }
        }
        if !moved {
            break;
        }
    }
}

/// Adaptive Constrained Alignment (ACA): align near-collinear connected edge endpoints
/// onto shared X or Y tracks cleanly when overlap-free and crossing-neutral.
fn apply_aca_orthogonal_snapping(items: &[PlaceItem], edges: &[PlaceEdge], centers: &mut [Point]) {
    let mut deg = vec![0_usize; items.len()];
    for e in edges {
        if let Some(d) = deg.get_mut(e.src) {
            *d += 1;
        }
        if let Some(d) = deg.get_mut(e.dst) {
            *d += 1;
        }
    }

    let mut ranked: Vec<(f64, usize, usize, bool)> = Vec::new();
    for e in edges {
        if e.src == e.dst || e.src >= items.len() || e.dst >= items.len() {
            continue;
        }
        let (Some(cs), Some(cd)) = (centers.get(e.src), centers.get(e.dst)) else {
            continue;
        };
        let dx = (cs.x - cd.x).abs();
        let dy = (cs.y - cd.y).abs();
        let major = dx.max(dy).max(1.0);
        let minor = dx.min(dy);
        let ratio = minor / major;
        if ratio <= 0.30 && minor > 1.0 && minor <= 38.0 {
            ranked.push((ratio, e.src, e.dst, dx <= dy));
        }
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (_, u, v, align_x) in ranked {
        let (Some(cu), Some(cv)) = (centers.get(u).copied(), centers.get(v).copied()) else {
            continue;
        };
        let du = deg.get(u).copied().unwrap_or(0);
        let dv = deg.get(v).copied().unwrap_or(0);
        let (move_idx, anchor_idx) = if dv <= du { (v, u) } else { (u, v) };
        let Some(anchor_pt) = centers.get(anchor_idx).copied() else {
            continue;
        };
        let old_pt = if move_idx == u { cu } else { cv };
        let mut trial_pt = old_pt;
        if align_x {
            trial_pt.x = anchor_pt.x;
        } else {
            trial_pt.y = anchor_pt.y;
        }
        if let Some(slot) = centers.get_mut(move_idx) {
            *slot = trial_pt;
        }
        if overlaps_with_any(move_idx, items, centers)
            && let Some(slot) = centers.get_mut(move_idx)
        {
            *slot = old_pt;
        }
    }
}

fn snap_near_tracks_safely(items: &[PlaceItem], centers: &mut [Point], threshold: f64) {
    let n = items.len();
    for axis_x in [true, false] {
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| {
            let va = centers
                .get(a)
                .map_or(0.0, |p| if axis_x { p.x } else { p.y });
            let vb = centers
                .get(b)
                .map_or(0.0, |p| if axis_x { p.x } else { p.y });
            va.total_cmp(&vb)
        });

        let mut i = 0_usize;
        while i < order.len() {
            let anchor_idx = order.get(i).copied().unwrap_or(0);
            let anchor_val = centers
                .get(anchor_idx)
                .map_or(0.0, |p| if axis_x { p.x } else { p.y });
            let mut j = i + 1;
            while j < order.len() {
                let candidate_idx = order.get(j).copied().unwrap_or(0);
                let val = centers
                    .get(candidate_idx)
                    .map_or(0.0, |p| if axis_x { p.x } else { p.y });
                if (val - anchor_val).abs() <= threshold {
                    let old_pt = centers.get(candidate_idx).copied().unwrap_or_default();
                    if let Some(p) = centers.get_mut(candidate_idx) {
                        if axis_x {
                            p.x = anchor_val;
                        } else {
                            p.y = anchor_val;
                        }
                    }
                    if overlaps_with_any(candidate_idx, items, centers)
                        && let Some(p) = centers.get_mut(candidate_idx)
                    {
                        *p = old_pt;
                    }
                    j += 1;
                } else {
                    break;
                }
            }
            i = j;
        }
    }
}

fn overlaps_with_any(target: usize, items: &[PlaceItem], centers: &[Point]) -> bool {
    let (Some(ti), Some(tc)) = (items.get(target), centers.get(target)) else {
        return false;
    };
    let tr = Rect::new(
        tc.x - ti.width * 0.5,
        tc.y - ti.height * 0.5,
        ti.width,
        ti.height,
    );
    for (idx, (it, c)) in items.iter().zip(centers.iter()).enumerate() {
        if idx == target {
            continue;
        }
        let other = Rect::new(
            c.x - it.width * 0.5,
            c.y - it.height * 0.5,
            it.width,
            it.height,
        );
        if tr.overlaps_with_margin(other, 4.0) {
            return true;
        }
    }
    false
}
