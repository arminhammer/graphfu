//! Edges between a container and something inside it run from the inner side of the container's
//! wall straight to the child, never out through the frame and back.

use std::collections::BTreeMap;

use super::{Segment, container_header_obstacle, is_ancestor_or_same};
use crate::ir::Point;
use crate::layout::{EdgeLayout, NodeLayout};

/// Where along the child's face to try, best first.
const OFFSETS: [f64; 3] = [0.5, 0.25, 0.75];

/// A straight run between `outer`'s wall and one face of `inner`, ranked by `cost`.
struct Run {
    wall: Point,
    face: Point,
    /// Boxes crossed, edges sharing the line, a crossed title strip, edges crossed, length.
    cost: (usize, usize, bool, usize, f64),
}

fn runs(outer: &NodeLayout, inner: &NodeLayout) -> impl Iterator<Item = (Point, Point)> {
    let (o, i) = (outer.bbox, inner.bbox);
    OFFSETS.into_iter().flat_map(move |t| {
        let (x, y) = (i.x + i.width * t, i.y + i.height * t);
        [
            (Point::new(o.x, y), Point::new(i.x, y)),
            (Point::new(o.right(), y), Point::new(i.right(), y)),
            (Point::new(x, o.bottom()), Point::new(x, i.bottom())),
            (Point::new(x, o.y), Point::new(x, i.y)),
        ]
    })
}

fn crossed(a: Segment, b: Segment) -> bool {
    let (h, v) = if a.is_horizontal() { (a, b) } else { (b, a) };
    h.is_horizontal()
        && !v.is_horizontal()
        && v.a.x > h.a.x.min(h.b.x)
        && v.a.x < h.a.x.max(h.b.x)
        && h.a.y > v.a.y.min(v.b.y)
        && h.a.y < v.a.y.max(v.b.y)
}

fn overlapped(a: Segment, b: Segment) -> bool {
    let shared = |p: f64, q: f64, r: f64, s: f64| p.max(q).min(r.max(s)) - p.min(q).max(r.min(s));
    a.is_horizontal() == b.is_horizontal()
        && if a.is_horizontal() {
            (a.a.y - b.a.y).abs() < 8.0 && shared(a.a.x, a.b.x, b.a.x, b.b.x) > 0.0
        } else {
            (a.a.x - b.a.x).abs() < 8.0 && shared(a.a.y, a.b.y, b.a.y, b.b.y) > 0.0
        }
}

/// Reroute every unported edge whose one end encloses the other.
pub(super) fn route_nested(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    edges: &mut [EdgeLayout],
) {
    let find = |id: &str| nodes.iter().find(|n| n.id == id);
    for idx in 0..edges.len() {
        let Some(edge) = edges.get(idx) else {
            continue;
        };
        let (src, dst) = (&edge.source.node_id, &edge.target.node_id);
        if src == dst || edge.source.port_id.is_some() || edge.target.port_id.is_some() {
            continue;
        }
        let outward = is_ancestor_or_same(parent_of, dst, src);
        if !outward && !is_ancestor_or_same(parent_of, src, dst) {
            continue;
        }
        let (outer_id, inner_id) = if outward { (dst, src) } else { (src, dst) };
        let (Some(outer), Some(inner)) = (find(outer_id), find(inner_id)) else {
            continue;
        };
        let others: Vec<Segment> = edges
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != idx)
            .flat_map(|(_, e)| e.polyline.windows(2))
            .filter_map(|w| {
                Some(Segment {
                    a: *w.first()?,
                    b: *w.get(1)?,
                })
            })
            .collect();
        let best = runs(outer, inner)
            .map(|(wall, face)| {
                let seg = Segment { a: wall, b: face };
                let enters = |x: f64, y: f64, r: f64, b: f64| {
                    wall.x.min(face.x) < r
                        && wall.x.max(face.x) > x
                        && wall.y.min(face.y) < b
                        && wall.y.max(face.y) > y
                };
                let boxes = nodes
                    .iter()
                    .filter(|n| !is_ancestor_or_same(parent_of, inner_id, &n.id))
                    .filter(|n| enters(n.bbox.x, n.bbox.y, n.bbox.right(), n.bbox.bottom()))
                    .count();
                let title = container_header_obstacle(outer)
                    .is_some_and(|h| enters(h.x, h.y, h.right(), h.bottom()));
                Run {
                    wall,
                    face,
                    cost: (
                        boxes,
                        others.iter().filter(|&&o| overlapped(seg, o)).count(),
                        title,
                        others.iter().filter(|&&o| crossed(seg, o)).count(),
                        wall.manhattan(face),
                    ),
                }
            })
            .min_by(|a, b| {
                let key = |r: &Run| (r.cost.0, r.cost.1, r.cost.2, r.cost.3);
                key(a)
                    .cmp(&key(b))
                    .then_with(|| a.cost.4.total_cmp(&b.cost.4))
            });
        // A child boxed in on all sides keeps the router's detour.
        if let (Some(run), Some(edge)) = (best.filter(|r| r.cost.0 == 0), edges.get_mut(idx)) {
            edge.polyline = if outward {
                vec![run.face, run.wall]
            } else {
                vec![run.wall, run.face]
            };
        }
    }
}
