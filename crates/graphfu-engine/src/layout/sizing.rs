//! Deterministic bounding-box estimation for nodes, structured tables, and labels.

use crate::ir::{EdgeSpec, FlowDirection, NodeShape, NodeSpec, PortSide};
use crate::num::Cast as _;

const CHAR_WIDTH_PX: f64 = 8.4;
const MIN_NODE_WIDTH: f64 = 104.0;
const MIN_NODE_HEIGHT: f64 = 46.0;
const H_PADDING: f64 = 34.0;
const V_PADDING: f64 = 22.0;
const HEADER_HEIGHT: f64 = 34.0;
const CAPTION_MARGIN: f64 = 8.0;
const IMAGE_SIDE: f64 = 128.0;
/// Side of an icon drawn in a box's corner, and its distance from the edges.
pub(crate) const ICON_SIDE: f64 = 22.0;
pub(crate) const ICON_INSET: f64 = 5.0;

/// Whether an `icon:` value is a file or link to draw, not a key into an isometric icon pack.
pub(crate) fn is_picture(icon: &str) -> bool {
    let file = icon.split(['?', '#']).next().unwrap_or(icon);
    let known = [".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp"];
    icon.starts_with("http")
        || icon.starts_with("data:image/")
        || known.iter().any(|end| file.ends_with(end))
}
const ROW_HEIGHT: f64 = 22.0;
const IMPLICIT_PORT_PITCH_PX: f64 = 16.0;
const MAX_IMPLICIT_FACE_SPAN_PX: f64 = 360.0;

/// Normalize display text for SVG label measurement and rendering (stripping simple markdown
/// heading/bold punctuation and normalizing escaped line breaks).
#[must_use]
pub fn clean_display_text(_shape: NodeShape, raw: &str) -> String {
    let normalized = raw.replace("\\n", "\n");
    let mut out = String::with_capacity(normalized.len());
    for (idx, line) in normalized.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        let hash_count = trimmed.bytes().take_while(|&b| b == b'#').count();
        let without_heading =
            if (1..=6).contains(&hash_count) && trimmed.as_bytes().get(hash_count) == Some(&b' ') {
                trimmed
                    .get(hash_count.saturating_add(1)..)
                    .unwrap_or(trimmed)
            } else {
                line
            };
        let cleaned = without_heading.replace("**", "");
        out.push_str(cleaned.trim_end());
    }
    if out.is_empty() && !raw.is_empty() {
        normalized
    } else {
        out
    }
}

/// Whether a character is drawn a full em wide: East Asian scripts and emoji.
pub(crate) fn is_wide(c: char) -> bool {
    matches!(u32::from(c),
        0x1100..=0x115F | 0x2600..=0x27BF | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0x1F300..=0x1FAFF
        | 0x2_0000..=0x3_FFFD)
}

/// Estimate pixel `(width, height)` required to render multiline `text`.
#[must_use]
pub fn estimate_text_box(text: &str, font_size: f64) -> (f64, f64) {
    let scale = (font_size / 14.0).clamp(0.75, 2.2);
    let mut max_chars = 0_usize;
    let mut line_count = 0_usize;
    for line in text.lines() {
        line_count = line_count.saturating_add(1);
        // In Latin-letter widths, rounded up.
        let wide = line.chars().filter(|c| is_wide(*c)).count();
        let extra = wide.saturating_mul(2).div_ceil(3);
        max_chars = max_chars.max(line.chars().count().saturating_add(extra));
    }
    if line_count == 0 {
        line_count = 1;
    }
    let w = max_chars.to_f64() * CHAR_WIDTH_PX * scale;
    let h = line_count.to_f64() * 19.0 * scale;
    (w, h)
}

/// [`estimate_text_box`] stops scaling at 2.2 times, but captions are drawn at their full
/// size, so grow past that only as far as the padded box needs to hold the text.
fn fitted_label_box(text: &str, font_size: f64) -> (f64, f64) {
    let (width, height) = estimate_text_box(text, font_size);
    let drawn = (font_size / 14.0).max(0.75) / (font_size / 14.0).clamp(0.75, 2.2);
    // Wide glyphs outrun the per-character estimate, which only shows at large sizes.
    let measured = if font_size > 14.0 {
        let pitch = 18.0 * (font_size / 14.0);
        super::scorer::rendered_text_box(text, font_size, false, pitch).0 + CAPTION_MARGIN
    } else {
        0.0
    };
    (
        width
            .max(width * drawn - H_PADDING)
            .max(measured - H_PADDING),
        height.max(height * drawn - V_PADDING),
    )
}

/// Compute outer `(width, height)` for a leaf [`NodeSpec`], honoring explicit dimensions.
#[must_use]
pub fn compute_node_size(node: &NodeSpec) -> (f64, f64) {
    compute_node_size_with_demand(node, [0; 4])
}

/// Compute outer `(width, height)` for a leaf [`NodeSpec`], growing crowded unported faces
/// (GIOTTO-style) when `edges` place `>= 4` implicit connections along a flow face.
#[must_use]
pub fn compute_node_size_for_edges(
    node: &NodeSpec,
    edges: &[EdgeSpec],
    direction: FlowDirection,
) -> (f64, f64) {
    let implicit = implicit_ports_per_side(node, edges, direction);
    compute_node_size_with_demand(node, implicit)
}

fn compute_node_size_with_demand(node: &NodeSpec, implicit: [usize; 4]) -> (f64, f64) {
    let font_size = node.style.font_size.unwrap_or(14.0);
    let cleaned = clean_display_text(node.shape, &node.label);
    let (label_w, label_h) = fitted_label_box(&cleaned, font_size);

    let mut auto_w = label_w + H_PADDING;
    let mut auto_h = label_h + V_PADDING;

    if matches!(node.shape, NodeShape::SqlTable | NodeShape::Class) {
        let mut max_detail_w = label_w;
        for line in &node.detail_lines {
            let (lw, _) = estimate_text_box(line, 12.5);
            max_detail_w = max_detail_w.max(lw);
        }
        auto_w = (max_detail_w + H_PADDING + 16.0).max(176.0);
        let dividers = if node.shape == NodeShape::Class {
            node.detail_lines
                .iter()
                .filter(|l| *l == crate::svg::CLASS_DIVIDER)
                .count()
        } else {
            0
        };
        let rows = node.detail_lines.len().saturating_sub(dividers).max(1);
        let rows_h =
            rows.to_f64() * ROW_HEIGHT + dividers.to_f64() * crate::svg::CLASS_DIVIDER_HEIGHT;
        auto_h = HEADER_HEIGHT + rows_h + 12.0;
    } else if matches!(node.shape, NodeShape::Diamond | NodeShape::Hexagon) {
        auto_w = (auto_w * 1.38).max(126.0);
        auto_h = (auto_h * 1.32).max(60.0);
    } else if matches!(node.shape, NodeShape::Person | NodeShape::Cloud) {
        auto_w = (auto_w * 1.15).max(108.0);
        auto_h = (auto_h + 16.0).max(62.0);
    } else if matches!(node.shape, NodeShape::Circle | NodeShape::Square) {
        let side = auto_w.max(auto_h).max(68.0);
        auto_w = side;
        auto_h = side;
    } else if node.shape == NodeShape::Cylinder {
        // The top ellipse occupies two radii, the bottom rim one.
        auto_h = auto_h.max(label_h + 3.0 * 12.0 + 8.0);
    } else if node.shape == NodeShape::Text {
        auto_w = label_w + 20.0;
        auto_h = label_h + 14.0;
    }

    let pictured = node.style.icon.as_deref().is_some_and(is_picture);
    if node.shape == NodeShape::Image {
        auto_w = label_w.max(IMAGE_SIDE);
        auto_h = IMAGE_SIDE + label_h;
    } else if pictured {
        // Room for the icon in the corner, clear of the centred label.
        auto_w += 2.0 * (ICON_SIDE + ICON_INSET);
    }

    // A heavy or doubled border takes its room from the label.
    let stroke = node.style.stroke_width.unwrap_or(1.5);
    if stroke > 4.0 {
        let outlines = if node.style.double_border { 2.0 } else { 1.0 };
        let inset = outlines * stroke
            + if node.style.double_border {
                stroke
            } else {
                0.0
            };
        auto_w += 2.0 * inset;
        auto_h += 2.0 * inset;
    }

    let has_explicit =
        !node.ports.is_empty() && !matches!(node.shape, NodeShape::SqlTable | NodeShape::Class);
    let has_implicit = implicit.iter().any(|&c| c >= 4)
        && !matches!(
            node.shape,
            NodeShape::SqlTable | NodeShape::Class | NodeShape::Text
        );
    if has_explicit || has_implicit {
        let exp = if has_explicit {
            ports_per_side(node)
        } else {
            [0; 4]
        };
        let face_span = |side: usize| -> f64 {
            let e = exp.get(side).copied().unwrap_or(0);
            let i = if has_implicit {
                implicit.get(side).copied().unwrap_or(0)
            } else {
                0
            };
            let explicit_span = if e > 0 {
                (e.saturating_add(1).to_f64()) * 20.0
            } else {
                0.0
            };
            let implicit_span = if i >= 4 {
                ((e.saturating_add(i).saturating_add(1).to_f64()) * IMPLICIT_PORT_PITCH_PX)
                    .min(MAX_IMPLICIT_FACE_SPAN_PX)
            } else {
                0.0
            };
            explicit_span.max(implicit_span)
        };
        auto_w = auto_w.max(face_span(0).max(face_span(1)));
        auto_h = auto_h.max(face_span(2).max(face_span(3)));
        if matches!(node.shape, NodeShape::Circle | NodeShape::Square) {
            auto_w = auto_w.max(auto_h);
            auto_h = auto_w;
        }
    }

    let final_w = node
        .width
        .filter(|v| v.is_finite() && *v > 8.0)
        .unwrap_or_else(|| auto_w.max(MIN_NODE_WIDTH));
    let final_h = node
        .height
        .filter(|v| v.is_finite() && *v > 8.0)
        .unwrap_or_else(|| auto_h.max(MIN_NODE_HEIGHT));

    (final_w, final_h)
}

fn implicit_ports_per_side(
    node: &NodeSpec,
    edges: &[EdgeSpec],
    direction: FlowDirection,
) -> [usize; 4] {
    if matches!(
        node.shape,
        NodeShape::SqlTable | NodeShape::Class | NodeShape::Text
    ) {
        return [0; 4];
    }
    let mut implicit_in = 0_usize;
    let mut implicit_out = 0_usize;
    let mut undirected = 0_usize;
    for edge in edges {
        if edge.source.node_id == edge.target.node_id {
            continue;
        }
        let touches_src = edge.source.node_id == node.id && edge.source.port_id.is_none();
        let touches_dst = edge.target.node_id == node.id && edge.target.port_id.is_none();
        if !touches_src && !touches_dst {
            continue;
        }
        if !edge.directed && !edge.bidirectional {
            undirected = undirected.saturating_add(1);
        } else {
            if touches_dst {
                implicit_in = implicit_in.saturating_add(1);
            }
            if touches_src {
                implicit_out = implicit_out.saturating_add(1);
            }
        }
    }
    if undirected > 0 {
        let low = undirected / 2;
        let high = undirected.saturating_sub(low);
        if implicit_in <= implicit_out {
            implicit_in = implicit_in.saturating_add(high);
            implicit_out = implicit_out.saturating_add(low);
        } else {
            implicit_in = implicit_in.saturating_add(low);
            implicit_out = implicit_out.saturating_add(high);
        }
    }
    match direction {
        FlowDirection::Down => [implicit_in, implicit_out, 0, 0],
        FlowDirection::Up => [implicit_out, implicit_in, 0, 0],
        FlowDirection::Right => [0, 0, implicit_in, implicit_out],
        FlowDirection::Left => [0, 0, implicit_out, implicit_in],
    }
}

fn ports_per_side(node: &NodeSpec) -> [usize; 4] {
    let mut counts = [0_usize; 4];
    for port in &node.ports {
        let slot = match port.side {
            PortSide::Top => 0,
            PortSide::Bottom => 1,
            PortSide::Left => 2,
            PortSide::Right => 3,
        };
        if let Some(c) = counts.get_mut(slot) {
            *c = c.saturating_add(1);
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{EdgeVisualStyle, EndpointRef, VisualStyle};

    #[test]
    fn clean_display_text_strips_h4_markdown_and_literal_newlines_on_all_shapes() {
        assert_eq!(
            clean_display_text(NodeShape::Text, "#### Kernel Layer"),
            "Kernel Layer"
        );
        assert_eq!(
            clean_display_text(NodeShape::Hexagon, "Ring\\nBuffer"),
            "Ring\nBuffer"
        );
        assert_eq!(
            clean_display_text(NodeShape::Queue, "##### **Queue**\\nWorker"),
            "Queue\nWorker"
        );
    }

    #[test]
    fn implicit_hub_grows_crowded_flow_face_preserving_perpendicular_axis() {
        let hub = NodeSpec {
            id: "hub".to_owned(),
            label: "Hub".to_owned(),
            shape: NodeShape::Rectangle,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        let plain = compute_node_size(&hub);
        let mk_edges = |n: usize| -> Vec<EdgeSpec> {
            (0..n)
                .map(|i| EdgeSpec {
                    id: format!("e{i}"),
                    source: EndpointRef::node("hub"),
                    target: EndpointRef::node(format!("w{i}")),
                    label: None,
                    directed: true,
                    bidirectional: false,
                    style: EdgeVisualStyle::default(),
                })
                .collect()
        };

        assert_eq!(
            compute_node_size_for_edges(&hub, &mk_edges(3), FlowDirection::Down),
            plain
        );

        let down_8 = compute_node_size_for_edges(&hub, &mk_edges(8), FlowDirection::Down);
        assert!((down_8.0 - 144.0).abs() < 1e-6, "got {down_8:?}");
        assert!((down_8.1 - plain.1).abs() < 1e-6, "got {down_8:?}");

        let right_6 = compute_node_size_for_edges(&hub, &mk_edges(6), FlowDirection::Right);
        assert!((right_6.0 - plain.0).abs() < 1e-6, "got {right_6:?}");
        assert!((right_6.1 - 112.0).abs() < 1e-6, "got {right_6:?}");
    }

    #[test]
    fn a_box_holds_its_label_at_any_font_size() {
        let label = "Cache subsystem\nsecond line";
        let (w14, h14) = estimate_text_box(label, 14.0);
        for size in [14.0_f64, 32.0, 50.0, 100.0] {
            let (w, h) = fitted_label_box(label, size);
            let scale = size / 14.0;
            assert!(w + H_PADDING >= w14 * scale - 1e-6, "width {w} at {size}");
            assert!(h + V_PADDING >= h14 * scale - 1e-6, "height {h} at {size}");
        }
        // Wide glyphs are wider than the per-character estimate.
        let (w, _) = fitted_label_box("SRAM WWW", 50.0);
        let (drawn, _) = crate::layout::scorer::rendered_text_box("SRAM WWW", 50.0, false, 64.0);
        assert!(w + H_PADDING >= drawn, "box {w} narrower than text {drawn}");
        // Labels that already fit keep their size.
        assert_eq!(
            fitted_label_box(label, 32.0),
            estimate_text_box(label, 32.0)
        );
        let caption = crate::svg::LeafCaption {
            text: label.to_owned(),
            font_size: 50.0,
            bold: false,
            frame: crate::ir::Rect::new(0.0, 0.0, 500.0, 200.0),
        };
        assert!(caption.line_height() >= 50.0, "lines overlap");
    }

    #[test]
    fn east_asian_text_and_heavy_borders_get_their_room() {
        let (w, _) = estimate_text_box("ああああああああああ", 14.0);
        assert!(w >= 140.0, "ten full-width characters in {w}px");
        let mut node = NodeSpec {
            id: "a".to_owned(),
            label: "おやすみなさい".to_owned(),
            shape: NodeShape::Rectangle,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        };
        let plain = compute_node_size(&node);
        node.style.stroke_width = Some(15.0);
        node.style.double_border = true;
        let heavy = compute_node_size(&node);
        assert!(
            heavy.0 >= plain.0 + 90.0 && heavy.1 >= plain.1 + 70.0,
            "{heavy:?}"
        );
    }

    #[test]
    fn an_inline_image_is_a_picture_and_an_icon_pack_key_is_not() {
        assert!(is_picture("data:image/svg+xml;base64,PHN2Zy8+"));
        assert!(!is_picture("aws:lambda"));
    }
}
