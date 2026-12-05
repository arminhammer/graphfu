//! Multi-objective portfolio candidate scorer aligned with analyzer aesthetics.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{FlowDirection, GraphDocument, Point, Rect};
use crate::layout::{EdgeLayout, NodeLayout};

/// Fast placement-only heuristic score used when pruning large graphs (`> 40` leaf nodes).
#[must_use]
pub fn score_placement_only(
    nodes: &[NodeLayout],
    doc: &GraphDocument,
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    let by_id: BTreeMap<&str, (usize, &NodeLayout)> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), (i, n)))
        .collect();
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    let mut score = 100.0_f64;

    #[expect(clippy::cast_precision_loss, reason = "overlap count fits in f64")]
    {
        score -= (count_leaf_overlaps(&leaves) as f64) * 28.0;
    }

    let mut consistent = 0_usize;
    let mut directed_total = 0_usize;
    let mut total_manhattan = 0.0_f64;
    let mut segs: Vec<(usize, usize, Point, Point)> = Vec::with_capacity(doc.edges.len());

    for edge in &doc.edges {
        let Some(&(si, src)) = by_id.get(edge.source.node_id.as_str()) else {
            continue;
        };
        let Some(&(di, dst)) = by_id.get(edge.target.node_id.as_str()) else {
            continue;
        };
        let sc = src.bbox.center();
        let dc = dst.bbox.center();
        total_manhattan += sc.manhattan(dc);
        if edge.directed && !edge.bidirectional {
            directed_total += 1;
            if moves_along_direction(sc, dc, direction) {
                consistent += 1;
            }
        }
        if si != di {
            segs.push((si, di, sc, dc));
        }
    }

    let straight_crossings = count_straight_crossings(&segs);
    #[expect(clippy::cast_precision_loss, reason = "crossing count fits in f64")]
    {
        let denom_edges = doc.edges.len().max(1) as f64;
        let cross_pen = (35.0 * (straight_crossings as f64 / denom_edges)).min(35.0)
            + (straight_crossings as f64) * 0.25;
        score -= cross_pen;
    }

    if directed_total > 0 {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let consistency = (consistent as f64) / (directed_total as f64);
        score -= (1.0 - consistency) * 16.0;
    }

    if !doc.edges.is_empty() {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let mean_len = total_manhattan / (doc.edges.len() as f64);
        score -= (mean_len / 48.0).min(18.0);
    }

    score -= aspect_and_whitespace_penalty(nodes, &leaves, target_ar);
    score -= grid_track_penalty(&leaves);
    score
}

fn count_straight_crossings(segs: &[(usize, usize, Point, Point)]) -> usize {
    let mut count = 0_usize;
    for (i, &(sa, da, a1, a2)) in segs.iter().enumerate() {
        let (ax0, ax1) = (a1.x.min(a2.x), a1.x.max(a2.x));
        let (ay0, ay1) = (a1.y.min(a2.y), a1.y.max(a2.y));
        for &(sb, db, b1, b2) in segs.iter().skip(i + 1) {
            if sa == sb || sa == db || da == sb || da == db {
                continue;
            }
            if ax1 <= b1.x.min(b2.x)
                || b1.x.max(b2.x) <= ax0
                || ay1 <= b1.y.min(b2.y)
                || b1.y.max(b2.y) <= ay0
            {
                continue;
            }
            if segments_cross_strict(a1, a2, b1, b2) {
                count += 1;
            }
        }
    }
    count
}

fn segments_cross_strict(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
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

/// Unclamped multi-objective ranking score used by `PortfolioEngine` to avoid saturation on large graphs.
#[must_use]
pub fn rank_routed_candidate(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    let mut score = 100.0_f64;

    #[expect(clippy::cast_precision_loss, reason = "defect counts fit in f64")]
    {
        score -= (count_leaf_overlaps(&leaves) as f64) * 30.0;
    }

    let pair_metrics = count_edge_crossings_and_collinear(edges);
    // Crossings that the renderer will bridge with a line hop cost a fraction of a real crossing.
    let bridged: usize = crate::hops::plan_hops_for(nodes, edges, HOP_RADIUS, 0.0)
        .iter()
        .flatten()
        .flatten()
        .map(|h| h.members)
        .sum::<usize>()
        .min(pair_metrics.crossings);
    let edge_node_hits = count_edge_node_hits(nodes, edges);
    let label_hits = count_label_overlaps_estimate(nodes, edges);
    let label_count = edges
        .iter()
        .filter(|e| e.label.is_some() && e.label_pos.is_some())
        .count()
        + nodes
            .iter()
            .filter(|n| n.is_container && !n.label.is_empty())
            .count();

    #[expect(
        clippy::cast_precision_loss,
        reason = "crossing/overlap counts fit in f64"
    )]
    {
        let denom_edges = edges.len().max(1) as f64;
        let denom_labels = label_count.max(1) as f64;
        let effective_crossings =
            (pair_metrics.crossings - bridged) as f64 + BRIDGED_CROSSING_WEIGHT * (bridged as f64);
        let cross_pen =
            (38.0 * (effective_crossings / denom_edges)).min(38.0) + effective_crossings * 1.25;
        let col_pen = (18.0 * (pair_metrics.col_pairs as f64 / denom_edges)
            + 3.5 * (pair_metrics.col_pairs.min(3) as f64)
            + pair_metrics.collinear_px * 0.025)
            .min(24.0);
        let crowd_pen = (6.0 * (pair_metrics.crowded_pairs as f64 / denom_edges)
            + 2.5 * (pair_metrics.crowded_pairs.min(4) as f64))
            .min(10.0);
        let edge_node_pen = (22.0 * (edge_node_hits as f64 / denom_edges)
            + 6.0 * (edge_node_hits.min(4) as f64)
            + (edge_node_hits as f64) * 1.5)
            .min(40.0);
        let label_pen = (14.0 * (label_hits as f64 / denom_labels)
            + 2.5 * (label_hits.min(6) as f64)
            + (label_hits as f64) * 0.5)
            .min(25.0);
        score -= cross_pen + col_pen + crowd_pen + edge_node_pen + label_pen;
    }

    let mut total_bends = 0_usize;
    let mut total_len = 0.0_f64;

    for edge in edges {
        total_bends += edge.polyline.len().saturating_sub(2);
        for win in edge.polyline.windows(2) {
            if let (Some(&a), Some(&b)) = (win.first(), win.get(1)) {
                total_len += a.manhattan(b);
            }
        }
    }

    if let Some(consistency) = scope_aware_flow_consistency(nodes, edges, direction) {
        score -= (1.0 - consistency) * 14.0;
    }

    if !edges.is_empty() {
        #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
        let denom = edges.len() as f64;
        #[expect(clippy::cast_precision_loss, reason = "bends fit in f64")]
        let mean_bends = (total_bends as f64) / denom;
        let mean_len = total_len / denom;
        score -= (mean_bends * 2.2).min(12.0);
        score -= (mean_len / 55.0).min(14.0);
    }

    score -= aspect_and_whitespace_penalty(nodes, &leaves, target_ar);
    score -= grid_track_penalty(&leaves);
    score -= compactness_penalty(nodes, edges, &leaves);
    score
}

/// Base line-hop radius assumed when ranking (matches `SvgRenderOptions::edge_hop_radius`).
const HOP_RADIUS: f64 = 5.0;
/// Fraction of a real crossing charged for a hop-bridged crossing (matches the analyzer).
const BRIDGED_CROSSING_WEIGHT: f64 = 0.2;
/// Node-area density at which the density term saturates (matches the analyzer).
const TARGET_NODE_AREA_RATIO: f64 = 0.16;
/// Mean-edge-length / `sqrt(canvas area)` below which the economy term saturates.
const ECONOMY_FLOOR: f64 = 0.12;
/// Ratio span over which the economy term falls from `1.0` to `0.0`.
const ECONOMY_SPAN: f64 = 0.28;

/// Mirror of the analyzer's `compactness_score` penalty (`14 * (1 - compactness)`), computed from
/// the node/edge extent plus the renderer's outer margin.
fn compactness_penalty(nodes: &[NodeLayout], edges: &[EdgeLayout], leaves: &[&NodeLayout]) -> f64 {
    if leaves.is_empty() {
        return 0.0;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for n in nodes {
        x0 = x0.min(n.bbox.x);
        y0 = y0.min(n.bbox.y);
        x1 = x1.max(n.bbox.right());
        y1 = y1.max(n.bbox.bottom());
    }
    let mut total_len = 0.0_f64;
    for e in edges {
        for p in &e.polyline {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        total_len += e
            .polyline
            .windows(2)
            .filter_map(|w| Some(w.first()?.manhattan(*w.get(1)?)))
            .sum::<f64>();
    }
    let area = ((x1 - x0) + 48.0).max(1.0) * ((y1 - y0) + 48.0).max(1.0);
    let leaf_area: f64 = leaves.iter().map(|n| n.bbox.area()).sum();
    let density = (leaf_area / area / TARGET_NODE_AREA_RATIO).clamp(0.0, 1.0);
    let economy = if edges.is_empty() {
        1.0
    } else {
        #[expect(clippy::cast_precision_loss, reason = "edge count fits in f64")]
        let mean_len = total_len / (edges.len() as f64);
        1.0 - ((mean_len / area.sqrt() - ECONOMY_FLOOR) / ECONOMY_SPAN).clamp(0.0, 1.0)
    };
    14.0 * (1.0 - (density * economy).sqrt())
}

/// Hard routing defects in a candidate, by kind: `[leaf overlaps, edges cutting through nodes,
/// collinear edge pairs, estimated label collisions]`.
///
/// Used as a gate (not a weighted term): a denser candidate may only displace a cleaner one if it
/// is no worse in *every* kind, so compactness can neither add defects nor trade one for another.
#[must_use]
pub fn defect_vector(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> [usize; 4] {
    let leaves: Vec<&NodeLayout> = nodes.iter().filter(|n| !n.is_container).collect();
    [
        count_leaf_overlaps(&leaves),
        count_edge_node_hits(nodes, edges),
        count_edge_crossings_and_collinear(edges).col_pairs,
        count_label_overlaps_estimate(nodes, edges),
    ]
}

/// Complete multi-objective score combining topology, geometry, routing, and diagram aesthetics.
#[must_use]
pub fn score_routed_candidate(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
    target_ar: Option<f64>,
) -> f64 {
    rank_routed_candidate(nodes, edges, direction, target_ar).clamp(0.0, 100.0)
}

fn count_leaf_overlaps(leaves: &[&NodeLayout]) -> usize {
    let mut count = 0_usize;
    for (i, a) in leaves.iter().enumerate() {
        for b in leaves.iter().skip(i + 1) {
            if a.bbox.overlaps_with_margin(b.bbox, -1e-3) {
                count += 1;
            }
        }
    }
    count
}

fn moves_along_direction(a: Point, b: Point, dir: FlowDirection) -> bool {
    match dir {
        FlowDirection::Down => b.y > a.y + 4.0,
        FlowDirection::Up => b.y < a.y - 4.0,
        FlowDirection::Right => b.x > a.x + 4.0,
        FlowDirection::Left => b.x < a.x - 4.0,
    }
}

struct EdgePairMetrics {
    crossings: usize,
    col_pairs: usize,
    collinear_px: f64,
    crowded_pairs: usize,
}

fn lca_container_str<'a>(
    parent_of: &BTreeMap<&'a str, Option<&'a str>>,
    src: &str,
    dst: &str,
) -> Option<&'a str> {
    let mut s_anc: Vec<&'a str> = Vec::new();
    let mut cur = parent_of.get(src).copied().flatten();
    for _ in 0..parent_of.len() {
        let Some(p) = cur else {
            break;
        };
        s_anc.push(p);
        cur = parent_of.get(p).copied().flatten();
    }

    let mut cur_t = parent_of.get(dst).copied().flatten();
    for _ in 0..parent_of.len() {
        let Some(p) = cur_t else {
            break;
        };
        if s_anc.contains(&p) {
            return Some(p);
        }
        cur_t = parent_of.get(p).copied().flatten();
    }
    None
}

fn scope_aware_flow_consistency(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    direction: FlowDirection,
) -> Option<f64> {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut by_scope: BTreeMap<Option<&str>, Vec<(Point, Point)>> = BTreeMap::new();
    let mut total = 0_usize;

    for edge in edges {
        if !edge.directed || edge.bidirectional {
            continue;
        }
        let (Some(&first), Some(&last)) = (edge.polyline.first(), edge.polyline.last()) else {
            continue;
        };
        let scope = lca_container_str(
            &parent_of,
            edge.source.node_id.as_str(),
            edge.target.node_id.as_str(),
        );
        by_scope.entry(scope).or_default().push((first, last));
        total += 1;
    }

    if total == 0 {
        return None;
    }

    let mut consistent = 0_usize;
    for (scope, pairs) in by_scope {
        let best = if scope.is_some() && pairs.len() >= 2 {
            [
                FlowDirection::Down,
                FlowDirection::Right,
                FlowDirection::Up,
                FlowDirection::Left,
            ]
            .into_iter()
            .map(|dir| {
                pairs
                    .iter()
                    .filter(|&&(a, b)| moves_along_direction(a, b, dir))
                    .count()
            })
            .max()
            .unwrap_or(0)
        } else {
            pairs
                .iter()
                .filter(|&&(a, b)| moves_along_direction(a, b, direction))
                .count()
        };
        consistent += best;
    }

    #[expect(clippy::cast_precision_loss, reason = "edge counts fit in f64")]
    Some((consistent as f64) / (total as f64))
}

pub(super) fn crossings(edges: &[EdgeLayout]) -> usize {
    count_edge_crossings_and_collinear(edges).crossings
}

fn count_edge_crossings_and_collinear(edges: &[EdgeLayout]) -> EdgePairMetrics {
    let mut crossings = 0_usize;
    let mut col_pairs = 0_usize;
    let mut collinear = 0.0_f64;
    let mut crowded_pairs = 0_usize;

    for (i, ea) in edges.iter().enumerate() {
        for eb in edges.iter().skip(i + 1) {
            let mut pair_collinear = false;
            let mut pair_crowded_px = 0.0_f64;
            for wa in ea.polyline.windows(2) {
                let (Some(&a1), Some(&a2)) = (wa.first(), wa.get(1)) else {
                    continue;
                };
                let ah = (a1.y - a2.y).abs() <= 1e-4;
                for wb in eb.polyline.windows(2) {
                    let (Some(&b1), Some(&b2)) = (wb.first(), wb.get(1)) else {
                        continue;
                    };
                    let bh = (b1.y - b2.y).abs() <= 1e-4;
                    if ah == bh {
                        let gap = if ah {
                            (a1.y - b1.y).abs()
                        } else {
                            (a1.x - b1.x).abs()
                        };
                        let ov = if ah {
                            (a1.x.max(a2.x).min(b1.x.max(b2.x))
                                - a1.x.min(a2.x).max(b1.x.min(b2.x)))
                            .max(0.0)
                        } else {
                            (a1.y.max(a2.y).min(b1.y.max(b2.y))
                                - a1.y.min(a2.y).max(b1.y.min(b2.y)))
                            .max(0.0)
                        };
                        if gap <= 3.0 && ov >= 6.0 {
                            collinear += ov;
                            pair_collinear = true;
                        } else if gap > 3.0 && gap <= 8.0 && ov > 0.0 {
                            pair_crowded_px += ov;
                        }
                    } else if ah {
                        let y = a1.y;
                        let x = b1.x;
                        if x > a1.x.min(a2.x) + 1.0
                            && x < a1.x.max(a2.x) - 1.0
                            && y > b1.y.min(b2.y) + 1.0
                            && y < b1.y.max(b2.y) - 1.0
                        {
                            crossings += 1;
                        }
                    } else {
                        let x = a1.x;
                        let y = b1.y;
                        if x > b1.x.min(b2.x) + 1.0
                            && x < b1.x.max(b2.x) - 1.0
                            && y > a1.y.min(a2.y) + 1.0
                            && y < a1.y.max(a2.y) - 1.0
                        {
                            crossings += 1;
                        }
                    }
                }
            }
            if pair_collinear {
                col_pairs += 1;
            } else if pair_crowded_px >= 18.0 {
                crowded_pairs += 1;
            }
        }
    }

    EdgePairMetrics {
        crossings,
        col_pairs,
        collinear_px: collinear,
        crowded_pairs,
    }
}

fn count_label_overlaps_estimate(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let label_boxes: Vec<(usize, Rect)> = edges
        .iter()
        .enumerate()
        .filter_map(|(idx, edge)| {
            let text = edge.label.as_deref()?;
            let pos = edge.label_pos?;
            let (w, h) = crate::layout::sizing::estimate_text_box(text, 11.5);
            Some((
                idx,
                Rect::new(
                    pos.x - w * 0.5 - 3.0,
                    pos.y - h * 0.5 - 2.0,
                    w + 6.0,
                    h + 4.0,
                ),
            ))
        })
        .collect();
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut hits = 0_usize;

    for (pos_idx, &(edge_idx, rect)) in label_boxes.iter().enumerate() {
        for &(_, other_rect) in label_boxes.iter().skip(pos_idx + 1) {
            if rect.overlaps_with_margin(other_rect, -1.0) {
                hits += 1;
            }
        }
        let Some(owner) = edges.get(edge_idx) else {
            continue;
        };
        let src = owner.source.node_id.as_str();
        let dst = owner.target.node_id.as_str();
        for node in nodes {
            if node.is_container {
                let encloses_endpoint =
                    crate::layout::routing::is_ancestor_or_same(&parent_of, src, node.id.as_str())
                        || crate::layout::routing::is_ancestor_or_same(
                            &parent_of,
                            dst,
                            node.id.as_str(),
                        );
                let hit_rect = if encloses_endpoint {
                    let Some(header) = super::routing::container_header_obstacle(node) else {
                        continue;
                    };
                    header
                } else {
                    node.bbox
                };
                if rect.overlaps_with_margin(hit_rect, -0.5) {
                    hits += 1;
                }
            } else if rect.overlaps_with_margin(node.bbox, -0.5) {
                hits += 1;
            }
        }
        for (other_idx, other_edge) in edges.iter().enumerate() {
            if other_idx == edge_idx {
                continue;
            }
            if other_edge
                .polyline
                .windows(2)
                .any(|win| match (win.first(), win.get(1)) {
                    (Some(&a), Some(&b)) => segment_hits_rect(a, b, rect),
                    _ => false,
                })
            {
                hits += 1;
            }
        }
    }

    for container in nodes
        .iter()
        .filter(|n| n.is_container && !n.label.is_empty())
    {
        let text = super::sizing::clean_display_text(crate::ir::NodeShape::Text, &container.label);
        let (tw, th) = super::sizing::estimate_text_box(&text, 13.0);
        let hdr_rect = Rect::new(container.bbox.x + 12.0, container.bbox.y + 7.0, tw, th);
        if hdr_rect.right() > container.bbox.right() - 2.0 {
            hits += 1;
        }
        for other in nodes {
            if !other.is_container && hdr_rect.overlaps_with_margin(other.bbox, -1.0) {
                hits += 1;
            }
        }
    }

    hits
}

fn count_edge_node_hits(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    let mut hits = 0;
    visit_edge_node_hits(nodes, edges, |_, _| hits += 1);
    hits
}

pub(super) fn visit_edge_node_hits<'a>(
    nodes: &'a [NodeLayout],
    edges: &[EdgeLayout],
    mut visit: impl FnMut(&EdgeLayout, &'a NodeLayout),
) {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();

    for edge in edges {
        let src = edge.source.node_id.as_str();
        let dst = edge.target.node_id.as_str();
        let related = crate::layout::routing::is_ancestor_or_same(&parent_of, src, dst)
            || crate::layout::routing::is_ancestor_or_same(&parent_of, dst, src);

        for node in nodes {
            let is_endpoint = node.id == src || node.id == dst;
            let obstacle_rect = if is_endpoint {
                if related || node.bbox.width <= 16.0 || node.bbox.height <= 16.0 {
                    continue;
                }
                Rect::new(
                    node.bbox.x + 6.0,
                    node.bbox.y + 6.0,
                    node.bbox.width - 12.0,
                    node.bbox.height - 12.0,
                )
            } else if node.is_container {
                let encloses_endpoint =
                    crate::layout::routing::is_ancestor_or_same(&parent_of, src, node.id.as_str())
                        || crate::layout::routing::is_ancestor_or_same(
                            &parent_of,
                            dst,
                            node.id.as_str(),
                        );
                if encloses_endpoint {
                    if !node.label.is_empty() && container_header_cut(node, edge) {
                        visit(edge, node);
                    }
                    continue;
                }
                node.bbox
            } else {
                node.bbox
            };

            if edge
                .polyline
                .windows(2)
                .any(|win| match (win.first(), win.get(1)) {
                    (Some(&a), Some(&b)) => segment_hits_rect(a, b, obstacle_rect),
                    _ => false,
                })
            {
                visit(edge, node);
            }
        }
    }
}

fn container_header_cut(container: &NodeLayout, edge: &EdgeLayout) -> bool {
    let (tw, _) = crate::layout::sizing::estimate_text_box(&container.label, 13.0);
    // Matches the analyzer's `min_y + 1 ..= min_y + 28` strip; `segment_hits_rect` insets by 1px,
    // so the rect is one pixel taller.
    let h_strip = 28.0_f64.min((container.bbox.height - 2.0).max(1.0));
    let header_strip = Rect::new(
        container.bbox.x + 2.0,
        container.bbox.y + 1.0,
        (container.bbox.width - 4.0).max(1.0),
        h_strip,
    );
    let max_title_w = (container.bbox.width - 12.0).max(1.0);
    let title_zone = Rect::new(
        container.bbox.x + 10.0,
        container.bbox.y + 1.0,
        (tw + 4.0).min(max_title_w),
        h_strip,
    );
    edge.polyline.windows(2).any(|win| {
        let (Some(&a), Some(&b)) = (win.first(), win.get(1)) else {
            return false;
        };
        if segment_hits_rect(a, b, title_zone) {
            return true;
        }
        let is_horiz = (a.y - b.y).abs() <= 4.0 && (a.x - b.x).abs() >= 12.0;
        is_horiz
            && a.y >= header_strip.y - 0.01
            && a.y <= header_strip.bottom() - 1.0 + 0.01
            && a.x.max(b.x) >= header_strip.x
            && a.x.min(b.x) <= header_strip.right()
    })
}

pub(crate) fn segment_hits_rect(a: Point, b: Point, r: Rect) -> bool {
    let min_x = a.x.min(b.x);
    let max_x = a.x.max(b.x);
    let min_y = a.y.min(b.y);
    let max_y = a.y.max(b.y);
    if (a.y - b.y).abs() <= 1e-4 {
        a.y > r.y + 1.0 && a.y < r.bottom() - 1.0 && max_x > r.x + 1.0 && min_x < r.right() - 1.0
    } else {
        a.x > r.x + 1.0 && a.x < r.right() - 1.0 && max_y > r.y + 1.0 && min_y < r.bottom() - 1.0
    }
}

fn aspect_and_whitespace_penalty(
    nodes: &[NodeLayout],
    leaves: &[&NodeLayout],
    target_ar: Option<f64>,
) -> f64 {
    if leaves.is_empty() {
        return 0.0;
    }
    let mut bbox = Rect::default();
    let mut first = true;
    let mut leaf_area = 0.0_f64;
    for node in leaves {
        leaf_area += node.bbox.area();
        if first {
            bbox = node.bbox;
            first = false;
        } else {
            let nx = bbox.x.min(node.bbox.x);
            let ny = bbox.y.min(node.bbox.y);
            let nr = bbox.right().max(node.bbox.right());
            let nb = bbox.bottom().max(node.bbox.bottom());
            bbox = Rect::new(nx, ny, nr - nx, nb - ny);
        }
    }
    let ar = (bbox.width / bbox.height.max(1.0)).clamp(0.1, 10.0);
    let ar_pen = target_ar.map_or_else(
        || {
            let ar_sym = ar.max(1.0 / ar);
            ((ar_sym / 1.45).ln().max(0.0) * 6.5).min(9.0)
        },
        |target| ((ar / target.clamp(0.2, 5.0)).ln().abs() * 5.0).min(8.0),
    );
    let occ = (leaf_area / bbox.area().max(1.0)).clamp(0.0, 1.0);
    let ws_pen = ((1.0 - occ) * 6.0).min(6.0);

    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut container_sparsity_pen = 0.0_f64;
    for container in nodes.iter().filter(|n| n.is_container) {
        let mut child_count = 0_usize;
        let mut child_area = 0.0_f64;
        for leaf in leaves {
            if crate::layout::routing::is_ancestor_or_same(
                &parent_of,
                leaf.id.as_str(),
                container.id.as_str(),
            ) {
                child_count += 1;
                child_area += leaf.bbox.area();
            }
        }
        if child_count >= 2 {
            let c_occ = (child_area / container.bbox.area().max(1.0)).clamp(0.0, 1.0);
            if c_occ < 0.14 {
                container_sparsity_pen += (0.14 - c_occ) * 24.0;
            }
        }
    }

    ar_pen + ws_pen + container_sparsity_pen.min(6.0)
}

fn grid_track_penalty(leaves: &[&NodeLayout]) -> f64 {
    if leaves.len() <= 2 {
        return 0.0;
    }
    let mut xs: BTreeSet<i64> = BTreeSet::new();
    let mut ys: BTreeSet<i64> = BTreeSet::new();
    for node in leaves {
        let c = node.bbox.center();
        #[expect(clippy::cast_possible_truncation, reason = "track bucketing by 10px")]
        {
            xs.insert((c.x / 10.0).round() as i64);
            ys.insert((c.y / 10.0).round() as i64);
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "counts fit in f64")]
    let tracks = (xs.len() + ys.len()) as f64;
    #[expect(clippy::cast_precision_loss, reason = "node count fits in f64")]
    let n = leaves.len() as f64;
    let excess = (tracks - 2.0 * n.sqrt()).max(0.0);
    (excess * 0.45).min(6.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, NodeShape, VisualStyle};

    fn make_node(
        id: &str,
        parent_id: Option<&str>,
        is_container: bool,
        bbox: Rect,
        label: &str,
    ) -> NodeLayout {
        NodeLayout {
            id: id.to_owned(),
            parent_id: parent_id.map(str::to_owned),
            is_container,
            label: label.to_owned(),
            shape: NodeShape::Rectangle,
            bbox,
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }
    }

    fn make_edge(id: &str, src: &str, dst: &str, pts: Vec<Point>) -> EdgeLayout {
        EdgeLayout {
            id: id.to_owned(),
            source: EndpointRef {
                node_id: src.to_owned(),
                port_id: None,
            },
            target: EndpointRef {
                node_id: dst.to_owned(),
                port_id: None,
            },
            label: None,
            directed: true,
            bidirectional: false,
            polyline: pts,
            label_pos: None,
            style: EdgeVisualStyle::default(),
        }
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one scenario per defect class")]
    fn scorer_penalizes_near_parallel_crowding_and_header_defects_and_allows_2d_subflow() {
        // 1) Near-parallel crowding (4.5px vs 14px)
        let n_base = vec![
            make_node("a", None, false, Rect::new(20.0, 40.0, 60.0, 50.0), "A"),
            make_node("b", None, false, Rect::new(280.0, 40.0, 60.0, 50.0), "B"),
            make_node("c", None, false, Rect::new(20.0, 110.0, 60.0, 40.0), "C"),
            make_node("d", None, false, Rect::new(280.0, 110.0, 60.0, 40.0), "D"),
        ];
        let e_crowded = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(80.0, 60.0), Point::new(280.0, 60.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![
                    Point::new(80.0, 120.0),
                    Point::new(110.0, 120.0),
                    Point::new(110.0, 64.5),
                    Point::new(250.0, 64.5),
                    Point::new(250.0, 120.0),
                    Point::new(280.0, 120.0),
                ],
            ),
        ];
        let e_spaced = vec![
            make_edge(
                "e0",
                "a",
                "b",
                vec![Point::new(80.0, 60.0), Point::new(280.0, 60.0)],
            ),
            make_edge(
                "e1",
                "c",
                "d",
                vec![
                    Point::new(80.0, 120.0),
                    Point::new(110.0, 120.0),
                    Point::new(110.0, 74.0),
                    Point::new(250.0, 74.0),
                    Point::new(250.0, 120.0),
                    Point::new(280.0, 120.0),
                ],
            ),
        ];
        let s_crowded =
            score_routed_candidate(&n_base, &e_crowded, FlowDirection::Right, Some(1.35));
        let s_spaced = score_routed_candidate(&n_base, &e_spaced, FlowDirection::Right, Some(1.35));
        assert!(
            s_crowded + 3.0 < s_spaced,
            "expected crowded ({s_crowded}) + 3 < spaced ({s_spaced})"
        );

        // 2) Container header overflow + edge header cut vs clean vertical exit
        let n_bad_hdr = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(20.0, 40.0, 140.0, 140.0),
                "Extremely Long Container Title Overflowing",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(50.0, 90.0, 80.0, 40.0),
                "A",
            ),
            make_node("top", None, false, Rect::new(50.0, 0.0, 80.0, 24.0), "Top"),
        ];
        let e_hdr = vec![make_edge(
            "e0",
            "c0.a",
            "top",
            vec![Point::new(90.0, 90.0), Point::new(90.0, 24.0)],
        )];
        let n_clean_hdr = vec![
            make_node(
                "c0",
                None,
                true,
                Rect::new(20.0, 40.0, 200.0, 140.0),
                "Core",
            ),
            make_node(
                "c0.a",
                Some("c0"),
                false,
                Rect::new(100.0, 90.0, 80.0, 40.0),
                "A",
            ),
            make_node("top", None, false, Rect::new(100.0, 0.0, 80.0, 24.0), "Top"),
        ];
        let e_clean_hdr = vec![make_edge(
            "e0",
            "c0.a",
            "top",
            vec![Point::new(140.0, 90.0), Point::new(140.0, 24.0)],
        )];
        let s_bad_hdr = score_routed_candidate(&n_bad_hdr, &e_hdr, FlowDirection::Up, Some(1.35));
        let s_clean_hdr =
            score_routed_candidate(&n_clean_hdr, &e_clean_hdr, FlowDirection::Up, Some(1.35));
        assert!(
            s_bad_hdr + 5.0 < s_clean_hdr,
            "expected header defects ({s_bad_hdr}) + 5 < clean ({s_clean_hdr})"
        );

        // 3) Scope-aware 2D sub-container horizontal flow inside vertical diagram
        let n_2d = vec![
            make_node(
                "top",
                None,
                false,
                Rect::new(150.0, 10.0, 80.0, 40.0),
                "Top",
            ),
            make_node("c", None, true, Rect::new(20.0, 80.0, 360.0, 100.0), "Row"),
            make_node(
                "c.a",
                Some("c"),
                false,
                Rect::new(40.0, 115.0, 80.0, 40.0),
                "A",
            ),
            make_node(
                "c.b",
                Some("c"),
                false,
                Rect::new(160.0, 115.0, 80.0, 40.0),
                "B",
            ),
            make_node(
                "c.c",
                Some("c"),
                false,
                Rect::new(280.0, 115.0, 80.0, 40.0),
                "C",
            ),
            make_node(
                "bot",
                None,
                false,
                Rect::new(150.0, 220.0, 80.0, 40.0),
                "Bot",
            ),
        ];
        let e_2d = vec![
            make_edge(
                "e0",
                "top",
                "c.a",
                vec![Point::new(190.0, 50.0), Point::new(80.0, 115.0)],
            ),
            make_edge(
                "e1",
                "c.a",
                "c.b",
                vec![Point::new(120.0, 135.0), Point::new(160.0, 135.0)],
            ),
            make_edge(
                "e2",
                "c.b",
                "c.c",
                vec![Point::new(240.0, 135.0), Point::new(280.0, 135.0)],
            ),
            make_edge(
                "e3",
                "c.c",
                "bot",
                vec![Point::new(320.0, 155.0), Point::new(190.0, 220.0)],
            ),
        ];
        let s_2d = score_routed_candidate(&n_2d, &e_2d, FlowDirection::Down, Some(1.35));
        // Compactness is scored separately; this test is about the flow penalty only.
        let compactness = compactness_penalty(
            &n_2d,
            &e_2d,
            &n_2d.iter().filter(|n| !n.is_container).collect::<Vec<_>>(),
        );
        // If horizontal sub-flow were penalized globally at 14 pts * 0.5 = 7 pts, it would score < 90.
        assert!(
            s_2d + compactness >= 90.0,
            "expected scope-aware 2D container flow to score >= 90 before compactness, got {}",
            s_2d + compactness
        );
    }
}
