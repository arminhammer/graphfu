//! Cluster plumbing and operations: endpoints, storage classes, limits and quotas,
//! priorities, monitoring, admission webhooks, API extensions and certificates.
use super::{GOLD, KUBE, PAPER, STEEL, WOOD, paint, plinth, pod_cube, stand};
use crate::icon::iso::{
    Paint, Pt, circle, flat, frustum, on_left, on_right, on_top, prism, project, rounded_rect,
    sphere, walls,
};
use std::fmt::Write as _;
use std::iter::successors;

const DARK: Paint = Paint::new([0x5a, 0x63, 0x6f], [0x45, 0x4d, 0x58], [0x2c, 0x32, 0x3a]);
const GLASS: Paint = Paint::new([0xe3, 0xf2, 0xfd], [0xc6, 0xe3, 0xf7], [0x8c, 0xc3, 0xe8]);
const CARDBOARD: Paint = Paint::new([0xe6, 0xc0, 0x8f], [0xd2, 0xa2, 0x6a], [0xa5, 0x76, 0x45]);

/// Draw the named shape; returns its artwork and the footprint its shadow falls from.
pub(super) fn draw(name: &str) -> Option<(String, Vec<Pt>)> {
    let mut svg = String::new();
    let footprint = match name {
        "endpoints" => stand(&mut svg, 1.25, signpost),
        "storageclass" => stand(&mut svg, 1.05, vending),
        "limitrange" => height_limit(&mut svg),
        "resourcequota" => stand(&mut svg, 1.3, beaker),
        "priorityclass" => podium(&mut svg),
        "servicemonitor" => stand(&mut svg, 1.2, monitor),
        "prometheusrule" => stand(&mut svg, 1.35, beacon),
        "validatingwebhook" => scanner(&mut svg),
        "mutatingwebhook" => anvil(&mut svg),
        "apiservice" => stand(&mut svg, 1.3, puzzle),
        "certificate" => stand(&mut svg, 1.15, diploma),
        _ => return None,
    };
    Some((svg, footprint))
}

// ---------------------------------------------------------------- endpoints

fn sign(text: &str, back: bool) -> String {
    let arrow = if back {
        "M10 3 3 8l7 5"
    } else {
        "M72 3l7 5-7 5"
    };
    format!(
        r##"<rect x="1" y="1" width="80" height="14" rx="2" fill="none" stroke="#fff" stroke-width="1.2"/><path d="{arrow}" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><text x="41" y="11.5" text-anchor="middle" font-family="Menlo, Consolas, monospace" font-weight="bold" font-size="9" fill="#fff">{text}</text>"##
    )
}

/// Endpoints say where a service's traffic goes: a signpost of pod addresses.
fn signpost(svg: &mut String) -> Vec<Pt> {
    let foot = circle(65.0, 65.0, 24.0);
    prism(svg, &foot, 0.0, 6.0, STEEL);
    prism(svg, &circle(65.0, 65.0, 4.0), 6.0, 120.0, STEEL);
    let green = paint([0x2e, 0x7d, 0x32]);
    prism(
        svg,
        &rounded_rect(62.0, 24.0, 68.0, 106.0, 1.0),
        96.0,
        112.0,
        green,
    );
    on_left(svg, 62.0, 106.0, 112.0, &sign("10.0.1.7", false));
    prism(
        svg,
        &rounded_rect(24.0, 62.0, 106.0, 68.0, 1.0),
        64.0,
        80.0,
        green,
    );
    on_right(svg, 24.0, 62.0, 80.0, &sign("10.0.2.4", false));
    prism(
        svg,
        &rounded_rect(62.0, 24.0, 68.0, 106.0, 1.0),
        30.0,
        46.0,
        green,
    );
    on_left(svg, 62.0, 106.0, 46.0, &sign("10.0.3.9", true));
    foot
}

// ---------------------------------------------------------------- storage

/// A storage class hands out volumes on request: a vending machine stocked with drums.
fn vending(svg: &mut String) -> Vec<Pt> {
    let body = rounded_rect(40.0, 18.0, 92.0, 112.0, 4.0);
    prism(svg, &body, 0.0, 118.0, KUBE);
    let mut art = String::from(
        r##"<rect x="4" y="6" width="86" height="14" rx="2" fill="#fff"/><text x="47" y="16.5" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="10" fill="#326ce5">STORAGE</text><rect x="6" y="26" width="56" height="64" rx="2" fill="#1b2a44"/>"##,
    );
    for (row, (w, band)) in [(8.0, "#f2b71f"), (11.0, "#8d6e63"), (14.0, "#d94c3d")]
        .into_iter()
        .enumerate()
    {
        #[expect(clippy::cast_precision_loss, reason = "three rows")]
        let floor = 46.0 + 20.0 * row as f32;
        let h = w * 1.1;
        for col in [0.0_f32, 1.0, 2.0] {
            let cx = 16.0 + 18.0 * col;
            write!(
                art,
                r##"<rect x="{:.1}" y="{:.1}" width="{w}" height="{h:.1}" fill="#e4e8ec"/><rect x="{:.1}" y="{:.1}" width="{w}" height="2.5" fill="{band}"/><ellipse cx="{cx}" cy="{:.1}" rx="{:.1}" ry="2" fill="#fff"/>"##,
                cx - w / 2.0,
                floor - h,
                cx - w / 2.0,
                floor - h / 2.0,
                floor - h,
                w / 2.0
            ).unwrap_or_default();
        }
        write!(
            art,
            r##"<rect x="6" y="{floor:.1}" width="56" height="2" fill="#5d7090"/>"##
        )
        .unwrap_or_default();
    }
    art.push_str(
        r##"<path d="M10 28 30 28 10 70Z" fill="#fff" fill-opacity=".1"/><rect x="66" y="26" width="22" height="64" rx="2" fill="#e8eef9"/><rect x="70" y="32" width="14" height="10" rx="1" fill="#1b2a44"/><text x="77" y="40" text-anchor="middle" font-family="Menlo, Consolas, monospace" font-size="7" fill="#5ee3f5">Gi</text><circle cx="72" cy="52" r="3" fill="#f2b71f"/><circle cx="82" cy="52" r="3" fill="#8d6e63"/><circle cx="72" cy="62" r="3" fill="#d94c3d"/><circle cx="82" cy="62" r="3" fill="#43a047"/><rect x="75" y="72" width="4" height="12" rx="1" fill="#1b2a44"/><rect x="6" y="96" width="56" height="12" rx="2" fill="#1b2a44"/>"##,
    );
    on_left(svg, 40.0, 112.0, 118.0, &art);
    on_right(
        svg,
        40.0,
        18.0,
        118.0,
        r##"<g stroke="#1f4fb0" stroke-width="2" stroke-linecap="round"><path d="M14 96h24M14 102h24M14 108h24"/></g>"##,
    );
    body
}

// ---------------------------------------------------------------- limits

/// A limit range bounds what each pod may ask for: a "you must be this tall" post.
fn height_limit(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    prism(
        svg,
        &rounded_rect(74.0, 74.0, 86.0, 100.0, 1.0),
        5.0,
        118.0,
        PAPER,
    );
    let mut ticks = String::from(r##"<g stroke="#7d8287" stroke-width="1.3">"##);
    let mut long = true;
    for v in successors(Some(4.0), |v| Some(v + 6.0)).take_while(|&v| v < 112.0) {
        write!(
            ticks,
            r#"<path d="M0 {v:.1}h{}"/>"#,
            if long { 10 } else { 5 }
        )
        .unwrap_or_default();
        long = !long;
    }
    ticks.push_str("</g>");
    on_left(svg, 74.0, 100.0, 118.0, &ticks);
    prism(
        svg,
        &rounded_rect(70.0, 70.0, 90.0, 104.0, 1.0),
        34.0,
        39.0,
        paint([0x43, 0xa0, 0x47]),
    );
    prism(
        svg,
        &rounded_rect(70.0, 70.0, 90.0, 104.0, 1.0),
        96.0,
        101.0,
        paint([0xe5, 0x39, 0x35]),
    );
    // The pod, taller than the minimum and shorter than the maximum.
    prism(
        svg,
        &rounded_rect(48.0, 14.0, 82.0, 48.0, 4.0),
        5.0,
        72.0,
        KUBE,
    );
    on_top(
        svg,
        65.0,
        31.0,
        72.0,
        &format!(r#"<g transform="scale(.8)">{}</g>"#, super::WHEEL),
    );
    base
}

/// A resource quota caps what a namespace may use: a measuring beaker with a red line.
fn beaker(svg: &mut String) -> Vec<Pt> {
    let foot = circle(65.0, 65.0, 40.0);
    prism(svg, &foot, 0.0, 4.0, STEEL);
    let liquid = circle(65.0, 65.0, 31.0);
    prism(svg, &liquid, 4.0, 58.0, paint([0x5c, 0x9d, 0xf0]));
    let glass = circle(65.0, 65.0, 34.0);
    svg.push_str(r#"<g opacity=".35">"#);
    walls(svg, &glass, 4.0, 102.0, GLASS);
    svg.push_str("</g>");
    walls(svg, &glass, 99.0, 102.0, STEEL);
    walls(
        svg,
        &circle(65.0, 65.0, 34.5),
        82.0,
        85.0,
        paint([0xe5, 0x39, 0x35]),
    );
    let front = 65.0 - 34.0 / std::f32::consts::SQRT_2;
    for z in [20.0, 36.0, 52.0, 68.0] {
        let (sx, sy) = project(front, front, z);
        write!(
            svg,
            r##"<path d="M{:.1} {sy:.1}h10" stroke="#5f7788" stroke-width="1.5"/>"##,
            sx - 5.0
        )
        .unwrap_or_default();
    }
    let (sx, sy) = project(front, front, 86.0);
    write!(
        svg,
        r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="9" fill="#c62828">max</text>"##,
        sx,
        sy - 4.0
    ).unwrap_or_default();
    foot
}

/// A priority class ranks pods for scheduling and eviction: a winners' podium.
fn podium(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 4.0);
    for (y0, y1, h, medal, place) in [
        (80.0, 116.0, 38.0, [0xc9, 0xcf, 0xd5], "2"),
        (44.0, 80.0, 58.0, [0xf6, 0xc8, 0x45], "1"),
        (8.0, 44.0, 26.0, [0xd8, 0x93, 0x5a], "3"),
    ] {
        let block = Paint::new(medal, PAPER.left, PAPER.right);
        prism(svg, &rounded_rect(36.0, y0, 84.0, y1, 2.0), 4.0, h, block);
        on_left(
            svg,
            36.0,
            y1,
            h,
            &format!(
                r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="20" fill="{}">{place}</text>"#,
                (y1 - y0) / 2.0,
                (h - 4.0) / 2.0 + 8.0,
                crate::icon::iso::hex(crate::icon::iso::shade(medal, 0.75))
            ),
        );
    }
    pod_cube(svg, 48.0, 50.0, 58.0, 24.0);
    base
}

// ---------------------------------------------------------------- monitoring

/// A service monitor watches a service's metrics: a monitor showing a heartbeat.
fn monitor(svg: &mut String) -> Vec<Pt> {
    let foot = rounded_rect(40.0, 40.0, 90.0, 92.0, 6.0);
    prism(svg, &foot, 0.0, 5.0, STEEL);
    prism(
        svg,
        &rounded_rect(58.0, 60.0, 70.0, 72.0, 2.0),
        5.0,
        34.0,
        STEEL,
    );
    prism(
        svg,
        &rounded_rect(52.0, 12.0, 72.0, 118.0, 4.0),
        30.0,
        104.0,
        DARK,
    );
    on_left(
        svg,
        52.0,
        118.0,
        104.0,
        r##"<rect x="6" y="6" width="94" height="60" rx="3" fill="#0f2a1f"/><g stroke="#4ce38a" stroke-opacity=".18" stroke-width="1"><path d="M6 21h94M6 36h94M6 51h94M30 6v60M54 6v60M78 6v60"/></g><path d="M10 40H32l6-18 7 32 6-24 5 10H96" fill="none" stroke="#4ce38a" stroke-width="2.6" stroke-linejoin="round" stroke-linecap="round"/><circle cx="92" cy="14" r="2.5" fill="#e53935"/>"##,
    );
    foot
}

/// A Prometheus rule raises alerts: a flashing beacon.
fn beacon(svg: &mut String) -> Vec<Pt> {
    let foot = circle(65.0, 65.0, 36.0);
    prism(svg, &foot, 0.0, 16.0, DARK);
    walls(
        svg,
        &circle(65.0, 65.0, 36.0),
        10.0,
        13.0,
        paint([0xf2, 0xb7, 0x1f]),
    );
    let red = paint([0xe5, 0x39, 0x35]);
    frustum(
        svg,
        &circle(65.0, 65.0, 28.0),
        &circle(65.0, 65.0, 25.0),
        16.0,
        44.0,
        red,
    );
    let ((cx, cy), r) = sphere(svg, 65.0, 65.0, 44.0, 25.0, [0xef, 0x53, 0x50]);
    let mut rays =
        String::from(r##"<g stroke="#ffb300" stroke-width="4" stroke-linecap="round">"##);
    for angle in [-160.0_f32, -125.0, -90.0, -55.0, -20.0] {
        let a = angle.to_radians();
        write!(
            rays,
            r#"<path d="M{:.1} {:.1}L{:.1} {:.1}"/>"#,
            cx + (r + 8.0) * a.cos(),
            cy + (r + 8.0) * a.sin(),
            cx + (r + 20.0) * a.cos(),
            cy + (r + 20.0) * a.sin()
        )
        .unwrap_or_default();
    }
    rays.push_str("</g>");
    svg.push_str(&rays);
    foot
}

// ---------------------------------------------------------------- admission

/// A validating webhook inspects every request: a security scanner over a conveyor belt.
fn scanner(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 5.0);
    flat(
        svg,
        &rounded_rect(46.0, 8.0, 84.0, 122.0, 2.0),
        5.1,
        "#3a424e",
    );
    for y in successors(Some(14.0), |y| Some(y + 12.0)).take_while(|&y| y < 120.0) {
        flat(
            svg,
            &rounded_rect(46.0, y, 84.0, y + 2.0, 0.5),
            5.2,
            "#56606d",
        );
    }
    flat(
        svg,
        &rounded_rect(46.0, 56.0, 84.0, 74.0, 0.5),
        5.3,
        "#8ee59a",
    );
    // A request waiting its turn, behind the arch.
    prism(
        svg,
        &rounded_rect(52.0, 88.0, 78.0, 114.0, 2.0),
        5.0,
        28.0,
        CARDBOARD,
    );
    prism(
        svg,
        &rounded_rect(84.0, 56.0, 96.0, 74.0, 1.0),
        5.0,
        84.0,
        STEEL,
    );
    prism(
        svg,
        &rounded_rect(34.0, 56.0, 46.0, 74.0, 1.0),
        5.0,
        84.0,
        STEEL,
    );
    prism(
        svg,
        &rounded_rect(34.0, 56.0, 96.0, 74.0, 1.0),
        84.0,
        98.0,
        STEEL,
    );
    on_right(
        svg,
        34.0,
        56.0,
        98.0,
        r##"<rect x="10" y="4" width="42" height="6" rx="3" fill="#43a047"/>"##,
    );
    // A request that passed.
    prism(
        svg,
        &rounded_rect(52.0, 14.0, 78.0, 42.0, 2.0),
        5.0,
        30.0,
        CARDBOARD,
    );
    on_top(
        svg,
        65.0,
        28.0,
        30.0,
        r##"<circle r="9" fill="#43a047"/><path d="M-4 0l3 3 6-6" fill="none" stroke="#fff" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>"##,
    );
    base
}

/// A mutating webhook reshapes requests: an anvil with a hammer coming down.
fn anvil(svg: &mut String) -> Vec<Pt> {
    let base = plinth(svg, 4.0);
    prism(
        svg,
        &rounded_rect(42.0, 32.0, 88.0, 98.0, 3.0),
        4.0,
        18.0,
        DARK,
    );
    prism(
        svg,
        &rounded_rect(54.0, 44.0, 76.0, 86.0, 1.0),
        18.0,
        36.0,
        DARK,
    );
    prism(
        svg,
        &rounded_rect(40.0, 24.0, 90.0, 106.0, 3.0),
        36.0,
        54.0,
        DARK,
    );
    prism(
        svg,
        &rounded_rect(52.0, 8.0, 78.0, 24.0, 2.0),
        42.0,
        54.0,
        DARK,
    );
    prism(
        svg,
        &rounded_rect(56.0, 48.0, 74.0, 78.0, 2.0),
        54.0,
        60.0,
        paint([0xff, 0x8f, 0x00]),
    );
    prism(
        svg,
        &rounded_rect(80.0, 79.0, 122.0, 85.0, 1.0),
        88.0,
        94.0,
        WOOD,
    );
    prism(
        svg,
        &rounded_rect(56.0, 70.0, 80.0, 94.0, 2.0),
        80.0,
        102.0,
        DARK,
    );
    let (sx, sy) = project(60.0, 50.0, 62.0);
    write!(
        svg,
        r##"<g stroke="#ffb300" stroke-width="2.4" stroke-linecap="round"><path d="M{a:.1} {b:.1}l-10-8M{a:.1} {b:.1}l-14 2M{a:.1} {b:.1}l-6-14"/></g>"##,
        a = sx - 4.0,
        b = sy - 2.0
    ).unwrap_or_default();
    base
}

// ---------------------------------------------------------------- extensions

/// An API service plugs another server into the API: a puzzle piece.
fn puzzle(svg: &mut String) -> Vec<Pt> {
    let teal = paint([0x26, 0xa6, 0x9a]);
    prism(svg, &circle(104.0, 62.0, 13.0), 0.0, 22.0, teal);
    prism(svg, &circle(62.0, 104.0, 13.0), 0.0, 22.0, teal);
    let piece = rounded_rect(20.0, 20.0, 100.0, 100.0, 6.0);
    prism(svg, &piece, 0.0, 22.0, teal);
    let hole = |cx: f32, cy: f32| -> Vec<Pt> {
        circle(cx, cy, 12.0)
            .into_iter()
            .filter(|p| p.0 >= 20.0 && p.1 >= 20.0)
            .collect()
    };
    let shadow = crate::icon::iso::hex(teal.right);
    flat(svg, &hole(20.0, 62.0), 22.1, &shadow);
    flat(svg, &hole(62.0, 20.0), 22.1, &shadow);
    on_left(
        svg,
        20.0,
        100.0,
        22.0,
        &format!(r#"<path d="M26 0a12 12 0 0 0 24 0Z" fill="{shadow}"/>"#),
    );
    on_right(
        svg,
        20.0,
        20.0,
        22.0,
        &format!(r#"<path d="M30 0a12 12 0 0 0 24 0Z" fill="{shadow}"/>"#),
    );
    on_top(
        svg,
        64.0,
        64.0,
        22.0,
        r##"<text y="8" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="22" fill="#fff">API</text>"##,
    );
    piece
}

/// A certificate proves who a server is: a framed certificate with a seal.
fn diploma(svg: &mut String) -> Vec<Pt> {
    let stand = rounded_rect(44.0, 24.0, 88.0, 108.0, 4.0);
    prism(svg, &stand, 0.0, 10.0, WOOD);
    prism(
        svg,
        &rounded_rect(60.0, 18.0, 70.0, 112.0, 1.0),
        10.0,
        96.0,
        GOLD,
    );
    on_left(
        svg,
        60.0,
        112.0,
        96.0,
        r##"<rect x="5" y="5" width="84" height="76" fill="#fffaf0" stroke="#c9a227" stroke-width="1.5"/><text x="47" y="22" text-anchor="middle" font-family="Georgia, serif" font-weight="bold" font-size="9" fill="#6d4c41">CERTIFICATE</text><g fill="#c4b49c"><rect x="17" y="30" width="60" height="3" rx="1.5"/><rect x="22" y="38" width="50" height="3" rx="1.5"/><rect x="17" y="46" width="60" height="3" rx="1.5"/></g><g transform="translate(20 60)"><path d="M-5 0v-4a5 5 0 0 1 10 0v4" fill="none" stroke="#2e7d32" stroke-width="2"/><rect x="-7" y="0" width="14" height="10" rx="2" fill="#2e7d32"/></g><path d="M65 68l-4 12 5-3 3 5 2-11M73 68l3 11 2-5 5 2-5-10" fill="#c62828"/><circle cx="70" cy="62" r="9" fill="#e53935" stroke="#b71c1c" stroke-width="1.5"/><circle cx="70" cy="62" r="5" fill="none" stroke="#ffcdd2" stroke-width="1.2"/>"##,
    );
    stand
}
