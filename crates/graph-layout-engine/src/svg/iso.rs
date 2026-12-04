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

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::{SvgRenderOptions, escape_xml, polygon_points, polyline_path_d};
use crate::hops::Hop;
use crate::ir::{NodeShape, Point, Rect};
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

/// An isometric icon and where its footprint sits inside its own `viewBox`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsoIcon {
    /// Image reference: a URL, a path, or a `data:` URI.
    pub href: String,
    /// The icon's `viewBox` as `[x, y, width, height]`.
    pub view_box: [f64; 4],
    /// Screen position of the footprint center on the floor, in `viewBox` units.
    pub anchor: [f64; 2],
    /// Horizontal distance between the footprint's left and right floor corners, in `viewBox`
    /// units.
    pub footprint_width: f64,
}

/// Options for [`render_isometric_svg`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IsoRenderOptions {
    /// Background, font, edge corner radius and line-hop settings shared with the flat renderer.
    pub base: SvgRenderOptions,
    /// Block height as a fraction of the footprint's shorter side (`style.elevation` overrides).
    pub block_height_ratio: f64,
    /// Paint soft shadows on the floor next to plain blocks.
    pub shadows: bool,
    /// Icons by the key used in D2 `icon:`. Nodes whose icon is missing here render as blocks.
    pub icons: BTreeMap<String, IsoIcon>,
}

impl Default for IsoRenderOptions {
    fn default() -> Self {
        Self {
            base: SvgRenderOptions::default(),
            block_height_ratio: 0.6,
            shadows: true,
            icons: BTreeMap::new(),
        }
    }
}

/// Project a floor point lifted to height `z` onto the screen.
#[must_use]
pub fn project(p: Point, z: f64) -> Point {
    Point::new((p.x - p.y) * COS, (p.x + p.y) * SIN - z)
}

/// Render a [`LayoutResult`] as an isometric SVG.
#[must_use]
pub fn render_isometric_svg(layout: &LayoutResult, options: &IsoRenderOptions) -> String {
    let (edges, _) = super::attachments::resolve(layout);
    let blocks = block_order(layout);

    let mut bounds = Bounds::default();
    let canvas = layout.canvas;
    for corner in [
        Point::new(canvas.x, canvas.y),
        Point::new(canvas.right(), canvas.y),
        Point::new(canvas.x, canvas.bottom()),
        Point::new(canvas.right(), canvas.bottom()),
    ] {
        bounds.add(project(corner, 0.0));
    }

    let mut block_svg = String::new();
    for node in &blocks {
        emit_block(&mut block_svg, node, options, &mut bounds);
    }

    let mut floor = String::new();
    emit_floor(&mut floor, layout, &edges, &blocks, options);

    let (x, y, w, h) = bounds.view_box();
    let mut out = String::with_capacity(floor.len() + block_svg.len() + 1024);
    let _ = writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graph-layout-engine" data-projection="isometric" viewBox="{x:.2} {y:.2} {w:.2} {h:.2}" width="{w:.2}" height="{h:.2}" font-family="{}">"#,
        escape_xml(&options.base.font_family)
    );
    out.push_str(
        "  <defs>\n    <filter id=\"gl-iso-blur\" x=\"-20%\" y=\"-20%\" width=\"140%\" height=\"140%\"><feGaussianBlur stdDeviation=\"3\" /></filter>\n  </defs>\n",
    );
    let _ = writeln!(
        out,
        r#"  <rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{}" />"#,
        escape_xml(&options.base.background)
    );
    let _ = writeln!(
        out,
        r#"  <g data-iso-layer="floor" transform="matrix({COS:.6} {SIN:.6} {:.6} {SIN:.6} 0 0)">"#,
        -COS
    );
    out.push_str(&floor);
    out.push_str("  </g>\n  <g data-iso-layer=\"blocks\">\n");
    out.push_str(&block_svg);
    out.push_str("  </g>\n</svg>\n");
    out
}

#[derive(Debug, Default)]
struct Bounds {
    min: Option<(Point, Point)>,
}

impl Bounds {
    fn add(&mut self, p: Point) {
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
        for (j, b) in nodes.iter().enumerate().skip(i + 1) {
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
                *count += 1;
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

// ---------------------------------------------------------------------------------------------
// Floor pass (layout coordinates; the enclosing group applies the projection).
// ---------------------------------------------------------------------------------------------

fn emit_floor(
    out: &mut String,
    layout: &LayoutResult,
    edges: &[EdgeLayout],
    blocks: &[&NodeLayout],
    options: &IsoRenderOptions,
) {
    let depths = super::compute_container_depths(&layout.nodes);
    let mut containers: Vec<&NodeLayout> = layout.nodes.iter().filter(|n| n.is_container).collect();
    containers.sort_by_key(|c| depths.get(c.id.as_str()).copied().unwrap_or(0));
    for container in containers {
        emit_zone(out, container);
    }

    if options.shadows {
        for node in blocks {
            if !has_icon(node, options) {
                emit_shadow(out, node, block_height(node, options));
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
    for (idx, edge) in edges.iter().enumerate() {
        let hops = hop_plan.get(idx).map_or(&[][..], Vec::as_slice);
        emit_floor_edge(out, edge, options.base.edge_corner_radius, hops);
    }

    for node in layout.nodes.iter().filter(|n| !n.is_container) {
        if !is_block(node) || has_icon(node, options) {
            emit_floor_label(out, node);
        }
    }
    for edge in edges {
        emit_edge_label(out, edge);
    }
}

fn has_icon(node: &NodeLayout, options: &IsoRenderOptions) -> bool {
    node.style
        .icon
        .as_ref()
        .is_some_and(|key| options.icons.contains_key(key))
}

fn emit_zone(out: &mut String, zone: &NodeLayout) {
    let b = zone.bbox;
    let stroke = zone.style.stroke.as_deref().unwrap_or("#3b82f6");
    let fill = zone.style.fill.as_deref().unwrap_or("#e2e8f0");
    let font_color = zone.style.font_color.as_deref().unwrap_or("#ffffff");
    let sw = zone.style.stroke_width.unwrap_or(1.2);
    let dash = zone
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    let _ = writeln!(
        out,
        r#"    <g data-container-id="{}">"#,
        escape_xml(&zone.id)
    );
    let _ = writeln!(
        out,
        r#"      <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="3" fill="{}" fill-opacity="0.55" stroke="{}" stroke-width="{sw:.1}"{dash} />"#,
        b.x,
        b.y,
        b.width,
        b.height,
        escape_xml(fill),
        escape_xml(stroke)
    );
    let label = clean_display_text(NodeShape::Text, &zone.label);
    let title = label.lines().next().unwrap_or_default();
    if !title.is_empty() {
        // The title ribbon runs along the front-left edge, where blocks never cover it.
        let band = BAND.min(b.height);
        let top = b.bottom() - band;
        let _ = writeln!(
            out,
            r#"      <rect x="{:.2}" y="{top:.2}" width="{:.2}" height="{band:.2}" rx="3" fill="{}" />"#,
            b.x,
            b.width,
            escape_xml(stroke)
        );
        let _ = writeln!(
            out,
            r#"      <text x="{:.2}" y="{:.2}" font-size="13" font-weight="600" fill="{}">{}</text>"#,
            b.x + 10.0,
            top + band * 0.5 + 4.5,
            escape_xml(font_color),
            escape_xml(title)
        );
    }
    out.push_str("    </g>\n");
}

fn emit_shadow(out: &mut String, node: &NodeLayout, height: f64) {
    let b = node.bbox;
    let reach = height * 0.45;
    let _ = writeln!(
        out,
        r##"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="4" fill="#0f172a" fill-opacity="0.16" filter="url(#gl-iso-blur)" />"##,
        b.x + 2.0,
        b.y + 2.0,
        b.width + reach,
        b.height
    );
}

fn emit_floor_edge(out: &mut String, edge: &EdgeLayout, corner_radius: f64, hops: &[Vec<Hop>]) {
    let stroke = super::edge_stroke(edge);
    let sw = edge.style.stroke_width.unwrap_or(1.6);
    let dash = edge
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    let _ = writeln!(
        out,
        r#"    <g data-edge-id="{}" data-edge-src="{}" data-edge-dst="{}" data-edge-directed="{}">"#,
        escape_xml(&edge.id),
        escape_xml(&edge.source.node_id),
        escape_xml(&edge.target.node_id),
        edge.directed
    );
    let _ = writeln!(
        out,
        r#"      <path d="{}" fill="none" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round"{dash} />"#,
        polyline_path_d(edge, corner_radius, hops),
        escape_xml(stroke)
    );
    if edge.directed || edge.bidirectional {
        emit_badge(out, edge, stroke);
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

fn seg_len(w: &[Point]) -> f64 {
    match (w.first(), w.get(1)) {
        (Some(a), Some(b)) => a.distance(*b),
        _ => 0.0,
    }
}

/// A round badge lying on the floor at the edge midpoint, with a chevron pointing downstream.
fn emit_badge(out: &mut String, edge: &EdgeLayout, stroke: &str) {
    let Some((mid, dir)) = polyline_midpoint(&edge.polyline) else {
        return;
    };
    let angle = dir.y.atan2(dir.x).to_degrees();
    let chevron = if edge.directed && edge.bidirectional {
        "M -6 -3.5 L -2 0 L -6 3.5 M 6 -3.5 L 2 0 L 6 3.5"
    } else if edge.bidirectional {
        "M 2 -4 L -2.5 0 L 2 4"
    } else {
        "M -2 -4 L 2.5 0 L -2 4"
    };
    let _ = writeln!(
        out,
        r##"      <g transform="translate({:.2} {:.2}) rotate({angle:.1})"><circle r="9" fill="#ffffff" stroke="{}" stroke-width="1.2" /><path d="{chevron}" fill="none" stroke="{}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" /></g>"##,
        mid.x,
        mid.y,
        escape_xml(stroke),
        escape_xml(stroke)
    );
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
        emit_text_lines(
            out,
            node,
            &text,
            Point::new(b.x + 2.0, b.bottom() + size + 4.0),
            "start",
            color,
        );
    } else {
        emit_centered_text(out, node, &text, color);
    }
}

/// Text centered on the node's footprint (in whatever plane the caller's transform sets up).
fn emit_centered_text(out: &mut String, node: &NodeLayout, text: &str, color: &str) {
    let size = node.style.font_size.unwrap_or(12.0);
    let lines = text.lines().count().max(1);
    let block_h = size * 1.25 * f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let c = node.bbox.center();
    let first = Point::new(c.x, c.y - block_h * 0.5 + size * 0.95);
    emit_text_lines(out, node, text, first, "middle", color);
}

fn emit_text_lines(
    out: &mut String,
    node: &NodeLayout,
    text: &str,
    first: Point,
    anchor: &str,
    color: &str,
) {
    let size = node.style.font_size.unwrap_or(12.0);
    let weight = if node.style.bold { "700" } else { "500" };
    let line_h = size * 1.25;
    let (x, mut y) = (first.x, first.y);
    let _ = writeln!(
        out,
        r#"    <text data-label-for="{}" x="{x:.2}" font-size="{size:.1}" font-weight="{weight}" fill="{}" text-anchor="{anchor}">"#,
        escape_xml(&node.id),
        escape_xml(color)
    );
    for line in text.lines() {
        let _ = writeln!(
            out,
            r#"      <tspan x="{x:.2}" y="{y:.2}">{}</tspan>"#,
            escape_xml(line)
        );
        y += line_h;
    }
    out.push_str("    </text>\n");
}

fn emit_edge_label(out: &mut String, edge: &EdgeLayout) {
    let (Some(label), Some(pos)) = (edge.label.as_deref(), edge.label_pos) else {
        return;
    };
    let text = clean_display_text(NodeShape::Text, label);
    let Some(first) = text.lines().next().filter(|l| !l.is_empty()) else {
        return;
    };
    let color = edge.style.font_color.as_deref().unwrap_or("#334155");
    let _ = writeln!(
        out,
        r##"    <text x="{:.2}" y="{:.2}" font-size="11" fill="{}" text-anchor="middle" stroke="#ffffff" stroke-width="3" paint-order="stroke">{}</text>"##,
        pos.x,
        pos.y - 12.0,
        escape_xml(color),
        escape_xml(first)
    );
}

// ---------------------------------------------------------------------------------------------
// Block pass (screen coordinates).
// ---------------------------------------------------------------------------------------------

fn emit_block(
    out: &mut String,
    node: &NodeLayout,
    options: &IsoRenderOptions,
    bounds: &mut Bounds,
) {
    let _ = writeln!(out, r#"    <g data-node-id="{}">"#, escape_xml(&node.id));
    let icon = node
        .style
        .icon
        .as_ref()
        .and_then(|key| options.icons.get(key));
    if let Some(icon) = icon {
        emit_icon(out, node.bbox, icon, bounds);
    } else {
        emit_prism(out, node, block_height(node, options), bounds);
    }
    out.push_str("    </g>\n");
}

fn emit_icon(out: &mut String, cell: Rect, icon: &IsoIcon, bounds: &mut Bounds) {
    let [vx, vy, vw, vh] = icon.view_box;
    let [ax, ay] = icon.anchor;
    if icon.footprint_width <= f64::EPSILON {
        return;
    }
    // Fit the icon's footprint to a centered square on the node's footprint.
    let side = cell.width.min(cell.height);
    let scale = 2.0 * side * COS / icon.footprint_width;
    let center = project(cell.center(), 0.0);
    let x = center.x - (ax - vx) * scale;
    let y = center.y - (ay - vy) * scale;
    let (w, h) = (vw * scale, vh * scale);
    bounds.add(Point::new(x, y));
    bounds.add(Point::new(x + w, y + h));
    let _ = writeln!(
        out,
        r#"      <image href="{}" x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" preserveAspectRatio="none" />"#,
        escape_xml(&icon.href)
    );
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
                Point::new(c.x + rx * t.cos(), c.y + ry * t.sin())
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
        let len = dx.hypot(dy);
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
        let _ = writeln!(
            out,
            r#"      <g transform="matrix({COS:.6} {SIN:.6} {:.6} {SIN:.6} 0 {:.2})">"#,
            -COS, -height
        );
        emit_centered_text(out, node, &text, &color);
        out.push_str("      </g>\n");
    }
}

/// Dark or light label color for text drawn on `fill`.
fn contrast_text(fill: &str) -> &'static str {
    let hex = shade(fill, 1.0);
    let channel = |i: usize| {
        hex.get(i..i + 2)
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
        let _ = write!(
            d,
            "{}{:.2} {:.2} ",
            if i == 0 { "M " } else { "L " },
            p.x,
            p.y
        );
    }
    d.push('Z');
    let _ = writeln!(
        out,
        r#"      <path d="{d}" fill="{}" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round" />"#,
        escape_xml(fill),
        escape_xml(stroke)
    );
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
            .get(i..i + 2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
    };
    let (Some(r), Some(g), Some(b)) = (channel(0), channel(2), channel(4)) else {
        return color.to_owned();
    };
    let scale = |c: u8| {
        let v = (f64::from(c) * factor).round().clamp(0.0, 255.0);
        // Clamped to the u8 range above.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped"
        )]
        let byte = v as u8;
        byte
    };
    format!("#{:02x}{:02x}{:02x}", scale(r), scale(g), scale(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::VisualStyle;
    use crate::layout::StrategyKind;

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
    fn shade_handles_hex_and_passes_named_colors_through() {
        assert_eq!(shade("#ffffff", 0.5), "#808080");
        assert_eq!(shade("#fff", 1.0), "#ffffff");
        assert_eq!(shade("red", 0.5), "red");
    }
}
