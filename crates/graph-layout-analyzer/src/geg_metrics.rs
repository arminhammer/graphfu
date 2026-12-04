//! Standardized normalized GEG (`[MHW*25]`, `gavjmooney/geg`) graph layout quality metrics.
//!
//! All six metrics are normalized into `[0.0, 1.0]` where `1.0` represents the
//! optimal layout score:
//! - [`GegMetrics::kruskal_stress`] (`KSM`): monotone rank-order preservation of shortest-path distances
//! - [`GegMetrics::edge_length_deviation`] (`ELD`): uniformity of drawn edge lengths
//! - [`GegMetrics::node_resolution`] (`NR`): ratio of minimum to maximum pairwise node distance
//! - [`GegMetrics::node_uniformity`] (`NU`): evenness of node distribution over a grid partition
//! - [`GegMetrics::neighborhood_preservation`] (`NP`): Jaccard overlap between adjacency and `k`-NN
//! - [`GegMetrics::edge_crossings_score`] (`EC`): crossing avoidance relative to non-incident edge pairs

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::extract::ExtractedScene;
use crate::geometry::Point;

/// Bundle of normalized GEG layout quality metrics, each in `0.0..=1.0` (`1.0` = best).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GegMetrics {
    /// Kruskal Stress Metric (`KSM`): `1 - normalized isotonic stress` over undirected shortest paths.
    pub kruskal_stress: f64,
    /// Edge-Length Deviation (`ELD`, §3.2 eq. 4): `1 / (1 + mean(|L(e) - L_bar| / L_bar))`.
    pub edge_length_deviation: f64,
    /// Node Resolution (`NR`, §3.2 eq. 9): `min_{u != v} ||p_u - p_v|| / max_{u != v} ||p_u - p_v||`.
    pub node_resolution: f64,
    /// Node Uniformity (`NU`, §3.2 eq. 10): `1 - D / D_max` over an adaptive grid partition.
    pub node_uniformity: f64,
    /// Neighborhood Preservation (`NP`, §3.2 eq. 8): Jaccard overlap between adjacency and `k`-NN.
    pub neighborhood_preservation: f64,
    /// Normalized Edge Crossings (`EC`, §3.2 eq. 3): `clamp(1 - crossings / c_max, 0, 1)`.
    pub edge_crossings_score: f64,
}

struct UndirectedGraph {
    node_centers: Vec<Point>,
    adj: Vec<Vec<usize>>,
    node_id_to_vertex: BTreeMap<usize, usize>,
}

struct Component {
    vertices: Vec<usize>,
    hull_points: Vec<Point>,
}

fn collect_leaf_centers(scene: &ExtractedScene) -> Vec<Point> {
    let leaves: Vec<Point> = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox.center())
        .collect();
    if leaves.is_empty() {
        scene.nodes.iter().map(|n| n.bbox.center()).collect()
    } else {
        leaves
    }
}

fn build_undirected_graph(scene: &ExtractedScene) -> UndirectedGraph {
    let mut id_to_node_pos = BTreeMap::new();
    for (pos, node) in scene.nodes.iter().enumerate() {
        id_to_node_pos.insert(node.id, pos);
    }

    let mut incident_pos = BTreeSet::new();
    let mut unique_edges = BTreeSet::new();
    for edge in &scene.edges {
        if let (Some(src_id), Some(dst_id)) = (edge.source_node, edge.target_node)
            && let (Some(&src_pos), Some(&dst_pos)) =
                (id_to_node_pos.get(&src_id), id_to_node_pos.get(&dst_id))
            && src_pos != dst_pos
        {
            incident_pos.insert(src_pos);
            incident_pos.insert(dst_pos);
            unique_edges.insert((src_pos.min(dst_pos), src_pos.max(dst_pos)));
        }
    }

    let mut node_centers = Vec::new();
    let mut pos_to_vertex = BTreeMap::new();
    let mut node_id_to_vertex = BTreeMap::new();
    for (pos, node) in scene.nodes.iter().enumerate() {
        if !node.is_container || incident_pos.contains(&pos) {
            let v_idx = node_centers.len();
            node_centers.push(node.bbox.center());
            pos_to_vertex.insert(pos, v_idx);
            node_id_to_vertex.insert(node.id, v_idx);
        }
    }

    let mut adj = vec![Vec::new(); node_centers.len()];
    for (a_pos, b_pos) in unique_edges {
        if let (Some(&u), Some(&v)) = (pos_to_vertex.get(&a_pos), pos_to_vertex.get(&b_pos)) {
            if let Some(nbrs) = adj.get_mut(u) {
                nbrs.push(v);
            }
            if let Some(nbrs) = adj.get_mut(v) {
                nbrs.push(u);
            }
        }
    }
    for nbrs in &mut adj {
        nbrs.sort_unstable();
        nbrs.dedup();
    }

    UndirectedGraph {
        node_centers,
        adj,
        node_id_to_vertex,
    }
}

fn find_components(graph: &UndirectedGraph, scene: &ExtractedScene) -> Vec<Component> {
    let n = graph.node_centers.len();
    let mut visited = vec![false; n];
    let mut vertex_to_comp = vec![0_usize; n];
    let mut components = Vec::new();

    for start in 0..n {
        if visited.get(start).copied().unwrap_or(true) {
            continue;
        }
        let comp_id = components.len();
        let mut queue = VecDeque::new();
        if let Some(slot) = visited.get_mut(start) {
            *slot = true;
        }
        queue.push_back(start);

        let mut vertices = Vec::new();
        let mut hull_points = Vec::new();
        while let Some(u) = queue.pop_front() {
            vertices.push(u);
            if let Some(slot) = vertex_to_comp.get_mut(u) {
                *slot = comp_id;
            }
            if let Some(&center) = graph.node_centers.get(u) {
                hull_points.push(center);
            }
            if let Some(nbrs) = graph.adj.get(u) {
                for &v in nbrs {
                    if !visited.get(v).copied().unwrap_or(true) {
                        if let Some(slot) = visited.get_mut(v) {
                            *slot = true;
                        }
                        queue.push_back(v);
                    }
                }
            }
        }
        components.push(Component {
            vertices,
            hull_points,
        });
    }

    // Include internal polyline points for edges belonging to each component, matching GEG §3.3 curves promotion.
    for edge in &scene.edges {
        let comp_idx = edge
            .source_node
            .and_then(|id| graph.node_id_to_vertex.get(&id).copied())
            .or_else(|| {
                edge.target_node
                    .and_then(|id| graph.node_id_to_vertex.get(&id).copied())
            })
            .and_then(|v| vertex_to_comp.get(v).copied());
        if let Some(c_id) = comp_idx
            && let Some(comp) = components.get_mut(c_id)
        {
            comp.hull_points.extend_from_slice(&edge.points);
        }
    }

    components
}

fn cross2(o: Point, a: Point, b: Point) -> f64 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// 2D convex hull area via Andrew's monotone chain, with collinear/degenerate fallback
/// matching `geg_parser.py::get_convex_hull_area`.
#[must_use]
pub fn convex_hull_area(points: &[Point]) -> f64 {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| (a.x - b.x).abs() <= 1e-12 && (a.y - b.y).abs() <= 1e-12);

    if pts.len() <= 1 {
        return 1.0;
    }
    if pts.len() == 2 {
        return match (pts.first(), pts.last()) {
            (Some(&a), Some(&b)) => a.distance(b),
            _ => 0.0,
        };
    }

    let mut hull: Vec<Point> = Vec::with_capacity(pts.len() * 2);
    for &p in &pts {
        while let [.., o, a] = hull.as_slice() {
            if cross2(*o, *a, p) <= 0.0 {
                hull.pop();
            } else {
                break;
            }
        }
        hull.push(p);
    }

    let lower_len = hull.len();
    for &p in pts.iter().rev().skip(1) {
        while hull.len() > lower_len {
            if let [.., o, a] = hull.as_slice()
                && cross2(*o, *a, p) <= 0.0
            {
                hull.pop();
            } else {
                break;
            }
        }
        hull.push(p);
    }
    hull.pop();

    let doubled_area = if hull.len() >= 3 {
        let mut sum = 0.0;
        for pair in hull.windows(2) {
            if let [a, b] = *pair {
                sum += a.x * b.y - a.y * b.x;
            }
        }
        if let (Some(&last), Some(&first)) = (hull.last(), hull.first()) {
            sum += last.x * first.y - last.y * first.x;
        }
        sum.abs()
    } else {
        0.0
    };

    let mut max_d = 0.0_f64;
    for (i, &a) in hull.iter().enumerate() {
        for &b in hull.iter().skip(i + 1) {
            max_d = max_d.max(a.distance(b));
        }
    }

    let area = 0.5 * doubled_area;
    if area > 1e-6 && area > 1e-5 * max_d * max_d {
        return area;
    }

    // Collinear or rank<=1 fallback: max pairwise Euclidean distance over hull endpoints.
    max_d
}

/// Weighted Pool Adjacent Violators Algorithm (PAVA) for non-decreasing isotonic regression.
///
/// Each input element is `(sum_x, count)` for a distinct predictor rank in ascending order.
/// Returns one fitted value per input bucket matching `sklearn.isotonic.IsotonicRegression`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "bucket observation counts converted to IEEE-754 f64 block averages"
)]
pub fn isotonic_pava(buckets: &[(f64, usize)]) -> Vec<f64> {
    struct Block {
        sum_x: f64,
        count: usize,
        start: usize,
        end: usize,
    }

    let mut blocks: Vec<Block> = Vec::with_capacity(buckets.len());
    for (idx, &(sum_x, count)) in buckets.iter().enumerate() {
        if count == 0 {
            continue;
        }
        blocks.push(Block {
            sum_x,
            count,
            start: idx,
            end: idx + 1,
        });
        while let [.., prev, last] = blocks.as_slice() {
            let prev_mean = prev.sum_x / (prev.count as f64);
            let last_mean = last.sum_x / (last.count as f64);
            if prev_mean <= last_mean {
                break;
            }
            if let (Some(merged_last), Some(target_prev)) = (blocks.pop(), blocks.last_mut()) {
                target_prev.sum_x += merged_last.sum_x;
                target_prev.count += merged_last.count;
                target_prev.end = merged_last.end;
            }
        }
    }

    let mut out = vec![0.0; buckets.len()];
    for block in blocks {
        let mean = block.sum_x / (block.count as f64);
        if let Some(slice) = out.get_mut(block.start..block.end) {
            slice.fill(mean);
        }
    }
    out
}

fn apsp_component(
    graph: &UndirectedGraph,
    comp_vertices: &[usize],
    global_to_local: &BTreeMap<usize, usize>,
) -> Vec<Vec<usize>> {
    let n = comp_vertices.len();
    let mut dist = vec![vec![usize::MAX; n]; n];

    for (src_local, &src_global) in comp_vertices.iter().enumerate() {
        let Some(row) = dist.get_mut(src_local) else {
            continue;
        };
        if let Some(slot) = row.get_mut(src_local) {
            *slot = 0;
        }
        let mut queue = VecDeque::new();
        queue.push_back(src_global);

        while let Some(u_global) = queue.pop_front() {
            let Some(&u_local) = global_to_local.get(&u_global) else {
                continue;
            };
            let u_dist = row.get(u_local).copied().unwrap_or(usize::MAX);
            if let Some(nbrs) = graph.adj.get(u_global) {
                for &v_global in nbrs {
                    let Some(&v_local) = global_to_local.get(&v_global) else {
                        continue;
                    };
                    if row.get(v_local).copied().unwrap_or(usize::MAX) == usize::MAX {
                        if let Some(slot) = row.get_mut(v_local) {
                            *slot = u_dist.saturating_add(1);
                        }
                        queue.push_back(v_global);
                    }
                }
            }
        }
    }

    dist
}

fn connected_kruskal_stress(graph: &UndirectedGraph, comp: &Component) -> f64 {
    let n = comp.vertices.len();
    if n <= 1 {
        return 1.0;
    }

    let mut global_to_local = BTreeMap::new();
    for (local, &global) in comp.vertices.iter().enumerate() {
        global_to_local.insert(global, local);
    }

    let apsp = apsp_component(graph, &comp.vertices, &global_to_local);
    let mut max_hop = 0_usize;
    let mut pairs: Vec<(usize, f64)> = Vec::with_capacity(n * (n - 1) / 2);

    for i in 0..n {
        let Some(ui) = comp.vertices.get(i).copied() else {
            continue;
        };
        let Some(&pi) = graph.node_centers.get(ui) else {
            continue;
        };
        for j in (i + 1)..n {
            let Some(vj) = comp.vertices.get(j).copied() else {
                continue;
            };
            let Some(&pj) = graph.node_centers.get(vj) else {
                continue;
            };
            let hop = apsp
                .get(i)
                .and_then(|r| r.get(j))
                .copied()
                .unwrap_or(usize::MAX);
            if hop == usize::MAX {
                continue;
            }
            max_hop = max_hop.max(hop);
            pairs.push((hop, pi.distance(pj)));
        }
    }

    if pairs.is_empty() || max_hop == 0 {
        return 1.0;
    }

    let mut buckets = vec![(0.0_f64, 0_usize); max_hop + 1];
    let mut norm = 0.0_f64;
    for &(hop, x_ij) in &pairs {
        norm += x_ij * x_ij;
        if let Some(bucket) = buckets.get_mut(hop) {
            bucket.0 += x_ij;
            bucket.1 += 1;
        }
    }
    if norm <= 1e-18 {
        return 1.0;
    }

    let mut compressed = Vec::new();
    let mut hop_to_compressed = vec![usize::MAX; max_hop + 1];
    for (hop, &(sum_x, count)) in buckets.iter().enumerate() {
        if count > 0 {
            if let Some(slot) = hop_to_compressed.get_mut(hop) {
                *slot = compressed.len();
            }
            compressed.push((sum_x, count));
        }
    }

    let fitted = isotonic_pava(&compressed);
    let mut raw = 0.0_f64;
    for &(hop, x_ij) in &pairs {
        let h_ij = hop_to_compressed
            .get(hop)
            .and_then(|&idx| fitted.get(idx))
            .copied()
            .unwrap_or(x_ij);
        let diff = x_ij - h_ij;
        raw += diff * diff;
    }

    (1.0 - (raw / norm).sqrt()).clamp(0.0, 1.0)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "average component degree is a small finite non-negative number floored into neighbor count k"
)]
fn connected_neighborhood_preservation(graph: &UndirectedGraph, comp: &Component) -> f64 {
    let n = comp.vertices.len();
    if n <= 1 {
        return 1.0;
    }

    let mut global_to_local = BTreeMap::new();
    for (local, &global) in comp.vertices.iter().enumerate() {
        global_to_local.insert(global, local);
    }

    let mut adj_mat = vec![false; n * n];
    let mut degree_sum = 0_usize;
    for (i, &u_global) in comp.vertices.iter().enumerate() {
        if let Some(nbrs) = graph.adj.get(u_global) {
            for &v_global in nbrs {
                if let Some(&j) = global_to_local.get(&v_global)
                    && i != j
                    && let Some(cell) = adj_mat.get_mut(i * n + j)
                    && !*cell
                {
                    *cell = true;
                    degree_sum += 1;
                }
            }
        }
    }

    let avg_deg = (degree_sum as f64) / (n as f64);
    let k = (avg_deg.floor() as usize).clamp(1, n - 1);

    let mut knn_mat = vec![false; n * n];
    let mut dists = Vec::with_capacity(n - 1);
    for (i, &ui) in comp.vertices.iter().enumerate() {
        let Some(&pi) = graph.node_centers.get(ui) else {
            continue;
        };
        dists.clear();
        for (j, &vj) in comp.vertices.iter().enumerate() {
            if i == j {
                continue;
            }
            if let Some(&pj) = graph.node_centers.get(vj) {
                dists.push((pi.distance(pj), j));
            }
        }
        dists.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for &(_, j) in dists.iter().take(k) {
            if let Some(cell) = knn_mat.get_mut(i * n + j) {
                *cell = true;
            }
        }
    }

    let mut inter = 0_usize;
    let mut union = 0_usize;
    for (&a, &k_flag) in adj_mat.iter().zip(&knn_mat) {
        if a && k_flag {
            inter += 1;
        }
        if a || k_flag {
            union += 1;
        }
    }

    if union == 0 {
        1.0
    } else {
        ((inter as f64) / (union as f64)).clamp(0.0, 1.0)
    }
}

fn aggregate_components<F>(components: &[Component], scorer: F) -> f64
where
    F: Fn(&Component) -> f64,
{
    if components.len() <= 1 {
        return components.first().map_or(1.0, |c| {
            if c.vertices.len() <= 1 {
                1.0
            } else {
                scorer(c)
            }
        });
    }

    let mut weighted_sum = 0.0_f64;
    let mut weight_total = 0.0_f64;
    for comp in components {
        if comp.vertices.len() <= 1 {
            continue;
        }
        let w = convex_hull_area(&comp.hull_points);
        if w > 0.0 {
            weighted_sum += scorer(comp) * w;
            weight_total += w;
        }
    }

    if weight_total <= 0.0 {
        1.0
    } else {
        (weighted_sum / weight_total).clamp(0.0, 1.0)
    }
}

/// Normalized Edge-Length Deviation (`ELD`, GEG §3.2 eq. 4) in `0.0..=1.0` (`1.0` = uniform).
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "edge count converted to IEEE-754 f64 average"
)]
pub fn edge_length_deviation(edge_lengths: &[f64]) -> f64 {
    if edge_lengths.is_empty() {
        return 1.0;
    }
    let m = edge_lengths.len() as f64;
    let mean = edge_lengths.iter().sum::<f64>() / m;
    if mean <= 1e-12 {
        return 1.0;
    }
    let avg_rel_dev = edge_lengths
        .iter()
        .map(|&l| (l - mean).abs() / mean)
        .sum::<f64>()
        / m;
    (1.0 / (1.0 + avg_rel_dev)).clamp(0.0, 1.0)
}

/// Node Resolution (`NR`, GEG §3.2 eq. 9) in `0.0..=1.0` (`1.0` = maximal relative separation).
#[must_use]
pub fn node_resolution(centers: &[Point]) -> f64 {
    if centers.len() <= 1 {
        return 1.0;
    }
    let mut d_min = f64::INFINITY;
    let mut d_max = 0.0_f64;
    for (i, &a) in centers.iter().enumerate() {
        for &b in centers.iter().skip(i + 1) {
            let d = a.distance(b);
            d_min = d_min.min(d);
            d_max = d_max.max(d);
        }
    }
    if d_max <= 0.0 {
        0.0
    } else {
        (d_min / d_max).clamp(0.0, 1.0)
    }
}

/// Node Uniformity (`NU`, GEG §3.2 eq. 10) in `0.0..=1.0` (`1.0` = uniform grid occupancy).
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "node count grid dimensions are positive finite integers computed from sqrt(N)"
)]
pub fn node_uniformity(centers: &[Point]) -> f64 {
    let n = centers.len();
    if n <= 1 {
        return 1.0;
    }

    let mut x_min = f64::INFINITY;
    let mut y_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &p in centers {
        x_min = x_min.min(p.x);
        y_min = y_min.min(p.y);
        x_max = x_max.max(p.x);
        y_max = y_max.max(p.y);
    }

    let width = x_max - x_min;
    let height = y_max - y_min;
    if width <= 1e-12 && height <= 1e-12 {
        return 1.0;
    }

    let mut rows = ((n as f64).sqrt().floor() as usize).max(1);
    let mut cols = n.div_ceil(rows);
    if width <= 1e-12 {
        cols = 1;
        rows = n;
    } else if height <= 1e-12 {
        rows = 1;
        cols = n;
    }

    let cell_w = if width > 1e-12 {
        width / (cols as f64)
    } else {
        1.0
    };
    let cell_h = if height > 1e-12 {
        height / (rows as f64)
    } else {
        1.0
    };

    let mut grid = vec![0_usize; rows * cols];
    for &p in centers {
        let mut c = if width > 1e-12 {
            ((p.x - x_min) / cell_w).floor().max(0.0) as usize
        } else {
            0
        };
        let mut r = if height > 1e-12 {
            ((p.y - y_min) / cell_h).floor().max(0.0) as usize
        } else {
            0
        };
        if c >= cols {
            c = cols - 1;
        }
        if r >= rows {
            r = rows - 1;
        }
        if let Some(cell) = grid.get_mut(r * cols + c) {
            *cell += 1;
        }
    }

    let t = (rows * cols) as f64;
    let n_f = n as f64;
    let mean = n_f / t;
    let dev_sum: f64 = grid.iter().map(|&cnt| ((cnt as f64) - mean).abs()).sum();
    let d_max = 2.0 * n_f * (t - 1.0) / t;

    if d_max <= 0.0 {
        1.0
    } else {
        (1.0 - (dev_sum / d_max)).clamp(0.0, 1.0)
    }
}

/// Normalized Edge Crossings (`EC`, GEG §3.2 eq. 3) in `0.0..=1.0` (`1.0` = crossing-free).
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "crossing and edge-pair counts converted to IEEE-754 f64 ratio"
)]
pub fn edge_crossings_score(scene: &ExtractedScene, crossings: usize) -> f64 {
    let mut c_max = 0_usize;
    for (i, a) in scene.edges.iter().enumerate() {
        let a_eps = [a.source_node, a.target_node];
        for b in scene.edges.iter().skip(i + 1) {
            let b_eps = [b.source_node, b.target_node];
            let shares = a_eps
                .into_iter()
                .flatten()
                .any(|u| b_eps.into_iter().flatten().any(|v| u == v));
            if !shares {
                c_max += 1;
            }
        }
    }

    if c_max == 0 {
        1.0
    } else {
        (1.0 - ((crossings as f64) / (c_max as f64))).clamp(0.0, 1.0)
    }
}

/// Compute all six normalized GEG (`[MHW*25]`) graph layout quality metrics.
#[must_use]
pub fn compute_geg_metrics(
    scene: &ExtractedScene,
    edge_lengths: &[f64],
    edge_crossings: usize,
) -> GegMetrics {
    let leaf_centers = collect_leaf_centers(scene);
    let graph = build_undirected_graph(scene);
    let components = find_components(&graph, scene);

    let kruskal_stress = if graph.node_centers.len() <= 1 {
        1.0
    } else {
        aggregate_components(&components, |comp| connected_kruskal_stress(&graph, comp))
    };

    let neighborhood_preservation = if graph.node_centers.len() <= 1 {
        1.0
    } else {
        aggregate_components(&components, |comp| {
            connected_neighborhood_preservation(&graph, comp)
        })
    };

    GegMetrics {
        kruskal_stress,
        edge_length_deviation: edge_length_deviation(edge_lengths),
        node_resolution: node_resolution(&leaf_centers),
        node_uniformity: node_uniformity(&leaf_centers),
        neighborhood_preservation,
        edge_crossings_score: edge_crossings_score(scene, edge_crossings),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::extract::{ExtractedEdge, ExtractedNode};
    use crate::geometry::Rect;
    use crate::{AnalysisMode, SvgDialect};

    fn node_at(id: usize, x: f64, y: f64) -> ExtractedNode {
        ExtractedNode {
            outline: Vec::new(),
            id,
            key: None,
            bbox: Rect::new(x - 10.0, y - 10.0, x + 10.0, y + 10.0),
            is_container: false,
            parent: None,
        }
    }

    fn simple_edge(src: usize, dst: usize, pts: Vec<Point>) -> ExtractedEdge {
        ExtractedEdge {
            points: pts,
            source_node: Some(src),
            target_node: Some(dst),
            is_directed: false,
            has_edge_mask: false,
            hops: Vec::new(),
        }
    }

    fn make_scene(nodes: Vec<ExtractedNode>, edges: Vec<ExtractedEdge>) -> ExtractedScene {
        ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Generic,
            canvas_width: 500.0,
            canvas_height: 500.0,
            nodes,
            edges,
            labels: Vec::new(),
        }
    }

    #[test]
    fn isotonic_pava_handles_monotone_reversed_and_pooled_ties() {
        let mono = isotonic_pava(&[(10.0, 1), (20.0, 1), (30.0, 1)]);
        assert!((mono[0] - 10.0).abs() < 1e-12);
        assert!((mono[1] - 20.0).abs() < 1e-12);
        assert!((mono[2] - 30.0).abs() < 1e-12);

        let pooled = isotonic_pava(&[(10.0, 1), (4.0, 1), (40.0, 2), (14.0, 1)]);
        assert!((pooled[0] - 7.0).abs() < 1e-12);
        assert!((pooled[1] - 7.0).abs() < 1e-12);
        assert!((pooled[2] - 18.0).abs() < 1e-12);
        assert!((pooled[3] - 18.0).abs() < 1e-12);

        let rev = isotonic_pava(&[(30.0, 1), (20.0, 1), (10.0, 1)]);
        assert!(rev.iter().all(|&v| (v - 20.0).abs() < 1e-12));
    }

    #[test]
    fn convex_hull_area_handles_polygon_and_degenerate_inputs() {
        let square = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(5.0, 5.0),
            Point::new(10.0, 10.0),
            Point::new(0.0, 10.0),
        ];
        assert!((convex_hull_area(&square) - 100.0).abs() < 1e-9);

        let collinear = [
            Point::new(0.0, 0.0),
            Point::new(5.0, 5.0),
            Point::new(12.0, 12.0),
        ];
        assert!((convex_hull_area(&collinear) - (12.0_f64 * 2.0_f64.sqrt())).abs() < 1e-9);

        let pair = [Point::new(0.0, 3.0), Point::new(4.0, 0.0)];
        assert!((convex_hull_area(&pair) - 5.0).abs() < 1e-9);

        assert!((convex_hull_area(&[Point::new(7.0, 9.0)]) - 1.0).abs() < 1e-12);

        // 200 px vertical chain with 1e-4 px horizontal f32 jitter must use length fallback (~200.0).
        let jittered = [
            Point::new(100.0, 0.0),
            Point::new(100.0 + 1e-4, 100.0),
            Point::new(100.0, 200.0),
        ];
        assert!((convex_hull_area(&jittered) - 200.0).abs() < 1e-6);
    }

    #[test]
    fn kruskal_stress_scores_c4_perfect_inverted_path_low_and_skips_singletons() {
        let c4_nodes = vec![
            node_at(0, 0.0, 0.0),
            node_at(1, 100.0, 0.0),
            node_at(2, 100.0, 100.0),
            node_at(3, 0.0, 100.0),
        ];
        let c4_edges = vec![
            simple_edge(0, 1, vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)]),
            simple_edge(1, 2, vec![Point::new(100.0, 0.0), Point::new(100.0, 100.0)]),
            simple_edge(2, 3, vec![Point::new(100.0, 100.0), Point::new(0.0, 100.0)]),
            simple_edge(3, 0, vec![Point::new(0.0, 100.0), Point::new(0.0, 0.0)]),
        ];
        let c4 = make_scene(c4_nodes, c4_edges);
        let m_c4 = compute_geg_metrics(&c4, &[100.0; 4], 0);
        assert!((m_c4.kruskal_stress - 1.0).abs() < 1e-12);

        // Inverted path 0 - 1 - 2 where hop(0,1)=1 is far (100) and hop(0,2)=2 is close (10).
        let inv = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 100.0, 0.0),
                node_at(2, 10.0, 0.0),
            ],
            vec![
                simple_edge(0, 1, vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)]),
                simple_edge(1, 2, vec![Point::new(100.0, 0.0), Point::new(10.0, 0.0)]),
            ],
        );
        let m_inv = compute_geg_metrics(&inv, &[100.0, 90.0], 0);
        assert!(m_inv.kruskal_stress < 0.7, "got {}", m_inv.kruskal_stress);

        // Two perfect components plus an isolated singleton node -> singleton skipped per §3.3, score = 1.0.
        let disc = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 100.0, 0.0),
                node_at(2, 300.0, 0.0),
                node_at(3, 300.0, 120.0),
                node_at(4, 450.0, 450.0),
            ],
            vec![
                simple_edge(0, 1, vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)]),
                simple_edge(2, 3, vec![Point::new(300.0, 0.0), Point::new(300.0, 120.0)]),
            ],
        );
        let m_disc = compute_geg_metrics(&disc, &[100.0, 120.0], 0);
        assert!((m_disc.kruskal_stress - 1.0).abs() < 1e-12);
    }

    #[test]
    fn edge_length_deviation_matches_exact_geg_eq4() {
        assert!((edge_length_deviation(&[]) - 1.0).abs() < 1e-12);
        assert!((edge_length_deviation(&[0.0, 0.0]) - 1.0).abs() < 1e-12);
        assert!((edge_length_deviation(&[80.0, 80.0, 80.0]) - 1.0).abs() < 1e-12);
        // [50, 150]: mean = 100, rel dev = 0.5 -> 1 / 1.5 = 2/3.
        assert!((edge_length_deviation(&[50.0, 150.0]) - (2.0 / 3.0)).abs() < 1e-12);
    }

    #[test]
    fn node_resolution_handles_square_coincident_and_singleton() {
        assert!((node_resolution(&[Point::new(1.0, 2.0)]) - 1.0).abs() < 1e-12);
        assert!(
            (node_resolution(&[Point::new(5.0, 5.0), Point::new(5.0, 5.0)]) - 0.0).abs() < 1e-12
        );
        let sq = [
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 100.0),
            Point::new(0.0, 100.0),
        ];
        assert!((node_resolution(&sq) - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
    }

    #[test]
    fn node_uniformity_handles_grid_clustered_collinear_and_singleton() {
        assert!((node_uniformity(&[Point::new(10.0, 10.0)]) - 1.0).abs() < 1e-12);

        let sq = [
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 100.0),
            Point::new(0.0, 100.0),
        ];
        assert!((node_uniformity(&sq) - 1.0).abs() < 1e-12);

        let clustered = [
            Point::new(0.0, 0.0),
            Point::new(1.0, 1.0),
            Point::new(2.0, 2.0),
            Point::new(100.0, 100.0),
        ];
        assert!(node_uniformity(&clustered) < 0.5);

        // Collinear evenly spaced vertical points trigger the width == 0 1D branch cleanly.
        let vertical = [
            Point::new(50.0, 0.0),
            Point::new(50.0, 50.0),
            Point::new(50.0, 100.0),
            Point::new(50.0, 150.0),
        ];
        assert!((node_uniformity(&vertical) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn neighborhood_preservation_handles_planar_c4_twisted_c4_and_disconnected() {
        let planar = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 100.0, 0.0),
                node_at(2, 100.0, 100.0),
                node_at(3, 0.0, 100.0),
            ],
            vec![
                simple_edge(0, 1, vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)]),
                simple_edge(1, 2, vec![Point::new(100.0, 0.0), Point::new(100.0, 100.0)]),
                simple_edge(2, 3, vec![Point::new(100.0, 100.0), Point::new(0.0, 100.0)]),
                simple_edge(3, 0, vec![Point::new(0.0, 100.0), Point::new(0.0, 0.0)]),
            ],
        );
        let m_planar = compute_geg_metrics(&planar, &[100.0; 4], 0);
        assert!((m_planar.neighborhood_preservation - 1.0).abs() < 1e-12);

        // Connected 6-node cycle bridging two tight 3-node clusters: every vertex has k=2
        // nearest neighbors strictly inside its own cluster, while all edges span across
        // clusters -> zero adjacency/k-NN overlap -> NP == 0.0 exactly.
        let zero_np = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 5.0, 0.0),
                node_at(2, 0.0, 5.0),
                node_at(3, 500.0, 0.0),
                node_at(4, 505.0, 0.0),
                node_at(5, 500.0, 5.0),
            ],
            vec![
                simple_edge(0, 3, vec![Point::new(0.0, 0.0), Point::new(500.0, 0.0)]),
                simple_edge(3, 1, vec![Point::new(500.0, 0.0), Point::new(5.0, 0.0)]),
                simple_edge(1, 4, vec![Point::new(5.0, 0.0), Point::new(505.0, 0.0)]),
                simple_edge(4, 2, vec![Point::new(505.0, 0.0), Point::new(0.0, 5.0)]),
                simple_edge(2, 5, vec![Point::new(0.0, 5.0), Point::new(500.0, 5.0)]),
                simple_edge(5, 0, vec![Point::new(500.0, 5.0), Point::new(0.0, 0.0)]),
            ],
        );
        let m_zero = compute_geg_metrics(&zero_np, &[500.0; 6], 0);
        assert!(
            m_zero.neighborhood_preservation.abs() < 1e-12,
            "expected exact 0.0 NP, got {}",
            m_zero.neighborhood_preservation
        );

        // Two disconnected planar edges: each component has n=2, avg_deg=1 -> k=1 -> NP=1.0 -> weighted NP=1.0.
        let disc = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 50.0, 0.0),
                node_at(2, 300.0, 0.0),
                node_at(3, 300.0, 50.0),
            ],
            vec![
                simple_edge(0, 1, vec![Point::new(0.0, 0.0), Point::new(50.0, 0.0)]),
                simple_edge(2, 3, vec![Point::new(300.0, 0.0), Point::new(300.0, 50.0)]),
            ],
        );
        let m_disc = compute_geg_metrics(&disc, &[50.0, 50.0], 0);
        assert!((m_disc.neighborhood_preservation - 1.0).abs() < 1e-12);
    }

    #[test]
    fn edge_crossings_score_matches_exact_geg_eq3() {
        // Empty edges -> c_max = 0 -> 1.0.
        let empty = make_scene(vec![node_at(0, 0.0, 0.0)], vec![]);
        assert!((edge_crossings_score(&empty, 0) - 1.0).abs() < 1e-12);

        // Star with 3 edges sharing node 0 -> c_max = 0 -> 1.0.
        let star = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 100.0, 0.0),
                node_at(2, 0.0, 100.0),
                node_at(3, 100.0, 100.0),
            ],
            vec![
                simple_edge(0, 1, vec![]),
                simple_edge(0, 2, vec![]),
                simple_edge(0, 3, vec![]),
            ],
        );
        assert!((edge_crossings_score(&star, 0) - 1.0).abs() < 1e-12);

        // C4 -> c_max = C(4,2) - 4*C(2,2) = 2 -> 1 crossing => 0.5; >2 crossings clamps to 0.0.
        let c4 = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 100.0, 0.0),
                node_at(2, 100.0, 100.0),
                node_at(3, 0.0, 100.0),
            ],
            vec![
                simple_edge(0, 1, vec![]),
                simple_edge(1, 2, vec![]),
                simple_edge(2, 3, vec![]),
                simple_edge(3, 0, vec![]),
            ],
        );
        assert!((edge_crossings_score(&c4, 0) - 1.0).abs() < 1e-12);
        assert!((edge_crossings_score(&c4, 1) - 0.5).abs() < 1e-12);
        assert!((edge_crossings_score(&c4, 4) - 0.0).abs() < 1e-12);

        // K3,3 has 9 edges, deg=3 on all 6 vertices -> c_max = 36 - 18 = 18; 7 crossings => 11/18.
        let mut k33_edges = Vec::new();
        for a in 0..3 {
            for b in 3..6 {
                k33_edges.push(simple_edge(a, b, vec![]));
            }
        }
        let k33 = make_scene(
            vec![
                node_at(0, 0.0, 0.0),
                node_at(1, 50.0, 0.0),
                node_at(2, 100.0, 0.0),
                node_at(3, 0.0, 100.0),
                node_at(4, 50.0, 100.0),
                node_at(5, 100.0, 100.0),
            ],
            k33_edges,
        );
        assert!((edge_crossings_score(&k33, 7) - (11.0 / 18.0)).abs() < 1e-12);
    }
}
