//! CSS gradient strings (D2 `style.fill: "linear-gradient(...)"`) as SVG paint servers.

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::layout::LayoutResult;
use crate::num::{Cast as _, Portable as _};

struct Gradient {
    radial: bool,
    /// Degrees clockwise from "to top", as CSS counts them.
    angle: f64,
    stops: Vec<(String, f64)>,
}

/// Split at commas outside parentheses.
fn arguments(body: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0_usize, 0);
    for (at, c) in body.char_indices() {
        match c {
            '(' => depth = depth.saturating_add(1),
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(body.get(start..at).unwrap_or_default().trim());
                start = at.saturating_add(1);
            }
            _ => {}
        }
    }
    parts.push(body.get(start..).unwrap_or_default().trim());
    parts
}

fn direction(word: &str) -> Option<f64> {
    if let Some(degrees) = word.strip_suffix("deg") {
        return degrees.trim().parse().ok();
    }
    let sides = word.strip_prefix("to ")?;
    let has = |side: &str| sides.split_whitespace().any(|s| s == side);
    let angle = match (has("top"), has("right"), has("bottom"), has("left")) {
        (true, true, _, _) => 45.0,
        (_, true, true, _) => 135.0,
        (_, _, true, true) => 225.0,
        (true, _, _, true) => 315.0,
        (true, ..) => 0.0,
        (_, true, ..) => 90.0,
        (_, _, true, _) => 180.0,
        (_, _, _, true) => 270.0,
        _ => return None,
    };
    Some(angle)
}

fn parse(value: &str) -> Option<Gradient> {
    let value = value.trim();
    let (radial, rest) = value
        .strip_prefix("radial-gradient(")
        .map(|rest| (true, rest))
        .or_else(|| {
            value
                .strip_prefix("linear-gradient(")
                .map(|rest| (false, rest))
        })?;
    let mut parts = arguments(rest.strip_suffix(')')?);
    let mut angle = 180.0;
    let first = parts.first().copied()?;
    let shape = radial
        && ["circle", "ellipse", "closest", "farthest", "at "]
            .iter()
            .any(|word| first.starts_with(word));
    if let Some(turned) = direction(first) {
        angle = turned;
        parts.remove(0);
    } else if shape {
        parts.remove(0);
    }
    let last = parts.len().checked_sub(1)?.max(1).to_f64();
    let stops = parts
        .iter()
        .enumerate()
        .map(|(at, part)| {
            let placed = part.rsplit_once(' ').and_then(|(color, offset)| {
                let offset: f64 = offset.strip_suffix('%')?.parse().ok()?;
                Some((color.trim().to_owned(), offset / 100.0))
            });
            placed.unwrap_or_else(|| ((*part).to_owned(), at.to_f64() / last))
        })
        .collect();
    Some(Gradient {
        radial,
        angle,
        stops,
    })
}

fn define(out: &mut String, id: usize, gradient: &Gradient) {
    if gradient.radial {
        writeln!(out, r#"    <radialGradient id="gl-grad-{id}">"#).unwrap_or_default();
    } else {
        let turn = gradient.angle.to_radians();
        let (sin, cos) = (turn.det_sin(), turn.det_cos());
        // The gradient line through the centre of the box, long enough to reach its corners.
        let half = f64::midpoint(sin.abs(), cos.abs());
        writeln!(
            out,
            r#"    <linearGradient id="gl-grad-{id}" x1="{:.3}" y1="{:.3}" x2="{:.3}" y2="{:.3}">"#,
            0.5 - sin * half,
            0.5 + cos * half,
            0.5 + sin * half,
            0.5 - cos * half,
        )
        .unwrap_or_default();
    }
    for (color, offset) in &gradient.stops {
        writeln!(
            out,
            r#"      <stop offset="{offset:.3}" stop-color="{}" />"#,
            super::escape_xml(color)
        )
        .unwrap_or_default();
    }
    out.push_str(if gradient.radial {
        "    </radialGradient>\n"
    } else {
        "    </linearGradient>\n"
    });
}

/// Point every gradient style at a paint server, returning the servers' definitions.
pub(super) fn resolve(layout: &LayoutResult) -> (Cow<'_, LayoutResult>, String) {
    let is_gradient = |v: &Option<String>| v.as_deref().is_some_and(|v| parse(v).is_some());
    let any = layout.nodes.iter().any(|n| {
        is_gradient(&n.style.fill)
            || is_gradient(&n.style.stroke)
            || is_gradient(&n.style.font_color)
    }) || layout
        .edges
        .iter()
        .any(|e| is_gradient(&e.style.stroke) || is_gradient(&e.style.font_color));
    if !any {
        return (Cow::Borrowed(layout), String::new());
    }
    let mut painted = layout.clone();
    let (mut defs, mut count) = (String::new(), 0_usize);
    for node in &mut painted.nodes {
        for slot in [
            &mut node.style.fill,
            &mut node.style.stroke,
            &mut node.style.font_color,
        ] {
            if let Some(gradient) = slot.as_deref().and_then(parse) {
                define(&mut defs, count, &gradient);
                *slot = Some(format!("url(#gl-grad-{count})"));
                count = count.saturating_add(1);
            }
        }
    }
    // A box-relative paint server draws nothing on a straight line, so edges take one colour.
    for edge in &mut painted.edges {
        for slot in [&mut edge.style.stroke, &mut edge.style.font_color] {
            if let Some(gradient) = slot.as_deref().and_then(parse) {
                *slot = gradient.stops.first().map(|(color, _)| color.clone());
            }
        }
    }
    (Cow::Owned(painted), defs)
}
