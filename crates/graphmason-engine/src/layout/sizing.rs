//! Deterministic bounding-box estimation for nodes, structured tables, and labels.

use crate::ir::{NodeShape, NodeSpec};

const CHAR_WIDTH_PX: f64 = 8.4;
const MIN_NODE_WIDTH: f64 = 104.0;
const MIN_NODE_HEIGHT: f64 = 46.0;
const H_PADDING: f64 = 34.0;
const V_PADDING: f64 = 22.0;
const HEADER_HEIGHT: f64 = 34.0;
const ROW_HEIGHT: f64 = 22.0;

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
                trimmed.get(hash_count + 1..).unwrap_or(trimmed)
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

/// Estimate pixel `(width, height)` required to render multiline `text`.
#[must_use]
pub fn estimate_text_box(text: &str, font_size: f64) -> (f64, f64) {
    let scale = (font_size / 14.0).clamp(0.75, 2.2);
    let mut max_chars = 0_usize;
    let mut line_count = 0_usize;
    for line in text.lines() {
        line_count += 1;
        max_chars = max_chars.max(line.chars().count());
    }
    if line_count == 0 {
        line_count = 1;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "line and char counts fit in f64"
    )]
    let w = (max_chars as f64) * CHAR_WIDTH_PX * scale;
    #[expect(clippy::cast_precision_loss, reason = "line count fits in f64")]
    let h = (line_count as f64) * 19.0 * scale;
    (w, h)
}

/// Compute outer `(width, height)` for a leaf [`NodeSpec`], honoring explicit dimensions.
#[must_use]
pub fn compute_node_size(node: &NodeSpec) -> (f64, f64) {
    let font_size = node.style.font_size.unwrap_or(14.0);
    let cleaned = clean_display_text(node.shape, &node.label);
    let (label_w, label_h) = estimate_text_box(&cleaned, font_size);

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
        #[expect(clippy::cast_precision_loss, reason = "row counts fit in f64")]
        let rows_h = rows as f64 * ROW_HEIGHT + dividers as f64 * crate::svg::CLASS_DIVIDER_HEIGHT;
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

    if !node.ports.is_empty() && !matches!(node.shape, NodeShape::SqlTable | NodeShape::Class) {
        let [top, bottom, left, right] = ports_per_side(node);
        #[expect(clippy::cast_precision_loss, reason = "port count fits in f64")]
        let span = |count: usize| ((count + 1) as f64) * 20.0;
        auto_w = auto_w.max(span(top.max(bottom)));
        auto_h = auto_h.max(span(left.max(right)));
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

fn ports_per_side(node: &NodeSpec) -> [usize; 4] {
    let mut counts = [0_usize; 4];
    for port in &node.ports {
        let slot = match port.side {
            crate::ir::PortSide::Top => 0,
            crate::ir::PortSide::Bottom => 1,
            crate::ir::PortSide::Left => 2,
            crate::ir::PortSide::Right => 3,
        };
        if let Some(c) = counts.get_mut(slot) {
            *c += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
