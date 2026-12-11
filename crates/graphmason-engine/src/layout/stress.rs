//! Constrained Stress / 1D VPSC overlap projection, ACA orthogonal snapping,
//! and full HOLA/ARCOL subtree peeling + cardinal reattachment.

use std::collections::VecDeque;

use crate::ir::{FlowDirection, Point, Rect};
use crate::layout::layered::{PlaceEdge, PlaceItem};

/// Stress-majorization layout with component shelf-packing, flow backbone, ACA, and 1D VPSC.
#[must_use]
pub fn layout_constrained_stress(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
) -> Vec<Point> {
    layout_stress_with_mode(items, edges, direction, target_ar, gap, true)
}

fn layout_stress_with_mode(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
    use_feedback_pstress: bool,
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
            |sub_items, sub_edges, dir, ar, g| {
                layout_single_stress_component(
                    sub_items,
                    sub_edges,
                    dir,
                    ar,
                    g,
                    use_feedback_pstress,
                )
            },
        );
    }

    layout_single_stress_component(
        items,
        edges,
        direction,
        target_ar,
        gap,
        use_feedback_pstress,
    )
}

const fn is_real_item(item: &PlaceItem) -> bool {
    item.width > 2.0 && item.height > 2.0
}

/// HOLA/ARCOL tree-peeling + AR stress core + cardinal subtree reattachment + VPSC/ACA.
#[must_use]
pub fn layout_hola_arcol(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n <= 3 || edges.is_empty() {
        return layout_stress_with_mode(items, edges, direction, target_ar, gap, false);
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
        return layout_stress_with_mode(items, edges, direction, target_ar, gap, false);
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
    let core_orig_pairs: Vec<(usize, usize)> = core_edges
        .iter()
        .filter_map(|e| Some((*core_nodes.get(e.src)?, *core_nodes.get(e.dst)?)))
        .collect();

    let core_origins = layout_stress_with_mode(
        &core_items,
        &core_edges,
        direction,
        target_ar,
        gap * 1.25,
        false,
    );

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
        &core_orig_pairs,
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

fn find_feedback_edges(n: usize, edges: &[PlaceEdge]) -> Vec<bool> {
    let mut feedback = vec![false; edges.len()];
    let mut in_deg = vec![0_usize; n];
    let mut out_adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (idx, e) in edges.iter().enumerate() {
        if e.directed && e.src < n && e.dst < n && e.src != e.dst {
            if let Some(d) = in_deg.get_mut(e.dst) {
                *d += 1;
            }
            if let Some(adj) = out_adj.get_mut(e.src) {
                adj.push((e.dst, idx));
            }
        }
    }
    for adj in &mut out_adj {
        adj.sort_unstable();
    }

    let mut seeds: Vec<usize> = (0..n).collect();
    seeds.sort_by(|&a, &b| {
        let a_zero = in_deg.get(a).copied().unwrap_or(0) == 0;
        let b_zero = in_deg.get(b).copied().unwrap_or(0) == 0;
        #[expect(
            clippy::cast_possible_wrap,
            reason = "node degrees fit cleanly in isize"
        )]
        let net_a = (out_adj.get(a).map_or(0, Vec::len) as isize)
            - (in_deg.get(a).copied().unwrap_or(0) as isize);
        #[expect(
            clippy::cast_possible_wrap,
            reason = "node degrees fit cleanly in isize"
        )]
        let net_b = (out_adj.get(b).map_or(0, Vec::len) as isize)
            - (in_deg.get(b).copied().unwrap_or(0) as isize);
        b_zero
            .cmp(&a_zero)
            .then_with(|| net_b.cmp(&net_a))
            .then_with(|| a.cmp(&b))
    });

    // Iterative DFS marks any edge targeting an active ancestor as a feedback edge.
    let mut state = vec![0_u8; n];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for seed in seeds {
        if state.get(seed).copied().unwrap_or(2) != 0 {
            continue;
        }
        if let Some(slot) = state.get_mut(seed) {
            *slot = 1;
        }
        stack.push((seed, 0));
        while let Some((u, pos)) = stack.pop() {
            let next = out_adj.get(u).and_then(|adj| adj.get(pos).copied());
            let Some((v, edge_idx)) = next else {
                if let Some(slot) = state.get_mut(u) {
                    *slot = 2;
                }
                continue;
            };
            stack.push((u, pos + 1));
            match state.get(v).copied().unwrap_or(2) {
                0 => {
                    if let Some(slot) = state.get_mut(v) {
                        *slot = 1;
                    }
                    stack.push((v, 0));
                }
                1 => {
                    if let Some(fb) = feedback.get_mut(edge_idx) {
                        *fb = true;
                    }
                }
                _ => {}
            }
        }
    }
    feedback
}

#[expect(
    clippy::too_many_arguments,
    reason = "stress majorization pass takes item metrics, topology, and tuning parameters"
)]
fn run_stress_sweeps(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    dist: &[usize],
    feedback: &[bool],
    direction: FlowDirection,
    target_ar: Option<f64>,
    unit_len: f64,
    gap: f64,
    size_aware_ideal: bool,
    soft_project: bool,
    sweeps: usize,
    centers: &mut Vec<Point>,
) {
    let n = items.len();
    for sweep in 0..sweeps {
        let mut next = centers.clone();
        for i in 0..n {
            let mut weighted_x = 0.0_f64;
            let mut weighted_y = 0.0_f64;
            let mut sum_w = 0.0_f64;
            let ci = centers.get(i).copied().unwrap_or_default();
            let it_i = items.get(i);

            for j in 0..n {
                if i == j {
                    continue;
                }
                let d_hop = dist.get(i * n + j).copied().unwrap_or(1).max(1);
                #[expect(clippy::cast_precision_loss, reason = "graph distance fits in f64")]
                let d_f = d_hop as f64;
                let ideal = if size_aware_ideal {
                    let edge_ideal = match (it_i, items.get(j)) {
                        (Some(a), Some(b)) => (f64::midpoint(a.width, b.width)
                            .max(f64::midpoint(a.height, b.height))
                            + gap)
                            .clamp(unit_len * 0.65, unit_len * 1.45),
                        _ => unit_len,
                    };
                    (d_f - 1.0) * unit_len + edge_ideal
                } else {
                    d_f * unit_len
                };
                let w = 1.0 / (d_f * d_f);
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
        apply_flow_and_ar_pull(edges, feedback, direction, target_ar, unit_len, &mut next);
        if soft_project && sweep + 2 >= sweeps {
            push_overlaps_soft(items, &mut next, gap * 0.15, 1);
        }
        *centers = next;
    }
}

fn layout_single_stress_component(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    target_ar: Option<f64>,
    gap: f64,
    use_feedback_pstress: bool,
) -> Vec<Point> {
    let n = items.len();
    #[expect(clippy::cast_precision_loss, reason = "item count fits in f64")]
    let count_f = n.max(1) as f64;
    let avg_w = items.iter().map(|i| i.width).sum::<f64>() / count_f;
    let avg_h = items.iter().map(|i| i.height).sum::<f64>() / count_f;
    let avg_dim = avg_w.max(avg_h).max(1.0);
    let max_box_dim = items
        .iter()
        .map(|i| i.width.max(i.height))
        .fold(0.0_f64, f64::max);
    let unit_len = (avg_w + gap).max(avg_h + gap).max(120.0);

    let dist = all_pairs_shortest_paths(n, edges);
    let (feedback, mut centers, sweeps, size_aware_ideal, soft_project) = if use_feedback_pstress {
        let fb = find_feedback_edges(n, edges);
        let init = seed_feedback_bfs(items, edges, &fb, direction, target_ar, unit_len);
        let sw = if n > 80 { 22 } else { 38 };
        (fb, init, sw, max_box_dim > 2.8 * avg_dim, true)
    } else {
        let fb = vec![false; edges.len()];
        let init = seed_grid_classic(items, edges, direction, unit_len);
        let sw = if n > 80 { 22 } else { 40 };
        (fb, init, sw, false, false)
    };

    run_stress_sweeps(
        items,
        edges,
        &dist,
        &feedback,
        direction,
        target_ar,
        unit_len,
        gap,
        size_aware_ideal,
        soft_project,
        sweeps,
        &mut centers,
    );

    separate_and_normalize(items, edges, &mut centers, gap)
}

fn apply_flow_and_ar_pull(
    edges: &[PlaceEdge],
    feedback: &[bool],
    direction: FlowDirection,
    target_ar: Option<f64>,
    unit_len: f64,
    centers: &mut [Point],
) {
    for (idx, edge) in edges.iter().enumerate() {
        if !edge.directed || edge.src == edge.dst || feedback.get(idx).copied().unwrap_or(false) {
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

fn bfs_discovery_ranks(n: usize, edges: &[PlaceEdge]) -> Vec<usize> {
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
    let mut ranks = vec![usize::MAX; n];
    let mut next_rank = 0_usize;
    let mut q = VecDeque::new();
    for start in 0..n {
        if ranks.get(start).copied().unwrap_or(0) != usize::MAX {
            continue;
        }
        if let Some(r) = ranks.get_mut(start) {
            *r = next_rank;
            next_rank += 1;
        }
        q.push_back(start);
        while let Some(u) = q.pop_front() {
            if let Some(nbrs) = adj.get(u) {
                for &v in nbrs {
                    if ranks.get(v).copied().unwrap_or(0) == usize::MAX {
                        if let Some(r) = ranks.get_mut(v) {
                            *r = next_rank;
                            next_rank += 1;
                        }
                        q.push_back(v);
                    }
                }
            }
        }
    }
    ranks
}

fn seed_grid_classic(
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
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;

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

fn seed_feedback_bfs(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    feedback: &[bool],
    direction: FlowDirection,
    target_ar: Option<f64>,
    unit_len: f64,
) -> Vec<Point> {
    let n = items.len();
    let mut depth = vec![0_usize; n];
    for _pass in 0..n.min(24) {
        let mut changed = false;
        for (idx, e) in edges.iter().enumerate() {
            if e.directed
                && !feedback.get(idx).copied().unwrap_or(false)
                && e.src < n
                && e.dst < n
                && e.src != e.dst
            {
                let d_src = depth.get(e.src).copied().unwrap_or(0);
                if let Some(d_dst) = depth.get_mut(e.dst)
                    && *d_dst < d_src + 1
                {
                    *d_dst = d_src + 1;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    let max_depth = depth.iter().copied().max().unwrap_or(0);
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); max_depth + 1];
    for (idx, &d) in depth.iter().enumerate() {
        if let Some(b) = buckets.get_mut(d) {
            b.push(idx);
        }
    }
    let ranks = bfs_discovery_ranks(n, edges);
    for bucket in &mut buckets {
        bucket.sort_by(|&a, &b| {
            ranks
                .get(a)
                .copied()
                .unwrap_or(a)
                .cmp(&ranks.get(b).copied().unwrap_or(b))
                .then_with(|| a.cmp(&b))
        });
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "node count grid sqrt fits cleanly in usize"
    )]
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;

    let ar_scale = target_ar.unwrap_or(1.35).clamp(0.4, 2.5);
    let along_step = unit_len * (0.9 / ar_scale.sqrt().clamp(0.75, 1.35));
    #[expect(clippy::cast_precision_loss, reason = "grid factor fits in f64")]
    let depth_f = (max_depth as f64).max(1.0);
    let mut out = vec![Point::default(); n];
    for (d, bucket) in buckets.iter().enumerate() {
        let len = bucket.len();
        let row_cols = len.min(cols);
        #[expect(clippy::cast_precision_loss, reason = "bucket indices fit in f64")]
        let half = (row_cols.saturating_sub(1) as f64) * 0.5;
        for (pos, &idx) in bucket.iter().enumerate() {
            let sub_col = pos % cols;
            let sub_row = pos / cols;
            #[expect(clippy::cast_precision_loss, reason = "pos and depth fit in f64")]
            let arc_off = ((d as f64 / depth_f) * std::f64::consts::PI).sin() * unit_len * 0.45;
            let sign = if (pos + d) % 2 == 0 { 1.0 } else { -1.0 };
            // Non-zero lateral offset prevents pure collinear cycles from trapping majorization.
            #[expect(clippy::cast_precision_loss, reason = "bucket pos fits in f64")]
            let col_x = if len <= 1 {
                sign * arc_off.max(unit_len * 0.28)
            } else {
                ((sub_col as f64) - half) * unit_len * 0.9 + arc_off * 0.12 * sign
            };
            #[expect(clippy::cast_precision_loss, reason = "depth fits in f64")]
            let row_y = ((d as f64) + (sub_row as f64) * 0.35) * along_step;
            let pt = match direction {
                FlowDirection::Down => Point::new(col_x, row_y),
                FlowDirection::Up => Point::new(col_x, -row_y),
                FlowDirection::Right => Point::new(row_y, col_x),
                FlowDirection::Left => Point::new(-row_y, col_x),
            };
            if let Some(slot) = out.get_mut(idx) {
                *slot = pt;
            }
        }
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

fn collect_subtree_origs(peel_children: &[Vec<usize>], anchor: usize) -> Vec<usize> {
    let mut sub_origs = vec![anchor];
    let mut q = VecDeque::from([anchor]);
    while let Some(u) = q.pop_front() {
        if let Some(ch) = peel_children.get(u) {
            for &c in ch {
                sub_origs.push(c);
                q.push_back(c);
            }
        }
    }
    sub_origs
}

fn orient(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn proper_segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    if a.manhattan(c) < 1e-3
        || a.manhattan(d) < 1e-3
        || b.manhattan(c) < 1e-3
        || b.manhattan(d) < 1e-3
    {
        return false;
    }
    let (o1, o2) = (orient(a, b, c), orient(a, b, d));
    let (o3, o4) = (orient(c, d, a), orient(c, d, b));
    (o1 * o2 < -1e-6) && (o3 * o4 < -1e-6)
}

#[expect(
    clippy::too_many_arguments,
    reason = "cardinal subtree attachment inspects core layout, core edges, bounds, and target AR"
)]
fn attach_peeled_subtrees(
    items: &[PlaceItem],
    core_nodes: &[usize],
    core_orig_pairs: &[(usize, usize)],
    peel_children: &[Vec<usize>],
    core_center: Point,
    target_ar: f64,
    gap: f64,
    placed_boxes: &mut Vec<Rect>,
    centers: &mut [Point],
) {
    let mut anchors: Vec<(usize, Vec<usize>)> = core_nodes
        .iter()
        .filter(|&&a| peel_children.get(a).is_some_and(|ch| !ch.is_empty()))
        .map(|&a| (a, collect_subtree_origs(peel_children, a)))
        .filter(|(_, subs)| subs.len() > 1)
        .collect();
    let core_segments: Vec<(Point, Point)> = core_orig_pairs
        .iter()
        .filter_map(|&(u, v)| {
            if items.get(u).is_some_and(is_real_item) && items.get(v).is_some_and(is_real_item) {
                Some((*centers.get(u)?, *centers.get(v)?))
            } else {
                None
            }
        })
        .collect();
    let has_real_core = !core_segments.is_empty();
    if has_real_core {
        anchors.sort_by(|(a, sa), (b, sb)| sb.len().cmp(&sa.len()).then_with(|| a.cmp(b)));
    }

    for (anchor, sub_origs) in anchors {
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
        let pad = if has_real_core { gap * 0.35 } else { 0.0 };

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
            let mut local_centers = vec![anchor_center; sub_origs.len()];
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
                let padded = rect.expand(pad);
                next_bounds = union_rect(next_bounds, rect);
                for pb in placed_boxes.iter() {
                    let probe = if pb.width > 2.0 && pb.height > 2.0 {
                        padded
                    } else {
                        rect
                    };
                    let ox = (probe.right().min(pb.right()) - probe.x.max(pb.x)).max(0.0);
                    let oy = (probe.bottom().min(pb.bottom()) - probe.y.max(pb.y)).max(0.0);
                    overlap_area += ox * oy;
                }
                let c_pt = Point::new(gx + it.width * 0.5, gy + it.height * 0.5);
                if let Some(lc) = local_centers.get_mut(li) {
                    *lc = c_pt;
                }
                moved_rects.push((orig_idx, c_pt, rect));
            }

            let mut core_crossings = 0_usize;
            for (parent_li, children) in sub_children.iter().enumerate() {
                let Some(&pa) = local_centers.get(parent_li) else {
                    continue;
                };
                for &child_li in children {
                    let Some(&pb) = local_centers.get(child_li) else {
                        continue;
                    };
                    for &(cu, cv) in &core_segments {
                        if proper_segments_cross(pa, pb, cu, cv) {
                            core_crossings += 1;
                        }
                    }
                }
            }

            let out_bias = exterior_preference_cost(anchor_center, core_center, dir);
            let new_ar = (next_bounds.width / next_bounds.height.max(1.0)).clamp(0.1, 10.0);
            let ar_err = (new_ar / target_ar.clamp(0.2, 5.0)).ln().abs();
            #[expect(clippy::cast_precision_loss, reason = "crossing count fits in f64")]
            let cross_pen = (core_crossings as f64) * 4000.0;
            let cost = overlap_area * 10.0 + cross_pen + ar_err * 800.0 + out_bias;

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
pub fn separate_and_normalize(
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
    push_overlaps_soft(items, centers, gap, 14);
}

fn push_overlaps_soft(items: &[PlaceItem], centers: &mut [Point], gap: f64, passes: usize) {
    let n = items.len();
    for _pass in 0..passes {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_items(count: usize) -> Vec<PlaceItem> {
        (0..count)
            .map(|_| PlaceItem {
                width: 80.0,
                height: 44.0,
            })
            .collect()
    }

    fn make_edges(pairs: &[(usize, usize)]) -> Vec<PlaceEdge> {
        pairs
            .iter()
            .map(|&(src, dst)| PlaceEdge {
                src,
                dst,
                directed: true,
                src_order: None,
                dst_order: None,
            })
            .collect()
    }

    #[test]
    fn feedback_aware_stress_opens_cycle_without_overlap() {
        let items = make_items(5);
        let edges = make_edges(&[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]);
        let pos = layout_constrained_stress(&items, &edges, FlowDirection::Down, Some(1.35), 40.0);
        assert_eq!(pos.len(), 5);
        let rects: Vec<Rect> = items
            .iter()
            .zip(&pos)
            .map(|(it, p)| Rect::new(p.x, p.y, it.width, it.height))
            .collect();
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(!rects[i].overlaps_with_margin(rects[j], 1.0), "{rects:?}");
            }
        }
        let max_x = rects.iter().map(|r| r.right()).fold(0.0_f64, f64::max);
        let max_y = rects.iter().map(|r| r.bottom()).fold(0.0_f64, f64::max);
        assert!(max_x > 140.0 && max_y > 120.0, "cycle collapsed: {rects:?}");
    }

    #[test]
    fn hola_attaches_large_peeled_subtrees_outside_core_without_core_crossings() {
        let items = make_items(10);
        // Core 0->1->2->3->0 with peeled subtrees rooted at 0 (4,5,6) and 2 (7,8,9).
        let edges = make_edges(&[
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (0, 4),
            (4, 5),
            (4, 6),
            (2, 7),
            (7, 8),
            (7, 9),
        ]);
        let pos = layout_hola_arcol(&items, &edges, FlowDirection::Down, Some(1.35), 40.0);
        assert_eq!(pos.len(), 10);
        let rects: Vec<Rect> = items
            .iter()
            .zip(&pos)
            .map(|(it, p)| Rect::new(p.x, p.y, it.width, it.height))
            .collect();
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(!rects[i].overlaps_with_margin(rects[j], 1.0), "{rects:?}");
            }
        }
        let centers: Vec<Point> = rects.iter().map(|r| r.center()).collect();
        let core_segs = [(0, 1), (1, 2), (2, 3), (3, 0)];
        let tree_segs = [(0, 4), (4, 5), (4, 6), (2, 7), (7, 8), (7, 9)];
        let mut crossings = 0_usize;
        for (tu, tv) in tree_segs {
            for (cu, cv) in core_segs {
                if proper_segments_cross(centers[tu], centers[tv], centers[cu], centers[cv]) {
                    crossings += 1;
                }
            }
        }
        assert_eq!(crossings, 0, "subtree crossed core: {centers:?}");
    }
}
