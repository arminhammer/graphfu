//! Argo's own custom resources, and the brick any other custom resource is drawn as.
//!
//! Every Argo kind is the Argo logo on the plinth. Each Argo project has a shape and colour
//! of its own, and a badge in the corner tells its kinds apart.
use super::{paint, plinth};
use crate::icon::Artwork;
use crate::icon::iso::{Pt, circle, on_left, on_top, prism, project, rounded_rect};
use std::fmt::Write as _;
use std::sync::OnceLock;

/// The Argo kinds drawn here, each `argo_<kind>`.
const KINDS: [&str; 12] = [
    "analysis",
    "application",
    "applicationset",
    "appproject",
    "cronworkflow",
    "eventbus",
    "eventsource",
    "experiment",
    "imageupdater",
    "rollout",
    "sensor",
    "workflow",
];

/// Argo orange.
const ARGO: [u8; 3] = [0xef, 0x7b, 0x4d];

/// Draw the named shape; returns its artwork and the footprint its shadow falls from.
pub(super) fn draw(name: &str) -> Option<(String, Vec<Pt>)> {
    let mut svg = String::new();
    if name == "custom" {
        let base = brick(&mut svg);
        return Some((svg, base));
    }
    let kind = name.strip_prefix("argo_")?;
    if !KINDS.contains(&kind) {
        return None;
    }
    let badge = badge(kind);
    let family = Family::of(kind);
    let base = plinth(&mut svg, 5.0);
    match family.shape {
        Shape::Card => card(&mut svg, family, badge),
        Shape::Steps => steps(&mut svg, family, badge),
        Shape::Block => block(&mut svg, family, badge),
        Shape::Button => button(&mut svg, family, badge),
    }
    Some((svg, base))
}

/// The shape a project's kinds take: a card for Argo CD, a staircase for Rollouts' step by
/// step delivery, a block for a step of a workflow and a button for Events, whose events set things off.
#[derive(Clone, Copy)]
enum Shape {
    Card,
    Steps,
    Block,
    Button,
}

/// The Argo project a kind belongs to, told apart by its shape and colour: the body, the
/// tint of the panel the logo is on and the badge.
#[derive(Clone, Copy)]
struct Family {
    shape: Shape,
    foot: [u8; 3],
    face: &'static str,
    badge: &'static str,
}

impl Family {
    fn of(kind: &str) -> Self {
        match kind {
            "rollout" | "analysis" | "experiment" => Self {
                shape: Shape::Steps,
                foot: [0x43, 0xa0, 0x47],
                face: "#e8f5e9",
                badge: "#2e7d32",
            },
            "workflow" | "cronworkflow" => Self {
                shape: Shape::Block,
                foot: [0x1e, 0x88, 0xe5],
                face: "#e3f2fd",
                badge: "#1565c0",
            },
            "eventsource" | "sensor" | "eventbus" => Self {
                shape: Shape::Button,
                foot: [0xd8, 0x1b, 0x60],
                face: "#fce4ec",
                badge: "#ad1457",
            },
            // Argo CD, and anything else from the project.
            _ => Self {
                shape: Shape::Card,
                foot: ARGO,
                face: "#fff1e9",
                badge: "#d84315",
            },
        }
    }
}

/// The badge of an Argo kind: a white glyph in a 20-unit box centred on the origin.
fn badge(kind: &str) -> Option<&'static str> {
    match kind {
        // The many applications one set generates.
        "applicationset" => Some(
            r##"<g fill="#fff"><rect x="-8" y="-8" width="7" height="7" rx="1.5"/><rect x="1" y="-8" width="7" height="7" rx="1.5"/><rect x="-8" y="1" width="7" height="7" rx="1.5"/><rect x="1" y="1" width="7" height="7" rx="1.5"/></g>"##,
        ),
        // A folder.
        "appproject" => Some(r##"<path d="M-8-6h6l2 2h8v10h-16Z" fill="#fff"/>"##),
        // Traffic shifted step by step.
        "rollout" => Some(
            r##"<path d="M-9 7h5V2h5v-5h5" fill="none" stroke="#fff" stroke-width="2.6" stroke-linejoin="round"/><path d="M4-9l5 5-5 5" fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        // A magnifier.
        "analysis" => Some(
            r##"<circle cx="-2" cy="-2" r="5.5" fill="none" stroke="#fff" stroke-width="2.6"/><path d="M2 2l6 6" stroke="#fff" stroke-width="3" stroke-linecap="round"/>"##,
        ),
        // A flask.
        "experiment" => Some(
            r##"<path d="M-4-8h8M-2-8v6l-6 10h16L2-2v-6" fill="none" stroke="#fff" stroke-width="2.4" stroke-linejoin="round"/>"##,
        ),
        // Steps joined in a flow.
        "workflow" => Some(
            r##"<g fill="#fff"><rect x="-9" y="-3" width="6" height="6" rx="1"/><rect x="3" y="-9" width="6" height="6" rx="1"/><rect x="3" y="3" width="6" height="6" rx="1"/></g><path d="M-3 0h3v-6h3M0 0v6h3" fill="none" stroke="#fff" stroke-width="1.8"/>"##,
        ),
        // A clock.
        "cronworkflow" => Some(
            r##"<circle r="8" fill="none" stroke="#fff" stroke-width="2.4"/><path d="M0-5V0l4 3" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/>"##,
        ),
        // Waves going out.
        "eventsource" => Some(
            r##"<circle cx="-6" r="2.5" fill="#fff"/><path d="M-1-6a8 8 0 0 1 0 12M4-9a12 12 0 0 1 0 18" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/>"##,
        ),
        // The target events trigger.
        "sensor" => Some(
            r##"<circle r="8" fill="none" stroke="#fff" stroke-width="2.2"/><circle r="3.5" fill="#fff"/>"##,
        ),
        // Events carried both ways.
        "eventbus" => Some(
            r##"<path d="M-8-3h14M2-7l4 4-4 4M8 4H-6M-2 0l-4 4 4 4" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        // Refresh arrows.
        "imageupdater" => Some(
            r##"<g fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round"><path d="M-7-1a7 7 0 0 1 13-3"/><path d="M7 1a7 7 0 0 1-13 3"/></g><path d="M7-9v6H1ZM-7 9V3h6Z" fill="#fff"/>"##,
        ),
        // An application is the plain logo.
        _ => None,
    }
}

/// The Argo logo `w` wide with its top left at (`x`, `y`) of a face, or an orange disc when
/// the artwork is not built in.
fn logo(x: f32, y: f32, w: f32) -> String {
    let h = w * 747.0 / 581.0;
    flat_logo().map_or_else(
        || {
            format!(
                r#"<circle cx="{:.1}" cy="{:.1}" r="{:.1}" fill="{}"/>"#,
                x + w / 2.0,
                y + h / 2.0,
                w / 2.0,
                crate::icon::iso::hex(ARGO)
            )
        },
        |(body, width)| {
            format!(
                r#"<g transform="translate({x:.1} {y:.1}) scale({:.4})">{body}</g>"#,
                w / width
            )
        },
    )
}

/// The Argo artwork as plain shapes, its references resolved so it can be drawn any number of
/// times in a picture, with its width.
fn flat_logo() -> Option<&'static (String, f32)> {
    static LOGO: OnceLock<Option<(String, f32)>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let art = Artwork::builtin("cncf/argo")?;
        let tree = usvg::Tree::from_str(
            &art.svg,
            &usvg::Options::default(),
            &usvg::Resolvers::default(),
        )
        .ok()?;
        let svg = tree.to_string(&usvg::WriteOptions::default());
        let open = svg.find("<svg")?;
        let (_, body) = svg.get(open..)?.split_once('>')?;
        let (inner, _) = body.rsplit_once("</svg>")?;
        Some((inner.to_owned(), tree.size().width()))
    })
    .as_ref()
}

/// A panel `w` by `h` tinted for `family`, the logo centred on it at most `logo_w` wide.
fn panel(w: f32, h: f32, family: Family, logo_w: f32) -> String {
    let lw = logo_w.min((h - 12.0) * 581.0 / 747.0);
    let lh = lw * 747.0 / 581.0;
    let mut face = format!(
        r#"<rect x="4" y="4" width="{:.1}" height="{:.1}" rx="5" fill="{}"/>"#,
        w - 8.0,
        h - 8.0,
        family.face
    );
    face.push_str(&logo((w - lw) / 2.0, (h - lh) / 2.0, lw));
    face
}

/// Pin `badge`, if any, at the point (`x`, `y`, `z`).
fn pin(svg: &mut String, (x, y, z): (f32, f32, f32), family: Family, badge: Option<&str>) {
    if let Some(glyph) = badge {
        let color = family.badge;
        let (bx, by) = project(x, y, z);
        write!(
            svg,
            r##"<g transform="translate({bx:.1} {by:.1})"><circle r="15" fill="{color}" stroke="#fff" stroke-width="2.5"/>{glyph}</g>"##
        ).unwrap_or_default();
    }
}

/// A card standing across the cell on a foot, the Argo logo on its face.
fn card(svg: &mut String, family: Family, badge: Option<&str>) {
    let (x0, x1, y0, y1) = (58.0, 66.0, 24.0, 106.0);
    let (floor, top) = (5.0, 104.0);
    let body = paint(family.foot);
    prism(
        svg,
        &rounded_rect(x0 - 10.0, y0 + 4.0, x1 + 10.0, y1 - 4.0, 3.0),
        floor,
        floor + 7.0,
        body,
    );
    prism(
        svg,
        &rounded_rect(x0, y0, x1, y1, 3.0),
        floor + 7.0,
        top,
        body,
    );
    let face = panel(y1 - y0, top - floor - 7.0, family, y1 - y0 - 32.0);
    on_left(svg, x0, y1, top, &face);
    pin(svg, (x0, y0 + 8.0, top - 6.0), family, badge);
}

/// Three steps rising to the right, the logo on the face of the tallest.
fn steps(svg: &mut String, family: Family, badge: Option<&str>) {
    let (x0, x1, floor) = (40.0, 92.0, 5.0);
    let body = paint(family.foot);
    // Lowest first: it is the farthest back.
    for (y0, y1, top) in [(92.0, 112.0, 36.0), (72.0, 92.0, 62.0), (20.0, 72.0, 98.0)] {
        prism(svg, &rounded_rect(x0, y0, x1, y1, 2.0), floor, top, body);
    }
    for (y0, y1, top) in [(92.0, 112.0, 36.0), (72.0, 92.0, 62.0)] {
        let face = format!(
            r#"<rect x="4" y="4" width="{:.1}" height="{:.1}" rx="3" fill="{}"/>"#,
            y1 - y0 - 8.0,
            top - floor - 8.0,
            family.face
        );
        on_left(svg, x0, y1, top, &face);
    }
    let face = panel(52.0, 93.0, family, 34.0);
    on_left(svg, x0, 72.0, 98.0, &face);
    pin(svg, (x0, 28.0, 92.0), family, badge);
}

/// A solid block, the logo on its front.
fn block(svg: &mut String, family: Family, badge: Option<&str>) {
    let (x0, y0, y1, floor, top) = (30.0, 30.0, 100.0, 5.0, 80.0);
    prism(
        svg,
        &rounded_rect(x0, y0, 100.0, y1, 4.0),
        floor,
        top,
        paint(family.foot),
    );
    let face = panel(y1 - y0, top - floor, family, 60.0);
    on_left(svg, x0, y1, top, &face);
    pin(svg, (x0, y0 + 8.0, top - 6.0), family, badge);
}

/// A big round button set in a housing, the logo on its cap: an event sets things off.
fn button(svg: &mut String, family: Family, badge: Option<&str>) {
    let (floor, rim, cap) = (5.0, 36.0, 62.0);
    let housing = paint(crate::icon::iso::shade(family.foot, 0.8));
    prism(
        svg,
        &rounded_rect(18.0, 18.0, 112.0, 112.0, 16.0),
        floor,
        rim,
        housing,
    );
    prism(svg, &circle(65.0, 65.0, 38.0), rim, cap, paint(family.foot));
    let lw = 46.0;
    let lh = lw * 747.0 / 581.0;
    // The logo turned to stand upright on the screen.
    let face = format!(
        r#"<circle r="34" fill="{}"/><g transform="rotate(-45) translate({:.1} {:.1})">{}</g>"#,
        family.face,
        -lw / 2.0,
        -lh / 2.0,
        logo(0.0, 0.0, lw)
    );
    on_top(svg, 65.0, 65.0, cap, &face);
    pin(svg, (100.0, 30.0, cap + 4.0), family, badge);
}

// ---------------------------------------------------------------- any custom resource

/// A custom resource extends Kubernetes with a kind of its own: a toy building brick, marked
/// with a plus.
fn brick(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    let violet = paint([0x7e, 0x57, 0xc2]);
    prism(
        svg,
        &rounded_rect(22.0, 34.0, 108.0, 96.0, 4.0),
        5.0,
        48.0,
        violet,
    );
    let mut studs: Vec<(f32, f32)> = [36.0, 65.0, 94.0]
        .into_iter()
        .flat_map(|x| [50.0, 80.0].map(|y| (x, y)))
        .collect();
    studs.sort_by(|a, b| (b.0 + b.1).total_cmp(&(a.0 + a.1)));
    for (x, y) in studs {
        prism(svg, &circle(x, y, 9.0), 48.0, 57.0, violet);
    }
    on_left(
        svg,
        22.0,
        96.0,
        48.0,
        r##"<path d="M31 11v20M21 21h20" stroke="#fff" stroke-width="6" stroke-linecap="round"/>"##,
    );
    base
}
