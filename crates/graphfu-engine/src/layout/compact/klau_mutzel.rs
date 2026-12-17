//! Segment-level Klau-Mutzel orthogonal compaction over routed diagrams.
//!
//! After initial placement and orthogonal routing, [`compact_routed_layout`] treats both nodes
//! (leaf boxes, container perimeters, and container header strips) and routed orthogonal edge
//! segments as constrained geometric items along X and Y independently. Each axis pass builds an
//! acyclic visibility + containment + segment-length constraint DAG where the original coordinates
//! are always feasible, solves longest-path bounds to minimize span, and applies L1-median wire
//! shortening sweeps while preserving port attachments, container borders, and arrow runs.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ir::{ContainerSpec, GraphDocument, NodeShape, Point, Rect};
use crate::layout::routing::{
    MIN_ARROW_RUN, clear_header_lanes, container_header_obstacle, enforce_min_arrow_runs,
    place_edge_labels, simplify_orthogonal_polyline,
};
use crate::layout::sizing::estimate_text_box;
use crate::layout::{EdgeLayout, LayoutConfig, NodeLayout, PortLayout};

/// Maximum nodes supported by the quadratic visibility sweep before skipping compaction.
const MAX_COMPACT_NODES: usize = 600;
/// Minimum clearance between parallel edge segments from distinct edges (above near-parallel 8px).
const DISTINCT_EDGE_TRACK_GAP: f64 = 10.0;
/// Minimum clearance between parallel segments of the same edge.
const SAME_EDGE_TRACK_GAP: f64 = 8.0;
/// Minimum clearance between an orthogonal wire run and an unrelated node or header box.
const WIRE_OBSTACLE_GAP: f64 = 10.0;
/// Number of alternating Gauss-Seidel wire-tension sweeps per axis.
const TENSION_SWEEPS: usize = 6;

/// Compact `nodes`, `ports`, and `edges` post-routing along X then Y.
///
/// Returns `None` when diagram mode is inactive, nodes are pinned, any polyline has non-orthogonal
/// segments, or either axis fails topological feasibility.
#[cfg(test)]
pub(crate) fn compact_routed_layout(
    doc: &GraphDocument,
    nodes: &[NodeLayout],
    ports: &[PortLayout],
    edges: &[EdgeLayout],
    config: &LayoutConfig,
) -> Option<(Vec<NodeLayout>, Vec<PortLayout>, Vec<EdgeLayout>)> {
    compact_routed_layout_axes(doc, nodes, ports, edges, config, &[true, false])
}

/// Compact `nodes`, `ports`, and `edges` post-routing along the specified sequence of axes
/// (`true` = X, `false` = Y).
pub(crate) fn compact_routed_layout_axes(
    doc: &GraphDocument,
    nodes: &[NodeLayout],
    ports: &[PortLayout],
    edges: &[EdgeLayout],
    config: &LayoutConfig,
    axes: &[bool],
) -> Option<(Vec<NodeLayout>, Vec<PortLayout>, Vec<EdgeLayout>)> {
    if doc.pinned_node_count() > 0
        || config.container_footer_height > 1e-6
        || config.container_header_height <= 1e-6
        || nodes.len() < 2
        || nodes.len() > MAX_COMPACT_NODES
        || !all_edges_orthogonal(edges)
    {
        return None;
    }

    let grid_ids = collect_grid_container_ids(doc);
    let mut work_nodes = nodes.to_vec();
    let mut work_ports = ports.to_vec();
    let mut work_edges = edges.to_vec();
    for e in &mut work_edges {
        if e.polyline.len() >= 2 {
            e.polyline = simplify_orthogonal_polyline(&e.polyline);
        }
    }

    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut changed = false;
    for &horizontal in axes {
        let axis_changed = compact_routed_axis(
            &mut work_nodes,
            &mut work_ports,
            &mut work_edges,
            &grid_ids,
            config,
            horizontal,
        );
        if axes.len() > 1 && axis_changed && horizontal {
            place_edge_labels(&work_nodes, &parent_of, &mut work_edges);
        }
        changed |= axis_changed;
    }
    if !changed {
        return None;
    }

    enforce_min_arrow_runs(&mut work_edges, &work_nodes, MIN_ARROW_RUN);
    clear_header_lanes(&mut work_edges, &work_nodes);
    place_edge_labels(&work_nodes, &parent_of, &mut work_edges);
    Some((work_nodes, work_ports, work_edges))
}

fn all_edges_orthogonal(edges: &[EdgeLayout]) -> bool {
    edges.iter().all(|edge| {
        edge.polyline.windows(2).all(|win| {
            let [a, b] = *win else { return true };
            (a.x - b.x).abs() <= 0.05 || (a.y - b.y).abs() <= 0.05
        })
    })
}

fn collect_grid_container_ids(doc: &GraphDocument) -> BTreeSet<String> {
    fn visit(c: &ContainerSpec, out: &mut BTreeSet<String>) {
        if c.grid.is_some() {
            out.insert(c.id.clone());
        }
        for sub in &c.containers {
            visit(sub, out);
        }
    }
    let mut out = BTreeSet::new();
    for c in &doc.containers {
        visit(c, &mut out);
    }
    out
}

#[derive(Clone, Copy)]
enum WallRole {
    Normal,
    ContainerMin,
    ContainerMax,
}

#[derive(Clone, Copy)]
struct VarSpec {
    orig: f64,
    extent: f64,
    role: WallRole,
}

#[derive(Clone, Copy)]
struct VarRef {
    var: usize,
    offset: f64,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn ensure_len(&mut self, len: usize) {
        while self.parent.len() < len {
            self.parent.push(self.parent.len());
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while let Some(&p) = self.parent.get(x) {
            if p == x {
                break;
            }
            let gp = self.parent.get(p).copied().unwrap_or(p);
            if let Some(slot) = self.parent.get_mut(x) {
                *slot = gp;
            }
            x = gp;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb
            && let Some(slot) = self.parent.get_mut(rb)
        {
            *slot = ra;
        }
    }
}

struct NodeVars {
    parent_idx: Vec<Option<usize>>,
    grid_root: Vec<Option<usize>>,
    min_var: Vec<usize>,
    max_var: Vec<usize>,
    vars: Vec<VarSpec>,
}

fn build_node_vars(
    nodes: &[NodeLayout],
    grid_ids: &BTreeSet<String>,
    horizontal: bool,
) -> NodeVars {
    let by_id: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let parent_idx: Vec<Option<usize>> = nodes
        .iter()
        .map(|n| {
            n.parent_id
                .as_deref()
                .and_then(|pid| by_id.get(pid).copied())
        })
        .collect();

    // Outermost grid container enclosing each node (or itself if it is an authored grid container).
    let mut grid_root = vec![None; nodes.len()];
    for i in 0..nodes.len() {
        let mut cur = Some(i);
        let mut outer_grid = None;
        for _ in 0..nodes.len() {
            let Some(c) = cur else {
                break;
            };
            if let Some(node) = nodes.get(c)
                && grid_ids.contains(&node.id)
            {
                outer_grid = Some(c);
            }
            cur = parent_idx.get(c).copied().flatten();
        }
        if let Some(slot) = grid_root.get_mut(i) {
            *slot = outer_grid;
        }
    }

    let mut vars = Vec::with_capacity(nodes.len().saturating_mul(2));
    let mut min_var = vec![0_usize; nodes.len()];
    let mut max_var = vec![0_usize; nodes.len()];
    let mut grid_group_var: BTreeMap<usize, usize> = BTreeMap::new();

    for (i, n) in nodes.iter().enumerate() {
        let (orig_lo, size) = axis_span(n.bbox, horizontal);
        if let Some(gr) = grid_root.get(i).copied().flatten() {
            let v = if let Some(&existing) = grid_group_var.get(&gr) {
                existing
            } else {
                let Some(gn) = nodes.get(gr) else {
                    continue;
                };
                let (g_lo, g_size) = axis_span(gn.bbox, horizontal);
                let idx = vars.len();
                vars.push(VarSpec {
                    orig: g_lo,
                    extent: g_size,
                    role: WallRole::Normal,
                });
                grid_group_var.insert(gr, idx);
                idx
            };
            if let (Some(sl_min), Some(sl_max)) = (min_var.get_mut(i), max_var.get_mut(i)) {
                *sl_min = v;
                *sl_max = v;
            }
        } else if n.is_container {
            let v_min = vars.len();
            vars.push(VarSpec {
                orig: orig_lo,
                extent: 0.0,
                role: WallRole::ContainerMin,
            });
            let v_max = vars.len();
            vars.push(VarSpec {
                orig: orig_lo + size,
                extent: 0.0,
                role: WallRole::ContainerMax,
            });
            if let (Some(sl_min), Some(sl_max)) = (min_var.get_mut(i), max_var.get_mut(i)) {
                *sl_min = v_min;
                *sl_max = v_max;
            }
        } else {
            let v = vars.len();
            vars.push(VarSpec {
                orig: orig_lo,
                extent: size,
                role: WallRole::Normal,
            });
            if let (Some(sl_min), Some(sl_max)) = (min_var.get_mut(i), max_var.get_mut(i)) {
                *sl_min = v;
                *sl_max = v;
            }
        }
    }

    NodeVars {
        parent_idx,
        grid_root,
        min_var,
        max_var,
        vars,
    }
}

struct AxisRun {
    edge_idx: usize,
    v_start: usize,
    v_end: usize,
    orig_coord: f64,
    cross_lo: f64,
    cross_hi: f64,
    var: usize,
    src_node: Option<usize>,
    dst_node: Option<usize>,
}

struct ParallelSeg {
    lo_ref: VarRef,
    hi_ref: VarRef,
    is_terminal: bool,
    min_label_len: f64,
}

struct EdgeAxisDecomp {
    runs: Vec<AxisRun>,
    parallel_segs: Vec<ParallelSeg>,
    start_endpoint_refs: Vec<Option<VarRef>>,
    end_endpoint_refs: Vec<Option<VarRef>>,
    incident_segs_for_var: Vec<Vec<(VarRef, VarRef)>>,
}

struct DecompCtx<'a> {
    nodes: &'a [NodeLayout],
    by_id: &'a BTreeMap<&'a str, usize>,
    nv: &'a mut NodeVars,
    uf: &'a mut UnionFind,
    horizontal: bool,
}

fn resolve_edge_vertex(
    ctx: &mut DecompCtx<'_>,
    runs: &[AxisRun],
    run_of_vertex: &[Vec<Option<usize>>],
    edge_idx: usize,
    pts: &[Point],
    vi: usize,
    owner_node: Option<usize>,
) -> Option<VarRef> {
    if let Some(r_idx) = run_of_vertex
        .get(edge_idx)
        .and_then(|row| row.get(vi))
        .copied()
        .flatten()
        && let Some(r) = runs.get(r_idx)
    {
        return Some(VarRef {
            var: r.var,
            offset: 0.0,
        });
    }
    let pv = pts.get(vi).copied()?;
    let o_idx = owner_node?;
    let owner = ctx.nodes.get(o_idx)?;
    let orig = pt_axis(pv, ctx.horizontal);
    let (node_lo, node_size) = axis_span(owner.bbox, ctx.horizontal);
    if !owner.is_container || ctx.nv.grid_root.get(o_idx).copied().flatten().is_some() {
        let v = *ctx.nv.min_var.get(o_idx)?;
        let base_orig = ctx.nv.vars.get(v)?.orig;
        Some(VarRef {
            var: v,
            offset: orig - base_orig,
        })
    } else if (orig - node_lo).abs() <= 1.5 {
        Some(VarRef {
            var: *ctx.nv.min_var.get(o_idx)?,
            offset: 0.0,
        })
    } else if (orig - (node_lo + node_size)).abs() <= 1.5 {
        Some(VarRef {
            var: *ctx.nv.max_var.get(o_idx)?,
            offset: 0.0,
        })
    } else {
        let v = ctx.nv.vars.len();
        ctx.nv.vars.push(VarSpec {
            orig,
            extent: 0.0,
            role: WallRole::Normal,
        });
        ctx.uf.ensure_len(ctx.nv.vars.len());
        Some(VarRef {
            var: v,
            offset: 0.0,
        })
    }
}

fn dist_sq_point_segment(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-9 {
        let px = p.x - a.x;
        let py = p.y - a.y;
        return px * px + py * py;
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = a.x + t * dx;
    let proj_y = a.y + t * dy;
    let ex = p.x - proj_x;
    let ey = p.y - proj_y;
    ex * ex + ey * ey
}

fn label_host_segment(edge: &EdgeLayout, horizontal: bool) -> Option<(usize, f64)> {
    let lbl = edge.label.as_deref()?;
    let lp = edge.label_pos?;
    if lbl.is_empty() || edge.polyline.len() < 2 {
        return None;
    }
    let mut best_seg = None;
    let mut best_dist = f64::INFINITY;
    for (s, win) in edge.polyline.windows(2).enumerate() {
        let [a, b] = *win else { continue };
        let d = dist_sq_point_segment(lp, a, b);
        if d < best_dist {
            best_dist = d;
            best_seg = Some(s);
        }
    }
    let seg_idx = best_seg?;
    let a = edge.polyline.get(seg_idx)?;
    let b = edge.polyline.get(seg_idx.saturating_add(1))?;
    let is_parallel = if horizontal {
        (a.y - b.y).abs() <= 0.05 && (a.x - b.x).abs() > 0.05
    } else {
        (a.x - b.x).abs() <= 0.05 && (a.y - b.y).abs() > 0.05
    };
    if !is_parallel {
        return None;
    }
    let (raw_w, raw_h) = estimate_text_box(lbl, 11.5);
    let min_len = if horizontal {
        raw_w + 14.0
    } else {
        raw_h + 12.0
    };
    Some((seg_idx, min_len))
}

fn collect_edge_runs(
    ctx: &mut DecompCtx<'_>,
    edge_idx: usize,
    edge: &EdgeLayout,
    runs: &mut Vec<AxisRun>,
    run_of_edge: &mut [Option<usize>],
) {
    let pts = &edge.polyline;
    let m = pts.len();
    let src_node = ctx.by_id.get(edge.source.node_id.as_str()).copied();
    let dst_node = ctx.by_id.get(edge.target.node_id.as_str()).copied();
    let is_perp_seg = |a: Point, b: Point| {
        if ctx.horizontal {
            (a.x - b.x).abs() <= 0.05
        } else {
            (a.y - b.y).abs() <= 0.05
        }
    };

    let mut k = 0_usize;
    while k.saturating_add(1) < m {
        let (Some(&p0), Some(&p1)) = (pts.get(k), pts.get(k.saturating_add(1))) else {
            break;
        };
        if !is_perp_seg(p0, p1) {
            k = k.saturating_add(1);
            continue;
        }
        let mut end_v = k.saturating_add(1);
        while end_v.saturating_add(1) < m {
            let (Some(&pa), Some(&pb)) = (pts.get(end_v), pts.get(end_v.saturating_add(1))) else {
                break;
            };
            if !is_perp_seg(pa, pb) {
                break;
            }
            end_v = end_v.saturating_add(1);
        }
        let orig_coord = pt_axis(p0, ctx.horizontal);
        let (mut cross_lo, mut cross_hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for vi in k..=end_v {
            if let Some(&pv) = pts.get(vi) {
                let c = pt_axis(pv, !ctx.horizontal);
                cross_lo = cross_lo.min(c);
                cross_hi = cross_hi.max(c);
            }
        }
        let run_idx = runs.len();
        let var = ctx.nv.vars.len();
        ctx.nv.vars.push(VarSpec {
            orig: orig_coord,
            extent: 0.0,
            role: WallRole::Normal,
        });
        ctx.uf.ensure_len(ctx.nv.vars.len());

        let merged_to_node = k == 0
            && src_node.is_some_and(|sn| {
                bind_run_to_endpoint(
                    ctx.nodes,
                    ctx.nv,
                    ctx.uf,
                    p0,
                    orig_coord,
                    sn,
                    edge.source.port_id.is_some(),
                    var,
                    ctx.horizontal,
                )
            });
        if (!merged_to_node || edge.target.port_id.is_some())
            && end_v == m.saturating_sub(1)
            && let Some(dn) = dst_node
            && let Some(&pend) = pts.get(m.saturating_sub(1))
        {
            let _ = bind_run_to_endpoint(
                ctx.nodes,
                ctx.nv,
                ctx.uf,
                pend,
                orig_coord,
                dn,
                edge.target.port_id.is_some(),
                var,
                ctx.horizontal,
            );
        }
        for vi in k..=end_v {
            if let Some(slot) = run_of_edge.get_mut(vi) {
                *slot = Some(run_idx);
            }
        }
        runs.push(AxisRun {
            edge_idx,
            v_start: k,
            v_end: end_v,
            orig_coord,
            cross_lo,
            cross_hi,
            var,
            src_node,
            dst_node,
        });
        k = end_v.saturating_add(1);
    }
}

fn decompose_edges_along_axis(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    nv: &mut NodeVars,
    uf: &mut UnionFind,
    horizontal: bool,
) -> EdgeAxisDecomp {
    let by_id: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let mut runs = Vec::new();
    let mut parallel_segs = Vec::new();
    let mut start_endpoint_refs = vec![None; edges.len()];
    let mut end_endpoint_refs = vec![None; edges.len()];
    let mut run_of_vertex: Vec<Vec<Option<usize>>> =
        edges.iter().map(|e| vec![None; e.polyline.len()]).collect();
    let mut ctx = DecompCtx {
        nodes,
        by_id: &by_id,
        nv,
        uf,
        horizontal,
    };

    for (edge_idx, edge) in edges.iter().enumerate() {
        let pts = &edge.polyline;
        let m = pts.len();
        if m < 2 {
            continue;
        }
        if let Some(row) = run_of_vertex.get_mut(edge_idx) {
            collect_edge_runs(&mut ctx, edge_idx, edge, &mut runs, row);
        }
        let src_node = ctx.by_id.get(edge.source.node_id.as_str()).copied();
        let dst_node = ctx.by_id.get(edge.target.node_id.as_str()).copied();
        let ep0 = resolve_edge_vertex(&mut ctx, &runs, &run_of_vertex, edge_idx, pts, 0, src_node);
        let ep1 = resolve_edge_vertex(
            &mut ctx,
            &runs,
            &run_of_vertex,
            edge_idx,
            pts,
            m.saturating_sub(1),
            dst_node,
        );
        if let Some(slot) = start_endpoint_refs.get_mut(edge_idx) {
            *slot = ep0;
        }
        if let Some(slot) = end_endpoint_refs.get_mut(edge_idx) {
            *slot = ep1;
        }

        let host_label = label_host_segment(edge, horizontal);
        for s in 0..m.saturating_sub(1) {
            let (Some(&a), Some(&b)) = (pts.get(s), pts.get(s.saturating_add(1))) else {
                continue;
            };
            let is_perp = if horizontal {
                (a.x - b.x).abs() <= 0.05
            } else {
                (a.y - b.y).abs() <= 0.05
            };
            if is_perp {
                continue;
            }
            let ra = if s == 0 {
                ep0
            } else {
                resolve_edge_vertex(&mut ctx, &runs, &run_of_vertex, edge_idx, pts, s, None)
            };
            let rb = if s.saturating_add(1) == m.saturating_sub(1) {
                ep1
            } else {
                resolve_edge_vertex(
                    &mut ctx,
                    &runs,
                    &run_of_vertex,
                    edge_idx,
                    pts,
                    s.saturating_add(1),
                    None,
                )
            };
            let (Some(va), Some(vb)) = (ra, rb) else {
                continue;
            };
            let ca = pt_axis(a, horizontal);
            let cb = pt_axis(b, horizontal);
            let (lo_ref, hi_ref) = if ca <= cb { (va, vb) } else { (vb, va) };
            let is_terminal = (s == 0 && edge.bidirectional)
                || (s.saturating_add(1) == m.saturating_sub(1) && edge.directed);
            let min_label_len = match host_label {
                Some((seg_idx, len)) if seg_idx == s => len,
                _ => 0.0,
            };
            parallel_segs.push(ParallelSeg {
                lo_ref,
                hi_ref,
                is_terminal,
                min_label_len,
            });
        }
    }

    let mut incident_segs_for_var = vec![Vec::new(); ctx.nv.vars.len()];
    for seg in &parallel_segs {
        if let Some(list) = incident_segs_for_var.get_mut(seg.lo_ref.var) {
            list.push((seg.lo_ref, seg.hi_ref));
        }
        if let Some(list) = incident_segs_for_var.get_mut(seg.hi_ref.var) {
            list.push((seg.hi_ref, seg.lo_ref));
        }
    }

    EdgeAxisDecomp {
        runs,
        parallel_segs,
        start_endpoint_refs,
        end_endpoint_refs,
        incident_segs_for_var,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "attaching a terminal perpendicular run checks shape, explicit port, and bbox face"
)]
fn bind_run_to_endpoint(
    nodes: &[NodeLayout],
    nv: &NodeVars,
    uf: &mut UnionFind,
    pt: Point,
    run_coord: f64,
    node_idx: usize,
    has_port_id: bool,
    run_var: usize,
    horizontal: bool,
) -> bool {
    let Some(owner) = nodes.get(node_idx) else {
        return false;
    };
    let (lo, size) = axis_span(owner.bbox, horizontal);
    if run_coord < lo - 1.5 || run_coord > lo + size + 1.5 {
        return false;
    }
    let cross_pt = pt_axis(pt, !horizontal);
    let (cross_lo, cross_size) = axis_span(owner.bbox, !horizontal);
    let on_perp_face =
        (cross_pt - cross_lo).abs() <= 1.5 || (cross_pt - (cross_lo + cross_size)).abs() <= 1.5;
    if !on_perp_face {
        return false;
    }
    let is_rect_like = matches!(
        owner.shape,
        NodeShape::Rectangle | NodeShape::SqlTable | NodeShape::Class
    );
    if !has_port_id && (owner.is_container || is_rect_like) {
        return false;
    }
    if (!owner.is_container || nv.grid_root.get(node_idx).copied().flatten().is_some())
        && let Some(&node_var) = nv.min_var.get(node_idx)
    {
        uf.union(node_var, run_var);
        return true;
    }
    false
}

struct GroupInfo {
    var_to_group: Vec<usize>,
    group_orig: Vec<f64>,
    var_offset: Vec<f64>,
    group_extent: Vec<f64>,
    group_role: Vec<WallRole>,
    group_edges_targets: Vec<Vec<(f64, usize, f64)>>,
}

fn finalize_groups(nv: &NodeVars, decomp: &EdgeAxisDecomp, uf: &mut UnionFind) -> GroupInfo {
    let n_vars = nv.vars.len();
    let mut root_to_group: BTreeMap<usize, usize> = BTreeMap::new();
    let mut var_to_group = vec![0_usize; n_vars];
    let mut members: Vec<Vec<usize>> = Vec::new();
    for v in 0..n_vars {
        let r = uf.find(v);
        let g = if let Some(&existing) = root_to_group.get(&r) {
            existing
        } else {
            let idx = members.len();
            root_to_group.insert(r, idx);
            members.push(Vec::new());
            idx
        };
        if let Some(slot) = var_to_group.get_mut(v) {
            *slot = g;
        }
        if let Some(m) = members.get_mut(g) {
            m.push(v);
        }
    }

    let n_groups = members.len();
    let mut group_orig = vec![0.0_f64; n_groups];
    let mut var_offset = vec![0.0_f64; n_vars];
    let mut group_extent = vec![0.0_f64; n_groups];
    let mut group_role = vec![WallRole::Normal; n_groups];

    for (g, mems) in members.iter().enumerate() {
        let base_orig = mems
            .iter()
            .filter_map(|&v| nv.vars.get(v).map(|s| s.orig))
            .fold(f64::INFINITY, f64::min);
        if let Some(slot) = group_orig.get_mut(g) {
            *slot = base_orig;
        }
        let mut ext = 0.0_f64;
        for &v in mems {
            if let Some(spec) = nv.vars.get(v) {
                let off = spec.orig - base_orig;
                if let Some(oslot) = var_offset.get_mut(v) {
                    *oslot = off;
                }
                ext = ext.max(off + spec.extent);
                if mems.len() == 1
                    && let Some(rslot) = group_role.get_mut(g)
                {
                    *rslot = spec.role;
                }
            }
        }
        if let Some(eslot) = group_extent.get_mut(g) {
            *eslot = ext;
        }
    }

    let mut group_edges_targets = vec![Vec::new(); n_groups];
    for (v, links) in decomp.incident_segs_for_var.iter().enumerate() {
        let Some(&g) = var_to_group.get(v) else {
            continue;
        };
        let Some(&v_off) = var_offset.get(v) else {
            continue;
        };
        for &(self_ref, peer_ref) in links {
            let Some(&pg) = var_to_group.get(peer_ref.var) else {
                continue;
            };
            if pg == g {
                continue;
            }
            let Some(&p_off) = var_offset.get(peer_ref.var) else {
                continue;
            };
            if let Some(list) = group_edges_targets.get_mut(g) {
                list.push((v_off + self_ref.offset, pg, p_off + peer_ref.offset));
            }
        }
    }

    GroupInfo {
        var_to_group,
        group_orig,
        var_offset,
        group_extent,
        group_role,
        group_edges_targets,
    }
}

struct DagBuilder {
    n_groups: usize,
    edge_map: BTreeMap<(usize, usize), f64>,
}

impl DagBuilder {
    const fn new(n_groups: usize) -> Self {
        Self {
            n_groups,
            edge_map: BTreeMap::new(),
        }
    }

    fn add_diff(&mut self, gi: &GroupInfo, a: VarRef, b: VarRef, min_gap: f64) {
        let (Some(&ga), Some(&gb)) = (gi.var_to_group.get(a.var), gi.var_to_group.get(b.var))
        else {
            return;
        };
        if ga == gb {
            return;
        }
        let (Some(&oa), Some(&ob), Some(&orig_a), Some(&orig_b)) = (
            gi.var_offset.get(a.var),
            gi.var_offset.get(b.var),
            gi.group_orig.get(ga),
            gi.group_orig.get(gb),
        ) else {
            return;
        };
        let total_a = oa + a.offset;
        let total_b = ob + b.offset;
        let cur_gap = (orig_b + total_b) - (orig_a + total_a);
        if cur_gap < -1e-4 {
            return;
        }
        // Negative cur_gap (up to -1e-4) keeps exact original slack; non-negative clamps down to min_gap.
        let clamped_gap = if cur_gap < 0.0 {
            cur_gap
        } else {
            cur_gap.min(min_gap.max(0.0))
        };
        let d = clamped_gap + total_a - total_b;
        self.edge_map
            .entry((ga, gb))
            .and_modify(|cur| *cur = cur.max(d))
            .or_insert(d);
    }

    fn into_adj(self) -> Vec<Vec<(usize, f64)>> {
        let mut adj = vec![Vec::new(); self.n_groups];
        for ((u, v), d) in self.edge_map {
            if let Some(list) = adj.get_mut(u) {
                list.push((v, d));
            }
        }
        adj
    }
}

struct SolidItem {
    lo: f64,
    hi: f64,
    cross_lo: f64,
    cross_hi: f64,
    vref: VarRef,
    extent: f64,
    group: usize,
    is_opaque: bool,
    node_idx: Option<usize>,
    edge_idx: Option<usize>,
    is_container_wall: bool,
}

struct AxisProblem<'a> {
    nodes: &'a [NodeLayout],
    edges: &'a [EdgeLayout],
    edge_src_idx: &'a [Option<usize>],
    edge_dst_idx: &'a [Option<usize>],
    nv: &'a NodeVars,
    decomp: &'a EdgeAxisDecomp,
    gi: &'a GroupInfo,
    config: &'a LayoutConfig,
    horizontal: bool,
}

fn add_structural_constraints(prob: &AxisProblem<'_>, dag: &mut DagBuilder) {
    let nodes = prob.nodes;
    let nv = prob.nv;
    let gi = prob.gi;

    let mut header_bottoms = vec![0.0_f64; nodes.len()];
    let mut header_widths = vec![0.0_f64; nodes.len()];
    for (ci, node) in nodes.iter().enumerate() {
        if node.is_container
            && nv.grid_root.get(ci).copied().flatten().is_none()
            && let Some(hdr) = container_header_obstacle(node)
        {
            if let Some(wslot) = header_widths.get_mut(ci) {
                *wslot = (8.0 + hdr.width + 8.0).min(node.bbox.width);
            }
            if let Some(bslot) = header_bottoms.get_mut(ci) {
                *bslot = (hdr.bottom() - node.bbox.y).min(node.bbox.height);
            }
        }
    }

    add_containment_constraints(prob, &header_bottoms, &header_widths, dag);
    add_endpoint_face_constraints(prob, dag);
    add_run_wall_constraints(prob, &header_bottoms, dag);

    for seg in &prob.decomp.parallel_segs {
        let base_min = if seg.is_terminal {
            MIN_ARROW_RUN + 2.0
        } else {
            6.0
        };
        let min_len = base_min.max(seg.min_label_len);
        dag.add_diff(gi, seg.lo_ref, seg.hi_ref, min_len);
    }
}

fn add_endpoint_face_constraints(prob: &AxisProblem<'_>, dag: &mut DagBuilder) {
    let (nodes, nv, gi, horizontal) = (prob.nodes, prob.nv, prob.gi, prob.horizontal);
    for run in &prob.decomp.runs {
        let Some(edge) = prob.edges.get(run.edge_idx) else {
            continue;
        };
        let r_ref = VarRef {
            var: run.var,
            offset: 0.0,
        };
        let pts = &edge.polyline;
        let checks = [
            (run.v_start == 0).then_some((0_usize, run.src_node)),
            (run.v_end.saturating_add(1) == pts.len())
                .then_some((pts.len().saturating_sub(1), run.dst_node)),
        ];
        for (vi, opt_ni) in checks.into_iter().flatten() {
            let Some(ni) = opt_ni else { continue };
            let (Some(&pt), Some(owner)) = (pts.get(vi), nodes.get(ni)) else {
                continue;
            };
            let (lo, size) = axis_span(owner.bbox, horizontal);
            if run.orig_coord < lo - 1.5 || run.orig_coord > lo + size + 1.5 {
                continue;
            }
            let cross_pt = pt_axis(pt, !horizontal);
            let (cross_lo, cross_size) = axis_span(owner.bbox, !horizontal);
            let on_perp_face = (cross_pt - cross_lo).abs() <= 1.5
                || (cross_pt - (cross_lo + cross_size)).abs() <= 1.5;
            if !on_perp_face {
                continue;
            }
            let (Some(&n_min), Some(&n_max)) = (nv.min_var.get(ni), nv.max_var.get(ni)) else {
                continue;
            };
            let (min_ref, max_ref) =
                if owner.is_container && nv.grid_root.get(ni).copied().flatten().is_none() {
                    (
                        VarRef {
                            var: n_min,
                            offset: 0.0,
                        },
                        VarRef {
                            var: n_max,
                            offset: 0.0,
                        },
                    )
                } else {
                    let base = nv.vars.get(n_min).map_or(lo, |s| s.orig);
                    let off = lo - base;
                    (
                        VarRef {
                            var: n_min,
                            offset: off,
                        },
                        VarRef {
                            var: n_min,
                            offset: off + size,
                        },
                    )
                };
            dag.add_diff(gi, min_ref, r_ref, 8.0);
            dag.add_diff(gi, r_ref, max_ref, 8.0);
        }
    }
}

fn add_containment_constraints(
    prob: &AxisProblem<'_>,
    header_bottoms: &[f64],
    header_widths: &[f64],
    dag: &mut DagBuilder,
) {
    let (nodes, nv, gi, horizontal) = (prob.nodes, prob.nv, prob.gi, prob.horizontal);
    for (ci, node) in nodes.iter().enumerate() {
        if !node.is_container || nv.grid_root.get(ci).copied().flatten().is_some() {
            continue;
        }
        let (Some(&c_min), Some(&c_max)) = (nv.min_var.get(ci), nv.max_var.get(ci)) else {
            continue;
        };
        let c_lo_ref = VarRef {
            var: c_min,
            offset: 0.0,
        };
        let c_hi_ref = VarRef {
            var: c_max,
            offset: 0.0,
        };
        let min_span = if horizontal {
            120.0_f64.max(header_widths.get(ci).copied().unwrap_or(0.0))
        } else {
            76.0_f64.max(header_bottoms.get(ci).copied().unwrap_or(0.0) + 12.0)
        };
        dag.add_diff(gi, c_lo_ref, c_hi_ref, min_span);

        let target_lo_pad = if horizontal {
            prob.config.container_padding.min(18.0)
        } else {
            let hdr_rel = header_bottoms.get(ci).copied().unwrap_or(10.0);
            (hdr_rel + 8.0).max(10.0)
        };
        let target_hi_pad = prob.config.container_padding.min(18.0);
        for (ki, child) in nodes.iter().enumerate() {
            if nv.parent_idx.get(ki).copied().flatten() != Some(ci) {
                continue;
            }
            let (Some(&k_min), Some(&k_max)) = (nv.min_var.get(ki), nv.max_var.get(ki)) else {
                continue;
            };
            let (_, k_ext) = axis_span(child.bbox, horizontal);
            let k_lo_ref = VarRef {
                var: k_min,
                offset: 0.0,
            };
            let k_hi_ref =
                if child.is_container && nv.grid_root.get(ki).copied().flatten().is_none() {
                    VarRef {
                        var: k_max,
                        offset: 0.0,
                    }
                } else {
                    let k_off = nv
                        .vars
                        .get(k_min)
                        .map_or(0.0, |s| axis_span(child.bbox, horizontal).0 - s.orig);
                    VarRef {
                        var: k_min,
                        offset: k_off + k_ext,
                    }
                };
            dag.add_diff(gi, c_lo_ref, k_lo_ref, target_lo_pad);
            dag.add_diff(gi, k_hi_ref, c_hi_ref, target_hi_pad);
        }
    }
}

fn add_run_wall_constraints(prob: &AxisProblem<'_>, header_bottoms: &[f64], dag: &mut DagBuilder) {
    let (nodes, nv, gi, horizontal) = (prob.nodes, prob.nv, prob.gi, prob.horizontal);

    for run in &prob.decomp.runs {
        let r_ref = VarRef {
            var: run.var,
            offset: 0.0,
        };

        for (ci, cont) in nodes.iter().enumerate() {
            if !cont.is_container || nv.grid_root.get(ci).copied().flatten().is_some() {
                continue;
            }
            let (cont_lo, cont_size) = axis_span(cont.bbox, horizontal);
            let (cross_orig, cross_span) = axis_span(cont.bbox, !horizontal);
            if run.cross_hi <= cross_orig - 2.0 || run.cross_lo >= cross_orig + cross_span + 2.0 {
                continue;
            }
            let (Some(&c_min), Some(&c_max)) = (nv.min_var.get(ci), nv.max_var.get(ci)) else {
                continue;
            };
            let encloses_src = run
                .src_node
                .is_some_and(|s| is_descendant_or_self(&nv.parent_idx, s, ci));
            let encloses_dst = run
                .dst_node
                .is_some_and(|d| is_descendant_or_self(&nv.parent_idx, d, ci));
            if run.orig_coord < cont_lo - 0.5 {
                dag.add_diff(
                    gi,
                    r_ref,
                    VarRef {
                        var: c_min,
                        offset: 0.0,
                    },
                    WIRE_OBSTACLE_GAP,
                );
            } else if run.orig_coord > cont_lo + cont_size + 0.5 {
                dag.add_diff(
                    gi,
                    VarRef {
                        var: c_max,
                        offset: 0.0,
                    },
                    r_ref,
                    WIRE_OBSTACLE_GAP,
                );
            } else if encloses_src || encloses_dst {
                let lo_pad = if horizontal {
                    8.0
                } else {
                    header_bottoms.get(ci).copied().unwrap_or(10.0) + 6.0
                };
                dag.add_diff(
                    gi,
                    VarRef {
                        var: c_min,
                        offset: 0.0,
                    },
                    r_ref,
                    lo_pad,
                );
                dag.add_diff(
                    gi,
                    r_ref,
                    VarRef {
                        var: c_max,
                        offset: 0.0,
                    },
                    8.0,
                );
            }
        }
    }

    for edge_idx in 0..prob.edges.len() {
        for (ep_idx, opt_ref) in [
            (
                prob.edge_src_idx.get(edge_idx).copied().flatten(),
                prob.decomp
                    .start_endpoint_refs
                    .get(edge_idx)
                    .copied()
                    .flatten(),
            ),
            (
                prob.edge_dst_idx.get(edge_idx).copied().flatten(),
                prob.decomp
                    .end_endpoint_refs
                    .get(edge_idx)
                    .copied()
                    .flatten(),
            ),
        ] {
            let (Some(ci), Some(vref)) = (ep_idx, opt_ref) else {
                continue;
            };
            let Some(cont) = nodes.get(ci) else { continue };
            if !cont.is_container || nv.grid_root.get(ci).copied().flatten().is_some() {
                continue;
            }
            let (Some(&c_min), Some(&c_max)) = (nv.min_var.get(ci), nv.max_var.get(ci)) else {
                continue;
            };
            dag.add_diff(
                gi,
                VarRef {
                    var: c_min,
                    offset: 0.0,
                },
                vref,
                10.0,
            );
            dag.add_diff(
                gi,
                vref,
                VarRef {
                    var: c_max,
                    offset: 0.0,
                },
                10.0,
            );
        }
    }
}

fn collect_solid_items(prob: &AxisProblem<'_>) -> Vec<SolidItem> {
    let (nodes, nv, gi, horizontal) = (prob.nodes, prob.nv, prob.gi, prob.horizontal);
    let mut items = Vec::with_capacity(
        nodes
            .len()
            .saturating_mul(2)
            .saturating_add(prob.decomp.runs.len()),
    );
    for (ni, n) in nodes.iter().enumerate() {
        let (lo, size) = axis_span(n.bbox, horizontal);
        let (cross_orig, cross_span) = axis_span(n.bbox, !horizontal);
        let (Some(&min_v), Some(&max_v)) = (nv.min_var.get(ni), nv.max_var.get(ni)) else {
            continue;
        };
        let is_grid = nv.grid_root.get(ni).copied().flatten().is_some();
        if n.is_container && !is_grid {
            if let (Some(&g_min), Some(&g_max)) =
                (gi.var_to_group.get(min_v), gi.var_to_group.get(max_v))
            {
                items.push(SolidItem {
                    lo,
                    hi: lo,
                    cross_lo: cross_orig,
                    cross_hi: cross_orig + cross_span,
                    vref: VarRef {
                        var: min_v,
                        offset: 0.0,
                    },
                    extent: 0.0,
                    group: g_min,
                    is_opaque: false,
                    node_idx: Some(ni),
                    edge_idx: None,
                    is_container_wall: true,
                });
                items.push(SolidItem {
                    lo: lo + size,
                    hi: lo + size,
                    cross_lo: cross_orig,
                    cross_hi: cross_orig + cross_span,
                    vref: VarRef {
                        var: max_v,
                        offset: 0.0,
                    },
                    extent: 0.0,
                    group: g_max,
                    is_opaque: false,
                    node_idx: Some(ni),
                    edge_idx: None,
                    is_container_wall: true,
                });
            }
            if let Some(hdr) = container_header_obstacle(n)
                && let Some(&g_min) = gi.var_to_group.get(min_v)
            {
                let (hdr_origin, hdr_len) = axis_span(hdr, horizontal);
                let (hdr_cross_orig, hdr_cross_len) = axis_span(hdr, !horizontal);
                items.push(SolidItem {
                    lo: hdr_origin,
                    hi: hdr_origin + hdr_len,
                    cross_lo: hdr_cross_orig,
                    cross_hi: hdr_cross_orig + hdr_cross_len,
                    vref: VarRef {
                        var: min_v,
                        offset: hdr_origin - lo,
                    },
                    extent: hdr_len,
                    group: g_min,
                    is_opaque: false,
                    node_idx: Some(ni),
                    edge_idx: None,
                    is_container_wall: true,
                });
            }
        } else {
            let Some(&g) = gi.var_to_group.get(min_v) else {
                continue;
            };
            let base = nv.vars.get(min_v).map_or(lo, |s| s.orig);
            items.push(SolidItem {
                lo,
                hi: lo + size,
                cross_lo: cross_orig,
                cross_hi: cross_orig + cross_span,
                vref: VarRef {
                    var: min_v,
                    offset: lo - base,
                },
                extent: size,
                group: g,
                is_opaque: true,
                node_idx: Some(ni),
                edge_idx: None,
                is_container_wall: false,
            });
        }
    }

    for run in &prob.decomp.runs {
        if let Some(&g) = gi.var_to_group.get(run.var) {
            items.push(SolidItem {
                lo: run.orig_coord,
                hi: run.orig_coord,
                cross_lo: run.cross_lo,
                cross_hi: run.cross_hi,
                vref: VarRef {
                    var: run.var,
                    offset: 0.0,
                },
                extent: 0.0,
                group: g,
                is_opaque: false,
                node_idx: None,
                edge_idx: Some(run.edge_idx),
                is_container_wall: false,
            });
            push_run_label_item(prob, run, g, &mut items);
        }
    }

    items.sort_by(|a, b| {
        a.lo.total_cmp(&b.lo)
            .then_with(|| a.hi.total_cmp(&b.hi))
            .then_with(|| a.cross_lo.total_cmp(&b.cross_lo))
    });
    items
}

fn push_run_label_item(
    prob: &AxisProblem<'_>,
    run: &AxisRun,
    group: usize,
    items: &mut Vec<SolidItem>,
) {
    let Some(edge) = prob.edges.get(run.edge_idx) else {
        return;
    };
    let (Some(lbl), Some(lp)) = (edge.label.as_deref(), edge.label_pos) else {
        return;
    };
    if lbl.is_empty() || edge.polyline.len() < 2 {
        return;
    }
    let mut best_seg = None;
    let mut best_dist = f64::INFINITY;
    for (s, win) in edge.polyline.windows(2).enumerate() {
        let [a, b] = *win else { continue };
        let d = dist_sq_point_segment(lp, a, b);
        if d < best_dist {
            best_dist = d;
            best_seg = Some(s);
        }
    }
    let Some(seg_idx) = best_seg else {
        return;
    };
    if seg_idx < run.v_start || seg_idx >= run.v_end {
        return;
    }
    let (raw_w, raw_h) = estimate_text_box(lbl, 11.5);
    let (axis_half, cross_half) = if prob.horizontal {
        (raw_w * 0.5 + 6.0, raw_h * 0.5 + 4.0)
    } else {
        (raw_h * 0.5 + 6.0, raw_w * 0.5 + 4.0)
    };
    let lp_axis = pt_axis(lp, prob.horizontal);
    let lp_cross = pt_axis(lp, !prob.horizontal);
    items.push(SolidItem {
        lo: lp_axis - axis_half,
        hi: lp_axis + axis_half,
        cross_lo: lp_cross - cross_half,
        cross_hi: lp_cross + cross_half,
        vref: VarRef {
            var: run.var,
            offset: (lp_axis - axis_half) - run.orig_coord,
        },
        extent: axis_half * 2.0,
        group,
        is_opaque: false,
        node_idx: None,
        edge_idx: Some(run.edge_idx),
        is_container_wall: false,
    });
}

fn add_visibility_constraints(prob: &AxisProblem<'_>, dag: &mut DagBuilder) {
    let items = collect_solid_items(prob);
    let node_gap = if prob.config.pack_blocks {
        (prob.config.node_spacing * 0.5).max(20.0)
    } else {
        prob.config.node_spacing
    };

    let mut occluders: Vec<(f64, f64)> = Vec::new();
    let mut wire_occluders: Vec<(f64, f64)> = Vec::new();
    for (i, a) in items.iter().enumerate() {
        occluders.clear();
        wire_occluders.clear();
        for b in items.iter().skip(i.saturating_add(1)) {
            if b.lo < a.hi - 0.05 || b.group == a.group {
                continue;
            }
            if b.cross_hi <= a.cross_lo - 2.0 || b.cross_lo >= a.cross_hi + 2.0 {
                continue;
            }
            if should_skip_pair(
                a,
                b,
                prob.nodes,
                prob.edge_src_idx,
                prob.edge_dst_idx,
                &prob.nv.parent_idx,
            ) {
                continue;
            }
            let ov_lo = b.cross_lo.max(a.cross_lo);
            let ov_hi = b.cross_hi.min(a.cross_hi);
            if !occluders.is_empty() && interval_covered(&occluders, ov_lo, ov_hi) {
                if interval_covered(&occluders, a.cross_lo, a.cross_hi) {
                    break;
                }
                continue;
            }
            let is_distinct_wire_pair = a.extent <= 0.01
                && b.extent <= 0.01
                && matches!(
                    (a.edge_idx, b.edge_idx),
                    (Some(ea), Some(eb)) if ea != eb && b.lo >= a.hi + DISTINCT_EDGE_TRACK_GAP - 0.05
                );
            if is_distinct_wire_pair
                && !wire_occluders.is_empty()
                && wire_interval_covered(&wire_occluders, ov_lo, ov_hi)
            {
                if wire_interval_covered(&wire_occluders, a.cross_lo, a.cross_hi) {
                    break;
                }
                continue;
            }
            let sep = pair_separation(a, b, node_gap);
            dag.add_diff(
                prob.gi,
                VarRef {
                    var: a.vref.var,
                    offset: a.vref.offset + a.extent,
                },
                b.vref,
                sep,
            );
            if b.is_opaque {
                insert_occluder(&mut occluders, ov_lo, ov_hi);
            } else if is_distinct_wire_pair {
                insert_wire_occluder(&mut wire_occluders, ov_lo, ov_hi);
            }
        }
    }
}

fn should_skip_pair(
    a: &SolidItem,
    b: &SolidItem,
    nodes: &[NodeLayout],
    edge_src_idx: &[Option<usize>],
    edge_dst_idx: &[Option<usize>],
    parent_idx: &[Option<usize>],
) -> bool {
    if let (Some(na), Some(nb)) = (a.node_idx, b.node_idx) {
        if na == nb
            || is_descendant_or_self(parent_idx, na, nb)
            || is_descendant_or_self(parent_idx, nb, na)
        {
            return true;
        }
        return false;
    }
    let check_node_edge = |ni: usize, ei: usize| -> bool {
        let Some(node) = nodes.get(ni) else {
            return false;
        };
        let src_i = edge_src_idx.get(ei).copied().flatten();
        let dst_i = edge_dst_idx.get(ei).copied().flatten();
        if src_i == Some(ni) || dst_i == Some(ni) {
            return true;
        }
        if !node.is_container {
            return false;
        }
        src_i.is_some_and(|s| is_descendant_or_self(parent_idx, s, ni))
            || dst_i.is_some_and(|d| is_descendant_or_self(parent_idx, d, ni))
    };
    if let (Some(na), Some(eb)) = (a.node_idx, b.edge_idx) {
        return check_node_edge(na, eb);
    }
    if let (Some(ea), Some(nb)) = (a.edge_idx, b.node_idx) {
        return check_node_edge(nb, ea);
    }
    false
}

const fn pair_separation(a: &SolidItem, b: &SolidItem, node_gap: f64) -> f64 {
    match (a.edge_idx, b.edge_idx) {
        (Some(ea), Some(eb)) => {
            if ea == eb {
                SAME_EDGE_TRACK_GAP
            } else {
                DISTINCT_EDGE_TRACK_GAP
            }
        }
        (Some(_), None) | (None, Some(_)) => WIRE_OBSTACLE_GAP,
        (None, None) => {
            if a.is_container_wall || b.is_container_wall {
                node_gap.min(28.0)
            } else {
                node_gap
            }
        }
    }
}

fn insert_occluder(list: &mut Vec<(f64, f64)>, lo: f64, hi: f64) {
    if hi <= lo {
        return;
    }
    list.push((lo, hi));
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut write = 0_usize;
    for read in 0..list.len() {
        let Some(&cur) = list.get(read) else { continue };
        if write == 0 {
            if let Some(slot) = list.get_mut(write) {
                *slot = cur;
            }
            write = write.saturating_add(1);
        } else if let Some(prev) = list.get_mut(write.saturating_sub(1)) {
            if cur.0 <= prev.1 + 0.5 {
                prev.1 = prev.1.max(cur.1);
            } else if let Some(slot) = list.get_mut(write) {
                *slot = cur;
                write = write.saturating_add(1);
            } else {
                write = write.saturating_add(1);
            }
        }
    }
    list.truncate(write);
}

fn insert_wire_occluder(list: &mut Vec<(f64, f64)>, lo: f64, hi: f64) {
    if hi <= lo {
        return;
    }
    list.push((lo, hi));
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut write = 0_usize;
    for read in 0..list.len() {
        let Some(&cur) = list.get(read) else { continue };
        if write == 0 {
            if let Some(slot) = list.get_mut(write) {
                *slot = cur;
            }
            write = write.saturating_add(1);
        } else if let Some(prev) = list.get_mut(write.saturating_sub(1)) {
            if cur.0 <= prev.1 - 1e-4 {
                prev.1 = prev.1.max(cur.1);
            } else if let Some(slot) = list.get_mut(write) {
                *slot = cur;
                write = write.saturating_add(1);
            } else {
                write = write.saturating_add(1);
            }
        }
    }
    list.truncate(write);
}

fn wire_interval_covered(list: &[(f64, f64)], lo: f64, hi: f64) -> bool {
    if hi <= lo {
        return true;
    }
    list.iter().any(|&(a, b)| a <= lo + 1e-4 && b >= hi - 1e-4)
}

fn interval_covered(list: &[(f64, f64)], lo: f64, hi: f64) -> bool {
    if hi <= lo {
        return true;
    }
    list.iter().any(|&(a, b)| a <= lo + 0.5 && b >= hi - 0.5)
}

fn solve_dag(gi: &GroupInfo, dag: DagBuilder) -> Option<Vec<f64>> {
    let n = gi.group_orig.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let adj = dag.into_adj();
    let mut rev: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for (u, edges) in adj.iter().enumerate() {
        for &(v, d) in edges {
            if let Some(r) = rev.get_mut(v) {
                r.push((u, d));
            }
        }
    }

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        gi.group_orig
            .get(a)
            .copied()
            .unwrap_or(0.0)
            .total_cmp(&gi.group_orig.get(b).copied().unwrap_or(0.0))
    });

    // Solve longest paths over the difference-constraint system via SPFA; orig potential proves
    // zero positive-weight cycles exist even with negative backward endpoint upper bounds.
    let mut lo = vec![0.0_f64; n];
    let mut queue: VecDeque<usize> = order.iter().copied().collect();
    let mut in_queue = vec![true; n];
    let max_pops = n.saturating_mul(64).max(10_000);
    let mut pops = 0_usize;
    while let Some(u) = queue.pop_front() {
        pops = pops.saturating_add(1);
        if pops > max_pops {
            return None;
        }
        if let Some(slot) = in_queue.get_mut(u) {
            *slot = false;
        }
        let u_lo = lo.get(u).copied().unwrap_or(0.0);
        for &(v, d) in adj.get(u).map_or(&[][..], Vec::as_slice) {
            let cand = u_lo + d;
            if let Some(slot) = lo.get_mut(v)
                && cand > *slot + 1e-9
            {
                *slot = cand;
                if let Some(iq) = in_queue.get_mut(v)
                    && !*iq
                {
                    *iq = true;
                    queue.push_back(v);
                }
            }
        }
    }

    let span = lo
        .iter()
        .zip(gi.group_extent.iter())
        .map(|(l, e)| l + e)
        .fold(0.0_f64, f64::max);

    let mut val = lo;
    let mut targets_scratch = Vec::new();
    for sweep in 0..TENSION_SWEEPS {
        let forward = sweep % 2 == 0;
        let iter: Box<dyn Iterator<Item = usize>> = if forward {
            Box::new(order.iter().copied())
        } else {
            Box::new(order.iter().rev().copied())
        };
        for u in iter {
            let mut lb = 0.0_f64;
            for &(p, d) in rev.get(u).map_or(&[][..], Vec::as_slice) {
                lb = lb.max(val.get(p).copied().unwrap_or(0.0) + d);
            }
            let ext = gi.group_extent.get(u).copied().unwrap_or(0.0);
            let mut ub = (span - ext).max(lb);
            for &(v, d) in adj.get(u).map_or(&[][..], Vec::as_slice) {
                ub = ub.min(val.get(v).copied().unwrap_or(span) - d);
            }
            let desired = match gi.group_role.get(u).copied().unwrap_or(WallRole::Normal) {
                WallRole::ContainerMin => ub.max(lb),
                WallRole::ContainerMax => lb,
                WallRole::Normal => {
                    targets_scratch.clear();
                    for &(u_off, pg, p_off) in
                        gi.group_edges_targets.get(u).map_or(&[][..], Vec::as_slice)
                    {
                        if let Some(&pv) = val.get(pg) {
                            targets_scratch.push(pv + p_off - u_off);
                        }
                    }
                    if targets_scratch.is_empty() {
                        lb
                    } else {
                        targets_scratch.sort_by(f64::total_cmp);
                        let mid = targets_scratch.len() / 2;
                        if targets_scratch.len() % 2 == 1 {
                            targets_scratch.get(mid).copied().unwrap_or(lb)
                        } else {
                            let a = targets_scratch
                                .get(mid.saturating_sub(1))
                                .copied()
                                .unwrap_or(lb);
                            let b = targets_scratch.get(mid).copied().unwrap_or(lb);
                            f64::midpoint(a, b)
                        }
                    }
                }
            };
            let clamped = if lb > ub { lb } else { desired.clamp(lb, ub) };
            if let Some(slot) = val.get_mut(u) {
                *slot = clamped;
            }
        }
    }

    for (u, edges) in adj.iter().enumerate() {
        let u_val = val.get(u).copied().unwrap_or(0.0);
        for &(v, d) in edges {
            let v_val = val.get(v).copied().unwrap_or(0.0);
            if v_val + 1e-3 < u_val + d {
                return None;
            }
        }
    }

    Some(val)
}

fn compact_routed_axis(
    nodes: &mut [NodeLayout],
    ports: &mut [PortLayout],
    edges: &mut [EdgeLayout],
    grid_ids: &BTreeSet<String>,
    config: &LayoutConfig,
    horizontal: bool,
) -> bool {
    let mut nv = build_node_vars(nodes, grid_ids, horizontal);
    let mut uf = UnionFind::new(nv.vars.len());
    let decomp = decompose_edges_along_axis(nodes, edges, &mut nv, &mut uf, horizontal);
    let gi = finalize_groups(&nv, &decomp, &mut uf);

    let by_id: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let edge_src_idx: Vec<Option<usize>> = edges
        .iter()
        .map(|e| by_id.get(e.source.node_id.as_str()).copied())
        .collect();
    let edge_dst_idx: Vec<Option<usize>> = edges
        .iter()
        .map(|e| by_id.get(e.target.node_id.as_str()).copied())
        .collect();

    let mut dag = DagBuilder::new(gi.group_orig.len());
    let prob = AxisProblem {
        nodes,
        edges,
        edge_src_idx: &edge_src_idx,
        edge_dst_idx: &edge_dst_idx,
        nv: &nv,
        decomp: &decomp,
        gi: &gi,
        config,
        horizontal,
    };
    add_structural_constraints(&prob, &mut dag);
    add_visibility_constraints(&prob, &mut dag);

    let Some(group_val) = solve_dag(&gi, dag) else {
        return false;
    };

    let ctx = ApplyAxisCtx {
        nv: &nv,
        decomp: &decomp,
        gi: &gi,
        group_val: &group_val,
        horizontal,
    };
    apply_axis_solution(&ctx, nodes, ports, edges)
}

struct ApplyAxisCtx<'a> {
    nv: &'a NodeVars,
    decomp: &'a EdgeAxisDecomp,
    gi: &'a GroupInfo,
    group_val: &'a [f64],
    horizontal: bool,
}

fn apply_axis_solution(
    ctx: &ApplyAxisCtx<'_>,
    nodes: &mut [NodeLayout],
    ports: &mut [PortLayout],
    edges: &mut [EdgeLayout],
) -> bool {
    let (nv, decomp, gi, group_val, horizontal) =
        (ctx.nv, ctx.decomp, ctx.gi, ctx.group_val, ctx.horizontal);
    let var_val = |v: usize| -> Option<f64> {
        let g = *gi.var_to_group.get(v)?;
        let gv = *group_val.get(g)?;
        let off = *gi.var_offset.get(v)?;
        Some(gv + off)
    };

    // Shift origin back to match existing outer origin so canvas remains tight without jumps.
    let old_min = nodes
        .iter()
        .map(|n| axis_span(n.bbox, horizontal).0)
        .fold(f64::INFINITY, f64::min);
    let new_min = (0..nodes.len())
        .filter_map(|i| {
            let min_v = *nv.min_var.get(i)?;
            let orig_v = nv.vars.get(min_v)?.orig;
            let (node_lo, _) = axis_span(nodes.get(i)?.bbox, horizontal);
            Some(var_val(min_v)? + (node_lo - orig_v))
        })
        .fold(f64::INFINITY, f64::min);
    let shift = if old_min.is_finite() && new_min.is_finite() {
        old_min - new_min
    } else {
        0.0
    };

    let (mut old_max, mut new_max, mut old_span, mut new_span) =
        (f64::NEG_INFINITY, f64::NEG_INFINITY, 0.0_f64, 0.0_f64);
    let mut node_deltas: BTreeMap<String, f64> = BTreeMap::new();
    let mut moved_any = false;
    for (i, n) in nodes.iter_mut().enumerate() {
        let (lo, size) = axis_span(n.bbox, horizontal);
        old_span += size;
        old_max = old_max.max(lo + size);
        let Some(&min_v) = nv.min_var.get(i) else {
            continue;
        };
        let Some(&max_v) = nv.max_var.get(i) else {
            continue;
        };
        let (Some(orig_v), Some(nv_min), Some(nv_max)) = (
            nv.vars.get(min_v).map(|s| s.orig),
            var_val(min_v),
            var_val(max_v),
        ) else {
            continue;
        };
        let nlo = nv_min + (lo - orig_v) + shift;
        let nhi = if min_v == max_v {
            nlo + size
        } else {
            nv_max + shift
        };
        let new_size = (nhi - nlo).max(1.0);
        new_span += new_size;
        new_max = new_max.max(nhi);
        let delta_lo = nlo - lo;
        if delta_lo.abs() > 0.25 || (new_size - size).abs() > 0.25 {
            moved_any = true;
        }
        node_deltas.insert(n.id.clone(), delta_lo);
        set_axis_span(&mut n.bbox, horizontal, nlo, new_size);
    }
    moved_any |= (old_max - old_min) - (new_max - old_min) > 1.0 || (old_span - new_span) > 1.0;

    if !moved_any {
        return false;
    }

    for port in ports.iter_mut() {
        if let Some(&delta_lo) = node_deltas.get(&port.node_id) {
            if horizontal {
                port.position.x += delta_lo;
            } else {
                port.position.y += delta_lo;
            }
        }
    }

    for run in &decomp.runs {
        let Some(new_c) = var_val(run.var).map(|v| v + shift) else {
            continue;
        };
        if let Some(edge) = edges.get_mut(run.edge_idx) {
            for vi in run.v_start..=run.v_end {
                if let Some(pt) = edge.polyline.get_mut(vi) {
                    set_pt_axis(pt, horizontal, new_c);
                }
            }
        }
    }

    for (edge_idx, edge) in edges.iter_mut().enumerate() {
        let m = edge.polyline.len();
        if m < 2 {
            continue;
        }
        if let Some(vref) = decomp.start_endpoint_refs.get(edge_idx).copied().flatten()
            && let Some(new_c) = var_val(vref.var).map(|v| v + vref.offset + shift)
            && let Some(pt) = edge.polyline.first_mut()
        {
            set_pt_axis(pt, horizontal, new_c);
        }
        if let Some(vref) = decomp.end_endpoint_refs.get(edge_idx).copied().flatten()
            && let Some(new_c) = var_val(vref.var).map(|v| v + vref.offset + shift)
            && let Some(pt) = edge.polyline.last_mut()
        {
            set_pt_axis(pt, horizontal, new_c);
        }
        edge.polyline = simplify_orthogonal_polyline(&edge.polyline);
    }

    true
}

const fn axis_span(r: Rect, horizontal: bool) -> (f64, f64) {
    if horizontal {
        (r.x, r.width)
    } else {
        (r.y, r.height)
    }
}

const fn set_axis_span(r: &mut Rect, horizontal: bool, pos: f64, size: f64) {
    if horizontal {
        r.x = pos;
        r.width = size;
    } else {
        r.y = pos;
        r.height = size;
    }
}

const fn pt_axis(p: Point, horizontal: bool) -> f64 {
    if horizontal { p.x } else { p.y }
}

const fn set_pt_axis(p: &mut Point, horizontal: bool, v: f64) {
    if horizontal {
        p.x = v;
    } else {
        p.y = v;
    }
}

fn is_descendant_or_self(parent_idx: &[Option<usize>], mut cur: usize, anc: usize) -> bool {
    for _ in 0..parent_idx.len() {
        if cur == anc {
            return true;
        }
        let Some(next) = parent_idx.get(cur).copied().flatten() else {
            return false;
        };
        cur = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, NodeShape, NodeSpec, VisualStyle,
    };

    fn mk_leaf(id: &str, x: f64, y: f64, w: f64, h: f64) -> (NodeSpec, NodeLayout) {
        let spec = NodeSpec {
            id: id.to_owned(),
            label: id.to_owned(),
            shape: NodeShape::Rectangle,
            width: Some(w),
            height: Some(h),
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        let layout = NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container: false,
            label: id.to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(x, y, w, h),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        (spec, layout)
    }

    #[test]
    fn klau_mutzel_compacts_nodes_and_routed_segments_preserving_tracks_and_arrow_runs() {
        let (sa, la) = mk_leaf("a", 24.0, 24.0, 100.0, 60.0);
        let (sb, lb) = mk_leaf("b", 400.0, 24.0, 100.0, 60.0);
        let (sc, lc) = mk_leaf("c", 600.0, 180.0, 100.0, 60.0);
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: vec![sa, sb, sc],
            containers: Vec::new(),
            edges: vec![
                EdgeSpec {
                    id: "e1".to_owned(),
                    source: EndpointRef::node("a"),
                    target: EndpointRef::node("b"),
                    label: None,
                    directed: true,
                    bidirectional: false,
                    style: EdgeVisualStyle::default(),
                },
                EdgeSpec {
                    id: "e2".to_owned(),
                    source: EndpointRef::node("b"),
                    target: EndpointRef::node("c"),
                    label: None,
                    directed: true,
                    bidirectional: false,
                    style: EdgeVisualStyle::default(),
                },
            ],
        };
        let nodes = vec![la, lb, lc];
        let edges = vec![
            EdgeLayout {
                id: "e1".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![Point::new(124.0, 54.0), Point::new(400.0, 54.0)],
                style: EdgeVisualStyle::default(),
            },
            EdgeLayout {
                id: "e2".to_owned(),
                source: EndpointRef::node("b"),
                target: EndpointRef::node("c"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(500.0, 54.0),
                    Point::new(560.0, 54.0),
                    Point::new(560.0, 210.0),
                    Point::new(600.0, 210.0),
                ],
                style: EdgeVisualStyle::default(),
            },
        ];

        let cfg = LayoutConfig::default();
        let (c_nodes, _, c_edges) = compact_routed_layout(&doc, &nodes, &[], &edges, &cfg)
            .expect("compaction should succeed");

        let max_right = c_nodes
            .iter()
            .map(|n| n.bbox.right())
            .fold(0.0_f64, f64::max);
        assert!(
            max_right < 500.0,
            "expected compacted width < 500, got {max_right}"
        );
        for e in &c_edges {
            assert!(
                e.polyline
                    .windows(2)
                    .all(|w| { (w[0].x - w[1].x).abs() < 1e-3 || (w[0].y - w[1].y).abs() < 1e-3 }),
                "non-orthogonal segment in {e:?}"
            );
            let n = e.polyline.len();
            let last_run = e.polyline[n - 2].manhattan(e.polyline[n - 1]);
            assert!(
                last_run >= MIN_ARROW_RUN,
                "short last run {last_run} on {e:?}"
            );
        }
    }

    #[test]
    fn klau_mutzel_keeps_straight_two_point_edges_strictly_orthogonal() {
        let (sa, la) = mk_leaf("a", 40.0, 24.0, 100.0, 60.0);
        let (sb, lb) = mk_leaf("b", 40.0, 260.0, 100.0, 60.0);
        let (sc, lc) = mk_leaf("c", 420.0, 24.0, 100.0, 60.0);
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Down,
            root_nodes: vec![sa, sb, sc],
            containers: Vec::new(),
            edges: vec![EdgeSpec {
                id: "e1".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            }],
        };
        let nodes = vec![la, lb, lc];
        let edges = vec![EdgeLayout {
            id: "e1".to_owned(),
            source: EndpointRef::node("a"),
            target: EndpointRef::node("b"),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(90.0, 84.0), Point::new(90.0, 260.0)],
            style: EdgeVisualStyle::default(),
        }];
        let cfg = LayoutConfig::default();
        let (c_nodes, _, c_edges) = compact_routed_layout(&doc, &nodes, &[], &edges, &cfg)
            .expect("compaction should succeed");
        let p = &c_edges[0].polyline;
        assert_eq!(p.len(), 2, "2-pt straight edge gained spurious bend: {p:?}");
        assert!(
            (p[0].x - p[1].x).abs() < 1e-4,
            "straight edge turned diagonal: {p:?}"
        );
        assert!(
            c_nodes[1].bbox.y < 200.0,
            "expected b to compact upward: {:?}",
            c_nodes[1].bbox
        );
    }

    #[test]
    fn klau_mutzel_compacts_both_axes_with_rectangular_face_runs() {
        // Rectangular nodes with BOTH vertical runs leaving bottom faces and horizontal runs
        // leaving right faces produce 2-cycles in the constraint graph; SPFA must still compact both axes.
        let (sa, la) = mk_leaf("a", 24.0, 24.0, 100.0, 60.0);
        let (sb, lb) = mk_leaf("b", 480.0, 320.0, 100.0, 60.0);
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: vec![sa, sb],
            containers: Vec::new(),
            edges: vec![
                EdgeSpec {
                    id: "e1".to_owned(),
                    source: EndpointRef::node("a"),
                    target: EndpointRef::node("b"),
                    label: None,
                    directed: true,
                    bidirectional: false,
                    style: EdgeVisualStyle::default(),
                },
                EdgeSpec {
                    id: "e2".to_owned(),
                    source: EndpointRef::node("a"),
                    target: EndpointRef::node("b"),
                    label: None,
                    directed: true,
                    bidirectional: false,
                    style: EdgeVisualStyle::default(),
                },
            ],
        };
        let nodes = vec![la, lb];
        let edges = vec![
            // Leaves right face of a, turns down at x=300, enters top face of b (creating Y 2-cycle on a/b faces).
            EdgeLayout {
                id: "e1".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(124.0, 44.0),
                    Point::new(300.0, 44.0),
                    Point::new(300.0, 320.0),
                    Point::new(510.0, 320.0),
                ],
                style: EdgeVisualStyle::default(),
            },
            // Leaves bottom face of a, turns right at y=220, enters left face of b (creating X 2-cycle on a/b faces).
            EdgeLayout {
                id: "e2".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: None,
                label_pos: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(74.0, 84.0),
                    Point::new(74.0, 220.0),
                    Point::new(480.0, 220.0),
                    Point::new(480.0, 350.0),
                ],
                style: EdgeVisualStyle::default(),
            },
        ];
        let cfg = LayoutConfig::default();
        let (c_nodes, _, _) = compact_routed_layout(&doc, &nodes, &[], &edges, &cfg)
            .expect("SPFA must solve constraint system with endpoint face cycles");
        assert!(
            c_nodes[1].bbox.x < 400.0 && c_nodes[1].bbox.y < 240.0,
            "expected both X and Y to compact, got {:?}",
            c_nodes[1].bbox
        );
    }

    #[test]
    fn klau_mutzel_shrinks_container_walls_and_preserves_header() {
        let (sa, mut la) = mk_leaf("box.a", 120.0, 140.0, 90.0, 50.0);
        let (sb, mut lb) = mk_leaf("box.b", 460.0, 260.0, 90.0, 50.0);
        la.parent_id = Some("box".to_owned());
        lb.parent_id = Some("box".to_owned());
        let cont = ContainerSpec {
            id: "box".to_owned(),
            label: "Cluster".to_owned(),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: vec![sa, sb],
            containers: Vec::new(),
        };
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: Vec::new(),
            containers: vec![cont],
            edges: vec![EdgeSpec {
                id: "e1".to_owned(),
                source: EndpointRef::node("box.a"),
                target: EndpointRef::node("box.b"),
                label: None,
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            }],
        };
        let lc = NodeLayout {
            id: "box".to_owned(),
            parent_id: None,
            is_container: true,
            label: "Cluster".to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(24.0, 24.0, 620.0, 360.0),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        let nodes = vec![lc, la, lb];
        let edges = vec![EdgeLayout {
            id: "e1".to_owned(),
            source: EndpointRef::node("box.a"),
            target: EndpointRef::node("box.b"),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: vec![
                Point::new(210.0, 165.0),
                Point::new(340.0, 165.0),
                Point::new(340.0, 285.0),
                Point::new(460.0, 285.0),
            ],
            style: EdgeVisualStyle::default(),
        }];
        let cfg = LayoutConfig::default();
        let (c_nodes, _, _) = compact_routed_layout(&doc, &nodes, &[], &edges, &cfg)
            .expect("container wall compaction should succeed");
        let cbox = &c_nodes[0];
        let ca = &c_nodes[1];
        let cb = &c_nodes[2];
        assert!(
            cbox.bbox.width < 400.0 && cbox.bbox.height < 260.0,
            "got {:?}",
            cbox.bbox
        );
        assert!(ca.bbox.y >= cbox.bbox.y + 30.0 && cb.bbox.y >= cbox.bbox.y + 30.0);
        assert!(ca.bbox.x >= cbox.bbox.x + 16.0 && cb.bbox.right() <= cbox.bbox.right() - 16.0);
    }

    #[test]
    fn klau_mutzel_preserves_edge_label_clearance_on_perpendicular_runs() {
        let (sa, la) = mk_leaf("a", 24.0, 24.0, 90.0, 50.0);
        let (sb, lb) = mk_leaf("b", 260.0, 24.0, 90.0, 50.0);
        // Anchor node at bottom-left keeps c aligned under the labeled edge midpoint during X pass.
        let (sd, ld) = mk_leaf("d", 24.0, 300.0, 90.0, 50.0);
        let (sc, lc) = mk_leaf("c", 150.0, 300.0, 120.0, 50.0);
        let doc = GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: vec![sa, sb, sd, sc],
            containers: Vec::new(),
            edges: vec![EdgeSpec {
                id: "e1".to_owned(),
                source: EndpointRef::node("a"),
                target: EndpointRef::node("b"),
                label: Some("authenticated request".to_owned()),
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            }],
        };
        let nodes = vec![la, lb, ld, lc];
        let edges = vec![EdgeLayout {
            id: "e1".to_owned(),
            source: EndpointRef::node("a"),
            target: EndpointRef::node("b"),
            label: Some("authenticated request".to_owned()),
            label_pos: Some(Point::new(187.0, 49.0)),
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(114.0, 49.0), Point::new(260.0, 49.0)],
            style: EdgeVisualStyle::default(),
        }];
        let cfg = LayoutConfig::default();
        let (c_nodes, _, c_edges) = compact_routed_layout(&doc, &nodes, &[], &edges, &cfg)
            .expect("compaction with labeled perpendicular run should succeed");
        let cc = c_nodes.iter().find(|n| n.id == "c").expect("node c");
        let e1 = &c_edges[0];
        let lp = e1.label_pos.expect("label_pos");
        let (_, lh) = estimate_text_box("authenticated request", 11.5);
        // Node c compacts upward cleanly while keeping vertical clearance below the label box.
        assert!(
            cc.bbox.y < 250.0,
            "expected c to compact upward: {:?}",
            cc.bbox
        );
        assert!(
            cc.bbox.y >= lp.y + lh * 0.5 - 1e-6,
            "compacted node c overlapped label box: c={:?}, lp={lp:?}, lh={lh}",
            cc.bbox
        );
    }
}
