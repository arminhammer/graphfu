//! Aspect-ratio-aware `GridPack` layout expert with directional seeding and crossing optimization.

use crate::num::Cast as _;
use crate::num::Portable;
use std::collections::VecDeque;

use crate::ir::{FlowDirection, GridSpec, Point};
use crate::layout::layered::{PlaceEdge, PlaceItem};

/// Lay out `items` onto aligned grid tracks matching optional `grid` constraints or `target_ar`.
#[must_use]
pub fn layout_grid_pack(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    grid: Option<GridSpec>,
    target_ar: Option<f64>,
    direction: FlowDirection,
    default_gap: f64,
) -> Vec<Point> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![Point::new(0.0, 0.0)];
    }

    let gap = grid.map_or(default_gap, |g| g.gap.max(12.0));
    // Without flow, edges only pull their ends together.
    let unflowed: Vec<PlaceEdge>;
    let edges = if grid.is_some_and(|g| !g.flow) {
        unflowed = edges
            .iter()
            .map(|e| PlaceEdge {
                directed: false,
                ..*e
            })
            .collect();
        &unflowed
    } else {
        edges
    };
    let (cols, rows) = choose_grid_dims(items, grid, target_ar.unwrap_or(1.35));
    let mut order = topo_flow_order(n, edges);
    center_dominant_hub(&mut order, edges, cols, rows, direction);
    optimize_cell_assignment(items, edges, cols, rows, direction, &mut order);

    place_onto_tracks(items, &order, cols, rows, gap)
}

fn choose_grid_dims(items: &[PlaceItem], grid: Option<GridSpec>, target_ar: f64) -> (usize, usize) {
    let n = items.len();
    if let Some(spec) = grid {
        if let Some(c) = spec.columns.filter(|&v| v > 0) {
            let cols = c.min(n);
            let rows = n.div_ceil(cols);
            return (cols, rows);
        }
        if let Some(r) = spec.rows.filter(|&v| v > 0) {
            let rows = r.min(n);
            let cols = n.div_ceil(rows);
            return (cols, rows);
        }
    }

    let avg_w = items.iter().map(|i| i.width).sum::<f64>() / (items.len().max(1).to_f64());
    let avg_h = items.iter().map(|i| i.height).sum::<f64>() / (items.len().max(1).to_f64());

    let mut best_cols = 1_usize;
    let mut best_cost = f64::INFINITY;
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let est_w = cols.to_f64() * (avg_w + 28.0);
        let est_h = rows.to_f64() * (avg_h + 28.0);
        let ar = est_w / est_h.max(1.0);
        let ar_err = (ar / target_ar.max(0.2)).det_ln().abs();
        let empty_slots = cols.saturating_mul(rows).saturating_sub(n).to_f64();
        let cost = ar_err + 0.08 * empty_slots;
        if cost < best_cost {
            best_cost = cost;
            best_cols = cols;
        }
    }
    let rows = n.div_ceil(best_cols);
    (best_cols, rows)
}

fn topo_flow_order(n: usize, edges: &[PlaceEdge]) -> Vec<usize> {
    let mut dir_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut undir_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_deg = vec![0_usize; n];
    for edge in edges {
        if edge.src >= n || edge.dst >= n || edge.src == edge.dst {
            continue;
        }
        if let Some(a) = dir_adj.get_mut(edge.src) {
            a.push(edge.dst);
        }
        if let Some(d) = in_deg.get_mut(edge.dst) {
            *d = d.saturating_add(1);
        }
        if let Some(a) = undir_adj.get_mut(edge.src) {
            a.push(edge.dst);
        }
        if let Some(b) = undir_adj.get_mut(edge.dst) {
            b.push(edge.src);
        }
    }

    let mut visited = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut queue = VecDeque::new();

    // Seed source vertices (in_deg == 0) ordered by highest out-degree first.
    let mut starts: Vec<usize> = (0..n).collect();
    starts.sort_by(|&a, &b| {
        let ia = in_deg.get(a).copied().unwrap_or(0);
        let ib = in_deg.get(b).copied().unwrap_or(0);
        ia.cmp(&ib)
            .then_with(|| {
                undir_adj
                    .get(b)
                    .map_or(0, Vec::len)
                    .cmp(&undir_adj.get(a).map_or(0, Vec::len))
            })
            .then_with(|| a.cmp(&b))
    });

    for start in starts {
        if visited.get(start).copied().unwrap_or(true) {
            continue;
        }
        if let Some(v) = visited.get_mut(start) {
            *v = true;
        }
        queue.push_back(start);
        while let Some(u) = queue.pop_front() {
            order.push(u);
            if let Some(nbrs) = dir_adj.get(u) {
                for &nxt in nbrs {
                    if !visited.get(nxt).copied().unwrap_or(true) {
                        if let Some(v) = visited.get_mut(nxt) {
                            *v = true;
                        }
                        queue.push_back(nxt);
                    }
                }
            }
            if let Some(nbrs) = undir_adj.get(u) {
                for &nxt in nbrs {
                    if !visited.get(nxt).copied().unwrap_or(true) {
                        if let Some(v) = visited.get_mut(nxt) {
                            *v = true;
                        }
                        queue.push_back(nxt);
                    }
                }
            }
        }
    }
    order
}

fn center_dominant_hub(
    order: &mut [usize],
    edges: &[PlaceEdge],
    cols: usize,
    rows: usize,
    direction: FlowDirection,
) {
    let n = order.len();
    if n < 6 || cols < 2 || rows < 2 {
        return;
    }
    let mut deg = vec![0_usize; n];
    let mut dir_deg = vec![0_usize; n];
    for e in edges {
        if e.src >= n || e.dst >= n || e.src == e.dst {
            continue;
        }
        if let Some(d) = deg.get_mut(e.src) {
            *d = d.saturating_add(1);
        }
        if let Some(d) = deg.get_mut(e.dst) {
            *d = d.saturating_add(1);
        }
        if e.directed {
            if let Some(d) = dir_deg.get_mut(e.src) {
                *d = d.saturating_add(1);
            }
            if let Some(d) = dir_deg.get_mut(e.dst) {
                *d = d.saturating_add(1);
            }
        }
    }
    let Some((hub_node, &max_deg)) = deg.iter().enumerate().max_by_key(|&(_, d)| *d) else {
        return;
    };
    if max_deg < 5 || max_deg.saturating_mul(5) < n.saturating_mul(2) {
        return;
    }
    let Some(cur_pos) = order.iter().position(|&id| id == hub_node) else {
        return;
    };
    let mostly_directed = dir_deg
        .get(hub_node)
        .copied()
        .unwrap_or(0)
        .saturating_mul(2)
        > max_deg;
    let target_cell = if mostly_directed {
        match direction {
            FlowDirection::Down => (cols / 2).min(n.saturating_sub(1)),
            FlowDirection::Up => rows
                .saturating_sub(1)
                .saturating_mul(cols)
                .saturating_add(cols / 2)
                .min(n.saturating_sub(1)),
            FlowDirection::Right => (rows / 2).saturating_mul(cols).min(n.saturating_sub(1)),
            FlowDirection::Left => (rows / 2)
                .saturating_mul(cols)
                .saturating_add(cols)
                .saturating_sub(1)
                .min(n.saturating_sub(1)),
        }
    } else {
        (rows / 2)
            .saturating_mul(cols)
            .saturating_add(cols / 2)
            .min(n.saturating_sub(1))
    };
    if cur_pos != target_cell {
        order.swap(cur_pos, target_cell);
    }
}

fn optimize_cell_assignment(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    cols: usize,
    rows: usize,
    direction: FlowDirection,
    order: &mut [usize],
) {
    let n = items.len();
    if edges.is_empty() || n <= 1 {
        return;
    }
    let _ = rows;

    let mut cell_of = vec![0_usize; n];
    for (cell_idx, &item_idx) in order.iter().enumerate() {
        if let Some(slot) = cell_of.get_mut(item_idx) {
            *slot = cell_idx;
        }
    }

    let mut adj_edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (e_idx, edge) in edges.iter().enumerate() {
        if edge.src < n && edge.dst < n && edge.src != edge.dst {
            if let Some(l) = adj_edges.get_mut(edge.src) {
                l.push(e_idx);
            }
            if let Some(l) = adj_edges.get_mut(edge.dst) {
                l.push(e_idx);
            }
        }
    }

    if n <= 28 {
        let include_cross = edges.len() <= 72;
        let mut current_cost =
            total_assignment_cost(&cell_of, edges, cols, direction, include_cross);
        for _pass in 0..3 {
            let mut changed = false;
            for i in 0..n {
                for j in i.saturating_add(1)..n {
                    let (Some(&a), Some(&b)) = (order.get(i), order.get(j)) else {
                        continue;
                    };
                    if let (Some(ca), Some(cb)) = (cell_of.get(a).copied(), cell_of.get(b).copied())
                    {
                        if let Some(s) = cell_of.get_mut(a) {
                            *s = cb;
                        }
                        if let Some(s) = cell_of.get_mut(b) {
                            *s = ca;
                        }
                        let trial =
                            total_assignment_cost(&cell_of, edges, cols, direction, include_cross);
                        if trial + 1e-6 < current_cost {
                            order.swap(i, j);
                            current_cost = trial;
                            changed = true;
                        } else {
                            if let Some(s) = cell_of.get_mut(a) {
                                *s = ca;
                            }
                            if let Some(s) = cell_of.get_mut(b) {
                                *s = cb;
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        return;
    }

    // Large graphs (`n > 28`): bounded local swaps over top-24 highest-edge-cost nodes (`< 3 ms`).
    let mut ranked_slots: Vec<(f64, usize)> = (0..order.len())
        .filter_map(|pos| {
            let &node = order.get(pos)?;
            let cost = local_node_edge_cost(node, &cell_of, edges, &adj_edges, cols, direction);
            Some((cost, pos))
        })
        .collect();
    ranked_slots.sort_by(|a, b| b.0.total_cmp(&a.0));

    for (_, i) in ranked_slots.into_iter().take(24) {
        let Some(&a) = order.get(i) else {
            continue;
        };
        let ca = cell_of.get(a).copied().unwrap_or(0);
        let cur_a = local_node_edge_cost(a, &cell_of, edges, &adj_edges, cols, direction);
        let mut best_j: Option<usize> = None;
        let mut best_gain = 0.25_f64;

        let step = (order.len() / 24).max(1);
        for j in (0..order.len()).step_by(step) {
            if j == i {
                continue;
            }
            let Some(&b) = order.get(j) else {
                continue;
            };
            let cb = cell_of.get(b).copied().unwrap_or(0);
            let before =
                cur_a + local_node_edge_cost(b, &cell_of, edges, &adj_edges, cols, direction);
            if let Some(s) = cell_of.get_mut(a) {
                *s = cb;
            }
            if let Some(s) = cell_of.get_mut(b) {
                *s = ca;
            }
            let after = local_node_edge_cost(a, &cell_of, edges, &adj_edges, cols, direction)
                + local_node_edge_cost(b, &cell_of, edges, &adj_edges, cols, direction);
            if let Some(s) = cell_of.get_mut(a) {
                *s = ca;
            }
            if let Some(s) = cell_of.get_mut(b) {
                *s = cb;
            }
            let gain = before - after;
            if gain > best_gain {
                best_gain = gain;
                best_j = Some(j);
            }
        }

        if let Some(j) = best_j
            && let Some(&b) = order.get(j)
            && let (Some(ca_v), Some(cb_v)) = (cell_of.get(a).copied(), cell_of.get(b).copied())
        {
            if let Some(s) = cell_of.get_mut(a) {
                *s = cb_v;
            }
            if let Some(s) = cell_of.get_mut(b) {
                *s = ca_v;
            }
            order.swap(i, j);
        }
    }
}

fn edge_grid_cost(
    edge: &PlaceEdge,
    cell_of: &[usize],
    cols: usize,
    direction: FlowDirection,
) -> f64 {
    let Some(&ca) = cell_of.get(edge.src) else {
        return 0.0;
    };
    let Some(&cb) = cell_of.get(edge.dst) else {
        return 0.0;
    };
    let ax = ca.checked_rem(cols).unwrap_or(0).to_f64();
    let ay = ca.checked_div(cols).unwrap_or(0).to_f64();
    let bx = cb.checked_rem(cols).unwrap_or(0).to_f64();
    let by = cb.checked_div(cols).unwrap_or(0).to_f64();

    let manhattan = (ax - bx).abs() + (ay - by).abs();
    let bend_pen = if (ax - bx).abs() > 0.1 && (ay - by).abs() > 0.1 {
        0.35
    } else {
        0.0
    };
    let flow_pen = if edge.directed {
        let backward = match direction {
            FlowDirection::Down => by <= ay,
            FlowDirection::Up => by >= ay,
            FlowDirection::Right => bx <= ax,
            FlowDirection::Left => bx >= ax,
        };
        if backward { 0.85 } else { 0.0 }
    } else {
        0.0
    };
    manhattan + bend_pen + flow_pen
}

fn local_node_edge_cost(
    node: usize,
    cell_of: &[usize],
    edges: &[PlaceEdge],
    adj_edges: &[Vec<usize>],
    cols: usize,
    direction: FlowDirection,
) -> f64 {
    let Some(list) = adj_edges.get(node) else {
        return 0.0;
    };
    list.iter()
        .filter_map(|&ei| edges.get(ei))
        .map(|e| edge_grid_cost(e, cell_of, cols, direction))
        .sum()
}

fn total_assignment_cost(
    cell_of: &[usize],
    edges: &[PlaceEdge],
    cols: usize,
    direction: FlowDirection,
    include_crossings: bool,
) -> f64 {
    let mut cost = 0.0_f64;
    for edge in edges {
        cost += edge_grid_cost(edge, cell_of, cols, direction);
    }
    if !include_crossings {
        return cost;
    }

    for (i, ea) in edges.iter().enumerate() {
        let (Some(&ca1), Some(&ca2)) = (cell_of.get(ea.src), cell_of.get(ea.dst)) else {
            continue;
        };
        let (a1, a2) = (
            Point::new(
                ca1.checked_rem(cols).unwrap_or(0).to_f64(),
                ca1.checked_div(cols).unwrap_or(0).to_f64(),
            ),
            Point::new(
                ca2.checked_rem(cols).unwrap_or(0).to_f64(),
                ca2.checked_div(cols).unwrap_or(0).to_f64(),
            ),
        );
        for eb in edges.iter().skip(i.saturating_add(1)) {
            let ends = [eb.src, eb.dst];
            if ends.contains(&ea.src) || ends.contains(&ea.dst) {
                continue;
            }
            let (Some(&cb1), Some(&cb2)) = (cell_of.get(eb.src), cell_of.get(eb.dst)) else {
                continue;
            };
            let (b1, b2) = (
                Point::new(
                    cb1.checked_rem(cols).unwrap_or(0).to_f64(),
                    cb1.checked_div(cols).unwrap_or(0).to_f64(),
                ),
                Point::new(
                    cb2.checked_rem(cols).unwrap_or(0).to_f64(),
                    cb2.checked_div(cols).unwrap_or(0).to_f64(),
                ),
            );
            if grid_segments_cross(a1, a2, b1, b2) {
                cost += 0.95;
            }
        }
    }
    cost
}

fn grid_segments_cross(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
    if a1.x.max(a2.x) <= b1.x.min(b2.x)
        || b1.x.max(b2.x) <= a1.x.min(a2.x)
        || a1.y.max(a2.y) <= b1.y.min(b2.y)
        || b1.y.max(b2.y) <= a1.y.min(a2.y)
    {
        return false;
    }
    let orient = |p: Point, q: Point, r: Point| -> f64 {
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
    };
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
        && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
}

fn place_onto_tracks(
    items: &[PlaceItem],
    order: &[usize],
    cols: usize,
    rows: usize,
    gap: f64,
) -> Vec<Point> {
    let mut col_w = vec![0.0_f64; cols];
    let mut row_h = vec![0.0_f64; rows];

    for (cell_idx, &item_idx) in order.iter().enumerate() {
        let Some(item) = items.get(item_idx) else {
            continue;
        };
        let c = cell_idx.checked_rem(cols).unwrap_or(0);
        let r = cell_idx.checked_div(cols).unwrap_or(0);
        if let Some(cw) = col_w.get_mut(c) {
            *cw = (*cw).max(item.width);
        }
        if let Some(rh) = row_h.get_mut(r) {
            *rh = (*rh).max(item.height);
        }
    }

    let mut col_center_x = vec![0.0_f64; cols];
    let mut x_acc = 0.0_f64;
    for c in 0..cols {
        let w = col_w.get(c).copied().unwrap_or(96.0);
        if let Some(cx) = col_center_x.get_mut(c) {
            *cx = x_acc + w * 0.5;
        }
        x_acc += w + gap;
    }

    let mut row_center_y = vec![0.0_f64; rows];
    let mut y_acc = 0.0_f64;
    for r in 0..rows {
        let h = row_h.get(r).copied().unwrap_or(44.0);
        if let Some(cy) = row_center_y.get_mut(r) {
            *cy = y_acc + h * 0.5;
        }
        y_acc += h + gap;
    }

    let mut origins = vec![Point::new(0.0, 0.0); items.len()];
    for (cell_idx, &item_idx) in order.iter().enumerate() {
        let c = cell_idx.checked_rem(cols).unwrap_or(0);
        let r = cell_idx.checked_div(cols).unwrap_or(0);
        let cx = col_center_x.get(c).copied().unwrap_or(0.0);
        let cy = row_center_y.get(r).copied().unwrap_or(0.0);
        if let (Some(item), Some(out)) = (items.get(item_idx), origins.get_mut(item_idx)) {
            *out = Point::new(cx - item.width * 0.5, cy - item.height * 0.5);
        }
    }
    origins
}
