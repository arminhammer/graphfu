//! Geometric diagnostics for comparing layouts before fitting preference weights.
use crate::analyzer::extract::ExtractedScene;
use crate::analyzer::geometry::{Point, Rect};
use serde::{Deserialize, Serialize};

/// Scores in [0, 1]. Missing observations serialize as null.
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutPatterns {
    /// Mean fraction of matching leaf boxes across the two center axes.
    pub reflection_symmetry: Option<f64>,
    /// Uniformity of nearest clear gaps in rows and columns.
    pub whitespace_rhythm: Option<f64>,
    /// Fraction of straight track length running near another parallel wire.
    pub shared_channels: Option<f64>,
    /// Mean proximity of a caption to its associated wire relative to text height.
    pub label_proximity: Option<f64>,
    /// Mean alignment of terminal tangents to the closest painted outline normal.
    pub port_angle: Option<f64>,
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0.0), |(sum, count), v| (sum + v, count + 1.0));
    (count > 0.0).then(|| sum / count)
}

fn axis(r: Rect, vertical: bool) -> (f64, f64, f64, f64) {
    if vertical {
        (r.min_y, r.max_y, r.min_x, r.max_x)
    } else {
        (r.min_x, r.max_x, r.min_y, r.max_y)
    }
}

fn nodes(boxes: &[Rect]) -> (Option<f64>, Option<f64>) {
    let Some(bounds) = boxes.iter().copied().reduce(Rect::union) else {
        return (None, None);
    };
    let mut symmetry = Vec::new();
    let mut rhythm = Vec::new();
    for vertical in [true, false] {
        let (start, end, _, _) = axis(bounds, vertical);
        let mut gaps = Vec::new();
        for &rect in boxes {
            let (low, high, across_min, across_max) = axis(rect, vertical);
            let mut gap = f64::INFINITY;
            let mut reflected = false;
            for &other in boxes {
                let (other_low, other_high, other_min, other_max) = axis(other, vertical);
                if other_low >= high && other_max > across_min && across_max > other_min {
                    gap = gap.min(other_low - high);
                }
                let tol = (rect.width().min(rect.height()) * 0.08).max(1.0);
                if (start + end - high - other_low).abs() <= tol
                    && (start + end - low - other_high).abs() <= tol
                    && (across_min - other_min).abs() <= tol
                    && (across_max - other_max).abs() <= tol
                {
                    reflected = true;
                }
            }
            symmetry.push(f64::from(reflected));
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
    (mean(symmetry.into_iter()), mean(rhythm.into_iter()))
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
                if (cross_start - cross_end).abs() < 0.01 && (along_start - along_end).abs() >= 12.0
                {
                    tracks.push((
                        edge,
                        cross_start,
                        along_start.min(along_end),
                        along_start.max(along_end),
                    ));
                }
            }
        }
        tracks.sort_by(|a, b| a.1.total_cmp(&b.1));
        for &(edge, track, lo, hi) in &tracks {
            let start = tracks.partition_point(|t| t.1 < track - 16.0);
            let mut intervals: Vec<_> = tracks
                .iter()
                .skip(start)
                .take_while(|t| t.1 <= track + 16.0)
                .filter(|t| t.0 != edge && (t.1 - track).abs() >= 4.0)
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

pub(crate) fn measure(scene: &ExtractedScene) -> LayoutPatterns {
    let boxes: Vec<_> = scene
        .nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox)
        .collect();
    let (reflection_symmetry, whitespace_rhythm) = nodes(&boxes);
    let label_proximity = mean(scene.labels.iter().filter_map(|l| {
        let wire = scene.edges.get(l.owner_edge?)?;
        let p = l.bbox.center();
        let distance = wire
            .points
            .windows(2)
            .filter_map(|w| {
                let [a, b] = *w else { return None };
                Some(p.distance(closest(p, a, b)))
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
    LayoutPatterns {
        reflection_symmetry,
        whitespace_rhythm,
        label_proximity,
        port_angle: mean(angles),
        shared_channels: channels(scene),
    }
}
