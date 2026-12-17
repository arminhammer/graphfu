//! Geometric diagnostics for comparing layouts before fitting preference weights.

use std::collections::BTreeMap;

use crate::analyzer::extract::{ExtractedNode, ExtractedScene};
use crate::analyzer::geometry::{Point, Rect, rect_to_segment_distance};
use crate::analyzer::{AnalyzeConfig, FlowDirection};
use serde::{Deserialize, Serialize};

/// Orthogonal tolerance (`tan 5°`, matching `geometry::orthogonality_ratio`).
const CHANNEL_ORTHO_TAN: f64 = 0.087_488_663_5;

/// Scores in `[0, 1]`. Missing observations serialize as `null`.
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LayoutPatterns {
    /// Mean fraction of matching leaf centers across horizontal and vertical scope axes.
    pub reflection_symmetry: Option<f64>,
    /// Regularity of repeated row/column spacing and matching sibling container arrangements.
    #[serde(default)]
    pub translational_symmetry: Option<f64>,
    /// Uniformity of nearest clear gaps in rows and columns.
    pub whitespace_rhythm: Option<f64>,
    /// Fraction of straight track length running near another parallel wire.
    pub shared_channels: Option<f64>,
    /// Mean proximity of a caption's bounding box to its associated wire relative to text height.
    pub label_proximity: Option<f64>,
    /// Mean alignment of terminal tangents to the closest painted outline normal.
    pub port_angle: Option<f64>,
    /// Kendall concordance between geometric leaf order and declared input order, when provided.
    #[serde(default)]
    pub order_preservation: Option<f64>,
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0.0), |(sum, count), v| (sum + v, count + 1.0));
    (count > 0.0).then(|| sum / count)
}

fn leaf_char_size(leaves: &[&ExtractedNode]) -> f64 {
    let mut sizes: Vec<f64> = leaves
        .iter()
        .filter_map(|n| {
            let area = n.bbox.area();
            (area > 1e-6).then(|| area.sqrt())
        })
        .collect();
    if sizes.is_empty() {
        return 32.0;
    }
    sizes.sort_by(f64::total_cmp);
    sizes
        .get(sizes.len() / 2)
        .copied()
        .unwrap_or(32.0)
        .max(16.0)
}

fn leaf_scopes<'a>(leaves: &[&'a ExtractedNode]) -> Vec<(Option<usize>, Vec<&'a ExtractedNode>)> {
    let mut by_parent: BTreeMap<Option<usize>, Vec<&ExtractedNode>> = BTreeMap::new();
    for &leaf in leaves {
        by_parent.entry(leaf.parent).or_default().push(leaf);
    }
    let mut scopes: Vec<(Option<usize>, Vec<&ExtractedNode>)> = by_parent
        .into_iter()
        .filter(|(_, group)| group.len() >= 2)
        .collect();
    if scopes.is_empty() && leaves.len() >= 2 {
        scopes.push((None, leaves.to_vec()));
    }
    scopes
}

fn reflection_symmetry_score(leaves: &[&ExtractedNode], char_size: f64) -> Option<f64> {
    let scopes = leaf_scopes(leaves);
    if scopes.is_empty() {
        return None;
    }
    let tol = (0.12 * char_size).clamp(4.0, 18.0);
    let mut weighted_sum = 0.0;
    let mut total_checks = 0.0;

    for (_, scope) in scopes {
        let centers: Vec<Point> = scope.iter().map(|n| n.bbox.center()).collect();
        let Some(mean_x) = mean(centers.iter().map(|c| c.x)) else {
            continue;
        };
        let Some(mean_y) = mean(centers.iter().map(|c| c.y)) else {
            continue;
        };
        for &c in &centers {
            let rx = 2.0 * mean_x - c.x;
            let mirrors_horizontally = centers
                .iter()
                .any(|o| (o.x - rx).abs() <= tol && (o.y - c.y).abs() <= tol);
            let ry = 2.0 * mean_y - c.y;
            let mirrors_vertically = centers
                .iter()
                .any(|o| (o.x - c.x).abs() <= tol && (o.y - ry).abs() <= tol);
            weighted_sum += f64::from(mirrors_horizontally) + f64::from(mirrors_vertically);
            total_checks += 2.0;
        }
    }
    (total_checks > 0.0).then(|| weighted_sum / total_checks)
}

fn collect_grid_steps(
    scope: &[&ExtractedNode],
    tol: f64,
    horizontal_rows: bool,
    out: &mut Vec<f64>,
) {
    let mut pts: Vec<(f64, f64)> = scope
        .iter()
        .map(|n| {
            let c = n.bbox.center();
            if horizontal_rows {
                (c.y, c.x)
            } else {
                (c.x, c.y)
            }
        })
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    let mut groups: Vec<Vec<f64>> = Vec::new();
    let mut group_mean = 0.0_f64;
    for (cross, along) in pts {
        if let Some(last) = groups.last_mut()
            && (cross - group_mean).abs() <= tol
        {
            #[expect(clippy::cast_precision_loss, reason = "small group length fits in f64")]
            let n = last.len() as f64;
            group_mean = (group_mean * n + cross) / (n + 1.0);
            last.push(along);
        } else {
            group_mean = cross;
            groups.push(vec![along]);
        }
    }

    for mut line in groups {
        if line.len() < 3 {
            continue;
        }
        line.sort_by(f64::total_cmp);
        for pair in line.windows(2) {
            if let [a, b] = *pair {
                let step = b - a;
                if step > tol {
                    out.push(step);
                }
            }
        }
    }
}

fn container_pattern_similarity(
    leaves: &[&ExtractedNode],
    char_size: f64,
    tol: f64,
) -> Option<f64> {
    let mut by_container: BTreeMap<usize, Vec<Point>> = BTreeMap::new();
    for &leaf in leaves {
        if let Some(pid) = leaf.parent {
            by_container
                .entry(pid)
                .or_default()
                .push(leaf.bbox.center());
        }
    }
    let normalized: Vec<Vec<Point>> = by_container
        .into_values()
        .filter(|pts| pts.len() >= 2)
        .filter_map(|pts| {
            let min_x = pts.iter().map(|p| p.x).reduce(f64::min)?;
            let min_y = pts.iter().map(|p| p.y).reduce(f64::min)?;
            let mut rel: Vec<Point> = pts
                .into_iter()
                .map(|p| Point::new(p.x - min_x, p.y - min_y))
                .collect();
            rel.sort_by(|a, b| {
                let ra = (a.y / tol).round();
                let rb = (b.y / tol).round();
                ra.total_cmp(&rb)
                    .then_with(|| a.x.total_cmp(&b.x))
                    .then_with(|| a.y.total_cmp(&b.y))
            });
            Some(rel)
        })
        .collect();

    let mut sims = Vec::new();
    for (i, a) in normalized.iter().enumerate() {
        for b in normalized.iter().skip(i + 1) {
            if a.len() != b.len() {
                continue;
            }
            if let Some(mean_d) = mean(a.iter().zip(b.iter()).map(|(pa, pb)| pa.distance(*pb))) {
                sims.push(1.0 / (1.0 + mean_d / char_size));
            }
        }
    }
    mean(sims.into_iter())
}

fn translational_symmetry_score(leaves: &[&ExtractedNode], char_size: f64) -> Option<f64> {
    let tol = (0.12 * char_size).clamp(4.0, 18.0);
    let scopes = leaf_scopes(leaves);
    let mut steps = Vec::new();
    for (_, scope) in &scopes {
        if scope.len() >= 3 {
            collect_grid_steps(scope, tol, true, &mut steps);
            collect_grid_steps(scope, tol, false, &mut steps);
        }
    }
    let step_score = if steps.len() >= 2 {
        let mut best_matches = 0_usize;
        for &cand in &steps {
            let matches = steps.iter().filter(|&&s| (s - cand).abs() <= tol).count();
            best_matches = best_matches.max(matches);
        }
        #[expect(clippy::cast_precision_loss, reason = "step counts fit in f64")]
        Some((best_matches as f64) / (steps.len() as f64))
    } else {
        None
    };

    let container_sim = container_pattern_similarity(leaves, char_size, tol);
    mean([step_score, container_sim].into_iter().flatten())
}

const fn axis(r: Rect, vertical: bool) -> (f64, f64, f64, f64) {
    if vertical {
        (r.min_y, r.max_y, r.min_x, r.max_x)
    } else {
        (r.min_x, r.max_x, r.min_y, r.max_y)
    }
}

fn whitespace_rhythm_score(boxes: &[Rect]) -> Option<f64> {
    let mut rhythm = Vec::new();
    for vertical in [true, false] {
        let mut gaps = Vec::new();
        for &rect in boxes {
            let (_, high, across_min, across_max) = axis(rect, vertical);
            let mut gap = f64::INFINITY;
            for &other in boxes {
                let (other_low, _, other_min, other_max) = axis(other, vertical);
                if other_low >= high && other_max > across_min && across_max > other_min {
                    gap = gap.min(other_low - high);
                }
            }
            if gap.is_finite() {
                gaps.push(gap);
            }
        }
        if gaps.len() >= 2
            && let Some(avg) = mean(gaps.iter().copied())
            && avg > 0.0
        {
            let variance = mean(gaps.iter().map(|g| (g - avg).powi(2))).unwrap_or(0.0);
            rhythm.push(1.0 / (1.0 + variance.sqrt() / avg));
        }
    }
    mean(rhythm.into_iter())
}

fn closest(point: Point, start: Point, end: Point) -> Point {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let len = dx * dx + dy * dy;
    if len < 1e-9 {
        return start;
    }
    start.lerp(
        end,
        (((point.x - start.x) * dx + (point.y - start.y) * dy) / len).clamp(0.0, 1.0),
    )
}

fn port_angle(scene: &ExtractedScene, index: usize, port: Point, peer: Point) -> Option<f64> {
    let node = scene.nodes.get(index)?;
    let r = node.bbox;
    let corners = [
        Point::new(r.min_x, r.min_y),
        Point::new(r.max_x, r.min_y),
        Point::new(r.max_x, r.max_y),
        Point::new(r.min_x, r.max_y),
    ];
    let outline = if node.outline.len() >= 3 {
        node.outline.as_slice()
    } else {
        &corners
    };
    outline
        .iter()
        .zip(outline.iter().cycle().skip(1))
        .filter_map(|(&a, &b)| {
            let denominator = a.distance(b) * port.distance(peer);
            if denominator < 1e-6 {
                return None;
            }
            let normal = ((b.x - a.x) * (peer.y - port.y) - (b.y - a.y) * (peer.x - port.x)).abs()
                / denominator;
            Some((port.distance(closest(port, a, b)), normal.min(1.0)))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)))
        .map(|(_, normal)| normal)
}

fn channels(scene: &ExtractedScene) -> Option<f64> {
    let mut shared = 0.0;
    let mut total = 0.0;
    for vertical in [true, false] {
        let mut tracks = Vec::new();
        for (edge, e) in scene.edges.iter().enumerate() {
            for w in e.points.windows(2) {
                let [a, b] = *w else { continue };
                let (along_start, along_end, cross_start, cross_end) = if vertical {
                    (a.y, b.y, a.x, b.x)
                } else {
                    (a.x, b.x, a.y, b.y)
                };
                let along_len = (along_start - along_end).abs();
                let cross_delta = (cross_start - cross_end).abs();
                if along_len >= 12.0 && cross_delta <= (along_len * CHANNEL_ORTHO_TAN).max(1.5) {
                    tracks.push((
                        edge,
                        f64::midpoint(cross_start, cross_end),
                        along_start.min(along_end),
                        along_start.max(along_end),
                    ));
                }
            }
        }
        tracks.sort_by(|a, b| a.1.total_cmp(&b.1));
        for &(edge, track, lo, hi) in &tracks {
            let start = tracks.partition_point(|t| t.1 < track - 28.0);
            let mut intervals: Vec<_> = tracks
                .iter()
                .skip(start)
                .take_while(|t| t.1 <= track + 28.0)
                .filter(|t| t.0 != edge && (t.1 - track).abs() >= 3.0)
                .map(|t| (lo.max(t.2), hi.min(t.3)))
                .filter(|(a, b)| b > a)
                .collect();
            intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut last = lo;
            for (a, b) in intervals {
                shared += (b - last.max(a)).max(0.0);
                last = last.max(b);
            }
            total += hi - lo;
        }
    }
    (total > 0.0).then(|| shared / total)
}

fn order_preservation_score(
    scene: &ExtractedScene,
    leaves: &[&ExtractedNode],
    expected_order: Option<&[String]>,
    expected_direction: Option<FlowDirection>,
) -> Option<f64> {
    let order = expected_order?;
    let mut rank_of: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, key) in order.iter().enumerate() {
        rank_of.entry(key.as_str()).or_insert(idx);
    }

    let node_centers: BTreeMap<usize, Point> = scene
        .nodes
        .iter()
        .map(|n| (n.id, n.bbox.center()))
        .collect();

    let mut by_parent: BTreeMap<Option<usize>, Vec<(&ExtractedNode, usize)>> = BTreeMap::new();
    for &leaf in leaves {
        if let Some(key) = leaf.key.as_deref()
            && let Some(&rank) = rank_of.get(key)
        {
            by_parent.entry(leaf.parent).or_default().push((leaf, rank));
        }
    }

    let mut concordant = 0_usize;
    let mut total_pairs = 0_usize;

    for (scope_parent, mut items) in by_parent {
        if items.len() < 2 {
            continue;
        }
        let dir = expected_direction.unwrap_or_else(|| {
            let mut sx = 0.0_f64;
            let mut sy = 0.0_f64;
            for edge in &scene.edges {
                if !edge.is_directed {
                    continue;
                }
                let (Some(sn), Some(tn)) = (edge.source_node, edge.target_node) else {
                    continue;
                };
                let same_scope = scene
                    .nodes
                    .get(sn)
                    .is_some_and(|n| n.parent == scope_parent)
                    && scene
                        .nodes
                        .get(tn)
                        .is_some_and(|n| n.parent == scope_parent);
                if same_scope
                    && let (Some(&sc), Some(&tc)) = (node_centers.get(&sn), node_centers.get(&tn))
                {
                    sx += tc.x - sc.x;
                    sy += tc.y - sc.y;
                }
            }
            if sx.abs() > sy.abs() {
                if sx >= 0.0 {
                    FlowDirection::Right
                } else {
                    FlowDirection::Left
                }
            } else if sy < 0.0 {
                FlowDirection::Up
            } else {
                FlowDirection::Down
            }
        });
        let (ux, uy) = dir.unit_vector();
        let (px, py) = match dir {
            FlowDirection::Down | FlowDirection::Up => (1.0, 0.0),
            FlowDirection::Right | FlowDirection::Left => (0.0, 1.0),
        };
        items.sort_by(|(na, _), (nb, _)| {
            let ca = na.bbox.center();
            let cb = nb.bbox.center();
            let along_a = ca.x * ux + ca.y * uy;
            let along_b = cb.x * ux + cb.y * uy;
            let cross_a = ca.x * px + ca.y * py;
            let cross_b = cb.x * px + cb.y * py;
            along_a
                .total_cmp(&along_b)
                .then_with(|| cross_a.total_cmp(&cross_b))
        });

        for (i, &(_, ri)) in items.iter().enumerate() {
            for &(_, rj) in items.iter().skip(i + 1) {
                if ri == rj {
                    continue;
                }
                total_pairs += 1;
                if ri < rj {
                    concordant += 1;
                }
            }
        }
    }

    if total_pairs == 0 {
        None
    } else {
        #[expect(clippy::cast_precision_loss, reason = "pair counts fit in f64")]
        Some((concordant as f64) / (total_pairs as f64))
    }
}

pub(crate) fn measure(scene: &ExtractedScene, config: &AnalyzeConfig) -> LayoutPatterns {
    let leaves: Vec<&ExtractedNode> = scene.nodes.iter().filter(|n| !n.is_container).collect();
    let boxes: Vec<Rect> = leaves.iter().map(|n| n.bbox).collect();
    let char_size = leaf_char_size(&leaves);

    let reflection_symmetry = reflection_symmetry_score(&leaves, char_size);
    let translational_symmetry = translational_symmetry_score(&leaves, char_size);
    let whitespace_rhythm = whitespace_rhythm_score(&boxes);

    let label_proximity = mean(scene.labels.iter().filter_map(|l| {
        let wire = scene.edges.get(l.owner_edge?)?;
        let distance = wire
            .points
            .windows(2)
            .filter_map(|w| {
                let [a, b] = *w else { return None };
                Some(rect_to_segment_distance(l.bbox, a, b))
            })
            .min_by(f64::total_cmp)?;
        Some(1.0 / (1.0 + distance / l.bbox.height().max(1.0)))
    }));
    let angles = scene.edges.iter().flat_map(|e| {
        let score = |id: Option<usize>, pair: Option<&[Point; 2]>, reverse| {
            let &[a, b] = pair?;
            if reverse {
                port_angle(scene, id?, b, a)
            } else {
                port_angle(scene, id?, a, b)
            }
        };
        [
            score(e.source_node, e.points.first_chunk(), false),
            score(e.target_node, e.points.last_chunk(), true),
        ]
        .into_iter()
        .flatten()
    });
    let order_preservation = order_preservation_score(
        scene,
        &leaves,
        config.expected_node_order.as_deref(),
        config.expected_direction,
    );

    LayoutPatterns {
        reflection_symmetry,
        translational_symmetry,
        whitespace_rhythm,
        shared_channels: channels(scene),
        label_proximity,
        port_angle: mean(angles),
        order_preservation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::extract::{ExtractedEdge, ExtractedLabel};
    use crate::analyzer::{AnalysisMode, SvgDialect};

    fn make_leaf(
        id: usize,
        key: Option<&str>,
        parent: Option<usize>,
        cx: f64,
        cy: f64,
        w: f64,
        h: f64,
    ) -> ExtractedNode {
        ExtractedNode {
            id,
            key: key.map(str::to_owned),
            bbox: Rect::new(cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5),
            outline: Vec::new(),
            is_container: false,
            parent,
        }
    }

    #[test]
    fn reflection_symmetry_handles_varying_widths_and_container_scopes() {
        let sym = ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 400.0,
            canvas_height: 200.0,
            nodes: vec![
                ExtractedNode {
                    id: 0,
                    key: Some("c0".to_owned()),
                    bbox: Rect::new(20.0, 20.0, 380.0, 180.0),
                    outline: Vec::new(),
                    is_container: true,
                    parent: None,
                },
                make_leaf(1, Some("a"), Some(0), 70.0, 100.0, 30.0, 30.0),
                make_leaf(2, Some("b"), Some(0), 200.0, 100.0, 50.0, 30.0),
                make_leaf(3, Some("c"), Some(0), 330.0, 100.0, 70.0, 30.0),
            ],
            edges: Vec::new(),
            labels: Vec::new(),
        };
        let asym = ExtractedScene {
            nodes: vec![
                sym.nodes[0].clone(),
                make_leaf(1, Some("a"), Some(0), 70.0, 100.0, 30.0, 30.0),
                make_leaf(2, Some("b"), Some(0), 130.0, 100.0, 50.0, 30.0),
                make_leaf(3, Some("c"), Some(0), 330.0, 100.0, 70.0, 30.0),
            ],
            ..sym.clone()
        };
        let sym_patterns = measure(&sym, &AnalyzeConfig::default());
        let asym_patterns = measure(&asym, &AnalyzeConfig::default());
        assert!(
            sym_patterns.reflection_symmetry.unwrap() > 0.99,
            "{sym_patterns:?}"
        );
        assert!(
            asym_patterns.reflection_symmetry.unwrap()
                < sym_patterns.reflection_symmetry.unwrap() - 0.2,
            "{asym_patterns:?} vs {sym_patterns:?}"
        );
    }

    #[test]
    fn translational_symmetry_rewards_repeated_rows_and_containers() {
        let regular = ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 500.0,
            canvas_height: 300.0,
            nodes: vec![
                ExtractedNode {
                    id: 0,
                    key: Some("c0".to_owned()),
                    bbox: Rect::new(20.0, 20.0, 220.0, 260.0),
                    outline: Vec::new(),
                    is_container: true,
                    parent: None,
                },
                make_leaf(1, None, Some(0), 120.0, 60.0, 60.0, 30.0),
                make_leaf(2, None, Some(0), 120.0, 140.0, 60.0, 30.0),
                make_leaf(3, None, Some(0), 120.0, 220.0, 60.0, 30.0),
                ExtractedNode {
                    id: 4,
                    key: Some("c1".to_owned()),
                    bbox: Rect::new(260.0, 20.0, 460.0, 260.0),
                    outline: Vec::new(),
                    is_container: true,
                    parent: None,
                },
                make_leaf(5, None, Some(4), 360.0, 60.0, 60.0, 30.0),
                make_leaf(6, None, Some(4), 360.0, 140.0, 60.0, 30.0),
                make_leaf(7, None, Some(4), 360.0, 220.0, 60.0, 30.0),
            ],
            edges: Vec::new(),
            labels: Vec::new(),
        };
        let irregular = ExtractedScene {
            nodes: vec![
                regular.nodes[0].clone(),
                make_leaf(1, None, Some(0), 120.0, 60.0, 60.0, 30.0),
                make_leaf(2, None, Some(0), 120.0, 105.0, 60.0, 30.0),
                make_leaf(3, None, Some(0), 120.0, 230.0, 60.0, 30.0),
                regular.nodes[4].clone(),
                make_leaf(5, None, Some(4), 310.0, 60.0, 60.0, 30.0),
                make_leaf(6, None, Some(4), 400.0, 175.0, 60.0, 30.0),
                make_leaf(7, None, Some(4), 330.0, 235.0, 60.0, 30.0),
            ],
            ..regular.clone()
        };
        let p_reg = measure(&regular, &AnalyzeConfig::default());
        let p_irr = measure(&irregular, &AnalyzeConfig::default());
        assert!(p_reg.translational_symmetry.unwrap() > 0.99, "{p_reg:?}");
        assert!(
            p_irr.translational_symmetry.unwrap() < p_reg.translational_symmetry.unwrap() - 0.2,
            "{p_irr:?} vs {p_reg:?}"
        );
    }

    #[test]
    fn label_proximity_uses_box_boundary_and_order_preservation_tracks_input_order() {
        let mk_scene = |lbl_y0: f64, lbl_y1: f64, swap_bc: bool| ExtractedScene {
            dialect: SvgDialect::Graphfu,
            mode_used: AnalysisMode::Auto,
            canvas_width: 400.0,
            canvas_height: 220.0,
            nodes: vec![
                make_leaf(0, Some("a"), None, 60.0, 100.0, 60.0, 40.0),
                make_leaf(
                    1,
                    Some(if swap_bc { "c" } else { "b" }),
                    None,
                    200.0,
                    100.0,
                    60.0,
                    40.0,
                ),
                make_leaf(
                    2,
                    Some(if swap_bc { "b" } else { "c" }),
                    None,
                    340.0,
                    100.0,
                    60.0,
                    40.0,
                ),
            ],
            edges: vec![ExtractedEdge {
                points: vec![Point::new(90.0, 100.0), Point::new(170.0, 100.0)],
                source_node: Some(0),
                target_node: Some(1),
                is_directed: true,
                has_edge_mask: false,
                hops: Vec::new(),
                hop_spans: Vec::new(),
            }],
            labels: vec![ExtractedLabel {
                bbox: Rect::new(110.0, lbl_y0, 150.0, lbl_y1),
                owner_edge: Some(0),
                owner_node: None,
                has_backdrop: true,
            }],
        };

        let cfg = AnalyzeConfig {
            expected_direction: Some(FlowDirection::Right),
            expected_node_order: Some(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]),
            ..AnalyzeConfig::default()
        };
        let near = measure(&mk_scene(84.0, 98.0, false), &cfg);
        let far = measure(&mk_scene(30.0, 44.0, true), &cfg);

        assert!(near.label_proximity.unwrap() >= 0.85, "{near:?}");
        assert!(far.label_proximity.unwrap() <= 0.25, "{far:?}");
        assert!((near.order_preservation.unwrap() - 1.0).abs() < 1e-9);
        assert!(far.order_preservation.unwrap() < 0.7);
    }
}
