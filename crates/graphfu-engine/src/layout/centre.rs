//! Final tidy-up of edge ends: a lone edge leaves and enters at the middle of a face, and a
//! near-straight one is straight. Compaction lets ends slide to the corners.

use std::collections::BTreeMap;

use super::{EdgeLayout, LayoutResult, NodeLayout, routing, scorer};
use crate::ir::{NodeShape, Point};
use crate::num::{Cast as _, Portable as _};

/// Closest an end may sit to a corner, and to another end on the same face.
const CORNER: f64 = 8.0;
const SPACING: f64 = 12.0;
/// Room a leg keeps from a box it only passes.
const CLEARANCE: f64 = 10.0;
/// How far a straight edge steps back from the middle when the middle is taken.
const STEP: f64 = 4.0;

/// One end of an edge on a face that may be moved along.
#[derive(Clone, Copy)]
struct Face {
    /// True for a top or bottom face, where the end moves in `x`.
    horizontal: bool,
    /// Coordinate of the face itself, on the other axis.
    line: f64,
    lo: f64,
    hi: f64,
    at: f64,
}

impl Face {
    fn of(node: &NodeLayout, end: Point, port: bool) -> Option<Self> {
        if port || node.is_container || node.shape == NodeShape::SqlTable {
            return None;
        }
        let b = node.bbox;
        let horizontal = (end.y - b.y).abs() < 0.01 || (end.y - b.bottom()).abs() < 0.01;
        let vertical = (end.x - b.x).abs() < 0.01 || (end.x - b.right()).abs() < 0.01;
        if horizontal == vertical {
            return None;
        }
        // The straight part of the outline: a cylinder's sides stop at its curved caps.
        let cap = if node.shape == NodeShape::Cylinder && vertical {
            crate::svg::cylinder_radius(b)
        } else {
            CORNER
        };
        let (lo, hi, line, at) = if horizontal {
            (b.x + CORNER, b.right() - CORNER, end.y, end.x)
        } else {
            (b.y + cap, b.bottom() - cap, end.x, end.y)
        };
        Some(Self {
            horizontal,
            line,
            lo,
            hi,
            at,
        })
    }

    const fn middle(self) -> f64 {
        f64::midpoint(self.lo, self.hi)
    }

    /// Ends of other edges on the same face.
    fn others(self, edges: &[EdgeLayout], skip: usize) -> Vec<f64> {
        edges
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .flat_map(|(_, e)| [e.polyline.first(), e.polyline.last()])
            .flatten()
            .filter_map(|p| {
                let (at, line) = if self.horizontal {
                    (p.x, p.y)
                } else {
                    (p.y, p.x)
                };
                ((line - self.line).abs() < 0.01
                    && at >= self.lo - CORNER
                    && at <= self.hi + CORNER)
                    .then_some(at)
            })
            .collect()
    }

    /// Whether the end may move to `to` without crowding or passing another end.
    fn admits(self, to: f64, others: &[f64]) -> bool {
        to >= self.lo - 0.01
            && to <= self.hi + 0.01
            && others
                .iter()
                .all(|&o| (to - o).abs() >= SPACING && (to - o) * (self.at - o) > 0.0)
    }
}

/// Center-to-center L-bends for a straight edge squeezed into a narrow corner-only overlap.
fn corner_l_bends(
    (src_node, src, src_lone): (&NodeLayout, Face, bool),
    (dst_node, dst, dst_lone): (&NodeLayout, Face, bool),
    edges: &[EdgeLayout],
    idx: usize,
) -> Vec<Vec<Point>> {
    let overlap = src.hi.min(dst.hi) - src.lo.max(dst.lo);
    if overlap >= SPACING
        || (src.middle() >= dst.lo && src.middle() <= dst.hi)
        || (dst.middle() >= src.lo && dst.middle() <= src.hi)
    {
        return Vec::new();
    }
    let (sb, db) = (src_node.bbox, dst_node.bbox);
    let (sc, dc) = (sb.center(), db.center());
    let mut out = Vec::new();

    if src.horizontal {
        let sx = if dc.x >= sc.x { sb.right() } else { sb.x };
        let start = Point::new(sx, sc.y);
        let corner = Point::new(dc.x, sc.y);
        let end = Point::new(dc.x, dst.line);
        if dst_lone
            && (dc.x - sx) * (dc.x - sc.x) > 0.0
            && (dc.x - sx).abs() >= routing::MIN_ARROW_RUN
            && (end.y - corner.y).abs() >= routing::MIN_ARROW_RUN
            && Face::of(src_node, start, false).is_some_and(|f| f.others(edges, idx).is_empty())
        {
            out.push(vec![start, corner, end]);
        }
        let dx = if sc.x >= dc.x { db.right() } else { db.x };
        let start = Point::new(sc.x, src.line);
        let corner = Point::new(sc.x, dc.y);
        let end = Point::new(dx, dc.y);
        if src_lone
            && (dx - sc.x) * (dc.x - sc.x) > 0.0
            && (dx - sc.x).abs() >= routing::MIN_ARROW_RUN
            && (corner.y - start.y).abs() >= routing::MIN_ARROW_RUN
            && Face::of(dst_node, end, false).is_some_and(|f| f.others(edges, idx).is_empty())
        {
            out.push(vec![start, corner, end]);
        }
    } else {
        let sy = if dc.y >= sc.y { sb.bottom() } else { sb.y };
        let start = Point::new(sc.x, sy);
        let corner = Point::new(sc.x, dc.y);
        let end = Point::new(dst.line, dc.y);
        if dst_lone
            && (dc.y - sy) * (dc.y - sc.y) > 0.0
            && (dc.y - sy).abs() >= routing::MIN_ARROW_RUN
            && (end.x - corner.x).abs() >= routing::MIN_ARROW_RUN
            && Face::of(src_node, start, false).is_some_and(|f| f.others(edges, idx).is_empty())
        {
            out.push(vec![start, corner, end]);
        }
        let dy = if sc.y >= dc.y { db.bottom() } else { db.y };
        let start = Point::new(src.line, sc.y);
        let corner = Point::new(dc.x, sc.y);
        let end = Point::new(dc.x, dy);
        if src_lone
            && (dy - sc.y) * (dc.y - sc.y) > 0.0
            && (dy - sc.y).abs() >= routing::MIN_ARROW_RUN
            && (corner.x - start.x).abs() >= routing::MIN_ARROW_RUN
            && Face::of(dst_node, end, false).is_some_and(|f| f.others(edges, idx).is_empty())
        {
            out.push(vec![start, corner, end]);
        }
    }
    out
}

/// Better-centred routes for edge `idx`, best first.
fn proposals(nodes: &[NodeLayout], edges: &[EdgeLayout], idx: usize) -> Vec<Vec<Point>> {
    let Some(edge) = edges.get(idx) else {
        return Vec::new();
    };
    let poly = &edge.polyline;
    let (Some(&first), Some(&last)) = (poly.first(), poly.last()) else {
        return Vec::new();
    };
    if edge.source.node_id == edge.target.node_id {
        return Vec::new();
    }
    let find_node = |id: &str| nodes.iter().find(|n| n.id == id);
    let (Some(src_node), Some(dst_node)) = (
        find_node(&edge.source.node_id),
        find_node(&edge.target.node_id),
    ) else {
        return Vec::new();
    };
    let (Some(src), Some(dst)) = (
        Face::of(src_node, first, edge.source.port_id.is_some()),
        Face::of(dst_node, last, edge.target.port_id.is_some()),
    ) else {
        return Vec::new();
    };
    let (src_others, dst_others) = (src.others(edges, idx), dst.others(edges, idx));
    let mut out = Vec::new();

    // A straight edge squeezed into a narrow corner-only overlap becomes a center-to-center L-bend.
    let parallel = src.horizontal == dst.horizontal;
    if parallel && poly.len() == 2 {
        out.extend(corner_l_bends(
            (src_node, src, src_others.is_empty()),
            (dst_node, dst, dst_others.is_empty()),
            edges,
            idx,
        ));
    }

    // A straight edge, or a tiny sub-spacing step between parallel legs, can become one segment.
    let tiny_step = poly.len() == 4 && (src.at - dst.at).abs() < SPACING;
    if parallel && (poly.len() == 2 || tiny_step) {
        let mut targets = Vec::new();
        match (src_others.is_empty(), dst_others.is_empty()) {
            (true, true) => {
                let (small, large) = if src.hi - src.lo <= dst.hi - dst.lo {
                    (src, dst)
                } else {
                    (dst, src)
                };
                targets.extend([small.middle(), large.middle()]);
            }
            (true, false) => targets.push(src.middle()),
            (false, true) => targets.push(dst.middle()),
            (false, false) => {}
        }
        if tiny_step {
            targets.extend([dst.at, src.at]);
        }
        // Failing the middle, the nearest coordinate to it on the way back to where it was.
        if let Some(&wanted) = targets.first() {
            let back = dst.at - wanted;
            let steps = (back.abs() / STEP).to_usize();
            targets.extend((1..=steps).map(|i| wanted + (STEP * i.to_f64()).copysign(back)));
            targets.push(dst.at);
        }
        for to in targets {
            let settled = (src.at - to).abs() < 0.01 && (dst.at - to).abs() < 0.01;
            if !settled && src.admits(to, &src_others) && dst.admits(to, &dst_others) {
                out.push(if src.horizontal {
                    vec![Point::new(to, first.y), Point::new(to, last.y)]
                } else {
                    vec![Point::new(first.x, to), Point::new(last.x, to)]
                });
            }
        }
    }

    // Otherwise a lone end moves to the middle of its face, with the leg that leaves it.
    if poly.len() >= 3 {
        let mut moved = poly.clone();
        let n = moved.len();
        for (face, others, end, next) in [
            (src, &src_others, 0, 1),
            (dst, &dst_others, n.saturating_sub(1), n.saturating_sub(2)),
        ] {
            let to = face.middle();
            if !others.is_empty() || (face.at - to).abs() < 0.01 || !face.admits(to, others) {
                continue;
            }
            for i in [end, next] {
                if let Some(p) = moved.get_mut(i) {
                    if face.horizontal {
                        p.x = to;
                    } else {
                        p.y = to;
                    }
                }
            }
        }
        if moved != *poly {
            out.push(moved);
        }
    }
    out
}

/// Legs running closer than [`CLEARANCE`] to a box the edge does not attach to.
fn grazes(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> usize {
    edges
        .iter()
        .flat_map(|e| {
            let boxes = nodes.iter().filter(|n| {
                !n.is_container && n.id != e.source.node_id && n.id != e.target.node_id
            });
            boxes.map(|n| {
                let near = n.bbox.expand(CLEARANCE);
                e.polyline
                    .windows(2)
                    .filter(|w| {
                        matches!(w, [a, b]
                            if a.x.min(b.x) < near.right() && a.x.max(b.x) > near.x
                                && a.y.min(b.y) < near.bottom() && a.y.max(b.y) > near.y)
                    })
                    .count()
            })
        })
        .sum()
}

/// Crossings, hits, overlaps, label defects, short arrow runs, grazed boxes and crossings with
/// no room for a line hop.
fn cost(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> [usize; 8] {
    let [overlaps, hits, collinear, labels] = scorer::defect_vector(nodes, edges);
    let drawn = crate::svg::attachments::paint_edges(nodes, edges);
    let short = edges
        .iter()
        .filter(|e| {
            matches!(e.polyline.as_slice(), [.., a, b]
                if (b.x - a.x).det_hypot(b.y - a.y) < routing::MIN_ARROW_RUN)
        })
        .count();
    let crossings = scorer::crossings(&drawn);
    let hopped: usize = crate::hops::plan_hops_for(nodes, &drawn, scorer::HOP_RADIUS, 0.0)
        .iter()
        .flatten()
        .flatten()
        .map(|hop| hop.members)
        .sum();
    [
        overlaps,
        hits,
        collinear,
        labels,
        crossings,
        short,
        grazes(nodes, edges),
        crossings.saturating_sub(hopped),
    ]
}

/// Slide a degree-1 leaf node (such as a state diagram start/end dot) to align its center with
/// its wider neighbor's face center whenever it stays within that neighbor's span and adds no
/// defect.
fn centre_pendant_leaves(result: &mut LayoutResult, stepped: bool) {
    let mut current = cost(&result.nodes, &result.edges);
    for ni in 0..result.nodes.len() {
        let Some(leaf) = result.nodes.get(ni) else {
            continue;
        };
        if leaf.is_container
            || leaf.shape == NodeShape::SqlTable
            || result.ports.iter().any(|p| p.node_id == leaf.id)
        {
            continue;
        }
        let mut incident = result
            .edges
            .iter()
            .enumerate()
            .filter(|(_, e)| e.source.node_id == leaf.id || e.target.node_id == leaf.id);
        let (Some((ei, edge)), None) = (incident.next(), incident.next()) else {
            continue;
        };
        if edge.source.node_id == edge.target.node_id
            || edge.source.port_id.is_some()
            || edge.target.port_id.is_some()
        {
            continue;
        }
        let (first, last) = match edge.polyline.as_slice() {
            [a, b] if !stepped => (a, b),
            [a, _, _, b] if stepped => (a, b),
            _ => continue,
        };
        let leaf_is_src = edge.source.node_id == leaf.id;
        let peer_id = if leaf_is_src {
            &edge.target.node_id
        } else {
            &edge.source.node_id
        };
        let Some(peer) = result.nodes.iter().find(|n| &n.id == peer_id) else {
            continue;
        };
        let (leaf_pt, peer_pt) = if leaf_is_src {
            (*first, *last)
        } else {
            (*last, *first)
        };
        let (Some(lf), Some(pf)) = (
            Face::of(leaf, leaf_pt, false),
            Face::of(peer, peer_pt, false),
        ) else {
            continue;
        };
        if lf.horizontal != pf.horizontal || !pf.others(&result.edges, ei).is_empty() {
            continue;
        }
        let (lb, pb) = (leaf.bbox, peer.bbox);
        let (leaf_center, target_center, leaf_span, target_span) = if lf.horizontal {
            (lb.center().x, pb.center().x, lb.width, pb.width)
        } else {
            (lb.center().y, pb.center().y, lb.height, pb.height)
        };
        // A step is removed by bringing the leaf level with the far end of its edge.
        let target_center = match (stepped, lf.horizontal) {
            (true, true) => peer_pt.x,
            (true, false) => peer_pt.y,
            (false, _) => target_center,
        };
        let delta = target_center - leaf_center;
        if (!stepped && leaf_span >= target_span - 0.5) || delta.abs() < 0.5 {
            continue;
        }
        // A labelled edge must stay long enough to carry its text once straight.
        let cramped = stepped
            && edge.label.as_deref().is_some_and(|text| {
                let (width, height) = super::sizing::estimate_text_box(text, 11.5);
                // Faces that are top or bottom make the straight edge vertical.
                let (needed, run) = if lf.horizontal {
                    (height, (last.y - first.y).abs())
                } else {
                    (width, (last.x - first.x).abs())
                };
                run < needed + 8.0
            });
        if cramped {
            continue;
        }
        let mut moved = lb;
        if lf.horizontal {
            moved.x += delta;
        } else {
            moved.y += delta;
        }
        let clear = result.nodes.iter().enumerate().all(|(oi, other)| {
            if oi == ni {
                return true;
            }
            if other.is_container {
                let elev = other.style.elevation.unwrap_or(0.0).max(0.0);
                return elev <= 0.0
                    || other.parent_id != leaf.parent_id
                    || !moved.overlaps_with_margin(super::elevated_bbox(other), CLEARANCE + 24.0);
            }
            !moved.overlaps_with_margin(other.bbox, CLEARANCE)
        });
        if !clear {
            continue;
        }
        let mut trial_nodes = result.nodes.clone();
        if let Some(slot) = trial_nodes.get_mut(ni) {
            slot.bbox = moved;
        }
        let mut trial_edges = result.edges.clone();
        if let Some(e) = trial_edges.get_mut(ei) {
            e.polyline = if lf.horizontal {
                vec![
                    Point::new(target_center, first.y),
                    Point::new(target_center, last.y),
                ]
            } else {
                vec![
                    Point::new(first.x, target_center),
                    Point::new(last.x, target_center),
                ]
            };
        }
        let parent_of: BTreeMap<&str, Option<&str>> = trial_nodes
            .iter()
            .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
            .collect();
        routing::place_edge_labels(&trial_nodes, &parent_of, &mut trial_edges);
        let found = cost(&trial_nodes, &trial_edges);
        if found.iter().zip(&current).all(|(new, old)| new <= old) {
            result.nodes = trial_nodes;
            result.edges = trial_edges;
            current = found;
        }
    }
}

/// Shortest Euclidean distance from `p` to any segment of `polyline`.
fn dist_to_polyline(p: Point, polyline: &[Point]) -> f64 {
    polyline
        .windows(2)
        .filter_map(|w| {
            let [a, b] = *w else { return None };
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len_sq = dx * dx + dy * dy;
            let t = if len_sq <= 1e-9 {
                0.0
            } else {
                (((p.x - a.x) * dx + (p.y - a.y) * dy) / len_sq).clamp(0.0, 1.0)
            };
            Some(p.distance(Point::new(a.x + dx * t, a.y + dy * t)))
        })
        .fold(f64::INFINITY, f64::min)
}

/// Pull edge labels closer to their own edge wherever doing so adds no label or layout defect.
fn snug_edge_labels(result: &mut LayoutResult) {
    let nodes = &result.nodes;
    let mut current = cost(nodes, &result.edges);

    for idx in 0..result.edges.len() {
        let Some(edge) = result.edges.get(idx) else {
            continue;
        };
        let (Some(text), Some(old_pos)) = (
            edge.label.as_deref().filter(|t| !t.is_empty()),
            edge.label_pos,
        ) else {
            continue;
        };
        let old_dist = dist_to_polyline(old_pos, &edge.polyline);
        let (raw_w, raw_h) = super::sizing::estimate_text_box(text, 11.5);
        let box_w = raw_w + 10.0;
        let box_h = raw_h + 6.0;
        let offset_y = box_h * 0.5 + 3.5;
        let offset_x = box_w * 0.5 + 4.5;

        let mut cands: Vec<(f64, Point)> = Vec::new();
        for w in edge.polyline.windows(2) {
            let [a, b] = *w else { continue };
            let horiz = (a.y - b.y).abs() < 0.01;
            for t in [0.5_f64, 0.36, 0.64, 0.24, 0.76] {
                let anchor = Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                let t_pen = (t - 0.5).abs() * 8.0;
                let pts = if horiz {
                    [
                        Point::new(anchor.x, anchor.y - offset_y),
                        Point::new(anchor.x, anchor.y + offset_y),
                        Point::new(anchor.x, anchor.y - (offset_y + 6.0)),
                        Point::new(anchor.x, anchor.y + (offset_y + 6.0)),
                    ]
                } else {
                    [
                        Point::new(anchor.x + offset_x, anchor.y),
                        Point::new(anchor.x - offset_x, anchor.y),
                        Point::new(anchor.x + (offset_x + 6.0), anchor.y),
                        Point::new(anchor.x - (offset_x + 6.0), anchor.y),
                    ]
                };
                for pt in pts {
                    let d = dist_to_polyline(pt, &edge.polyline);
                    if d < old_dist - 1.0 && pt.x - box_w * 0.5 >= 4.0 && pt.y - box_h * 0.5 >= 4.0
                    {
                        cands.push((d + t_pen, pt));
                    }
                }
            }
        }
        cands.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (_, pt) in cands {
            let rect = super::Rect::new(pt.x - box_w * 0.5, pt.y - box_h * 0.5, box_w, box_h);
            let hits_box = nodes.iter().any(|n| {
                if n.is_container {
                    let inside = rect.x >= n.bbox.x + 4.0
                        && rect.right() <= n.bbox.right() - 4.0
                        && rect.y >= n.bbox.y + 4.0
                        && rect.bottom() <= n.bbox.bottom() - 4.0;
                    let header = routing::container_header_obstacle(n)
                        .is_some_and(|h| rect.overlaps_with_margin(h, 4.0));
                    header || (!inside && rect.overlaps_with_margin(n.bbox, 4.0))
                } else {
                    rect.overlaps_with_margin(n.bbox, 3.0)
                }
            });
            if hits_box {
                continue;
            }
            let mut trial = result.edges.clone();
            if let Some(e) = trial.get_mut(idx) {
                e.label_pos = Some(pt);
            }
            let found = cost(nodes, &trial);
            if found.iter().zip(&current).all(|(new, old)| new <= old) {
                result.edges = trial;
                current = found;
                break;
            }
        }
    }
}

/// How far up and back a standing block's drawing reaches, as a share of its side.
const RISE: f64 = 0.82;

/// Whether a block standing on the plate `plate` is drawn over the floor point `p`.
fn covered(nodes: &[NodeLayout], plate: &str, p: Point) -> bool {
    nodes
        .iter()
        .filter(|n| !n.is_container && n.parent_id.as_deref() == Some(plate))
        .any(|n| {
            let b = n.bbox.expand(CLEARANCE);
            // A block over `p` has its footprint somewhere down the diagonal from it.
            let from = (b.x - p.x).max(b.y - p.y).max(0.0);
            let to = (b.right() - p.x)
                .min(b.bottom() - p.y)
                .min(n.bbox.width * RISE);
            from <= to
        })
}

/// Whether an end arriving from `from` is hidden at `p`, or points at a block just beyond it.
fn obscured(nodes: &[NodeLayout], plate: &str, from: Point, p: Point) -> bool {
    let along = |d: f64| {
        if d.abs() < 0.01 {
            0.0
        } else {
            1.0_f64.copysign(d)
        }
    };
    let (dx, dy) = (along(p.x - from.x), along(p.y - from.y));
    [0.0, 16.0, 32.0, 48.0]
        .into_iter()
        .any(|k| covered(nodes, plate, Point::new(p.x + dx * k, p.y + dy * k)))
}

/// Slide an end on a raised plate's wall to where no block on the plate hides it.
pub(super) fn reveal_plate_ends(result: &mut LayoutResult) {
    let mut current = cost(&result.nodes, &result.edges);
    for idx in 0..result.edges.len() {
        for at_source in [true, false] {
            let Some(edge) = result.edges.get(idx) else {
                break;
            };
            let n = edge.polyline.len();
            let (end, next, id) = if at_source {
                (0, 1, &edge.source.node_id)
            } else {
                (
                    n.saturating_sub(1),
                    n.saturating_sub(2),
                    &edge.target.node_id,
                )
            };
            let (Some(&p), Some(&from), Some(plate)) = (
                edge.polyline.get(end),
                edge.polyline.get(next),
                result.nodes.iter().find(|node| &node.id == id),
            ) else {
                continue;
            };
            let raised = plate.is_container && plate.style.elevation.is_some_and(|e| e > 0.0);
            // A straight edge would tilt, so only an end with a corner behind it can slide.
            if !raised || n < 3 || !obscured(&result.nodes, &plate.id, from, p) {
                continue;
            }
            let b = plate.bbox;
            let along_x = (p.y - b.y).abs() < 0.01 || (p.y - b.bottom()).abs() < 0.01;
            let (lo, hi, at) = if along_x {
                (b.x + CORNER, b.right() - CORNER, p.x)
            } else {
                (b.y + CORNER, b.bottom() - CORNER, p.y)
            };
            let steps = ((hi - lo) / STEP).max(0.0).to_usize();
            for to in (1..=steps)
                .flat_map(|i| [at - STEP * i.to_f64(), at + STEP * i.to_f64()])
                .filter(|to| (lo..=hi).contains(to))
            {
                let slid = |q: Point| {
                    if along_x {
                        Point::new(to, q.y)
                    } else {
                        Point::new(q.x, to)
                    }
                };
                if obscured(&result.nodes, &plate.id, slid(from), slid(p)) {
                    continue;
                }
                let mut trial = result.edges.clone();
                if let Some(e) = trial.get_mut(idx) {
                    for i in [end, next] {
                        if let Some(q) = e.polyline.get_mut(i) {
                            *q = slid(*q);
                        }
                    }
                }
                let found = cost(&result.nodes, &trial);
                if found.iter().zip(&current).all(|(new, old)| new <= old) {
                    result.edges = trial;
                    current = found;
                    break;
                }
            }
        }
    }
}

/// Move leaves whose only edge steps sideways level with its other end.
pub(super) fn level_leaves(result: &mut LayoutResult) {
    centre_pendant_leaves(result, true);
}

/// Centre edge ends wherever that adds no defect.
pub(super) fn centre_ends(result: &mut LayoutResult) {
    centre_pendant_leaves(result, false);
    let nodes = &result.nodes;
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut current = cost(nodes, &result.edges);
    for idx in 0..result.edges.len() {
        for polyline in proposals(nodes, &result.edges, idx) {
            let mut trial = result.edges.clone();
            let Some(edge) = trial.get_mut(idx) else {
                break;
            };
            edge.polyline = polyline;
            routing::place_edge_labels(nodes, &parent_of, &mut trial);
            let found = cost(nodes, &trial);
            if found.iter().zip(&current).all(|(new, old)| new <= old) {
                result.edges = trial;
                current = found;
                break;
            }
        }
    }
    snug_edge_labels(result);
}
