//! Isometric (30°) SVG emitter for [`LayoutResult`].
//!
//! The 2D layout is treated as a floor plan. A floor point `(x, y)` lifted to height `z` lands on
//! screen at
//!
//! ```text
//! sx = (x − y)·cos 30°        sy = (x + y)·sin 30° − z
//! ```
//!
//! Because the projection is affine, every orthogonal edge run maps onto one of the two isometric
//! axes, and crossings, bends and spacing are preserved. The drawing is emitted in two passes:
//!
//! 1. **Floor** — container zones, block shadows, edges (with line hops and direction badges) and
//!    all labels, emitted in layout coordinates inside one `<g transform="matrix(…)">`.
//! 2. **Blocks** — every leaf node as an extruded prism (or an isometric icon from an icon pack),
//!    painted back to front.
//!
//! A vertical prism only ever covers floor *behind* it on screen, so painting the whole floor
//! first and the blocks afterwards gives correct occlusion without a depth buffer, as long as node
//! footprints do not overlap (which the layout engine guarantees).
//!
//! [`render_plan_svg`] draws the same layout from directly above. It emits the identical floor
//! pass without the projection, and each block as its footprint tile, so switching between the two
//! views never moves anything.

use crate::num::Cast as _;
use crate::num::Portable;
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_4, SQRT_2};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::diff;
use super::motion::{self, Clock, Flow, Light, Motion, NodeMotion};
use super::{SvgRenderOptions, escape_xml, polygon_points, polyline_path_d};
use crate::hops::Hop;
use crate::ir::{Change, EdgeMarker, NodeShape, Point, Rect};
use crate::layout::sizing::clean_display_text;
use crate::layout::{EdgeLayout, LayoutResult, NodeLayout};

/// `cos 30°`.
const COS: f64 = 0.866_025_403_784_438_6;
/// `sin 30°`.
const SIN: f64 = 0.5;
/// Margin around the projected drawing, in px.
const MARGIN: f64 = 24.0;
/// Height of a container's title band on the floor, in px.
const BAND: f64 = 20.0;
/// Facets used to approximate round footprints.
const ROUND_FACETS: u32 = 32;

/// How a level's plate is dressed: a machine chassis with a platform badge and the level's name
/// on its front, instead of a plain slab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct PlateSkin {
    /// Top face color.
    pub top: String,
    /// Front face (along the floor's x axis) color; it carries the name plate.
    pub front: String,
    /// Side face (along the floor's y axis) color; it carries the vents.
    pub side: String,
    /// Vent color.
    pub vent: String,
    /// Accent color of the stripe, badge, platform name and status light.
    pub accent: String,
    /// Platform name written above the level's name (e.g. `Kubernetes`).
    pub platform: String,
    /// Badge markup, centered on the origin and about 36 units across, drawn with the accent
    /// as `stroke` and `color`.
    pub badge: String,
}

/// An isometric icon and where its footprint sits inside its own `viewBox`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct IsoIcon {
    /// Image reference: a URL, a path, or a `data:` URI. Ignored when `inline` is set.
    pub href: String,
    /// The icon's `viewBox` as `[x, y, width, height]`.
    pub view_box: [f64; 4],
    /// Screen position of the footprint center on the floor, in `viewBox` units.
    pub anchor: [f64; 2],
    /// Horizontal distance between the footprint's left and right floor corners, in `viewBox`
    /// units.
    pub footprint_width: f64,
    /// Footprint extent along the floor's `x` and `y` axes, in floor units of the `viewBox` (one
    /// unit projects to `cos 30°` horizontal `viewBox` units). When set, the footprint is fitted
    /// inside the node's rectangular footprint; otherwise it fills a centered square.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint: Option<[f64; 2]>,
    /// A standalone SVG document embedded in the output instead of linking `href`. Its IDs must
    /// not collide with other icons' IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<String>,
    /// A standalone SVG document drawn in the top-down view. Its `viewBox` must be the footprint:
    /// `0 0 footprint[0] footprint[1]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Parts of the icon that stand for nodes of their own, such as the pods on a host's shelves.
    /// Each gets a `data-node-id` hover target of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<IconMember>,
    /// The part of the footprint the drawing stands on, as `[x, y, width, depth]` in floor
    /// units from the footprint's back corner, when it is smaller than the footprint (for
    /// example when empty floor is reserved behind a tall drawing). Edges are drawn on to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<[f64; 4]>,
    /// The drawing shows the node's name (a host chassis's name plate), so no floor label is
    /// drawn for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
}

/// A part of an icon that stands for a node of its own, as a box in the icon's floor units:
/// offsets from the footprint's back corner along `x` and `y`, and heights above the floor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct IconMember {
    /// Node ID the part stands for.
    pub id: String,
    /// Display label, shown as a tooltip.
    pub label: String,
    /// Offset of the back corner along `x`.
    pub x: f64,
    /// Offset of the back corner along `y`.
    pub y: f64,
    /// Extent along `x`.
    pub width: f64,
    /// Extent along `y`.
    pub depth: f64,
    /// Height of the box's bottom above the floor.
    pub z: f64,
    /// Height of the box.
    pub height: f64,
}

impl IsoIcon {
    /// Footprint extent along `x` and `y` in floor units.
    fn floor_extent(&self) -> Option<[f64; 2]> {
        self.footprint
            .or_else(|| {
                let side = self.footprint_width / (2.0 * COS);
                Some([side, side])
            })
            .filter(|[fx, fy]| *fx > f64::EPSILON && *fy > f64::EPSILON)
    }
}

/// Options for [`render_isometric_svg`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct IsoRenderOptions {
    /// Background, font, edge corner radius and line-hop settings shared with the flat renderer.
    pub base: SvgRenderOptions,
    /// Block height as a fraction of the footprint's shorter side (`style.elevation` overrides).
    pub block_height_ratio: f64,
    /// Paint soft shadows on the floor next to plain blocks.
    pub shadows: bool,
    /// Icons by the key used in D2 `icon:`. Nodes whose icon is missing here render as blocks.
    pub icons: BTreeMap<String, IsoIcon>,
    /// Plate skins by the `icon:` key of level containers (containers with `style.elevation`).
    pub plates: BTreeMap<String, PlateSkin>,
}

impl Default for IsoRenderOptions {
    fn default() -> Self {
        Self {
            base: SvgRenderOptions::default(),
            block_height_ratio: 0.6,
            shadows: true,
            icons: BTreeMap::new(),
            plates: BTreeMap::new(),
        }
    }
}

/// Project a floor point lifted to height `z` onto the screen.
#[must_use]
pub fn project(p: Point, z: f64) -> Point {
    Point::new((p.x - p.y) * COS, (p.x + p.y) * SIN - z)
}

/// How the floor plan is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// 30° isometric: blocks stand up from the projected floor.
    Isometric,
    /// Straight down: the floor in layout coordinates, blocks as their footprints.
    Plan,
}

/// Render a [`LayoutResult`] as an isometric SVG.
#[must_use]
pub fn render_isometric_svg(layout: &LayoutResult, options: &IsoRenderOptions) -> String {
    render_view(layout, options, View::Isometric)
}

/// Render a [`LayoutResult`] from directly above: the isometric view's floor without the
/// projection, with every block drawn as its footprint (or its icon's `plan` drawing).
///
/// Floor content (zones, edges, hops, badges and labels) is emitted with exactly the same
/// coordinates as in [`render_isometric_svg`], so the two views of one layout always agree.
#[must_use]
pub fn render_plan_svg(layout: &LayoutResult, options: &IsoRenderOptions) -> String {
    render_view(layout, options, View::Plan)
}

/// The view box, widened and lengthened for the change legend, and where the legend goes.
fn view_box_with_legend(
    bounds: &Bounds,
    layout: &LayoutResult,
) -> (f64, f64, f64, f64, Option<Point>) {
    let (x, y, mut w, mut h) = bounds.view_box();
    let legend = diff::has_legend(layout).then(|| Point::new(x, y + h));
    if legend.is_some() {
        w = w.max(diff::LEGEND_WIDTH);
        h += diff::LEGEND_HEIGHT;
    }
    (x, y, w, h, legend)
}

/// Render a single SVG containing both the isometric and top-down plan views of the same floor.
///
/// When `options.base.clock` is `None`, the document includes CSS keyframes and transitions that
/// smoothly tween the floor matrix and cross-fade blocks into plan footprint tiles (respecting
/// `options.base.animations` and `prefers-reduced-motion`, and toggling immediately when `data-view`
/// is set to `"isometric"` or `"plan"`). When a [`Clock`] is provided, the exact frame at that
/// moment is written using plain SVG `transform` and `opacity` attributes without `<style>` tags.
#[must_use]
pub fn render_view_switch_svg(layout: &LayoutResult, options: &IsoRenderOptions) -> String {
    let layout = diff::paint(layout);
    let layout = layout.as_ref();
    let (mut edges, _) = super::attachments::resolve(layout);
    edges.retain(|e| e.style.change != Some(Change::Absent));
    reach_bodies(&mut edges, layout, options);
    let pill_rects = place_iso_edge_labels(&mut edges, layout, options);
    let blocks = block_order(layout);
    let mut iso_bounds = Bounds::default();
    add_floor_bounds(&mut iso_bounds, layout, View::Isometric);
    add_pill_bounds(&mut iso_bounds, &pill_rects, View::Isometric);

    let mut motion = Motion::new(options.base.animations, options.base.clock);
    let iso_motions = collect_motions(&blocks, options, View::Isometric, &mut motion);
    let plan_motions = collect_motions(&blocks, options, View::Plan, &mut motion);
    let mut iso_symbols = Symbols::collect(
        &blocks,
        options,
        View::Isometric,
        &iso_motions,
        "gl-iso-icon-",
    );
    let mut plan_symbols =
        Symbols::collect(&blocks, options, View::Plan, &plan_motions, "gl-plan-icon-");
    iso_symbols.collect_zones(layout, options, View::Isometric, "gl-iso-icon-");
    plan_symbols.collect_zones(layout, options, View::Plan, "gl-plan-icon-");

    let (iso_block_svg, plan_block_svg) = emit_switch_blocks(
        layout,
        &blocks,
        options,
        (&iso_symbols, &plan_symbols),
        (&iso_motions, &plan_motions),
        &mut iso_bounds,
    );

    let center = layout.canvas.center();
    let p_center = project(center, 0.0);
    let delta = Point::new(center.x - p_center.x, center.y - p_center.y);
    let floor_canvas = expand_rect_with_rects(layout.canvas, &pill_rects);
    let bounds = combined_switch_bounds(floor_canvas, &iso_bounds, center, delta);
    let (frame, floor_attr, blocks_attr, iso_attr, plan_attr) =
        switch_layer_attrs(options.base.clock);
    let (floor_m, blocks_m) = switch_matrices(center, frame.progress);

    let mut floor = String::new();
    emit_floor(
        &mut floor,
        layout,
        &edges,
        &blocks,
        options,
        FloorMode::Switch {
            iso_attr: &iso_attr,
            plan_attr: &plan_attr,
        },
        (&mut motion, &iso_motions, Some(&plan_motions)),
    );
    let mut label_svg = String::new();
    emit_labels(&mut label_svg, layout, &edges, options);

    let (x, y, w, h, legend) = view_box_with_legend(&bounds, layout);
    let xlink = if iso_symbols.is_empty() && plan_symbols.is_empty() {
        ""
    } else {
        XLINK
    };
    let root_state = match options.base.clock {
        Some(_) => format!(r#" data-view-progress="{:.3}""#, frame.progress),
        None if options.base.animations => r#" data-view="auto""#.to_owned(),
        None => r#" data-view="isometric""#.to_owned(),
    };
    let mut out = String::with_capacity(
        floor
            .len()
            .saturating_add(iso_block_svg.len())
            .saturating_add(plan_block_svg.len())
            .saturating_add(label_svg.len())
            .saturating_add(2048),
    );
    writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg"{xlink} data-layout-engine="graphfu-engine" data-projection="switch"{root_state} viewBox="{x:.2} {y:.2} {w:.2} {h:.2}" width="{w:.2}" height="{h:.2}" font-family="{}">"#,
        escape_xml(&options.base.font_family)
    ).unwrap_or_default();
    out.push_str(
        "  <defs>\n    <filter id=\"gl-iso-blur\" x=\"-20%\" y=\"-20%\" width=\"140%\" height=\"140%\"><feGaussianBlur stdDeviation=\"3\" /></filter>\n",
    );
    iso_symbols.write_defs(&mut out);
    plan_symbols.write_defs(&mut out);
    out.push_str("  </defs>\n");
    out.push_str(&motion.style_element());
    if options.base.clock.is_none() {
        out.push_str(&switch_style(center, options.base.animations));
    }
    writeln!(
        out,
        r#"  <rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{}" />"#,
        escape_xml(&options.base.background)
    )
    .unwrap_or_default();
    writeln!(
        out,
        r#"  <g data-iso-layer="floor"{floor_attr} transform="matrix({})">"#,
        format_matrix_space(floor_m)
    )
    .unwrap_or_default();
    out.push_str(&floor);
    writeln!(out, r#"    <g data-iso-layer="plan-blocks"{plan_attr}>"#).unwrap_or_default();
    out.push_str(&plan_block_svg);
    out.push_str("    </g>\n  </g>\n");
    writeln!(
        out,
        r#"  <g data-iso-layer="blocks"{blocks_attr} transform="matrix({})">"#,
        format_matrix_space(blocks_m)
    )
    .unwrap_or_default();
    writeln!(
        out,
        r#"    <g{iso_attr}><g transform="translate({:.2} {:.2})">"#,
        delta.x, delta.y
    )
    .unwrap_or_default();
    out.push_str(&iso_block_svg);
    out.push_str("    </g></g>\n  </g>\n");
    if !label_svg.is_empty() {
        writeln!(
            out,
            r#"  <g data-iso-layer="labels"{floor_attr} transform="matrix({})">"#,
            format_matrix_space(floor_m)
        )
        .unwrap_or_default();
        out.push_str(&label_svg);
        out.push_str("  </g>\n");
    }
    if let Some(at) = legend {
        diff::emit_legend(&mut out, layout, at);
    }
    out.push_str("</svg>\n");
    out
}

fn emit_switch_blocks(
    layout: &LayoutResult,
    blocks: &[&NodeLayout],
    options: &IsoRenderOptions,
    (iso_symbols, plan_symbols): (&Symbols, &Symbols),
    (iso_motions, plan_motions): (&BTreeMap<&str, NodeMotion>, &BTreeMap<&str, NodeMotion>),
    iso_bounds: &mut Bounds,
) -> (String, String) {
    let mut iso_block_svg = String::new();
    let mut plan_block_svg = String::new();
    let still = NodeMotion::default();
    for node in blocks {
        emit_block(
            &mut iso_block_svg,
            node,
            options,
            iso_symbols,
            iso_motions.get(node.id.as_str()).unwrap_or(&still),
            iso_bounds,
        );
        emit_tile(
            &mut plan_block_svg,
            node,
            options,
            plan_symbols,
            plan_motions.get(node.id.as_str()).unwrap_or(&still),
        );
    }
    for zone in layout.nodes.iter().filter(|n| n.is_container) {
        emit_zone_badge(
            &mut iso_block_svg,
            zone,
            options,
            View::Isometric,
            Some(iso_symbols),
            iso_bounds,
        );
        emit_zone_badge(
            &mut plan_block_svg,
            zone,
            options,
            View::Plan,
            Some(plan_symbols),
            &mut Bounds::default(),
        );
        emit_zone_change(&mut iso_block_svg, zone, View::Isometric);
        emit_zone_change(&mut plan_block_svg, zone, View::Plan);
    }
    (iso_block_svg, plan_block_svg)
}

fn add_floor_bounds(bounds: &mut Bounds, layout: &LayoutResult, view: View) {
    let canvas = layout.canvas;
    for corner in [
        Point::new(canvas.x, canvas.y),
        Point::new(canvas.right(), canvas.y),
        Point::new(canvas.x, canvas.bottom()),
        Point::new(canvas.right(), canvas.bottom()),
    ] {
        bounds.add(match view {
            View::Isometric => project(corner, 0.0),
            View::Plan => corner,
        });
    }
    if view == View::Isometric {
        // Plate sides hang below their level's front edges.
        for zone in layout.nodes.iter().filter(|n| n.is_container) {
            if let Some(h) = zone.style.elevation.filter(|h| *h > 0.0) {
                let b = zone.bbox;
                for corner in [Point::new(b.x, b.bottom()), Point::new(b.right(), b.y)] {
                    bounds.add(project(corner, -h));
                }
                bounds.add(project(Point::new(b.right(), b.bottom()), -h));
            }
        }
    }
}

fn expand_rect_with_rects(base: Rect, extras: &[Rect]) -> Rect {
    let mut x0 = base.x;
    let mut y0 = base.y;
    let mut x1 = base.right();
    let mut y1 = base.bottom();
    for r in extras {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.right());
        y1 = y1.max(r.bottom());
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn add_pill_bounds(bounds: &mut Bounds, pills: &[Rect], view: View) {
    for r in pills {
        for corner in [
            Point::new(r.x, r.y),
            Point::new(r.right(), r.y),
            Point::new(r.x, r.bottom()),
            Point::new(r.right(), r.bottom()),
        ] {
            bounds.add(match view {
                View::Isometric => project(corner, 0.0),
                View::Plan => corner,
            });
        }
    }
}

fn collect_motions<'a>(
    blocks: &[&'a NodeLayout],
    options: &IsoRenderOptions,
    view: View,
    motion: &mut Motion,
) -> BTreeMap<&'a str, NodeMotion> {
    blocks
        .iter()
        .map(|node| {
            let lit = view == View::Isometric
                && node_icon(node, options)
                    .and_then(|(_, icon)| icon.inline.as_deref())
                    .is_some_and(motion::has_leds);
            (node.id.as_str(), motion.node(&node.id, &node.style, lit))
        })
        .collect()
}

fn render_view(layout: &LayoutResult, options: &IsoRenderOptions, view: View) -> String {
    let layout = diff::paint(layout);
    let layout = layout.as_ref();
    let (mut edges, _) = super::attachments::resolve(layout);
    edges.retain(|e| e.style.change != Some(Change::Absent));
    reach_bodies(&mut edges, layout, options);
    let pill_rects =
        place_iso_edge_labels_for(&mut edges, layout, options, view == View::Isometric);
    let blocks = block_order(layout);

    let mut bounds = Bounds::default();
    add_floor_bounds(&mut bounds, layout, view);
    add_pill_bounds(&mut bounds, &pill_rects, view);

    let mut motion = Motion::new(options.base.animations, options.base.clock);
    let motions = collect_motions(&blocks, options, view, &mut motion);
    let mut symbols = Symbols::collect(&blocks, options, view, &motions, "gl-iso-icon-");
    symbols.collect_zones(layout, options, view, "gl-iso-icon-");
    let still = NodeMotion::default();
    let mut block_svg = String::new();
    for node in &blocks {
        let node_motion = motions.get(node.id.as_str()).unwrap_or(&still);
        match view {
            View::Isometric => emit_block(
                &mut block_svg,
                node,
                options,
                &symbols,
                node_motion,
                &mut bounds,
            ),
            View::Plan => emit_tile(&mut block_svg, node, options, &symbols, node_motion),
        }
    }

    for zone in layout.nodes.iter().filter(|n| n.is_container) {
        emit_zone_badge(
            &mut block_svg,
            zone,
            options,
            view,
            Some(&symbols),
            &mut bounds,
        );
        emit_zone_change(&mut block_svg, zone, view);
    }

    let mut floor = String::new();
    let mode = match view {
        View::Isometric => FloorMode::Isometric,
        View::Plan => FloorMode::Plan,
    };
    emit_floor(
        &mut floor,
        layout,
        &edges,
        &blocks,
        options,
        mode,
        (&mut motion, &motions, None),
    );
    let mut label_svg = String::new();
    emit_labels(&mut label_svg, layout, &edges, options);

    let (x, y, mut w, mut h) = bounds.view_box();
    let legend = diff::has_legend(layout).then(|| Point::new(x, y + h));
    if legend.is_some() {
        w = w.max(diff::LEGEND_WIDTH);
        h += diff::LEGEND_HEIGHT;
    }
    let mut out = String::with_capacity(
        floor
            .len()
            .saturating_add(block_svg.len())
            .saturating_add(label_svg.len())
            .saturating_add(1024),
    );
    let (projection, xlink) = match (view, symbols.is_empty()) {
        (View::Isometric, true) => ("isometric", ""),
        (View::Isometric, false) => ("isometric", XLINK),
        (View::Plan, true) => ("plan", ""),
        (View::Plan, false) => ("plan", XLINK),
    };
    writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg"{xlink} data-layout-engine="graphfu-engine" data-projection="{projection}" viewBox="{x:.2} {y:.2} {w:.2} {h:.2}" width="{w:.2}" height="{h:.2}" font-family="{}">"#,
        escape_xml(&options.base.font_family)
    ).unwrap_or_default();
    out.push_str(
        "  <defs>\n    <filter id=\"gl-iso-blur\" x=\"-20%\" y=\"-20%\" width=\"140%\" height=\"140%\"><feGaussianBlur stdDeviation=\"3\" /></filter>\n",
    );
    symbols.write_defs(&mut out);
    out.push_str("  </defs>\n");
    out.push_str(&motion.style_element());
    writeln!(
        out,
        r#"  <rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{}" />"#,
        escape_xml(&options.base.background)
    )
    .unwrap_or_default();
    match view {
        View::Isometric => {
            writeln!(
                out,
                r#"  <g data-iso-layer="floor" transform="matrix({COS:.6} {SIN:.6} {:.6} {SIN:.6} 0 0)">"#,
                -COS
            ).unwrap_or_default();
        }
        View::Plan => out.push_str("  <g data-iso-layer=\"floor\">\n"),
    }
    out.push_str(&floor);
    out.push_str("  </g>\n  <g data-iso-layer=\"blocks\">\n");
    out.push_str(&block_svg);
    out.push_str("  </g>\n");
    if !label_svg.is_empty() {
        match view {
            View::Isometric => {
                writeln!(
                    out,
                    r#"  <g data-iso-layer="labels" transform="matrix({COS:.6} {SIN:.6} {:.6} {SIN:.6} 0 0)">"#,
                    -COS
                )
                .unwrap_or_default();
            }
            View::Plan => out.push_str("  <g data-iso-layer=\"labels\">\n"),
        }
        out.push_str(&label_svg);
        out.push_str("  </g>\n");
    }
    if let Some(at) = legend {
        diff::emit_legend(&mut out, layout, at);
    }
    out.push_str("</svg>\n");
    out
}

#[derive(Debug, Default)]
struct Bounds {
    min: Option<(Point, Point)>,
}

impl Bounds {
    const fn add(&mut self, p: Point) {
        self.min = Some(match self.min {
            None => (p, p),
            Some((lo, hi)) => (
                Point::new(lo.x.min(p.x), lo.y.min(p.y)),
                Point::new(hi.x.max(p.x), hi.y.max(p.y)),
            ),
        });
    }

    fn view_box(&self) -> (f64, f64, f64, f64) {
        let (lo, hi) = self.min.unwrap_or_default();
        (
            lo.x - MARGIN,
            lo.y - MARGIN,
            hi.x - lo.x + 2.0 * MARGIN,
            hi.y - lo.y + 2.0 * MARGIN,
        )
    }
}

/// Leaf nodes that stand up from the floor.
fn is_block(node: &NodeLayout) -> bool {
    !node.is_container && node.shape != NodeShape::Text
}

fn block_height(node: &NodeLayout, options: &IsoRenderOptions) -> f64 {
    node.style
        .elevation
        .unwrap_or_else(|| node.bbox.width.min(node.bbox.height) * options.block_height_ratio)
        .max(0.0)
}

/// Screen-space horizontal extent of a footprint: `[min(x − y), max(x − y)]·cos 30°`.
fn screen_span(b: Rect) -> (f64, f64) {
    ((b.x - b.bottom()) * COS, (b.right() - b.y) * COS)
}

/// Blocks in painter's order (back to front).
///
/// Two disjoint floor rectangles are separated along x or y; the one with the smaller coordinate
/// on that axis is further from the viewer. Only pairs whose screen extents overlap constrain the
/// order, which keeps the relation acyclic for non-overlapping footprints.
fn block_order(layout: &LayoutResult) -> Vec<&NodeLayout> {
    let mut nodes: Vec<&NodeLayout> = layout.nodes.iter().filter(|n| is_block(n)).collect();
    nodes.sort_by(|a, b| {
        let ka = a.bbox.right() + a.bbox.bottom();
        let kb = b.bbox.right() + b.bbox.bottom();
        ka.total_cmp(&kb).then_with(|| a.id.cmp(&b.id))
    });
    let n = nodes.len();
    let mut preds = vec![0_usize; n];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, a) in nodes.iter().enumerate() {
        for (j, b) in nodes.iter().enumerate().skip(i.saturating_add(1)) {
            let (a0, a1) = screen_span(a.bbox);
            let (b0, b1) = screen_span(b.bbox);
            if a1 <= b0 + 0.01 || b1 <= a0 + 0.01 {
                continue;
            }
            let eps = 0.01;
            let a_behind = a.bbox.right() <= b.bbox.x + eps || a.bbox.bottom() <= b.bbox.y + eps;
            let b_behind = b.bbox.right() <= a.bbox.x + eps || b.bbox.bottom() <= a.bbox.y + eps;
            let (from, to) = match (a_behind, b_behind) {
                (true, false) => (i, j),
                (false, true) => (j, i),
                _ => continue,
            };
            if let (Some(list), Some(count)) = (succs.get_mut(from), preds.get_mut(to)) {
                list.push(to);
                *count = count.saturating_add(1);
            }
        }
    }
    // Kahn's algorithm, always taking the earliest ready node in the depth-sorted list.
    let mut placed = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        let next = (0..n)
            .find(|&i| !placed.get(i).copied().unwrap_or(true) && preds.get(i) == Some(&0))
            // A cycle only arises from overlapping footprints; fall back to depth order.
            .or_else(|| (0..n).find(|&i| !placed.get(i).copied().unwrap_or(true)));
        let Some(i) = next else { break };
        if let Some(p) = placed.get_mut(i) {
            *p = true;
        }
        for &s in succs.get(i).map_or(&[][..], Vec::as_slice) {
            if let Some(count) = preds.get_mut(s) {
                *count = count.saturating_sub(1);
            }
        }
        if let Some(node) = nodes.get(i) {
            order.push(*node);
        }
    }
    order
}

// Floor pass (layout coordinates; the enclosing group applies the projection).

const XLINK: &str = r#" xmlns:xlink="http://www.w3.org/1999/xlink""#;

/// Inline icon documents, each emitted once in `<defs>` as a `<symbol>` and drawn with `<use>`.
struct Symbols {
    /// Symbols in first-use order.
    entries: Vec<Symbol>,
}

/// One icon drawing in `<defs>`.
struct Symbol {
    /// Icon key.
    key: String,
    /// How its status lights look, when relit.
    light: Option<Light>,
    /// Symbol ID.
    id: String,
    view_box: [f64; 4],
    /// The icon's standalone SVG document.
    doc: String,
}

impl Symbols {
    fn collect(
        blocks: &[&NodeLayout],
        options: &IsoRenderOptions,
        view: View,
        motions: &BTreeMap<&str, NodeMotion>,
        id_prefix: &str,
    ) -> Self {
        let mut entries: Vec<Symbol> = Vec::new();
        for node in blocks {
            let Some((key, icon)) = node
                .style
                .icon
                .as_ref()
                .and_then(|key| options.icons.get_key_value(key))
            else {
                continue;
            };
            let light = motions.get(node.id.as_str()).and_then(|m| m.light.clone());
            if entries.iter().any(|e| e.key == *key && e.light == light) {
                continue;
            }
            let found = match view {
                View::Isometric => icon.inline.as_ref().map(|doc| (icon.view_box, doc)),
                View::Plan => icon
                    .plan
                    .as_ref()
                    .zip(icon.floor_extent())
                    .map(|(doc, [fx, fy])| ([0.0, 0.0, fx, fy], doc)),
            };
            if let Some((view_box, doc)) = found {
                let n = entries.len();
                let id = format!("{id_prefix}{n}");
                let doc = light.as_ref().map_or_else(
                    || doc.clone(),
                    |light| light.apply(doc, &format!("-led{n}")),
                );
                entries.push(Symbol {
                    key: key.clone(),
                    light,
                    id,
                    view_box,
                    doc,
                });
            }
        }
        Self { entries }
    }

    fn collect_zones(
        &mut self,
        layout: &LayoutResult,
        options: &IsoRenderOptions,
        view: View,
        id_prefix: &str,
    ) {
        for zone in layout.nodes.iter().filter(|n| n.is_container) {
            let Some((key, icon)) = node_icon(zone, options) else {
                continue;
            };
            let chassis =
                options.plates.contains_key(key) && zone.style.elevation.is_some_and(|h| h > 0.0);
            if chassis
                || self
                    .entries
                    .iter()
                    .any(|e| e.key == key && e.light.is_none())
            {
                continue;
            }
            let found = match view {
                View::Isometric => icon
                    .inline
                    .as_ref()
                    .filter(|_| icon.floor_extent().is_some())
                    .map(|doc| (icon.view_box, doc)),
                View::Plan => icon
                    .plan
                    .as_ref()
                    .zip(icon.floor_extent())
                    .map(|(doc, [fx, fy])| ([0.0, 0.0, fx, fy], doc)),
            };
            if let Some((view_box, doc)) = found {
                let id = format!("{id_prefix}{}", self.entries.len());
                self.entries.push(Symbol {
                    key: key.to_owned(),
                    light: None,
                    id,
                    view_box,
                    doc: doc.clone(),
                });
            }
        }
    }

    const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn id(&self, key: &str, light: Option<&Light>) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.key == key && e.light.as_ref() == light)
            .map(|e| e.id.as_str())
    }

    fn write_defs(&self, out: &mut String) {
        for Symbol {
            id,
            view_box: [vx, vy, vw, vh],
            doc,
            ..
        } in &self.entries
        {
            writeln!(
                out,
                r#"    <symbol id="{id}" viewBox="{vx} {vy} {vw} {vh}" preserveAspectRatio="none" overflow="visible">{}</symbol>"#,
                svg_children(doc)
            ).unwrap_or_default();
        }
    }
}

/// The markup inside a standalone SVG document's root element.
fn svg_children(doc: &str) -> &str {
    let Some(start) = doc.find("<svg") else {
        return "";
    };
    let rest = doc.get(start..).unwrap_or_default();
    let (Some(open), Some(close)) = (rest.find('>'), rest.rfind("</svg>")) else {
        return "";
    };
    rest.get(open.saturating_add(1)..close).unwrap_or_default()
}

/// A drawing of `href` or of an inline symbol, stretched over `x, y, w, h`.
fn emit_picture(
    out: &mut String,
    symbol: Option<&str>,
    href: &str,
    (x, y, w, h): (f64, f64, f64, f64),
) {
    if let Some(id) = symbol {
        writeln!(
            out,
            r##"      <use href="#{id}" x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" />"##
        )
        .unwrap_or_default();
    } else {
        writeln!(
            out,
            r#"      <image href="{}" x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" preserveAspectRatio="none" />"#,
            escape_xml(href)
        ).unwrap_or_default();
    }
}

/// How floor elements are emitted across isometric, plan, and animated switch documents.
#[derive(Clone, Copy)]
enum FloorMode<'a> {
    Isometric,
    Plan,
    Switch {
        iso_attr: &'a str,
        plan_attr: &'a str,
    },
}

fn emit_floor(
    out: &mut String,
    layout: &LayoutResult,
    edges: &[EdgeLayout],
    blocks: &[&NodeLayout],
    options: &IsoRenderOptions,
    mode: FloorMode<'_>,
    (motion, motions, plan_motions): (
        &mut Motion,
        &BTreeMap<&str, NodeMotion>,
        Option<&BTreeMap<&str, NodeMotion>>,
    ),
) {
    let depths = super::compute_container_depths(&layout.nodes);
    let mut containers: Vec<&NodeLayout> = layout.nodes.iter().filter(|n| n.is_container).collect();
    containers.sort_by_key(|c| depths.get(c.id.as_str()).copied().unwrap_or(0));
    for container in containers {
        let skin = container
            .style
            .icon
            .as_ref()
            .and_then(|key| options.plates.get(key));
        match (skin, container.style.elevation.filter(|h| *h > 0.0)) {
            (Some(skin), Some(h)) => emit_chassis(out, container, h, skin, mode),
            _ => emit_zone(
                out,
                container,
                mode,
                node_icon(container, options).is_some(),
            ),
        }
    }

    if options.shadows {
        match mode {
            FloorMode::Isometric => emit_shadows(out, blocks, options),
            FloorMode::Switch { iso_attr, .. } if blocks.iter().any(|n| !has_icon(n, options)) => {
                writeln!(out, "    <g{iso_attr}>").unwrap_or_default();
                emit_shadows(out, blocks, options);
                out.push_str("    </g>\n");
            }
            FloorMode::Plan | FloorMode::Switch { .. } => {}
        }
    }

    // Pulsing blocks ripple on the floor around their footprint.
    emit_floor_ripples(out, blocks, options, motion, motions);
    if let (FloorMode::Switch { plan_attr, .. }, Some(plan_motions)) = (mode, plan_motions) {
        let has_plan_only_ripples = blocks.iter().any(|node| {
            let iso_pulsed = motions.get(node.id.as_str()).is_some_and(|m| m.pulse);
            let plan_pulsed = plan_motions.get(node.id.as_str()).is_some_and(|m| m.pulse);
            plan_pulsed && !iso_pulsed
        });
        if has_plan_only_ripples {
            let mut extra = String::new();
            for node in blocks {
                let iso_pulsed = motions.get(node.id.as_str()).is_some_and(|m| m.pulse);
                let Some(pm) = plan_motions
                    .get(node.id.as_str())
                    .filter(|m| m.pulse && !iso_pulsed)
                else {
                    continue;
                };
                emit_single_ripple(&mut extra, node, options, motion, pm);
            }
            if !extra.is_empty() {
                writeln!(out, "    <g{plan_attr}>").unwrap_or_default();
                out.push_str(&extra);
                out.push_str("    </g>\n");
            }
        }
    }

    let hop_plan = if options.base.edge_hops {
        crate::hops::plan_hops_for(
            &layout.nodes,
            edges,
            options.base.edge_hop_radius,
            options.base.edge_corner_radius,
        )
    } else {
        Vec::new()
    };
    // In the isometric view, an edge leaving a level over its front or right edge goes down
    // the level's side and on along the floor below.
    let plates: Vec<(Rect, f64)> = match mode {
        FloorMode::Isometric | FloorMode::Switch { .. } => collect_plates(layout),
        FloorMode::Plan => Vec::new(),
    };
    for (idx, edge) in edges.iter().enumerate() {
        let hops = hop_plan.get(idx).map_or(&[][..], Vec::as_slice);
        let (polyline, stepped_hops) = rise_over_plates(edge, hops, &plates, layout, options);
        let flow = motion.edge(edge, edge.style.stroke_width.unwrap_or(1.6));
        match mode {
            FloorMode::Isometric => emit_floor_edge(
                out,
                edge,
                &polyline,
                options.base.edge_corner_radius,
                &stepped_hops,
                flow.as_ref(),
                &plates,
            ),
            FloorMode::Plan => emit_floor_edge(
                out,
                edge,
                &polyline,
                options.base.edge_corner_radius,
                &stepped_hops,
                flow.as_ref(),
                &[],
            ),
            FloorMode::Switch {
                iso_attr,
                plan_attr,
            } => {
                if polyline == edge.polyline {
                    emit_floor_edge(
                        out,
                        edge,
                        &polyline,
                        options.base.edge_corner_radius,
                        &stepped_hops,
                        flow.as_ref(),
                        &[],
                    );
                } else {
                    writeln!(out, "    <g{iso_attr}>").unwrap_or_default();
                    emit_floor_edge(
                        out,
                        edge,
                        &polyline,
                        options.base.edge_corner_radius,
                        &stepped_hops,
                        flow.as_ref(),
                        &plates,
                    );
                    emit_ends(out, edge, &polyline, layout, options);
                    out.push_str("    </g>\n");
                    writeln!(out, "    <g{plan_attr}>").unwrap_or_default();
                    emit_floor_edge(
                        out,
                        edge,
                        &edge.polyline,
                        options.base.edge_corner_radius,
                        hops,
                        flow.as_ref(),
                        &[],
                    );
                    emit_ends(out, edge, &edge.polyline, layout, options);
                    out.push_str("    </g>\n");
                }
            }
        }
        if !matches!(mode, FloorMode::Switch { .. }) || polyline == edge.polyline {
            emit_ends(out, edge, &polyline, layout, options);
        }
    }
}

/// Make both ends of `edge` visibly meet their nodes. A platform end gets a socket; an icon
/// rarely fills its floor, so the wire runs on under it to the middle.
fn emit_ends(
    out: &mut String,
    edge: &EdgeLayout,
    polyline: &[Point],
    layout: &LayoutResult,
    options: &IsoRenderOptions,
) {
    let stroke = escape_xml(super::edge_stroke(edge));
    let sw = edge.style.stroke_width.unwrap_or(1.6);
    let last = polyline.len().saturating_sub(1);
    let ends = [
        (&edge.source.node_id, 0, 1),
        (&edge.target.node_id, last, last.saturating_sub(1)),
    ];
    for (id, end, before) in ends {
        let (Some(&p), Some(&q), Some(node)) = (
            polyline.get(end),
            polyline.get(before),
            layout.nodes.iter().find(|n| &n.id == id),
        ) else {
            continue;
        };
        let id = escape_xml(id);
        if node.is_container {
            writeln!(
                out,
                r##"    <circle data-socket="{id}" cx="{:.2}" cy="{:.2}" r="{:.1}" fill="{stroke}" stroke="#ffffff" stroke-width="1.5" />"##,
                p.x,
                p.y,
                sw + 4.4
            )
            .unwrap_or_default();
            continue;
        }
        let Some((_, icon)) = node_icon(node, options) else {
            continue;
        };
        let c = body_rect(node, icon).unwrap_or(node.bbox).center();
        // Straight on from the end, level with the middle of the node.
        let to = if (p.y - q.y).abs() < 0.01 && (c.x - p.x) * (p.x - q.x) > 0.0 {
            Point::new(c.x, p.y)
        } else if (p.x - q.x).abs() < 0.01 && (c.y - p.y) * (p.y - q.y) > 0.0 {
            Point::new(p.x, c.y)
        } else {
            continue;
        };
        writeln!(
            out,
            r#"    <path data-lead="{id}" d="M {:.2} {:.2} L {:.2} {:.2}" fill="none" stroke="{stroke}" stroke-width="{sw:.1}" />"#,
            p.x, p.y, to.x, to.y
        )
        .unwrap_or_default();
    }
}

/// Floor-plane node captions and edge pill badges, drawn in a top layer above 3D blocks so
/// standing icons never clip or hide text.
fn emit_labels(
    out: &mut String,
    layout: &LayoutResult,
    edges: &[EdgeLayout],
    options: &IsoRenderOptions,
) {
    // Plain blocks carry their label on top (isometric) or inside the tile (plan).
    for node in layout.nodes.iter().filter(|n| !n.is_container) {
        let named = node_icon(node, options).is_some_and(|(_, icon)| icon.named);
        if !named && (!is_block(node) || has_icon(node, options)) {
            let attrs = diff::attrs(node.style.change);
            if attrs.is_empty() {
                emit_floor_label(out, node);
            } else {
                writeln!(out, "    <g{attrs}>").unwrap_or_default();
                emit_floor_label(out, node);
                out.push_str("    </g>\n");
            }
        }
    }
    for edge in edges {
        emit_edge_label(out, edge);
    }
}

fn emit_shadows(out: &mut String, blocks: &[&NodeLayout], options: &IsoRenderOptions) {
    for node in blocks {
        if !has_icon(node, options) && node.style.change != Some(Change::Absent) {
            diff::with_its_owner(out, node.style.change, |out| {
                emit_shadow(out, node, block_height(node, options));
            });
        }
    }
}

fn emit_floor_ripples(
    out: &mut String,
    blocks: &[&NodeLayout],
    options: &IsoRenderOptions,
    motion: &mut Motion,
    motions: &BTreeMap<&str, NodeMotion>,
) {
    for node in blocks {
        let Some(node_motion) = motions.get(node.id.as_str()).filter(|m| m.pulse) else {
            continue;
        };
        diff::with_its_owner(out, node.style.change, |out| {
            emit_single_ripple(out, node, options, motion, node_motion);
        });
    }
}

fn emit_single_ripple(
    out: &mut String,
    node: &NodeLayout,
    options: &IsoRenderOptions,
    motion: &mut Motion,
    node_motion: &NodeMotion,
) {
    let floor = node_icon(node, options)
        .and_then(|(_, icon)| body_rect(node, icon))
        .unwrap_or(node.bbox);
    let c = floor.center();
    writeln!(
        out,
        r#"    <g data-pulse-of="{}"{}><rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="6" stroke="{}"{} /></g>"#,
        escape_xml(&node.id),
        node_motion.group_attr,
        floor.x,
        floor.y,
        floor.width,
        floor.height,
        escape_xml(node.style.stroke.as_deref().unwrap_or("#64748b")),
        motion.ripple_attrs(node_motion, (c.x, c.y))
    ).unwrap_or_default();
}

fn has_icon(node: &NodeLayout, options: &IsoRenderOptions) -> bool {
    node.style
        .icon
        .as_ref()
        .is_some_and(|key| options.icons.contains_key(key))
}

/// A container's floor region. A container with `style.elevation` is a level: a plate under its
/// children, opaque, whose sides hang below its top in the isometric view so its children stand
/// on it without being lifted.
fn emit_zone(out: &mut String, zone: &NodeLayout, mode: FloorMode<'_>, badge: bool) {
    let b = zone.bbox;
    let plate = zone.style.elevation.filter(|h| *h > 0.0);
    let stroke = zone.style.stroke.as_deref().unwrap_or("#3b82f6");
    let fill = zone.style.fill.as_deref().unwrap_or("#e2e8f0");
    let font_color = zone.style.font_color.as_deref().unwrap_or("#ffffff");
    let sw = zone.style.stroke_width.unwrap_or(1.2);
    let dash = zone
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    writeln!(
        out,
        r#"    <g data-container-id="{}"{}>"#,
        escape_xml(&zone.id),
        diff::container_attrs(zone.style.change)
    )
    .unwrap_or_default();
    if let Some(h) = plate {
        match mode {
            FloorMode::Isometric => emit_plate_sides(out, b, h, fill),
            FloorMode::Plan => {}
            FloorMode::Switch { iso_attr, .. } => {
                writeln!(out, "      <g{iso_attr}>").unwrap_or_default();
                emit_plate_sides(out, b, h, fill);
                out.push_str("      </g>\n");
            }
        }
    }
    let opacity = if plate.is_some() { "1" } else { "0.55" };
    writeln!(
        out,
        r#"      <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="3" fill="{}" fill-opacity="{opacity}" stroke="{}" stroke-width="{sw:.1}"{dash} />"#,
        b.x,
        b.y,
        b.width,
        b.height,
        escape_xml(fill),
        escape_xml(stroke)
    ).unwrap_or_default();
    let label = clean_display_text(NodeShape::Text, &zone.label);
    let title = label.lines().next().unwrap_or_default();
    if !title.is_empty() {
        // The title ribbon runs along the front-left edge, where blocks never cover it.
        let band = BAND.min(b.height);
        let top = b.bottom() - band;
        writeln!(
            out,
            r#"      <rect x="{:.2}" y="{top:.2}" width="{:.2}" height="{band:.2}" rx="3" fill="{}" />"#,
            b.x,
            b.width,
            escape_xml(stroke)
        ).unwrap_or_default();
        writeln!(
            out,
            r#"      <text x="{:.2}" y="{:.2}" font-size="13" font-weight="600" fill="{}">{}</text>"#,
            b.x + 10.0 + if badge { band * 1.6 } else { 0.0 },
            top + band * 0.5 + 4.5,
            escape_xml(font_color),
            escape_xml(title)
        ).unwrap_or_default();
    }
    out.push_str("    </g>\n");
}

fn emit_plate_sides(out: &mut String, b: Rect, h: f64, fill: &str) {
    // In floor units, a drop of `h` on screen is a step of `h` along both floor axes.
    let (x0, y0, x1, y1) = (b.x, b.y, b.right(), b.bottom());
    let edge = shade(fill, 0.55);
    for (points, tone) in [
        (
            [(x1, y0), (x1, y1), (x1 + h, y1 + h), (x1 + h, y0 + h)],
            0.72,
        ),
        (
            [(x0, y1), (x1, y1), (x1 + h, y1 + h), (x0 + h, y1 + h)],
            0.86,
        ),
    ] {
        let points = points
            .iter()
            .map(|(x, y)| format!("{x:.2},{y:.2}"))
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            out,
            r#"      <polygon points="{points}" fill="{}" stroke="{}" stroke-width="0.8" stroke-linejoin="round" />"#,
            escape_xml(&shade(fill, tone)),
            escape_xml(&edge)
        ).unwrap_or_default();
    }
}

/// A plain zone's icon, small at the start of its title ribbon: standing on it in the isometric
/// view, seen from above in the plan. A level dressed as a chassis has its own badge.
fn emit_zone_badge(
    out: &mut String,
    zone: &NodeLayout,
    options: &IsoRenderOptions,
    view: View,
    symbols: Option<&Symbols>,
    bounds: &mut Bounds,
) {
    let Some((key, icon)) = node_icon(zone, options) else {
        return;
    };
    let chassis = options.plates.contains_key(key) && zone.style.elevation.is_some_and(|h| h > 0.0);
    if chassis {
        return;
    }
    let band = BAND.min(zone.bbox.height);
    // The badge stands on the start of the ribbon, a little larger than the ribbon is wide.
    let side = band * 1.4;
    let cell = Rect::new(zone.bbox.x + 2.0, zone.bbox.bottom() - side, side, side);
    writeln!(
        out,
        r#"    <g data-container-icon="{}"{}>"#,
        escape_xml(&zone.id),
        diff::container_attrs(zone.style.change)
    )
    .unwrap_or_default();
    let plan = icon.plan.as_ref().zip(icon.floor_extent());
    let picture = match (view, plan) {
        (View::Plan, Some((doc, [fx, fy]))) => {
            let scale = fit_scale(cell, [fx, fy]);
            let (w, h) = (fx * scale, fy * scale);
            let c = cell.center();
            Some((
                doc,
                [0.0, 0.0, fx, fy],
                (c.x - w * 0.5, c.y - h * 0.5, w, h),
            ))
        }
        (View::Isometric, _) => {
            icon.inline
                .as_ref()
                .zip(icon.floor_extent())
                .map(|(doc, extent)| {
                    let [vx, vy, vw, vh] = icon.view_box;
                    let [ax, ay] = icon.anchor;
                    let scale = fit_scale(cell, extent);
                    let center = project(cell.center(), 0.0);
                    let place = (
                        center.x - (ax - vx) * scale,
                        center.y - (ay - vy) * scale,
                        vw * scale,
                        vh * scale,
                    );
                    (doc, icon.view_box, place)
                })
        }
        (View::Plan, None) => None,
    };
    match picture {
        Some((doc, [vx, vy, vw, vh], (x, y, w, h))) => {
            if view == View::Isometric {
                bounds.add(Point::new(x, y));
                bounds.add(Point::new(x + w, y + h));
            }
            if let Some(sym_id) = symbols.and_then(|s| s.id(key, None)) {
                emit_picture(out, Some(sym_id), "", (x, y, w, h));
            } else {
                writeln!(
                    out,
                    r#"      <svg x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" viewBox="{vx} {vy} {vw} {vh}" preserveAspectRatio="none" overflow="visible">{}</svg>"#,
                    svg_children(doc)
                ).unwrap_or_default();
            }
        }
        // Artwork from a file: drawn as an image, which a document of its own can be.
        None if !icon.href.is_empty() => match view {
            View::Isometric => emit_icon(out, cell, icon, None, bounds),
            View::Plan => {
                let [_, _, vw, vh] = icon.view_box;
                let fit = (cell.width / vw).min(cell.height / vh);
                let (w, h) = (vw * fit, vh * fit);
                let c = cell.center();
                emit_picture(out, None, &icon.href, (c.x - w * 0.5, c.y - h * 0.5, w, h));
            }
        },
        None => {}
    }
    out.push_str("    </g>\n");
}

/// A level dressed as a machine chassis: a light top with the level's children on it, a front
/// face with an accent stripe, the platform badge and the level's name, and a vented side.
fn emit_chassis(
    out: &mut String,
    zone: &NodeLayout,
    h: f64,
    skin: &PlateSkin,
    mode: FloorMode<'_>,
) {
    let b = zone.bbox;
    let (x0, y0, x1, y1) = (b.x, b.y, b.right(), b.bottom());
    writeln!(
        out,
        r#"    <g data-container-id="{}" data-plate="chassis"{}>"#,
        escape_xml(&zone.id),
        diff::container_attrs(zone.style.change)
    )
    .unwrap_or_default();
    let label = clean_display_text(NodeShape::Text, &zone.label);
    let name = label.lines().next().unwrap_or_default();
    writeln!(
        out,
        "      <title>{} · {}</title>",
        escape_xml(&skin.platform),
        escape_xml(name)
    )
    .unwrap_or_default();
    // The chassis artwork's proportions: its 104-unit face scaled to the plate's thickness.
    let k = h / 104.0;
    match mode {
        FloorMode::Isometric => emit_chassis_iso_sides(out, b, h, k, skin, name),
        FloorMode::Plan => {}
        FloorMode::Switch { iso_attr, .. } => {
            writeln!(out, "      <g{iso_attr}>").unwrap_or_default();
            emit_chassis_iso_sides(out, b, h, k, skin, name);
            out.push_str("      </g>\n");
        }
    }
    writeln!(
        out,
        r#"      <rect x="{x0:.2}" y="{y0:.2}" width="{:.2}" height="{:.2}" fill="{}" stroke="{}" stroke-width="0.8" />"#,
        b.width,
        b.height,
        escape_xml(&skin.top),
        escape_xml(&shade(&skin.top, 0.8))
    ).unwrap_or_default();
    match mode {
        FloorMode::Isometric => {}
        FloorMode::Plan => emit_chassis_plan_band(out, b, h, skin, name),
        FloorMode::Switch { plan_attr, .. } => {
            writeln!(out, "      <g{plan_attr}>").unwrap_or_default();
            emit_chassis_plan_band(out, b, h, skin, name);
            out.push_str("      </g>\n");
        }
    }
    if let Some((stroke, _)) = zone.style.change.and_then(diff::colors) {
        let dash = if zone.style.change == Some(Change::Removed) {
            r#" stroke-dasharray="6""#
        } else {
            ""
        };
        writeln!(
            out,
            r#"      <rect data-diff-pad="true" x="{x0:.2}" y="{y0:.2}" width="{:.2}" height="{:.2}" fill="{stroke}" fill-opacity="0.12" stroke="{stroke}" stroke-width="3"{dash} />"#,
            b.width, b.height
        ).unwrap_or_default();
    }
    out.push_str("    </g>\n");
    let _ = (x1, y1);
}

fn emit_chassis_iso_sides(out: &mut String, b: Rect, h: f64, k: f64, skin: &PlateSkin, name: &str) {
    let (x0, y0, x1, y1) = (b.x, b.y, b.right(), b.bottom());
    let face = |out: &mut String, points: [(f64, f64); 4], fill: &str| {
        let points = points
            .iter()
            .map(|(x, y)| format!("{x:.2},{y:.2}"))
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            out,
            r#"      <polygon points="{points}" fill="{}" />"#,
            escape_xml(fill)
        )
        .unwrap_or_default();
    };
    face(
        out,
        [(x1, y0), (x1, y1), (x1 + h, y1 + h), (x1 + h, y0 + h)],
        &skin.side,
    );
    face(
        out,
        [(x0, y1), (x1, y1), (x1 + h, y1 + h), (x0 + h, y1 + h)],
        &skin.front,
    );
    // Vents along the side: local x runs along the floor's y axis, local y down the face.
    let depth = b.height;
    writeln!(
        out,
        r#"      <g transform="matrix(0 1 1 1 {x1:.2} {y0:.2})" fill="{}">"#,
        escape_xml(&skin.vent)
    )
    .unwrap_or_default();
    for row in [18.0, 36.0, 54.0] {
        writeln!(
            out,
            r#"        <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{:.2}" />"#,
            depth * 0.06,
            row * k,
            depth * 0.88,
            9.0 * k,
            3.0 * k
        )
        .unwrap_or_default();
    }
    writeln!(
        out,
        r#"        <circle cx="{:.2}" cy="{:.2}" r="{:.2}" fill="{}" />"#,
        depth * 0.94 - 8.0 * k,
        82.0 * k,
        4.0 * k,
        escape_xml(&skin.accent)
    )
    .unwrap_or_default();
    out.push_str("      </g>\n");
    // The name plate on the front: local x along the floor's x axis, local y down the face.
    writeln!(
        out,
        r#"      <g transform="matrix(1 0 1 1 {x0:.2} {y1:.2})">"#
    )
    .unwrap_or_default();
    emit_name_plate(out, b.width, k, skin, name);
    out.push_str("      </g>\n");
}

fn emit_chassis_plan_band(out: &mut String, b: Rect, h: f64, skin: &PlateSkin, name: &str) {
    let (x0, y1) = (b.x, b.bottom());
    // Seen from above, the front face folds down into a band along the front edge.
    let band = (h * 0.8).min(b.height);
    writeln!(
        out,
        r#"      <rect x="{x0:.2}" y="{:.2}" width="{:.2}" height="{band:.2}" fill="{}" />"#,
        y1 - band,
        b.width,
        escape_xml(&skin.front)
    )
    .unwrap_or_default();
    writeln!(
        out,
        r#"      <g transform="translate({x0:.2} {:.2})">"#,
        y1 - band
    )
    .unwrap_or_default();
    emit_name_plate(out, b.width, band / 104.0, skin, name);
    out.push_str("      </g>\n");
}

/// The chassis name plate on a face `width` long and `104 × k` tall, drawn in face-local units.
fn emit_name_plate(out: &mut String, width: f64, k: f64, skin: &PlateSkin, name: &str) {
    let accent = escape_xml(&skin.accent);
    writeln!(
        out,
        r#"        <rect width="{width:.2}" height="{:.2}" fill="{accent}" />"#,
        5.0 * k
    )
    .unwrap_or_default();
    writeln!(
        out,
        r#"        <g transform="translate({:.2} {:.2}) scale({k:.4})" color="{accent}" stroke="{accent}" fill="none">{}</g>"#,
        39.0 * k,
        52.0 * k,
        skin.badge
    ).unwrap_or_default();
    let room = (width - 85.0 * k).max(0.0);
    let chars = u32::try_from(name.chars().count().max(1)).unwrap_or(u32::MAX);
    let name_size = (room / f64::from(chars) * 1.7).clamp(8.0 * k, 30.0 * k);
    writeln!(
        out,
        r#"        <text x="{:.2}" y="{:.2}" fill="{accent}" font-size="{:.2}" font-weight="bold">{}</text>"#,
        75.0 * k,
        43.0 * k,
        24.0 * k,
        escape_xml(&skin.platform)
    ).unwrap_or_default();
    writeln!(
        out,
        r##"        <text x="{:.2}" y="{:.2}" fill="#f4f7fa" font-size="{name_size:.2}">{}</text>"##,
        75.0 * k,
        77.0 * k,
        escape_xml(name)
    ).unwrap_or_default();
}

fn emit_shadow(out: &mut String, node: &NodeLayout, height: f64) {
    let b = node.bbox;
    let reach = height * 0.45;
    writeln!(
        out,
        r##"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="4" fill="#0f172a" fill-opacity="0.16" filter="url(#gl-iso-blur)" />"##,
        b.x + 2.0,
        b.y + 2.0,
        b.width + reach,
        b.height
    ).unwrap_or_default();
}

fn collect_plates(layout: &LayoutResult) -> Vec<(Rect, f64)> {
    layout
        .nodes
        .iter()
        .filter(|n| n.is_container)
        .filter_map(|n| n.style.elevation.filter(|h| *h > 0.0).map(|h| (n.bbox, h)))
        .collect()
}

fn move_hops_to_pieces(
    points: &[Point],
    origin: &[usize],
    orig_len: usize,
    hops: &[Vec<Hop>],
) -> Vec<Vec<Hop>> {
    if points.len() == orig_len || hops.is_empty() {
        return hops.to_vec();
    }
    let mut moved = vec![Vec::new(); points.len().saturating_sub(1)];
    for (o, list) in hops.iter().enumerate() {
        for hop in list {
            let piece = origin.iter().enumerate().position(|(j, &oj)| {
                oj == o
                    && match (points.get(j), points.get(j.saturating_add(1))) {
                        (Some(&p), Some(&q)) => {
                            (p.distance(hop.center) + hop.center.distance(q) - p.distance(q)).abs()
                                < 0.01
                                && p.distance(hop.center) >= hop.rx
                                && q.distance(hop.center) >= hop.rx
                        }
                        _ => false,
                    }
            });
            if let Some(list) = piece.and_then(|j| moved.get_mut(j)) {
                list.push(*hop);
            }
        }
    }
    moved
}

/// Cross-axis span `(lo, hi, flexible)` that `pts[end_idx]` may shift within while keeping its
/// node face attachment or perpendicular neighbour run intact.
fn end_flex_span(
    edge: &EdgeLayout,
    pts: &[Point],
    (end_idx, adj_idx): (usize, usize),
    horizontal: bool,
    total_h: f64,
    layout: &LayoutResult,
    options: &IsoRenderOptions,
) -> (f64, f64, bool) {
    let Some(&p_end) = pts.get(end_idx) else {
        return (0.0, -1.0, false);
    };
    let c0 = if horizontal { p_end.y } else { p_end.x };
    if end_idx == 0 || end_idx.saturating_add(1) == pts.len() {
        let ep = if end_idx == 0 {
            &edge.source
        } else {
            &edge.target
        };
        if ep.port_id.is_some() {
            return (c0, c0, false);
        }
        let Some(node) = layout.nodes.iter().find(|n| n.id == ep.node_id) else {
            return (c0, c0, false);
        };
        let rect = (!node.is_container)
            .then(|| node_icon(node, options))
            .flatten()
            .and_then(|(_, icon)| body_rect(node, icon))
            .unwrap_or(node.bbox);
        let on_face = if horizontal {
            (p_end.x - rect.x).abs() <= 2.0 || (p_end.x - rect.right()).abs() <= 2.0
        } else {
            (p_end.y - rect.y).abs() <= 2.0 || (p_end.y - rect.bottom()).abs() <= 2.0
        };
        if !on_face {
            return (c0, c0, false);
        }
        let (lo, hi) = if horizontal {
            (rect.y, rect.bottom())
        } else {
            (rect.x, rect.right())
        };
        let margin = ((hi - lo) * 0.15).min(12.0);
        if lo + margin > hi - margin {
            return (c0, c0, false);
        }
        return (
            (lo + margin).min(c0),
            (hi - margin).max(c0),
            node.is_container,
        );
    }
    let nb_idx = if adj_idx > end_idx {
        end_idx.saturating_sub(1)
    } else {
        end_idx.saturating_add(1)
    };
    let Some(&p_nb) = pts.get(nb_idx) else {
        return (c0, c0, false);
    };
    let perp = if horizontal {
        (p_nb.x - p_end.x).abs() <= 0.05
    } else {
        (p_nb.y - p_end.y).abs() <= 0.05
    };
    if !perp {
        return (c0, c0, false);
    }
    let anchor = if horizontal { p_nb.y } else { p_nb.x };
    if c0 >= anchor + 12.0 {
        (anchor + 12.0, c0 + total_h + 64.0, true)
    } else if c0 <= anchor - 12.0 {
        (c0 - total_h - 64.0, anchor - 12.0, true)
    } else {
        (c0, c0, false)
    }
}

/// Build a pure monotonic 3D vertical riser chain for `pts[i] -> pts[i + 1]` across `plates`
/// whenever the segment's two ends have enough room to absorb the vertical elevation delta
/// without sideways wall-seam jogs or obstacle hits.
fn try_monotonic_segment_rise(
    edge: &EdgeLayout,
    pts: &[Point],
    i: usize,
    plates: &[(Rect, f64)],
    layout: &LayoutResult,
    options: &IsoRenderOptions,
) -> Option<Vec<Point>> {
    let (&a, &c) = (pts.get(i)?, pts.get(i.saturating_add(1))?);
    let horizontal = (a.y - c.y).abs() < 0.01 && (a.x - c.x).abs() > 0.5;
    let vertical = !horizontal && (a.x - c.x).abs() < 0.01 && (a.y - c.y).abs() > 0.5;
    if !horizontal && !vertical {
        return None;
    }
    let (a_main, c_main, c0) = if horizontal {
        (a.x, c.x, a.y)
    } else {
        (a.y, c.y, a.x)
    };
    let (lo, hi) = (a_main.min(c_main), a_main.max(c_main));
    let mut walls: Vec<(f64, f64, f64, f64)> = plates
        .iter()
        .filter_map(|&(b, h)| {
            if horizontal {
                (c0 > b.y
                    && c0 < b.bottom()
                    && lo <= b.right() + 0.01
                    && hi >= b.right() + h
                    && lo > b.x)
                    .then_some((b.right(), h, b.y, b.bottom()))
            } else {
                (c0 > b.x
                    && c0 < b.right()
                    && lo <= b.bottom() + 0.01
                    && hi >= b.bottom() + h
                    && lo > b.y)
                    .then_some((b.bottom(), h, b.x, b.right()))
            }
        })
        .collect();
    if walls.is_empty() {
        return None;
    }
    walls.sort_by(|u, v| v.0.total_cmp(&u.0));
    if walls.windows(2).any(|w| {
        w.first()
            .zip(w.get(1))
            .is_some_and(|(u, v)| u.0 < v.0 + v.1 - 0.01)
    }) {
        return None;
    }
    let total_h: f64 = walls.iter().map(|w| w.1).sum();
    let entering = a_main > c_main;
    let (outer_pair, inner_pair) = if entering {
        ((i, i.saturating_add(1)), (i.saturating_add(1), i))
    } else {
        ((i.saturating_add(1), i), (i, i.saturating_add(1)))
    };
    let (outer_lo, outer_hi, outer_flex) =
        end_flex_span(edge, pts, outer_pair, horizontal, total_h, layout, options);
    let (inner_lo, inner_hi, inner_flex) =
        end_flex_span(edge, pts, inner_pair, horizontal, total_h, layout, options);
    let mut lo_valid = outer_lo.max(inner_lo + total_h);
    let mut hi_valid = outer_hi.min(inner_hi + total_h);
    let mut drop_acc = 0.0;
    for &(_, h, span_lo, span_hi) in &walls {
        drop_acc += h;
        lo_valid = lo_valid.max(span_lo + 2.0 + drop_acc);
        hi_valid = hi_valid.min(span_hi - 2.0 + drop_acc);
    }
    if lo_valid > hi_valid {
        return None;
    }
    let targets = match (outer_flex, inner_flex) {
        (false, true) => [c0, c0 + total_h * 0.5, c0 + total_h, lo_valid, hi_valid],
        (true, false) => [c0 + total_h, c0 + total_h * 0.5, c0, lo_valid, hi_valid],
        (true, true) => [c0, c0 + total_h, c0 + total_h * 0.5, lo_valid, hi_valid],
        (false, false) => [c0 + total_h * 0.5, c0, c0 + total_h, lo_valid, hi_valid],
    };
    let mk = |main: f64, cross: f64| {
        if horizontal {
            Point::new(main, cross)
        } else {
            Point::new(cross, main)
        }
    };
    let leaf_obstacles: Vec<Rect> = layout
        .nodes
        .iter()
        .filter(|n| !n.is_container && n.id != edge.source.node_id && n.id != edge.target.node_id)
        .map(|n| n.bbox.expand(3.0))
        .collect();
    for raw in targets {
        let c_outer = raw.clamp(lo_valid, hi_valid);
        let mut chain = vec![mk(hi, c_outer)];
        let mut cur = c_outer;
        for &(top_coord, h, _, _) in &walls {
            let foot = mk(top_coord + h, cur);
            if chain.last().is_none_or(|p| p.distance(foot) > 0.01) {
                chain.push(foot);
            }
            cur -= h;
            let top = mk(top_coord, cur);
            if chain.last().is_none_or(|p| p.distance(top) > 0.01) {
                chain.push(top);
            }
        }
        let end_pt = mk(lo, cur);
        if chain.last().is_none_or(|p| p.distance(end_pt) > 0.01) {
            chain.push(end_pt);
        }
        if !entering {
            chain.reverse();
        }
        let mut check_segs: Vec<(Point, Point)> = chain
            .windows(2)
            .filter_map(|w| Some((*w.first()?, *w.get(1)?)))
            .collect();
        if i > 0
            && let (Some(&prev), Some(&first)) = (pts.get(i.saturating_sub(1)), chain.first())
        {
            check_segs.push((prev, first));
        }
        if let (Some(&last), Some(&next)) = (chain.last(), pts.get(i.saturating_add(2))) {
            check_segs.push((last, next));
        }
        let clear = !check_segs
            .iter()
            .any(|&(p, q)| leaf_obstacles.iter().any(|r| seg_hits_rect(p, q, *r)));
        if clear {
            return Some(chain);
        }
    }
    None
}

/// Upgrade plate-crossing segments of `edge` to clean monotonic 3D vertical risers where endpoint
/// or bend slack allows, falling back to [`step_over_plates`] for any remaining crossings.
fn rise_over_plates(
    edge: &EdgeLayout,
    hops: &[Vec<Hop>],
    plates: &[(Rect, f64)],
    layout: &LayoutResult,
    options: &IsoRenderOptions,
) -> (Vec<Point>, Vec<Vec<Hop>>) {
    if plates.is_empty() || edge.polyline.len() < 2 {
        return (edge.polyline.clone(), hops.to_vec());
    }
    let mut points = edge.polyline.clone();
    let mut origin: Vec<usize> = (0..points.len().saturating_sub(1)).collect();
    let mut i = 0_usize;
    while i.saturating_add(1) < points.len() {
        if let Some(chain) = try_monotonic_segment_rise(edge, &points, i, plates, layout, options) {
            let seg_count = chain.len().saturating_sub(1);
            let o = origin.get(i).copied().unwrap_or(0);
            points.splice(i..=i.saturating_add(1), chain);
            origin.splice(i..=i, std::iter::repeat_n(o, seg_count));
            i = i.saturating_add(seg_count);
        } else {
            i = i.saturating_add(1);
        }
    }
    let moved = move_hops_to_pieces(&points, &origin, edge.polyline.len(), hops);
    step_over_plates(&points, &moved, plates)
}

/// `polyline` with a step down every plate side it crosses, and `hops` moved onto the pieces
/// of their segments.
///
/// A level's top lies flush with the floor it is drawn on, so the floor around it is really a
/// plate's height `h` lower: a point drawn at `(x, y)` outside stands below `(x − h, y − h)`.
/// Crossing the front edge `y = y1` at `x`, an edge drops from `(x, y1)` to the floor, drawn at
/// `(x + h, y1 + h)`, and runs back along the plate's foot to `(x, y1 + h)`, where its drawn
/// course goes on; likewise across the right edge. Only segments that cross a whole side
/// (square to it, inside its span) get a step.
fn step_over_plates(
    polyline: &[Point],
    hops: &[Vec<Hop>],
    plates: &[(Rect, f64)],
) -> (Vec<Point>, Vec<Vec<Hop>>) {
    let mut points = polyline.to_vec();
    // The original segment each segment of `points` lies on.
    let mut origin: Vec<usize> = (0..points.len().saturating_sub(1)).collect();
    for &(b, h) in plates {
        let mut i = 0_usize;
        while i.saturating_add(1) < points.len() {
            let (Some(&a), Some(&c)) = (points.get(i), points.get(i.saturating_add(1))) else {
                break;
            };
            let step = if (a.x - c.x).abs() < 0.01 && a.x > b.x && a.x < b.right() {
                // Across the front edge, down or up the cell's y axis.
                let (lo, hi) = (a.y.min(c.y), a.y.max(c.y));
                (lo <= b.bottom() + 0.01 && hi >= b.bottom() + h && lo > b.y).then(|| {
                    [
                        Point::new(a.x, b.bottom()),
                        Point::new(a.x + h, b.bottom() + h),
                        Point::new(a.x, b.bottom() + h),
                    ]
                })
            } else if (a.y - c.y).abs() < 0.01 && a.y > b.y && a.y < b.bottom() {
                let (lo, hi) = (a.x.min(c.x), a.x.max(c.x));
                (lo <= b.right() + 0.01 && hi >= b.right() + h && lo > b.x).then(|| {
                    [
                        Point::new(b.right(), a.y),
                        Point::new(b.right() + h, a.y + h),
                        Point::new(b.right() + h, a.y),
                    ]
                })
            } else {
                None
            };
            let Some(mut step) = step else {
                i = i.saturating_add(1);
                continue;
            };
            // Entering the plate, the edge climbs the step instead.
            let leaving = a.distance(step[0]) < a.distance(step[2]);
            if !leaving {
                step.reverse();
            }
            // An edge ending on the side's top edge (at the level itself) just climbs it.
            let step: Vec<Point> = step
                .into_iter()
                .filter(|p| p.distance(a) > 0.01 && p.distance(c) > 0.01)
                .collect();
            let o = origin.get(i).copied().unwrap_or(0);
            let added = step.len();
            points.splice(i.saturating_add(1)..=i, step);
            origin.splice(i..=i, std::iter::repeat_n(o, added.saturating_add(1)));
            i = i.saturating_add(added.saturating_add(1));
        }
    }
    let moved = move_hops_to_pieces(&points, &origin, polyline.len(), hops);
    (points, moved)
}

fn point_on_plate_wall(pt: Point, plates: &[(Rect, f64)]) -> bool {
    let in_rect = |r: Rect| pt.x >= r.x && pt.x <= r.right() && pt.y >= r.y && pt.y <= r.bottom();
    plates.iter().any(|&(b, h)| {
        let right_wall = Rect::new(b.right() - 0.5, b.y - 0.5, h + 1.0, b.height + h + 1.0);
        let front_wall = Rect::new(
            b.x - 0.5,
            b.bottom() - 0.5,
            p_span(b.width + h + 1.0),
            h + 1.0,
        );
        in_rect(right_wall) || in_rect(front_wall)
    })
}

const fn p_span(v: f64) -> f64 {
    v
}

fn is_plate_wall_segment(a: Point, b: Point, plates: &[(Rect, f64)]) -> bool {
    if plates.is_empty() {
        return false;
    }
    if (a.x - b.x).abs() > 0.05 && (a.y - b.y).abs() > 0.05 {
        return true;
    }
    let mid = Point::new(f64::midpoint(a.x, b.x), f64::midpoint(a.y, b.y));
    point_on_plate_wall(mid, plates)
}

fn edge_touches_plate_wall(polyline: &[Point], plates: &[(Rect, f64)]) -> bool {
    !plates.is_empty()
        && polyline.windows(2).any(|w| {
            w.first()
                .zip(w.get(1))
                .is_some_and(|(&a, &b)| is_plate_wall_segment(a, b, plates))
        })
}

fn emit_floor_edge(
    out: &mut String,
    edge: &EdgeLayout,
    polyline: &[Point],
    corner_radius: f64,
    hops: &[Vec<Hop>],
    flow: Option<&Flow>,
    plates: &[(Rect, f64)],
) {
    let stroke = super::edge_stroke(edge);
    let sw = edge.style.stroke_width.unwrap_or(1.6);
    let dash = edge
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    writeln!(
        out,
        r#"    <g data-edge-id="{}" data-edge-src="{}" data-edge-dst="{}" data-edge-directed="{}"{}>"#,
        escape_xml(&edge.id),
        escape_xml(&edge.source.node_id),
        escape_xml(&edge.target.node_id),
        edge.directed,
        diff::attrs(edge.style.change)
    ).unwrap_or_default();
    let d = polyline_path_d(
        &EdgeLayout {
            polyline: polyline.to_vec(),
            ..edge.clone()
        },
        corner_radius,
        hops,
    );
    if edge_touches_plate_wall(polyline, plates) {
        writeln!(
            out,
            r##"      <path d="{d}" fill="none" stroke="#f8fafc" stroke-opacity="0.88" stroke-width="{:.1}" stroke-linejoin="round" stroke-linecap="round" />"##,
            sw + 2.6
        )
        .unwrap_or_default();
    }
    let flow_class = match flow {
        Some(Flow::Dashes { attrs }) => attrs.clone(),
        _ => String::new(),
    };
    writeln!(
        out,
        r#"      <path d="{d}" fill="none" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round"{dash}{flow_class} />"#,
        escape_xml(stroke)
    ).unwrap_or_default();
    if let Some(Flow::Beads { attrs }) = flow {
        writeln!(
            out,
            r#"      <path d="{d}" stroke="{}"{attrs} />"#,
            escape_xml(stroke)
        )
        .unwrap_or_default();
    }
    if edge.directed || edge.bidirectional {
        emit_badge(out, edge, polyline, plates, stroke);
    }
    out.push_str("    </g>\n");
}

/// Point at half the polyline's length, and the unit direction of the segment it falls on.
fn polyline_midpoint(points: &[Point]) -> Option<(Point, Point)> {
    let total: f64 = points.windows(2).map(seg_len).sum();
    let mut remaining = total * 0.5;
    for w in points.windows(2) {
        let (Some(&a), Some(&b)) = (w.first(), w.get(1)) else {
            continue;
        };
        let len = a.distance(b);
        if len <= f64::EPSILON {
            continue;
        }
        if remaining <= len {
            let t = remaining / len;
            let dir = Point::new((b.x - a.x) / len, (b.y - a.y) / len);
            return Some((
                Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t),
                dir,
            ));
        }
        remaining -= len;
    }
    None
}

/// The bend nearest half the polyline's length, and the unit direction of the segment leaving
/// it, or `None` for a straight polyline. Bends between nearly collinear segments don't count.
fn polyline_corner(points: &[Point]) -> Option<(Point, Point)> {
    let total: f64 = points.windows(2).map(seg_len).sum();
    let mut along = 0.0;
    let mut best: Option<(f64, Point, Point)> = None;
    for w in points.windows(3) {
        let (Some(&a), Some(&b), Some(&c)) = (w.first(), w.get(1), w.get(2)) else {
            continue;
        };
        along += a.distance(b);
        let (lin, lout) = (a.distance(b), b.distance(c));
        if lin <= f64::EPSILON || lout <= f64::EPSILON {
            continue;
        }
        let din = Point::new((b.x - a.x) / lin, (b.y - a.y) / lin);
        let dout = Point::new((c.x - b.x) / lout, (c.y - b.y) / lout);
        if (din.x * dout.y - din.y * dout.x).abs() < 0.2 {
            continue;
        }
        let off = (along - total * 0.5).abs();
        if best.is_none_or(|(o, _, _)| off < o) {
            best = Some((off, b, dout));
        }
    }
    best.map(|(_, p, d)| (p, d))
}

fn seg_len(w: &[Point]) -> f64 {
    match (w.first(), w.get(1)) {
        (Some(a), Some(b)) => a.distance(*b),
        _ => 0.0,
    }
}

/// Badge `(position, downstream_unit_dir)` on `polyline`, avoiding elevated plate walls and
/// vertical risers so badges always sit cleanly on flat floor or deck runs.
fn badge_placement(polyline: &[Point], plates: &[(Rect, f64)]) -> Option<(Point, Point)> {
    if plates.is_empty() {
        return polyline_corner(polyline).or_else(|| polyline_midpoint(polyline));
    }
    let total: f64 = polyline.windows(2).map(seg_len).sum();
    let mut along = 0.0;
    let mut best_corner: Option<(f64, Point, Point)> = None;
    for w in polyline.windows(3) {
        let (Some(&a), Some(&b), Some(&c)) = (w.first(), w.get(1), w.get(2)) else {
            continue;
        };
        along += a.distance(b);
        if is_plate_wall_segment(a, b, plates)
            || is_plate_wall_segment(b, c, plates)
            || point_on_plate_wall(b, plates)
        {
            continue;
        }
        let (lin, lout) = (a.distance(b), b.distance(c));
        if lin <= f64::EPSILON || lout <= f64::EPSILON {
            continue;
        }
        let din = Point::new((b.x - a.x) / lin, (b.y - a.y) / lin);
        let dout = Point::new((c.x - b.x) / lout, (c.y - b.y) / lout);
        if (din.x * dout.y - din.y * dout.x).abs() < 0.2 {
            continue;
        }
        let off = (along - total * 0.5).abs();
        if best_corner.is_none_or(|(o, _, _)| off < o) {
            best_corner = Some((off, b, dout));
        }
    }
    if let Some((_, p, d)) = best_corner {
        return Some((p, d));
    }
    let mut best_flat: Option<(f64, Point, Point)> = None;
    for w in polyline.windows(2) {
        let (Some(&a), Some(&b)) = (w.first(), w.get(1)) else {
            continue;
        };
        let len = a.distance(b);
        if len <= f64::EPSILON || is_plate_wall_segment(a, b, plates) {
            continue;
        }
        if best_flat.is_none_or(|(best_len, _, _)| len > best_len) {
            let mid = Point::new(f64::midpoint(a.x, b.x), f64::midpoint(a.y, b.y));
            let dir = Point::new((b.x - a.x) / len, (b.y - a.y) / len);
            best_flat = Some((len, mid, dir));
        }
    }
    best_flat
        .map(|(_, p, d)| (p, d))
        .or_else(|| polyline_midpoint(polyline))
}

/// A round badge lying on the floor on the edge's middle corner (or at its midpoint when it is
/// straight), with a chevron pointing downstream.
fn emit_badge(
    out: &mut String,
    edge: &EdgeLayout,
    polyline: &[Point],
    plates: &[(Rect, f64)],
    stroke: &str,
) {
    let Some((mid, dir)) = badge_placement(polyline, plates) else {
        return;
    };
    let mut angle = dir.y.det_atan2(dir.x).to_degrees();
    let upstream = edge.bidirectional && !edge.directed;
    if upstream && !matches!(edge.style.head, EdgeMarker::Arrow | EdgeMarker::Open) {
        angle += 180.0;
    }
    let color = escape_xml(stroke);
    // The glyph points downstream: a chevron for a plain arrow, else the edge's own head.
    let glyph = match edge.style.head {
        EdgeMarker::Arrow | EdgeMarker::Open => {
            let chevron = if edge.directed && edge.bidirectional {
                "M -6 -3.5 L -2 0 L -6 3.5 M 6 -3.5 L 2 0 L 6 3.5"
            } else if upstream {
                "M 2 -4 L -2.5 0 L 2 4"
            } else {
                "M -2 -4 L 2.5 0 L -2 4"
            };
            format!(
                r#"<path d="{chevron}" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" />"#
            )
        }
        EdgeMarker::Triangle => format!(
            r##"<path d="M -3.5 -4.5 L 4.5 0 L -3.5 4.5 z" fill="#ffffff" stroke="{color}" stroke-width="1.4" stroke-linejoin="round" />"##
        ),
        EdgeMarker::Diamond => format!(
            r##"<path d="M -5.5 0 L 0 -3.8 L 5.5 0 L 0 3.8 z" fill="#ffffff" stroke="{color}" stroke-width="1.4" stroke-linejoin="round" />"##
        ),
        EdgeMarker::DiamondFilled => format!(
            r#"<path d="M -5.5 0 L 0 -3.8 L 5.5 0 L 0 3.8 z" fill="{color}" stroke="{color}" stroke-width="1.4" stroke-linejoin="round" />"#
        ),
        EdgeMarker::Circle | EdgeMarker::One => {
            format!(r##"<circle r="3.8" fill="#ffffff" stroke="{color}" stroke-width="1.4" />"##)
        }
        EdgeMarker::CircleFilled => {
            format!(r#"<circle r="3.8" fill="{color}" stroke="{color}" stroke-width="1.4" />"#)
        }
        EdgeMarker::Box => format!(
            r##"<path d="M -3.5 -3.5 H 3.5 V 3.5 H -3.5 z" fill="#ffffff" stroke="{color}" stroke-width="1.4" />"##
        ),
        EdgeMarker::BoxFilled => format!(
            r#"<path d="M -3.5 -3.5 H 3.5 V 3.5 H -3.5 z" fill="{color}" stroke="{color}" stroke-width="1.4" />"#
        ),
        EdgeMarker::Cross => format!(
            r#"<path d="M -3.5 -3.5 L 3.5 3.5 M 3.5 -3.5 L -3.5 3.5" stroke="{color}" stroke-width="1.6" />"#
        ),
        EdgeMarker::OneRequired => {
            format!(r#"<path d="M -2 -4 V 4 M 2 -4 V 4" stroke="{color}" stroke-width="1.4" />"#)
        }
        EdgeMarker::Many | EdgeMarker::ManyRequired => format!(
            r#"<path d="M 4 -4 L -3 0 L 4 4 M -3 0 H 4" fill="none" stroke="{color}" stroke-width="1.4" />"#
        ),
        EdgeMarker::Unmarked => String::new(),
    };
    writeln!(
        out,
        r##"      <g transform="translate({:.2} {:.2}) rotate({angle:.1})"><circle r="9" fill="#ffffff" stroke="{color}" stroke-width="1.2" />{glyph}</g>"##,
        mid.x, mid.y,
    ).unwrap_or_default();
}

/// Labels lie on the floor: in front of a block's footprint, or centered for text nodes.
fn emit_floor_label(out: &mut String, node: &NodeLayout) {
    let text = clean_display_text(node.shape, &node.label);
    if text.trim().is_empty() {
        return;
    }
    let color = node.style.font_color.as_deref().unwrap_or("#1e293b");
    if is_block(node) {
        let size = node.style.font_size.unwrap_or(12.0);
        let b = node.bbox;
        // A label may run a little past its block, but not into the next one.
        let max_chars = ((b.width + LABEL_OVERHANG) / (size * CHAR_WIDTH)).floor();
        let wrapped = wrap_label(
            &text,
            (max_chars.max(8.0)).to_usize(),
            MAX_LABEL_LINES,
            MAX_LABEL_TOTAL,
        );
        // A label cut short keeps its full text as a tooltip.
        let full = wrapped.contains('…').then_some(text.as_str());
        emit_text_lines(
            out,
            node,
            &wrapped,
            Point::new(b.x + 2.0, b.bottom() + size + 4.0),
            "start",
            color,
            (full, true),
        );
    } else {
        emit_centered_floor_text(out, node, &text, color);
    }
}

/// How far a block's label may run past the block's footprint.
const LABEL_OVERHANG: f64 = 40.0;
/// Average glyph advance of label text, as a fraction of the font size.
const CHAR_WIDTH: f64 = 0.6;
/// Lines each line of a block's label wraps to before it is cut short.
const MAX_LABEL_LINES: usize = 2;
/// Lines a block's whole label may take: layouts for this view leave room for this many
/// below a container's last row, above its title band.
const MAX_LABEL_TOTAL: usize = 4;

/// `text` with every line wrapped to `max_chars`, breaking after a path or word separator
/// where there is one, and each cut short with an ellipsis after `max_lines` lines, so a
/// long name never hides the lines after it. The whole label is cut short after `max_total`
/// lines.
fn wrap_label(text: &str, max_chars: usize, max_lines: usize, max_total: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut lines: Vec<String> = Vec::new();
        let mut rest: Vec<char> = line.chars().collect();
        while rest.len() > max_chars {
            // Break after the last separator that leaves a useful first part.
            let cut = (max_chars / 3..max_chars)
                .rev()
                .find(|&i| rest.get(i).is_some_and(|c| "/-_. ,:".contains(*c)))
                .map_or(max_chars, |i| i.saturating_add(1));
            let tail = rest.split_off(cut);
            lines.push(rest.iter().collect::<String>().trim_end().to_owned());
            rest = tail;
        }
        lines.push(rest.into_iter().collect());
        ellipsize(&mut lines, max_lines, max_chars);
        out.append(&mut lines);
    }
    ellipsize(&mut out, max_total, max_chars);
    out.join("\n")
}

/// Keep the first `max_lines` of `lines`, marking the last kept one when any were dropped.
fn ellipsize(lines: &mut Vec<String>, max_lines: usize, max_chars: usize) {
    if lines.len() <= max_lines {
        return;
    }
    lines.truncate(max_lines);
    if let Some(last) = lines.last_mut() {
        let kept: String = last.chars().take(max_chars.saturating_sub(1)).collect();
        *last = format!("{}…", kept.trim_end().trim_end_matches('…'));
    }
}

/// Text centered on the node's footprint (in whatever plane the caller's transform sets up).
fn emit_centered_text(out: &mut String, node: &NodeLayout, text: &str, color: &str) {
    let size = node.style.font_size.unwrap_or(12.0);
    let lines = text.lines().count().max(1);
    let block_h = size * 1.25 * f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let c = node.bbox.center();
    let first = Point::new(c.x, c.y - block_h * 0.5 + size * 0.95);
    emit_text_lines(out, node, text, first, "middle", color, (None, false));
}

fn emit_centered_floor_text(out: &mut String, node: &NodeLayout, text: &str, color: &str) {
    let size = node.style.font_size.unwrap_or(12.0);
    let lines = text.lines().count().max(1);
    let block_h = size * 1.25 * f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let c = node.bbox.center();
    let first = Point::new(c.x, c.y - block_h * 0.5 + size * 0.95);
    emit_text_lines(out, node, text, first, "middle", color, (None, true));
}

fn emit_text_lines(
    out: &mut String,
    node: &NodeLayout,
    text: &str,
    first: Point,
    anchor: &str,
    color: &str,
    (title, halo): (Option<&str>, bool),
) {
    let size = node.style.font_size.unwrap_or(12.0);
    let weight = if node.style.bold { "700" } else { "500" };
    let line_h = size * 1.25;
    let (x, mut y) = (first.x, first.y);
    let stroke_attrs = if halo && !color.eq_ignore_ascii_case("#ffffff") {
        r##" stroke="#ffffff" stroke-width="2.6" stroke-opacity="0.86" stroke-linejoin="round" paint-order="stroke""##
    } else {
        ""
    };
    // No whitespace between the children: it would render as a trailing space on each line and
    // push a centred or end-anchored line off its anchor.
    write!(
        out,
        r#"    <text data-label-for="{}" x="{x:.2}" font-size="{size:.1}" font-weight="{weight}" fill="{}" text-anchor="{anchor}"{stroke_attrs}>"#,
        escape_xml(&node.id),
        escape_xml(color)
    ).unwrap_or_default();
    if let Some(title) = title {
        write!(out, "<title>{}</title>", escape_xml(title)).unwrap_or_default();
    }
    for line in text.lines() {
        write!(
            out,
            r#"<tspan x="{x:.2}" y="{y:.2}">{}</tspan>"#,
            escape_xml(line)
        )
        .unwrap_or_default();
        y += line_h;
    }
    out.push_str("</text>\n");
}

const EDGE_PILL_FONT_SIZE: f64 = 11.0;
const EDGE_PILL_HEIGHT: f64 = 17.0;

fn estimate_sans_width(text: &str, font_size: f64) -> f64 {
    let ems: f64 = text
        .chars()
        .map(|c| match c {
            'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '1' | '!' | '|' | '\'' | '.' | ',' | ':'
            | ';' | '/' | ' ' => 0.35,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.84,
            c if c.is_ascii_uppercase() || c.is_ascii_digit() => 0.64,
            _ => 0.56,
        })
        .sum();
    ems * font_size
}

fn edge_pill_size(text: &str) -> (f64, f64) {
    let w = (estimate_sans_width(text, EDGE_PILL_FONT_SIZE) + 11.0).max(20.0);
    (w, EDGE_PILL_HEIGHT)
}

fn emit_edge_label(out: &mut String, edge: &EdgeLayout) {
    let (Some(label), Some(pos)) = (edge.label.as_deref(), edge.label_pos) else {
        return;
    };
    let text = clean_display_text(NodeShape::Text, label);
    let Some(first) = text.lines().next().filter(|l| !l.is_empty()) else {
        return;
    };
    if edge.style.change == Some(Change::Absent) {
        return;
    }
    let (pill_w, pill_h) = edge_pill_size(first);
    let color = edge.style.font_color.as_deref().unwrap_or("#1e293b");
    let border = super::edge_stroke(edge);
    diff::with_its_owner(out, edge.style.change, |out| {
        writeln!(
            out,
            r##"    <g data-label-owner-edge="{}"><rect x="{:.2}" y="{:.2}" width="{pill_w:.2}" height="{pill_h:.2}" rx="{:.2}" fill="#ffffff" fill-opacity="0.94" stroke="{}" stroke-opacity="0.45" stroke-width="1" /><text x="{:.2}" y="{:.2}" font-size="11" font-weight="500" fill="{}" text-anchor="middle">{}</text></g>"##,
            escape_xml(&edge.id),
            pos.x - pill_w * 0.5,
            pos.y - pill_h * 0.5,
            pill_h * 0.5,
            escape_xml(border),
            pos.x,
            pos.y + 3.8,
            escape_xml(color),
            escape_xml(first)
        )
        .unwrap_or_default();
    });
}

fn floor_caption_rect(node: &NodeLayout) -> Option<Rect> {
    let text = clean_display_text(node.shape, &node.label);
    if text.trim().is_empty() {
        return None;
    }
    let size = node.style.font_size.unwrap_or(12.0);
    if is_block(node) {
        let b = node.bbox;
        let max_chars = ((b.width + LABEL_OVERHANG) / (size * CHAR_WIDTH)).floor();
        let wrapped = wrap_label(
            &text,
            (max_chars.max(8.0)).to_usize(),
            MAX_LABEL_LINES,
            MAX_LABEL_TOTAL,
        );
        let lines = wrapped.lines().count().max(1);
        let widest = wrapped
            .lines()
            .map(|l| estimate_sans_width(l, size))
            .fold(0.0_f64, f64::max);
        let h = size * 1.25 * f64::from(u32::try_from(lines).unwrap_or(u32::MAX)) + 4.0;
        Some(Rect::new(b.x, b.bottom() + 2.0, widest + 6.0, h))
    } else {
        let lines = text.lines().count().max(1);
        let widest = text
            .lines()
            .map(|l| estimate_sans_width(l, size))
            .fold(0.0_f64, f64::max);
        let h = size * 1.25 * f64::from(u32::try_from(lines).unwrap_or(u32::MAX)) + 4.0;
        let c = node.bbox.center();
        Some(Rect::new(
            c.x - widest * 0.5 - 2.0,
            c.y - h * 0.5,
            widest + 4.0,
            h,
        ))
    }
}

fn block_floor_and_height(node: &NodeLayout, options: &IsoRenderOptions) -> (Rect, f64) {
    if let Some((_, icon)) = node_icon(node, options) {
        let foot = body_rect(node, icon).unwrap_or(node.bbox);
        let h = icon.floor_extent().map_or_else(
            || block_height(node, options),
            |extent| {
                let scale = fit_scale(node.bbox, extent);
                let [_, vy, _, _] = icon.view_box;
                let [_, ay] = icon.anchor;
                let center_y = project(node.bbox.center(), 0.0).y;
                let top_y = center_y - (ay - vy) * scale;
                let back_y = project(Point::new(foot.x, foot.y), 0.0).y;
                (back_y - top_y).max(0.0)
            },
        );
        (foot, h)
    } else {
        (node.bbox, block_height(node, options))
    }
}

/// True when floor point `pt` falls inside the screen projection of `[foot.x, foot.right()] ×
/// [foot.y, foot.bottom()] × [0, h]`. Because `project((x, y), z) == project((x - z, y - z), 0)`,
/// `pt` is covered iff `foot` contains `(pt.x + z, pt.y + z)` for some `z` in `0..=h`.
fn point_in_iso_box(pt: Point, foot: Rect, h: f64) -> bool {
    let (x0, x1) = (foot.x - 2.0, foot.right() + 2.0);
    let (y0, y1) = (foot.y - 2.0, foot.bottom() + 2.0);
    let z_min = 0.0_f64.max(x0 - pt.x).max(y0 - pt.y);
    let z_max = h.min(x1 - pt.x).min(y1 - pt.y);
    z_min <= z_max
}

fn silhouette_hit_cost(pill: Rect, silhouettes: &[(Rect, f64)]) -> f64 {
    let mut cost = 0.0;
    for &(foot, h) in silhouettes {
        if h <= 0.5 {
            continue;
        }
        let mut hits = 0_u32;
        for fx in [0.0, 0.25, 0.5, 0.75, 1.0] {
            for fy in [0.0, 0.5, 1.0] {
                let pt = Point::new(pill.x + pill.width * fx, pill.y + pill.height * fy);
                if point_in_iso_box(pt, foot, h) {
                    hits = hits.saturating_add(1);
                }
            }
        }
        if hits > 0 {
            cost += 1_200.0 + 1_800.0 * (f64::from(hits) / 15.0);
        }
    }
    cost
}

fn seg_hits_rect(a: Point, b: Point, r: Rect) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, a.x - r.x),
        (dx, r.right() - a.x),
        (-dy, a.y - r.y),
        (dy, r.bottom() - a.y),
    ] {
        if p.abs() <= 1e-9 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

struct IsoLabelObstacles {
    badges: Vec<Rect>,
    captions: Vec<Rect>,
    silhouettes: Vec<(Rect, f64)>,
    ribbons: Vec<Rect>,
    walls: Vec<Rect>,
    zones: Vec<Rect>,
    plates: Vec<(Rect, f64)>,
    edge_polys: Vec<Vec<Point>>,
    edge_segs: Vec<Vec<(Point, Point)>>,
}

impl IsoLabelObstacles {
    fn collect(
        edges: &[EdgeLayout],
        layout: &LayoutResult,
        options: &IsoRenderOptions,
        use_plates: bool,
    ) -> Self {
        let captions = layout
            .nodes
            .iter()
            .filter(|n| !n.is_container)
            .filter(|node| {
                let named = node_icon(node, options).is_some_and(|(_, icon)| icon.named);
                !named && (!is_block(node) || has_icon(node, options))
            })
            .filter_map(floor_caption_rect)
            .collect();

        let silhouettes = layout
            .nodes
            .iter()
            .filter(|n| is_block(n))
            .map(|n| block_floor_and_height(n, options))
            .collect();

        let mut ribbons = Vec::new();
        let mut walls = Vec::new();
        let mut zones = Vec::new();
        let mut plates = Vec::new();
        for zone in layout.nodes.iter().filter(|n| n.is_container) {
            let b = zone.bbox;
            zones.push(b);
            let label = clean_display_text(NodeShape::Text, &zone.label);
            let has_title = label.lines().next().is_some_and(|t| !t.is_empty());
            let is_chassis = zone
                .style
                .icon
                .as_ref()
                .is_some_and(|k| options.plates.contains_key(k))
                && zone.style.elevation.is_some_and(|h| h > 0.0);
            if has_title && !is_chassis {
                let band = BAND.min(b.height);
                ribbons.push(Rect::new(b.x, b.bottom() - band, b.width, band));
            }
            if use_plates && let Some(h) = zone.style.elevation.filter(|h| *h > 0.0) {
                plates.push((b, h));
                walls.push(Rect::new(b.right(), b.y, h, b.height + h));
                walls.push(Rect::new(b.x, b.bottom(), b.width + h, h));
            }
        }

        let edge_polys: Vec<Vec<Point>> = edges
            .iter()
            .map(|e| rise_over_plates(e, &[], &plates, layout, options).0)
            .collect();

        let badges = edges
            .iter()
            .zip(&edge_polys)
            .filter(|(e, _)| e.directed || e.bidirectional)
            .filter_map(|(_, poly)| {
                let (mid, _) = badge_placement(poly, &plates)?;
                Some(Rect::new(mid.x - 9.5, mid.y - 9.5, 19.0, 19.0))
            })
            .collect();

        let edge_segs = edge_polys
            .iter()
            .map(|pts| {
                pts.windows(2)
                    .filter_map(|w| Some((*w.first()?, *w.get(1)?)))
                    .collect()
            })
            .collect();

        Self {
            badges,
            captions,
            silhouettes,
            ribbons,
            walls,
            zones,
            plates,
            edge_polys,
            edge_segs,
        }
    }

    fn penalty(
        &self,
        pill: Rect,
        edge_idx: usize,
        own_poly: &[Point],
        on_wire: bool,
        placed: &[Rect],
    ) -> f64 {
        let pad =
            |r: Rect, m: f64| Rect::new(r.x - m, r.y - m, r.width + 2.0 * m, r.height + 2.0 * m);
        let mut cost = 0.0;
        for &(foot, _) in &self.silhouettes {
            if pill.overlaps_with_margin(foot, 2.0) {
                cost += 5_000.0;
            }
        }
        for p in placed {
            if pill.overlaps_with_margin(*p, 3.0) {
                cost += 4_500.0;
            }
        }
        for c in &self.captions {
            if pill.overlaps_with_margin(*c, 2.0) {
                cost += 3_500.0;
            }
        }
        for b in &self.badges {
            if pill.overlaps_with_margin(*b, 2.0) {
                cost += 2_800.0;
            }
        }
        let padded_other = pad(pill, 2.0);
        for (oi, segs) in self.edge_segs.iter().enumerate() {
            if oi == edge_idx {
                continue;
            }
            if segs.iter().any(|&(a, b)| seg_hits_rect(a, b, padded_other)) {
                cost += 2_000.0;
            }
        }
        if !on_wire {
            let padded_own = pad(pill, 1.0);
            for w in own_poly.windows(2) {
                if let (Some(&a), Some(&b)) = (w.first(), w.get(1))
                    && seg_hits_rect(a, b, padded_own)
                {
                    cost += 600.0;
                }
            }
        }
        cost += silhouette_hit_cost(pill, &self.silhouettes);
        for r in &self.ribbons {
            if pill.overlaps_with_margin(*r, 2.0) {
                cost += 1_300.0;
            }
        }
        for w in &self.walls {
            if pill.overlaps_with_margin(*w, 0.0) {
                cost += 550.0;
            }
        }
        for &z in &self.zones {
            let inside = pill.x >= z.x + 2.0
                && pill.right() <= z.right() - 2.0
                && pill.y >= z.y + 2.0
                && pill.bottom() <= z.bottom() - 2.0;
            if !inside && pill.overlaps_with_margin(z, 1.0) {
                cost += 400.0;
            }
        }
        cost
    }
}

fn build_iso_pill_candidates(
    poly: &[Point],
    plates: &[(Rect, f64)],
    pill_w: f64,
    pill_h: f64,
) -> Vec<(Point, f64, bool)> {
    let collect_segs = |skip_walls: bool| -> Vec<(Point, Point, f64)> {
        poly.windows(2)
            .filter_map(|w| {
                let (a, b) = (*w.first()?, *w.get(1)?);
                if skip_walls && is_plate_wall_segment(a, b, plates) {
                    return None;
                }
                let len = a.distance(b);
                (len >= 12.0).then_some((a, b, len))
            })
            .collect()
    };
    let mut segs = collect_segs(true);
    if segs.is_empty() {
        segs = collect_segs(false);
    }
    let max_len = segs.iter().map(|s| s.2).fold(1.0_f64, f64::max);
    let mut cands = Vec::new();
    for (a, b, len) in segs {
        let len_cost = (1.0 - (len / max_len).min(1.0)) * 22.0;
        let horiz = (a.y - b.y).abs() < 0.05;
        let vert = (a.x - b.x).abs() < 0.05;
        for t in [0.5_f64, 0.43, 0.57, 0.35, 0.65, 0.27, 0.73, 0.18, 0.82] {
            let anchor = Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            let base = len_cost + (t - 0.5).abs() * 14.0;
            if horiz {
                let off1 = pill_h * 0.5 + 4.0;
                let off2 = pill_h * 0.5 + 13.0;
                cands.push((Point::new(anchor.x, anchor.y - off1), base, false));
                cands.push((Point::new(anchor.x, anchor.y + off1), base + 0.5, false));
                cands.push((Point::new(anchor.x, anchor.y - off2), base + 5.0, false));
                cands.push((Point::new(anchor.x, anchor.y + off2), base + 5.5, false));
            } else if vert {
                let off1 = pill_w * 0.5 + 4.5;
                let off2 = pill_w * 0.5 + 13.0;
                cands.push((Point::new(anchor.x + off1, anchor.y), base, false));
                cands.push((Point::new(anchor.x - off1, anchor.y), base + 0.5, false));
                cands.push((Point::new(anchor.x + off2, anchor.y), base + 5.0, false));
                cands.push((Point::new(anchor.x - off2, anchor.y), base + 5.5, false));
            } else {
                let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
                let (px, py) = (-uy, ux);
                let diag = (pill_w * pill_w + pill_h * pill_h).sqrt() * 0.38;
                for (off, extra) in [(diag + 4.5, 2.0), (diag + 12.5, 6.0)] {
                    cands.push((
                        Point::new(anchor.x + px * off, anchor.y + py * off),
                        base + extra,
                        false,
                    ));
                    cands.push((
                        Point::new(anchor.x - px * off, anchor.y - py * off),
                        base + extra + 0.5,
                        false,
                    ));
                }
            }
            cands.push((anchor, base + 24.0, true));
        }
    }
    cands
}

fn place_iso_edge_labels(
    edges: &mut [EdgeLayout],
    layout: &LayoutResult,
    options: &IsoRenderOptions,
) -> Vec<Rect> {
    place_iso_edge_labels_for(edges, layout, options, true)
}

/// Re-place edge label centers on the isometric floor after `reach_bodies`, avoiding direction
/// chevron circles, hanging node captions, 3D block screen silhouettes, container title ribbons,
/// and dark elevated plate walls.
fn place_iso_edge_labels_for(
    edges: &mut [EdgeLayout],
    layout: &LayoutResult,
    options: &IsoRenderOptions,
    use_plates: bool,
) -> Vec<Rect> {
    if !edges
        .iter()
        .any(|e| e.label.as_deref().is_some_and(|l| !l.trim().is_empty()))
    {
        return Vec::new();
    }
    let obs = IsoLabelObstacles::collect(edges, layout, options, use_plates);
    let mut placed: Vec<Rect> = Vec::new();
    for (edge_idx, edge) in edges.iter_mut().enumerate() {
        let Some(raw) = edge.label.as_deref() else {
            continue;
        };
        let text = clean_display_text(NodeShape::Text, raw);
        let Some(first) = text.lines().next().filter(|l| !l.is_empty()) else {
            continue;
        };
        let (pill_w, pill_h) = edge_pill_size(first);
        let poly = obs
            .edge_polys
            .get(edge_idx)
            .map_or(edge.polyline.as_slice(), Vec::as_slice);
        let mut cands = build_iso_pill_candidates(poly, &obs.plates, pill_w, pill_h);
        if let Some(existing) = edge.label_pos {
            cands.push((existing, 8.0, false));
        }
        if cands.is_empty()
            && let Some((mid, _)) = badge_placement(poly, &obs.plates)
        {
            cands.push((mid, 0.0, true));
        }
        let mut best = edge
            .label_pos
            .or_else(|| cands.first().map(|c| c.0))
            .unwrap_or_default();
        let mut best_score = f64::INFINITY;
        for (pt, pref, on_wire) in cands {
            let pill = Rect::new(pt.x - pill_w * 0.5, pt.y - pill_h * 0.5, pill_w, pill_h);
            let score = pref + obs.penalty(pill, edge_idx, poly, on_wire, &placed);
            if score < best_score {
                best_score = score;
                best = pt;
            }
        }
        edge.label_pos = Some(best);
        placed.push(Rect::new(
            best.x - pill_w * 0.5,
            best.y - pill_h * 0.5,
            pill_w,
            pill_h,
        ));
    }
    placed
}

// Block pass (screen coordinates).

fn node_icon<'a>(
    node: &NodeLayout,
    options: &'a IsoRenderOptions,
) -> Option<(&'a str, &'a IsoIcon)> {
    let (key, icon) = options.icons.get_key_value(node.style.icon.as_ref()?)?;
    Some((key.as_str(), icon))
}

fn emit_block(
    out: &mut String,
    node: &NodeLayout,
    options: &IsoRenderOptions,
    symbols: &Symbols,
    node_motion: &NodeMotion,
    bounds: &mut Bounds,
) {
    writeln!(
        out,
        r#"    <g data-node-id="{}"{}{}>"#,
        escape_xml(&node.id),
        node_motion.group_attr,
        diff::attrs(node.style.change)
    )
    .unwrap_or_default();
    let pad = emit_change_pad(out, node, View::Isometric);
    if let Some((key, icon)) = node_icon(node, options) {
        if let (Some(dash), Some(_)) = (
            node.style.stroke_dash,
            node.style.opacity.filter(|o| *o < 1.0),
        ) {
            // A dashed ghost is a placeholder: outline the floor it would stand on.
            let floor = body_rect(node, icon).unwrap_or(node.bbox);
            let corners = [
                Point::new(floor.x, floor.y),
                Point::new(floor.x + floor.width, floor.y),
                Point::new(floor.x + floor.width, floor.y + floor.height),
                Point::new(floor.x, floor.y + floor.height),
            ]
            .map(|p| {
                let q = project(p, 0.0);
                format!("{:.2},{:.2}", q.x, q.y)
            });
            writeln!(
                out,
                r#"      <polygon points="{}" fill="none" stroke="{}" stroke-width="1.2" stroke-dasharray="{dash:.1}" />"#,
                corners.join(" "),
                escape_xml(node.style.stroke.as_deref().unwrap_or("#757575"))
            ).unwrap_or_default();
        }
        let ghost = ghost_open(out, node);
        emit_icon(
            out,
            node.bbox,
            icon,
            symbols.id(key, node_motion.light.as_ref()),
            bounds,
        );
        emit_members(out, node, icon, View::Isometric);
        if ghost {
            out.push_str("      </g>\n");
        }
    } else {
        emit_prism(out, node, block_height(node, options), bounds);
    }
    if let Some(at) = pad {
        diff::emit_badge(out, at, node.style.change);
    }
    out.push_str("    </g>\n");
}

/// An icon member placed on the floor plan: its footprint in layout coordinates and the
/// heights of its bottom and top.
struct MemberBox<'a> {
    member: &'a IconMember,
    rect: Rect,
    bottom: f64,
    top: f64,
}

/// Where the icon's floor units land on the floor plan: the scale and the footprint's back
/// corner. The same fit as `emit_icon`: the footprint's center on the node's, uniformly scaled.
fn icon_frame(node: &NodeLayout, icon: &IsoIcon) -> Option<(f64, Point)> {
    let extent = icon.floor_extent()?;
    let scale = fit_scale(node.bbox, extent);
    let c = node.bbox.center();
    let [fx, fy] = extent;
    Some((
        scale,
        Point::new(c.x - fx * scale * 0.5, c.y - fy * scale * 0.5),
    ))
}

/// The floor outline the icon's drawing stands on, in layout coordinates.
fn body_rect(node: &NodeLayout, icon: &IsoIcon) -> Option<Rect> {
    let [x, y, w, d] = icon.body?;
    let (scale, origin) = icon_frame(node, icon)?;
    Some(Rect::new(
        origin.x + x * scale,
        origin.y + y * scale,
        w * scale,
        d * scale,
    ))
}

/// Carry each edge end that stops short of its icon's body on along its last segment until it
/// meets the body, so edges reach what is drawn instead of empty reserved floor.
fn reach_bodies(edges: &mut [EdgeLayout], layout: &LayoutResult, options: &IsoRenderOptions) {
    if !options.icons.values().any(|icon| icon.body.is_some()) {
        return;
    }
    let node = |id: &str| layout.nodes.iter().find(|n| n.id == id);
    let body = |id: &str| {
        let node = node(id).filter(|n| !n.is_container)?;
        body_rect(node, node_icon(node, options)?.1)
    };
    for edge in edges {
        let (source, target) = (body(&edge.source.node_id), body(&edge.target.node_id));
        if source.is_none() && target.is_none() {
            continue;
        }
        if let ([s, t], Some(sn), Some(tn)) = (
            edge.polyline.as_slice(),
            node(&edge.source.node_id),
            node(&edge.target.node_id),
        ) {
            // What each end may stand on: the body, or the plain node's own box.
            let (sr, tr) = (source.unwrap_or(sn.bbox), target.unwrap_or(tn.bbox));
            if let Some(line) = straighten(*s, *t, sr, tr) {
                edge.polyline = line;
            }
        }
        let n = edge.polyline.len();
        if n < 2 {
            continue;
        }
        // (body, end index, the point before it, the point before that)
        let ends = [
            (body(&edge.source.node_id), 0, 1, 2),
            (
                body(&edge.target.node_id),
                n.saturating_sub(1),
                n.saturating_sub(2),
                n.wrapping_sub(3),
            ),
        ];
        for (rect, end, before, corner) in ends {
            if let Some(rect) = rect {
                reach(&mut edge.polyline, rect, [end, before, corner]);
            }
        }
    }
}

/// A straight, axis-aligned edge from `s` to `t` whose ends stand on `sr` and `tr`, moved
/// sideways so both ends meet them, or bent into a dogleg when no one line meets both.
/// Returns `None` when the edge already meets both, or is not axis-aligned.
fn straighten(s: Point, t: Point, sr: Rect, tr: Rect) -> Option<Vec<Point>> {
    // Work along `x` for horizontal edges; swap coordinates for vertical ones.
    let horizontal = (s.y - t.y).abs() < 1e-9;
    if !horizontal && (s.x - t.x).abs() >= 1e-9 {
        return None;
    }
    let flip = |p: Point| if horizontal { p } else { Point::new(p.y, p.x) };
    let across = |r: Rect| {
        let (lo, hi) = if horizontal {
            (r.y, r.bottom())
        } else {
            (r.x, r.right())
        };
        let margin = ((hi - lo) * 0.15).min(12.0);
        (lo + margin, hi - margin)
    };
    let (s, t) = (flip(s), flip(t));
    let ((s_lo, s_hi), (t_lo, t_hi)) = (across(sr), across(tr));
    let y = s.y;
    if (s_lo..=s_hi).contains(&y) && (t_lo..=t_hi).contains(&y) {
        return None;
    }
    let (lo, hi) = (s_lo.max(t_lo), s_hi.min(t_hi));
    let line = if lo <= hi {
        let y = y.clamp(lo, hi);
        vec![Point::new(s.x, y), Point::new(t.x, y)]
    } else {
        let (sy, ty) = (y.clamp(s_lo, s_hi), y.clamp(t_lo, t_hi));
        let mx = f64::midpoint(s.x, t.x);
        vec![
            Point::new(s.x, sy),
            Point::new(mx, sy),
            Point::new(mx, ty),
            Point::new(t.x, ty),
        ]
    };
    Some(line.into_iter().map(flip).collect())
}

/// Carry the polyline end at `end` on along its last segment into `rect`. When that misses
/// `rect` and the segment before is perpendicular, first slide the last segment sideways (by
/// moving its two points along the segment before) until it lines up with `rect`.
fn reach(polyline: &mut [Point], rect: Rect, [end, before, corner]: [usize; 3]) {
    let (Some(&p), Some(&q)) = (polyline.get(end), polyline.get(before)) else {
        return;
    };
    let dir = Point::new(p.x - q.x, p.y - q.y);
    let mut target = ray_into(p, dir, rect);
    if target.is_none()
        && !inside(p, rect)
        && let Some(&r) = polyline.get(corner)
    {
        let margin = |extent: f64| (extent * 0.15).min(12.0);
        let horizontal = dir.y.abs() < 1e-9 && (q.x - r.x).abs() < 1e-9;
        let vertical = dir.x.abs() < 1e-9 && (q.y - r.y).abs() < 1e-9;
        let shifted = if horizontal {
            let y = p.y.clamp(
                rect.y + margin(rect.height),
                rect.bottom() - margin(rect.height),
            );
            Some((Point::new(p.x, y), Point::new(q.x, y)))
        } else if vertical {
            let x = p.x.clamp(
                rect.x + margin(rect.width),
                rect.right() - margin(rect.width),
            );
            Some((Point::new(x, p.y), Point::new(x, q.y)))
        } else {
            None
        };
        if let Some((p2, q2)) = shifted {
            if let Some(slot) = polyline.get_mut(before) {
                *slot = q2;
            }
            target = ray_into(p2, dir, rect).or_else(|| Some(p2).filter(|p| inside(*p, rect)));
        }
    }
    if let (Some(hit), Some(slot)) = (target, polyline.get_mut(end)) {
        *slot = hit;
    }
}

fn inside(p: Point, rect: Rect) -> bool {
    let eps = 1e-6;
    p.x >= rect.x - eps
        && p.x <= rect.right() + eps
        && p.y >= rect.y - eps
        && p.y <= rect.bottom() + eps
}

/// Where the ray from `p` along `dir` first meets `rect`, if `p` is outside it.
fn ray_into(p: Point, dir: Point, rect: Rect) -> Option<Point> {
    let eps = 1e-9;
    if inside(p, rect) {
        return None;
    }
    let mut enter = 0.0_f64;
    let mut leave = f64::INFINITY;
    for (origin, d, lo, hi) in [
        (p.x, dir.x, rect.x, rect.right()),
        (p.y, dir.y, rect.y, rect.bottom()),
    ] {
        if d.abs() < eps {
            if origin < lo || origin > hi {
                return None;
            }
        } else {
            let (a, b) = ((lo - origin) / d, (hi - origin) / d);
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
    }
    (enter <= leave && enter > 0.0).then(|| Point::new(p.x + dir.x * enter, p.y + dir.y * enter))
}

fn member_boxes<'a>(node: &NodeLayout, icon: &'a IsoIcon) -> Vec<MemberBox<'a>> {
    let Some((scale, Point { x: ox, y: oy })) = icon_frame(node, icon) else {
        return Vec::new();
    };
    icon.members
        .iter()
        .map(|m| MemberBox {
            member: m,
            rect: Rect::new(
                ox + m.x * scale,
                oy + m.y * scale,
                m.width * scale,
                m.depth * scale,
            ),
            bottom: m.z * scale,
            top: (m.z + m.height) * scale,
        })
        .collect()
}

/// One hover target per icon member, labelled with the member's ID.
fn emit_members(out: &mut String, node: &NodeLayout, icon: &IsoIcon, view: View) {
    let boxes = member_boxes(node, icon);
    for b in &boxes {
        let r = b.rect;
        let outline: Vec<Point> = match view {
            // The box's silhouette: top back, top right, bottom right, bottom front, bottom left,
            // top left.
            View::Isometric => vec![
                project(Point::new(r.x, r.y), b.top),
                project(Point::new(r.right(), r.y), b.top),
                project(Point::new(r.right(), r.y), b.bottom),
                project(Point::new(r.right(), r.bottom()), b.bottom),
                project(Point::new(r.x, r.bottom()), b.bottom),
                project(Point::new(r.x, r.bottom()), b.top),
            ],
            View::Plan => vec![
                Point::new(r.x, r.y),
                Point::new(r.right(), r.y),
                Point::new(r.right(), r.bottom()),
                Point::new(r.x, r.bottom()),
            ],
        };
        let points: Vec<String> = outline
            .iter()
            .map(|p| format!("{:.2},{:.2}", p.x, p.y))
            .collect();
        writeln!(
            out,
            r##"      <g data-node-id="{}" data-member-of="{}"><title>{}</title><polygon points="{}" fill="#000" fill-opacity="0" /></g>"##,
            escape_xml(&b.member.id),
            escape_xml(&node.id),
            escape_xml(&b.member.label),
            points.join(" "),
        ).unwrap_or_default();
    }
}

/// Scale that fits a `fx × fy` footprint inside `cell`, preserving its proportions.
fn fit_scale(cell: Rect, [fx, fy]: [f64; 2]) -> f64 {
    (cell.width / fx).min(cell.height / fy)
}

fn emit_icon(
    out: &mut String,
    cell: Rect,
    icon: &IsoIcon,
    symbol: Option<&str>,
    bounds: &mut Bounds,
) {
    let [vx, vy, vw, vh] = icon.view_box;
    let [ax, ay] = icon.anchor;
    let Some(extent) = icon.floor_extent() else {
        return;
    };
    // Fit the icon's footprint inside the node's, centered on it.
    let scale = fit_scale(cell, extent);
    let center = project(cell.center(), 0.0);
    let x = center.x - (ax - vx) * scale;
    let y = center.y - (ay - vy) * scale;
    let (w, h) = (vw * scale, vh * scale);
    bounds.add(Point::new(x, y));
    bounds.add(Point::new(x + w, y + h));
    emit_picture(out, symbol, &icon.href, (x, y, w, h));
}

/// A block seen from above: its icon's plan drawing, or its footprint with the label inside.
fn emit_tile(
    out: &mut String,
    node: &NodeLayout,
    options: &IsoRenderOptions,
    symbols: &Symbols,
    node_motion: &NodeMotion,
) {
    writeln!(
        out,
        r#"    <g data-node-id="{}"{}{}>"#,
        escape_xml(&node.id),
        node_motion.group_attr,
        diff::attrs(node.style.change)
    )
    .unwrap_or_default();
    let pad = emit_change_pad(out, node, View::Plan);
    let icon =
        node_icon(node, options).and_then(|(key, icon)| Some((key, icon, icon.floor_extent()?)));
    if let Some((key, icon, extent)) = icon {
        let ghost = ghost_open(out, node);
        let scale = fit_scale(node.bbox, extent);
        let [fx, fy] = extent;
        let (w, h) = (fx * scale, fy * scale);
        let c = node.bbox.center();
        let place = (c.x - w * 0.5, c.y - h * 0.5, w, h);
        if let Some(id) = symbols.id(key, node_motion.light.as_ref()) {
            emit_picture(out, Some(id), "", place);
        } else {
            // No plan drawing: show the isometric artwork inside a plain footprint tile.
            emit_flat_tile(out, node, false);
            let [_, _, vw, vh] = icon.view_box;
            let fit = (w / vw).min(h / vh) * 0.9;
            let (iw, ih) = (vw * fit, vh * fit);
            emit_picture(
                out,
                None,
                &icon.href,
                (c.x - iw * 0.5, c.y - ih * 0.5, iw, ih),
            );
        }
        emit_members(out, node, icon, View::Plan);
        if ghost {
            out.push_str("      </g>\n");
        }
    } else {
        emit_flat_tile(out, node, true);
    }
    if let Some(at) = pad {
        diff::emit_badge(out, at, node.style.change);
    }
    out.push_str("    </g>\n");
}

/// The badge of a changed container, on its right corner.
fn emit_zone_change(out: &mut String, zone: &NodeLayout, view: View) {
    let corner = Point::new(zone.bbox.right(), zone.bbox.y);
    let at = match view {
        View::Isometric => project(corner, 0.0),
        View::Plan => corner,
    };
    diff::with_its_owner(out, zone.style.change, |out| {
        diff::emit_badge(out, at, zone.style.change);
    });
}

/// The patch of floor marking what happened to a block, under it: artwork keeps its own colours,
/// so this is what shows a change. Returns where the change's badge goes, on the patch's right
/// corner.
fn emit_change_pad(out: &mut String, node: &NodeLayout, view: View) -> Option<Point> {
    const MARGIN: f64 = 8.0;
    let change = node.style.change?;
    let (stroke, _) = diff::colors(change)?;
    let b = node.bbox.expand(MARGIN);
    let place = |p: Point| match view {
        View::Isometric => project(p, 0.0),
        View::Plan => p,
    };
    let points = [
        Point::new(b.x, b.y),
        Point::new(b.right(), b.y),
        Point::new(b.right(), b.bottom()),
        Point::new(b.x, b.bottom()),
    ]
    .map(|p| {
        let q = place(p);
        format!("{:.2},{:.2}", q.x, q.y)
    });
    let dash = if change == Change::Removed {
        r#" stroke-dasharray="6""#
    } else {
        ""
    };
    writeln!(
        out,
        r#"      <polygon data-diff-pad="true" points="{}" fill="{stroke}" fill-opacity="0.2" stroke="{stroke}" stroke-width="2.5"{dash} />"#,
        points.join(" ")
    ).unwrap_or_default();
    Some(place(Point::new(b.right(), b.y)))
}

/// Open a see-through group for a node whose style sets an opacity below 1 (a ghost of
/// something that is referenced but not there); returns whether a group was opened.
fn ghost_open(out: &mut String, node: &NodeLayout) -> bool {
    let Some(opacity) = node.style.opacity.filter(|o| *o < 1.0) else {
        return false;
    };
    writeln!(out, r#"      <g opacity="{:.2}">"#, opacity.clamp(0.0, 1.0)).unwrap_or_default();
    true
}

fn emit_flat_tile(out: &mut String, node: &NodeLayout, label: bool) {
    let fill = node.style.fill.as_deref().unwrap_or("#e2e8f0");
    let sw = node.style.stroke_width.unwrap_or(1.0);
    emit_polygon(
        out,
        &footprint(node),
        &shade(fill, 1.0),
        &shade(fill, 0.55),
        sw,
    );
    let text = clean_display_text(node.shape, &node.label);
    if label && !text.trim().is_empty() {
        let color = node
            .style
            .font_color
            .clone()
            .unwrap_or_else(|| contrast_text(fill).to_owned());
        emit_centered_text(out, node, &text, &color);
    }
}

/// Footprint outline on the floor (either winding order).
fn footprint(node: &NodeLayout) -> Vec<Point> {
    let b = node.bbox;
    if let Some(points) = polygon_points(node.shape, b) {
        return points;
    }
    if matches!(
        node.shape,
        NodeShape::Circle | NodeShape::Oval | NodeShape::Cylinder | NodeShape::StoredData
    ) {
        let c = b.center();
        let (rx, ry) = if node.shape == NodeShape::Circle {
            let r = b.width.min(b.height) * 0.5;
            (r, r)
        } else {
            (b.width * 0.5, b.height * 0.5)
        };
        return (0..ROUND_FACETS)
            .map(|i| {
                let t = std::f64::consts::TAU * f64::from(i) / f64::from(ROUND_FACETS);
                Point::new(c.x + rx * t.det_cos(), c.y + ry * t.det_sin())
            })
            .collect();
    }
    vec![
        Point::new(b.x, b.y),
        Point::new(b.right(), b.y),
        Point::new(b.right(), b.bottom()),
        Point::new(b.x, b.bottom()),
    ]
}

fn emit_prism(out: &mut String, node: &NodeLayout, height: f64, bounds: &mut Bounds) {
    let floor = footprint(node);
    if floor.len() < 3 {
        return;
    }
    let fill = node.style.fill.as_deref().unwrap_or("#e2e8f0");
    let round = floor.len() > 8;
    let edge_color = shade(fill, 0.55);
    let sw = node.style.stroke_width.unwrap_or(1.0);
    // Signed area (y down): positive means the outline runs clockwise on screen.
    let area: f64 = floor
        .iter()
        .zip(floor.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    let orient = if area >= 0.0 { 1.0 } else { -1.0 };

    for (a, b) in floor.iter().zip(floor.iter().cycle().skip(1)) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.det_hypot(dy);
        if len <= f64::EPSILON {
            continue;
        }
        // Outward normal of the edge a→b.
        let (nx, ny) = (orient * dy / len, -orient * dx / len);
        if nx + ny <= 1e-9 {
            continue; // faces away from the viewer
        }
        let quad = [
            project(*a, 0.0),
            project(*b, 0.0),
            project(*b, height),
            project(*a, height),
        ];
        let tone = shade(fill, 0.68 + 0.17 * ny);
        let outline = if round {
            tone.clone()
        } else {
            edge_color.clone()
        };
        let outline_w = if round { 0.6 } else { sw };
        emit_polygon(out, &quad, &tone, &outline, outline_w);
    }

    let top: Vec<Point> = floor.iter().map(|p| project(*p, height)).collect();
    for p in &top {
        bounds.add(*p);
    }
    emit_polygon(out, &top, &shade(fill, 1.0), &edge_color, sw);

    let text = clean_display_text(node.shape, &node.label);
    if !text.trim().is_empty() {
        let color = node
            .style
            .font_color
            .clone()
            .unwrap_or_else(|| contrast_text(fill).to_owned());
        // Lift the floor projection to the top face so the label lies on it.
        writeln!(
            out,
            r#"      <g transform="matrix({COS:.6} {SIN:.6} {:.6} {SIN:.6} 0 {:.2})">"#,
            -COS, -height
        )
        .unwrap_or_default();
        emit_centered_text(out, node, &text, &color);
        out.push_str("      </g>\n");
    }
}

/// Dark or light label color for text drawn on `fill`.
fn contrast_text(fill: &str) -> &'static str {
    let hex = shade(fill, 1.0);
    let channel = |i: usize| {
        hex.get(i..i.saturating_add(2))
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .map_or(0.0, f64::from)
    };
    if !hex.starts_with('#') || hex.len() != 7 {
        return "#1e293b";
    }
    let luma = 0.299 * channel(1) + 0.587 * channel(3) + 0.114 * channel(5);
    if luma < 150.0 { "#ffffff" } else { "#1e293b" }
}

fn emit_polygon(out: &mut String, points: &[Point], fill: &str, stroke: &str, sw: f64) {
    let mut d = String::new();
    for (i, p) in points.iter().enumerate() {
        write!(
            d,
            "{}{:.2} {:.2} ",
            if i == 0 { "M " } else { "L " },
            p.x,
            p.y
        )
        .unwrap_or_default();
    }
    d.push('Z');
    writeln!(
        out,
        r#"      <path d="{d}" fill="{}" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round" />"#,
        escape_xml(fill),
        escape_xml(stroke)
    ).unwrap_or_default();
}

/// Scale a `#rgb` / `#rrggbb` color's channels by `factor` (`1.0` = unchanged). Colors that are
/// not hex are returned as-is, so named CSS colors still render (unshaded).
fn shade(color: &str, factor: f64) -> String {
    let hex = color.trim().trim_start_matches('#');
    let expanded: String = if hex.len() == 3 {
        hex.chars().flat_map(|c| [c, c]).collect()
    } else {
        hex.to_owned()
    };
    if !color.trim().starts_with('#') || expanded.len() != 6 {
        return color.to_owned();
    }
    let channel = |i: usize| {
        expanded
            .get(i..i.saturating_add(2))
            .and_then(|s| u8::from_str_radix(s, 16).ok())
    };
    let (Some(r), Some(g), Some(b)) = (channel(0), channel(2), channel(4)) else {
        return color.to_owned();
    };
    let scale = |c: u8| {
        let v = (f64::from(c) * factor).round().clamp(0.0, 255.0);
        // Clamped to the u8 range above.
        v.to_u8()
    };
    format!("#{:02x}{:02x}{:02x}", scale(r), scale(g), scale(b))
}

#[derive(Debug, Clone, Copy)]
struct SwitchFrame {
    progress: f64,
    iso_opacity: f64,
    plan_opacity: f64,
}

fn switch_layer_attrs(
    clock: Option<Clock>,
) -> (SwitchFrame, &'static str, &'static str, String, String) {
    let Some(clock) = clock else {
        let frame = SwitchFrame {
            progress: 0.0,
            iso_opacity: 1.0,
            plan_opacity: 0.0,
        };
        return (
            frame,
            r#" class="gl-sw-floor""#,
            r#" class="gl-sw-blocks""#,
            r#" class="gl-sw-iso""#.to_owned(),
            r#" class="gl-sw-plan" opacity="0""#.to_owned(),
        );
    };
    let frame = switch_frame(clock);
    (
        frame,
        "",
        "",
        format!(r#" opacity="{:.3}""#, frame.iso_opacity),
        format!(r#" opacity="{:.3}""#, frame.plan_opacity),
    )
}

fn switch_frame(clock: Clock) -> SwitchFrame {
    let period = clock.loop_secs.max(1e-6);
    let raw = (clock.at / period).rem_euclid(1.0);
    let u = if 1.0 - raw < 1e-9 { 0.0 } else { raw };
    if u <= 0.22 || u >= 0.97 {
        SwitchFrame {
            progress: 0.0,
            iso_opacity: 1.0,
            plan_opacity: 0.0,
        }
    } else if u < 0.47 {
        SwitchFrame {
            progress: ease_in_out((u - 0.22) / 0.25),
            iso_opacity: if u < 0.44 {
                1.0 - ease_in_out((u - 0.22) / 0.22)
            } else {
                0.0
            },
            plan_opacity: if u > 0.25 {
                ease_in_out((u - 0.25) / 0.22)
            } else {
                0.0
            },
        }
    } else if u <= 0.72 {
        SwitchFrame {
            progress: 1.0,
            iso_opacity: 0.0,
            plan_opacity: 1.0,
        }
    } else {
        SwitchFrame {
            progress: 1.0 - ease_in_out((u - 0.72) / 0.25),
            plan_opacity: if u < 0.94 {
                1.0 - ease_in_out((u - 0.72) / 0.22)
            } else {
                0.0
            },
            iso_opacity: if u > 0.75 {
                ease_in_out((u - 0.75) / 0.22)
            } else {
                0.0
            },
        }
    }
}

/// CSS `cubic-bezier(0.4, 0, 0.2, 1)` eased progress for `x` in `[0, 1]`.
fn ease_in_out(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bezier = |s: f64, p1: f64, p2: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = f64::midpoint(lo, hi);
        if bezier(mid, 0.4, 0.2) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier(f64::midpoint(lo, hi), 0.0, 1.0)
}

/// Floor transform `M(p)` and relative isometric-block transform `B(p)` pivoting around `center`.
fn switch_matrices(center: Point, progress: f64) -> ([f64; 6], [f64; 6]) {
    let p = progress.clamp(0.0, 1.0);
    let iso_horiz = SQRT_2 * COS;
    let iso_vert = SQRT_2 * SIN;
    let sx = iso_horiz + (1.0 - iso_horiz) * p;
    let sy = iso_vert + (1.0 - iso_vert) * p;

    let theta = (1.0 - p) * FRAC_PI_4;
    let (ct, st) = (theta.det_cos(), theta.det_sin());
    let fa = sx * ct;
    let fb = sy * st;
    let fc = -sx * st;
    let fd = sy * ct;
    let floor = [
        fa,
        fb,
        fc,
        fd,
        center.x - (fa * center.x + fc * center.y),
        center.y - (fb * center.x + fd * center.y),
    ];

    let phi = -p * FRAC_PI_4;
    let (cp, sp) = (phi.det_cos(), phi.det_sin());
    let inv_horiz = 1.0 / iso_horiz;
    let inv_vert = 1.0 / iso_vert;
    let ba = sx * cp * inv_horiz;
    let bb = sy * sp * inv_horiz;
    let bc = -sx * sp * inv_vert;
    let bd = sy * cp * inv_vert;
    let blocks = [
        ba,
        bb,
        bc,
        bd,
        center.x - (ba * center.x + bc * center.y),
        center.y - (bb * center.x + bd * center.y),
    ];
    (floor, blocks)
}

fn format_matrix_space([xx, yx, xy, yy, tx, ty]: [f64; 6]) -> String {
    format!("{xx:.6} {yx:.6} {xy:.6} {yy:.6} {tx:.2} {ty:.2}")
}

fn format_matrix_css([xx, yx, xy, yy, tx, ty]: [f64; 6]) -> String {
    format!("{xx:.6},{yx:.6},{xy:.6},{yy:.6},{tx:.2},{ty:.2}")
}

fn apply_matrix([xx, yx, xy, yy, tx, ty]: [f64; 6], pt: Point) -> Point {
    Point::new(xx * pt.x + xy * pt.y + tx, yx * pt.x + yy * pt.y + ty)
}

fn combined_switch_bounds(
    canvas: Rect,
    iso_bounds: &Bounds,
    center: Point,
    delta: Point,
) -> Bounds {
    let mut bounds = Bounds::default();
    let canvas_corners = [
        Point::new(canvas.x, canvas.y),
        Point::new(canvas.right(), canvas.y),
        Point::new(canvas.x, canvas.bottom()),
        Point::new(canvas.right(), canvas.bottom()),
    ];
    let iso_corners = iso_bounds.min.map(|(lo, hi)| {
        let (x0, y0, x1, y1) = (
            lo.x + delta.x,
            lo.y + delta.y,
            hi.x + delta.x,
            hi.y + delta.y,
        );
        [
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x0, y1),
            Point::new(x1, y1),
        ]
    });
    for p in [0.0, 0.25, 0.5, 0.75, 0.9, 1.0] {
        let (floor_m, blocks_m) = switch_matrices(center, p);
        for c in canvas_corners {
            bounds.add(apply_matrix(floor_m, c));
        }
        if p < 0.95
            && let Some(corners) = iso_corners
        {
            for c in corners {
                bounds.add(apply_matrix(blocks_m, c));
            }
        }
    }
    bounds
}

fn switch_style(center: Point, animated: bool) -> String {
    let (floor_iso, blocks_iso) = switch_matrices(center, 0.0);
    let (floor_mid, blocks_mid) = switch_matrices(center, 0.5);
    let (floor_plan, blocks_plan) = switch_matrices(center, 1.0);
    let fi = format_matrix_css(floor_iso);
    let fm = format_matrix_css(floor_mid);
    let fp = format_matrix_css(floor_plan);
    let bi = format_matrix_css(blocks_iso);
    let bm = format_matrix_css(blocks_mid);
    let bp = format_matrix_css(blocks_plan);

    let mut css = format!(
        ".gl-sw-floor{{transform-origin:0 0;transform:matrix({fi});transition:transform .7s cubic-bezier(.4,0,.2,1)}}\
         .gl-sw-blocks{{transform-origin:0 0;transform:matrix({bi});transition:transform .7s cubic-bezier(.4,0,.2,1)}}\
         .gl-sw-iso{{opacity:1;transition:opacity .55s ease}}\
         .gl-sw-plan{{opacity:0;transition:opacity .55s ease}}\
         svg[data-view=plan] .gl-sw-floor{{transform:matrix({fp})}}\
         svg[data-view=plan] .gl-sw-blocks{{transform:matrix({bp})}}\
         svg[data-view=plan] .gl-sw-iso{{opacity:0}}\
         svg[data-view=plan] .gl-sw-plan{{opacity:1}}"
    );
    if animated {
        write!(
            css,
            "@keyframes gl-sw-floor{{0%,22%,97%,100%{{transform:matrix({fi})}}34.5%,84.5%{{transform:matrix({fm})}}47%,72%{{transform:matrix({fp})}}}}\
             @keyframes gl-sw-blocks{{0%,22%,97%,100%{{transform:matrix({bi})}}34.5%,84.5%{{transform:matrix({bm})}}47%,72%{{transform:matrix({bp})}}}}\
             @keyframes gl-sw-iso{{0%,22%,97%,100%{{opacity:1}}44%,75%{{opacity:0}}}}\
             @keyframes gl-sw-plan{{0%,25%,94%,100%{{opacity:0}}47%,72%{{opacity:1}}}}\
             svg[data-view=auto] .gl-sw-floor{{animation:gl-sw-floor 6s cubic-bezier(.4,0,.2,1) infinite}}\
             svg[data-view=auto] .gl-sw-blocks{{animation:gl-sw-blocks 6s cubic-bezier(.4,0,.2,1) infinite}}\
             svg[data-view=auto] .gl-sw-iso{{animation:gl-sw-iso 6s ease infinite}}\
             svg[data-view=auto] .gl-sw-plan{{animation:gl-sw-plan 6s ease infinite}}\
             @media (prefers-reduced-motion:reduce){{svg[data-view=auto] .gl-sw-floor,svg[data-view=auto] .gl-sw-blocks,svg[data-view=auto] .gl-sw-iso,svg[data-view=auto] .gl-sw-plan{{animation:none}}}}"
        ).unwrap_or_default();
    }
    format!("  <style>{}</style>\n", escape_xml(&css))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::VisualStyle;
    use crate::layout::StrategyKind;

    #[test]
    fn long_labels_wrap_at_separators_and_are_cut_short() {
        assert_eq!(wrap_label("/tmp", 12, 4, 4), "/tmp");
        assert_eq!(
            wrap_label("/app/config/controller/tls", 12, 4, 4),
            "/app/config/\ncontroller/\ntls"
        );
        // A long name is cut short, but the line after it stays.
        assert_eq!(
            wrap_label("argocd-application-controller-tmp\nemptyDir", 14, 2, 4),
            "argocd-\napplication-…\nemptyDir"
        );
        assert_eq!(wrap_label("abcdefghijkl", 5, 2, 4), "abcde\nfghi…");
        // No label is taller than the room left for it.
        assert_eq!(
            wrap_label(
                "ClusterRole\nargo-workflows-crd-install\nhook: pre-install",
                16,
                2,
                4
            ),
            "ClusterRole\nargo-workflows-\ncrd-install\nhook: pre-…"
        );
    }

    fn node(id: &str, x: f64, y: f64) -> NodeLayout {
        NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container: false,
            label: id.to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(x, y, 80.0, 80.0),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }
    }

    fn layout(nodes: Vec<NodeLayout>) -> LayoutResult {
        LayoutResult {
            winning_strategy: StrategyKind::Layered,
            canvas: Rect::new(0.0, 0.0, 400.0, 400.0),
            nodes,
            ports: Vec::new(),
            edges: Vec::new(),
            portfolio_score: 0.0,
        }
    }

    #[test]
    fn projection_maps_floor_axes_to_isometric_axes() {
        let p = project(Point::new(10.0, 0.0), 0.0);
        assert!((p.x - 8.660_254).abs() < 1e-5 && (p.y - 5.0).abs() < 1e-9);
        let q = project(Point::new(0.0, 10.0), 0.0);
        assert!((q.x + 8.660_254).abs() < 1e-5 && (q.y - 5.0).abs() < 1e-9);
        let r = project(Point::new(0.0, 0.0), 7.0);
        assert!((r.y + 7.0).abs() < 1e-9);
    }

    #[test]
    fn blocks_paint_back_to_front() {
        // `front` is at larger x+y, so it must be painted after `back` even if listed first.
        let result = layout(vec![node("front", 100.0, 100.0), node("back", 0.0, 0.0)]);
        let order: Vec<&str> = block_order(&result).iter().map(|n| n.id.as_str()).collect();
        assert_eq!(order, ["back", "front"]);
    }

    #[test]
    fn behind_relation_beats_depth_sum() {
        // `tall` is far down the y axis but entirely left of `wide`; screen extents overlap, and
        // since `tall` is fully left (smaller x), it is behind.
        let mut tall = node("tall", 0.0, 0.0);
        tall.bbox = Rect::new(0.0, 0.0, 40.0, 300.0);
        let mut wide = node("wide", 60.0, 0.0);
        wide.bbox = Rect::new(60.0, 0.0, 300.0, 40.0);
        let result = layout(vec![wide, tall]);
        let order: Vec<&str> = block_order(&result).iter().map(|n| n.id.as_str()).collect();
        assert_eq!(order, ["tall", "wide"]);
    }

    #[test]
    fn renders_floor_and_block_layers() {
        let mut a = node("a", 0.0, 0.0);
        a.style.fill = Some("#3b82f6".to_owned());
        let svg = render_isometric_svg(&layout(vec![a]), &IsoRenderOptions::default());
        assert!(svg.contains(r#"data-projection="isometric""#));
        assert!(svg.contains(r#"data-iso-layer="floor""#));
        assert!(svg.contains(r#"<g data-node-id="a">"#));
        // Top face keeps the fill; the two visible sides are darker shades of it.
        assert!(svg.contains(r##"fill="#3b82f6""##));
        assert!(svg.contains(&format!(r#"fill="{}""#, shade("#3b82f6", 0.85))));
        assert!(svg.contains(&format!(r#"fill="{}""#, shade("#3b82f6", 0.68))));
    }

    #[test]
    fn icons_replace_blocks_when_the_key_resolves() {
        let mut a = node("a", 0.0, 0.0);
        a.style.icon = Some("k8s/pod".to_owned());
        let mut options = IsoRenderOptions::default();
        options.icons.insert(
            "k8s/pod".to_owned(),
            IsoIcon {
                href: "pod.svg".to_owned(),
                view_box: [0.0, 0.0, 100.0, 120.0],
                anchor: [50.0, 90.0],
                footprint_width: 100.0,
                ..IsoIcon::default()
            },
        );
        let svg = render_isometric_svg(&layout(vec![a.clone()]), &options);
        assert!(svg.contains(r#"<image href="pod.svg""#));
        // Footprint 80px square → projected width 2·80·cos30 ≈ 138.56 → scale 1.3856.
        assert!(svg.contains(r#"width="138.56""#));

        a.style.icon = Some("missing".to_owned());
        let svg = render_isometric_svg(&layout(vec![a]), &options);
        assert!(!svg.contains("<image"));
    }

    #[test]
    fn see_through_dashed_icons_are_ghosts_on_an_outlined_floor() {
        let mut a = node("a", 0.0, 0.0);
        a.style.icon = Some("k8s/pod".to_owned());
        a.style.stroke_dash = Some(5.0);
        let mut options = IsoRenderOptions::default();
        options.icons.insert(
            "k8s/pod".to_owned(),
            IsoIcon {
                href: "pod.svg".to_owned(),
                view_box: [0.0, 0.0, 100.0, 120.0],
                anchor: [50.0, 90.0],
                footprint_width: 100.0,
                ..IsoIcon::default()
            },
        );
        // Dashed alone (a hook, an outside peer) is not a ghost.
        let svg = render_isometric_svg(&layout(vec![a.clone()]), &options);
        assert!(!svg.contains("opacity=\"0.30\""));
        assert!(!svg.contains("stroke-dasharray=\"5.0\" />"));

        a.style.opacity = Some(0.3);
        let svg = render_isometric_svg(&layout(vec![a]), &options);
        let ghost = svg.find(r#"<g opacity="0.30">"#).unwrap();
        let outline = svg.find(r#"stroke-dasharray="5.0" />"#).unwrap();
        let image = svg.find(r#"<image href="pod.svg""#).unwrap();
        // The outline stays crisp under the faded icon.
        assert!(outline < ghost && ghost < image);
    }

    /// A 2 × 1 footprint icon, drawn inline, with a plan drawing.
    fn host_icon() -> IsoIcon {
        IsoIcon {
            view_box: [0.0, 0.0, 400.0, 300.0],
            anchor: [200.0, 200.0],
            footprint_width: 300.0 * COS,
            footprint: Some([200.0, 100.0]),
            inline: Some(
                r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><rect id="h-body" width="10" height="10"/></svg>"#
                    .to_owned(),
            ),
            plan: Some(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><rect id="h-plan" width="200" height="100"/></svg>"#
                    .to_owned(),
            ),
            ..IsoIcon::default()
        }
    }

    #[test]
    fn edges_reach_icon_bodies_and_members_get_hover_targets() {
        let a = node("a", 0.0, 0.0);
        let c = node("c", 400.0, 0.0);
        let mut b = node("b", 200.0, 0.0);
        b.bbox = Rect::new(200.0, 0.0, 160.0, 80.0);
        b.style.icon = Some("host".to_owned());
        let mut result = layout(vec![a, b, c]);
        let edge = |id: &str, from: &str, to: &str, points: Vec<Point>| EdgeLayout {
            id: id.to_owned(),
            source: crate::ir::EndpointRef::node(from),
            target: crate::ir::EndpointRef::node(to),
            label: None,
            directed: true,
            bidirectional: false,
            polyline: points,
            label_pos: None,
            style: crate::ir::EdgeVisualStyle::default(),
        };
        // Into the reserved floor on the back (left) side, and into the reserved strip along the
        // back (top) of the right side, where no straight line reaches the body.
        result.edges.push(edge(
            "a->b",
            "a",
            "b",
            vec![Point::new(80.0, 40.0), Point::new(200.0, 40.0)],
        ));
        result.edges.push(edge(
            "c->b",
            "c",
            "b",
            vec![Point::new(400.0, 10.0), Point::new(360.0, 10.0)],
        ));
        let mut icon = host_icon();
        // Footprint 200 × 100 fits the 160 × 80 node at scale 0.8, from its back corner (200, 0);
        // the body leaves 25 units of reserved floor behind, so it spans x 220..360, y 20..80.
        icon.body = Some([25.0, 25.0, 175.0, 75.0]);
        icon.members.push(IconMember {
            id: "b.pod".to_owned(),
            label: "pod".to_owned(),
            x: 100.0,
            y: 25.0,
            width: 50.0,
            depth: 50.0,
            z: 10.0,
            height: 20.0,
        });
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), icon);
        let top = render_plan_svg(&result, &options);
        // Carried on to the body; moved down into the body's range (with a 9-unit margin).
        assert!(top.contains("L 220.00 40.00"), "{top}");
        assert!(top.contains("M 400.00 29.00 L 360.00 29.00"), "{top}");
        assert!(top.contains(r#"<g data-node-id="b.pod" data-member-of="b"><title>pod</title><polygon points="280.00,20.00 320.00,20.00 320.00,60.00 280.00,60.00""#));
        // Both views share the floor, so the isometric view's edges are moved the same way.
        let iso = render_isometric_svg(&result, &options);
        let floor = |svg: &str| {
            let start = svg.find(r#"data-iso-layer="floor""#).unwrap_or(0);
            let end = svg.find(r#"data-iso-layer="blocks""#).unwrap_or(svg.len());
            svg.get(start..end)
                .unwrap_or_default()
                .lines()
                .filter(|l| l.contains("data-edge-id") || l.contains("<path"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(floor(&iso), floor(&top));
        assert_eq!(iso.matches("data-member-of=\"b\"").count(), 1);
    }

    #[test]
    fn every_edge_end_visibly_meets_its_node() {
        let mut block = node("a", 200.0, 0.0);
        block.bbox = Rect::new(200.0, 0.0, 160.0, 80.0);
        block.style.icon = Some("host".to_owned());
        let mut plate = node("p", 0.0, 0.0);
        plate.is_container = true;
        let mut result = layout(vec![plate, block]);
        result.edges.push(EdgeLayout {
            id: "p->a".to_owned(),
            source: crate::ir::EndpointRef::node("p"),
            target: crate::ir::EndpointRef::node("a"),
            label: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(80.0, 40.0), Point::new(200.0, 40.0)],
            label_pos: None,
            style: crate::ir::EdgeVisualStyle::default(),
        });
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());
        for svg in [
            render_isometric_svg(&result, &options),
            render_plan_svg(&result, &options),
        ] {
            // Icons are rarely as wide as their floor, so the wire runs on underneath.
            assert!(
                svg.contains(r#"data-lead="a" d="M 200.00 40.00 L 280.00 40.00""#),
                "{svg}"
            );
            // A platform has no artwork to run into, so the wire starts at a socket.
            assert!(
                svg.contains(r#"data-socket="p" cx="80.00" cy="40.00""#),
                "{svg}"
            );
        }
    }

    #[test]
    fn inline_icons_become_shared_symbols_fitted_to_rectangular_footprints() {
        let mut a = node("a", 0.0, 0.0);
        a.bbox = Rect::new(0.0, 0.0, 160.0, 80.0);
        a.style.icon = Some("host".to_owned());
        let mut b = node("b", 300.0, 0.0);
        b.bbox = Rect::new(300.0, 0.0, 160.0, 80.0);
        b.style.icon = Some("host".to_owned());
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());
        let svg = render_isometric_svg(&layout(vec![a, b]), &options);
        // One symbol, two uses; the document's prolog and root are stripped.
        assert_eq!(svg.matches("<symbol ").count(), 1);
        assert_eq!(svg.matches(r##"<use href="#gl-iso-icon-0""##).count(), 2);
        assert!(svg.contains(r#"<rect id="h-body""#) && !svg.contains("<?xml"));
        assert!(svg.contains("xmlns:xlink"));
        // A 200 × 100 footprint fills a 160 × 80 node at scale 0.8: 400 × 300 → 320 × 240, with
        // the anchor on the node's projected center.
        assert!(svg.contains(r#"width="320.00" height="240.00""#));
        let center = project(Point::new(80.0, 40.0), 0.0);
        let (left, top) = (center.x - 200.0 * 0.8, center.y - 200.0 * 0.8);
        assert!(
            svg.contains(&format!(r#"x="{left:.2}" y="{top:.2}""#)),
            "{svg}"
        );
        assert!(roxmltree::Document::parse(&svg).is_ok());
    }

    fn lit_icon() -> IsoIcon {
        IsoIcon {
            inline: Some(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><defs><rect id="h-art" width="4" height="4"/></defs><use href="#h-art"/><circle class="gl-led" cx="5" cy="5" r="2" fill="#fff" opacity=".6"/></svg>"##
                    .to_owned(),
            ),
            ..host_icon()
        }
    }

    #[test]
    fn status_lights_are_relit_per_color_and_blink_per_node() {
        let mut nodes = Vec::new();
        for (i, led) in [None, Some("#ef4444"), Some("#ef4444"), Some("#22c55e")]
            .into_iter()
            .enumerate()
        {
            let mut n = node(&format!("n{i}"), 200.0 * i.to_f64(), 0.0);
            n.bbox.width = 160.0;
            n.style.icon = Some("lit".to_owned());
            n.style.led = led.into_iter().map(str::to_owned).collect();
            n.style.animated = i == 1;
            nodes.push(n);
        }
        let mut plain = node("plain", 0.0, 200.0);
        plain.style.animated = true;
        nodes.push(plain);
        let mut options = IsoRenderOptions::default();
        options.icons.insert("lit".to_owned(), lit_icon());
        let result = layout(nodes);
        let svg = render_isometric_svg(&result, &options);
        assert!(roxmltree::Document::parse(&svg).is_ok(), "{svg}");
        // The artwork as drawn, and one relit copy per color, with its own IDs.
        assert_eq!(svg.matches("<symbol ").count(), 3);
        assert!(svg.contains(r##"fill="#ef4444" opacity="1""##));
        assert!(
            svg.contains(r#"<rect id="h-art-led1""#) && svg.contains(r##"href="#h-art-led1""##)
        );
        assert!(svg.contains(r#"<rect id="h-art-led2""#));
        // Only the animated node blinks; the plain block ripples on the floor instead.
        assert_eq!(svg.matches("--gl-led-anim:").count(), 1);
        assert!(svg.contains(r#"<g data-node-id="n1" style="--gl-led-anim:gl-led-blink"#));
        assert!(
            svg.contains(r#"<g data-pulse-of="plain""#) && svg.contains(r#"class="gl-ripple""#)
        );
        // The plan view has no lights to show, so animated nodes ripple there.
        let top_down = render_plan_svg(&result, &options);
        assert!(top_down.contains(r#"<g data-pulse-of="n1""#));
    }

    #[test]
    fn plan_view_keeps_the_floor_and_draws_footprints() {
        let mut a = node("a", 0.0, 0.0);
        a.style.fill = Some("#3b82f6".to_owned());
        let mut b = node("b", 200.0, 0.0);
        b.bbox = Rect::new(200.0, 0.0, 160.0, 80.0);
        b.style.icon = Some("host".to_owned());
        let mut c = node("c", 0.0, 200.0);
        c.style.icon = Some("pack".to_owned());
        let mut result = layout(vec![a, b, c]);
        result.edges.push(EdgeLayout {
            id: "a->b".to_owned(),
            source: crate::ir::EndpointRef::node("a"),
            target: crate::ir::EndpointRef::node("b"),
            label: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(80.0, 40.0), Point::new(200.0, 40.0)],
            label_pos: None,
            style: crate::ir::EdgeVisualStyle::default(),
        });
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());
        options.icons.insert(
            "pack".to_owned(),
            IsoIcon {
                href: "pod.svg".to_owned(),
                view_box: [0.0, 0.0, 100.0, 120.0],
                anchor: [50.0, 90.0],
                footprint_width: 100.0,
                ..IsoIcon::default()
            },
        );
        let iso = render_isometric_svg(&result, &options);
        let plan = render_plan_svg(&result, &options);
        assert!(plan.contains(r#"data-projection="plan""#));
        assert!(plan.contains(r#"<g data-iso-layer="floor">"#));

        // The floor layer is identical in both views; only its transform differs.
        let floor = |svg: &str| -> String {
            let start = svg.find(r#"data-iso-layer="floor""#).unwrap_or(0);
            let body = svg.get(start..).unwrap_or_default();
            let open = body.find('>').unwrap_or(0);
            let end = body
                .find(r#"<g data-iso-layer="blocks">"#)
                .unwrap_or(body.len());
            body.get(open..end)
                .unwrap_or_default()
                // The isometric view also paints floor shadows.
                .lines()
                .filter(|l| !l.contains("gl-iso-blur"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(floor(&iso), floor(&plan));
        assert!(floor(&plan).contains("data-edge-id"));

        // Plain blocks become their footprint with the label inside.
        assert!(plan.contains(
            r##"<path d="M 0.00 0.00 L 80.00 0.00 L 80.00 80.00 L 0.00 80.00 Z" fill="#3b82f6""##
        ));
        assert!(plan.contains(r#"data-label-for="a""#));
        // Icons with a plan drawing use it, fitted to the footprint (scale 0.8: 160 × 80).
        assert!(plan.contains(r#"<rect id="h-plan""#) && !plan.contains(r#"id="h-body""#));
        assert!(plan.contains(
            r##"<use href="#gl-iso-icon-0" x="200.00" y="0.00" width="160.00" height="80.00" />"##
        ));
        // Icons without one show their artwork on a tile.
        assert!(plan.contains(r#"<image href="pod.svg""#));
        assert!(roxmltree::Document::parse(&plan).is_ok());
    }

    #[test]
    fn containers_with_an_elevation_are_plates_under_their_children() {
        let mut level = node("level", 0.0, 0.0);
        level.is_container = true;
        level.bbox = Rect::new(0.0, 0.0, 200.0, 100.0);
        level.style.fill = Some("#c0c0c0".to_owned());
        level.style.elevation = Some(10.0);
        let mut zone = node("zone", 250.0, 0.0);
        zone.is_container = true;
        let mut pod = node("pod", 20.0, 10.0);
        pod.parent_id = Some("level".to_owned());
        let result = layout(vec![level, zone, pod]);
        let iso = render_isometric_svg(&result, &IsoRenderOptions::default());
        let plate = iso
            .split(r#"<g data-container-id="level">"#)
            .nth(1)
            .and_then(|rest| rest.split("</g>").next())
            .unwrap_or_default();
        // Both front sides hang one step of the elevation below the top's front edges.
        assert!(plate.contains(
            r##"<polygon points="200.00,0.00 200.00,100.00 210.00,110.00 210.00,10.00" fill="#8a8a8a""##
        ));
        assert!(plate.contains(
            r##"<polygon points="0.00,100.00 200.00,100.00 210.00,110.00 10.00,110.00" fill="#a5a5a5""##
        ));
        assert!(plate.contains(r##"fill="#c0c0c0" fill-opacity="1""##));
        let zone = iso
            .split(r#"<g data-container-id="zone">"#)
            .nth(1)
            .unwrap_or_default();
        assert!(
            zone.split("</g>")
                .next()
                .is_some_and(|z| !z.contains("<polygon"))
        );
        // Seen from above, a plate is an opaque tile.
        let plan = render_plan_svg(&result, &IsoRenderOptions::default());
        let plate = plan
            .split(r#"<g data-container-id="level">"#)
            .nth(1)
            .and_then(|rest| rest.split("</g>").next())
            .unwrap_or_default();
        assert!(!plate.contains("<polygon"));
        assert!(plate.contains(r#"fill-opacity="1""#));
    }

    #[test]
    fn edges_step_down_the_front_and_right_sides_of_levels() {
        let plate = (Rect::new(0.0, 0.0, 100.0, 80.0), 10.0);
        let p = Point::new;
        // Leaving over the front edge: down the side, back along its foot, then on.
        let (out, _) = step_over_plates(&[p(40.0, 50.0), p(40.0, 150.0)], &[], &[plate]);
        assert_eq!(
            out,
            [
                p(40.0, 50.0),
                p(40.0, 80.0),
                p(50.0, 90.0),
                p(40.0, 90.0),
                p(40.0, 150.0)
            ]
        );
        // Arriving at the right edge (the level itself): up the side to its top edge.
        let (out, _) = step_over_plates(&[p(200.0, 30.0), p(100.0, 30.0)], &[], &[plate]);
        assert_eq!(
            out,
            [
                p(200.0, 30.0),
                p(110.0, 30.0),
                p(110.0, 40.0),
                p(100.0, 30.0)
            ]
        );
        // Back edges have no side to go down, and the plan view has no plates.
        let back = [p(40.0, -50.0), p(40.0, 50.0)];
        assert_eq!(step_over_plates(&back, &[], &[plate]).0, back);
        // Hops stay on their own piece of the segment.
        let hop = Hop {
            center: p(40.0, 120.0),
            rx: 4.0,
            ry: 4.0,
            up: true,
            members: 1,
        };
        let (_, hops) = step_over_plates(&[p(40.0, 50.0), p(40.0, 150.0)], &[vec![hop]], &[plate]);
        assert_eq!(hops.iter().map(Vec::len).collect::<Vec<_>>(), [0, 0, 0, 1]);
    }

    #[test]
    fn direction_badges_sit_on_the_middle_corner_and_point_onward() {
        let p = Point::new;
        // Bends at 100 and 200 along a 300-long path are equally near its middle: the first wins.
        let bent = [
            p(0.0, 0.0),
            p(100.0, 0.0),
            p(100.0, 50.0),
            p(100.0, 100.0),
            p(200.0, 100.0),
        ];
        let (at, dir) = polyline_corner(&bent).unwrap_or_else(|| (p(-1.0, -1.0), p(0.0, 0.0)));
        assert_eq!((at, dir), (p(100.0, 0.0), p(0.0, 1.0)));
        let (at, dir) = polyline_corner(&bent[1..]).unwrap_or_else(|| (p(-1.0, -1.0), p(0.0, 0.0)));
        assert_eq!((at, dir), (p(100.0, 100.0), p(1.0, 0.0)));
        // Collinear points are no corner: a straight edge keeps its badge at the midpoint.
        assert!(polyline_corner(&[p(0.0, 0.0), p(50.0, 0.0), p(80.0, 0.0)]).is_none());
    }

    #[test]
    fn levels_with_a_skin_are_drawn_as_a_chassis_with_a_name_plate() {
        let mut level = node("n1", 0.0, 0.0);
        level.is_container = true;
        level.label = "node-1".to_owned();
        level.bbox = Rect::new(0.0, 0.0, 200.0, 100.0);
        level.style.elevation = Some(26.0);
        level.style.icon = Some("k8s/node".to_owned());
        let result = layout(vec![level]);
        let mut options = IsoRenderOptions::default();
        options.plates.insert(
            "k8s/node".to_owned(),
            PlateSkin {
                top: "#d5dfe4".to_owned(),
                front: "#354854".to_owned(),
                side: "#263640".to_owned(),
                vent: "#121f27".to_owned(),
                accent: "#72b3ff".to_owned(),
                platform: "Kubernetes".to_owned(),
                badge: "<circle r=\"13\"/>".to_owned(),
            },
        );
        let iso = render_isometric_svg(&result, &options);
        assert!(iso.contains(r#"<g data-container-id="n1" data-plate="chassis">"#));
        assert!(iso.contains("<title>Kubernetes · node-1</title>"));
        assert!(iso.contains(
            r##"<polygon points="0.00,100.00 200.00,100.00 226.00,126.00 26.00,126.00" fill="#354854" />"##
        ));
        assert!(iso.contains(r#"<g transform="matrix(1 0 1 1 0.00 100.00)">"#));
        assert!(iso.contains(">node-1</text>"));
        let plan = render_plan_svg(&result, &options);
        assert!(!plan.contains("<polygon"));
        assert!(plan.contains(">Kubernetes</text>"));
    }

    #[test]
    fn shade_handles_hex_and_passes_named_colors_through() {
        assert_eq!(shade("#ffffff", 0.5), "#808080");
        assert_eq!(shade("#fff", 1.0), "#ffffff");
        assert_eq!(shade("red", 0.5), "red");
    }

    #[test]
    fn view_switch_combines_both_views_and_animates_smoothly() {
        let mut a = node("a", 0.0, 0.0);
        a.bbox = Rect::new(0.0, 0.0, 160.0, 80.0);
        a.style.icon = Some("host".to_owned());
        a.style.fill = Some("#3b82f6".to_owned());
        let mut level = node("level", 0.0, 0.0);
        level.is_container = true;
        level.bbox = Rect::new(0.0, 0.0, 300.0, 180.0);
        level.style.elevation = Some(12.0);
        let mut result = layout(vec![level, a]);
        result.edges.push(EdgeLayout {
            id: "e1".to_owned(),
            source: crate::ir::EndpointRef::node("a"),
            target: crate::ir::EndpointRef::node("a"),
            label: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(80.0, 150.0), Point::new(80.0, 220.0)],
            label_pos: None,
            style: crate::ir::EdgeVisualStyle::default(),
        });
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());
        let svg = render_view_switch_svg(&result, &options);
        assert!(svg.contains(r#"data-projection="switch""#));
        assert!(svg.contains(r#"data-view="auto""#));
        assert!(svg.contains(r#"id="gl-iso-icon-0""#));
        assert!(svg.contains(r#"id="gl-plan-icon-0""#));
        assert!(svg.contains(r#"data-iso-layer="floor""#));
        assert!(svg.contains(r#"data-iso-layer="plan-blocks""#));
        assert!(svg.contains(r#"data-iso-layer="blocks""#));
        assert!(svg.contains("svg[data-view=plan] .gl-sw-floor"));
        assert!(svg.contains("@keyframes gl-sw-floor"));
        assert!(svg.contains("prefers-reduced-motion:reduce"));
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let mut ids: Vec<_> = doc
            .descendants()
            .filter_map(|n| n.attribute("id"))
            .collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate SVG IDs in switch view");
    }

    #[test]
    fn view_switch_frames_evaluate_exact_endpoints_and_midpoint() {
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());
        let mut a = node("a", 40.0, 40.0);
        a.bbox = Rect::new(40.0, 40.0, 160.0, 80.0);
        a.style.icon = Some("host".to_owned());
        let result = layout(vec![a]);
        let frame_at = |t: f64| {
            let mut opts = options.clone();
            opts.base.clock = Some(Clock {
                at: t,
                loop_secs: 4.0,
            });
            render_view_switch_svg(&result, &opts)
        };
        let iso = frame_at(0.0);
        let mid = frame_at(1.38);
        let plan = frame_at(2.4);
        let wrap = frame_at(4.0);
        for svg in [&iso, &mid, &plan] {
            assert!(!svg.contains("<style>"));
            assert!(roxmltree::Document::parse(svg).is_ok());
        }
        assert_eq!(iso, wrap);
        assert_ne!(iso, mid);
        assert_ne!(mid, plan);
        assert!(iso.contains(r#"data-view-progress="0.000""#));
        assert!(plan.contains(r#"data-view-progress="1.000""#));
        assert!(
            plan.contains(r#"transform="matrix(1.000000 0.000000 -0.000000 1.000000 0.00 0.00)""#)
                || plan.contains(
                    r#"transform="matrix(1.000000 0.000000 0.000000 1.000000 0.00 0.00)""#
                )
        );
    }

    #[test]
    fn view_switch_disabled_animations_keeps_interactive_toggle_without_autoplay() {
        let a = node("a", 0.0, 0.0);
        let mut options = IsoRenderOptions::default();
        options.base.animations = false;
        let svg = render_view_switch_svg(&layout(vec![a]), &options);
        assert!(svg.contains(r#"data-view="isometric""#));
        assert!(!svg.contains("@keyframes gl-sw-"));
        assert!(svg.contains("svg[data-view=plan] .gl-sw-floor"));
    }

    #[test]
    fn edge_pill_labels_paint_above_blocks_and_avoid_badges() {
        let mut a = node("a", 0.0, 0.0);
        a.style.icon = Some("host".to_owned());
        let mut b = node("b", 240.0, 0.0);
        b.style.icon = Some("host".to_owned());
        let mut result = layout(vec![a, b]);
        result.edges.push(EdgeLayout {
            id: "a->b".to_owned(),
            source: crate::ir::EndpointRef::node("a"),
            target: crate::ir::EndpointRef::node("b"),
            label: Some("subscription".to_owned()),
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(80.0, 40.0), Point::new(240.0, 40.0)],
            // Deliberately seed right on the midpoint chevron badge.
            label_pos: Some(Point::new(160.0, 40.0)),
            style: crate::ir::EdgeVisualStyle::default(),
        });
        let mut options = IsoRenderOptions::default();
        options.icons.insert("host".to_owned(), host_icon());

        let mut check_edges = result.edges.clone();
        let pills = place_iso_edge_labels(&mut check_edges, &result, &options);
        assert_eq!(pills.len(), 1);
        let pill = pills.first().copied().unwrap_or_default();
        let badge = Rect::new(160.0 - 9.0, 40.0 - 9.0, 18.0, 18.0);
        assert!(
            !pill.overlaps_with_margin(badge, 0.0),
            "pill {pill:?} overlaps chevron badge {badge:?}"
        );

        let iso = render_isometric_svg(&result, &options);
        let blocks_at = iso.find(r#"data-iso-layer="blocks""#).unwrap();
        let labels_at = iso.find(r#"data-iso-layer="labels""#).unwrap();
        assert!(labels_at > blocks_at);
        assert!(iso.contains(r#"data-label-owner-edge="a-&gt;b""#));
        assert!(roxmltree::Document::parse(&iso).is_ok());

        let sw = render_view_switch_svg(&result, &options);
        let sw_blocks = sw.find(r#"data-iso-layer="blocks""#).unwrap();
        let sw_labels = sw.find(r#"data-iso-layer="labels""#).unwrap();
        assert!(sw_labels > sw_blocks);
        assert!(roxmltree::Document::parse(&sw).is_ok());
    }

    #[test]
    fn platform_crossing_edges_climb_monotonically_with_casing_and_floor_badge() {
        let mut chassis = node("deploy", 60.0, 70.0);
        chassis.is_container = true;
        chassis.bbox = Rect::new(60.0, 70.0, 360.0, 360.0);
        chassis.style.elevation = Some(32.0);

        let mut card = node("deploy.web", 200.0, 130.0);
        card.is_container = true;
        card.bbox = Rect::new(200.0, 130.0, 180.0, 220.0);
        card.style.elevation = Some(6.0);

        let mut svc = node("svc", 540.0, 220.0);
        svc.bbox = Rect::new(540.0, 220.0, 80.0, 80.0);

        let mut result = layout(vec![chassis, card, svc]);
        result.edges.push(EdgeLayout {
            id: "e3".to_owned(),
            source: crate::ir::EndpointRef::node("svc"),
            target: crate::ir::EndpointRef::node("deploy.web"),
            label: Some("80".to_owned()),
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(540.0, 260.0), Point::new(380.0, 260.0)],
            label_pos: Some(Point::new(436.0, 260.0)),
            style: crate::ir::EdgeVisualStyle::default(),
        });
        let options = IsoRenderOptions::default();
        let plates = collect_plates(&result);
        let (risen, _) = rise_over_plates(
            result.edges.first().unwrap(),
            &[],
            &plates,
            &result,
            &options,
        );
        // Starts centered on `svc` (260), climbs the 32px chassis wall and 6px card monotonically
        // without any sideways (+y) wall-seam jog.
        assert_eq!(
            risen,
            vec![
                Point::new(540.0, 260.0),
                Point::new(452.0, 260.0),
                Point::new(420.0, 228.0),
                Point::new(386.0, 228.0),
                Point::new(380.0, 222.0),
            ]
        );
        // Direction badge sits on the longest flat floor segment (midpoint x = 496), off the wall.
        let (badge_pt, badge_dir) = badge_placement(&risen, &plates).unwrap();
        assert_eq!(badge_pt, Point::new(496.0, 260.0));
        assert_eq!(badge_dir, Point::new(-1.0, 0.0));

        let iso = render_isometric_svg(&result, &options);
        assert!(iso.contains(r##"stroke="#f8fafc" stroke-opacity="0.88""##));
        assert!(iso.contains("translate(496.00 260.00)"));
        assert!(roxmltree::Document::parse(&iso).is_ok());
    }
}
