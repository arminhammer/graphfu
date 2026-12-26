//! Resolve rectangular routing anchors against the outline that is actually painted.
use super::{build_special_shape_path, polygon_points};
use crate::ir::{NodeShape, Point, PortSide, Rect};
use crate::layout::{EdgeLayout, LayoutResult, NodeLayout, PortLayout};
use kurbo::{BezPath, Ellipse, Line, ParamCurve, Shape};
use std::collections::BTreeMap;

fn outline(node: &NodeLayout) -> Option<BezPath> {
    let b = node.bbox;
    if !node.is_container && !super::paints_shape(node) {
        return None;
    }
    if let Some(points) = polygon_points(node.shape, b) {
        let mut path = BezPath::new();
        let (first, rest) = points.split_first()?;
        path.move_to((first.x, first.y));
        for p in rest {
            path.line_to((p.x, p.y));
        }
        path.close_path();
        return Some(path);
    }
    if matches!(node.shape, NodeShape::Circle | NodeShape::Oval) {
        let c = b.center();
        let radii = if node.shape == NodeShape::Circle {
            let r = b.width.min(b.height) * 0.5;
            (r, r)
        } else {
            (b.width * 0.5, b.height * 0.5)
        };
        return Some(Ellipse::new((c.x, c.y), radii, 0.0).to_path(0.005));
    }
    if let Some(d) = build_special_shape_path(node.shape, b) {
        return BezPath::from_svg(&d).ok();
    }
    let radius = super::node_radius(node);
    Some(kurbo::RoundedRect::new(b.x, b.y, b.right(), b.bottom(), radius).to_path(0.005))
}

fn contact(node: &NodeLayout, path: &BezPath, anchor: Point, side: PortSide) -> Option<Point> {
    let b = node.bbox;
    let ((x0, y0), (x1, y1)) = match side {
        PortSide::Left => ((b.x - 1.0, anchor.y), (b.right() + 1.0, anchor.y)),
        PortSide::Right => ((b.right() + 1.0, anchor.y), (b.x - 1.0, anchor.y)),
        PortSide::Top => ((anchor.x, b.y - 1.0), (anchor.x, b.bottom() + 1.0)),
        PortSide::Bottom => ((anchor.x, b.bottom() + 1.0), (anchor.x, b.y - 1.0)),
    };
    let line = Line::new((x0, y0), (x1, y1));
    let t = path
        .segments()
        .flat_map(|s| s.intersect_line(line))
        .map(|hit| hit.line_t)
        .min_by(|a, b| {
            // An internal connection can approach its container from either side.
            if node.is_container {
                let distance = |t| {
                    let p = line.eval(t);
                    (p.x - anchor.x).abs() + (p.y - anchor.y).abs()
                };
                distance(*a).total_cmp(&distance(*b))
            } else {
                a.total_cmp(b)
            }
        })?;
    let p = line.eval(t);
    Some(Point::new(p.x, p.y))
}

// An off-center track can miss a concave silhouette entirely. Move it toward
// the middle of the face until it meets ink, then join it with an orthogonal jog.
fn reachable_contact(
    node: &NodeLayout,
    path: &BezPath,
    anchor: Point,
    side: PortSide,
) -> Option<Point> {
    let center = node.bbox.center();
    (0..=8).find_map(|i| {
        let t = f64::from(i) / 8.0;
        let track = Point::new(
            anchor.x + (center.x - anchor.x) * t,
            anchor.y + (center.y - anchor.y) * t,
        );
        contact(node, path, track, side)
    })
}

fn touches(b: Rect, p: Point) -> bool {
    p.x >= b.x - 1.0 && p.x <= b.right() + 1.0 && p.y >= b.y - 1.0 && p.y <= b.bottom() + 1.0
}

pub(super) fn resolve(layout: &LayoutResult) -> (Vec<EdgeLayout>, Vec<PortLayout>) {
    let edges = paint_edges(&layout.nodes, &layout.edges);
    // A logical SQL row port may be routed on either face. Paint the dot on
    // every face actually used, including when several edges share a port.
    let mut used: BTreeMap<(&str, &str), Vec<Point>> = BTreeMap::new();
    for edge in &edges {
        for (endpoint, point) in [
            (&edge.source, edge.polyline.first()),
            (&edge.target, edge.polyline.last()),
        ] {
            if let (Some(id), Some(&position)) = (endpoint.port_id.as_deref(), point) {
                let positions = used.entry((&endpoint.node_id, id)).or_default();
                if !positions.contains(&position) {
                    positions.push(position);
                }
            }
        }
    }
    let mut ports = Vec::new();
    for port in &layout.ports {
        if let Some(positions) = used.get(&(port.node_id.as_str(), port.port_id.as_str())) {
            ports.extend(positions.iter().map(|&position| PortLayout {
                position,
                ..port.clone()
            }));
        } else {
            let position = layout
                .nodes
                .iter()
                .find(|n| n.id == port.node_id)
                .and_then(|node| reachable_contact(node, &outline(node)?, port.position, port.side))
                .unwrap_or(port.position);
            ports.push(PortLayout {
                position,
                ..port.clone()
            });
        }
    }
    (edges, ports)
}

/// The edges as they are painted: each end moved from its rectangular routing anchor onto the
/// outline of the shape it attaches to (a diamond's slanted face, an ellipse), with a short jog
/// where the anchor misses the ink. The ranker scores these, as the analyzer sees them.
pub(crate) fn paint_edges(nodes: &[NodeLayout], edges: &[EdgeLayout]) -> Vec<EdgeLayout> {
    let outlines: BTreeMap<_, _> = nodes
        .iter()
        .filter_map(|n| Some((n.id.as_str(), (n, outline(n)?))))
        .collect();
    let mut edges = edges.to_vec();
    for edge in &mut edges {
        for source in [true, false] {
            let id = if source {
                &edge.source.node_id
            } else {
                &edge.target.node_id
            };
            let Some((n, path)) = outlines.get(id.as_str()) else {
                continue;
            };
            let pair = if source {
                edge.polyline.first_chunk_mut::<2>().map(|[p, q]| (p, *q))
            } else {
                edge.polyline.last_chunk_mut::<2>().map(|[q, p]| (p, *q))
            };
            let Some((end, adjacent)) = pair else {
                continue;
            };
            // An end that stops short of its box, as a sequence message does on a lifeline,
            // is where it was meant to be.
            if !touches(n.bbox, *end) {
                continue;
            }
            let side = if (end.x - adjacent.x).abs() > (end.y - adjacent.y).abs() {
                if adjacent.x < end.x {
                    PortSide::Left
                } else {
                    PortSide::Right
                }
            } else if adjacent.y < end.y {
                PortSide::Top
            } else {
                PortSide::Bottom
            };
            if let Some(p) = reachable_contact(n, path, *end, side) {
                let horizontal = matches!(side, PortSide::Left | PortSide::Right);
                let jog = if horizontal {
                    (p.y - end.y).abs()
                } else {
                    (p.x - end.x).abs()
                };
                let anchor = *end;
                *end = p;
                if jog > 0.01 {
                    let run = adjacent.manhattan(anchor);
                    let fraction = (12.0 / run.max(0.01)).min(0.5);
                    let near = Point::new(
                        anchor.x + (adjacent.x - anchor.x) * fraction,
                        anchor.y + (adjacent.y - anchor.y) * fraction,
                    );
                    let far = if horizontal {
                        Point::new(near.x, p.y)
                    } else {
                        Point::new(p.x, near.y)
                    };
                    if source {
                        edge.polyline.splice(1..1, [far, near]);
                    } else {
                        let i = edge.polyline.len().saturating_sub(1);
                        edge.polyline.splice(i..i, [near, far]);
                    }
                }
            }
        }
    }
    edges
}
