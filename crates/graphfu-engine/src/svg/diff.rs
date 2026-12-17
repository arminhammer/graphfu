//! How the parts of a diff drawing are marked: every node, container and edge carrying a
//! [`Change`] is recoloured, faded or hidden here, for every view. Nothing in this module moves
//! anything, so all drawings of one layout agree.

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::ir::{Change, Point};
use crate::layout::LayoutResult;

/// Height of the strip the legend takes under a diff drawing.
pub(crate) const LEGEND_HEIGHT: f64 = 34.0;

/// Narrowest drawing the legend fits in.
pub(crate) const LEGEND_WIDTH: f64 = 540.0;

/// Kinds of change the legend names.
const LEGEND: [(Change, &str); 4] = [
    (Change::Added, "added"),
    (Change::Removed, "removed"),
    (Change::Changed, "changed"),
    (Change::Moved, "moved"),
];

/// The steps a played diff names, as `data-diff-phase` values and their captions.
const PHASES: [(&str, &str); 3] = [
    ("before", "before"),
    ("changing", "changing\u{2026}"),
    ("after", "after"),
];

/// The stroke and fill of a marked change.
pub(crate) const fn colors(change: Change) -> Option<(&'static str, &'static str)> {
    match change {
        Change::Added => Some(("#1a7f37", "#dafbe1")),
        Change::Removed => Some(("#cf222e", "#ffebe9")),
        Change::Changed => Some(("#bf8700", "#fff8c5")),
        Change::Moved => Some(("#8250df", "#fbefff")),
        Change::Unchanged | Change::Absent | Change::Present => None,
    }
}

const fn glyph(change: Change) -> &'static str {
    match change {
        Change::Added => "+",
        Change::Removed => "\u{2212}",
        Change::Changed => "~",
        Change::Moved => "\u{2192}",
        Change::Unchanged | Change::Absent | Change::Present => "",
    }
}

/// Attributes of the group around a leaf node or edge: what did not change steps back, and
/// what is not in this drawing is hidden (it still takes its room).
pub(crate) const fn attrs(change: Option<Change>) -> &'static str {
    match change {
        None | Some(Change::Present) => "",
        Some(Change::Added) => r#" data-diff="added""#,
        Some(Change::Removed) => r#" data-diff="removed""#,
        Some(Change::Changed) => r#" data-diff="changed""#,
        Some(Change::Moved) => r#" data-diff="moved""#,
        Some(Change::Unchanged) => r#" data-diff="unchanged" opacity="0.45""#,
        Some(Change::Absent) => r#" data-diff="absent" visibility="hidden""#,
    }
}

/// Write `draw` inside a group of its own when what it draws comes or goes: for the pieces of
/// a node or edge drawn outside its group (ports, shadows, labels), so they come and go with it.
pub(crate) fn with_its_owner(
    out: &mut String,
    change: Option<Change>,
    draw: impl FnOnce(&mut String),
) {
    if matches!(change, Some(Change::Added | Change::Removed)) {
        writeln!(out, "  <g{}>", attrs(change)).unwrap_or_default();
        draw(out);
        out.push_str("  </g>\n");
    } else {
        draw(out);
    }
}

/// Like [`attrs`], for containers, which are context for what they hold and never fade.
pub(crate) const fn container_attrs(change: Option<Change>) -> &'static str {
    match change {
        Some(Change::Unchanged) => r#" data-diff="unchanged""#,
        other => attrs(other),
    }
}

/// `layout` with marked changes painted in their colours. Borrowed when nothing is marked.
pub(crate) fn paint(layout: &LayoutResult) -> Cow<'_, LayoutResult> {
    let marked = layout.nodes.iter().any(|n| n.style.change.is_some())
        || layout.edges.iter().any(|e| e.style.change.is_some());
    if !marked {
        return Cow::Borrowed(layout);
    }
    let mut painted = layout.clone();
    for node in &mut painted.nodes {
        let Some(change) = node.style.change else {
            continue;
        };
        if change == Change::Absent {
            node.style.animated = false;
            node.style.led.clear();
            continue;
        }
        let Some((stroke, fill)) = colors(change) else {
            continue;
        };
        node.style.stroke = Some(stroke.to_owned());
        node.style.fill = Some(fill.to_owned());
        node.style.stroke_width = Some(3.0);
        if change == Change::Removed {
            node.style.stroke_dash = Some(6.0);
            if !node.is_container {
                node.style.opacity = Some(node.style.opacity.unwrap_or(1.0).min(0.6));
            }
        }
    }
    for edge in &mut painted.edges {
        let Some(change) = edge.style.change else {
            continue;
        };
        let Some((stroke, _)) = colors(change) else {
            continue;
        };
        edge.style.stroke = Some(stroke.to_owned());
        edge.style.font_color = Some(stroke.to_owned());
        edge.style.stroke_width = Some(2.6);
        if change == Change::Removed {
            edge.style.stroke_dash = Some(6.0);
        }
    }
    Cow::Owned(painted)
}

/// A round badge saying what happened, centred on `at`, for readers who cannot tell the
/// colours apart.
pub(crate) fn emit_badge(out: &mut String, at: Point, change: Option<Change>) {
    let Some((change, (stroke, _))) = change.and_then(|c| Some((c, colors(c)?))) else {
        return;
    };
    writeln!(
        out,
        r##"    <g data-diff-badge="{}"><circle cx="{:.2}" cy="{:.2}" r="8" fill="{stroke}" stroke="#ffffff" stroke-width="1.5" /><text x="{:.2}" y="{:.2}" text-anchor="middle" font-size="13" font-weight="700" fill="#ffffff">{}</text></g>"##,
        glyph(change),
        at.x,
        at.y,
        at.x,
        at.y + 4.5,
        glyph(change),
    ).unwrap_or_default();
}

/// Whether `layout` is a view of a diff: it keeps a strip for the legend, so that every view
/// is the same size.
pub(crate) fn has_legend(layout: &LayoutResult) -> bool {
    layout.nodes.iter().any(|n| n.style.change.is_some())
}

/// The legend, with its top left corner at `at`. Views of one version alone leave its strip
/// empty.
pub(crate) fn emit_legend(out: &mut String, layout: &LayoutResult, at: Point) {
    let one_version = |c| matches!(c, None | Some(Change::Present | Change::Absent));
    if layout.nodes.iter().all(|n| one_version(n.style.change)) {
        return;
    }
    out.push_str("  <g data-diff-legend=\"true\">\n");
    let mut x = at.x + 12.0;
    for (change, name) in LEGEND {
        emit_badge(out, Point::new(x + 8.0, at.y + 16.0), Some(change));
        writeln!(
            out,
            r##"    <text x="{:.2}" y="{:.2}" font-size="12" fill="#334155">{name}</text>"##,
            x + 22.0,
            at.y + 20.0,
        )
        .unwrap_or_default();
        x += 108.0;
    }
    // Which step of the played diff is showing: see `motion::playback_style`.
    for (phase, caption) in PHASES {
        writeln!(
            out,
            r##"    <text data-diff-phase="{phase}" opacity="0" x="{:.2}" y="{:.2}" font-size="12" font-weight="700" fill="#0f172a">{caption}</text>"##,
            x + 8.0,
            at.y + 20.0,
        ).unwrap_or_default();
    }
    out.push_str("  </g>\n");
}
