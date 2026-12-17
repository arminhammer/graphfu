//! Procedural Kubernetes objects that have no AWS-style artwork of their own: identities,
//! policies, autoscalers, pod volumes and their mounts.
//!
//! Each shape is a small diorama in one 130-unit cell, built from the solids of
//! [`crate::icon::iso`]: things farther back (larger `x + y`) are drawn first.
use crate::icon::iso::{
    Paint, Pt, Rgb, circle, clip, flat, frustum, hex, led, lid, on_left, on_right, on_top, path,
    prism, project, rounded_rect, scaled, shade, sphere, walls,
};
use std::fmt::Write as _;
use std::iter::successors;

mod argo;
mod cluster;

/// Shapes drawn here, as `kubernetes/resources/<name>`.
pub(crate) const SHAPES: &[&str] = &[
    "argo_analysis",
    "argo_application",
    "argo_applicationset",
    "argo_appproject",
    "argo_cronworkflow",
    "argo_eventbus",
    "argo_eventsource",
    "argo_experiment",
    "argo_imageupdater",
    "argo_rollout",
    "argo_sensor",
    "argo_workflow",
    "custom",
    "anywhere",
    "apiservice",
    "certificate",
    "endpoints",
    "limitrange",
    "mutatingwebhook",
    "priorityclass",
    "prometheusrule",
    "resourcequota",
    "servicemonitor",
    "storageclass",
    "validatingwebhook",
    "clusterrole",
    "clusterrolebinding",
    "crd",
    "group",
    "hpa",
    "networkpolicy",
    "pdb",
    "role",
    "rolebinding",
    "serviceaccount",
    "user",
    "volume_claim",
    "volume_configmap",
    "volume_emptydir",
    "volume_other",
    "volume_projected",
    "volume_secret",
    "volumemount",
    "vpa",
];

const PLINTH: Paint = Paint::new([0xf3, 0xf5, 0xf7], [0xdf, 0xe4, 0xe8], [0xa3, 0xae, 0xb7]);
const KUBE: Paint = Paint::new([0x5b, 0x8c, 0xf0], [0x32, 0x6c, 0xe5], [0x1f, 0x4f, 0xb0]);
const STEEL: Paint = Paint::new([0xe9, 0xec, 0xef], [0xc9, 0xcf, 0xd5], [0x8a, 0x95, 0x9f]);
const ROBOT: Paint = Paint::new([0xee, 0xf0, 0xf4], [0xd6, 0xdb, 0xe3], [0x9d, 0xa6, 0xb4]);
const VIOLET: Paint = Paint::new([0xb3, 0x9d, 0xdb], [0x8e, 0x6f, 0xc9], [0x5e, 0x35, 0xb1]);
const WOOD: Paint = Paint::new([0xe6, 0xc0, 0x8f], [0xd0, 0x9f, 0x67], [0xa0, 0x70, 0x3f]);
const BRICK: Paint = Paint::new([0xdc, 0x93, 0x74], [0xc4, 0x6a, 0x4a], [0x95, 0x48, 0x2f]);
const GOLD: Paint = Paint::new([0xf8, 0xd8, 0x6b], [0xe4, 0xb2, 0x3c], [0xb0, 0x82, 0x1e]);
const FIGURE: Paint = Paint::new([0xa9, 0xbd, 0xd0], [0x7e, 0x98, 0xb2], [0x52, 0x6b, 0x84]);
const PAPER: Paint = Paint::new([0xfd, 0xfd, 0xfe], [0xee, 0xf0, 0xf2], [0xc4, 0xca, 0xd0]);
const BLUEPRINT: Paint = Paint::new([0x8f, 0xb8, 0xec], [0x5d, 0x94, 0xdc], [0x2f, 0x62, 0xab]);
const DRUM: Paint = Paint::new([0xf3, 0xf5, 0xf7], [0xe4, 0xe8, 0xec], [0xa9, 0xb4, 0xbe]);

/// The Kubernetes wheel in white, about 30 units across at scale 1.
const WHEEL: &str = r##"<g fill="none" stroke="#fff" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"><path d="M0-16 12.5-10 15.6 3.6 7 14.4H-7L-15.6 3.6-12.5-10Z"/><path d="M0-4.5V-11M4.4-1.4 10.7-3.5M2.7 3.6 6.6 9M-2.7 3.6-6.6 9M-4.4-1.4-10.7-3.5"/><circle r="4.5" fill="#fff"/></g>"##;

/// Draw the named shape; returns its artwork and the footprint its shadow falls from.
pub(crate) fn draw(name: &str) -> Option<(String, Vec<Pt>)> {
    let mut svg = String::new();
    let footprint = match name {
        "serviceaccount" => stand(&mut svg, 1.2, robot),
        "user" => stand(&mut svg, 1.5, |svg| figure(svg, 65.0, 65.0, 1.0)),
        "group" => stand(&mut svg, 1.15, |svg| {
            for (x, y, s) in [
                (90.0, 90.0, 0.8),
                (96.0, 42.0, 0.8),
                (42.0, 96.0, 0.8),
                (50.0, 50.0, 0.95),
            ] {
                figure(svg, x, y, s);
            }
        }),
        "role" => stand(&mut svg, 1.2, |svg| {
            clipboard(svg, WOOD, "#5e35b1", "Role");
        }),
        "clusterrole" => stand(&mut svg, 1.2, |svg| {
            clipboard(svg, STEEL, "#326ce5", "ClusterRole");
        }),
        "rolebinding" => stamp(&mut svg, VIOLET),
        "clusterrolebinding" => stamp(&mut svg, KUBE),
        "networkpolicy" => firewall(&mut svg),
        "hpa" => scale_out(&mut svg),
        "vpa" => scale_up(&mut svg),
        "pdb" => coins(&mut svg),
        "crd" => blueprint(&mut svg),
        "volumemount" => stand(&mut svg, 1.6, plug),
        "volume_emptydir" => stand(&mut svg, 1.25, bin),
        "anywhere" => stand(&mut svg, 1.4, globe),
        _ => {
            return cluster::draw(name)
                .or_else(|| argo::draw(name))
                .or_else(|| {
                    let (band, glyph) = volume(name.strip_prefix("volume_")?)?;
                    let footprint = stand(&mut svg, 1.3, |svg| drum(svg, band, glyph));
                    Some((svg, footprint))
                });
        }
    };
    Some((svg, footprint))
}

/// Plinth height of [`stand`].
const STAND: f32 = 5.0;

/// The standard plinth with what `draw` draws standing on it, `s` times its drawn size, so
/// free-standing objects fill the same footprint as icons built on a plinth.
fn stand<T>(svg: &mut String, s: f32, draw: impl FnOnce(&mut String) -> T) -> Vec<Pt> {
    let base = plinth(svg, STAND);
    scaled(svg, s, (65.0, 65.0), STAND, draw);
    base
}

fn plinth(svg: &mut String, h: f32) -> Vec<Pt> {
    let outline = rounded_rect(8.0, 8.0, 122.0, 122.0, 10.0);
    prism(svg, &outline, 0.0, h, PLINTH);
    outline
}

fn paint(color: Rgb) -> Paint {
    Paint::new(shade(color, 1.25), color, shade(color, 0.72))
}

// ---------------------------------------------------------------- identities

/// A service account is an identity that is not a person: a little robot wearing its badge.
fn robot(svg: &mut String) -> Vec<Pt> {
    let base = circle(65.0, 65.0, 40.0);
    prism(svg, &base, 0.0, 6.0, PLINTH);
    // Treads, body, neck and head.
    prism(
        svg,
        &rounded_rect(34.0, 38.0, 96.0, 92.0, 6.0),
        6.0,
        16.0,
        STEEL,
    );
    prism(
        svg,
        &rounded_rect(40.0, 42.0, 90.0, 88.0, 8.0),
        16.0,
        62.0,
        ROBOT,
    );
    on_left(
        svg,
        40.0,
        88.0,
        62.0,
        r##"<rect x="9" y="8" width="28" height="34" rx="3" fill="#fff" stroke="#8e6fc9" stroke-width="1.5"/><rect x="9" y="8" width="28" height="8" rx="2" fill="#7b1fa2"/><circle cx="23" cy="24" r="5" fill="#b39ddb"/><path d="M15 36q8-9 16 0" fill="#b39ddb"/><circle cx="23" cy="4" r="2" fill="none" stroke="#7d8287" stroke-width="1.4"/>"##,
    );
    on_right(
        svg,
        40.0,
        42.0,
        62.0,
        r##"<g fill="#9da6b4"><rect x="12" y="14" width="26" height="4" rx="2"/><rect x="12" y="22" width="26" height="4" rx="2"/><rect x="12" y="30" width="18" height="4" rx="2"/></g>"##,
    );
    prism(svg, &circle(65.0, 65.0, 9.0), 62.0, 68.0, STEEL);
    prism(
        svg,
        &rounded_rect(36.0, 38.0, 94.0, 92.0, 10.0),
        68.0,
        104.0,
        ROBOT,
    );
    on_left(
        svg,
        36.0,
        92.0,
        104.0,
        r##"<rect x="7" y="7" width="40" height="22" rx="7" fill="#3a4250"/><circle cx="18" cy="17" r="5" fill="#5ee3f5"/><circle cx="36" cy="17" r="5" fill="#5ee3f5"/><rect x="20" y="24" width="14" height="2.4" rx="1.2" fill="#5ee3f5"/>"##,
    );
    on_right(
        svg,
        36.0,
        38.0,
        104.0,
        r##"<circle cx="29" cy="18" r="8" fill="#c9cfd5" stroke="#8a959f" stroke-width="2"/><circle cx="29" cy="18" r="3" fill="#8a959f"/>"##,
    );
    prism(svg, &circle(65.0, 65.0, 2.5), 104.0, 116.0, STEEL);
    led(svg, 65.0, 65.0, 120.0, 5.0, [0xe5, 0x39, 0x35]);
    base
}

/// A figurine: a tapered body and a round head, `s` times the size of one person.
fn figure(svg: &mut String, x: f32, y: f32, s: f32) {
    let bottom = circle(x, y, 24.0 * s);
    let top = circle(x, y, 15.0 * s);
    prism(svg, &bottom, 0.0, 5.0 * s, PLINTH);
    frustum(
        svg,
        &circle(x, y, 22.0 * s),
        &top,
        5.0 * s,
        50.0 * s,
        FIGURE,
    );
    lid(svg, &top, 50.0 * s, FIGURE.top);
    sphere(svg, x, y, 66.0 * s, 14.0 * s, [0xe9, 0xec, 0xef]);
}

// ---------------------------------------------------------------- authorization

/// The rules a role grants: a checklist on a clipboard.
fn clipboard(svg: &mut String, board: Paint, accent: &str, title: &str) -> Vec<Pt> {
    let foot = rounded_rect(36.0, 22.0, 92.0, 108.0, 8.0);
    prism(svg, &foot, 0.0, 6.0, PLINTH);
    prism(
        svg,
        &rounded_rect(56.0, 24.0, 66.0, 106.0, 3.0),
        6.0,
        114.0,
        board,
    );
    let mut art = format!(
        r##"<rect x="5" y="14" width="72" height="90" rx="2" fill="#fff"/><rect x="5" y="14" width="72" height="16" rx="2" fill="{accent}"/><text x="41" y="26" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="{}" fill="#fff">{title}</text>"##,
        if title.len() > 6 { 9 } else { 11 }
    );
    for (i, width) in [34.0, 42.0, 28.0, 38.0].into_iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "four rows")]
        let v = 40.0 + 15.0 * i as f32;
        write!(
            art,
            r##"<path d="M13 {:.1}l4 4 7-8" fill="none" stroke="#2e9d4f" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"/><rect x="30" y="{:.1}" width="{width}" height="3.5" rx="1.7" fill="#b6bcc2"/>"##,
            v + 2.0,
            v
        ).unwrap_or_default();
    }
    on_left(svg, 56.0, 106.0, 114.0, &art);
    prism(
        svg,
        &rounded_rect(52.0, 48.0, 70.0, 82.0, 3.0),
        106.0,
        120.0,
        STEEL,
    );
    on_left(
        svg,
        52.0,
        82.0,
        120.0,
        r##"<circle cx="17" cy="7" r="3" fill="#8a959f"/>"##,
    );
    foot
}

/// A binding hands a role to a subject: a rubber stamp over its print.
fn stamp(svg: &mut String, ink: Paint) -> Vec<Pt> {
    let sheet = rounded_rect(10.0, 10.0, 120.0, 120.0, 4.0);
    prism(svg, &sheet, 0.0, 3.0, PAPER);
    on_top(
        svg,
        34.0,
        34.0,
        3.0,
        &format!(
            r#"<g fill="none" stroke="{}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><circle r="17"/><circle r="12" stroke-width="1.4"/><path d="M-6 0l4 5 8-10"/></g>"#,
            hex(ink.right)
        ),
    );
    let block = rounded_rect(48.0, 48.0, 104.0, 104.0, 6.0);
    prism(svg, &block, 3.0, 9.0, ink);
    prism(svg, &block, 9.0, 30.0, WOOD);
    frustum(
        svg,
        &circle(76.0, 76.0, 11.0),
        &circle(76.0, 76.0, 7.0),
        30.0,
        58.0,
        WOOD,
    );
    lid(svg, &circle(76.0, 76.0, 7.0), 58.0, WOOD.top);
    sphere(svg, 76.0, 76.0, 70.0, 15.0, ink.left);
    sheet
}

// ---------------------------------------------------------------- policy

/// Mortar lines of a brick face `w` wide and `h` high.
fn bricks(w: f32, h: f32) -> String {
    let mut art = String::from(r##"<g stroke="#f1d3c5" stroke-width="1.4">"##);
    for v in successors(Some(10.0), |v| Some(v + 10.0)).take_while(|&v| v < h) {
        write!(art, r#"<path d="M0 {v:.1}H{w:.1}"/>"#).unwrap_or_default();
    }
    for (row, top) in successors(Some(0.0), |top| Some(top + 10.0))
        .take_while(|&top| top < h)
        .enumerate()
    {
        for u in successors(Some(if row.is_multiple_of(2) { 7.0 } else { 14.0 }), |u| {
            Some(u + 14.0)
        })
        .take_while(|&u| u < w)
        {
            write!(
                art,
                r#"<path d="M{u:.1} {top:.1}v{:.1}"/>"#,
                (h - top).min(10.0)
            )
            .unwrap_or_default();
        }
    }
    art.push_str("</g>");
    art
}

fn wall(svg: &mut String, y0: f32, y1: f32, h: f32) {
    let (x0, x1) = (46.0, 78.0);
    prism(svg, &rounded_rect(x0, y0, x1, y1, 1.0), 5.0, h, BRICK);
    on_left(svg, x0, y1, h, &bricks(y1 - y0, h - 5.0));
    on_right(svg, x0, y0, h, &bricks(x1 - x0, h - 5.0));
}

/// A network policy decides what may pass: a brick wall with a boom gate in its gap.
fn firewall(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    wall(svg, 80.0, 120.0, 46.0);
    // The boom, striped from the back post to the front one.
    let mut red = true;
    for y in successors(Some(84.0_f32), |y| Some((y - 7.0).max(48.0))).take_while(|&y| y > 48.0) {
        let next = (y - 7.0).max(48.0);
        let stripe = if red {
            paint([0xe5, 0x39, 0x35])
        } else {
            Paint::new([0xff, 0xff, 0xff], [0xf1, 0xf3, 0xf5], [0xc4, 0xca, 0xd0])
        };
        prism(
            svg,
            &rounded_rect(58.0, next, 66.0, y, 0.5),
            30.0,
            38.0,
            stripe,
        );
        red = !red;
    }
    // The gate post, with its light.
    prism(
        svg,
        &rounded_rect(54.0, 32.0, 70.0, 48.0, 3.0),
        5.0,
        48.0,
        STEEL,
    );
    led(svg, 62.0, 40.0, 55.0, 7.0, [0x43, 0xa0, 0x47]);
    base
}

/// A pod budget keeps enough pods up: stacks of coins struck with the wheel.
fn coins(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 4.0);
    for (x, y, n) in [
        (86.0, 86.0, 7_u8),
        (92.0, 40.0, 4),
        (40.0, 92.0, 5),
        (42.0, 42.0, 2),
    ] {
        let coin = circle(x, y, 19.0);
        let mut z = 4.0;
        for _ in 0..n {
            prism(svg, &coin, z, z + 6.0, GOLD);
            z += 7.0;
        }
        on_top(
            svg,
            x,
            y,
            z - 1.0,
            &format!(
                r##"<circle r="15" fill="none" stroke="#c99a2e" stroke-width="1.5"/><g transform="scale(.6)" opacity=".9">{}</g>"##,
                WHEEL.replace("#fff", "#c99a2e")
            ),
        );
    }
    base
}

// ---------------------------------------------------------------- autoscaling

fn pod_cube(svg: &mut String, x: f32, y: f32, z: f32, side: f32) {
    let h = z + side;
    prism(
        svg,
        &rounded_rect(x, y, x + side, y + side, 4.0),
        z,
        h,
        KUBE,
    );
    on_top(
        svg,
        x + side / 2.0,
        y + side / 2.0,
        h,
        &format!(r#"<g transform="scale({:.2})">{WHEEL}</g>"#, side / 42.0),
    );
}

/// A horizontal autoscaler adds pods: two pods and a third one appearing.
fn scale_out(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    pod_cube(svg, 54.0, 86.0, 5.0, 30.0);
    pod_cube(svg, 54.0, 50.0, 5.0, 30.0);
    svg.push_str(r#"<g opacity=".35">"#);
    pod_cube(svg, 54.0, 14.0, 5.0, 30.0);
    svg.push_str("</g>");
    flat(
        svg,
        &[
            (20.0, 100.0),
            (20.0, 42.0),
            (13.0, 42.0),
            (25.0, 22.0),
            (37.0, 42.0),
            (30.0, 42.0),
            (30.0, 100.0),
        ],
        5.2,
        "#43a047",
    );
    base
}

/// A vertical autoscaler gives a pod more room: a pod inside a larger glass case.
fn scale_up(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    pod_cube(svg, 46.0, 46.0, 5.0, 38.0);
    let case = rounded_rect(30.0, 30.0, 100.0, 100.0, 6.0);
    let glass = Paint::new([0xd8, 0xee, 0xfb], [0xbf, 0xe0, 0xf6], [0x8c, 0xc3, 0xe8]);
    svg.push_str(r#"<g opacity=".38">"#);
    prism(svg, &case, 5.0, 86.0, glass);
    svg.push_str("</g>");
    on_left(
        svg,
        30.0,
        100.0,
        86.0,
        r##"<path d="M35 64V24M27 32l8-10 8 10M27 56l8 10 8-10" fill="none" stroke="#43a047" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/>"##,
    );
    base
}

// ---------------------------------------------------------------- definitions

/// A custom resource definition is the plan of a new kind: a blueprint with its roll and
/// pencil.
fn blueprint(svg: &mut String) -> Vec<Pt> {
    let table = rounded_rect(8.0, 8.0, 122.0, 122.0, 6.0);
    prism(svg, &table, 0.0, 10.0, PLINTH);
    let sheet = rounded_rect(14.0, 14.0, 116.0, 116.0, 1.0);
    flat(svg, &sheet, 10.2, "#2563b8");
    let mut art = String::from(r##"<g stroke="#fff" stroke-opacity=".22" stroke-width="1">"##);
    for g in successors(Some(-48.0), |g| Some(g + 12.0)).take_while(|&g| g <= 48.0) {
        write!(art, r#"<path d="M{g} -50V50M-50 {g}H50"/>"#).unwrap_or_default();
    }
    art.push_str(
        r##"</g><g fill="none" stroke="#fff" stroke-width="2.2" stroke-linejoin="round"><path d="M-18-30h40v40h-40Z"/><path d="M-18-30l-14 14v40h40l14-14M-32-16h40v40M8-16l14-14"/><path d="M-32 34h40M-32 30v8M8 30v8" stroke-width="1.4"/></g>"##,
    );
    on_top(svg, 65.0, 65.0, 10.2, &art);
    // The pencil, lying along the front edge.
    let lead = Paint::new([0xf5, 0xde, 0xb3], [0xe6, 0xc8, 0x94], [0xb8, 0x96, 0x5c]);
    prism(
        svg,
        &rounded_rect(30.0, 20.0, 96.0, 26.0, 1.0),
        10.2,
        16.0,
        paint([0xf2, 0xb8, 0x2a]),
    );
    prism(
        svg,
        &rounded_rect(96.0, 20.0, 104.0, 26.0, 1.0),
        10.2,
        16.0,
        paint([0xe9, 0x8f, 0xa6]),
    );
    prism(
        svg,
        &rounded_rect(22.0, 21.0, 30.0, 25.0, 1.0),
        10.2,
        15.0,
        lead,
    );
    // The rolled copy, standing at the back.
    let roll = circle(100.0, 100.0, 10.0);
    prism(svg, &roll, 10.0, 74.0, BLUEPRINT);
    lid(
        svg,
        &circle(100.0, 100.0, 4.0),
        74.0,
        shade(BLUEPRINT.right, 0.8),
    );
    table
}

// ---------------------------------------------------------------- volumes

/// Band color and lid glyph of a pod volume backed by `source`.
fn volume(source: &str) -> Option<(Rgb, &'static str)> {
    Some(match source {
        "configmap" => (
            [0xf2, 0xb7, 0x1f],
            r##"<g fill="none" stroke="#c99a06" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"><path d="M-6-13q-5 0-5 5v4q0 4-4 4 4 0 4 4v4q0 5 5 5M6-13q5 0 5 5v4q0 4 4 4-4 0-4 4v4q0 5-5 5"/></g>"##,
        ),
        "secret" => (
            [0xd9, 0x4c, 0x3d],
            r##"<g fill="none" stroke="#c0392b" stroke-width="3.5" stroke-linecap="round"><circle cx="-8" r="7"/><path d="M-1 0h17M10 0v6M15 0v5"/></g>"##,
        ),
        "projected" => (
            [0x9c, 0x64, 0xc8],
            r##"<g fill="#fff" stroke="#8e24aa" stroke-width="2"><rect x="-6" y="-14" width="18" height="14" rx="2"/><rect x="-10" y="-8" width="18" height="14" rx="2"/><rect x="-14" y="-2" width="18" height="14" rx="2"/></g>"##,
        ),
        "claim" => (
            [0x8d, 0x6e, 0x63],
            r##"<g fill="none" stroke="#6d4c41" stroke-width="3"><ellipse rx="14" ry="6" cy="-6"/><path d="M-14-6v12a14 6 0 0 0 28 0V-6"/></g>"##,
        ),
        "other" => (
            [0x90, 0xa4, 0xae],
            r##"<path d="M-14-10h10l4 4h14v16h-28Z" fill="#fff" stroke="#607d8b" stroke-width="2.5" stroke-linejoin="round"/>"##,
        ),
        _ => return None,
    })
}

/// A pod volume: a drum banded in the color of what backs it, its source on the lid.
fn drum(svg: &mut String, band: Rgb, glyph: &str) -> Vec<Pt> {
    let outline = circle(65.0, 65.0, 40.0);
    let band = paint(band);
    for (z0, z1, p) in [
        (0.0, 8.0, DRUM),
        (8.0, 16.0, band),
        (16.0, 40.0, DRUM),
        (40.0, 48.0, band),
        (48.0, 56.0, DRUM),
    ] {
        walls(svg, &outline, z0, z1, p);
    }
    lid(svg, &outline, 56.0, DRUM.top);
    flat(svg, &circle(65.0, 65.0, 30.0), 56.1, "#fff");
    on_top(
        svg,
        65.0,
        65.0,
        56.2,
        &format!(r#"<g transform="scale(1.3)">{glyph}</g>"#),
    );
    outline
}

/// An `emptyDir` starts empty with its pod: an open, empty bin.
fn bin(svg: &mut String) -> Vec<Pt> {
    let outer = rounded_rect(22.0, 22.0, 108.0, 108.0, 8.0);
    prism(svg, &outer, 0.0, 44.0, DRUM);
    let inner = rounded_rect(31.0, 31.0, 99.0, 99.0, 5.0);
    lid(svg, &inner, 44.0, [0xa9, 0xb4, 0xbe]);
    let top: Vec<Pt> = inner.iter().map(|p| project(p.0, p.1, 44.0)).collect();
    let floor: Vec<Pt> = inner.iter().map(|p| project(p.0, p.1, 6.0)).collect();
    write!(
        svg,
        r##"<path d="{}" fill="#e4e8ec"/>"##,
        path(clip(&floor, &top))
    )
    .unwrap_or_default();
    on_left(
        svg,
        22.0,
        108.0,
        44.0,
        r##"<path d="M16 22h54" stroke="#a9b4be" stroke-width="3" stroke-linecap="round" stroke-dasharray="7 6"/>"##,
    );
    outer
}

/// A volume mount plugs a volume into a container: a plug seated in a socket.
fn plug(svg: &mut String) {
    flat(svg, &circle(65.0, 65.0, 30.0), 0.1, "#c9cfd5");
    flat(svg, &circle(65.0, 65.0, 24.0), 0.2, "#7d8791");
    let body = paint([0x8d, 0x6e, 0x63]);
    prism(svg, &circle(65.0, 65.0, 17.0), 0.0, 30.0, body);
    prism(svg, &circle(65.0, 65.0, 24.0), 30.0, 42.0, body);
    on_top(
        svg,
        65.0,
        65.0,
        42.0,
        r##"<path d="M0-12V9M-8 2l8 8 8-8" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round" transform="rotate(-45)"/>"##,
    );
}

// ---------------------------------------------------------------- outside

/// Any address at all: a globe on its stand.
fn globe(svg: &mut String) -> Vec<Pt> {
    let foot = circle(65.0, 65.0, 26.0);
    prism(svg, &foot, 0.0, 6.0, STEEL);
    prism(svg, &circle(65.0, 65.0, 4.0), 6.0, 24.0, STEEL);
    let ((cx, cy), r) = sphere(svg, 65.0, 65.0, 60.0, 34.0, [0x4f, 0x9b, 0xe6]);
    write!(
        svg,
        r##"<g transform="translate({cx:.1} {cy:.1})"><g fill="#7cc46a"><path d="M{a:.1} {b:.1}q8-10 20-6 6 8-2 14-10 2-12 10-8 2-10-6 2-8 4-12Z"/><path d="M{c:.1} {d:.1}q10-2 14 6-2 10-10 12-6-4-4-18Z"/><path d="M{e:.1} {f:.1}q6-6 14-2 0 6-8 8Z"/></g><g fill="none" stroke="#fff" stroke-opacity=".55" stroke-width="1.6"><ellipse rx="{r:.1}" ry="{eq:.1}"/><ellipse rx="{m:.1}" ry="{r:.1}"/><path d="M{l:.1} {h:.1}H{rr:.1}M{l:.1} {nh:.1}H{rr:.1}"/></g></g>"##,
        a = -0.62 * r,
        b = -0.3 * r,
        c = 0.18 * r,
        d = 0.05 * r,
        e = -0.1 * r,
        f = -0.72 * r,
        eq = 0.33 * r,
        m = 0.42 * r,
        l = -0.86 * r,
        rr = 0.86 * r,
        h = -0.5 * r,
        nh = 0.5 * r,
    ).unwrap_or_default();
    foot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_draws() {
        for name in SHAPES {
            let (svg, footprint) = draw(name).unwrap();
            assert!(!svg.is_empty(), "{name}");
            assert!(footprint.len() > 3, "{name}");
        }
        assert!(draw("volume_nope").is_none());
    }
}
