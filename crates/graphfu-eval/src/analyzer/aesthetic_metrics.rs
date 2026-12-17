//! Diagram aesthetic metrics: directed flow consistency, bend/edge-length normalization,
//! grid track alignment, target aspect-ratio error, and wasted whitespace efficiency.

use std::collections::BTreeMap;

use crate::analyzer::extract::{ExtractedNode, ExtractedScene};
use crate::analyzer::geometry::{Point, Rect, segment_intersects_rect};
use crate::analyzer::{AnalyzeConfig, FlowDirection};

const OCCUPANCY_GRID_DIM: usize = 32;

/// Normalized diagram aesthetic metrics computed from an [`ExtractedScene`].
///
/// Normalized scores are bounded to `0.0..=1.0` where `1.0` represents the cleanest layout.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DiagramAestheticMetrics {
    /// Degree (`0.0..=1.0`) to which the graph is a directed acyclic graph (`1.0` = pure DAG).
    pub dag_likeness: f64,
    /// Raw fraction (`0.0..=1.0`) of directed edges progressing along the target flow axis.
    pub raw_flow_consistency: f64,
    /// Flow consistency weighted by `dag_likeness`: `1 - dag_likeness * (1 - raw_flow_consistency)`.
    pub directed_flow_consistency: f64,
    /// Normalized edge-bend score (`1 / (1 + mean_edge_bends / 2)`), `1.0` = bend-free.
    pub bend_score: f64,
    /// Normalized edge-length compactness/detour score (`0.0..=1.0`), `1.0` = compact & straight.
    pub edge_length_score: f64,
    /// Count of distinct clustered X center tracks among leaf nodes.
    pub distinct_x_tracks: usize,
    /// Count of distinct clustered Y center tracks among leaf nodes.
    pub distinct_y_tracks: usize,
    /// Normalized grid alignment score (`0.0..=1.0`), `1.0` = tight shared X/Y tracks.
    pub grid_alignment_score: f64,
    /// Logarithmic aspect-ratio deviation (`>= 0.0`, `0.0` = matches target or tolerance).
    pub aspect_ratio_error: f64,
    /// Normalized aspect-ratio score (`1 / (1 + aspect_ratio_error)`), `1.0` = ideal.
    pub aspect_ratio_score: f64,
    /// Fraction (`0.0..=1.0`) of the `32x32` canvas grid unoccupied by padded nodes, edges, or labels.
    pub wasted_whitespace_ratio: f64,
    /// Complement of wasted whitespace (`1.0 - wasted_whitespace_ratio`) in `0.0..=1.0`.
    pub whitespace_efficiency: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EndpointId {
    Node(usize),
    QuantizedPoint(i64, i64),
}

const fn quantize_point(pt: Point) -> EndpointId {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "SVG endpoint coordinates are rounded to integer user-space coordinates for fallback vertex identity"
    )]
    let qx = pt.x.round() as i64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "SVG endpoint coordinates are rounded to integer user-space coordinates for fallback vertex identity"
    )]
    let qy = pt.y.round() as i64;
    EndpointId::QuantizedPoint(qx, qy)
}

fn characteristic_leaf_size(scene: &ExtractedScene) -> f64 {
    let mut sizes: Vec<f64> = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .filter_map(|n| {
            let area = n.bbox.area();
            if area > 1e-6 { Some(area.sqrt()) } else { None }
        })
        .collect();
    if sizes.is_empty() {
        let leaf_count = scene
            .nodes
            .iter()
            .filter(|n| !n.is_container)
            .count()
            .max(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "small leaf count converted to IEEE-754 f64 for fallback size scale"
        )]
        let avg_area = (scene.canvas_width * scene.canvas_height) / (leaf_count as f64);
        return avg_area.max(1.0).sqrt().max(16.0);
    }
    sizes.sort_by(f64::total_cmp);
    sizes
        .get(sizes.len() / 2)
        .copied()
        .unwrap_or(48.0)
        .max(16.0)
}

/// Deterministic Eades-Lin-Smyth greedy Feedback Arc Set returning the count of forward edges.
fn eades_lin_smyth_forward_count(directed_pairs: &[(EndpointId, EndpointId)]) -> usize {
    let mut id_map = BTreeMap::new();
    let mut intern = |ep: EndpointId| -> usize {
        let next = id_map.len();
        *id_map.entry(ep).or_insert(next)
    };

    let mut edges = Vec::with_capacity(directed_pairs.len());
    for &(u_ep, v_ep) in directed_pairs {
        let u = intern(u_ep);
        let v = intern(v_ep);
        if u != v {
            edges.push((u, v));
        }
    }

    let n = id_map.len();
    if n <= 1 || edges.is_empty() {
        return edges.len();
    }

    let mut out_adj = vec![Vec::new(); n];
    let mut in_adj = vec![Vec::new(); n];
    let mut out_deg = vec![0_usize; n];
    let mut in_deg = vec![0_usize; n];
    for &(u, v) in &edges {
        if let Some(list) = out_adj.get_mut(u) {
            list.push(v);
        }
        if let Some(list) = in_adj.get_mut(v) {
            list.push(u);
        }
        if let Some(deg) = out_deg.get_mut(u) {
            *deg += 1;
        }
        if let Some(deg) = in_deg.get_mut(v) {
            *deg += 1;
        }
    }

    let mut active = vec![true; n];
    let mut remaining = n;
    let mut left_seq = Vec::with_capacity(n);
    let mut right_seq = Vec::with_capacity(n);

    while remaining > 0 {
        let mut removed_any = true;
        while removed_any {
            removed_any = false;
            for v in 0..n {
                if !active.get(v).copied().unwrap_or(false) {
                    continue;
                }
                let in_d = in_deg.get(v).copied().unwrap_or(0);
                let out_d = out_deg.get(v).copied().unwrap_or(0);
                if out_d == 0 {
                    if let Some(slot) = active.get_mut(v) {
                        *slot = false;
                    }
                    remaining -= 1;
                    right_seq.push(v);
                    if let Some(preds) = in_adj.get(v) {
                        for &u in preds {
                            if active.get(u).copied().unwrap_or(false)
                                && let Some(deg) = out_deg.get_mut(u)
                            {
                                *deg = deg.saturating_sub(1);
                            }
                        }
                    }
                    removed_any = true;
                } else if in_d == 0 {
                    if let Some(slot) = active.get_mut(v) {
                        *slot = false;
                    }
                    remaining -= 1;
                    left_seq.push(v);
                    if let Some(succs) = out_adj.get(v) {
                        for &w in succs {
                            if active.get(w).copied().unwrap_or(false)
                                && let Some(deg) = in_deg.get_mut(w)
                            {
                                *deg = deg.saturating_sub(1);
                            }
                        }
                    }
                    removed_any = true;
                }
            }
        }

        if remaining == 0 {
            break;
        }

        let mut best_v = None;
        let mut best_delta = isize::MIN;
        for v in 0..n {
            if !active.get(v).copied().unwrap_or(false) {
                continue;
            }
            let out_d = out_deg.get(v).copied().unwrap_or(0).cast_signed();
            let in_d = in_deg.get(v).copied().unwrap_or(0).cast_signed();
            let delta = out_d - in_d;
            if best_v.is_none() || delta > best_delta {
                best_delta = delta;
                best_v = Some(v);
            }
        }

        if let Some(v) = best_v {
            if let Some(slot) = active.get_mut(v) {
                *slot = false;
            }
            remaining -= 1;
            left_seq.push(v);
            if let Some(succs) = out_adj.get(v) {
                for &w in succs {
                    if active.get(w).copied().unwrap_or(false)
                        && let Some(deg) = in_deg.get_mut(w)
                    {
                        *deg = deg.saturating_sub(1);
                    }
                }
            }
            if let Some(preds) = in_adj.get(v) {
                for &u in preds {
                    if active.get(u).copied().unwrap_or(false)
                        && let Some(deg) = out_deg.get_mut(u)
                    {
                        *deg = deg.saturating_sub(1);
                    }
                }
            }
        }
    }

    right_seq.reverse();
    left_seq.extend(right_seq);
    let mut rank = vec![0_usize; n];
    for (pos, &v) in left_seq.iter().enumerate() {
        if let Some(slot) = rank.get_mut(v) {
            *slot = pos;
        }
    }

    edges
        .iter()
        .filter(|&&(u, v)| rank.get(u).copied().unwrap_or(0) < rank.get(v).copied().unwrap_or(0))
        .count()
}

fn lca_container(nodes: &[ExtractedNode], src: Option<usize>, dst: Option<usize>) -> Option<usize> {
    let (Some(s), Some(t)) = (src, dst) else {
        return None;
    };
    let parent_of = |id: usize| nodes.iter().find(|n| n.id == id).and_then(|n| n.parent);

    let mut s_anc = Vec::new();
    let mut cur = parent_of(s);
    for _ in 0..nodes.len() {
        let Some(p) = cur else {
            break;
        };
        s_anc.push(p);
        cur = parent_of(p);
    }

    let mut cur_t = parent_of(t);
    for _ in 0..nodes.len() {
        let Some(p) = cur_t else {
            break;
        };
        if s_anc.contains(&p) {
            return Some(p);
        }
        cur_t = parent_of(p);
    }
    None
}

#[expect(
    clippy::cast_precision_loss,
    reason = "edge counts converted to bounded IEEE-754 f64 ratios"
)]
fn compute_flow_consistency(
    scene: &ExtractedScene,
    expected: Option<FlowDirection>,
) -> (f64, f64, f64) {
    let node_centers: BTreeMap<usize, Point> = scene
        .nodes
        .iter()
        .map(|n| (n.id, n.bbox.center()))
        .collect();

    let mut total_non_self_edges = 0_usize;
    let mut directed_pairs = Vec::new();
    let mut directed_by_scope: BTreeMap<Option<usize>, Vec<(f64, f64)>> = BTreeMap::new();

    for edge in &scene.edges {
        if let (Some(src), Some(dst)) = (edge.source_node, edge.target_node)
            && src == dst
        {
            continue;
        }
        let (Some(&first), Some(&last)) = (edge.points.first(), edge.points.last()) else {
            continue;
        };
        let src_pt = edge
            .source_node
            .and_then(|id| node_centers.get(&id).copied())
            .unwrap_or(first);
        let dst_pt = edge
            .target_node
            .and_then(|id| node_centers.get(&id).copied())
            .unwrap_or(last);

        let src_ep = edge
            .source_node
            .map_or_else(|| quantize_point(first), EndpointId::Node);
        let dst_ep = edge
            .target_node
            .map_or_else(|| quantize_point(last), EndpointId::Node);
        if src_ep == dst_ep {
            continue;
        }

        total_non_self_edges += 1;
        if edge.is_directed {
            directed_pairs.push((src_ep, dst_ep));
            let scope = lca_container(&scene.nodes, edge.source_node, edge.target_node);
            directed_by_scope
                .entry(scope)
                .or_default()
                .push((dst_pt.x - src_pt.x, dst_pt.y - src_pt.y));
        }
    }

    let dir_count = directed_pairs.len();
    if dir_count == 0 {
        return (0.0, 1.0, 1.0);
    }

    let fwd_count = eades_lin_smyth_forward_count(&directed_pairs);
    let acyclic_ratio = (fwd_count as f64) / (dir_count as f64);
    let dir_share = (dir_count as f64) / (total_non_self_edges.max(1) as f64);
    let dag_likeness = (dir_share * (2.0 * acyclic_ratio - 1.0).max(0.0)).clamp(0.0, 1.0);

    let aligned_for = |vecs: &[(f64, f64)], dir: FlowDirection| -> usize {
        let (ux, uy) = dir.unit_vector();
        vecs.iter()
            .filter(|&&(vx, vy)| vx * ux + vy * uy > 1.0)
            .count()
    };
    let best_aligned = |vecs: &[(f64, f64)]| -> usize {
        [
            FlowDirection::Down,
            FlowDirection::Right,
            FlowDirection::Up,
            FlowDirection::Left,
        ]
        .into_iter()
        .map(|dir| aligned_for(vecs, dir))
        .max()
        .unwrap_or(0)
    };

    let root_vecs = directed_by_scope.get(&None).map_or(&[][..], Vec::as_slice);
    let root_fallback_dir = expected.or_else(|| {
        (!root_vecs.is_empty()).then(|| {
            [
                FlowDirection::Down,
                FlowDirection::Right,
                FlowDirection::Up,
                FlowDirection::Left,
            ]
            .into_iter()
            .max_by_key(|&dir| aligned_for(root_vecs, dir))
            .unwrap_or(FlowDirection::Down)
        })
    });

    let mut total_aligned = 0_usize;
    for (scope, vecs) in &directed_by_scope {
        let scope_aligned = match (scope, expected) {
            (None, Some(dir)) => aligned_for(vecs, dir),
            (None, None) => best_aligned(vecs),
            // Autonomous containers with >= 2 directed internal edges may use their own 2D orientation.
            (Some(_), _) if vecs.len() >= 2 => best_aligned(vecs),
            (Some(_), _) => {
                root_fallback_dir.map_or_else(|| best_aligned(vecs), |d| aligned_for(vecs, d))
            }
        };
        total_aligned += scope_aligned;
    }

    let raw_flow_consistency = ((total_aligned as f64) / (dir_count as f64)).clamp(0.0, 1.0);
    let directed_flow_consistency =
        (1.0 - dag_likeness * (1.0 - raw_flow_consistency)).clamp(0.0, 1.0);
    (
        dag_likeness,
        raw_flow_consistency,
        directed_flow_consistency,
    )
}

#[expect(
    clippy::cast_precision_loss,
    reason = "edge count converted to IEEE-754 f64 mean"
)]
fn compute_bend_and_length_scores(
    scene: &ExtractedScene,
    edge_lengths: &[f64],
    mean_edge_length: f64,
    mean_edge_bends: f64,
    char_size: f64,
) -> (f64, f64) {
    if scene.edges.is_empty() {
        return (1.0, 1.0);
    }

    let bend_score = (1.0 / (1.0 + mean_edge_bends / 2.0)).clamp(0.0, 1.0);

    let mut detour_sum = 0.0_f64;
    let mut detour_count = 0_usize;
    for (edge, &len) in scene.edges.iter().zip(edge_lengths) {
        if let (Some(&first), Some(&last)) = (edge.points.first(), edge.points.last()) {
            let straight = first.distance(last);
            if straight > 1.0 {
                detour_sum += (len / straight - 1.0).max(0.0);
                detour_count += 1;
            }
        }
    }

    let mean_detour_excess = if detour_count == 0 {
        0.0
    } else {
        detour_sum / (detour_count as f64)
    };
    let relative_span = (mean_edge_length / (2.0 * char_size) - 1.0).max(0.0);
    let edge_length_score =
        (1.0 / (1.0 + 0.5 * mean_detour_excess + 0.5 * relative_span)).clamp(0.0, 1.0);

    (bend_score, edge_length_score)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "node track counts converted to IEEE-754 f64 cluster means and normalized alignment ratio"
)]
fn cluster_tracks_1d(mut coords: Vec<f64>, tol: f64) -> usize {
    if coords.is_empty() {
        return 0;
    }
    coords.sort_by(f64::total_cmp);
    let mut tracks = 1_usize;
    let mut sum = coords.first().copied().unwrap_or(0.0);
    let mut count = 1_usize;

    for val in coords.into_iter().skip(1) {
        let mean = sum / (count as f64);
        if (val - mean).abs() <= tol {
            sum += val;
            count += 1;
        } else {
            tracks += 1;
            sum = val;
            count = 1;
        }
    }
    tracks
}

#[expect(
    clippy::cast_precision_loss,
    reason = "distinct track counts converted to bounded IEEE-754 f64 alignment ratio"
)]
fn compute_grid_alignment(scene: &ExtractedScene, char_size: f64) -> (usize, usize, f64) {
    let leaves: Vec<Point> = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox.center())
        .collect();
    let n = leaves.len();
    if n <= 1 {
        return (n, n, 1.0);
    }

    let tol = (0.08 * char_size).clamp(4.0, 12.0);
    let xs: Vec<f64> = leaves.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = leaves.iter().map(|p| p.y).collect();
    let tx = cluster_tracks_1d(xs, tol);
    let ty = cluster_tracks_1d(ys, tol);

    let t_min = (1..=n).map(|r| r + n.div_ceil(r)).min().unwrap_or(2);
    let denom = (2 * n).saturating_sub(t_min).max(1) as f64;
    let numer = (2 * n).saturating_sub(tx + ty) as f64;
    let score = (numer / denom).clamp(0.0, 1.0);
    (tx, ty, score)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "fixed 32x32 occupancy grid indices and cell counts fit cleanly in IEEE-754 f64"
)]
fn compute_aspect_and_whitespace(
    scene: &ExtractedScene,
    char_size: f64,
    target_aspect_ratio: Option<f64>,
) -> (f64, f64, f64, f64) {
    let cw = scene.canvas_width.max(1.0);
    let ch = scene.canvas_height.max(1.0);

    let aspect_ratio_error = target_aspect_ratio
        .filter(|t| t.is_finite() && *t > 0.0)
        .map_or_else(
            || {
                let ar = cw.max(ch) / cw.min(ch);
                (ar / 1.45).ln().max(0.0)
            },
            |target| ((cw / ch) / target).ln().abs(),
        );
    let aspect_ratio_score = (1.0 / (1.0 + aspect_ratio_error)).clamp(0.0, 1.0);

    let leaf_nodes: Vec<Rect> = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox)
        .collect();
    if leaf_nodes.is_empty() && scene.edges.is_empty() {
        return (aspect_ratio_error, aspect_ratio_score, 0.0, 1.0);
    }

    let node_pad = (0.14 * char_size).clamp(6.0, 16.0);
    let padded_nodes: Vec<Rect> = leaf_nodes.iter().map(|r| r.expanded(node_pad)).collect();
    let padded_labels: Vec<Rect> = scene.labels.iter().map(|l| l.bbox.expanded(4.0)).collect();
    let edge_boxes: Vec<Option<Rect>> = scene
        .edges
        .iter()
        .map(|e| Rect::from_points(&e.points).map(|r| r.expanded(6.0)))
        .collect();

    let cell_w = cw / (OCCUPANCY_GRID_DIM as f64);
    let cell_h = ch / (OCCUPANCY_GRID_DIM as f64);
    let mut occupied = 0.0_f64;

    for row in 0..OCCUPANCY_GRID_DIM {
        let y0 = (row as f64) * cell_h;
        let y1 = y0 + cell_h;
        for col in 0..OCCUPANCY_GRID_DIM {
            let x0 = (col as f64) * cell_w;
            let x1 = x0 + cell_w;
            let cell = Rect::new(x0, y0, x1, y1);

            let node_hit = padded_nodes
                .iter()
                .any(|r| cell.intersection_rect(*r).is_some());
            if node_hit {
                occupied += 1.0;
                continue;
            }

            let label_hit = padded_labels
                .iter()
                .any(|r| cell.intersection_rect(*r).is_some());
            if label_hit {
                occupied += 1.0;
                continue;
            }

            let cell_expanded = cell.expanded(6.0);
            let edge_hit = scene.edges.iter().zip(&edge_boxes).any(|(edge, eb)| {
                let Some(eb_rect) = eb else {
                    return false;
                };
                if cell.intersection_rect(*eb_rect).is_none() {
                    return false;
                }
                edge.points
                    .windows(2)
                    .any(|w| matches!(*w, [a, b] if segment_intersects_rect(a, b, cell_expanded)))
            });
            if edge_hit {
                occupied += 0.25;
            }
        }
    }

    let total_cells = (OCCUPANCY_GRID_DIM * OCCUPANCY_GRID_DIM) as f64;
    let whitespace_efficiency = (occupied / total_cells).clamp(0.0, 1.0);
    let wasted_whitespace_ratio = (1.0 - whitespace_efficiency).clamp(0.0, 1.0);

    (
        aspect_ratio_error,
        aspect_ratio_score,
        wasted_whitespace_ratio,
        whitespace_efficiency,
    )
}

/// Compute all four diagram aesthetic metric families from an extracted scene.
#[must_use]
pub fn compute_aesthetic_metrics(
    scene: &ExtractedScene,
    edge_lengths: &[f64],
    mean_edge_length: f64,
    mean_edge_bends: f64,
    config: &AnalyzeConfig,
) -> DiagramAestheticMetrics {
    let char_size = characteristic_leaf_size(scene);
    let (dag_likeness, raw_flow_consistency, directed_flow_consistency) =
        compute_flow_consistency(scene, config.expected_direction);
    let (bend_score, edge_length_score) = compute_bend_and_length_scores(
        scene,
        edge_lengths,
        mean_edge_length,
        mean_edge_bends,
        char_size,
    );
    let (x_tracks, y_tracks, grid_alignment_score) = compute_grid_alignment(scene, char_size);
    let (aspect_ratio_error, aspect_ratio_score, wasted_whitespace_ratio, whitespace_efficiency) =
        compute_aspect_and_whitespace(scene, char_size, config.target_aspect_ratio);

    DiagramAestheticMetrics {
        dag_likeness,
        raw_flow_consistency,
        directed_flow_consistency,
        bend_score,
        edge_length_score,
        distinct_x_tracks: x_tracks,
        distinct_y_tracks: y_tracks,
        grid_alignment_score,
        aspect_ratio_error,
        aspect_ratio_score,
        wasted_whitespace_ratio,
        whitespace_efficiency,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::extract::{ExtractedEdge, ExtractedNode};
    use crate::analyzer::{AnalysisMode, SvgDialect};

    fn leaf(id: usize, x: f64, y: f64) -> ExtractedNode {
        ExtractedNode {
            outline: Vec::new(),
            id,
            key: None,
            bbox: Rect::new(x - 30.0, y - 20.0, x + 30.0, y + 20.0),
            is_container: false,
            parent: None,
        }
    }

    fn dir_edge(src: usize, dst: usize, pts: Vec<Point>, directed: bool) -> ExtractedEdge {
        ExtractedEdge {
            points: pts,
            source_node: Some(src),
            target_node: Some(dst),
            is_directed: directed,
            has_edge_mask: false,
            hops: Vec::new(),
            hop_spans: Vec::new(),
        }
    }

    #[test]
    fn flow_consistency_distinguishes_forward_reversed_and_cyclic_graphs() {
        let fwd_scene = ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Auto,
            canvas_width: 500.0,
            canvas_height: 200.0,
            nodes: vec![
                leaf(0, 60.0, 100.0),
                leaf(1, 200.0, 100.0),
                leaf(2, 340.0, 100.0),
            ],
            edges: vec![
                dir_edge(
                    0,
                    1,
                    vec![Point::new(90.0, 100.0), Point::new(170.0, 100.0)],
                    true,
                ),
                dir_edge(
                    1,
                    2,
                    vec![Point::new(230.0, 100.0), Point::new(310.0, 100.0)],
                    true,
                ),
            ],
            labels: Vec::new(),
        };
        let cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: Some(FlowDirection::Right),
            target_aspect_ratio: None,
            ..AnalyzeConfig::default()
        };
        let fwd = compute_aesthetic_metrics(&fwd_scene, &[80.0, 80.0], 80.0, 0.0, &cfg);
        assert!(fwd.dag_likeness >= 0.99);
        assert!(fwd.raw_flow_consistency >= 0.99);
        assert!(fwd.directed_flow_consistency >= 0.99);

        let rev_scene = ExtractedScene {
            edges: vec![
                dir_edge(
                    1,
                    0,
                    vec![Point::new(170.0, 100.0), Point::new(90.0, 100.0)],
                    true,
                ),
                dir_edge(
                    2,
                    1,
                    vec![Point::new(310.0, 100.0), Point::new(230.0, 100.0)],
                    true,
                ),
            ],
            ..fwd_scene.clone()
        };
        let rev = compute_aesthetic_metrics(&rev_scene, &[80.0, 80.0], 80.0, 0.0, &cfg);
        assert!(rev.dag_likeness >= 0.99);
        assert!(rev.raw_flow_consistency <= 0.01);
        assert!(rev.directed_flow_consistency <= 0.01);

        let cyc_scene = ExtractedScene {
            edges: vec![
                dir_edge(
                    0,
                    1,
                    vec![Point::new(90.0, 95.0), Point::new(170.0, 95.0)],
                    true,
                ),
                dir_edge(
                    1,
                    0,
                    vec![Point::new(170.0, 105.0), Point::new(90.0, 105.0)],
                    true,
                ),
            ],
            ..fwd_scene
        };
        let cyc = compute_aesthetic_metrics(&cyc_scene, &[80.0, 80.0], 80.0, 0.0, &cfg);
        assert!(cyc.dag_likeness <= 0.01);
        assert!(cyc.directed_flow_consistency >= 0.99);
    }

    #[test]
    fn grid_alignment_and_aspect_whitespace_match_geometric_expectations() {
        let grid_scene = ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Auto,
            canvas_width: 400.0,
            canvas_height: 300.0,
            nodes: vec![
                leaf(0, 80.0, 60.0),
                leaf(1, 320.0, 60.0),
                leaf(2, 80.0, 240.0),
                leaf(3, 320.0, 240.0),
            ],
            edges: Vec::new(),
            labels: Vec::new(),
        };
        let cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: None,
            target_aspect_ratio: Some(4.0 / 3.0),
            ..AnalyzeConfig::default()
        };
        let m = compute_aesthetic_metrics(&grid_scene, &[], 0.0, 0.0, &cfg);
        assert_eq!(m.distinct_x_tracks, 2);
        assert_eq!(m.distinct_y_tracks, 2);
        assert!(m.grid_alignment_score >= 0.99);
        assert!(m.aspect_ratio_error < 1e-6);
        assert!(m.aspect_ratio_score >= 0.999);
        assert!((0.0..=1.0).contains(&m.whitespace_efficiency));
    }

    #[test]
    fn scope_aware_flow_permits_horizontal_pipeline_inside_vertical_diagram() {
        let cont = ExtractedNode {
            outline: Vec::new(),
            id: 0,
            key: Some("c0".to_owned()),
            bbox: Rect::new(20.0, 120.0, 380.0, 220.0),
            is_container: true,
            parent: None,
        };
        let top = leaf(1, 200.0, 50.0);
        let a = ExtractedNode {
            id: 2,
            parent: Some(0),
            ..leaf(2, 80.0, 170.0)
        };
        let b = ExtractedNode {
            id: 3,
            parent: Some(0),
            ..leaf(3, 200.0, 170.0)
        };
        let c = ExtractedNode {
            id: 4,
            parent: Some(0),
            ..leaf(4, 320.0, 170.0)
        };
        let bottom = leaf(5, 200.0, 290.0);
        let scene = ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 400.0,
            canvas_height: 330.0,
            nodes: vec![cont, top, a, b, c, bottom],
            edges: vec![
                dir_edge(
                    1,
                    2,
                    vec![Point::new(200.0, 70.0), Point::new(80.0, 150.0)],
                    true,
                ),
                dir_edge(
                    2,
                    3,
                    vec![Point::new(110.0, 170.0), Point::new(170.0, 170.0)],
                    true,
                ),
                dir_edge(
                    3,
                    4,
                    vec![Point::new(230.0, 170.0), Point::new(290.0, 170.0)],
                    true,
                ),
                dir_edge(
                    4,
                    5,
                    vec![Point::new(320.0, 190.0), Point::new(200.0, 270.0)],
                    true,
                ),
            ],
            labels: Vec::new(),
        };
        let cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: Some(FlowDirection::Down),
            target_aspect_ratio: None,
            ..AnalyzeConfig::default()
        };
        let m = compute_aesthetic_metrics(&scene, &[90.0, 60.0, 60.0, 90.0], 75.0, 0.0, &cfg);
        assert!(
            m.directed_flow_consistency >= 0.99,
            "horizontal sub-container inside vertical flow should score >= 0.99, got {}",
            m.directed_flow_consistency
        );
    }
}
