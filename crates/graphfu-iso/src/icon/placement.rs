//! Ground geometry of generated drawings, so a diagram renderer can stand them on a floor plan.
//!
//! Floor coordinates follow the diagram's floor plan: the origin is the footprint's back corner
//! (the corner furthest from the viewer), `x` runs toward the right corner and `y` toward the left
//! corner. One floor unit projects to `cos 30°` horizontal `viewBox` units, the same isometric
//! projection the layout engine uses, so a footprint scales onto a node's bounding box with one
//! uniform factor. Heights are in `viewBox` units.
//!
//! Every drawing also has a top-down plan rendering whose `viewBox` is the footprint itself, so
//! the same footprint can be drawn from above without moving anything.

use graphfu_engine::num::Cast as _;
use std::fmt::Write as _;
use std::iter::successors;

use crate::icon::container::Container;
use crate::icon::host::{Host, hosts_svg, platform};
use crate::icon::{
    ArtDefs, CAPACITY, IconError, InlineSvgOpts, LAYER_PITCH, SHELF_EDGE_X, SHELF_EDGE_Y,
    StackIcon, escape_title, finalize_inline_art, inline_svg_element, mixed_stack, panel, shade,
    single, stack_top,
};

/// `cos 30°`.
const COS: f64 = 0.866_025_403_784_438_6;
/// Side of one module's footprint, in floor units.
pub const CELL: f64 = 130.0;
/// Distance between neighboring cells on a shelf.
const PITCH: f64 = 128.0 / COS;
/// Side of one shelf section (three cells).
const SHELF: f64 = 385.0 / COS;
/// Gap between a shelf's edge and its outer cells.
const INSET: f64 = (SHELF - 2.0 * PITCH - CELL) / 2.0;
/// Thickness of a shelf below the modules standing on it.
const SHELF_THICKNESS: f64 = 12.0;
/// Height of a host chassis.
const CHASSIS_HEIGHT: f64 = 104.0;
/// Height of a compute module.
const MODULE_HEIGHT: f64 = 130.0;
/// How far a standalone module's feet reach below its body.
const FEET: f64 = 7.0;

/// Where one stacked icon stands, in floor coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Slot {
    /// Offset of the cell's back corner along the floor's `x` axis.
    pub x: f64,
    /// Offset of the cell's back corner along the floor's `y` axis.
    pub y: f64,
    /// Extent along `x`.
    pub width: f64,
    /// Extent along `y`.
    pub depth: f64,
    /// Height of the surface the icon stands on.
    pub z: f64,
    /// Height of the icon above that surface.
    pub height: f64,
}

/// How a drawing stands on the ground.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Placement {
    /// The isometric drawing's `viewBox` as `[x, y, width, height]`.
    pub view_box: [f64; 4],
    /// Screen position of the footprint's back corner on the ground, in `viewBox` units.
    pub origin: [f64; 2],
    /// Footprint extent along the floor's `x` and `y` axes, in floor units.
    pub footprint: [f64; 2],
    /// The part of the footprint the drawing stands on, as `[x, y, width, depth]` in floor
    /// units from the footprint's back corner: the whole footprint, unless padded.
    pub body: [f64; 4],
    /// Height of the tallest part above the ground, in `viewBox` units.
    pub height: f64,
    /// One slot per input icon, in input order.
    pub slots: Vec<Slot>,
}

impl Placement {
    /// Screen position of the footprint's center on the ground, in `viewBox` units.
    #[must_use]
    pub fn anchor(&self) -> [f64; 2] {
        let [x, y] = self.origin;
        let [fx, fy] = self.footprint;
        [x + (fx - fy) * 0.5 * COS, y + (fx + fy) * 0.25]
    }

    /// Horizontal distance between the footprint's left and right corners, in `viewBox` units.
    #[must_use]
    pub fn footprint_width(&self) -> f64 {
        (self.footprint[0] + self.footprint[1]) * COS
    }
}

/// A generated drawing with its geometry and its top-down rendering.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Placed {
    /// Standalone isometric SVG document.
    pub svg: String,
    /// Standalone top-down SVG document whose `viewBox` is `0 0 footprint[0] footprint[1]`.
    pub plan: String,
    /// Ground geometry of `svg`, shared by `plan`.
    pub placement: Placement,
}

impl Placed {
    /// Reserve `pad` floor units of empty floor behind the drawing, along `-x` and `-y`.
    ///
    /// A tall drawing hides the floor behind it, so laying it out on a footprint that includes
    /// that floor keeps neighbours and labels out of its shadow. The isometric drawing does not
    /// move; its footprint, origin and slots grow toward the back, and the plan drawing gains
    /// the empty band.
    #[must_use]
    pub fn pad_back(mut self, pad: f64) -> Self {
        if pad <= 0.0 || !pad.is_finite() {
            return self;
        }
        let [fx, fy] = self.placement.footprint;
        let [nx, ny] = [fx + pad, fy + pad];
        let old = format!(r#"width="{fx:.2}" height="{fy:.2}" viewBox="0 0 {fx:.2} {fy:.2}""#);
        let new = format!(r#"width="{nx:.2}" height="{ny:.2}" viewBox="0 0 {nx:.2} {ny:.2}""#);
        if let (Some(open), Some(close)) = (self.plan.find(">\n"), self.plan.rfind("</svg>"))
            && let (Some(head), Some(body)) = (
                self.plan.get(..open.saturating_add(2)),
                self.plan.get(open.saturating_add(2)..close),
            )
        {
            self.plan = format!(
                "{}<g transform=\"translate({pad:.2} {pad:.2})\">\n{body}</g>\n</svg>\n",
                head.replacen(&old, &new, 1)
            );
        }
        let placement = &mut self.placement;
        // The back corner moves by (-pad, -pad) on the floor: straight up the screen.
        placement.origin[1] -= pad;
        placement.footprint = [nx, ny];
        placement.body[0] += pad;
        placement.body[1] += pad;
        for slot in &mut placement.slots {
            slot.x += pad;
            slot.y += pad;
        }
        self
    }
}

/// Draw one icon on its own.
///
/// `id_prefix` is prepended to every ID in both documents, so several drawings can be inlined
/// into one SVG without collisions.
///
/// # Errors
/// Returns an error for invalid artwork or options.
pub fn place_icon(icon: &StackIcon, title: &str, id_prefix: &str) -> Result<Placed, IconError> {
    let svg = single(icon, title, id_prefix)?;
    let (view_box, lift, height) = match icon {
        StackIcon::Catalog(asset) => ([-16.0, -32.0, 288.0, 288.0], 0.0, asset.height),
        StackIcon::Compute { .. } => ([-16.0, -32.0, 288.0, 288.0], FEET, MODULE_HEIGHT + FEET),
        StackIcon::Container { shape, .. } => {
            let view_box = if *shape == Container::Cargo {
                [-16.0, -32.0, 288.0, 288.0]
            } else {
                [0.0, 0.0, 256.0, 256.0]
            };
            (view_box, 0.0, MODULE_HEIGHT)
        }
    };
    let placement = Placement {
        view_box,
        // The cell's front corner stands at (128, 239); its back corner is one cell diagonal up.
        origin: [128.0, 239.0 - CELL + lift],
        footprint: [CELL, CELL],
        body: [0.0, 0.0, CELL, CELL],
        height,
        slots: vec![Slot {
            x: 0.0,
            y: 0.0,
            width: CELL,
            depth: CELL,
            z: lift,
            height: height - lift,
        }],
    };
    let mut cells = String::new();
    write_plan_cell(&mut cells, icon, 0, id_prefix, 0.0, 0.0)?;
    let plan = plan_document(&placement, title, id_prefix, "", &cells);
    Ok(Placed {
        svg,
        plan,
        placement,
    })
}

/// Draw icons on shelves as [`crate::icon::generate_mixed_stack`] does, with their geometry.
///
/// A single icon is drawn on its own, as by [`place_icon`].
///
/// # Errors
/// Returns an error for an empty list, invalid artwork or invalid options.
pub fn place_stack(icons: &[StackIcon], title: &str, id_prefix: &str) -> Result<Placed, IconError> {
    if let [icon] = icons {
        return place_icon(icon, title, id_prefix);
    }
    let svg = mixed_stack(icons, title, id_prefix)?;
    let groups = icons.len().div_ceil(CAPACITY);
    let top = f64::from(stack_top(icons.len()));
    let width = 786.0 + to_f64(groups.saturating_sub(1).saturating_mul(SHELF_EDGE_X));
    let height =
        (565.0 - top).abs() + to_f64(groups.saturating_sub(1).saturating_mul(SHELF_EDGE_Y));
    let placement = Placement {
        view_box: [-265.0, top, width, height],
        origin: [128.0, 99.0 + SHELF_THICKNESS],
        footprint: [to_f64(groups) * SHELF, SHELF],
        body: [0.0, 0.0, to_f64(groups) * SHELF, SHELF],
        height: stacked_height(icons.len(), SHELF_THICKNESS),
        slots: shelf_slots(icons, SHELF_THICKNESS),
    };
    let (defs, body) = shelf_plan(icons, &placement, id_prefix, ShelfStyle::Stack)?;
    let plan = plan_document(&placement, title, id_prefix, &defs, &body);
    Ok(Placed {
        svg,
        plan,
        placement,
    })
}

/// Draw one host's chassis with its workloads, as [`crate::icon::generate_hosts`] does, with its
/// geometry.
///
/// # Errors
/// Returns an error for invalid workload artwork or options.
pub fn place_host(host: &Host, title: &str, id_prefix: &str) -> Result<Placed, IconError> {
    let svg = hosts_svg(std::slice::from_ref(host), title, id_prefix)?;
    let count = host.icons.len();
    let sections = count.div_ceil(CAPACITY).max(1);
    let top = if count == 0 {
        91.0
    } else {
        f64::from(stack_top(count))
    };
    let placement = Placement {
        view_box: [
            -265.0,
            top,
            to_f64(sections.saturating_mul(SHELF_EDGE_X).saturating_add(401)),
            to_f64(sections.saturating_mul(SHELF_EDGE_Y).saturating_add(434)) - top,
        ],
        origin: [128.0, 99.0 + CHASSIS_HEIGHT],
        footprint: [to_f64(sections) * SHELF, SHELF],
        body: [0.0, 0.0, to_f64(sections) * SHELF, SHELF],
        height: if count == 0 {
            CHASSIS_HEIGHT
        } else {
            stacked_height(count, CHASSIS_HEIGHT)
        },
        slots: shelf_slots(&host.icons, CHASSIS_HEIGHT),
    };
    let (platform_name, accent, badge) = platform(&host.kind);
    let (defs, body) = shelf_plan(
        &host.icons,
        &placement,
        id_prefix,
        ShelfStyle::Chassis {
            accent,
            platform: platform_name,
            badge,
            name: &host.name,
        },
    )?;
    let plan = plan_document(&placement, title, id_prefix, &defs, &body);
    Ok(Placed {
        svg,
        plan,
        placement,
    })
}

fn to_f64(value: usize) -> f64 {
    value.to_f64()
}

/// Height of the fullest (first) section: `base` plus its layers of modules.
fn stacked_height(count: usize, base: f64) -> f64 {
    let layers = count.min(CAPACITY).div_ceil(9).max(1);
    base + to_f64(layers.saturating_sub(1)) * f64::from(LAYER_PITCH) + MODULE_HEIGHT
}

/// Slots in the order [`crate::icon::generate_mixed_stack`] fills them: three by three per layer,
/// three layers per section, sections side by side along `x`.
fn shelf_slots(icons: &[StackIcon], base: f64) -> Vec<Slot> {
    icons
        .iter()
        .enumerate()
        .map(|(i, icon)| {
            let (section, j) = (i / CAPACITY, i % CAPACITY);
            let (col, row, layer) = (j % 3, j / 3 % 3, j / 9);
            Slot {
                x: to_f64(section) * SHELF + INSET + to_f64(col) * PITCH,
                y: INSET + to_f64(row) * PITCH,
                width: CELL,
                depth: CELL,
                z: base + to_f64(layer) * f64::from(LAYER_PITCH),
                height: match icon {
                    StackIcon::Catalog(asset) => asset.height,
                    StackIcon::Compute { .. } | StackIcon::Container { .. } => MODULE_HEIGHT,
                },
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum ShelfStyle<'a> {
    Stack,
    Chassis {
        accent: &'static str,
        platform: &'a str,
        badge: &'static str,
        name: &'a str,
    },
}

/// The surface under the icons, then the topmost icon in each cell, with a count badge where
/// icons are stacked. Returns `(defs, body)`.
fn shelf_plan(
    icons: &[StackIcon],
    placement: &Placement,
    prefix: &str,
    style: ShelfStyle<'_>,
) -> Result<(String, String), IconError> {
    let mut defs = ArtDefs::new(format!("{prefix}plan-"));
    let mut out = String::new();
    let [fx, fy] = placement.footprint;
    match style {
        ShelfStyle::Stack => {
            for x in successors(Some(0.0), |x| Some(x + SHELF)).take_while(|&x| x < fx - 1.0) {
                write!(
                    out,
                    r##"<rect x="{x:.2}" y="0" width="{SHELF:.2}" height="{SHELF:.2}" rx="6" fill="#e9eff2" stroke="#95aab6" stroke-width="3"/>"##
                ).unwrap_or_default();
            }
        }
        ShelfStyle::Chassis {
            accent,
            platform,
            badge,
            name,
        } => {
            write!(
                out,
                r##"<rect x="0" y="0" width="{fx:.2}" height="{fy:.2}" rx="6" fill="#d5dfe4" stroke="#354854" stroke-width="4"/><rect x="0" y="{:.2}" width="{fx:.2}" height="6" fill="{accent}"/>"##,
                fy - 6.0
            ).unwrap_or_default();
            if !name.is_empty() {
                // The front name plate folded down into a band along the front edge, under the
                // cells (only a third row of pods covers it).
                let band = 52.0;
                let size = (fx * 0.9 / to_f64(name.chars().count().max(1))).clamp(10.0, 26.0);
                write!(
                    out,
                    r##"<g transform="translate(0 {:.2})"><rect width="{fx:.2}" height="{band:.2}" fill="#354854"/><rect width="{fx:.2}" height="4" fill="{accent}"/><g transform="translate(26 28) scale(.6)" color="{accent}" stroke="{accent}" fill="none">{badge}</g><text x="50" y="23" font-family="sans-serif" font-size="13" font-weight="bold" fill="{accent}">{}</text><text x="50" y="{:.2}" font-family="sans-serif" font-size="{size:.2}" fill="#f4f7fa">{}</text></g>"##,
                    fy - band,
                    escape_title(platform),
                    23.0 + size,
                    escape_title(name)
                ).unwrap_or_default();
            }
        }
    }
    // Cells are filled bottom layer first, so the last icon in a cell is the visible one.
    for cell in 0..icons.len() {
        let (section, j) = (cell / CAPACITY, cell % CAPACITY);
        if j >= 9 {
            continue;
        }
        let stacked: Vec<usize> = (0_usize..3)
            .map(|layer| {
                section
                    .saturating_mul(CAPACITY)
                    .saturating_add(layer.saturating_mul(9))
                    .saturating_add(j)
            })
            .filter(|&i| i < icons.len())
            .collect();
        let (Some(&top), Some(slot)) = (stacked.last(), placement.slots.get(cell)) else {
            continue;
        };
        let Some(icon) = icons.get(top) else {
            continue;
        };
        write_plan_cell_dedup(&mut out, icon, &mut defs, slot.x, slot.y)?;
        if stacked.len() > 1 {
            write!(
                out,
                r##"<g transform="translate({:.2} {:.2})"><rect width="28" height="20" rx="5" fill="#1e293b" fill-opacity=".85"/><text x="14" y="15" font-family="sans-serif" font-size="14" font-weight="bold" text-anchor="middle" fill="#fff">×{}</text></g>"##,
                slot.x + CELL - 32.0,
                slot.y + 4.0,
                stacked.len()
            ).unwrap_or_default();
        }
    }
    Ok((defs.write_defs(), out))
}

/// One icon seen from above, in a [`CELL`]-sized frame at `(x, y)`.
fn write_plan_cell(
    out: &mut String,
    icon: &StackIcon,
    i: usize,
    prefix: &str,
    x: f64,
    y: f64,
) -> Result<(), IconError> {
    let cell_prefix = format!("{prefix}p{i}-");
    let body = match icon {
        StackIcon::Catalog(asset) => finalize_inline_art(&asset.plan, &cell_prefix),
        StackIcon::Compute { artwork, options } => {
            let id = format!("{prefix}plan-art-{i}");
            let depth = options.recess_depth;
            if depth > 16 {
                return Err(IconError::depth());
            }
            let art_w = 62_u8.saturating_sub(depth.saturating_mul(2)).to_string();
            let art_h = 60_u8.saturating_sub(depth.saturating_mul(2)).to_string();
            let art = inline_svg_element(
                artwork,
                &InlineSvgOpts {
                    id: Some(&id),
                    xy: None,
                    width: &art_w,
                    height: &art_h,
                    aspect: Some("xMidYMid meet"),
                    scope: &id,
                    mark_art: false,
                },
            )?;
            // The module's top face, laid flat: 80 face units span one cell.
            format!(
                "<defs>{art}</defs>{panel}",
                panel = panel(
                    "1.625 0 0 1.625 0 0",
                    &shade(options.panel_color, 100),
                    "#929ea8",
                    "#717e89",
                    depth,
                    Some(&id),
                )
            )
        }
        StackIcon::Container {
            shape,
            color,
            artwork,
        } => crate::icon::container::plan(*shape, *color, artwork.as_deref(), &cell_prefix)?,
    };
    write!(out, r#"<g transform="translate({x:.2} {y:.2})">{body}</g>"#).unwrap_or_default();
    Ok(())
}

fn write_plan_cell_dedup(
    out: &mut String,
    icon: &StackIcon,
    defs: &mut ArtDefs,
    x: f64,
    y: f64,
) -> Result<(), IconError> {
    let body = match icon {
        StackIcon::Catalog(asset) => defs.intern_inline_images(&asset.plan),
        StackIcon::Compute { artwork, options } => {
            let depth = options.recess_depth;
            if depth > 16 {
                return Err(IconError::depth());
            }
            let w = 62_u8.saturating_sub(depth.saturating_mul(2)).to_string();
            let h = 60_u8.saturating_sub(depth.saturating_mul(2)).to_string();
            let id = defs.intern_svg(artwork, &w, &h, Some("xMidYMid meet"))?;
            panel(
                "1.625 0 0 1.625 0 0",
                &shade(options.panel_color, 100),
                "#929ea8",
                "#717e89",
                depth,
                Some(&id),
            )
        }
        StackIcon::Container {
            shape,
            color,
            artwork,
        } => crate::icon::container::plan_dedup(*shape, *color, artwork.as_deref(), defs)?,
    };
    write!(out, r#"<g transform="translate({x:.2} {y:.2})">{body}</g>"#).unwrap_or_default();
    Ok(())
}

fn plan_document(
    placement: &Placement,
    title: &str,
    prefix: &str,
    defs: &str,
    body: &str,
) -> String {
    let [fx, fy] = placement.footprint;
    let title = escape_title(title);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{fx:.2}" height="{fy:.2}" viewBox="0 0 {fx:.2} {fy:.2}" role="img" aria-labelledby="{prefix}plan-title">
<title id="{prefix}plan-title">{title}</title>
{defs}{body}
</svg>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::{Catalog, IconOptions, generate_hosts, generate_mixed_stack};
    use roxmltree::Document;

    const MARK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"/>"#;

    fn module() -> StackIcon {
        StackIcon::Compute {
            artwork: MARK.to_owned(),
            options: IconOptions::default(),
        }
    }

    /// The artwork is drawn on a 128 × 74 grid, a hair off true isometric, so screen
    /// positions agree to within a couple of units over a whole shelf.
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 2.0
    }

    /// Screen position of a floor point relative to the back corner, at height `z`.
    fn project(p: &Placement, x: f64, y: f64, z: f64) -> (f64, f64) {
        let [ox, oy] = p.origin;
        (ox + (x - y) * COS, oy + f64::midpoint(x, y) - z)
    }

    #[test]
    fn stacks_match_the_shelf_artwork() {
        let icons: Vec<_> = (0..12).map(|_| module()).collect();
        let placed = place_stack(&icons, "Stack", "").unwrap();
        assert_eq!(placed.svg, generate_mixed_stack(&icons, "Stack").unwrap());
        let p = &placed.placement;
        // The shelf's corners in shelf.svg, 12 units above the ground.
        let [fx, fy] = p.footprint;
        for ((x, y), (sx, sy)) in [
            ((0.0, 0.0), (128.0, 99.0)),
            ((fx, 0.0), (513.0, 322.0)),
            ((fx, fy), (128.0, 545.0)),
            ((0.0, fy), (-257.0, 322.0)),
        ] {
            let (px, py) = project(p, x, y, SHELF_THICKNESS);
            assert!(close(px, sx) && close(py, sy), "({x}, {y}) → ({px}, {py})");
        }
        // The first module's floor matches the module artwork: back corner (128, 109).
        let first = p.slots.first().copied().unwrap_or(Slot {
            x: f64::NAN,
            y: f64::NAN,
            width: 0.0,
            depth: 0.0,
            z: 0.0,
            height: 0.0,
        });
        let (bx, by) = project(p, first.x, first.y, first.z);
        assert!(close(bx, 128.0) && close(by, 109.0), "({bx}, {by})");
        // Icon 10 sits directly above icon 1.
        assert_eq!(p.slots.get(9).map(|s| (s.x, s.y)), Some((first.x, first.y)));
        assert!(close(
            p.slots.get(9).map_or(0.0, |s| s.z),
            first.z + f64::from(LAYER_PITCH)
        ));
        assert!(close(p.height, 12.0 + 188.0 + 130.0));
    }

    #[test]
    fn sections_extend_along_x() {
        let icons: Vec<_> = (0..28).map(|_| module()).collect();
        let p = place_stack(&icons, "Stack", "").unwrap().placement;
        assert!(close(p.footprint[0], 2.0 * SHELF));
        let last = p.slots.last().map_or(0.0, |s| s.x);
        assert!(close(last, SHELF + INSET));
        // The anchor is the footprint's center.
        let (cx, cy) = project(&p, p.footprint[0] / 2.0, p.footprint[1] / 2.0, 0.0);
        let [ax, ay] = p.anchor();
        assert!(close(ax, cx) && close(ay, cy));
        assert!(close(p.footprint_width(), (2.0 * 385.0) + 385.0));
    }

    #[test]
    fn hosts_match_the_chassis_artwork() {
        let host = Host {
            kind: "kubernetes".into(),
            name: "node-a".into(),
            icons: (0..4).map(|_| module()).collect(),
        };
        let placed = place_host(&host, "Host", "").unwrap();
        let reference = generate_hosts(std::slice::from_ref(&host), "Host").unwrap();
        assert_eq!(placed.svg, reference);
        let view_box = Document::parse(&reference)
            .unwrap()
            .root_element()
            .attribute("viewBox")
            .map(str::to_owned);
        let [left, top, width, height] = placed.placement.view_box;
        assert_eq!(view_box, Some(format!("{left} {top} {width} {height}")));
        // The chassis top's front corner, 104 units above the ground.
        let geometry = &placed.placement;
        let [fx, fy] = geometry.footprint;
        let (px, py) = project(geometry, fx, fy, CHASSIS_HEIGHT);
        assert!(close(px, 128.0) && close(py, 545.0), "({px}, {py})");
        assert_eq!(geometry.slots.len(), 4);
        assert!(geometry.slots.iter().all(|s| close(s.z, CHASSIS_HEIGHT)));
    }

    #[test]
    fn stack_view_boxes_match_the_documents() {
        for count in [2, 9, 10, 27, 30, 60] {
            let icons: Vec<_> = (0..count).map(|_| module()).collect();
            let placed = place_stack(&icons, "Stack", "").unwrap();
            let doc = Document::parse(&placed.svg).unwrap();
            let [x, y, w, h] = placed.placement.view_box;
            assert_eq!(
                doc.root_element().attribute("viewBox"),
                Some(format!("{x} {y} {w} {h}").as_str()),
                "{count}"
            );
        }
    }

    #[test]
    fn prefixes_keep_ids_unique() {
        let icons = vec![module(), module()];
        let a = place_stack(&icons, "A", "a-").unwrap();
        let b = place_stack(&icons, "B", "b-").unwrap();
        let ids = |s: &str| -> Result<Vec<String>, IconError> {
            Ok(Document::parse(s)
                .unwrap()
                .descendants()
                .filter_map(|n| n.attribute("id").map(str::to_owned))
                .collect())
        };
        let mut all = Vec::new();
        for doc in [&a.svg, &a.plan, &b.svg, &b.plan] {
            all.extend(ids(doc).unwrap());
        }
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
        assert!(
            all.iter()
                .all(|id| id.starts_with("a-") || id.starts_with("b-"))
        );
    }

    #[test]
    fn plans_cover_the_footprint_and_show_the_top_icon() {
        let mut icons: Vec<_> = (0..10).map(|_| module()).collect();
        icons.push(StackIcon::Catalog(
            Catalog::load("server/server-cube").unwrap(),
        ));
        let placed = place_stack(&icons, "Stack", "").unwrap();
        let doc = Document::parse(&placed.plan).unwrap();
        let [fx, fy] = placed.placement.footprint;
        assert_eq!(
            doc.root_element().attribute("viewBox"),
            Some(format!("0 0 {fx:.2} {fy:.2}").as_str())
        );
        // Nine cells are visible; two of them hold two icons each.
        let badges: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("text"))
            .filter_map(|n| n.text())
            .collect();
        assert_eq!(badges, ["×2", "×2"]);
        let single = place_icon(&module(), "One", "").unwrap();
        assert!(Document::parse(&single.plan).is_ok());
        assert!(close(
            single.placement.anchor()[1],
            239.0 + FEET - CELL / 2.0
        ));
    }

    #[test]
    fn back_padding_grows_the_footprint_behind_the_drawing() {
        let placed = place_stack(&[module(), module()], "S", "").unwrap();
        let padded = placed.clone().pad_back(40.0);
        let (a, b) = (&placed.placement, &padded.placement);
        assert_eq!(padded.svg, placed.svg);
        assert_eq!(b.footprint, [a.footprint[0] + 40.0, a.footprint[1] + 40.0]);
        // The front corner, where the drawing stands, stays put on screen.
        let front = |p: &Placement| {
            let [x, y] = p.origin;
            let [fx, fy] = p.footprint;
            [x + (fx - fy) * 0.5 * COS, y + f64::midpoint(fx, fy)]
        };
        assert!((front(a)[0] - front(b)[0]).abs() < 1e-9);
        assert!((front(a)[1] - front(b)[1]).abs() < 1e-9);
        assert_eq!(
            b.slots.first().map(|s| s.x),
            a.slots.first().map(|s| s.x + 40.0)
        );
        assert_eq!(b.body, [40.0, 40.0, a.footprint[0], a.footprint[1]]);
        let [fx, fy] = b.footprint;
        let doc = Document::parse(&padded.plan)
            .map_err(IconError::from)
            .unwrap();
        assert_eq!(
            doc.root_element().attribute("viewBox"),
            Some(format!("0 0 {fx:.2} {fy:.2}").as_str())
        );
        assert!(
            padded
                .plan
                .contains(r#"<g transform="translate(40.00 40.00)">"#)
        );
        assert_eq!(placed.clone().pad_back(0.0), placed);
    }

    #[test]
    fn plan_deduplicates_identical_artwork() {
        let icons: Vec<_> = (0..9).map(|_| module()).collect();
        let placed = place_stack(&icons, "Stack", "p-").unwrap();
        let svg_doc = Document::parse(&placed.svg).unwrap();
        assert_eq!(
            svg_doc
                .descendants()
                .filter(
                    |n| n.parent().is_some_and(|p| p.has_tag_name("defs")) && n.has_tag_name("svg")
                )
                .count(),
            1
        );
        assert!(placed.svg.contains(r#"<svg id="p-art-0""#));
        let plan_doc = Document::parse(&placed.plan).unwrap();
        assert_eq!(
            plan_doc
                .descendants()
                .filter(
                    |n| n.parent().is_some_and(|p| p.has_tag_name("defs")) && n.has_tag_name("svg")
                )
                .count(),
            1
        );
        assert_eq!(
            plan_doc
                .descendants()
                .filter(|n| n.has_tag_name("use"))
                .count(),
            9
        );
        assert!(placed.plan.contains(r#"<svg id="p-plan-art-0""#));
    }
}
