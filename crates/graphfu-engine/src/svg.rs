//! Pure-Rust standalone SVG emitter for [`LayoutResult`].

use crate::num::Cast as _;
use crate::num::Portable;
pub(crate) mod attachments;
pub(crate) mod diff;
mod gradient;
pub mod iso;
pub mod motion;

use crate::layout::end_labels::END_LABEL_SIZE;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::hops::Hop;
use crate::ir::{Change, EdgeMarker, NodeShape, Point, Rect, VisualStyle};
use crate::layout::sizing::{ICON_INSET, ICON_SIDE, clean_display_text, is_picture};
use crate::layout::{EdgeLayout, LayoutResult, NodeLayout, PortLayout};

/// Options controlling SVG styling and metadata emission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct SvgRenderOptions {
    /// Background canvas fill color.
    pub background: String,
    /// Default font family for node and edge labels.
    pub font_family: String,
    /// Render port anchor dots along node borders.
    pub render_ports: bool,
    /// Style of the whole diagram: its border is drawn around the canvas.
    #[serde(default)]
    pub frame: Option<VisualStyle>,
    /// Optional corner fillet radius (`px`) applied to orthogonal edge bends (`0.0` = sharp corners).
    #[serde(default)]
    pub edge_corner_radius: f64,
    /// Draw small semicircular "line hops" where a horizontal edge crosses a vertical one.
    ///
    /// See [`crate::hops`] for the rules deciding which crossings are bridged.
    #[serde(default = "default_edge_hops")]
    pub edge_hops: bool,
    /// Base hop radius in `px` (used when [`Self::edge_hops`] is enabled).
    #[serde(default = "default_edge_hop_radius")]
    pub edge_hop_radius: f64,
    /// Play animations: edges and nodes with `style.animated` move, using CSS that viewers
    /// asking for reduced motion skip. When off, the drawing is the same, only still.
    #[serde(default = "default_animations")]
    pub animations: bool,
    /// Draw the animations frozen at this moment, as plain attributes instead of CSS, for
    /// rasterizers that ignore CSS animation (frames of an animated PNG, for example).
    #[serde(skip)]
    pub clock: Option<motion::Clock>,
}

const fn default_animations() -> bool {
    true
}

const fn default_edge_hops() -> bool {
    true
}

const fn default_edge_hop_radius() -> f64 {
    5.0
}

impl Default for SvgRenderOptions {
    fn default() -> Self {
        Self {
            background: "#ffffff".to_owned(),
            font_family: "Inter, ui-sans-serif, system-ui, sans-serif".to_owned(),
            render_ports: true,
            frame: None,
            edge_corner_radius: 0.0,
            edge_hops: default_edge_hops(),
            edge_hop_radius: default_edge_hop_radius(),
            animations: default_animations(),
            clock: None,
        }
    }
}

/// Render a [`LayoutResult`] into deterministic, analyzer-compatible SVG text.
#[must_use]
pub fn render_svg(layout: &LayoutResult, options: &SvgRenderOptions) -> String {
    let layout = diff::paint(layout);
    let (layout, gradients) = gradient::resolve(layout.as_ref());
    let layout = layout.as_ref();
    let legend = diff::has_legend(layout);
    let mut out = String::with_capacity(8192);
    let mut w = layout.canvas.width;
    let mut h = layout.canvas.height;
    // Captions carried outside their boxes may reach past the laid-out canvas.
    let mut left = 0.0_f64;
    for node in layout.nodes.iter().filter(|n| !n.is_container) {
        let frame = leaf_caption(node).frame;
        if frame.y < node.bbox.bottom() {
            continue;
        }
        left = left.min(frame.x - 4.0);
        w = w.max(frame.right() + 4.0);
        h = h.max(frame.bottom() + 4.0);
    }
    w -= left;
    if legend {
        w = w.max(diff::LEGEND_WIDTH);
        h += diff::LEGEND_HEIGHT;
    }

    writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphfu-engine" viewBox="{left} 0 {w:.2} {h:.2}" width="{w:.2}" height="{h:.2}" font-family="{}">"#,
        escape_xml(&options.font_family)
    ).unwrap_or_default();
    let (mut painted_edges, mut painted_ports) = attachments::resolve(layout);
    painted_edges.retain(|e| e.style.change != Some(Change::Absent));
    painted_ports.retain(|p| {
        !layout
            .nodes
            .iter()
            .any(|n| n.id == p.node_id && n.style.change == Some(Change::Absent))
    });
    let palette = arrow_palette(&painted_edges);
    emit_defs(&mut out, &palette, &gradients);
    let style_at = out.len();
    let mut motion = motion::Motion::new(options.animations, options.clock);
    writeln!(
        out,
        r#"  <rect{} width="{w:.2}" height="{h:.2}" fill="{}" />"#,
        if left < 0.0 {
            format!(r#" x="{left}""#)
        } else {
            String::new()
        },
        escape_xml(&options.background)
    )
    .unwrap_or_default();

    let depth_map = compute_container_depths(&layout.nodes);
    let mut containers: Vec<&NodeLayout> = layout.nodes.iter().filter(|n| n.is_container).collect();
    containers.sort_by_key(|c| depth_map.get(c.id.as_str()).copied().unwrap_or(0));

    for container in containers {
        emit_container(&mut out, container);
    }

    let hop_plan = if options.edge_hops {
        crate::hops::plan_hops_for(
            &layout.nodes,
            &painted_edges,
            options.edge_hop_radius,
            options.edge_corner_radius,
        )
    } else {
        Vec::new()
    };
    let no_hops: Vec<Vec<Hop>> = Vec::new();
    // Behind the edges, so a stacked copy never hides an arrowhead.
    for node in layout
        .nodes
        .iter()
        .filter(|n| !n.is_container && paints_shape(n))
    {
        let fill = node.style.fill.as_deref().unwrap_or("#ffffff");
        let stroke = node.style.stroke.as_deref().unwrap_or("#334155");
        let sw = node.style.stroke_width.unwrap_or(1.5);
        let rx = node_radius(node);
        emit_depth(
            &mut out,
            &node.style,
            node.shape,
            node.bbox,
            rx,
            fill,
            stroke,
            sw,
        );
    }
    for (idx, edge) in painted_edges.iter().enumerate() {
        let flow = motion.edge(edge, edge.style.stroke_width.unwrap_or(1.6));
        let ends = arrow_styles(edge)
            .map(|end| palette.iter().position(|style| *style == end).unwrap_or(0));
        emit_edge_path(
            &mut out,
            edge,
            options.edge_corner_radius,
            hop_plan.get(idx).unwrap_or(&no_hops),
            ends,
            flow.as_ref(),
        );
    }

    for node in layout.nodes.iter().filter(|n| !n.is_container) {
        let node_motion = motion.node(&node.id, &node.style, !node.style.led.is_empty());
        emit_node(&mut out, node, &node_motion, &mut motion);
    }

    if options.render_ports {
        for port in &painted_ports {
            let owner = layout.nodes.iter().find(|n| n.id == port.node_id);
            if owner.is_some_and(|n| n.shape == NodeShape::SqlTable) {
                continue;
            }
            let change = owner.and_then(|n| n.style.change);
            diff::with_its_owner(&mut out, change, |out| emit_port(out, port));
        }
    }

    // Paint edge labels last so adjacent boxes never cover them, with a white halo.
    for edge in &layout.edges {
        if edge.style.change != Some(Change::Absent) {
            emit_edge_label(&mut out, edge);
        }
    }
    emit_end_labels(&mut out, layout);
    if let Some(frame) = &options.frame {
        emit_frame(&mut out, frame, w, h);
    }
    if legend {
        diff::emit_legend(&mut out, layout, Point::new(0.0, layout.canvas.height));
    }

    out.push_str("</svg>\n");
    out.insert_str(style_at, &motion.style_element());
    out
}

const DEFAULT_EDGE_STROKE: &str = "#475569";

fn edge_stroke(edge: &EdgeLayout) -> &str {
    edge.style.stroke.as_deref().unwrap_or(DEFAULT_EDGE_STROKE)
}

/// Cardinality marks and diamonds are unreadable at the size of a plain arrowhead.
const fn marker_length(marker: EdgeMarker) -> f64 {
    if matches!(
        marker,
        EdgeMarker::One | EdgeMarker::OneRequired | EdgeMarker::Many | EdgeMarker::ManyRequired
    ) {
        14.0
    } else {
        10.0
    }
}

/// The source and target markers. A marker grows with a thick line, which would otherwise
/// swallow it, and shrinks only when the terminal run cannot fit its length.
fn arrow_styles(edge: &EdgeLayout) -> [(&str, f64, EdgeMarker); 2] {
    let tail = edge.style.tail.unwrap_or(edge.style.head);
    let thick = edge.style.stroke_width.unwrap_or(1.6) * 3.5;
    let mut length = marker_length(edge.style.head)
        .max(marker_length(tail))
        .max(thick);
    if edge.directed
        && let Some([a, b]) = edge.polyline.last_chunk()
    {
        length = length.min(a.manhattan(*b));
    }
    if edge.bidirectional
        && let Some([a, b]) = edge.polyline.first_chunk()
    {
        let available = a.manhattan(*b);
        length = length.min(if edge.polyline.len() == 2 && edge.directed {
            available * 0.5
        } else {
            available
        });
    }
    [tail, edge.style.head].map(|marker| (edge_stroke(edge), length, marker))
}

fn arrow_palette(edges: &[EdgeLayout]) -> Vec<(&str, f64, EdgeMarker)> {
    let mut palette = Vec::new();
    for edge in edges {
        let [tail, head] = arrow_styles(edge);
        for (carried, style) in [(edge.directed, head), (edge.bidirectional, tail)] {
            if carried && style.2 != EdgeMarker::Unmarked && !palette.contains(&style) {
                palette.push(style);
            }
        }
    }
    palette
}

fn emit_defs(out: &mut String, palette: &[(&str, f64, EdgeMarker)], gradients: &str) {
    out.push_str("  <defs>\n");
    out.push_str(gradients);
    for (i, (color, size, head)) in palette.iter().enumerate() {
        let color = escape_xml(color);
        // Every head is drawn in a 12x12 box with its tip at the right middle, over the line's
        // end; hollow ones are filled white so the line does not show through.
        let shape = match head {
            EdgeMarker::Arrow => {
                format!(r#"<path d="M 0 1.5 L 12 6 L 0 10.5 z" fill="{color}" />"#)
            }
            EdgeMarker::Open => format!(
                r#"<path d="M 0.5 1.5 L 11.5 6 L 0.5 10.5" fill="none" stroke="{color}" stroke-width="1.4" stroke-linejoin="round" />"#
            ),
            EdgeMarker::Triangle => format!(
                r##"<path d="M 0.6 0.8 L 11.4 6 L 0.6 11.2 z" fill="#ffffff" stroke="{color}" stroke-width="1.2" stroke-linejoin="round" />"##
            ),
            EdgeMarker::Diamond => format!(
                r##"<path d="M 0.6 6 L 6 1.2 L 11.4 6 L 6 10.8 z" fill="#ffffff" stroke="{color}" stroke-width="1.2" stroke-linejoin="round" />"##
            ),
            EdgeMarker::DiamondFilled => format!(
                r#"<path d="M 0.6 6 L 6 1.2 L 11.4 6 L 6 10.8 z" fill="{color}" stroke="{color}" stroke-width="1.2" stroke-linejoin="round" />"#
            ),
            EdgeMarker::Circle => format!(
                r##"<circle cx="6" cy="6" r="5.2" fill="#ffffff" stroke="{color}" stroke-width="1.2" />"##
            ),
            EdgeMarker::CircleFilled => format!(
                r#"<circle cx="6" cy="6" r="5.2" fill="{color}" stroke="{color}" stroke-width="1.2" />"#
            ),
            EdgeMarker::Box => format!(
                r##"<path d="M 1 1 H 11.4 V 11 H 1 z" fill="#ffffff" stroke="{color}" stroke-width="1.2" />"##
            ),
            EdgeMarker::BoxFilled => format!(
                r#"<path d="M 1 1 H 11.4 V 11 H 1 z" fill="{color}" stroke="{color}" stroke-width="1.2" />"#
            ),
            EdgeMarker::Cross => format!(
                r#"<path d="M 2 1.5 L 11 10.5 M 11 1.5 L 2 10.5" fill="none" stroke="{color}" stroke-width="1.6" />"#
            ),
            EdgeMarker::One => format!(
                r##"<circle cx="3" cy="6" r="2.6" fill="#ffffff" stroke="{color}" stroke-width="1.1" /><path d="M 8.5 1 V 11" fill="none" stroke="{color}" stroke-width="1.3" />"##
            ),
            EdgeMarker::OneRequired => format!(
                r#"<path d="M 5 1 V 11 M 8.5 1 V 11" fill="none" stroke="{color}" stroke-width="1.3" />"#
            ),
            EdgeMarker::Many => format!(
                r##"<circle cx="2.8" cy="6" r="2.4" fill="#ffffff" stroke="{color}" stroke-width="1.1" /><path d="M 12 0.8 L 5.4 6 L 12 11.2" fill="none" stroke="{color}" stroke-width="1.3" />"##
            ),
            EdgeMarker::ManyRequired => format!(
                r#"<path d="M 2.5 1 V 11 M 12 0.8 L 4 6 L 12 11.2" fill="none" stroke="{color}" stroke-width="1.3" />"#
            ),
            EdgeMarker::Unmarked => String::new(),
        };
        writeln!(
            out,
            r#"    <marker id="gl-arrow-{i}" viewBox="0 0 12 12" refX="12" refY="6" markerWidth="{size:.2}" markerHeight="{size:.2}" markerUnits="userSpaceOnUse" orient="auto-start-reverse">
      {shape}
    </marker>"#
        ).unwrap_or_default();
    }
    out.push_str("  </defs>\n");
}

fn compute_container_depths(nodes: &[NodeLayout]) -> BTreeMap<&str, usize> {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let mut depths = BTreeMap::new();
    for node in nodes {
        let mut depth = 0_usize;
        let mut cur = node.parent_id.as_deref();
        while let Some(pid) = cur {
            depth = depth.saturating_add(1);
            cur = parent_of.get(pid).copied().flatten();
            if depth > nodes.len() {
                break;
            }
        }
        depths.insert(node.id.as_str(), depth);
    }
    depths
}

fn emit_container(out: &mut String, container: &NodeLayout) {
    let b = container.bbox;
    let fill = container.style.fill.as_deref().unwrap_or("#f8fafc");
    let stroke = container.style.stroke.as_deref().unwrap_or("#94a3b8");
    let font_color = container.style.font_color.as_deref().unwrap_or("#0f172a");
    let sw = container.style.stroke_width.unwrap_or(1.5);
    let rx = node_radius(container);
    let dash_attr = container
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));

    writeln!(
        out,
        r#"  <g data-container-id="{}"{}>"#,
        escape_xml(&container.id),
        diff::container_attrs(container.style.change)
    )
    .unwrap_or_default();
    emit_depth(
        out,
        &container.style,
        NodeShape::Rectangle,
        b,
        rx,
        fill,
        stroke,
        sw,
    );
    writeln!(
        out,
        r#"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{rx:.1}" fill="{}" stroke="{}" stroke-width="{sw:.1}"{dash_attr} />"#,
        b.x,
        b.y,
        b.width,
        b.height,
        escape_xml(fill),
        escape_xml(stroke)
    ).unwrap_or_default();
    if container.style.double_border {
        emit_inner_outline(out, NodeShape::Rectangle, b, rx, stroke, sw, &dash_attr);
    }
    if let Some(icon) = container.style.icon.as_deref().filter(|i| is_picture(i)) {
        let corner = Rect::new(
            b.right() - ICON_SIDE - ICON_INSET,
            b.y + ICON_INSET,
            ICON_SIDE,
            ICON_SIDE,
        );
        emit_picture(out, icon, corner);
    }
    if !container.label.is_empty() {
        let display = clean_display_text(NodeShape::Text, &container.label);
        let lines: Vec<&str> = display.lines().collect();
        if lines.len() <= 1 {
            let text_line = lines.first().copied().unwrap_or(container.label.as_str());
            writeln!(
                out,
                r#"    <text x="{:.2}" y="{:.2}" font-size="13" font-weight="600" fill="{}">{}</text>"#,
                b.x + 12.0,
                b.y + 20.0,
                escape_xml(font_color),
                escape_xml(text_line)
            ).unwrap_or_default();
        } else {
            write!(
                out,
                r#"    <text x="{:.2}" y="{:.2}" font-size="13" font-weight="600" fill="{}">"#,
                b.x + 12.0,
                b.y + 20.0,
                escape_xml(font_color)
            )
            .unwrap_or_default();
            for (idx, line) in lines.into_iter().enumerate() {
                let dy = if idx == 0 { 0.0 } else { 15.5 };
                write!(
                    out,
                    r#"<tspan x="{:.2}" dy="{dy:.1}">{}</tspan>"#,
                    b.x + 12.0,
                    escape_xml(line)
                )
                .unwrap_or_default();
            }
            out.push_str("</text>\n");
        }
    }
    diff::emit_badge(out, Point::new(b.right(), b.y), container.style.change);
    out.push_str("  </g>\n");
}

fn node_radius(node: &NodeLayout) -> f64 {
    if node.is_container {
        return node.style.border_radius.unwrap_or(6.0);
    }
    if node.shape == NodeShape::Queue {
        return (node.bbox.height * 0.48).min(24.0);
    }
    node.style
        .border_radius
        .unwrap_or(if node.shape == NodeShape::Rounded {
            10.0
        } else {
            4.0
        })
}

/// Distance between the two outlines of a node with a double border.
const DOUBLE_BORDER_GAP: f64 = 4.0;

fn paints_shape(node: &NodeLayout) -> bool {
    let has_explicit_box_style = node.style.fill.is_some()
        || node.style.stroke.is_some()
        || node.style.stroke_width.is_some()
        || node.style.border_radius.is_some();
    node.shape != NodeShape::Text || has_explicit_box_style
}

fn emit_node(
    out: &mut String,
    node: &NodeLayout,
    node_motion: &motion::NodeMotion,
    motion: &mut motion::Motion,
) {
    let b = node.bbox;
    let fill = node.style.fill.as_deref().unwrap_or("#ffffff");
    let stroke = node.style.stroke.as_deref().unwrap_or("#334155");
    let font_color = node.style.font_color.as_deref().unwrap_or("#0f172a");
    let sw = node.style.stroke_width.unwrap_or(1.5);
    let dash_attr = node
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));

    writeln!(
        out,
        r#"  <g data-node-id="{}"{}{}>"#,
        escape_xml(&node.id),
        node_motion.group_attr,
        diff::attrs(node.style.change)
    )
    .unwrap_or_default();
    if node_motion.pulse {
        emit_pulse(out, node, stroke, &motion.pulse_attrs(node_motion));
    }
    let picture = node.style.icon.as_deref().filter(|i| is_picture(i));
    let image = node.shape == NodeShape::Image && picture.is_some();
    if paints_shape(node) && !image {
        emit_node_shape(
            out,
            node.shape,
            b,
            node_radius(node),
            fill,
            stroke,
            sw,
            &dash_attr,
        );
        if node.style.double_border {
            emit_inner_outline(
                out,
                node.shape,
                b,
                node_radius(node),
                stroke,
                sw,
                &dash_attr,
            );
        }
    }
    if let Some(icon) = picture {
        let place = if image {
            let below = leaf_caption(node).line_height() * node.label.lines().count().to_f64();
            Rect::new(b.x, b.y, b.width, b.height - below)
        } else {
            Rect::new(b.x + ICON_INSET, b.y + ICON_INSET, ICON_SIDE, ICON_SIDE)
        };
        emit_picture(out, icon, place);
    }

    if matches!(node.shape, NodeShape::SqlTable | NodeShape::Class) && !node.detail_lines.is_empty()
    {
        emit_structured_node_text(out, node, b, stroke, font_color);
    } else {
        let caption = leaf_caption(node);
        emit_centered_label(
            out,
            caption.frame,
            &caption.text,
            font_color,
            caption.font_size,
            caption.bold,
        );
    }
    if let Some(light) = &node_motion.light {
        emit_led(out, node, light);
    }
    diff::emit_badge(out, Point::new(b.right(), b.y), node.style.change);
    out.push_str("  </g>\n");
}

/// How far a stacked copy or a raised face stands off its shape.
const DEPTH: f64 = 10.0;

/// Whatever lies behind a shape: its shadow, the rest of its stack, or its raised faces.
#[expect(
    clippy::too_many_arguments,
    reason = "the same paint as `emit_node_shape`"
)]
fn emit_depth(
    out: &mut String,
    style: &VisualStyle,
    shape: NodeShape,
    b: Rect,
    rx: f64,
    fill: &str,
    stroke: &str,
    sw: f64,
) {
    let behind = Rect::new(b.x + DEPTH, b.y - DEPTH, b.width, b.height);
    if style.shadow {
        out.push_str("    <g data-shadow=\"\" opacity=\"0.18\">\n");
        let cast = Rect::new(b.x + 4.0, b.y + 5.0, b.width, b.height);
        emit_node_shape(out, shape, cast, rx, "#000000", "none", 0.0, "");
        out.push_str("    </g>\n");
    }
    if style.multiple {
        emit_node_shape(out, shape, behind, rx, fill, stroke, sw, "");
    }
    if style.three_d {
        if matches!(shape, NodeShape::Rectangle | NodeShape::Square) {
            let (right, bottom, d) = (b.right(), b.bottom(), DEPTH);
            let top = format!(
                "{:.2},{:.2} {:.2},{:.2} {:.2},{:.2} {right:.2},{:.2}",
                b.x,
                b.y,
                b.x + d,
                b.y - d,
                right + d,
                b.y - d,
                b.y
            );
            let side = format!(
                "{right:.2},{:.2} {:.2},{:.2} {:.2},{:.2} {right:.2},{bottom:.2}",
                b.y,
                right + d,
                b.y - d,
                right + d,
                bottom - d
            );
            for face in [top, side] {
                writeln!(
                    out,
                    r#"    <polygon data-face="" points="{face}" fill="{}" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round" />"#,
                    escape_xml(fill),
                    escape_xml(stroke)
                )
                .unwrap_or_default();
                writeln!(
                    out,
                    r##"    <polygon points="{face}" fill="#000000" opacity="0.12" />"##
                )
                .unwrap_or_default();
            }
        } else {
            emit_node_shape(out, shape, behind, rx, fill, stroke, sw, "");
        }
    }
}

/// The second outline of a double border, inside the first and without a fill of its own.
fn emit_inner_outline(
    out: &mut String,
    shape: NodeShape,
    b: Rect,
    rx: f64,
    stroke: &str,
    sw: f64,
    dash_attr: &str,
) {
    let inner = b.expand(-DOUBLE_BORDER_GAP);
    if inner.width > 0.0 && inner.height > 0.0 {
        let rx = (rx - DOUBLE_BORDER_GAP).max(0.0);
        emit_node_shape(out, shape, inner, rx, "none", stroke, sw, dash_attr);
    }
}

fn emit_picture(out: &mut String, href: &str, place: Rect) {
    writeln!(
        out,
        r#"    <image href="{}" x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" preserveAspectRatio="xMidYMid meet" />"#,
        escape_xml(href),
        place.x,
        place.y,
        place.width,
        place.height
    )
    .unwrap_or_default();
}

/// The border of the diagram as a whole, just inside the canvas.
fn emit_frame(out: &mut String, frame: &VisualStyle, width: f64, height: f64) {
    let Some(stroke) = frame
        .stroke
        .as_deref()
        .or_else(|| frame.stroke_width.map(|_| "#334155"))
    else {
        return;
    };
    let sw = frame.stroke_width.unwrap_or(1.5);
    let dash = frame
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    let rx = frame.border_radius.unwrap_or(0.0);
    let b = Rect::new(0.0, 0.0, width, height).expand(-(sw * 0.5 + 1.0));
    emit_node_shape(out, NodeShape::Rectangle, b, rx, "none", stroke, sw, &dash);
    if frame.double_border {
        emit_inner_outline(
            out,
            NodeShape::Rectangle,
            b.expand(-sw),
            rx,
            stroke,
            sw,
            &dash,
        );
    }
}

/// The outline a pulsing node swells and fades from (invisible in a still drawing).
fn emit_pulse(out: &mut String, node: &NodeLayout, stroke: &str, attrs: &str) {
    let b = node.bbox;
    let c = b.center();
    if matches!(node.shape, NodeShape::Circle | NodeShape::Oval) {
        let (rx, ry) = if node.shape == NodeShape::Circle {
            let r = b.width.min(b.height) * 0.5;
            (r, r)
        } else {
            (b.width * 0.5, b.height * 0.5)
        };
        writeln!(
            out,
            r#"    <ellipse cx="{:.2}" cy="{:.2}" rx="{rx:.2}" ry="{ry:.2}" stroke="{}"{} />"#,
            c.x,
            c.y,
            escape_xml(stroke),
            attrs
        )
        .unwrap_or_default();
    } else {
        writeln!(
            out,
            r#"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{:.1}" stroke="{}"{} />"#,
            b.x,
            b.y,
            b.width,
            b.height,
            node_radius(node),
            escape_xml(stroke),
            attrs
        ).unwrap_or_default();
    }
}

/// A status light in the node's top right corner.
fn emit_led(out: &mut String, node: &NodeLayout, light: &motion::Light) {
    let Some(color) = light
        .fill
        .as_deref()
        .or_else(|| node.style.led.first().map(String::as_str))
    else {
        return;
    };
    let b = node.bbox;
    let r = (b.width.min(b.height) * 0.08).clamp(3.0, 5.0);
    let inset = r + 5.0;
    let opacity = if light.dim {
        format!(r#" opacity="{}""#, light.opacity().unwrap_or_default())
    } else {
        String::new()
    };
    writeln!(
        out,
        r##"    <circle class="{}" cx="{:.2}" cy="{:.2}" r="{r:.1}" fill="{}"{opacity} stroke="#0f172a" stroke-opacity=".35" stroke-width="1" />"##,
        motion::LED_CLASS,
        b.right() - inset,
        b.y + inset,
        escape_xml(color)
    ).unwrap_or_default();
}

#[expect(clippy::too_many_arguments, reason = "SVG shape emission attributes")]
fn emit_node_shape(
    out: &mut String,
    shape: NodeShape,
    b: Rect,
    rx: f64,
    fill: &str,
    stroke: &str,
    sw: f64,
    dash_attr: &str,
) {
    if shape == NodeShape::Circle {
        let r = b.width.min(b.height) * 0.5;
        let c = b.center();
        writeln!(
            out,
            r#"    <circle cx="{:.2}" cy="{:.2}" r="{r:.2}" fill="{}" stroke="{}" stroke-width="{sw:.1}"{dash_attr} />"#,
            c.x,
            c.y,
            escape_xml(fill),
            escape_xml(stroke)
        ).unwrap_or_default();
    } else if shape == NodeShape::Oval {
        let c = b.center();
        writeln!(
            out,
            r#"    <ellipse cx="{:.2}" cy="{:.2}" rx="{:.2}" ry="{:.2}" fill="{}" stroke="{}" stroke-width="{sw:.1}"{dash_attr} />"#,
            c.x,
            c.y,
            b.width * 0.5,
            b.height * 0.5,
            escape_xml(fill),
            escape_xml(stroke)
        ).unwrap_or_default();
    } else if let Some(points) = polygon_points(shape, b) {
        let coords = points
            .iter()
            .map(|p| format!("{:.2},{:.2}", p.x, p.y))
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            out,
            r#"    <polygon points="{coords}" fill="{}" stroke="{}" stroke-width="{sw:.1}"{dash_attr} />"#,
            escape_xml(fill),
            escape_xml(stroke)
        ).unwrap_or_default();
    } else if let Some(path_d) = build_special_shape_path(shape, b) {
        writeln!(
            out,
            r#"    <path d="{path_d}" fill="{}" stroke="{}" stroke-width="{sw:.1}" stroke-linejoin="round"{dash_attr} />"#,
            escape_xml(fill),
            escape_xml(stroke)
        ).unwrap_or_default();
    } else {
        writeln!(
            out,
            r#"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{rx:.1}" fill="{}" stroke="{}" stroke-width="{sw:.1}"{dash_attr} />"#,
            b.x,
            b.y,
            b.width,
            b.height,
            escape_xml(fill),
            escape_xml(stroke)
        ).unwrap_or_default();
    }
}

fn polygon_points(shape: NodeShape, b: Rect) -> Option<Vec<Point>> {
    let c = b.center();
    if shape == NodeShape::Diamond {
        Some(vec![
            Point::new(c.x, b.y),
            Point::new(b.right(), c.y),
            Point::new(c.x, b.bottom()),
            Point::new(b.x, c.y),
        ])
    } else if shape == NodeShape::Hexagon {
        let inset = (b.width * 0.16).min(18.0);
        Some(vec![
            Point::new(b.x + inset, b.y),
            Point::new(b.right() - inset, b.y),
            Point::new(b.right(), c.y),
            Point::new(b.right() - inset, b.bottom()),
            Point::new(b.x + inset, b.bottom()),
            Point::new(b.x, c.y),
        ])
    } else {
        None
    }
}

pub(crate) fn cylinder_radius(b: Rect) -> f64 {
    (b.height * 0.14).clamp(5.0, 12.0).min(b.height * 0.35)
}

fn build_special_shape_path(shape: NodeShape, b: Rect) -> Option<String> {
    let (x, y, r, bot) = (b.x, b.y, b.right(), b.bottom());
    match shape {
        NodeShape::Cylinder => {
            let ry = cylinder_radius(b);
            let rx_half = (b.width * 0.5).max(1.0);
            let top_y = y + ry;
            let bot_y = bot - ry;
            Some(format!(
                "M {x:.2},{top_y:.2} A {rx_half:.2},{ry:.2} 0 0 1 {r:.2},{top_y:.2} L {r:.2},{bot_y:.2} A {rx_half:.2},{ry:.2} 0 0 1 {x:.2},{bot_y:.2} Z M {x:.2},{top_y:.2} A {rx_half:.2},{ry:.2} 0 0 0 {r:.2},{top_y:.2} A {rx_half:.2},{ry:.2} 0 0 1 {x:.2},{top_y:.2}"
            ))
        }
        NodeShape::Document => {
            let wave = (b.height * 0.12).clamp(6.0, 14.0).min(b.height * 0.3);
            let q1 = x + b.width * 0.25;
            let mx = x + b.width * 0.5;
            let q3 = x + b.width * 0.75;
            let br = bot - wave * 0.75;
            let mid_y = bot - wave * 0.5;
            let bl = bot - wave * 0.25;
            let c3 = bot - wave * 1.15;
            Some(format!(
                "M {x:.2},{y:.2} L {r:.2},{y:.2} L {r:.2},{br:.2} Q {q3:.2},{c3:.2} {mx:.2},{mid_y:.2} Q {q1:.2},{bot:.2} {x:.2},{bl:.2} Z"
            ))
        }
        NodeShape::Package => {
            let tab_h = (b.height * 0.20).clamp(8.0, 16.0).min(b.height * 0.4);
            let tab_w = (b.width * 0.42)
                .clamp(24.0, 64.0)
                .min((b.width - 14.0).max(8.0));
            let seam_x = (x + tab_w + 6.0).min(r);
            let body_y = y + tab_h;
            Some(format!(
                "M {x:.2},{y:.2} L {:.2},{y:.2} L {seam_x:.2},{body_y:.2} L {r:.2},{body_y:.2} L {r:.2},{bot:.2} L {x:.2},{bot:.2} Z M {x:.2},{body_y:.2} L {seam_x:.2},{body_y:.2} L {x:.2},{body_y:.2}",
                x + tab_w
            ))
        }
        NodeShape::Callout => {
            let tail_h = (b.height * 0.18).clamp(6.0, 12.0).min(b.height * 0.35);
            let body_bot = bot - tail_h;
            let tip_l = (x + (b.width * 0.16).max(8.0)).min(r - 12.0);
            let tip_x = (x + (b.width * 0.22).max(12.0)).min(r - 6.0);
            let tip_r = (x + (b.width * 0.34).max(20.0)).min(r - 4.0);
            Some(format!(
                "M {x:.2},{y:.2} L {r:.2},{y:.2} L {r:.2},{body_bot:.2} L {tip_r:.2},{body_bot:.2} L {tip_x:.2},{bot:.2} L {tip_l:.2},{body_bot:.2} L {x:.2},{body_bot:.2} Z"
            ))
        }
        NodeShape::Person => {
            let cx = f64::midpoint(x, r);
            let head_r = (b.width * 0.14).min(b.height * 0.14).clamp(4.5, 9.0);
            let head_top = y + 2.0;
            let neck_y = head_top + head_r * 1.85;
            let shoulder_y = (neck_y + b.height * 0.16).min(bot - 8.0);
            let hl = cx - head_r * 0.42;
            let hr = cx + head_r * 0.42;
            let c_hw = head_r * 1.15;
            Some(format!(
                "M {cx:.2},{head_top:.2} C {:.2},{head_top:.2} {:.2},{neck_y:.2} {hr:.2},{neck_y:.2} C {:.2},{neck_y:.2} {:.2},{shoulder_y:.2} {:.2},{:.2} Q {:.2},{bot:.2} {:.2},{bot:.2} L {:.2},{bot:.2} Q {:.2},{bot:.2} {:.2},{:.2} C {:.2},{shoulder_y:.2} {:.2},{neck_y:.2} {hl:.2},{neck_y:.2} C {:.2},{neck_y:.2} {:.2},{head_top:.2} {cx:.2},{head_top:.2} Z",
                cx + c_hw,
                cx + c_hw,
                r - 2.0,
                r - 2.0,
                r - 2.0,
                bot - 4.0,
                r - 2.0,
                r - 6.0,
                x + 6.0,
                x + 2.0,
                x + 2.0,
                bot - 4.0,
                x + 2.0,
                x + 2.0,
                cx - c_hw,
                cx - c_hw,
            ))
        }
        NodeShape::Cloud => {
            let width = b.width;
            let height = b.height;
            let yb = bot - 2.0;
            Some(format!(
                "M {:.2},{yb:.2} C {:.2},{yb:.2} {:.2},{:.2} {:.2},{:.2} C {:.2},{:.2} {:.2},{:.2} {:.2},{:.2} C {:.2},{:.2} {:.2},{:.2} {:.2},{:.2} C {:.2},{:.2} {:.2},{yb:.2} {:.2},{yb:.2} Z",
                x + width * 0.18,
                x,
                x,
                y + height * 0.42,
                x + width * 0.22,
                y + height * 0.36,
                x + width * 0.20,
                y + 1.0,
                x + width * 0.52,
                y - 1.0,
                x + width * 0.58,
                y + height * 0.22,
                x + width * 0.72,
                y + height * 0.06,
                x + width * 0.90,
                y + height * 0.24,
                x + width * 0.84,
                y + height * 0.44,
                r,
                y + height * 0.48,
                r,
                x + width * 0.82,
            ))
        }
        NodeShape::Step => {
            let tip = (b.width * 0.14).clamp(8.0, 18.0);
            let cy = f64::midpoint(y, bot);
            Some(format!(
                "M {x:.2},{y:.2} L {:.2},{y:.2} L {r:.2},{cy:.2} L {:.2},{bot:.2} L {x:.2},{bot:.2} L {:.2},{cy:.2} Z",
                r - tip,
                r - tip,
                x + tip
            ))
        }
        NodeShape::StoredData => {
            let bow = (b.width * 0.12).clamp(8.0, 16.0);
            let cy = f64::midpoint(y, bot);
            Some(format!(
                "M {:.2},{y:.2} L {r:.2},{y:.2} Q {:.2},{cy:.2} {r:.2},{bot:.2} L {:.2},{bot:.2} Q {x:.2},{cy:.2} {:.2},{y:.2} Z",
                x + bow,
                r - bow,
                x + bow,
                x + bow
            ))
        }
        NodeShape::Rectangle
        | NodeShape::Rounded
        | NodeShape::Square
        | NodeShape::Circle
        | NodeShape::Oval
        | NodeShape::Diamond
        | NodeShape::Hexagon
        | NodeShape::Queue
        | NodeShape::Parallelogram
        | NodeShape::Text
        | NodeShape::SqlTable
        | NodeShape::Image
        | NodeShape::Class => None,
    }
}

/// The `detail_lines` entry of a class that is drawn as a line between compartments.
pub const CLASS_DIVIDER: &str = "---";

/// The height a [`CLASS_DIVIDER`] takes, less than a row's.
pub(crate) const CLASS_DIVIDER_HEIGHT: f64 = 10.0;

fn emit_structured_node_text(
    out: &mut String,
    node: &NodeLayout,
    b: Rect,
    stroke: &str,
    font_color: &str,
) {
    let header_y = b.y + 22.0;
    let divider_y = (b.y + 32.0).min(b.bottom() - 6.0);
    writeln!(
        out,
        r#"    <text x="{:.2}" y="{header_y:.2}" text-anchor="middle" font-size="13" font-weight="700" fill="{}">{}</text>"#,
        b.center().x,
        escape_xml(font_color),
        escape_xml(&node.label)
    ).unwrap_or_default();
    writeln!(
        out,
        r#"    <line x1="{:.2}" y1="{divider_y:.2}" x2="{:.2}" y2="{divider_y:.2}" stroke="{}" stroke-width="1.0" />"#,
        b.x,
        b.right(),
        escape_xml(stroke)
    ).unwrap_or_default();
    let mut row_y = divider_y + 18.0;
    for line in &node.detail_lines {
        if row_y > b.bottom() - 4.0 {
            break;
        }
        if node.shape == NodeShape::Class && line == CLASS_DIVIDER {
            // A line between the compartments of a class (attributes, methods).
            let y = row_y - 13.0;
            writeln!(
                out,
                r#"    <line x1="{:.2}" y1="{y:.2}" x2="{:.2}" y2="{y:.2}" stroke="{}" stroke-width="1.0" />"#,
                b.x,
                b.right(),
                escape_xml(stroke)
            ).unwrap_or_default();
            row_y += CLASS_DIVIDER_HEIGHT;
            continue;
        }
        writeln!(
            out,
            r#"    <text x="{:.2}" y="{row_y:.2}" font-size="11.5" fill="{}">{}</text>"#,
            b.x + 10.0,
            escape_xml(font_color),
            escape_xml(line)
        )
        .unwrap_or_default();
        row_y += 22.0;
    }
}

/// A leaf's caption as [`emit_centered_label`] draws it: the cleaned text, its font, and the
/// frame it is centred in.
pub(crate) struct LeafCaption {
    pub(crate) text: String,
    pub(crate) font_size: f64,
    pub(crate) bold: bool,
    pub(crate) frame: Rect,
}

impl LeafCaption {
    /// Line pitch of the caption's lines, as [`emit_centered_label`] spaces them.
    pub(crate) fn line_height(&self) -> f64 {
        18.0 * (self.font_size / 14.0).max(0.75)
    }

    /// Baseline of the caption's first line.
    pub(crate) fn first_baseline(&self) -> f64 {
        let lines = self.text.lines().count();
        if lines <= 1 {
            self.frame.center().y + self.font_size * 0.35
        } else {
            let total_h = lines.to_f64() * self.line_height();
            self.frame.center().y - total_h * 0.5 + self.line_height() * 0.72
        }
    }
}

pub(crate) fn leaf_caption(node: &NodeLayout) -> LeafCaption {
    let b = node.bbox;
    let font_size = node.style.font_size.unwrap_or(13.5);
    let bold = node.label.contains("**")
        || node.label.trim_start().starts_with('#')
        || (node.shape == NodeShape::Text && font_size >= 18.0);
    let frame = if node.shape == NodeShape::Image {
        // The label sits under the picture.
        let below = 18.0 * (font_size / 14.0).max(0.75) * node.label.lines().count().to_f64();
        Rect::new(b.x, b.bottom() - below, b.width, below)
    } else if node.shape == NodeShape::Person {
        Rect::new(b.x, b.y + b.height * 0.24, b.width, b.height * 0.74)
    } else if node.shape == NodeShape::Cylinder {
        let ry = cylinder_radius(b);
        Rect::new(b.x, b.y + 2.0 * ry, b.width, b.height - 3.0 * ry)
    } else {
        b
    };
    let text = clean_display_text(node.shape, &node.label);
    // A box too narrow for its label, as an explicit width can make it, carries it below.
    let (needs, tall) = crate::layout::scorer::rendered_text_box(
        &text,
        font_size,
        bold,
        18.0 * (font_size / 14.0).max(0.75),
    );
    let outside =
        !matches!(node.shape, NodeShape::Text | NodeShape::Image) && needs > b.width + 12.0;
    let frame = if outside {
        // Spare room: Inter, first in the font stack, runs wider than the measured face.
        let room = needs * 1.15;
        Rect::new(b.center().x - room * 0.5, b.bottom() + 4.0, room, tall)
    } else {
        frame
    };
    LeafCaption {
        text,
        font_size,
        bold,
        frame,
    }
}

fn emit_centered_label(
    out: &mut String,
    b: Rect,
    label: &str,
    font_color: &str,
    font_size: f64,
    bold: bool,
) {
    let lines: Vec<&str> = label.lines().collect();
    if lines.is_empty() {
        return;
    }
    let scale = (font_size / 14.0).max(0.75);
    let line_h = 18.0 * scale;
    let weight = if bold { "700" } else { "500" };
    let total_h = lines.len().to_f64() * line_h;
    if lines.len() == 1 {
        let line = lines.first().copied().unwrap_or("");
        writeln!(
            out,
            r#"    <text x="{:.2}" y="{:.2}" text-anchor="middle" font-size="{font_size:.1}" font-weight="{weight}" fill="{}">{}</text>"#,
            b.center().x,
            b.center().y + font_size * 0.35,
            escape_xml(font_color),
            escape_xml(line)
        ).unwrap_or_default();
    } else {
        let start_y = b.center().y - total_h * 0.5 + line_h * 0.72;
        write!(
            out,
            r#"    <text x="{:.2}" y="{start_y:.2}" text-anchor="middle" font-size="{font_size:.1}" font-weight="{weight}" fill="{}">"#,
            b.center().x,
            escape_xml(font_color)
        ).unwrap_or_default();
        for (idx, line) in lines.into_iter().enumerate() {
            let dy = if idx == 0 { 0.0 } else { line_h };
            write!(
                out,
                r#"<tspan x="{:.2}" dy="{dy:.1}">{}</tspan>"#,
                b.center().x,
                escape_xml(line)
            )
            .unwrap_or_default();
        }
        out.push_str("</text>\n");
    }
}

fn emit_edge_path(
    out: &mut String,
    edge: &EdgeLayout,
    corner_radius: f64,
    hops: &[Vec<Hop>],
    [tail_idx, head_idx]: [usize; 2],
    flow: Option<&motion::Flow>,
) {
    let stroke = edge_stroke(edge);
    let sw = edge.style.stroke_width.unwrap_or(1.6);
    let dash_attr = edge
        .style
        .stroke_dash
        .map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d:.1}""#));
    let [tail, head] = arrow_styles(edge).map(|style| style.2);
    let marker_end = if edge.directed && head != EdgeMarker::Unmarked {
        format!(r#" marker-end="url(#gl-arrow-{head_idx})""#)
    } else {
        String::new()
    };
    let marker_start = if edge.bidirectional && tail != EdgeMarker::Unmarked {
        format!(r#" marker-start="url(#gl-arrow-{tail_idx})""#)
    } else {
        String::new()
    };

    let mut port_attrs = String::new();
    for (attr, endpoint) in [("src", &edge.source), ("dst", &edge.target)] {
        if let Some(port) = &endpoint.port_id {
            write!(port_attrs, r#" data-{attr}-port="{}""#, escape_xml(port)).unwrap_or_default();
        }
    }
    let d = polyline_path_d(edge, corner_radius, hops);
    let hop_count: usize = hops.iter().map(Vec::len).sum();
    writeln!(
        out,
        r#"  <g data-edge-id="{}" data-edge-src="{}" data-edge-dst="{}" data-edge-directed="{}" data-edge-hops="{hop_count}"{port_attrs}{} color="{}">"#,
        escape_xml(&edge.id),
        escape_xml(&edge.source.node_id),
        escape_xml(&edge.target.node_id),
        edge.directed,
        diff::attrs(edge.style.change),
        escape_xml(stroke)
    ).unwrap_or_default();
    let flow_class = match flow {
        Some(motion::Flow::Dashes { attrs }) => attrs.clone(),
        _ => String::new(),
    };
    writeln!(
        out,
        r#"    <path d="{d}" fill="none" stroke="{}" stroke-width="{sw:.1}"{dash_attr}{marker_start}{marker_end}{flow_class} />"#,
        escape_xml(stroke)
    ).unwrap_or_default();
    if let Some(motion::Flow::Beads { attrs }) = flow {
        writeln!(
            out,
            r#"    <path d="{d}" stroke="{}"{attrs} />"#,
            escape_xml(stroke)
        )
        .unwrap_or_default();
    }
    out.push_str("  </g>\n");
}

fn emit_edge_label(out: &mut String, edge: &EdgeLayout) {
    let Some(raw_label) = edge.label.as_deref() else {
        return;
    };
    if raw_label.is_empty() {
        return;
    }
    let Some(pos) = edge.label_pos else {
        return;
    };
    let label = clean_display_text(NodeShape::Text, raw_label);
    let lines: Vec<&str> = label.lines().collect();
    if lines.is_empty() {
        return;
    }
    let font_color = edge.style.font_color.as_deref().unwrap_or("#334155");
    let line_h = 14.0_f64;
    let total_h = lines.len().to_f64() * line_h;
    let first_y = pos.y - total_h * 0.5 + line_h * 0.78;
    writeln!(
        out,
        r#"  <g data-label-owner-edge="{}"{}>"#,
        escape_xml(&edge.id),
        diff::attrs(edge.style.change)
    )
    .unwrap_or_default();
    if let Some(fill) = edge.style.label_fill.as_deref() {
        let width = crate::layout::scorer::rendered_text_box(&label, 11.5, false, line_h).0 * 1.15;
        writeln!(
            out,
            r#"    <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" fill="{}" />"#,
            pos.x - width * 0.5 - 4.0,
            pos.y - total_h * 0.5 - 2.0,
            width + 8.0,
            total_h + 4.0,
            escape_xml(fill)
        )
        .unwrap_or_default();
    }
    // A white halo would smother light text on its plate.
    let halo = edge.style.label_fill.as_deref().unwrap_or("#ffffff");
    if lines.len() == 1 {
        let line = lines.first().copied().unwrap_or("");
        writeln!(
            out,
            r#"    <text x="{:.2}" y="{:.2}" text-anchor="middle" font-size="11.5" font-weight="500" paint-order="stroke" stroke="{}" stroke-width="4" stroke-linejoin="round" fill="{}">{}</text>"#,
            pos.x,
            pos.y + 4.0,
            escape_xml(halo),
            escape_xml(font_color),
            escape_xml(line)
        ).unwrap_or_default();
    } else {
        // No whitespace between the lines: it renders as a trailing space on every line but the
        // last, widening the caption and pulling it half a space off its anchor.
        write!(
            out,
            r#"    <text x="{:.2}" y="{first_y:.2}" text-anchor="middle" font-size="11.5" font-weight="500" paint-order="stroke" stroke="{}" stroke-width="4" stroke-linejoin="round" fill="{}">"#,
            pos.x,
            escape_xml(halo),
            escape_xml(font_color)
        ).unwrap_or_default();
        for (idx, line) in lines.into_iter().enumerate() {
            let dy = if idx == 0 { 0.0 } else { line_h };
            write!(
                out,
                r#"<tspan x="{:.2}" dy="{dy:.1}">{}</tspan>"#,
                pos.x,
                escape_xml(line)
            )
            .unwrap_or_default();
        }
        out.push_str("</text>\n");
    }
    out.push_str("  </g>\n");
}

/// The text of each arrowhead, beside its end of the line.
fn emit_end_labels(out: &mut String, layout: &LayoutResult) {
    for label in crate::layout::end_labels::place(&layout.nodes, &layout.edges) {
        let Some(edge) = layout.edges.get(label.edge) else {
            continue;
        };
        if edge.style.change == Some(Change::Absent) {
            continue;
        }
        let anchor = if label.end_anchored { "end" } else { "start" };
        writeln!(
            out,
            r##"  <g data-label-owner-edge="{}"><text data-end-label="{}" x="{:.2}" y="{:.2}" text-anchor="{anchor}" font-size="{END_LABEL_SIZE}" font-weight="500" paint-order="stroke" stroke="#ffffff" stroke-width="4" stroke-linejoin="round" fill="{}">{}</text></g>"##,
            escape_xml(&edge.id),
            escape_xml(&edge.id),
            label.at.x,
            label.at.y,
            escape_xml(edge.style.font_color.as_deref().unwrap_or("#334155")),
            escape_xml(label.text)
        )
        .unwrap_or_default();
    }
}

fn emit_port(out: &mut String, port: &PortLayout) {
    writeln!(
        out,
        r##"  <circle cx="{:.2}" cy="{:.2}" r="2.5" fill="#0ea5e9" data-port-node="{}" data-port-id="{}" />"##,
        port.position.x,
        port.position.y,
        escape_xml(&port.node_id),
        escape_xml(&port.port_id)
    ).unwrap_or_default();
}

/// Append a straight run from `from` to `to`, bridging any planned hops on that run.
fn line_with_hops(d: &mut String, from: Point, to: Point, hops: &[Hop]) {
    let dx = to.x - from.x;
    let dir = if dx >= 0.0 { 1.0 } else { -1.0 };
    let mut run: Vec<&Hop> = hops
        .iter()
        .filter(|h| h.center.x >= from.x.min(to.x) && h.center.x <= from.x.max(to.x))
        .collect();
    run.sort_by(|a, b| (dir * a.center.x).total_cmp(&(dir * b.center.x)));
    for hop in run {
        // Moving +x, a clockwise (sweep=1) arc bulges up (toward smaller y) on screen.
        let sweep = u8::from((dir > 0.0) == hop.up);
        let x0 = hop.center.x - dir * hop.rx;
        let x3 = hop.center.x + dir * hop.rx;
        if hop.rx > hop.ry + 1.5 {
            // Wide multi-track bundle: flat-top C1 stadium bridge deck between two quarter-arcs.
            let r = hop.ry.min(hop.rx * 0.45);
            let dy = if hop.up { -r } else { r };
            let y_top = hop.center.y + dy;
            let x1 = hop.center.x - dir * (hop.rx - r);
            let x2 = hop.center.x + dir * (hop.rx - r);
            write!(
                d,
                " L {x0:.2} {y:.2} A {r:.2} {r:.2} 0 0 {sweep} {x1:.2} {y_top:.2} L {x2:.2} {y_top:.2} A {r:.2} {r:.2} 0 0 {sweep} {x3:.2} {:.2}",
                hop.center.y,
                y = hop.center.y
            ).unwrap_or_default();
        } else {
            write!(d, " L {x0:.2} {:.2}", hop.center.y).unwrap_or_default();
            write!(
                d,
                " A {:.2} {:.2} 0 0 {sweep} {x3:.2} {:.2}",
                hop.rx, hop.ry, hop.center.y
            )
            .unwrap_or_default();
        }
    }
    write!(d, " L {:.2} {:.2}", to.x, to.y).unwrap_or_default();
}

fn polyline_path_d(edge: &EdgeLayout, corner_radius: f64, hops: &[Vec<Hop>]) -> String {
    let pts = &edge.polyline;
    let mut d = String::new();
    let Some(&first) = pts.first() else {
        return d;
    };
    write!(d, "M {:.2} {:.2}", first.x, first.y).unwrap_or_default();
    if pts.len() < 2 {
        return d;
    }
    let seg_hops = |i: usize| hops.get(i).map_or(&[][..], Vec::as_slice);
    let mut cursor = first;

    if corner_radius <= 0.5 || pts.len() < 3 {
        for (i, pt) in pts.iter().enumerate().skip(1) {
            line_with_hops(&mut d, cursor, *pt, seg_hops(i.saturating_sub(1)));
            cursor = *pt;
        }
        return d;
    }

    for i in 1..pts.len().saturating_sub(1) {
        let (Some(&prev), Some(&curr), Some(&next)) = (
            pts.get(i.saturating_sub(1)),
            pts.get(i),
            pts.get(i.saturating_add(1)),
        ) else {
            continue;
        };
        let dx1 = curr.x - prev.x;
        let dy1 = curr.y - prev.y;
        let len1 = dx1.det_hypot(dy1);
        let dx2 = next.x - curr.x;
        let dy2 = next.y - curr.y;
        let len2 = dx2.det_hypot(dy2);
        let mut r = corner_radius.min(len1 * 0.42).min(len2 * 0.42);
        if i == 1 && edge.bidirectional {
            r = r.min((len1 - 12.0).max(0.0));
        }
        if i.saturating_add(2) == pts.len() && edge.directed {
            r = r.min((len2 - 12.0).max(0.0));
        }
        let orthogonal_turn = len1 > 1.0
            && len2 > 1.0
            && (dx1 * dx2 + dy1 * dy2).abs() <= 0.1 * len1 * len2
            && r >= 1.5;
        if orthogonal_turn {
            let entry = Point {
                x: curr.x - (dx1 / len1) * r,
                y: curr.y - (dy1 / len1) * r,
            };
            let exit = Point {
                x: curr.x + (dx2 / len2) * r,
                y: curr.y + (dy2 / len2) * r,
            };
            line_with_hops(&mut d, cursor, entry, seg_hops(i.saturating_sub(1)));
            write!(
                d,
                " Q {:.2} {:.2} {:.2} {:.2}",
                curr.x, curr.y, exit.x, exit.y
            )
            .unwrap_or_default();
            cursor = exit;
        } else {
            line_with_hops(&mut d, cursor, curr, seg_hops(i.saturating_sub(1)));
            cursor = curr;
        }
    }
    if let Some(&last) = pts.last() {
        line_with_hops(&mut d, cursor, last, seg_hops(pts.len().saturating_sub(2)));
    }
    d
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len().saturating_add(8));
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, VisualStyle};
    use crate::layout::StrategyKind;

    fn live_layout() -> LayoutResult {
        let node = |id: &str, x: f64, style: VisualStyle| NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container: false,
            label: id.to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(x, 20.0, 100.0, 60.0),
            detail_lines: Vec::new(),
            style,
        };
        let edge = |id: &str, from: &str, to: &str, dash: Option<f64>| EdgeLayout {
            id: id.to_owned(),
            source: EndpointRef::node(from),
            target: EndpointRef::node(to),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(120.0, 50.0), Point::new(200.0, 50.0)],
            style: EdgeVisualStyle {
                stroke_dash: dash,
                animated: true,
                ..EdgeVisualStyle::default()
            },
        };
        LayoutResult {
            winning_strategy: StrategyKind::Layered,
            portfolio_score: 95.0,
            canvas: Rect::new(0.0, 0.0, 600.0, 200.0),
            nodes: vec![
                node(
                    "lit",
                    20.0,
                    VisualStyle {
                        animated: true,
                        led: vec!["#22c55e".to_owned()],
                        ..VisualStyle::default()
                    },
                ),
                node(
                    "busy",
                    200.0,
                    VisualStyle {
                        animated: true,
                        ..VisualStyle::default()
                    },
                ),
                node(
                    "status",
                    380.0,
                    VisualStyle {
                        led: vec!["#ef4444".to_owned()],
                        ..VisualStyle::default()
                    },
                ),
            ],
            edges: vec![
                edge("dashed", "lit", "busy", Some(5.0)),
                edge("solid", "busy", "status", None),
            ],
            ports: Vec::new(),
        }
    }

    #[test]
    fn animated_edges_flow_and_animated_nodes_blink_or_pulse() {
        let svg = render_svg(&live_layout(), &SvgRenderOptions::default());
        assert!(roxmltree::Document::parse(&svg).is_ok(), "{svg}");
        // One style block, before the drawing, honoring reduced motion.
        assert_eq!(svg.matches("<style>").count(), 1);
        assert!(svg.contains("prefers-reduced-motion:reduce"));
        // Dashes march one period (dash + gap) per cycle; solid edges carry beads.
        assert!(svg.contains(
            r#"stroke-dasharray="5.0" marker-end="url(#gl-arrow-0)" class="gl-flow-1000""#
        ));
        assert!(svg.contains("stroke-dashoffset:-10.00"));
        assert!(svg.contains(r#"stroke-dasharray="0 16" class="gl-flow-1600""#));
        // A lit animated node blinks its light; an unlit one pulses; a still one just shows it.
        assert!(svg.contains(r#"<g data-node-id="lit" style="--gl-led-anim:gl-led-blink"#));
        assert!(svg.contains(r#"<g data-node-id="busy" style="--gl-delay:"#));
        assert_eq!(svg.matches(r#"class="gl-pulse""#).count(), 1);
        assert_eq!(svg.matches(r#"<circle class="gl-led""#).count(), 2);
        assert!(svg.contains(r#"<g data-node-id="status">"#));
        assert!(svg.contains(r##"fill="#ef4444""##));
    }

    #[test]
    fn animations_off_draws_the_same_diagram_still() {
        let options = SvgRenderOptions {
            animations: false,
            ..SvgRenderOptions::default()
        };
        let svg = render_svg(&live_layout(), &options);
        assert!(!svg.contains("<style>") && !svg.contains("gl-flow") && !svg.contains("gl-pulse"));
        // Status lights are part of the drawing, not of the animation.
        assert_eq!(svg.matches(r#"<circle class="gl-led""#).count(), 2);
    }

    #[test]
    fn svg_emits_dashed_leaf_nodes_and_special_shapes() {
        let mk_node = |id: &str, shape: NodeShape, x: f64, dash: Option<f64>| NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container: false,
            label: id.to_owned(),
            shape,
            bbox: Rect::new(x, 20.0, 100.0, 60.0),
            detail_lines: Vec::new(),
            style: VisualStyle {
                stroke_dash: dash,
                ..VisualStyle::default()
            },
        };
        let layout = LayoutResult {
            winning_strategy: StrategyKind::Layered,
            portfolio_score: 95.0,
            canvas: Rect::new(0.0, 0.0, 600.0, 200.0),
            nodes: vec![
                mk_node("p", NodeShape::Person, 20.0, Some(5.0)),
                mk_node("c", NodeShape::Cloud, 140.0, None),
                mk_node("s", NodeShape::Step, 260.0, None),
                mk_node("d", NodeShape::StoredData, 380.0, None),
            ],
            edges: vec![EdgeLayout {
                id: "e0".to_owned(),
                source: EndpointRef {
                    node_id: "p".to_owned(),
                    port_id: None,
                },
                target: EndpointRef {
                    node_id: "c".to_owned(),
                    port_id: None,
                },
                label: None,
                directed: true,
                bidirectional: false,
                polyline: vec![
                    Point::new(120.0, 50.0),
                    Point::new(130.0, 50.0),
                    Point::new(130.0, 120.0),
                    Point::new(200.0, 120.0),
                ],
                label_pos: None,
                style: EdgeVisualStyle::default(),
            }],
            ports: Vec::new(),
        };

        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(
            svg.contains("stroke-dasharray=\"5.0\""),
            "expected leaf node stroke-dasharray in SVG:\n{svg}"
        );
        // Each special shape renders as a <path d="..."> rather than falling back to <rect>.
        let path_count = svg.matches("<path d=").count();
        // 1 arrowhead marker (one edge colour) + 1 edge + 4 special node paths = 6
        assert!(
            path_count >= 6,
            "expected Person/Cloud/Step/StoredData to render <path> shapes, got {path_count}:\n{svg}"
        );

        let rounded_svg = render_svg(
            &layout,
            &SvgRenderOptions {
                edge_corner_radius: 6.0,
                ..SvgRenderOptions::default()
            },
        );
        assert!(
            rounded_svg.contains(" Q "),
            "expected quadratic corner fillets when edge_corner_radius > 0:\n{rounded_svg}"
        );
    }

    #[test]
    fn wide_bundle_hop_emits_flat_top_stadium_bridge_deck() {
        let mut nodes = vec![NodeLayout {
            id: "l".to_owned(),
            parent_id: None,
            is_container: false,
            label: "L".to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(20.0, 120.0, 60.0, 40.0),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }];
        nodes.push(NodeLayout {
            id: "r".to_owned(),
            parent_id: None,
            is_container: false,
            label: "R".to_owned(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(340.0, 120.0, 60.0, 40.0),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        });
        let mut edges = vec![EdgeLayout {
            id: "h".to_owned(),
            source: EndpointRef::node("l"),
            target: EndpointRef::node("r"),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: vec![Point::new(80.0, 140.0), Point::new(340.0, 140.0)],
            style: EdgeVisualStyle::default(),
        }];
        for (i, x) in [180.0, 188.0, 196.0, 204.0, 212.0, 220.0]
            .into_iter()
            .enumerate()
        {
            edges.push(EdgeLayout {
                id: format!("v{i}"),
                source: EndpointRef::node("l"),
                target: EndpointRef::node("r"),
                label: None,
                label_pos: None,
                directed: false,
                bidirectional: false,
                polyline: vec![Point::new(x, 20.0), Point::new(x, 260.0)],
                style: EdgeVisualStyle::default(),
            });
        }
        let layout = LayoutResult {
            winning_strategy: StrategyKind::Layered,
            portfolio_score: 90.0,
            canvas: Rect::new(0.0, 0.0, 420.0, 280.0),
            nodes,
            edges,
            ports: Vec::new(),
        };
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert_eq!(svg.matches(" A 6.50 6.50 0 0 1 ").count(), 2, "{svg}");
        assert!(svg.contains(" 133.50 L 218.50 133.50 A "), "{svg}");
    }

    #[test]
    fn css_gradients_are_painted_as_gradients() {
        let mut layout = live_layout();
        layout.nodes[0].style.fill =
            Some("linear-gradient(to right, rgb(1, 2, 3), #ffffff 80%)".to_owned());
        layout.nodes[1].style.fill =
            Some("radial-gradient(circle, white 0%, blue 100%)".to_owned());
        layout.edges[0].style.stroke = Some("linear-gradient(red, blue)".to_owned());
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(roxmltree::Document::parse(&svg).is_ok(), "{svg}");
        assert!(
            svg.contains(
                r#"<linearGradient id="gl-grad-0" x1="0.000" y1="0.500" x2="1.000" y2="0.500">"#
            ),
            "{svg}"
        );
        assert!(svg.contains(r#"<stop offset="0.000" stop-color="rgb(1, 2, 3)" />"#));
        assert!(svg.contains(r##"<stop offset="0.800" stop-color="#ffffff" />"##));
        assert!(svg.contains(r#"<radialGradient id="gl-grad-1">"#));
        assert!(svg.contains(r#"fill="url(#gl-grad-0)""#));
        assert!(!svg.contains("-gradient("), "{svg}");
    }

    #[test]
    fn each_end_of_an_edge_draws_its_own_arrowhead_and_text() {
        let mut layout = live_layout();
        layout.edges[0].bidirectional = true;
        layout.edges[0].style.head = EdgeMarker::Many;
        layout.edges[0].style.tail = Some(EdgeMarker::OneRequired);
        layout.edges[0].style.head_label = Some("*".to_owned());
        layout.edges[0].style.tail_label = Some("1".to_owned());
        layout.edges[1].style.head = EdgeMarker::Unmarked;
        layout.edges[1].style.stroke_width = Some(8.0);
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(roxmltree::Document::parse(&svg).is_ok(), "{svg}");
        assert_eq!(svg.matches("<marker").count(), 2, "{svg}");
        assert!(
            svg.contains(r#"marker-start="url(#gl-arrow-1)" marker-end="url(#gl-arrow-0)""#),
            "{svg}"
        );
        assert_eq!(svg.matches("marker-end=").count(), 1);
        assert!(
            svg.contains(">*</text>") && svg.contains(">1</text>"),
            "{svg}"
        );
        // On a short line each text stays nearer its own end.
        layout.edges[0].polyline = vec![Point::new(50.0, 0.0), Point::new(50.0, 40.0)];
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(svg.contains(r#"y="32.00" text-anchor="start""#), "{svg}");
        assert!(svg.contains(r#"y="16.00" text-anchor="start""#), "{svg}");
    }

    #[test]
    fn stacks_shadows_faces_icons_and_the_frame_are_drawn() {
        let mut layout = live_layout();
        layout.nodes[0].style.multiple = true;
        layout.nodes[0].style.shadow = true;
        layout.nodes[1].style.three_d = true;
        layout.nodes[2].style.icon = Some("https://example.com/a.svg".to_owned());
        let frame = VisualStyle {
            stroke: Some("#ff0000".to_owned()),
            ..VisualStyle::default()
        };
        let options = SvgRenderOptions {
            frame: Some(frame),
            animations: false,
            ..SvgRenderOptions::default()
        };
        let svg = render_svg(&layout, &options);
        assert!(roxmltree::Document::parse(&svg).is_ok(), "{svg}");
        assert!(
            svg.contains(r#"<g data-shadow="" opacity="0.18">"#),
            "{svg}"
        );
        assert!(
            svg.contains(r#"<rect x="30.00" y="10.00""#),
            "stacked copy: {svg}"
        );
        assert_eq!(svg.matches(r#"<polygon data-face="""#).count(), 2);
        assert!(svg.contains(r#"<image href="https://example.com/a.svg""#));
        assert!(svg.contains(r##"stroke="#ff0000""##));
        let drawn = |part: &str| svg.find(part).unwrap_or(0);
        assert!(
            drawn("data-face") < drawn("data-edge-id"),
            "faces over edges: {svg}"
        );
        layout.nodes[2].shape = NodeShape::Image;
        let svg = render_svg(&layout, &options);
        assert!(
            svg.contains(r#"width="100.00" height="42.64" preserveAspectRatio"#),
            "{svg}"
        );
        // Without a caption the picture takes the whole box.
        layout.nodes[2].label.clear();
        let svg = render_svg(&layout, &options);
        assert!(
            svg.contains(r#"width="100.00" height="60.00" preserveAspectRatio"#),
            "{svg}"
        );
    }

    #[test]
    fn a_label_too_wide_for_its_box_goes_below_it_and_stays_on_the_canvas() {
        let mut layout = live_layout();
        layout.nodes[0].label = "teamwork: having someone to blame".to_owned();
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(svg.contains(r#"<text x="70.00" y="96."#), "{svg}");
        assert!(
            svg.contains(r#"viewBox="-"#),
            "label clipped at the left: {svg}"
        );
    }

    #[test]
    fn a_message_stays_on_the_lifeline_and_does_not_hop_it() {
        let mut layout = live_layout();
        let mut message = layout.edges[0].clone();
        message.polyline = vec![Point::new(10.0, 500.0), Point::new(300.0, 500.0)];
        let mut lifeline = message.clone();
        lifeline.id = "life".to_owned();
        lifeline.directed = false;
        lifeline.style.lifeline = true;
        lifeline.polyline = vec![Point::new(100.0, 400.0), Point::new(100.0, 600.0)];
        layout.edges = vec![lifeline, message];
        let painted = attachments::paint_edges(&layout.nodes, &layout.edges);
        assert_eq!(
            painted, layout.edges,
            "ends away from their boxes must not move"
        );
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        assert!(svg.contains(r#"data-edge-hops="0""#), "{svg}");
        assert!(!svg.contains(r#"data-edge-hops="1""#), "{svg}");
    }

    #[test]
    fn an_edge_label_with_a_fill_is_drawn_on_it() {
        let mut layout = live_layout();
        layout.edges[0].label = Some("calls".to_owned());
        layout.edges[0].label_pos = Some(Point::new(100.0, 100.0));
        layout.edges[0].style.label_fill = Some("black".to_owned());
        layout.edges[0].style.font_color = Some("white".to_owned());
        let svg = render_svg(&layout, &SvgRenderOptions::default());
        let plate = svg.find(r#"fill="black" />"#).expect(&svg);
        let text = svg.find(">calls</text>").expect(&svg);
        assert!(plate < text, "the plate covers the text: {svg}");
        assert!(svg.contains(r#"stroke="black" stroke-width="4""#), "{svg}");
    }
}
