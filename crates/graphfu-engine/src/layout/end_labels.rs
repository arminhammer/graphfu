//! Where the text of each arrowhead goes: beside its own end of the line, clear of its
//! surroundings. The renderer and the ranker share it, so the ranker sees what is painted.

use std::collections::BTreeMap;

use super::routing::is_ancestor_or_same;
use super::scorer::{SANS_ASCENT, rendered_text_box, segment_clips_rect};
use crate::ir::{NodeShape, Point, Rect};
use crate::layout::{EdgeLayout, NodeLayout};
use crate::num::Portable as _;

/// Font size of an arrowhead label.
pub(crate) const END_LABEL_SIZE: f64 = 11.5;

/// One placed arrowhead label.
pub(crate) struct EndLabel<'a> {
    /// Index of the edge it belongs to.
    pub(crate) edge: usize,
    pub(crate) text: &'a str,
    /// Where the baseline starts, or ends when `end_anchored`.
    pub(crate) at: Point,
    pub(crate) end_anchored: bool,
    pub(crate) frame: Rect,
}

/// Every arrowhead label, placed in edge order so each avoids those before it.
pub(crate) fn place<'a>(nodes: &[NodeLayout], edges: &'a [EdgeLayout]) -> Vec<EndLabel<'a>> {
    let mut placed: Vec<EndLabel<'a>> = Vec::new();
    if edges
        .iter()
        .all(|e| e.style.head_label.is_none() && e.style.tail_label.is_none())
    {
        return placed;
    }
    let mut taken: Vec<Rect> = nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox)
        .collect();
    // Container titles, drawn 12px in from the left with their baseline 20px down.
    for c in nodes
        .iter()
        .filter(|n| n.is_container && !n.label.is_empty())
    {
        let text = super::sizing::clean_display_text(NodeShape::Text, &c.label);
        let (w, h) = rendered_text_box(&text, 13.0, true, 15.5);
        let top = c.bbox.y + 20.0 - SANS_ASCENT * 13.0;
        taken.push(Rect::new(c.bbox.x + 12.0, top, w, h));
    }
    for edge in edges {
        if let (Some(text), Some(pos)) = (edge.label.as_deref(), edge.label_pos) {
            let (w, h) = rendered_text_box(text, END_LABEL_SIZE, false, 14.0);
            taken.push(Rect::new(pos.x - w * 0.5, pos.y - h * 0.5, w, h));
        }
    }
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    for (idx, edge) in edges.iter().enumerate() {
        // A label must not sit in a container its edge has nothing to do with.
        let foreign: Vec<Rect> = nodes
            .iter()
            .filter(|c| c.is_container)
            .filter(|c| {
                [&edge.source.node_id, &edge.target.node_id]
                    .into_iter()
                    .all(|end| !is_ancestor_or_same(&parent_of, end, &c.id))
            })
            .map(|c| c.bbox)
            .collect();
        let ends = [
            (&edge.style.tail_label, false),
            (&edge.style.head_label, true),
        ];
        for (text, from_head) in ends {
            let Some(text) = text.as_deref().filter(|t| !t.is_empty()) else {
                continue;
            };
            let mut line = edge.polyline.clone();
            if from_head {
                line.reverse();
            }
            let mut best: Option<(usize, EndLabel<'a>)> = None;
            for candidate in candidates(idx, text, &line) {
                let clashes = clashes(&candidate, &taken, &foreign, &placed, edges);
                if best.as_ref().is_none_or(|(fewest, _)| clashes < *fewest) {
                    best = Some((clashes, candidate));
                }
                if clashes == 0 {
                    break;
                }
            }
            placed.extend(best.map(|(_, label)| label));
        }
    }
    placed
}

/// The point `distance` along `line`, and the direction of the run it falls on.
fn walk(line: &[Point], distance: f64) -> Option<(Point, f64, f64)> {
    let mut left = distance;
    let mut last = None;
    for run in line.windows(2) {
        let &[a, b] = run else { continue };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length = dx.det_hypot(dy);
        if length <= 0.0 {
            continue;
        }
        let t = (left / length).min(1.0);
        last = Some((Point::new(a.x + dx * t, a.y + dy * t), dx, dy));
        if left <= length {
            break;
        }
        left -= length;
    }
    last
}

/// Spots past the arrowhead, nearest first and never past this end's half of the line.
fn candidates<'a>(edge: usize, text: &'a str, line: &[Point]) -> Vec<EndLabel<'a>> {
    let (w, h) = rendered_text_box(text, END_LABEL_SIZE, false, 14.0);
    let total: f64 = line
        .windows(2)
        .map(|run| match *run {
            [a, b] => (b.x - a.x).det_hypot(b.y - a.y),
            _ => 0.0,
        })
        .sum();
    // The nearest spot sits a little further out on an upright run than on a level one.
    let first_level = line
        .first_chunk::<2>()
        .is_some_and(|[a, b]| (b.x - a.x).abs() > (b.y - a.y).abs());
    let wanted = if first_level { 16.0 } else { 18.0 };
    let mut out = Vec::new();
    // Close to the line first; a ring further off only for crowded ends.
    for off in [0.0, 13.0] {
        for (further, share) in [
            (0.0, 0.3),
            (16.0, 0.45),
            (32.0, 0.45),
            (56.0, 0.45),
            (88.0, 0.45),
            (130.0, 0.45),
        ] {
            let Some((on, dx, dy)) = walk(line, f64::min(wanted + further, total * share)) else {
                continue;
            };
            for first_side in [true, false] {
                let (at, end_anchored) = if dx.abs() > dy.abs() {
                    let y = if first_side {
                        on.y - 7.0 - off
                    } else {
                        on.y + 15.0 + off
                    };
                    (Point::new(on.x, y), dx < 0.0)
                } else {
                    let x = if first_side { 9.0 + off } else { -9.0 - off };
                    (Point::new(on.x + x, on.y + 4.0), !first_side)
                };
                let x = if end_anchored { at.x - w } else { at.x };
                out.push(EndLabel {
                    edge,
                    text,
                    at,
                    end_anchored,
                    frame: Rect::new(x, at.y - SANS_ASCENT * END_LABEL_SIZE, w, h),
                });
            }
        }
    }
    out
}

/// How many boxes, labels and edges a spot would cover.
fn clashes(
    label: &EndLabel<'_>,
    taken: &[Rect],
    foreign: &[Rect],
    placed: &[EndLabel<'_>],
    edges: &[EdgeLayout],
) -> usize {
    let a = label.frame;
    let covers =
        |b: Rect| a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom();
    let boxes = taken
        .iter()
        .chain(foreign)
        .copied()
        .chain(placed.iter().map(|p| p.frame))
        .filter(|b| covers(*b))
        .count();
    // Its own line counts too: past a bend it can run under the text.
    let crossed = edges
        .iter()
        .filter(|e| {
            e.polyline
                .windows(2)
                .any(|w| matches!(*w, [p, q] if segment_clips_rect(p, q, a)))
        })
        .count();
    boxes.saturating_add(crossed)
}
