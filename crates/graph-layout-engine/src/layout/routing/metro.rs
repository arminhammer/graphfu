//! Shorten a right-angle route where the swept corner has unobstructed space.
use super::{MIN_ARROW_RUN, Point, Rect, container_header_obstacle};
use crate::layout::LayoutResult;

fn bounds(a: Point, b: Point) -> Rect {
    Rect::new(
        a.x.min(b.x),
        a.y.min(b.y),
        (a.x - b.x).abs(),
        (a.y - b.y).abs(),
    )
}

pub(crate) fn shorten(layout: &mut LayoutResult) {
    let mut obstacles = Vec::new();
    for node in &layout.nodes {
        let b = node.bbox;
        if node.is_container {
            let a = Point::new(b.x, b.y);
            let z = Point::new(b.right(), b.bottom());
            for corner in [Point::new(b.x, z.y), Point::new(z.x, b.y)] {
                obstacles.extend([bounds(a, corner), bounds(corner, z)]);
            }
            obstacles.extend(container_header_obstacle(node));
        } else {
            obstacles.push(b);
        }
    }
    obstacles.extend(layout.edges.iter().filter_map(crate::hops::label_box));
    let mut wires: Vec<Vec<Rect>> = layout
        .edges
        .iter()
        .map(|edge| {
            edge.polyline
                .windows(2)
                .filter_map(|w| {
                    let [a, b] = *w else { return None };
                    Some(bounds(a, b))
                })
                .collect()
        })
        .collect();
    for (index, edge) in layout.edges.iter_mut().enumerate() {
        if edge.polyline.len() < 3 || edge.source.node_id == edge.target.node_id {
            continue;
        }
        let mut route = Vec::new();
        route.extend(edge.polyline.first().copied());
        for (turn, window) in edge.polyline.windows(3).enumerate() {
            let [a, b, c] = *window else { continue };
            let (ax, ay) = (a.x - b.x, a.y - b.y);
            let (cx, cy) = (c.x - b.x, c.y - b.y);
            let (before, after) = (a.manhattan(b), c.manhattan(b));
            // Two adjacent cuts share the middle run. Reserve a terminal run
            // even at implicit ports so painted arrow tips can be clipped safely.
            let mut cut = 64.0_f64.min(before * 0.5).min(after * 0.5);
            if turn == 0 {
                cut = cut.min(before - MIN_ARROW_RUN);
            }
            if turn + 3 == edge.polyline.len() {
                cut = cut.min(after - MIN_ARROW_RUN);
            }
            if (ax * cx + ay * cy).abs() > 0.001 {
                cut = 0.0;
            }
            let mut diagonal = None;
            while cut >= 8.0 {
                let start = Point::new(b.x + ax / before * cut, b.y + ay / before * cut);
                let end = Point::new(b.x + cx / after * cut, b.y + cy / after * cut);
                let swept = bounds(start, end).expand(4.0);
                let blocked = obstacles
                    .iter()
                    .any(|r| swept.overlaps_with_margin(*r, 0.0))
                    || wires.iter().enumerate().any(|(e, segments)| {
                        segments.iter().enumerate().any(|(s, r)| {
                            (e != index || (s != turn && s != turn + 1))
                                && swept.overlaps_with_margin(*r, 2.0)
                        })
                    });
                if !blocked {
                    diagonal = Some([start, end]);
                    break;
                }
                cut *= 0.5;
            }
            if let Some(pair) = diagonal {
                route.extend(pair);
            } else {
                route.push(b);
            }
        }
        route.extend(edge.polyline.last().copied());
        route.dedup();
        if let Some(segments) = wires.get_mut(index) {
            *segments = route
                .windows(2)
                .filter_map(|w| {
                    let [a, b] = *w else { return None };
                    Some(bounds(a, b))
                })
                .collect();
        }
        edge.polyline = route;
    }
}
