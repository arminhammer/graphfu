//! Compound-capable Sugiyama layered layout expert with Brandes-Kopf alignment.
//!
//! Pipeline:
//! 1. Weakly connected component partitioning and AR-aware shelf packing.
//! 2. Eades-Lin-Smyth greedy feedback-arc cycle breaking plus sifting local improvement.
//! 3. Longest-path layering followed by multi-pass min-span layer tightening.
//! 4. Virtual dummy chains + dual-seed barycenter/adjacent-swap/2-opt crossing minimization.
//! 5. 4-bias Brandes-Kopf coordinate assignment with Type-1 conflict awareness.

use std::collections::{BTreeMap, VecDeque};

use crate::ir::{FlowDirection, Point};
use crate::layout::layering;

/// Lightweight local item placed by layout experts.
#[derive(Debug, Clone)]
pub struct PlaceItem {
    /// Width in pixels.
    pub width: f64,
    /// Height in pixels.
    pub height: f64,
}

/// Local edge between two indices in `&[PlaceItem]`.
#[derive(Debug, Clone, Copy)]
pub struct PlaceEdge {
    /// Source item index.
    pub src: usize,
    /// Target item index.
    pub dst: usize,
    /// Whether the edge has directional flow significance.
    pub directed: bool,
    /// Optional port ordering hint on the source side.
    pub src_order: Option<i32>,
    /// Optional port ordering hint on the target side.
    pub dst_order: Option<i32>,
}

impl PlaceEdge {
    /// Construct an edge without explicit port ordering hints.
    #[must_use]
    pub const fn new(src: usize, dst: usize, directed: bool) -> Self {
        Self {
            src,
            dst,
            directed,
            src_order: None,
            dst_order: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct LayeredEdge {
    u: usize,
    v: usize,
    u_order: Option<i32>,
    v_order: Option<i32>,
    weight: usize,
}

#[derive(Debug, Clone, Copy)]
struct SegRef {
    other: usize,
    self_order: Option<i32>,
    other_order: Option<i32>,
    weight: usize,
}

/// Lay out `items` orthogonally along `direction`, returning top-left `(x, y)` origins.
#[must_use]
pub fn layout_layered(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    node_gap: f64,
    layer_gap: f64,
    target_ar: Option<f64>,
    simplex: bool,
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
        return layout_components_shelf(
            items, edges, &comps, direction, node_gap, layer_gap, target_ar, simplex,
        );
    }

    layout_single_component(items, edges, direction, node_gap, layer_gap, simplex)
}

#[expect(
    clippy::too_many_arguments,
    reason = "component packing carries items, edges, components, direction, gaps, aspect ratio and layering mode"
)]
fn layout_components_shelf(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    comps: &[Vec<usize>],
    direction: FlowDirection,
    node_gap: f64,
    layer_gap: f64,
    target_ar: Option<f64>,
    simplex: bool,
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
            if let Some(slot) = remap.get_mut(orig_i) {
                *slot = usize::MAX;
            }
        }

        let sub_pos = layout_single_component(
            &sub_items, &sub_edges, direction, node_gap, layer_gap, simplex,
        );
        let (mut bw, mut bh) = (0.0_f64, 0.0_f64);
        for (it, pt) in sub_items.iter().zip(sub_pos.iter()) {
            bw = bw.max(pt.x + it.width);
            bh = bh.max(pt.y + it.height);
        }
        blocks.push((comp.clone(), sub_pos, bw, bh));
    }

    // Sort larger multi-node blocks first for tighter skyline & gap-tucking packing.
    blocks.sort_by(|a, b| {
        b.0.len()
            .cmp(&a.0.len())
            .then_with(|| (b.2 * b.3).total_cmp(&(a.2 * a.3)))
    });
    pack_component_blocks(&blocks, n, node_gap * 1.25, target_ar)
}

#[derive(Clone, Copy)]
struct BlockPlacement {
    b_idx: usize,
    off_x: f64,
    off_y: f64,
}

/// Pack independent component blocks `(indices, local_origins, width, height)` tightly with
/// best-fit row tucking, AR-aware strip width selection, and balanced row centering.
#[must_use]
pub(crate) fn pack_component_blocks(
    blocks: &[(Vec<usize>, Vec<Point>, f64, f64)],
    total_items: usize,
    comp_gap: f64,
    target_ar: Option<f64>,
) -> Vec<Point> {
    let mut origins = vec![Point::new(0.0, 0.0); total_items];
    if blocks.is_empty() {
        return origins;
    }

    let total_area: f64 = blocks.iter().map(|b| b.2 * b.3).sum();
    let max_single_w = blocks.iter().map(|b| b.2).fold(0.0_f64, f64::max);
    let ar_goal = target_ar.unwrap_or(1.35).clamp(0.4, 3.0);
    let ideal_w = (total_area * ar_goal).sqrt().max(max_single_w).max(220.0);

    let candidates = [
        (ideal_w * 0.85).max(max_single_w),
        ideal_w,
        (ideal_w * 1.20).max(max_single_w),
        (ideal_w * 1.50).max(max_single_w),
    ];

    let mut best_placements: Option<(f64, Vec<BlockPlacement>)> = None;

    for strip_w in candidates {
        struct PackRow {
            used_w: f64,
            height: f64,
            entries: Vec<(usize, f64, f64, f64)>,
        }

        let mut rows: Vec<PackRow> = Vec::new();
        for (b_idx, (_, _, bw, bh)) in blocks.iter().enumerate() {
            // Try best-fit open row first to tuck companion components beside shorter rows.
            let existing = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    r.used_w + comp_gap + *bw <= strip_w + 1.0 && *bh <= r.height + 28.0
                })
                .min_by(|(_, a), (_, b)| {
                    (strip_w - (a.used_w + comp_gap + *bw))
                        .total_cmp(&(strip_w - (b.used_w + comp_gap + *bw)))
                })
                .map(|(idx, _)| idx);

            if let Some(r_idx) = existing
                && let Some(row) = rows.get_mut(r_idx)
            {
                let x = row.used_w + comp_gap;
                row.entries.push((b_idx, x, *bw, *bh));
                row.used_w = x + *bw;
                row.height = row.height.max(*bh);
            } else {
                rows.push(PackRow {
                    used_w: *bw,
                    height: *bh,
                    entries: vec![(b_idx, 0.0, *bw, *bh)],
                });
            }
        }

        let max_row_w = rows
            .iter()
            .map(|r| r.used_w)
            .fold(0.0_f64, f64::max)
            .max(1.0);
        #[expect(clippy::cast_precision_loss, reason = "row count fits cleanly in f64")]
        let row_gap_total = comp_gap * (rows.len().saturating_sub(1) as f64);
        let total_h = rows.iter().map(|r| r.height).sum::<f64>() + row_gap_total;

        let mut cur_y = 0.0_f64;
        let mut placements = Vec::with_capacity(blocks.len());
        for row in &rows {
            let row_shift_x = ((max_row_w - row.used_w) * 0.5).max(0.0);
            for &(b_idx, x, _, bh) in &row.entries {
                let dy = ((row.height - bh) * 0.5).max(0.0);
                placements.push(BlockPlacement {
                    b_idx,
                    off_x: x + row_shift_x,
                    off_y: cur_y + dy,
                });
            }
            cur_y += row.height + comp_gap;
        }

        let box_area = (max_row_w * total_h).max(1.0);
        let ar = (max_row_w / total_h.max(1.0)).clamp(0.1, 10.0);
        let ar_err = (ar / ar_goal).ln().abs();
        let waste = (1.0 - (total_area / box_area)).clamp(0.0, 1.0);
        let cost = ar_err * 1.4 + waste;

        if best_placements
            .as_ref()
            .is_none_or(|(best_c, _)| cost < *best_c)
        {
            best_placements = Some((cost, placements));
        }
    }

    if let Some((_, placements)) = best_placements {
        for p in placements {
            if let Some((comp, sub_pos, _, _)) = blocks.get(p.b_idx) {
                for (&orig_i, pt) in comp.iter().zip(sub_pos.iter()) {
                    if let Some(slot) = origins.get_mut(orig_i) {
                        *slot = Point::new(p.off_x + pt.x, p.off_y + pt.y);
                    }
                }
            }
        }
    }

    origins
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

fn layout_single_component(
    items: &[PlaceItem],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    node_gap: f64,
    layer_gap: f64,
    simplex: bool,
) -> Vec<Point> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![Point::new(0.0, 0.0)];
    }

    let dag_edges = break_cycles_eades(n, edges);
    let mut layers = assign_longest_path_layers(n, &dag_edges);
    tighten_layers_min_span(n, &dag_edges, &mut layers);
    let pairs: Vec<(usize, usize)> = dag_edges.iter().map(|e| (e.u, e.v)).collect();
    if simplex {
        let optimal = layering::network_simplex_layers(n, &pairs, &layers);
        if total_span(&optimal, &pairs) <= total_span(&layers, &pairs) {
            layers = optimal;
        }
    }

    let has_real_box = items.iter().any(|it| it.width > 1.5 || it.height > 1.5);
    let is_virtual_real: Vec<bool> = (0..n)
        .map(|v| is_virtual_item(items, v, has_real_box))
        .collect();
    let horizontal_flow = matches!(direction, FlowDirection::Right | FlowDirection::Left);
    let (layer_lists, expanded_edges, total_verts, is_virtual_vert) =
        minimize_crossings_with_dummies(n, &layers, &dag_edges, &is_virtual_real);

    let mut sec_coords = brandes_kopf_coordinates(
        items,
        n,
        total_verts,
        &layer_lists,
        &expanded_edges,
        &is_virtual_vert,
        horizontal_flow,
        node_gap,
    );
    bound_secondary_spread(
        items,
        n,
        &layer_lists,
        &is_virtual_vert,
        &mut sec_coords,
        horizontal_flow,
        node_gap,
        layer_gap,
    );

    let raw_origins = assemble_origins(
        items,
        n,
        &layer_lists,
        &sec_coords,
        horizontal_flow,
        layer_gap,
    );
    orient_for_direction(items, &raw_origins, direction)
}

fn total_span(layers: &[usize], edges: &[(usize, usize)]) -> usize {
    edges
        .iter()
        .map(|&(u, v)| {
            layers
                .get(v)
                .copied()
                .unwrap_or(0)
                .saturating_sub(layers.get(u).copied().unwrap_or(0))
        })
        .sum()
}

fn break_cycles_eades(n: usize, edges: &[PlaceEdge]) -> Vec<LayeredEdge> {
    let mut in_deg = vec![0_usize; n];
    let mut out_deg = vec![0_usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];

    for edge in edges {
        if edge.src >= n || edge.dst >= n || edge.src == edge.dst {
            continue;
        }
        if let Some(a) = adj.get_mut(edge.src) {
            a.push(edge.dst);
        }
        if let Some(r) = rev.get_mut(edge.dst) {
            r.push(edge.src);
        }
        if let Some(d) = out_deg.get_mut(edge.src) {
            *d += 1;
        }
        if let Some(d) = in_deg.get_mut(edge.dst) {
            *d += 1;
        }
    }

    let mut active = vec![true; n];
    let mut left_seq = Vec::with_capacity(n);
    let mut right_seq = Vec::new();
    let mut remaining = n;

    while remaining > 0 {
        while let Some(sink) = (0..n).find(|&i| {
            active.get(i).copied().unwrap_or(false) && out_deg.get(i).copied().unwrap_or(1) == 0
        }) {
            remove_vertex(sink, &mut active, &adj, &rev, &mut in_deg, &mut out_deg);
            right_seq.push(sink);
            remaining -= 1;
        }
        while let Some(source) = (0..n).find(|&i| {
            active.get(i).copied().unwrap_or(false) && in_deg.get(i).copied().unwrap_or(1) == 0
        }) {
            remove_vertex(source, &mut active, &adj, &rev, &mut in_deg, &mut out_deg);
            left_seq.push(source);
            remaining -= 1;
        }
        if remaining > 0 {
            let best = (0..n)
                .filter(|&i| active.get(i).copied().unwrap_or(false))
                // Ties go to the earliest declared vertex so authored order survives.
                .max_by_key(|&i| {
                    let o = out_deg.get(i).copied().unwrap_or(0).cast_signed();
                    let d = in_deg.get(i).copied().unwrap_or(0).cast_signed();
                    (o - d, std::cmp::Reverse(i))
                })
                .unwrap_or(0);
            remove_vertex(best, &mut active, &adj, &rev, &mut in_deg, &mut out_deg);
            left_seq.push(best);
            remaining -= 1;
        }
    }

    let mut order: Vec<usize> = left_seq
        .into_iter()
        .chain(right_seq.into_iter().rev())
        .collect();
    sift_feedback_order(&mut order, &adj, &rev);
    let mut rank = vec![0_usize; n];
    for (pos, v) in order.into_iter().enumerate() {
        if let Some(slot) = rank.get_mut(v) {
            *slot = pos;
        }
    }

    let mut out = Vec::with_capacity(edges.len());
    for edge in edges {
        if edge.src >= n || edge.dst >= n || edge.src == edge.dst {
            continue;
        }
        let r_s = rank.get(edge.src).copied().unwrap_or(0);
        let r_d = rank.get(edge.dst).copied().unwrap_or(0);
        if r_s < r_d {
            out.push(LayeredEdge {
                u: edge.src,
                v: edge.dst,
                u_order: edge.src_order,
                v_order: edge.dst_order,
                weight: 1,
            });
        } else {
            out.push(LayeredEdge {
                u: edge.dst,
                v: edge.src,
                u_order: edge.dst_order,
                v_order: edge.src_order,
                weight: 1,
            });
        }
    }
    out
}

/// Maximum sifting passes over the vertex order.
const SIFT_PASSES: usize = 8;

/// Local improvement of a greedy feedback-arc order (sifting): move each vertex to the position
/// that minimises the backward edges incident to it, until no move helps. Only strict
/// improvements move a vertex, so ties keep the greedy order.
fn sift_feedback_order(order: &mut Vec<usize>, adj: &[Vec<usize>], rev: &[Vec<usize>]) {
    let n = order.len();
    if n < 3 {
        return;
    }
    for _ in 0..SIFT_PASSES {
        let mut improved = false;
        for v in order.clone() {
            let Some(cur) = order.iter().position(|&x| x == v) else {
                continue;
            };
            order.remove(cur);
            let mut pos = vec![usize::MAX; n];
            for (i, &x) in order.iter().enumerate() {
                if let Some(slot) = pos.get_mut(x) {
                    *slot = i;
                }
            }
            // Inserting at k puts v before order[k]. Backward edges incident to v: successors
            // placed before k plus predecessors placed at or after k.
            let succ: Vec<usize> = adj
                .get(v)
                .into_iter()
                .flatten()
                .filter_map(|&w| pos.get(w).copied().filter(|&p| p != usize::MAX))
                .collect();
            let pred: Vec<usize> = rev
                .get(v)
                .into_iter()
                .flatten()
                .filter_map(|&w| pos.get(w).copied().filter(|&p| p != usize::MAX))
                .collect();
            let cost = |k: usize| {
                succ.iter().filter(|&&p| p < k).count() + pred.iter().filter(|&&p| p >= k).count()
            };
            let base = cost(cur);
            let (best_k, best_cost) = (0..=order.len())
                .map(|k| (k, cost(k)))
                .min_by_key(|&(k, c)| (c, k.abs_diff(cur)))
                .unwrap_or((cur, base));
            let target = if best_cost < base { best_k } else { cur };
            improved |= target != cur;
            order.insert(target, v);
        }
        if !improved {
            break;
        }
    }
}

fn remove_vertex(
    v: usize,
    active: &mut [bool],
    adj: &[Vec<usize>],
    rev: &[Vec<usize>],
    in_deg: &mut [usize],
    out_deg: &mut [usize],
) {
    if let Some(flag) = active.get_mut(v) {
        *flag = false;
    }
    if let Some(nbrs) = adj.get(v) {
        for &u in nbrs {
            if active.get(u).copied().unwrap_or(false)
                && let Some(d) = in_deg.get_mut(u)
            {
                *d = d.saturating_sub(1);
            }
        }
    }
    if let Some(preds) = rev.get(v) {
        for &u in preds {
            if active.get(u).copied().unwrap_or(false)
                && let Some(d) = out_deg.get_mut(u)
            {
                *d = d.saturating_sub(1);
            }
        }
    }
}

fn assign_longest_path_layers(n: usize, edges: &[LayeredEdge]) -> Vec<usize> {
    let mut in_deg = vec![0_usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if let Some(a) = adj.get_mut(e.u) {
            a.push(e.v);
        }
        if let Some(d) = in_deg.get_mut(e.v) {
            *d += 1;
        }
    }

    let mut queue = VecDeque::new();
    for (idx, &deg) in in_deg.iter().enumerate() {
        if deg == 0 {
            queue.push_back(idx);
        }
    }

    let mut layer = vec![0_usize; n];
    while let Some(u) = queue.pop_front() {
        let lu = layer.get(u).copied().unwrap_or(0);
        if let Some(nbrs) = adj.get(u) {
            for &v in nbrs {
                if let Some(lv) = layer.get_mut(v) {
                    *lv = (*lv).max(lu + 1);
                }
                if let Some(d) = in_deg.get_mut(v) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        queue.push_back(v);
                    }
                }
            }
        }
    }
    layer
}

fn tighten_layers_min_span(n: usize, edges: &[LayeredEdge], layers: &mut [usize]) {
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if let Some(s) = succs.get_mut(e.u) {
            s.push(e.v);
        }
        if let Some(p) = preds.get_mut(e.v) {
            p.push(e.u);
        }
    }

    for _pass in 0..6 {
        let mut changed = false;
        // Pull sources/high-slack nodes down close to their successors.
        for u in (0..n).rev() {
            let cur = layers.get(u).copied().unwrap_or(0);
            let min_pred_ok = preds
                .get(u)
                .and_then(|p| p.iter().filter_map(|&x| layers.get(x).copied()).max())
                .map_or(0, |m| m + 1);
            let Some(max_succ_ok) = succs
                .get(u)
                .and_then(|s| s.iter().filter_map(|&v| layers.get(v).copied()).min())
                .map(|m| m.saturating_sub(1))
            else {
                continue;
            };
            let lo = min_pred_ok;
            let hi = max_succ_ok.max(lo);
            let in_cnt = preds.get(u).map_or(0, Vec::len);
            let out_cnt = succs.get(u).map_or(0, Vec::len);
            if in_cnt == 0 && cur < hi {
                if let Some(slot) = layers.get_mut(u) {
                    *slot = hi;
                    changed = true;
                }
            } else if out_cnt > in_cnt && cur < hi {
                let target = hi;
                if let Some(slot) = layers.get_mut(u)
                    && *slot != target
                {
                    *slot = target;
                    changed = true;
                }
            } else if in_cnt > out_cnt
                && cur > lo
                && let Some(slot) = layers.get_mut(u)
            {
                *slot = lo;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let min_l = layers.iter().copied().min().unwrap_or(0);
    if min_l > 0 {
        for l in layers.iter_mut() {
            *l = l.saturating_sub(min_l);
        }
    }
}

fn minimize_crossings_with_dummies(
    n: usize,
    layers: &[usize],
    edges: &[LayeredEdge],
    is_virtual_real: &[bool],
) -> (Vec<Vec<usize>>, Vec<LayeredEdge>, usize, Vec<bool>) {
    let max_layer = layers.iter().copied().max().unwrap_or(0);
    let num_layers = max_layer + 1;

    let mut base_lists: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (v, &l) in layers.iter().enumerate() {
        if let Some(list) = base_lists.get_mut(l) {
            list.push(v);
        }
    }

    let mut deduped: Vec<LayeredEdge> = Vec::with_capacity(edges.len());
    let mut seen_edge_idx: BTreeMap<(usize, usize, Option<i32>, Option<i32>), usize> =
        BTreeMap::new();
    for &e in edges {
        let w = e.weight.max(1);
        let key = (e.u, e.v, e.u_order, e.v_order);
        if let Some(&pos) = seen_edge_idx.get(&key) {
            if let Some(existing) = deduped.get_mut(pos) {
                existing.weight = existing.weight.saturating_add(w);
            }
        } else {
            seen_edge_idx.insert(key, deduped.len());
            deduped.push(LayeredEdge { weight: w, ..e });
        }
    }

    let mut total_verts = n;
    let mut is_virtual_vert: Vec<bool> = (0..n)
        .map(|v| is_virtual_real.get(v).copied().unwrap_or(false))
        .collect();
    let mut expanded_edges: Vec<LayeredEdge> = Vec::with_capacity(deduped.len() * 2);
    for &e in &deduped {
        let lu = layers.get(e.u).copied().unwrap_or(0);
        let lv = layers.get(e.v).copied().unwrap_or(0);
        if lv <= lu + 1 {
            expanded_edges.push(e);
            continue;
        }
        let edge_is_virtual = is_virtual_real.get(e.u).copied().unwrap_or(false)
            || is_virtual_real.get(e.v).copied().unwrap_or(false);
        let mut prev = e.u;
        let mut prev_order = e.u_order;
        for l in (lu + 1)..lv {
            let dummy = total_verts;
            total_verts += 1;
            is_virtual_vert.push(edge_is_virtual);
            if let Some(list) = base_lists.get_mut(l) {
                list.push(dummy);
            }
            expanded_edges.push(LayeredEdge {
                u: prev,
                v: dummy,
                u_order: prev_order,
                v_order: None,
                weight: e.weight,
            });
            prev = dummy;
            prev_order = None;
        }
        expanded_edges.push(LayeredEdge {
            u: prev,
            v: e.v,
            u_order: None,
            v_order: e.v_order,
            weight: e.weight,
        });
    }

    let mut succs: Vec<Vec<SegRef>> = vec![Vec::new(); total_verts];
    let mut preds: Vec<Vec<SegRef>> = vec![Vec::new(); total_verts];
    for &e in &expanded_edges {
        if let Some(s) = succs.get_mut(e.u) {
            s.push(SegRef {
                other: e.v,
                self_order: e.u_order,
                other_order: e.v_order,
                weight: e.weight,
            });
        }
        if let Some(p) = preds.get_mut(e.v) {
            p.push(SegRef {
                other: e.u,
                self_order: e.v_order,
                other_order: e.u_order,
                weight: e.weight,
            });
        }
    }

    let decl_seed = base_lists.clone();
    let bfs_seed = build_bfs_layer_seed(layers, &succs, num_layers, total_verts);

    let mut best_lists = run_crossing_sweeps(decl_seed, &preds, &succs);
    let mut best_cross = total_layered_crossings(&best_lists, &succs);

    let alt_lists = run_crossing_sweeps(bfs_seed, &preds, &succs);
    let alt_cross = total_layered_crossings(&alt_lists, &succs);
    if alt_cross < best_cross {
        best_cross = alt_cross;
        best_lists = alt_lists;
    }
    let _ = best_cross;

    (best_lists, expanded_edges, total_verts, is_virtual_vert)
}

fn build_bfs_layer_seed(
    layers: &[usize],
    succs: &[Vec<SegRef>],
    num_layers: usize,
    total_verts: usize,
) -> Vec<Vec<usize>> {
    let mut seeded: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    let mut visited = vec![false; total_verts];
    let mut queue = VecDeque::new();

    for (v, &l) in layers.iter().enumerate() {
        if l == 0 && !visited.get(v).copied().unwrap_or(true) {
            if let Some(flag) = visited.get_mut(v) {
                *flag = true;
            }
            queue.push_back(v);
        }
    }

    // Build vertex -> layer map including dummies.
    let mut vert_layer = vec![0_usize; total_verts];
    for (v, &l) in layers.iter().enumerate() {
        if let Some(slot) = vert_layer.get_mut(v) {
            *slot = l;
        }
    }
    let mut stack_q: VecDeque<usize> = (0..layers.len()).collect();
    while let Some(u) = stack_q.pop_front() {
        let lu = vert_layer.get(u).copied().unwrap_or(0);
        if let Some(nbrs) = succs.get(u) {
            for seg in nbrs {
                if seg.other >= layers.len() && vert_layer.get(seg.other).copied().unwrap_or(0) == 0
                {
                    if let Some(slot) = vert_layer.get_mut(seg.other) {
                        *slot = lu + 1;
                    }
                    stack_q.push_back(seg.other);
                }
            }
        }
    }

    while let Some(u) = queue.pop_front() {
        let l = vert_layer.get(u).copied().unwrap_or(0);
        if let Some(row) = seeded.get_mut(l) {
            row.push(u);
        }
        if let Some(nbrs) = succs.get(u) {
            for seg in nbrs {
                if !visited.get(seg.other).copied().unwrap_or(true) {
                    if let Some(flag) = visited.get_mut(seg.other) {
                        *flag = true;
                    }
                    queue.push_back(seg.other);
                }
            }
        }
    }

    for v in 0..total_verts {
        if !visited.get(v).copied().unwrap_or(true) {
            let l = vert_layer.get(v).copied().unwrap_or(0);
            if let Some(row) = seeded.get_mut(l) {
                row.push(v);
            }
        }
    }
    seeded
}

fn run_crossing_sweeps(
    mut layer_lists: Vec<Vec<usize>>,
    preds: &[Vec<SegRef>],
    succs: &[Vec<SegRef>],
) -> Vec<Vec<usize>> {
    let num_layers = layer_lists.len();
    let total_verts = preds.len();
    let max_sweeps = if total_verts > 120 { 6 } else { 10 };
    let mut best_lists = layer_lists.clone();
    let mut best_cross = total_layered_crossings(&best_lists, succs);

    for sweep in 0..max_sweeps {
        for l in 1..num_layers {
            sort_layer_by_barycenter(&mut layer_lists, l, l - 1, preds, sweep % 2 == 1);
            adjacent_swap_reduce(
                &mut layer_lists,
                l,
                Some(l - 1),
                l.checked_add(1).filter(|&nl| nl < num_layers),
                preds,
                succs,
            );
            two_opt_layer_reduce(
                &mut layer_lists,
                l,
                Some(l - 1),
                l.checked_add(1).filter(|&nl| nl < num_layers),
                preds,
                succs,
            );
        }
        let fwd_cross = total_layered_crossings(&layer_lists, succs);
        if fwd_cross < best_cross {
            best_cross = fwd_cross;
            best_lists.clone_from(&layer_lists);
        }

        for l in (0..num_layers.saturating_sub(1)).rev() {
            sort_layer_by_barycenter(&mut layer_lists, l, l + 1, succs, sweep % 2 == 1);
            adjacent_swap_reduce(
                &mut layer_lists,
                l,
                l.checked_sub(1),
                Some(l + 1),
                preds,
                succs,
            );
            two_opt_layer_reduce(
                &mut layer_lists,
                l,
                l.checked_sub(1),
                Some(l + 1),
                preds,
                succs,
            );
        }
        let bwd_cross = total_layered_crossings(&layer_lists, succs);
        if bwd_cross < best_cross {
            best_cross = bwd_cross;
            best_lists.clone_from(&layer_lists);
        }
    }
    best_lists
}

fn total_layered_crossings(layer_lists: &[Vec<usize>], succs: &[Vec<SegRef>]) -> usize {
    let total_verts = succs.len();
    let mut sum = 0_usize;
    for l in 0..layer_lists.len().saturating_sub(1) {
        let (Some(upper), Some(lower)) = (layer_lists.get(l), layer_lists.get(l + 1)) else {
            continue;
        };
        let lower_pos = position_map(lower, total_verts);
        for (i, &u1) in upper.iter().enumerate() {
            for &u2 in upper.iter().skip(i + 1) {
                sum += count_pair_crossings(u1, u2, succs, &lower_pos);
            }
        }
    }
    sum
}

fn position_map(layer: &[usize], total: usize) -> Vec<usize> {
    let mut pos = vec![0_usize; total];
    for (idx, &v) in layer.iter().enumerate() {
        if let Some(slot) = pos.get_mut(v) {
            *slot = idx;
        }
    }
    pos
}

fn sort_layer_by_barycenter(
    layer_lists: &mut [Vec<usize>],
    target_l: usize,
    ref_l: usize,
    neighbors: &[Vec<SegRef>],
    reverse_tie: bool,
) {
    let Some(ref_list) = layer_lists.get(ref_l) else {
        return;
    };
    let ref_pos = position_map(ref_list, neighbors.len());
    let Some(target_list) = layer_lists.get_mut(target_l) else {
        return;
    };
    let mut keyed: Vec<(usize, f64, usize)> = target_list
        .iter()
        .enumerate()
        .map(|(old_pos, &v)| {
            (
                v,
                weighted_barycenter(v, neighbors, &ref_pos, old_pos),
                old_pos,
            )
        })
        .collect();

    keyed.sort_by(|a, b| {
        let cmp = a.1.total_cmp(&b.1);
        if cmp.is_ne() {
            return cmp;
        }
        if reverse_tie {
            b.2.cmp(&a.2)
        } else {
            a.2.cmp(&b.2)
        }
    });
    for (slot, (v, _, _)) in target_list.iter_mut().zip(keyed) {
        *slot = v;
    }
}

fn weighted_barycenter(
    v: usize,
    neighbors: &[Vec<SegRef>],
    ref_pos: &[usize],
    fallback: usize,
) -> f64 {
    let Some(nbrs) = neighbors.get(v) else {
        #[expect(clippy::cast_precision_loss, reason = "index fits in f64")]
        return fallback as f64;
    };
    if nbrs.is_empty() {
        #[expect(clippy::cast_precision_loss, reason = "index fits in f64")]
        return fallback as f64;
    }
    let mut vals: Vec<(f64, usize)> = Vec::with_capacity(nbrs.len());
    let mut sum = 0.0_f64;
    let mut total_w = 0_usize;
    for seg in nbrs {
        let w = seg.weight.max(1);
        #[expect(clippy::cast_precision_loss, reason = "position fits in f64")]
        let base = (ref_pos.get(seg.other).copied().unwrap_or(0) as f64)
            + seg.other_order.map_or(0.0, |o| f64::from(o) * 0.025)
            - seg.self_order.map_or(0.0, |o| f64::from(o) * 0.005);
        #[expect(clippy::cast_precision_loss, reason = "edge weight fits in f64")]
        let wf = w as f64;
        sum += base * wf;
        total_w += w;
        vals.push((base, w));
    }
    vals.sort_by(|a, b| a.0.total_cmp(&b.0));
    #[expect(clippy::cast_precision_loss, reason = "weight sum fits in f64")]
    let mean = sum / (total_w.max(1) as f64);
    let half = total_w / 2;
    let mut acc = 0_usize;
    let mut median = mean;
    for &(val, w) in &vals {
        acc += w;
        if acc > half {
            median = val;
            break;
        }
    }
    0.85 * mean + 0.15 * median
}

fn adjacent_swap_reduce(
    layer_lists: &mut [Vec<usize>],
    target_l: usize,
    prev_l: Option<usize>,
    next_l: Option<usize>,
    preds: &[Vec<SegRef>],
    succs: &[Vec<SegRef>],
) {
    let total = preds.len();
    let prev_pos = prev_l
        .and_then(|l| layer_lists.get(l))
        .map(|r| position_map(r, total));
    let next_pos = next_l
        .and_then(|l| layer_lists.get(l))
        .map(|r| position_map(r, total));
    let Some(row) = layer_lists.get_mut(target_l) else {
        return;
    };
    if row.len() < 2 {
        return;
    }

    let passes = if row.len() > 32 { 4 } else { 8 };
    for _pass in 0..passes {
        let mut improved = false;
        for i in 0..(row.len() - 1) {
            let (Some(&a), Some(&b)) = (row.get(i), row.get(i + 1)) else {
                continue;
            };
            let keep =
                both_sides_crossings(a, b, preds, prev_pos.as_deref(), succs, next_pos.as_deref());
            let swap =
                both_sides_crossings(b, a, preds, prev_pos.as_deref(), succs, next_pos.as_deref());
            if swap < keep {
                row.swap(i, i + 1);
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }
}

fn two_opt_layer_reduce(
    layer_lists: &mut [Vec<usize>],
    target_l: usize,
    prev_l: Option<usize>,
    next_l: Option<usize>,
    preds: &[Vec<SegRef>],
    succs: &[Vec<SegRef>],
) {
    let total = preds.len();
    let prev_pos = prev_l
        .and_then(|l| layer_lists.get(l))
        .map(|r| position_map(r, total));
    let next_pos = next_l
        .and_then(|l| layer_lists.get(l))
        .map(|r| position_map(r, total));
    let Some(row) = layer_lists.get_mut(target_l) else {
        return;
    };
    if row.len() < 3 || row.len() > 64 {
        return;
    }
    let window = if row.len() > 32 { 4 } else { 5 };

    for _pass in 0..3 {
        let mut improved = false;
        for i in 0..row.len() {
            let max_j = (i + window).min(row.len());
            for j in (i + 2)..max_j {
                let Some(&vi) = row.get(i) else { continue };
                let Some(&vj) = row.get(j) else { continue };
                let mut before = 0_usize;
                let mut after = 0_usize;
                for k in (i + 1)..j {
                    if let Some(&vk) = row.get(k) {
                        before += both_sides_crossings(
                            vi,
                            vk,
                            preds,
                            prev_pos.as_deref(),
                            succs,
                            next_pos.as_deref(),
                        ) + both_sides_crossings(
                            vk,
                            vj,
                            preds,
                            prev_pos.as_deref(),
                            succs,
                            next_pos.as_deref(),
                        );
                        after += both_sides_crossings(
                            vj,
                            vk,
                            preds,
                            prev_pos.as_deref(),
                            succs,
                            next_pos.as_deref(),
                        ) + both_sides_crossings(
                            vk,
                            vi,
                            preds,
                            prev_pos.as_deref(),
                            succs,
                            next_pos.as_deref(),
                        );
                    }
                }
                before += both_sides_crossings(
                    vi,
                    vj,
                    preds,
                    prev_pos.as_deref(),
                    succs,
                    next_pos.as_deref(),
                );
                after += both_sides_crossings(
                    vj,
                    vi,
                    preds,
                    prev_pos.as_deref(),
                    succs,
                    next_pos.as_deref(),
                );
                if after < before {
                    row.swap(i, j);
                    improved = true;
                }
            }
        }
        if !improved {
            break;
        }
    }
}

fn both_sides_crossings(
    left_v: usize,
    right_v: usize,
    preds: &[Vec<SegRef>],
    prev_pos: Option<&[usize]>,
    succs: &[Vec<SegRef>],
    next_pos: Option<&[usize]>,
) -> usize {
    let mut c = 0_usize;
    if let Some(pp) = prev_pos {
        c += count_pair_crossings(left_v, right_v, preds, pp);
    }
    if let Some(np) = next_pos {
        c += count_pair_crossings(left_v, right_v, succs, np);
    }
    c
}

fn count_pair_crossings(
    left_v: usize,
    right_v: usize,
    neighbors: &[Vec<SegRef>],
    ref_pos: &[usize],
) -> usize {
    let Some(la) = neighbors.get(left_v) else {
        return 0;
    };
    let Some(rb) = neighbors.get(right_v) else {
        return 0;
    };
    let mut count = 0_usize;
    for pa in la {
        let ra = ref_pos.get(pa.other).copied().unwrap_or(0);
        for pb in rb {
            let rb_pos = ref_pos.get(pb.other).copied().unwrap_or(0);
            if ra > rb_pos {
                count = count.saturating_add(pa.weight.saturating_mul(pb.weight));
            } else if pa.other == pb.other
                && let (Some(oa), Some(ob)) = (pa.other_order, pb.other_order)
                && oa > ob
            {
                count = count.saturating_add(pa.weight.saturating_mul(pb.weight));
            }
        }
    }
    count
}

const DUMMY_WIDTH_PX: f64 = 18.0;

fn is_virtual_item(items: &[PlaceItem], v: usize, has_real_box: bool) -> bool {
    has_real_box
        && items
            .get(v)
            .is_some_and(|it| it.width <= 1.5 && it.height <= 1.5)
}

fn push_weighted_adj(list: &mut Vec<(usize, usize)>, nbr: usize, weight: usize) {
    if let Some(entry) = list.iter_mut().find(|(id, _)| *id == nbr) {
        entry.1 = entry.1.saturating_add(weight);
    } else {
        list.push((nbr, weight));
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Brandes-Kopf coordinate assignment passes graph items, layers, virtual vertex mask, and geometry"
)]
fn brandes_kopf_coordinates(
    items: &[PlaceItem],
    n_real: usize,
    total_verts: usize,
    layer_lists: &[Vec<usize>],
    expanded_edges: &[LayeredEdge],
    is_virtual_vert: &[bool],
    horizontal_flow: bool,
    node_gap: f64,
) -> Vec<f64> {
    let is_active: Vec<bool> = (0..total_verts)
        .map(|v| !is_virtual_vert.get(v).copied().unwrap_or(false))
        .collect();

    let active_layers: Vec<Vec<usize>> = layer_lists
        .iter()
        .map(|row| {
            row.iter()
                .copied()
                .filter(|&v| is_active.get(v).copied().unwrap_or(false))
                .collect()
        })
        .collect();

    let mut pos_in_layer = vec![0_usize; total_verts];
    let mut layer_of = vec![0_usize; total_verts];
    for (l_idx, row) in active_layers.iter().enumerate() {
        for (p_idx, &v) in row.iter().enumerate() {
            if let Some(s) = pos_in_layer.get_mut(v) {
                *s = p_idx;
            }
            if let Some(s) = layer_of.get_mut(v) {
                *s = l_idx;
            }
        }
    }

    let mut preds: Vec<Vec<(usize, usize)>> = vec![Vec::new(); total_verts];
    let mut succs: Vec<Vec<(usize, usize)>> = vec![Vec::new(); total_verts];
    for &e in expanded_edges {
        if is_active.get(e.u).copied().unwrap_or(false)
            && is_active.get(e.v).copied().unwrap_or(false)
            && layer_of.get(e.v).copied().unwrap_or(0)
                == layer_of.get(e.u).copied().unwrap_or(0) + 1
        {
            let w = if e.u < n_real && e.v < n_real {
                e.weight.max(1)
            } else {
                1
            };
            if let Some(s) = succs.get_mut(e.u) {
                push_weighted_adj(s, e.v, w);
            }
            if let Some(p) = preds.get_mut(e.v) {
                push_weighted_adj(p, e.u, w);
            }
        }
    }
    for row_preds in &mut preds {
        row_preds.sort_by_key(|&(u, _)| pos_in_layer.get(u).copied().unwrap_or(0));
    }
    for row_succs in &mut succs {
        row_succs.sort_by_key(|&(v, _)| pos_in_layer.get(v).copied().unwrap_or(0));
    }

    let conflicts = find_type1_conflicts(
        n_real,
        &active_layers,
        expanded_edges,
        &pos_in_layer,
        &layer_of,
    );

    let sec_size = |v: usize| -> f64 {
        items.get(v).map_or(DUMMY_WIDTH_PX, |it| {
            if horizontal_flow { it.height } else { it.width }
        })
    };
    let pair_sep =
        |u: usize, w: usize| -> f64 { f64::midpoint(sec_size(u), sec_size(w)) + node_gap };

    let mut all_biases: Vec<(Vec<f64>, f64)> = Vec::with_capacity(4);
    for down in [true, false] {
        for left_to_right in [true, false] {
            let root = vertical_alignment(
                total_verts,
                &active_layers,
                &preds,
                &succs,
                &pos_in_layer,
                &conflicts,
                down,
                left_to_right,
            );
            let mut coords = horizontal_compaction_dag(
                total_verts,
                &active_layers,
                &root,
                &sec_size,
                &pair_sep,
                &is_active,
                left_to_right,
            );
            normalize_min_left(&mut coords, &is_active, &sec_size);
            let span = coords
                .iter()
                .enumerate()
                .filter(|&(v, _)| is_active.get(v).copied().unwrap_or(false))
                .map(|(v, &c)| c + sec_size(v) * 0.5)
                .fold(0.0_f64, f64::max);
            all_biases.push((coords, span));
        }
    }

    let mut merged = merge_four_biases(total_verts, &is_active, &mut all_biases);
    enforce_layer_separations(&active_layers, &mut merged, &pair_sep);
    normalize_min_left(&mut merged, &is_active, &sec_size);
    merged
}

fn merge_four_biases(
    total_verts: usize,
    is_active: &[bool],
    all_biases: &mut [(Vec<f64>, f64)],
) -> Vec<f64> {
    // Align all 4 biases relative to the narrowest bias width, then average median pair.
    let min_span = all_biases
        .iter()
        .map(|(_, s)| *s)
        .fold(f64::INFINITY, f64::min);
    for (idx, (coords, span)) in all_biases.iter_mut().enumerate() {
        let right_aligned = idx % 2 == 1;
        if right_aligned {
            let shift = min_span - *span;
            for (v, c) in coords.iter_mut().enumerate() {
                if is_active.get(v).copied().unwrap_or(false) {
                    *c += shift;
                }
            }
        }
    }

    let mut merged = vec![0.0_f64; total_verts];
    for v in 0..total_verts {
        if !is_active.get(v).copied().unwrap_or(false) {
            continue;
        }
        let mut vals = [0.0_f64; 4];
        for (b, slot) in vals.iter_mut().enumerate() {
            *slot = all_biases
                .get(b)
                .and_then(|(c, _)| c.get(v).copied())
                .unwrap_or(0.0);
        }
        vals.sort_by(f64::total_cmp);
        let mid = f64::midpoint(vals[1], vals[2]);
        if let Some(slot) = merged.get_mut(v) {
            *slot = mid;
        }
    }
    merged
}

fn find_type1_conflicts(
    n_real: usize,
    layer_lists: &[Vec<usize>],
    expanded_edges: &[LayeredEdge],
    pos_in_layer: &[usize],
    layer_of: &[usize],
) -> Vec<(usize, usize)> {
    // Store sorted conflicting `(u, v)` pairs where a non-inner edge crosses an inner segment.
    let mut inner_by_layer: Vec<Vec<(usize, usize)>> = vec![Vec::new(); layer_lists.len()];
    for &e in expanded_edges {
        if e.u >= n_real && e.v >= n_real {
            let lu = layer_of.get(e.u).copied().unwrap_or(0);
            let pu = pos_in_layer.get(e.u).copied().unwrap_or(0);
            let pv = pos_in_layer.get(e.v).copied().unwrap_or(0);
            if let Some(bucket) = inner_by_layer.get_mut(lu) {
                bucket.push((pu, pv));
            }
        }
    }

    let mut conflicts = Vec::new();
    for &e in expanded_edges {
        if e.u >= n_real && e.v >= n_real {
            continue;
        }
        let lu = layer_of.get(e.u).copied().unwrap_or(0);
        let Some(inners) = inner_by_layer.get(lu) else {
            continue;
        };
        let pu = pos_in_layer.get(e.u).copied().unwrap_or(0);
        let pv = pos_in_layer.get(e.v).copied().unwrap_or(0);
        for &(iu, iv) in inners {
            if (pu < iu && pv > iv) || (pu > iu && pv < iv) {
                conflicts.push((e.u, e.v));
                break;
            }
        }
    }
    conflicts.sort_unstable();
    conflicts
}

fn normalize_min_left<F: Fn(usize) -> f64>(coords: &mut [f64], is_active: &[bool], sec_size: &F) {
    let min_left = coords
        .iter()
        .enumerate()
        .filter(|&(v, _)| is_active.get(v).copied().unwrap_or(false))
        .map(|(v, &c)| c - sec_size(v) * 0.5)
        .fold(f64::INFINITY, f64::min);
    if min_left.is_finite() {
        for (v, c) in coords.iter_mut().enumerate() {
            if is_active.get(v).copied().unwrap_or(false) {
                *c -= min_left;
            }
        }
    }
}

fn weighted_index(nbrs: &[(usize, usize)], target: usize) -> usize {
    let mut acc = 0_usize;
    for (idx, &(_, w)) in nbrs.iter().enumerate() {
        acc = acc.saturating_add(w);
        if acc > target {
            return idx;
        }
    }
    nbrs.len().saturating_sub(1)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Brandes-Kopf vertical alignment pass tracks layer ordering and conflict state"
)]
fn vertical_alignment(
    total_verts: usize,
    active_layers: &[Vec<usize>],
    preds: &[Vec<(usize, usize)>],
    succs: &[Vec<(usize, usize)>],
    pos_in_layer: &[usize],
    conflicts: &[(usize, usize)],
    down: bool,
    left_to_right: bool,
) -> Vec<usize> {
    let mut root: Vec<usize> = (0..total_verts).collect();
    let mut align: Vec<usize> = (0..total_verts).collect();

    let layer_indices: Vec<usize> = if down {
        (0..active_layers.len()).collect()
    } else {
        (0..active_layers.len()).rev().collect()
    };

    for l_idx in layer_indices {
        let Some(row) = active_layers.get(l_idx) else {
            continue;
        };
        let mut r_bound: isize = if left_to_right { -1 } else { isize::MAX };
        let item_iter: Vec<usize> = if left_to_right {
            row.clone()
        } else {
            row.iter().copied().rev().collect()
        };

        for v in item_iter {
            let nbrs = if down {
                preds.get(v).map_or(&[][..], Vec::as_slice)
            } else {
                succs.get(v).map_or(&[][..], Vec::as_slice)
            };
            let total_w: usize = nbrs.iter().map(|&(_, w)| w).sum();
            if total_w == 0 {
                continue;
            }
            let mid_lo = weighted_index(nbrs, (total_w - 1) / 2);
            let mid_hi = weighted_index(nbrs, total_w / 2);
            let medians: Vec<usize> = if mid_lo == mid_hi {
                vec![mid_lo]
            } else if left_to_right {
                vec![mid_lo, mid_hi]
            } else {
                vec![mid_hi, mid_lo]
            };

            for m in medians {
                let Some(&(u, _)) = nbrs.get(m) else {
                    continue;
                };
                if align.get(v).copied().unwrap_or(v) != v {
                    continue;
                }
                let edge_pair = if down { (u, v) } else { (v, u) };
                if !conflicts.is_empty() && conflicts.binary_search(&edge_pair).is_ok() {
                    continue;
                }
                let u_pos = pos_in_layer.get(u).copied().unwrap_or(0).cast_signed();
                let monotonic_ok = if left_to_right {
                    u_pos > r_bound
                } else {
                    u_pos < r_bound
                };
                if monotonic_ok {
                    let ru = root.get(u).copied().unwrap_or(u);
                    if let Some(s) = align.get_mut(u) {
                        *s = v;
                    }
                    if let Some(s) = root.get_mut(v) {
                        *s = ru;
                    }
                    if let Some(s) = align.get_mut(v) {
                        *s = ru;
                    }
                    r_bound = u_pos;
                }
            }
        }
    }

    root
}

fn horizontal_compaction_dag<FSize, FSep>(
    total_verts: usize,
    active_layers: &[Vec<usize>],
    root: &[usize],
    sec_size: &FSize,
    pair_sep: &FSep,
    is_active: &[bool],
    left_to_right: bool,
) -> Vec<f64>
where
    FSize: Fn(usize) -> f64,
    FSep: Fn(usize, usize) -> f64,
{
    let mut half_max = vec![0.0_f64; total_verts];
    let mut is_block_root = vec![false; total_verts];
    for v in 0..total_verts {
        if !is_active.get(v).copied().unwrap_or(false) {
            continue;
        }
        let rv = root.get(v).copied().unwrap_or(v);
        if let Some(slot) = is_block_root.get_mut(rv) {
            *slot = true;
        }
        if let Some(hm) = half_max.get_mut(rv) {
            *hm = hm.max(sec_size(v) * 0.5);
        }
    }

    let mut edge_weights: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for row in active_layers {
        for win in row.windows(2) {
            let [a, b] = *win else { continue };
            let (u, w) = if left_to_right { (a, b) } else { (b, a) };
            let ru = root.get(u).copied().unwrap_or(u);
            let rw = root.get(w).copied().unwrap_or(w);
            if ru == rw {
                continue;
            }
            let sep = pair_sep(u, w);
            edge_weights
                .entry((ru, rw))
                .and_modify(|cur| *cur = cur.max(sep))
                .or_insert(sep);
        }
    }

    let mut out_edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); total_verts];
    let mut in_deg = vec![0_usize; total_verts];
    for (&(ru, rw), &sep) in &edge_weights {
        if let Some(lst) = out_edges.get_mut(ru) {
            lst.push((rw, sep));
        }
        if let Some(deg) = in_deg.get_mut(rw) {
            *deg += 1;
        }
    }

    let mut queue = VecDeque::new();
    for (r, (&active_r, &deg)) in is_block_root.iter().zip(in_deg.iter()).enumerate() {
        if active_r && deg == 0 {
            queue.push_back(r);
        }
    }
    let mut visited = vec![false; total_verts];
    let mut topo = Vec::with_capacity(total_verts);
    while let Some(ru) = queue.pop_front() {
        if let Some(v_flag) = visited.get_mut(ru) {
            *v_flag = true;
        }
        topo.push(ru);
        if let Some(targets) = out_edges.get(ru) {
            for &(rw, _) in targets {
                if let Some(deg) = in_deg.get_mut(rw) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(rw);
                    }
                }
            }
        }
    }
    for (r, (&active_r, &vis)) in is_block_root.iter().zip(visited.iter()).enumerate() {
        if active_r && !vis {
            topo.push(r);
        }
    }

    let mut block_x = half_max;
    for &ru in &topo {
        let x_u = block_x.get(ru).copied().unwrap_or(0.0);
        if let Some(targets) = out_edges.get(ru) {
            for &(rw, sep) in targets {
                if let Some(slot) = block_x.get_mut(rw) {
                    *slot = slot.max(x_u + sep);
                }
            }
        }
    }

    let mut coords = vec![0.0_f64; total_verts];
    for (v, &act) in is_active.iter().enumerate() {
        if !act {
            continue;
        }
        let rv = root.get(v).copied().unwrap_or(v);
        if let Some(slot) = coords.get_mut(v) {
            *slot = block_x.get(rv).copied().unwrap_or(0.0);
        }
    }

    if !left_to_right {
        let max_right = (0..total_verts)
            .filter(|&v| is_active.get(v).copied().unwrap_or(false))
            .map(|v| coords.get(v).copied().unwrap_or(0.0) + sec_size(v) * 0.5)
            .fold(f64::NEG_INFINITY, f64::max);
        if max_right.is_finite() {
            for (v, c) in coords.iter_mut().enumerate() {
                if is_active.get(v).copied().unwrap_or(false) {
                    *c = max_right - *c;
                }
            }
        }
    }
    coords
}

fn enforce_layer_separations<F: Fn(usize, usize) -> f64>(
    active_layers: &[Vec<usize>],
    coords: &mut [f64],
    pair_sep: &F,
) {
    for row in active_layers {
        let mut prev_v: Option<usize> = None;
        for &v in row {
            let cur = coords.get(v).copied().unwrap_or(0.0);
            let placed = if let Some(u) = prev_v {
                let u_coord = coords.get(u).copied().unwrap_or(0.0);
                cur.max(u_coord + pair_sep(u, v))
            } else {
                cur
            };
            if let Some(slot) = coords.get_mut(v) {
                *slot = placed;
            }
            prev_v = Some(v);
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "proportional spread limiter takes item geometry, layer rows, active mask, coords, and spacing"
)]
fn bound_secondary_spread(
    items: &[PlaceItem],
    n_real: usize,
    layer_lists: &[Vec<usize>],
    is_virtual_vert: &[bool],
    sec_coords: &mut [f64],
    horizontal_flow: bool,
    node_gap: f64,
    layer_gap: f64,
) {
    const TARGET_LEAF_DENSITY: f64 = 0.125;
    let real_active: Vec<usize> = (0..n_real)
        .filter(|&v| !is_virtual_vert.get(v).copied().unwrap_or(false))
        .collect();
    if real_active.len() < 6 {
        return;
    }

    let sec_size = |v: usize| -> f64 {
        items.get(v).map_or(DUMMY_WIDTH_PX, |it| {
            if horizontal_flow { it.height } else { it.width }
        })
    };
    let leaf_area: f64 = real_active
        .iter()
        .filter_map(|&v| items.get(v))
        .map(|it| it.width * it.height)
        .sum();
    let mut prim_layers = 0_usize;
    let mut prim_sum = 0.0_f64;
    for row in layer_lists {
        let mut depth = 0.0_f64;
        let mut any_real = false;
        for &v in row {
            if v < n_real
                && !is_virtual_vert.get(v).copied().unwrap_or(false)
                && let Some(it) = items.get(v)
            {
                any_real = true;
                depth = depth.max(if horizontal_flow { it.width } else { it.height });
            }
        }
        if any_real {
            prim_layers += 1;
            prim_sum += depth;
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "layer count fits in f64")]
    let prim_span = prim_sum + (prim_layers.saturating_sub(1) as f64) * layer_gap;
    let sec_overhead = if horizontal_flow { 92.0 } else { 56.0 };
    let prim_overhead = if horizontal_flow { 56.0 } else { 92.0 };
    let est_prim = (prim_span + prim_overhead).max(1.0);

    let (min_rx, max_rx) = real_span_bounds(&real_active, sec_coords, &sec_size);
    let cur_span = (max_rx - min_rx).max(1.0);
    let est_density = leaf_area / ((cur_span + sec_overhead) * est_prim);
    if est_density >= TARGET_LEAF_DENSITY {
        return;
    }
    let target_span = (leaf_area / (TARGET_LEAF_DENSITY * est_prim) - sec_overhead).max(1.0);
    if cur_span <= target_span + 1.0 {
        return;
    }

    let layer_real_seps: Vec<(Vec<usize>, Vec<f64>)> = layer_lists
        .iter()
        .filter_map(|row| {
            let act_row: Vec<usize> = row
                .iter()
                .copied()
                .filter(|&v| !is_virtual_vert.get(v).copied().unwrap_or(false))
                .collect();
            let real_pos: Vec<(usize, usize)> = act_row
                .iter()
                .enumerate()
                .filter(|&(_, &v)| v < n_real)
                .map(|(p, &v)| (p, v))
                .collect();
            if real_pos.len() < 2 {
                return None;
            }
            let r_row: Vec<usize> = real_pos.iter().map(|&(_, v)| v).collect();
            let seps: Vec<f64> = real_pos
                .windows(2)
                .filter_map(|w| {
                    if let [(p1, u), (p2, v)] = *w {
                        let dummies_between = p2.saturating_sub(p1 + 1);
                        let capped = u8::try_from(dummies_between.min(3)).unwrap_or(3);
                        Some(
                            f64::midpoint(sec_size(u), sec_size(v))
                                + node_gap
                                + f64::from(capped) * 16.0,
                        )
                    } else {
                        None
                    }
                })
                .collect();
            Some((r_row, seps))
        })
        .collect();

    let mid = f64::midpoint(min_rx, max_rx);
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..12 {
        let mid_a = f64::midpoint(lo, hi);
        if compact_with_alpha(
            sec_coords,
            &sec_size,
            n_real,
            &real_active,
            &layer_real_seps,
            mid,
            mid_a,
        )
        .1 <= target_span
        {
            lo = mid_a;
        } else {
            hi = mid_a;
        }
    }
    let (best_c, best_span) = compact_with_alpha(
        sec_coords,
        &sec_size,
        n_real,
        &real_active,
        &layer_real_seps,
        mid,
        lo,
    );
    if best_span < cur_span - 1.0 {
        for &v in &real_active {
            if let (Some(&nv), Some(slot)) = (best_c.get(v), sec_coords.get_mut(v)) {
                *slot = nv;
            }
        }
        let new_min = real_active
            .iter()
            .map(|&v| sec_coords.get(v).copied().unwrap_or(0.0) - sec_size(v) * 0.5)
            .fold(f64::INFINITY, f64::min);
        if new_min.is_finite() {
            for c in sec_coords.iter_mut() {
                *c -= new_min;
            }
        }
    }
}

fn real_span_bounds<F: Fn(usize) -> f64>(
    real_active: &[usize],
    coords: &[f64],
    sec_size: &F,
) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in real_active {
        let c = coords.get(v).copied().unwrap_or(0.0);
        let half = sec_size(v) * 0.5;
        lo = lo.min(c - half);
        hi = hi.max(c + half);
    }
    if lo.is_finite() && hi.is_finite() {
        (lo, hi)
    } else {
        (0.0, 0.0)
    }
}

fn compact_with_alpha<F: Fn(usize) -> f64>(
    sec_coords: &[f64],
    sec_size: &F,
    n_real: usize,
    real_active: &[usize],
    layer_real_seps: &[(Vec<usize>, Vec<f64>)],
    mid: f64,
    alpha: f64,
) -> (Vec<f64>, f64) {
    let mut c: Vec<f64> = (0..n_real)
        .map(|v| mid + (sec_coords.get(v).copied().unwrap_or(mid) - mid) * alpha)
        .collect();
    for (r_row, seps) in layer_real_seps {
        let mut lr: Vec<f64> = r_row
            .iter()
            .map(|&v| c.get(v).copied().unwrap_or(0.0))
            .collect();
        for (i, &sep) in seps.iter().enumerate() {
            let prev = lr.get(i).copied().unwrap_or(0.0);
            if let Some(slot) = lr.get_mut(i + 1) {
                *slot = slot.max(prev + sep);
            }
        }
        let mut rl: Vec<f64> = r_row
            .iter()
            .map(|&v| c.get(v).copied().unwrap_or(0.0))
            .collect();
        for (i, &sep) in seps.iter().enumerate().rev() {
            let next = rl.get(i + 1).copied().unwrap_or(0.0);
            if let Some(slot) = rl.get_mut(i) {
                *slot = slot.min(next - sep);
            }
        }
        for (i, &v) in r_row.iter().enumerate() {
            let avg = f64::midpoint(
                lr.get(i).copied().unwrap_or(0.0),
                rl.get(i).copied().unwrap_or(0.0),
            );
            if let Some(slot) = c.get_mut(v) {
                *slot = avg;
            }
        }
        for (win, &sep) in r_row.windows(2).zip(seps.iter()) {
            if let [u, v] = *win {
                let cu = c.get(u).copied().unwrap_or(0.0);
                if let Some(slot) = c.get_mut(v) {
                    *slot = slot.max(cu + sep);
                }
            }
        }
    }
    let (mn, mx) = real_span_bounds(real_active, &c, sec_size);
    (c, (mx - mn).max(1.0))
}

fn assemble_origins(
    items: &[PlaceItem],
    n_real: usize,
    layer_lists: &[Vec<usize>],
    sec_coords: &[f64],
    horizontal_flow: bool,
    layer_gap: f64,
) -> Vec<Point> {
    let has_real_box = items.iter().any(|it| it.width > 1.5 || it.height > 1.5);
    let mut origins = vec![Point::new(0.0, 0.0); n_real];
    let mut primary_cursor = 0.0_f64;

    for row in layer_lists {
        let has_real = row
            .iter()
            .any(|&v| v < n_real && !is_virtual_item(items, v, has_real_box));
        if !has_real {
            continue;
        }
        let mut depth = 0.0_f64;
        for &v in row {
            if v < n_real
                && !is_virtual_item(items, v, has_real_box)
                && let Some(it) = items.get(v)
            {
                depth = depth.max(if horizontal_flow { it.width } else { it.height });
            }
        }
        let layer_center = primary_cursor + depth * 0.5;
        for &v in row {
            if v < n_real
                && !is_virtual_item(items, v, has_real_box)
                && let Some(it) = items.get(v)
            {
                let sec_c = sec_coords.get(v).copied().unwrap_or(0.0);
                let pt = if horizontal_flow {
                    Point::new(layer_center - it.width * 0.5, sec_c - it.height * 0.5)
                } else {
                    Point::new(sec_c - it.width * 0.5, layer_center - it.height * 0.5)
                };
                if let Some(slot) = origins.get_mut(v) {
                    *slot = pt;
                }
            }
        }
        primary_cursor += depth + layer_gap;
    }
    origins
}

fn orient_for_direction(
    items: &[PlaceItem],
    origins: &[Point],
    direction: FlowDirection,
) -> Vec<Point> {
    if origins.is_empty() {
        return Vec::new();
    }
    let has_real_box = items.iter().any(|it| it.width > 1.5 || it.height > 1.5);
    let max_x = items
        .iter()
        .zip(origins.iter())
        .enumerate()
        .filter(|&(i, _)| !is_virtual_item(items, i, has_real_box))
        .map(|(_, (it, p))| p.x + it.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = items
        .iter()
        .zip(origins.iter())
        .enumerate()
        .filter(|&(i, _)| !is_virtual_item(items, i, has_real_box))
        .map(|(_, (it, p))| p.y + it.height)
        .fold(f64::NEG_INFINITY, f64::max);

    let mut adjusted = Vec::with_capacity(origins.len());
    for (i, (it, &pt)) in items.iter().zip(origins.iter()).enumerate() {
        if is_virtual_item(items, i, has_real_box) {
            adjusted.push(Point::new(0.0, 0.0));
            continue;
        }
        let flipped = match direction {
            FlowDirection::Down | FlowDirection::Right => pt,
            FlowDirection::Up => Point::new(pt.x, max_y - (pt.y + it.height)),
            FlowDirection::Left => Point::new(max_x - (pt.x + it.width), pt.y),
        };
        adjusted.push(flipped);
    }

    let min_x = adjusted
        .iter()
        .enumerate()
        .filter(|&(i, _)| !is_virtual_item(items, i, has_real_box))
        .map(|(_, p)| p.x)
        .fold(f64::INFINITY, f64::min);
    let min_y = adjusted
        .iter()
        .enumerate()
        .filter(|&(i, _)| !is_virtual_item(items, i, has_real_box))
        .map(|(_, p)| p.y)
        .fold(f64::INFINITY, f64::min);
    let sx = if min_x.is_finite() { min_x } else { 0.0 };
    let sy = if min_y.is_finite() { min_y } else { 0.0 };
    adjusted
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            if is_virtual_item(items, i, has_real_box) {
                Point::new(0.0, 0.0)
            } else {
                Point::new(p.x - sx, p.y - sy)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_item(w: f64, h: f64) -> PlaceItem {
        PlaceItem {
            width: w,
            height: h,
        }
    }

    fn bounding_size(items: &[PlaceItem], origins: &[Point]) -> (f64, f64) {
        let max_x = items
            .iter()
            .zip(origins.iter())
            .map(|(it, p)| p.x + it.width)
            .fold(0.0_f64, f64::max);
        let max_y = items
            .iter()
            .zip(origins.iter())
            .map(|(it, p)| p.y + it.height)
            .fold(0.0_f64, f64::max);
        (max_x, max_y)
    }

    #[test]
    fn duplicate_parallel_long_edges_do_not_inflate_width_or_staircase() {
        // Two vertically connected containers plus a long-span neighbor & a 1x1 virtual anchor.
        let items = vec![
            box_item(180.0, 80.0),
            box_item(180.0, 80.0),
            box_item(180.0, 80.0),
            box_item(180.0, 80.0),
            box_item(1.0, 1.0),
        ];
        let mut edges = vec![
            PlaceEdge::new(0, 1, true),
            PlaceEdge::new(1, 2, true),
            PlaceEdge::new(2, 3, true),
            PlaceEdge::new(4, 3, true),
        ];
        // Push 20 duplicate lifted edges between root 0 and deep leaf 3.
        for _ in 0..20 {
            edges.push(PlaceEdge::new(0, 3, true));
        }

        let origins = layout_layered(&items, &edges, FlowDirection::Down, 44.0, 64.0, None, true);
        let (w, _) = bounding_size(&items, &origins);
        assert!(
            w < 320.0,
            "deduplicated parallel edges should stay narrow without staircase inflation, got width {w}"
        );
    }

    #[test]
    fn brandes_kopf_multi_class_compaction_has_no_negative_shift_blowup_or_overlaps() {
        // Construct intersecting skip/cross classes that force multiple BK sinks.
        let items = vec![box_item(100.0, 40.0); 10];
        let edges = vec![
            PlaceEdge::new(0, 2, true),
            PlaceEdge::new(0, 3, true),
            PlaceEdge::new(1, 3, true),
            PlaceEdge::new(1, 4, true),
            PlaceEdge::new(2, 5, true),
            PlaceEdge::new(3, 6, true),
            PlaceEdge::new(4, 7, true),
            PlaceEdge::new(0, 8, true),
            PlaceEdge::new(1, 9, true),
            PlaceEdge::new(5, 8, true),
            PlaceEdge::new(6, 8, true),
            PlaceEdge::new(7, 9, true),
        ];

        let origins = layout_layered(&items, &edges, FlowDirection::Down, 36.0, 56.0, None, false);
        assert_eq!(origins.len(), items.len());
        for pt in &origins {
            assert!(
                pt.x.is_finite() && pt.y.is_finite() && pt.x >= -1e-6 && pt.y >= -1e-6,
                "invalid non-normalized coordinate {pt:?}"
            );
        }
        // Strictly non-overlapping across every pair.
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                let overlap_x = origins[i].x < origins[j].x + items[j].width - 1e-3
                    && origins[j].x < origins[i].x + items[i].width - 1e-3;
                let overlap_y = origins[i].y < origins[j].y + items[j].height - 1e-3
                    && origins[j].y < origins[i].y + items[i].height - 1e-3;
                assert!(
                    !(overlap_x && overlap_y),
                    "overlapping pair ({i}, {j}) at {:?} and {:?}",
                    origins[i],
                    origins[j]
                );
            }
        }
        let (w, _) = bounding_size(&items, &origins);
        assert!(w < 600.0, "multi-class layout too wide: {w}");
    }

    #[test]
    fn deep_chain_with_many_skip_edges_stays_compact_and_non_overlapping() {
        let mut items = Vec::new();
        for idx in 0..30_u32 {
            items.push(box_item(120.0 + f64::from(idx % 3) * 15.0, 44.0));
        }
        let mut edges = Vec::new();
        for idx in 0..29_usize {
            edges.push(PlaceEdge::new(idx, idx + 1, true));
        }
        for idx in 0..20_usize {
            edges.push(PlaceEdge::new(idx, (idx + 6).min(29), true));
        }

        let origins = layout_layered(&items, &edges, FlowDirection::Down, 44.0, 64.0, None, true);
        let (w, _) = bounding_size(&items, &origins);
        assert!(
            w < 750.0,
            "30-node chain with 20 skip edges spread too wide: {w}"
        );
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                let overlap_x = origins[i].x < origins[j].x + items[j].width - 1e-3
                    && origins[j].x < origins[i].x + items[i].width - 1e-3;
                let overlap_y = origins[i].y < origins[j].y + items[j].height - 1e-3
                    && origins[j].y < origins[i].y + items[i].height - 1e-3;
                assert!(
                    !(overlap_x && overlap_y),
                    "pair ({i}, {j}) overlapped in deep skip chain"
                );
            }
        }
    }

    #[test]
    fn virtual_boundary_anchors_do_not_create_container_staircase() {
        let items = vec![
            box_item(2000.0, 3000.0),
            box_item(2000.0, 2000.0),
            box_item(1.0, 1.0),
            box_item(1.0, 1.0),
            box_item(1.0, 1.0),
            box_item(1.0, 1.0),
        ];
        let edges = vec![
            PlaceEdge::new(0, 1, true),
            PlaceEdge::new(2, 0, true),
            PlaceEdge::new(0, 3, true),
            PlaceEdge::new(4, 1, true),
            PlaceEdge::new(1, 5, true),
        ];

        let down = layout_layered(&items, &edges, FlowDirection::Down, 44.0, 64.0, None, true);
        let down_cx0 = down[0].x + items[0].width * 0.5;
        let down_cx1 = down[1].x + items[1].width * 0.5;
        assert!(
            (down_cx0 - down_cx1).abs() < 1.0,
            "containers drifted horizontally in Down flow: {:?}",
            &down[..2]
        );

        let right = layout_layered(&items, &edges, FlowDirection::Right, 44.0, 64.0, None, true);
        let right_cy0 = right[0].y + items[0].height * 0.5;
        let right_cy1 = right[1].y + items[1].height * 0.5;
        assert!(
            (right_cy0 - right_cy1).abs() < 1.0,
            "containers drifted vertically in Right flow: {:?}",
            &right[..2]
        );
    }
}
