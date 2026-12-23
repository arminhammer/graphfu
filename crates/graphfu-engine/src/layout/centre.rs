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
fn centre_pendant_leaves(result: &mut LayoutResult) {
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
        let [first, last] = edge.polyline.as_slice() else {
            continue;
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
        let delta = target_center - leaf_center;
        if leaf_span >= target_span - 0.5 || delta.abs() < 0.5 {
            continue;
        }
        let mut moved = lb;
        if lf.horizontal {
            moved.x += delta;
        } else {
            moved.y += delta;
        }
        let clear = result.nodes.iter().enumerate().all(|(oi, other)| {
            oi == ni || other.is_container || !moved.overlaps_with_margin(other.bbox, CLEARANCE)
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

/// Centre edge ends wherever that adds no defect.
pub(super) fn centre_ends(result: &mut LayoutResult) {
    centre_pendant_leaves(result);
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
}
