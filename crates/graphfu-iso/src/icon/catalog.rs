//! Built-in, procedural isometric shapes. All geometry is emitted as inline SVG.
use crate::icon::iso::{
    ISO_C, ISO_S, Paint, Pt, Rgb, circle, clip, contact_shadow, flat, frustum, glass_lid, hex,
    hull, lid, octagon, on_front, on_left, on_right, on_top, path, prism, project, rounded_rect,
    shade, top_down, walls,
};
use crate::icon::{
    Container, IconError, InlineSvgOpts, container, escape_title, finalize_inline_art,
    inline_svg_element, kube, tone,
};
use std::fmt::Write as _;

const PROVIDERS: &[(&str, &str, &str)] = &[
    ("alibaba", "Alibaba", "#e76b22"),
    ("aws", "AWS", "#ad6500"),
    ("azure", "Azure", "#0878bd"),
    ("digitalocean", "DigitalOcean", "#1264ca"),
    ("gcp", "Google Cloud", "#326ac1"),
    ("hetzner", "Hetzner", "#bf283a"),
    ("ibm", "IBM", "#244b9d"),
    ("kubernetes", "Kubernetes", "#3569c8"),
    ("open_telekom_cloud", "OTC", "#bf196c"),
    ("oracle", "Oracle", "#b53f39"),
    ("orange", "Orange", "#c76110"),
    ("outscale", "Outscale", "#3c6194"),
    ("ovh", "OVH", "#293b82"),
    ("scaleway", "Scaleway", "#6947b6"),
];
const CLOUD_COLORS: &[(&str, Rgb)] = &[
    ("cloud_black", [0x4a, 0x58, 0x66]),
    ("cloud_cyan", [0x3c, 0xbf, 0xef]),
    ("cloud_magenta", [0xd9, 0x5f, 0xb5]),
    ("cloud_white", [0xf7, 0xf8, 0xf9]),
    ("cloud_yellow", [0xf6, 0xc8, 0x45]),
];
const TONES: &[&str] = &[
    "white",
    "poussin",
    "banana",
    "carrot",
    "raspberry",
    "gray",
    "lagoon",
    "azure",
    "sapphire",
    "petrol",
    "green",
    "emeraude",
    "magenta",
    "grape",
    "black",
    "metal",
];
const RESOURCES: &[&str] = &[
    "configmap",
    "pv",
    "pvc",
    "secret",
    "vol-mount_front",
    "vol-mount_side",
    "svc",
    "ingress",
];
const SERVERS: &[&str] = &[
    "micro-virtual-machine",
    "server_partitionned",
    "server_single_partition",
    "server_slim",
    "server-cube",
    "server",
    "storage-extender",
    "storage-server-hdd",
    "storage-server-ssd",
    "virtual-machine",
];

/// Built-in shape library; requires no icon-pack directory.
#[derive(Debug)]
#[non_exhaustive]
pub struct Catalog;

impl Catalog {
    /// List the built-in IDs in lexical order.
    pub fn names() -> impl Iterator<Item = String> {
        let mut names: Vec<_> = SERVERS.iter().map(|s| format!("server/{s}")).collect();
        for key in PROVIDERS
            .iter()
            .map(|p| p.0)
            .chain(CLOUD_COLORS.iter().map(|p| p.0))
        {
            for view in ["front", "side"] {
                names.push(format!("cloud/{key}_{view}"));
            }
        }
        names.extend(
            TONES
                .iter()
                .map(|t| format!("storage/configuration/configuration_tone_{t}")),
        );
        names.extend(
            RESOURCES
                .iter()
                .chain(kube::SHAPES)
                .map(|r| format!("kubernetes/resources/{r}")),
        );
        names.sort_unstable();
        names.into_iter()
    }

    /// Generate the named shape from inline vector geometry.
    ///
    /// # Errors
    /// Returns an error for unknown shapes.
    pub fn load(name: &str) -> Result<CatalogIcon, IconError> {
        let mut tile = "#eef3f6".to_owned();
        // Shapes standing on their own footprint are seen from above as their top faces;
        // the others say what they look like from above.
        let mut plan = None;
        let (drawn, top) = top_down(|| -> Result<_, IconError> {
            Ok(
                if let Some(s) = name.strip_prefix("server/").filter(|s| SERVERS.contains(s)) {
                    server(s)
                } else if let Some((key, view)) = name
                    .strip_prefix("cloud/")
                    .and_then(|s| s.rsplit_once('_'))
                    .filter(|(_, v)| matches!(*v, "front" | "side"))
                {
                    let side = view == "side";
                    "#f7f8f9".clone_into(&mut tile);
                    let (fill, art) =
                        if let Some((_, label, accent)) = PROVIDERS.iter().find(|p| p.0 == key) {
                            (WHITE_CLOUD, logo(label, accent))
                        } else if let Some((_, fill)) = CLOUD_COLORS.iter().find(|p| p.0 == key) {
                            (*fill, String::new())
                        } else {
                            return Err(IconError::unknown_shape(name));
                        };
                    plan = Some(cloud_plan(fill, &art));
                    cloud(side, fill, &art)
                } else if let Some(color) = name
                    .strip_prefix("storage/configuration/configuration_tone_")
                    .filter(|t| TONES.contains(t))
                    .and_then(tone)
                {
                    tile = hex(color);
                    plan = Some(container::plan(Container::Configuration, color, None, "")?);
                    (
                        container::contents(Container::Configuration, color, None, "")?,
                        String::new(),
                    )
                } else if let Some(resource) = name
                    .strip_prefix("kubernetes/resources/")
                    .filter(|r| RESOURCES.contains(r) || kube::SHAPES.contains(r))
                {
                    "#dbe7f3".clone_into(&mut tile);
                    if resource == "configmap" {
                        plan = Some(container::plan(
                            Container::CodeStorage,
                            [0xd9, 0xdc, 0xdf],
                            None,
                            "",
                        )?);
                    }
                    resource_icon(resource)
                } else {
                    return Err(IconError::unknown_shape(name));
                },
            )
        });
        let (body, shadow) = drawn?;
        let plan = plan.or_else(|| (!top.is_empty()).then_some(top)).unwrap_or_else(|| {
            format!(
                r##"<rect x="8" y="8" width="114" height="114" rx="12" fill="{tile}" stroke="#8ea5b4" stroke-width="3"/>"##
            )
        });
        Ok(CatalogIcon {
            body,
            shadow,
            height: DEFAULT_HEIGHT,
            plan,
        })
    }
}

/// Approximate height of the procedural shapes, in `viewBox` units.
const DEFAULT_HEIGHT: f64 = 100.0;

/// Generated vector artwork for standalone icons, shelves and hosts.
#[derive(Debug)]
pub struct CatalogIcon {
    pub(crate) body: String,
    /// Ground shadow, drawn only for standalone icons so stacks stay clean.
    shadow: String,
    /// Height above the ground, in `viewBox` units.
    pub(crate) height: f64,
    /// Top-down drawing in a 130 × 130 floor-unit cell.
    pub(crate) plan: String,
}

impl CatalogIcon {
    /// Render as a standalone inline SVG.
    #[must_use]
    pub fn render(&self, title: &str) -> String {
        self.render_with(title, "")
    }

    /// [`CatalogIcon::render`] with the document's IDs prefixed by `prefix`.
    pub(crate) fn render_with(&self, title: &str, prefix: &str) -> String {
        let title = escape_title(title);
        let body = finalize_inline_art(&self.body, prefix);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="-16 -32 288 288" role="img" aria-labelledby="{prefix}title"><title id="{prefix}title">{title}</title>{}{body}</svg>"#,
            self.shadow
        )
    }
}

// ---------------------------------------------------------------- servers

const SLAB: Paint = Paint::new([0xee, 0xf3, 0xf6], [0xd7, 0xe1, 0xe8], [0x8e, 0xa5, 0xb4]);
const GREEN: Paint = Paint::new([0x9f, 0xc8, 0x6a], [0x8c, 0xb9, 0x52], [0x5c, 0x8a, 0x2f]);
const NAVY: Paint = Paint::new([0x2c, 0x68, 0x91], [0x31, 0x6e, 0x97], [0x1b, 0x46, 0x66]);
const VM_BASE: Paint = Paint::new([0xc4, 0xd6, 0xe2], [0xa9, 0xc1, 0xd1], [0x6b, 0x8a, 0x9f]);
const VM_BLOCK: Paint = Paint::new([0xd9, 0xe7, 0xef], [0xbc, 0xd2, 0xe0], [0x86, 0xa3, 0xb7]);
const GLASS: Paint = Paint::new([0xee, 0xf8, 0xfd], [0xd3, 0xeb, 0xf9], [0xb0, 0xd5, 0xec]);
const LO: f32 = 8.0;
const HI: f32 = 122.0;

fn server(name: &str) -> (String, String) {
    let mut svg = String::new();
    let shadow = contact_shadow(&rounded_rect(LO, LO, HI, HI, 12.0), 14.0);
    match name {
        "server_slim" => slab(&mut svg, 26.0, 1),
        "server-cube" => server_cube(&mut svg),
        "storage-extender" => {
            slab(&mut svg, 44.0, 0);
            let mut art = String::new();
            for row in [10.0, 25.0] {
                for col in [20.0, 46.0, 72.0] {
                    write!(
                        art,
                        r##"<rect x="{col}" y="{row}" width="22" height="8" rx="3" fill="#b9c8d2" stroke="#7a909f"/>"##
                    ).unwrap_or_default();
                }
            }
            on_right(&mut svg, LO, LO, 44.0, &art);
        }
        "server_partitionned" | "server_single_partition" => {
            slab(&mut svg, 34.0, 2);
            partition(&mut svg, 34.0, name == "server_partitionned");
        }
        "storage-server-hdd" | "storage-server-ssd" => {
            slab(&mut svg, 42.0, 2);
            tray(&mut svg, 42.0, name.ends_with("ssd"));
        }
        "micro-virtual-machine" | "virtual-machine" => vm(&mut svg, name.starts_with("micro")),
        _ => slab(&mut svg, 42.0, 2),
    }
    (svg, shadow)
}

/// Rounded server chassis with a power button and `slots` drive bays.
fn slab(svg: &mut String, h: f32, slots: u8) {
    prism(svg, &rounded_rect(LO, LO, HI, HI, 12.0), 0.0, h, SLAB);
    power(svg, LO, HI, h / 2.0);
    let mut art = String::new();
    let pitch = h / (f32::from(slots) + 1.0);
    for i in 1..=slots {
        let y = pitch * f32::from(i) - 3.5;
        write!(
            art,
            r##"<rect x="28" y="{y:.1}" width="28" height="7" rx="3" fill="#b9c8d2" stroke="#7a909f"/>"##
        ).unwrap_or_default();
    }
    on_right(svg, LO, LO, h, &art);
}

fn power(svg: &mut String, x: f32, y: f32, v: f32) {
    on_left(
        svg,
        x,
        y,
        v,
        r##"<circle cx="24" r="6" fill="#c8d5dd" stroke="#91a5b2" stroke-width="1.4"/><path d="M21.8-2.2a3.2 3.2 0 1 0 4.4 0M24-4v3" fill="none" stroke="#7d93a2" stroke-width="1.3" stroke-linecap="round"/>"##,
    );
}

fn server_cube(svg: &mut String) {
    let h = 116.0;
    prism(
        svg,
        &rounded_rect(10.0, 10.0, 120.0, 120.0, 12.0),
        0.0,
        h,
        SLAB,
    );
    let grooves = r##"<path d="M12 34H110M12 106H110" stroke="#f5f8fa" stroke-width="2.2"/>"##;
    on_left(svg, 10.0, 120.0, h, grooves);
    let mut vents = String::from(r##"<path fill="#7f96a5" d=""##);
    for row in 0..9_u8 {
        for col in 0..12_u8 {
            write!(
                vents,
                "M{} {}h3.4v3.4h-3.4Z",
                (6 * u16::from(col)).saturating_add(22),
                (6 * u16::from(row)).saturating_add(44)
            )
            .unwrap_or_default();
        }
    }
    vents.push_str(r##""/><rect x="24" y="14" width="56" height="8" rx="3" fill="#b9c8d2" stroke="#7a909f"/>"##);
    on_right(svg, 10.0, 10.0, h, &format!("{grooves}{vents}"));
    power(svg, 10.0, 120.0, 18.0);
}

fn partition(svg: &mut String, h: f32, quad: bool) {
    prism(
        svg,
        &rounded_rect(16.0, 16.0, 114.0, 114.0, 8.0),
        h,
        h + 9.0,
        GREEN,
    );
    let top = h + 19.0;
    prism(
        svg,
        &rounded_rect(14.0, 14.0, 116.0, 116.0, 6.0),
        h + 9.0,
        top,
        NAVY,
    );
    let art = if quad {
        r##"<rect x="-44" y="-44" width="88" height="88" rx="4" fill="#22557a"/><g fill="#a3cb6f"><rect x="-38" y="-38" width="34" height="34" rx="2"/><rect x="4" y="-38" width="34" height="34" rx="2"/><rect x="-38" y="4" width="34" height="34" rx="2"/><rect x="4" y="4" width="34" height="34" rx="2"/></g>"##
    } else {
        r##"<rect x="-44" y="-44" width="88" height="88" rx="4" fill="#22557a"/><rect x="-38" y="-38" width="76" height="76" rx="3" fill="#a3cb6f"/>"##
    };
    on_top(svg, 65.0, 65.0, top, art);
}

fn tray(svg: &mut String, h: f32, ssd: bool) {
    let recess = r##"<rect x="-42" y="-42" width="84" height="84" rx="4" fill="#a8b9c4"/><rect x="-38" y="-38" width="80" height="80" rx="3" fill="#d2dce2"/>"##;
    let board = if ssd {
        r##"<rect x="-30" y="-26" width="62" height="58" rx="3" fill="#3b4957"/><g fill="#e2b33c"><rect x="-20" y="-24" width="3" height="6"/><rect x="-14" y="-24" width="3" height="6"/><rect x="-8" y="-24" width="3" height="6"/><rect x="-2" y="-24" width="3" height="6"/><rect x="4" y="-24" width="3" height="6"/><rect x="10" y="-24" width="3" height="6"/><rect x="16" y="-24" width="3" height="6"/></g><rect x="-22" y="-12" width="46" height="36" rx="2" fill="#e4e9ec"/><text x="1" y="11" text-anchor="middle" font-family="sans-serif" font-weight="bold" font-size="14" fill="#3b4957">SSD</text>"##
    } else {
        r##"<rect x="-32" y="-32" width="66" height="66" rx="3" fill="#2f3e50"/><circle cx="-2" cy="-2" r="25" fill="#f3c84b"/><circle cx="-2" cy="-2" r="15" fill="none" stroke="#d6a430" stroke-width="1.6"/><circle cx="-2" cy="-2" r="5" fill="#e9eef1"/><path d="M25 25 7 8" stroke="#cfd8de" stroke-width="5" stroke-linecap="round"/><circle cx="25" cy="25" r="5.5" fill="#cfd8de"/>"##
    };
    let tabs = r##"<g fill="#f6f9fa"><rect x="-44" y="-44" width="10" height="10" rx="1"/><rect x="34" y="-44" width="10" height="10" rx="1"/><rect x="-44" y="34" width="10" height="10" rx="1"/><rect x="34" y="34" width="10" height="10" rx="1"/></g>"##;
    on_top(svg, 65.0, 65.0, h, &format!("{recess}{board}{tabs}"));
}

fn vm(svg: &mut String, micro: bool) {
    prism(
        svg,
        &rounded_rect(10.0, 10.0, 120.0, 120.0, 10.0),
        0.0,
        14.0,
        VM_BASE,
    );
    prism(
        svg,
        &rounded_rect(14.0, 14.0, 116.0, 116.0, 8.0),
        14.0,
        26.0,
        VM_BASE,
    );
    power(svg, 10.0, 120.0, 7.0);
    let (lo, hi, top) = if micro {
        (36.0, 96.0, 104.0)
    } else {
        (30.0, 100.0, 94.0)
    };
    prism(svg, &rounded_rect(lo, lo, hi, hi, 3.0), 26.0, top, VM_BLOCK);
    if micro {
        let mut slats = String::new();
        for i in 0..5_u8 {
            write!(
                slats,
                r##"<rect x="{}" y="10" width="4.5" height="58" rx="1" fill="#88a6ba"/>"##,
                (9 * u16::from(i)).saturating_add(10)
            )
            .unwrap_or_default();
        }
        on_left(svg, lo, hi, top, &slats);
        let mut vents = String::new();
        for i in 0..6_u8 {
            let y = (10 * u16::from(i)).saturating_add(10);
            write!(
                vents,
                r##"<rect x="8" y="{y}" width="18" height="3.5" rx="1" fill="#6c8ba0"/><rect x="32" y="{y}" width="18" height="3.5" rx="1" fill="#6c8ba0"/>"##
            ).unwrap_or_default();
        }
        on_right(svg, lo, lo, top, &vents);
    } else {
        on_left(
            svg,
            lo,
            hi,
            top,
            r##"<path d="M14 22l13 10-13 10M32 46h18" fill="none" stroke="#5c7d93" stroke-width="4.5" stroke-linecap="round" stroke-linejoin="round"/>"##,
        );
        let mut gear = String::from(r##"<g fill="#b4ccdb">"##);
        for i in 0..8_u16 {
            write!(
                gear,
                r#"<rect x="-4.5" y="-25" width="9" height="12" rx="1.5" transform="rotate({})"/>"#,
                i.saturating_mul(45)
            )
            .unwrap_or_default();
        }
        gear.push_str(r##"<circle r="18"/></g><circle r="7" fill="#e5eef3"/>"##);
        on_top(svg, 65.0, 65.0, top, &gear);
    }
    let glass = rounded_rect(6.0, 6.0, 124.0, 124.0, 6.0);
    svg.push_str(r#"<g opacity=".42">"#);
    walls(svg, &glass, 0.0, 134.0, GLASS);
    glass_lid(svg, &glass, 134.0, GLASS.top, 0.42);
    svg.push_str("</g>");
    let rim = path(glass.iter().map(|p| project(p.0, p.1, 134.0)));
    let (fx, fy) = project(6.0, 6.0, 134.0);
    write!(
        svg,
        r##"<path d="{rim}" fill="none" stroke="#fff" stroke-opacity=".8" stroke-width="1.4"/><path d="M{fx:.1} {fy:.1}v134" stroke="#fff" stroke-opacity=".6" stroke-width="1.4"/>"##
    ).unwrap_or_default();
}

// ---------------------------------------------------------------- clouds

const WHITE_CLOUD: Rgb = [0xf7, 0xf8, 0xf9];
/// Bumps (u, v, r) and flat base in face-local units, v pointing down.
const BUMPS: [(f32, f32, f32); 4] = [
    (38.0, 70.0, 22.0),
    (72.0, 50.0, 34.0),
    (110.0, 54.0, 28.0),
    (134.0, 72.0, 20.0),
];
const BASE: (f32, f32, f32, f32) = (38.0, 60.0, 134.0, 92.0);
const K: f32 = 1.2;
const DEPTH: f32 = 34.0;
const LIFT: f32 = 12.0;

fn cloud(side_view: bool, front: Rgb, art: &str) -> (String, String) {
    let side = shade(front, 0.88);
    let rim = shade(front, 0.82);
    let z0 = BASE.3 * K + LIFT;
    // Face plane and extrusion: front clouds face the right-hand plane, side clouds the left.
    let to_world = |u: f32, v: f32, d: f32| -> (f32, f32, f32) {
        if side_view {
            (65.0 - DEPTH / 2.0 + d, 65.0 + 85.0 * K - u * K, z0 - v * K)
        } else {
            (65.0 - 85.0 * K + u * K, 65.0 - DEPTH / 2.0 + d, z0 - v * K)
        }
    };
    let mut primitives: Vec<Vec<Pt>> = BUMPS.iter().map(|&(cu, cv, r)| circle(cu, cv, r)).collect();
    let (u0, v0, u1, v1) = BASE;
    primitives.push(vec![(u0, v0), (u1, v0), (u1, v1), (u0, v1)]);
    let mut svg = String::new();
    let mut ground = Vec::new();
    for outline in &primitives {
        let mut pts = Vec::new();
        for &(u, v) in outline {
            for d in [0.0, DEPTH] {
                let (x, y, z) = to_world(u, v, d);
                pts.push(project(x, y, z));
                ground.push(project(x, y - 0.55 * z, 0.0));
            }
        }
        write!(
            svg,
            r#"<path d="{}" fill="{}"/>"#,
            path(hull(pts)),
            hex(side)
        )
        .unwrap_or_default();
    }
    let shape = format!(
        r#"<circle cx="{}" cy="{}" r="{}"/><circle cx="{}" cy="{}" r="{}"/><circle cx="{}" cy="{}" r="{}"/><circle cx="{}" cy="{}" r="{}"/><rect x="{u0}" y="{v0}" width="{}" height="{}"/>"#,
        BUMPS[0].0,
        BUMPS[0].1,
        BUMPS[0].2,
        BUMPS[1].0,
        BUMPS[1].1,
        BUMPS[1].2,
        BUMPS[2].0,
        BUMPS[2].1,
        BUMPS[2].2,
        BUMPS[3].0,
        BUMPS[3].1,
        BUMPS[3].2,
        u1 - u0,
        v1 - v0
    );
    let face = format!(
        r#"<g transform="scale({K})"><g fill="{f}" stroke="{r}" stroke-width="3">{shape}</g><g fill="{f}">{shape}</g>{art}</g>"#,
        f = hex(front),
        r = hex(rim)
    );
    let (x, y, z) = to_world(0.0, 0.0, 0.0);
    if side_view {
        on_left(&mut svg, x, y, z, &face);
    } else {
        on_right(&mut svg, x, y, z, &face);
    }
    let shadow = format!(
        r##"<path d="{}" fill="#8d979f" fill-opacity=".32" stroke="#8d979f" stroke-opacity=".32" stroke-width="10" stroke-linejoin="round"/>"##,
        path(hull(ground))
    );
    (svg, shadow)
}

/// A cloud seen from above, as its face laid flat: a cloud's top is a thin strip, so the
/// top-down drawing shows its outline and mark instead.
fn cloud_plan(fill: Rgb, art: &str) -> String {
    let (u0, v0, u1, v1) = (16.0_f32, 16.0_f32, 156.0_f32, 92.0_f32);
    let scale = 118.0 / (u1 - u0);
    let (x, y) = (
        65.0 - scale * (u0 + u1) / 2.0,
        65.0 - scale * (v0 + v1) / 2.0,
    );
    let shape = BUMPS
        .iter()
        .map(|(cu, cv, r)| format!(r#"<circle cx="{cu}" cy="{cv}" r="{r}"/>"#))
        .chain(std::iter::once(format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}"/>"#,
            BASE.0,
            BASE.1,
            BASE.2 - BASE.0,
            BASE.3 - BASE.1
        )))
        .collect::<String>();
    format!(
        r#"<g transform="translate({x:.1} {y:.1}) scale({scale:.3})"><g fill="{f}" stroke="{r}" stroke-width="5">{shape}</g><g fill="{f}">{shape}</g>{art}</g>"#,
        f = hex(fill),
        r = hex(shade(fill, 0.78))
    )
}

/// Provider mark drawn in cloud-face units, centred near (86, 62).
fn logo(label: &str, accent: &str) -> String {
    match label {
        "AWS" => r##"<text x="86" y="66" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="36" letter-spacing="-1" fill="#232f3e">aws</text><path d="M56 74q30 15 60 0" fill="none" stroke="#ff9900" stroke-width="4.5" stroke-linecap="round"/><path d="M107 70l10 3-5 8" fill="none" stroke="#ff9900" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>"##.into(),
        "Azure" => r##"<rect x="65" y="40" width="20" height="20" fill="#f25022"/><rect x="88" y="40" width="20" height="20" fill="#7fba00"/><rect x="65" y="63" width="20" height="20" fill="#00a4ef"/><rect x="88" y="63" width="20" height="20" fill="#ffb900"/>"##.into(),
        "Google Cloud" => r##"<g transform="translate(86 62) scale(.85) translate(-118 -85)" fill="none" stroke-width="10" stroke-linecap="round"><path d="M87 80q6-23 28-23 13 0 22 11" stroke="#ea4335"/><path d="M132 64q9 7 10 19 18 2 17 16-1 13-16 13h-26" stroke="#4285f4"/><path d="M117 112H94q-12 0-17-8" stroke="#34a853"/><path d="M77 104q-9-19 11-25" stroke="#fbbc05"/></g>"##.into(),
        "Kubernetes" => {
            let mut s = String::from(r##"<path fill="#326ce5" d="M86 34l21 10 5 23-14 18H74L60 67l5-23Z"/><g transform="translate(86 61)" stroke="#fff" stroke-width="3" fill="none" stroke-linecap="round"><circle r="11"/>"##);
            for i in 0..7_u16 {
                write!(s, r#"<path d="M0-4V-17" transform="rotate({})"/>"#, f32::from(i) * 360.0 / 7.0).unwrap_or_default();
            }
            s.push_str(r##"<circle r="3" fill="#fff"/></g>"##);
            s
        }
        _ => {
            let size = 190_usize.checked_div(label.chars().count().max(1)).unwrap_or(0).clamp(14, 30);
            format!(
                r#"<text x="86" y="{}" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="bold" font-size="{size}" fill="{accent}">{}</text>"#,
                (size / 3).saturating_add(62),
                escape_title(label)
            )
        }
    }
}

// ---------------------------------------------------------------- kubernetes

const CHASSIS: Paint = Paint::new([0xf3, 0xf4, 0xf5], [0xdb, 0xdd, 0xe0], [0x98, 0x9d, 0xa2]);
const CHASSIS_HI: Paint = Paint::new([0xf7, 0xf8, 0xf9], [0xe6, 0xe8, 0xea], [0xa9, 0xae, 0xb2]);
const RING: Paint = Paint::new([0xf8, 0xf9, 0xfa], [0xe6, 0xe8, 0xea], [0xae, 0xb3, 0xb8]);
const BADGE: Paint = Paint::new([0xfb, 0xfc, 0xfd], [0xe8, 0xeb, 0xee], [0xbd, 0xc3, 0xc9]);
const DISK: Paint = Paint::new([0xf3, 0xf5, 0xf7], [0xe5, 0xe9, 0xed], [0xa9, 0xb4, 0xbe]);
const BAND: Paint = Paint::new([0x4a, 0x86, 0xf0], [0x3d, 0x7b, 0xec], [0x21, 0x54, 0xb5]);
const TUBE: Paint = Paint::new([0xee, 0xf2, 0xf5], [0xdc, 0xe5, 0xeb], [0xa3, 0xb3, 0xbf]);
const BOX: Paint = Paint::new([0xfa, 0xfb, 0xfc], [0xe7, 0xeb, 0xef], [0xb2, 0xbf, 0xc9]);

fn ports(count: u8, start: f32, pitch: f32, v: f32) -> String {
    let mut art = String::new();
    for i in 0..count {
        let u = start + pitch * f32::from(i);
        write!(
            art,
            r##"<rect x="{u:.1}" y="{v:.1}" width="10" height="8" rx="1" fill="#eceeef" stroke="#5f6469" stroke-width="1.1"/><circle class="gl-led" cx="{:.1}" cy="{:.1}" r="1.6" fill="#3d4246"/>"##,
            u + 5.0,
            v + 4.6
        ).unwrap_or_default();
    }
    art
}

/// Square gray chassis with port rows on both visible faces.
fn chassis(svg: &mut String, h: f32) {
    prism(svg, &rounded_rect(LO, LO, HI, HI, 10.0), 0.0, h, CHASSIS);
    on_left(svg, LO, HI, h, &ports(3, 58.0, 15.0, h - 14.0));
    on_right(svg, LO, LO, h, &ports(3, 14.0, 15.0, h - 14.0));
}

/// Octagonal chassis tier with ports on its three front faces.
fn octo_chassis(svg: &mut String, z0: f32, z1: f32, apothem: f32, paint: Paint) {
    prism(svg, &octagon(65.0, 65.0, apothem, 6.0), z0, z1, paint);
    let edge = 2.0 * apothem * (std::f32::consts::PI / 8.0).tan();
    let near = 65.0 - apothem;
    let far = 65.0 + edge / 2.0;
    let v = (z1 - z0) / 2.0 - 4.0;
    on_left(svg, near, far, z1, &ports(2, 9.0, 16.0, v));
    on_right(svg, 65.0 - edge / 2.0, near, z1, &ports(2, 9.0, 16.0, v));
    on_front(
        svg,
        project(near, 65.0 - edge / 2.0, z1),
        &ports(2, 11.0, 16.0, v),
    );
}

fn badge(svg: &mut String, z: f32, glyph: &str, label: &str) {
    prism(svg, &octagon(65.0, 65.0, 52.0, 5.0), z, z + 8.0, BADGE);
    flat(svg, &octagon(65.0, 65.0, 46.0, 4.0), z + 8.0, "#326ce5");
    on_top(
        svg,
        65.0,
        65.0,
        z + 8.0,
        &format!(
            r##"<g fill="#fff">{glyph}</g><text transform="translate(26 28) rotate(-90)" font-family="Arial, Helvetica, sans-serif" font-size="12" fill="#fff">{label}</text>"##
        ),
    );
}

/// Blue-gray disk of the network appliance (load balancer) shape.
const APPLIANCE: Paint = Paint::new([0xee, 0xf2, 0xf5], [0xcd, 0xd8, 0xe1], [0x8d, 0xa5, 0xb4]);
impl Catalog {
    /// Default ink for single-color glyphs on the network appliance.
    pub const GLYPH_INK: Rgb = [0x84, 0x9b, 0xab];
    /// Default ink for single-color glyphs on the bucket's lighter front.
    pub const BUCKET_INK: Rgb = [0x5f, 0x77, 0x88];

    /// Draw flat artwork lying on the top of a round network appliance, e.g. a load
    /// balancer.
    ///
    /// With `ink`, white fills in the artwork (single-color glyphs such as the AWS
    /// icons) are redrawn in that color and slightly emboldened so they read at
    /// icon size; other artwork keeps its own colors.
    ///
    /// # Errors
    /// Returns an error for invalid SVG artwork.
    pub fn network(artwork: &str, ink: Option<Rgb>) -> Result<CatalogIcon, IconError> {
        crate::icon::validate_svg(artwork)?;
        let art = ink.map_or_else(|| artwork.to_owned(), |rgb| ink_glyph(artwork, rgb));
        let mut svg = String::new();
        let disk = circle(65.0, 65.0, 58.0);
        prism(&mut svg, &disk, 0.0, 46.0, APPLIANCE);
        // A faint bevel where the top meets the wall.
        flat(&mut svg, &circle(65.0, 65.0, 54.0), 46.0, "#f4f7f9");
        // Lay the glyph as the reference icons do: its x-axis runs toward the top
        // face's far-right edge (2 o'clock) and its y-axis toward the near-right edge.
        on_top(&mut svg, 65.0, 65.0, 46.0, &top_glyph(&art));
        Ok(CatalogIcon {
            body: svg,
            shadow: contact_shadow(&disk, 12.0),
            height: 46.0,
            plan: round_plan("#eef2f5", "#8da5b4", &art),
        })
    }

    /// Draw an open, tapered bucket with two hoops in `accent` and flat artwork on its
    /// front, e.g. an S3 bucket.
    ///
    /// With `ink`, white fills in the artwork are redrawn in that color, as for
    /// [`Catalog::network`].
    ///
    /// # Errors
    /// Returns an error for invalid SVG artwork.
    pub fn bucket(artwork: &str, accent: Rgb, ink: Option<Rgb>) -> Result<CatalogIcon, IconError> {
        crate::icon::validate_svg(artwork)?;
        let art = ink.map_or_else(|| artwork.to_owned(), |rgb| ink_glyph(artwork, rgb));
        let mut svg = String::new();
        let radius = |z: f32| BUCKET_FOOT + (BUCKET_MOUTH - BUCKET_FOOT) * z / BUCKET_HEIGHT;
        let ring = |z: f32, grow: f32| circle(65.0, 65.0, radius(z) + grow);
        frustum(
            &mut svg,
            &ring(0.0, 0.0),
            &ring(BUCKET_HEIGHT, 0.0),
            0.0,
            BUCKET_HEIGHT,
            APPLIANCE,
        );
        let hoop = Paint::new(accent, shade(accent, 1.15), shade(accent, 0.72));
        for z in [14.0, BUCKET_HEIGHT - 16.0] {
            frustum(
                &mut svg,
                &ring(z, 1.4),
                &ring(z + 7.0, 1.4),
                z,
                z + 7.0,
                hoop,
            );
        }
        // Rolled rim, then the inside: dark under the far rim, which shades it, and
        // lighter toward the front, so the opening reads as a hole rather than a lid.
        let mouth = circle(65.0, 65.0, BUCKET_MOUTH);
        flat(&mut svg, &mouth, BUCKET_HEIGHT, "#f4f7f9");
        let inside = circle(65.0, 65.0, BUCKET_MOUTH - 5.0);
        flat(&mut svg, &inside, BUCKET_HEIGHT, "#7d94a3");
        let opening: Vec<Pt> = inside
            .iter()
            .map(|p| project(p.0, p.1, BUCKET_HEIGHT))
            .collect();
        for (lift, fill) in [(-12.0, "#97abb8"), (-28.0, "#b3c3ce")] {
            let raised: Vec<Pt> = inside
                .iter()
                .map(|p| project(p.0, p.1, BUCKET_HEIGHT + lift))
                .collect();
            write!(
                svg,
                r#"<path d="{}" fill="{fill}"/>"#,
                path(clip(&raised, &opening))
            )
            .unwrap_or_default();
        }
        // The artwork faces the viewer on the bucket's front, between the hoops.
        let z = BUCKET_HEIGHT * 0.52;
        let r = radius(z) / std::f32::consts::SQRT_2;
        on_front(
            &mut svg,
            project(65.0 - r, 65.0 - r, z),
            &front_glyph(&art, 58.0, 44.0),
        );
        Ok(CatalogIcon {
            body: svg,
            shadow: contact_shadow(&ring(0.0, 0.0), 12.0),
            height: f64::from(BUCKET_HEIGHT),
            plan: round_plan("#b3c3ce", &hex(accent), &art),
        })
    }

    /// Draw a stack of three platters with gaps in `accent` and flat artwork lying on
    /// the top platter, e.g. a block or file storage volume.
    ///
    /// With `ink`, white fills in the artwork are redrawn in that color, as for
    /// [`Catalog::network`].
    ///
    /// # Errors
    /// Returns an error for invalid SVG artwork.
    pub fn disk_stack(
        artwork: &str,
        accent: Rgb,
        ink: Option<Rgb>,
    ) -> Result<CatalogIcon, IconError> {
        crate::icon::validate_svg(artwork)?;
        let art = ink.map_or_else(|| artwork.to_owned(), |rgb| ink_glyph(artwork, rgb));
        let mut svg = String::new();
        let platter = circle(65.0, 65.0, 58.0);
        let spindle = circle(65.0, 65.0, 54.0);
        let gap = Paint::new(accent, shade(accent, 1.1), shade(accent, 0.7));
        let mut z = 0.0;
        for i in 0..3_u8 {
            if i > 0 {
                walls(&mut svg, &spindle, z, z + PLATTER_GAP, gap);
                z += PLATTER_GAP;
            }
            prism(&mut svg, &platter, z, z + PLATTER, APPLIANCE);
            z += PLATTER;
        }
        flat(&mut svg, &circle(65.0, 65.0, 54.0), z, "#f4f7f9");
        on_top(&mut svg, 65.0, 65.0, z, &top_glyph(&art));
        Ok(CatalogIcon {
            body: svg,
            shadow: contact_shadow(&platter, 12.0),
            height: f64::from(z),
            plan: round_plan("#eef2f5", &hex(accent), &art),
        })
    }
}

/// A round body seen from above: a disk with `rim` and the artwork upright on it.
fn round_plan(fill: &str, rim: &str, art: &str) -> String {
    let glyph = inline_svg_element(
        art,
        &InlineSvgOpts {
            id: None,
            xy: Some(("29", "29")),
            width: "72",
            height: "72",
            aspect: None,
            scope: "",
            mark_art: true,
        },
    )
    .unwrap_or_default();
    format!(
        r#"<circle cx="65" cy="65" r="58" fill="{fill}" stroke="{rim}" stroke-width="5"/>{glyph}"#
    )
}

const PLATTER: f32 = 20.0;
const PLATTER_GAP: f32 = 10.0;

const BUCKET_FOOT: f32 = 44.0;
const BUCKET_MOUTH: f32 = 57.0;
const BUCKET_HEIGHT: f32 = 92.0;

/// Redraw a white single-color glyph in `ink`, emboldened by a share of its own size:
/// thin lines vanish at icon size, but a fixed width would fill in small glyphs.
fn ink_glyph(artwork: &str, ink: Rgb) -> String {
    let ink = hex(ink);
    let extent = crate::icon::parse(artwork)
        .ok()
        .and_then(|doc| {
            let view_box = doc.root_element().attribute("viewBox")?.to_owned();
            view_box.split_whitespace().nth(2)?.parse::<f32>().ok()
        })
        .unwrap_or(64.0);
    let width = extent * 0.012;
    let painted =
        format!(r#"fill="{ink}" stroke="{ink}" stroke-width="{width:.2}" stroke-linejoin="round""#);
    ["#FFFFFF", "#ffffff", "#FFF", "#fff", "white"]
        .iter()
        .fold(artwork.to_owned(), |svg, white| {
            svg.replace(&format!(r#"fill="{white}""#), &painted)
        })
}

/// An upright inline `<svg>` of `art` centered on the origin, its drawn outline fitting
/// `width` × `height`.
fn front_glyph(art: &str, width: f32, height: f32) -> String {
    let fit = usvg::Tree::from_str(art, &usvg::Options::default(), &usvg::Resolvers::default())
        .ok()
        .and_then(|tree| {
            let mut points = Vec::new();
            outline_points(tree.root(), &mut points);
            let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            for (x, y) in points {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
            let scale = (width / (hi.0 - lo.0)).min(height / (hi.1 - lo.1));
            (scale.is_finite() && scale > 0.0).then(|| {
                let size = tree.size();
                (
                    -scale * f32::midpoint(lo.0, hi.0),
                    -scale * f32::midpoint(lo.1, hi.1),
                    size.width() * scale,
                    size.height() * scale,
                )
            })
        });
    let (x, y, w, h) = fit.unwrap_or((-width / 2.0, -height / 2.0, width, height));
    let (xs, ys, ws, hs) = (
        format!("{x:.2}"),
        format!("{y:.2}"),
        format!("{w:.2}"),
        format!("{h:.2}"),
    );
    inline_svg_element(
        art,
        &InlineSvgOpts {
            id: None,
            xy: Some((&xs, &ys)),
            width: &ws,
            height: &hs,
            aspect: Some("none"),
            scope: "",
            mark_art: true,
        },
    )
    .unwrap_or_default()
}

/// Projected glyph size on the appliance top, in icon units: 78% of the disk's
/// on-screen width and 77% of its top ellipse's height, as in the reference icons.
const GLYPH_WIDTH: f32 = 0.78 * 2.0 * ISO_C * std::f32::consts::SQRT_2 * 58.0;
const GLYPH_HEIGHT: f32 = 0.77 * 2.0 * ISO_S * std::f32::consts::SQRT_2 * 58.0;

/// An inline `<svg>` of `art` laid on the appliance top, centered on its drawn outline and
/// scaled so the projected outline (not the SVG viewport, nor its unprojected bounding
/// box) spans the reference glyph size.
fn top_glyph(art: &str) -> String {
    let (x, y, width, height) = projected_fit(art).unwrap_or((-48.0, -48.0, 96.0, 96.0));
    let (xs, ys, ws, hs) = (
        format!("{x:.2}"),
        format!("{y:.2}"),
        format!("{width:.2}"),
        format!("{height:.2}"),
    );
    let inner = inline_svg_element(
        art,
        &InlineSvgOpts {
            id: None,
            xy: Some((&xs, &ys)),
            width: &ws,
            height: &hs,
            aspect: Some("none"),
            scope: "",
            mark_art: true,
        },
    )
    .unwrap_or_default();
    format!(r#"<g transform="rotate(-90)">{inner}</g>"#)
}

/// Largest distance from the glyph's center to any of its points, in footprint units:
/// inside the 54-unit bevel of the 58-unit disk, so no glyph runs over the rim.
const GLYPH_RADIUS: f32 = 50.0;

/// Place `art` on the appliance top: after `rotate(-90)` and the top-face projection
/// its outline is centered and spans `GLYPH_WIDTH` × `GLYPH_HEIGHT`, unless that would
/// carry any point beyond `GLYPH_RADIUS` of the center.
/// Returns the image's `x`, `y`, `width` and `height` in the rotated frame.
fn projected_fit(art: &str) -> Option<(f32, f32, f32, f32)> {
    let tree =
        usvg::Tree::from_str(art, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut points = Vec::new();
    outline_points(tree.root(), &mut points);
    // rotate(-90) followed by on_top's matrix: x → (C, −S), y → (C, S).
    let project = |(x, y): Pt| (ISO_C * (x + y), ISO_S * (y - x));
    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for &p in &points {
        let (sx, sy) = project(p);
        lo = (lo.0.min(sx), lo.1.min(sy));
        hi = (hi.0.max(sx), hi.1.max(sy));
    }
    let (qx, qy) = (f32::midpoint(lo.0, hi.0), f32::midpoint(lo.1, hi.1));
    // The art point that projects onto the outline's center.
    let det = 2.0 * ISO_C * ISO_S;
    let center = (
        (ISO_S * qx - ISO_C * qy) / det,
        (ISO_S * qx + ISO_C * qy) / det,
    );
    let reach = points
        .iter()
        .map(|&(x, y)| (x - center.0).hypot(y - center.1))
        .fold(0.0_f32, f32::max);
    let scale = (GLYPH_WIDTH / (hi.0 - lo.0))
        .min(GLYPH_HEIGHT / (hi.1 - lo.1))
        .min(GLYPH_RADIUS / reach);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let size = tree.size();
    Some((
        -scale * center.0,
        -scale * center.1,
        size.width() * scale,
        size.height() * scale,
    ))
}

/// Every path point (control points included) and image or text corner, in canvas units.
fn outline_points(group: &usvg::Group, out: &mut Vec<Pt>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => outline_points(g, out),
            usvg::Node::Path(path) => {
                let transform = path.abs_transform();
                for &point in path.data().points() {
                    let mut p = point;
                    transform.map_point(&mut p);
                    out.push((p.x, p.y));
                }
            }
            usvg::Node::Image(image) => corners(image.abs_bounding_box(), out),
            usvg::Node::Text(text) => corners(text.abs_bounding_box(), out),
        }
    }
}

fn corners(rect: usvg::Rect, out: &mut Vec<Pt>) {
    out.extend([
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]);
}

fn resource_icon(key: &str) -> (String, String) {
    if let Some((svg, footprint)) = kube::draw(key) {
        return (svg, contact_shadow(&footprint, 12.0));
    }
    let mut svg = String::new();
    let mut footprint = rounded_rect(LO, LO, HI, HI, 10.0);
    match key {
        "configmap" => {
            svg = format!(
                include_str!("code-storage.svg"),
                front = "#d9dcdf",
                side = "#9a9fa4",
                inside = "#6f757b",
                mark = r##"<path d="M14 18h48M14 26h60M14 34h40M14 42h54M14 50h34" stroke="#80868b" stroke-width="2.5"/><g transform="translate(0 64)"><rect x="56" width="10" height="8" rx="1" fill="#eceeef" stroke="#5f6469" stroke-width="1.1"/><rect x="72" width="10" height="8" rx="1" fill="#eceeef" stroke="#5f6469" stroke-width="1.1"/><rect x="88" width="10" height="8" rx="1" fill="#eceeef" stroke="#5f6469" stroke-width="1.1"/></g>"##
            );
        }
        "pvc" => {
            chassis(&mut svg, 30.0);
            prism(&mut svg, &circle(65.0, 65.0, 42.0), 30.0, 41.0, RING);
            let inner = circle(65.0, 65.0, 30.0);
            lid(&mut svg, &inner, 41.0, [0xbf, 0xc4, 0xc8]);
            let top: Vec<Pt> = inner.iter().map(|p| project(p.0, p.1, 41.0)).collect();
            let floor: Vec<Pt> = inner.iter().map(|p| project(p.0, p.1, 31.0)).collect();
            write!(
                svg,
                r##"<path d="{}" fill="#e9ebed"/>"##,
                path(clip(&floor, &top))
            )
            .unwrap_or_default();
        }
        "pv" => {
            chassis(&mut svg, 24.0);
            prism(&mut svg, &circle(65.0, 65.0, 34.0), 24.0, 30.0, RING);
            svg.push_str(r#"<g opacity=".55">"#);
            prism(&mut svg, &circle(65.0, 65.0, 26.0), 30.0, 74.0, TUBE);
            svg.push_str("</g>");
            let disk = circle(65.0, 65.0, 40.0);
            for (z0, z1, paint) in [
                (74.0, 82.0, DISK),
                (82.0, 90.0, BAND),
                (90.0, 102.0, DISK),
                (102.0, 110.0, BAND),
                (110.0, 122.0, DISK),
            ] {
                walls(&mut svg, &disk, z0, z1, paint);
            }
            lid(&mut svg, &disk, 122.0, DISK.top);
        }
        "secret" => {
            footprint = rounded_rect(10.0, 10.0, 120.0, 120.0, 6.0);
            let body = Paint::new([0xe9, 0xea, 0xeb], [0xd2, 0xd5, 0xd8], [0x8d, 0x92, 0x97]);
            prism(
                &mut svg,
                &rounded_rect(12.0, 12.0, 118.0, 118.0, 6.0),
                0.0,
                74.0,
                body,
            );
            on_left(
                &mut svg,
                12.0,
                118.0,
                74.0,
                &format!(
                    r##"<path d="M14 12h44M14 20h56M14 28h32M14 36h50M14 44h38" stroke="#7d8287" stroke-width="2.4"/>{}"##,
                    ports(3, 52.0, 15.0, 58.0)
                ),
            );
            on_right(&mut svg, 12.0, 12.0, 74.0, &ports(3, 14.0, 15.0, 58.0));
            prism(&mut svg, &footprint, 74.0, 92.0, CHASSIS_HI);
            on_top(
                &mut svg,
                65.0,
                65.0,
                92.0,
                r##"<g fill="#cdd1d4"><path d="M-14-4v-11a14 14 0 0 1 28 0v11h-7v-11a7 7 0 0 0-14 0v11Z"/><rect x="-24" y="-6" width="48" height="36" rx="5"/></g><path d="M0 0l10 4v7c0 7-5 11-10 13-5-2-10-6-10-13v-7Z" fill="#f4f5f6"/><circle cy="9" r="2.6" fill="#a7adb2"/><path d="M0 10v6" stroke="#a7adb2" stroke-width="2"/>"##,
            );
        }
        "vol-mount_front" | "vol-mount_side" => vol_mount(&mut svg, key.ends_with("side")),
        "svc" => {
            footprint = octagon(65.0, 65.0, 58.0, 6.0);
            octo_chassis(&mut svg, 0.0, 22.0, 58.0, CHASSIS);
            badge(
                &mut svg,
                22.0,
                r#"<rect x="-28" y="-7" width="14" height="14" rx="2"/><rect x="10" y="-26" width="14" height="14" rx="2"/><rect x="10" y="-7" width="14" height="14" rx="2"/><rect x="10" y="12" width="14" height="14" rx="2"/><path d="M-14-1.5H2v-18h8v3H5v15h5v3H5v15h5v3H2v-18h-16Z"/>"#,
                "svc",
            );
        }
        _ => {
            footprint = octagon(65.0, 65.0, 58.0, 6.0);
            octo_chassis(&mut svg, 0.0, 18.0, 58.0, CHASSIS);
            octo_chassis(&mut svg, 19.0, 34.0, 56.0, CHASSIS_HI);
            badge(
                &mut svg,
                34.0,
                r#"<path d="M-26-24-20-30 4-6 18-20H6v-8h26v26h-8V-14L10 0l24 24-6 6L4 6l-24 24-6-6L-2 0Z" transform="scale(.85)"/>"#,
                "ing",
            );
        }
    }
    let shadow = if key == "configmap" {
        String::new()
    } else {
        contact_shadow(&footprint, 12.0)
    };
    (svg, shadow)
}

fn vol_mount(svg: &mut String, side: bool) {
    prism(
        svg,
        &rounded_rect(4.0, 4.0, 126.0, 126.0, 3.0),
        0.0,
        6.0,
        BOX,
    );
    prism(
        svg,
        &rounded_rect(22.0, 22.0, 108.0, 108.0, 4.0),
        6.0,
        72.0,
        BOX,
    );
    prism(
        svg,
        &rounded_rect(12.0, 12.0, 118.0, 118.0, 3.0),
        72.0,
        82.0,
        BADGE,
    );
    let vol = r##"<g fill="none" stroke="#2f6fe0" stroke-width="2"><ellipse cx="43" cy="26" rx="12" ry="5"/><path d="M31 26v10a12 5 0 0 0 24 0V26"/></g><text x="43" y="54" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-size="10" fill="#2f6fe0">vol</text>"##;
    let rotate = if side {
        r#" transform="rotate(-90)""#
    } else {
        ""
    };
    on_top(
        svg,
        65.0,
        65.0,
        82.0,
        &format!(
            r##"<g{rotate}><rect x="-48" y="-20" width="96" height="40" rx="2" fill="#3d3d3d"/><text y="9" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-size="26" fill="#fff">mount</text></g>"##
        ),
    );
    if side {
        on_left(svg, 22.0, 108.0, 72.0, vol);
    } else {
        on_right(svg, 22.0, 22.0, 72.0, vol);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_is_inline_svg() {
        let names: Vec<_> = Catalog::names().collect();
        assert_eq!(names.len(), 116);
        for name in names {
            let svg = Catalog::load(&name).unwrap().render(&name);
            let doc = roxmltree::Document::parse(&svg).unwrap();
            assert!(doc.descendants().any(|n| n.has_tag_name("path")), "{name}");
            assert!(!svg.contains("href=") && !svg.contains("<image"), "{name}");
        }
    }

    #[test]
    fn network_glyphs_span_the_reference_size_whatever_their_margins() {
        // The same 10-unit square drawn with a tight and with a generous viewport.
        for (min, extent) in [(0.0_f32, 10.0_f32), (-20.0, 50.0)] {
            let art = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="{min} {min} {extent} {extent}"><rect width="10" height="10"/></svg>"#
            );
            let fit = projected_fit(&art);
            assert!(fit.is_some(), "{extent}");
            let (x, y, width, _) = fit.unwrap_or_default();
            // Image units per viewBox unit. A square projects to 2·C·side wide and
            // 2·S·side tall; it fills whichever limit binds first.
            let unit = width / extent;
            let fill = (2.0 * ISO_C * 10.0 * unit / GLYPH_WIDTH)
                .max(2.0 * ISO_S * 10.0 * unit / GLYPH_HEIGHT);
            assert!((fill - 1.0).abs() < 0.01, "{extent}: {fill}");
            // The square's center lands on the appliance's center.
            let center = (x + (5.0 - min) * unit, y + (5.0 - min) * unit);
            assert!(
                center.0.abs() < 0.5 && center.1.abs() < 0.5,
                "{extent}: {center:?}"
            );
        }
    }

    #[test]
    #[cfg(feature = "artwork")]
    fn network_glyphs_stay_inside_the_rim() {
        for id in [
            "elastic-load-balancing",
            "gateway-load-balancer",
            "classic-load-balancer",
        ] {
            let art = crate::icon::Artwork::builtin(&format!("aws/{id}")).map(|a| a.svg);
            let art = art.unwrap_or_default();
            let fit = projected_fit(&art);
            assert!(fit.is_some(), "{id}");
            let (x, y, width, _) = fit.unwrap_or_default();
            let tree =
                usvg::Tree::from_str(&art, &usvg::Options::default(), &usvg::Resolvers::default());
            assert!(tree.is_ok(), "{id}");
            let Ok(tree) = tree else { continue };
            let unit = width / tree.size().width();
            let mut points = Vec::new();
            outline_points(tree.root(), &mut points);
            let reach = points
                .iter()
                .map(|&(px, py)| (x + px * unit).hypot(y + py * unit))
                .fold(0.0_f32, f32::max);
            assert!(reach <= GLYPH_RADIUS + 0.01, "{id}: {reach}");
        }
    }
}
