//! Cross a frame boundary on a straight trunk and turn in the gap between frames.
use super::{BTreeMap, EdgeLayout, MIN_ARROW_RUN, NodeLayout, Point, Rect, collect_edge_obstacles};
use crate::layout::nudge::{collect_local_segments, measure_route_defects};

fn ancestry<'a>(
    mut node: &'a NodeLayout,
    nodes: &'a [NodeLayout],
    index: &BTreeMap<&str, usize>,
) -> Vec<&'a NodeLayout> {
    let mut path = vec![node];
    while let Some(parent) = node
        .parent_id
        .as_deref()
        .and_then(|id| index.get(id))
        .and_then(|&i| nodes.get(i))
    {
        path.push(parent);
        node = parent;
    }
    path
}

pub(super) fn route_across_frames(
    nodes: &[NodeLayout],
    index: &BTreeMap<&str, usize>,
    parents: &BTreeMap<&str, Option<&str>>,
    edges: &mut [EdgeLayout],
) {
    for idx in 0..edges.len() {
        let Some(edge) = edges.get(idx) else { continue };
        if edge.source.port_id.is_some() || edge.target.port_id.is_some() {
            continue;
        }
        let lookup = |id: &str| index.get(id).and_then(|&i| nodes.get(i));
        let (Some(src), Some(dst)) = (lookup(&edge.source.node_id), lookup(&edge.target.node_id))
        else {
            continue;
        };
        if src.parent_id == dst.parent_id || src.is_container || dst.is_container {
            continue;
        }
        let mut source = ancestry(src, nodes, index);
        let mut target = ancestry(dst, nodes, index);
        while source
            .last()
            .zip(target.last())
            .is_some_and(|(a, b)| a.id == b.id)
        {
            source.pop();
            target.pop();
        }
        let (Some(s), Some(t)) = (source.last(), target.last()) else {
            continue;
        };
        let obstacles =
            collect_edge_obstacles(nodes, parents, &src.id, &dst.id, src.bbox, dst.bbox);
        let others = collect_local_segments(edges, idx, s.bbox.union(t.bbox).expand(4.0));
        let old = measure_route_defects(&edge.polyline, &obstacles, &others);
        let mut best = None;
        for vertical in [false, true] {
            let axis = |p: Point| if vertical { Point::new(p.y, p.x) } else { p };
            let extent = |r: Rect| {
                (
                    axis(Point::new(r.x, r.y)),
                    axis(Point::new(r.right(), r.bottom())),
                )
            };
            let (smin, smax) = extent(s.bbox);
            let (tmin, tmax) = extent(t.bbox);
            let forward = smax.x <= tmin.x;
            let (lo, hi) = if forward {
                (smax.x, tmin.x)
            } else {
                (tmax.x, smin.x)
            };
            if hi - lo < 2.0 * MIN_ARROW_RUN {
                continue;
            }
            let anchor = |node: &NodeLayout, high: bool, previous: Option<&Point>| {
                let (min, max) = extent(node.bbox);
                let side = if high { max.x } else { min.x };
                let shared = edges.iter().enumerate().any(|(other_idx, e)| {
                    if idx == other_idx {
                        return false;
                    }
                    [
                        (&e.source, e.polyline.first()),
                        (&e.target, e.polyline.last()),
                    ]
                    .into_iter()
                    .any(|(ep, p)| {
                        ep.node_id == node.id && p.is_some_and(|p| (axis(*p).x - side).abs() < 0.01)
                    })
                });
                let center = f64::midpoint(min.y, max.y);
                let offset = previous.map_or(center, |p| {
                    let old = axis(*p);
                    if shared && (old.x - side).abs() < 0.01 {
                        old.y
                    } else {
                        center
                    }
                });
                Point::new(side, offset)
            };
            let start = anchor(src, forward, edge.polyline.first());
            let end = anchor(dst, !forward, edge.polyline.last());
            for fraction in [0.5, 0.33, 0.67, 0.2, 0.8] {
                let lane = lo + (hi - lo) * fraction;
                let route = if (start.y - end.y).abs() < 0.01 {
                    vec![axis(start), axis(end)]
                } else {
                    vec![
                        axis(start),
                        axis(Point::new(lane, start.y)),
                        axis(Point::new(lane, end.y)),
                        axis(end),
                    ]
                };
                let defects = measure_route_defects(&route, &obstacles, &others);
                if defects.0 == 0
                    && defects.1 <= old.1
                    && defects.2 <= old.2 + 0.01
                    && best
                        .as_ref()
                        .is_none_or(|(cost, _)| (defects.1, defects.2, defects.4) < *cost)
                {
                    best = Some(((defects.1, defects.2, defects.4), route));
                }
            }
        }
        if let Some((_, route)) = best
            && let Some(edge) = edges.get_mut(idx)
        {
            edge.polyline = route;
        }
    }
}
