//! Sans-IO D2 syntax emitter from [`DiagramSpec`].

use std::fmt::{self, Write as _};

use crate::corpus::model::{
    ArrowheadSpec, Container, ContainerStyle, DiagramSpec, Edge, FloatingNote, Node, NodeKind,
    NodeStyle, ShapeEffect, StandardShape, TextWeight,
};

fn push_fmt(out: &mut String, args: fmt::Arguments<'_>) {
    out.write_fmt(args).unwrap_or_default();
}

fn push_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// Escape text for safe emission inside a D2 double-quoted string literal.
#[must_use]
pub fn escape_d2_string(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len().saturating_add(4));
    for ch in input.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Render a [`DiagramSpec`] into deterministic D2 source text.
#[must_use]
pub fn emit_d2(spec: &DiagramSpec) -> String {
    let mut out = String::with_capacity(4096);

    push_fmt(
        &mut out,
        format_args!(
            "# id: {} | seed: {} | tier: {} | archetype: {} | palette: {}\n",
            spec.id, spec.diagram_seed, spec.tier, spec.archetype, spec.palette_name
        ),
    );
    push_fmt(&mut out, format_args!("direction: {}\n", spec.direction));

    if !spec.notes.is_empty() {
        out.push('\n');
        for note in &spec.notes {
            emit_note(&mut out, note);
        }
    }

    if !spec.root_nodes.is_empty() {
        out.push('\n');
        for node in &spec.root_nodes {
            emit_node(&mut out, node, 0);
        }
    }

    if !spec.containers.is_empty() {
        out.push('\n');
        for container in &spec.containers {
            emit_container(&mut out, container, 0);
        }
    }

    if !spec.edges.is_empty() {
        out.push('\n');
        for edge in &spec.edges {
            emit_edge(&mut out, edge);
        }
    }

    out
}

fn emit_note(out: &mut String, note: &FloatingNote) {
    let label = escape_d2_string(&note.label);
    push_fmt(out, format_args!("{}: \"{label}\" {{\n", note.id));
    push_fmt(out, format_args!("  near: {}\n", note.near));
    out.push_str("  shape: text\n");
    push_fmt(out, format_args!("  style.font-size: {}\n", note.font_size));
    out.push_str("}\n");
}

fn emit_container(out: &mut String, container: &Container, depth: usize) {
    push_indent(out, depth);
    let label = escape_d2_string(&container.label);
    push_fmt(out, format_args!("{}: \"{label}\" {{\n", container.id));

    let inner = depth.saturating_add(1);
    if let Some(dir) = container.direction {
        push_indent(out, inner);
        push_fmt(out, format_args!("direction: {dir}\n"));
    }

    if let Some(grid) = container.grid {
        push_indent(out, inner);
        out.push_str("layout: grid {\n");
        let fields = inner.saturating_add(1);
        if let Some(cols) = grid.columns {
            push_indent(out, fields);
            push_fmt(out, format_args!("columns: {cols}\n"));
            // Match the fill order of D2's legacy grid-columns setting.
            push_indent(out, fields);
            out.push_str("flow: column\n");
        }
        if let Some(rows) = grid.rows {
            push_indent(out, fields);
            push_fmt(out, format_args!("rows: {rows}\n"));
        }
        push_indent(out, fields);
        push_fmt(out, format_args!("gap: {}\n", grid.gap));
        push_indent(out, inner);
        out.push_str("}\n");
    }

    emit_container_style(out, &container.style, inner);

    for node in &container.nodes {
        emit_node(out, node, inner);
    }

    for child in &container.children {
        emit_container(out, child, inner);
    }

    push_indent(out, depth);
    out.push_str("}\n");
}

fn emit_container_style(out: &mut String, style: &ContainerStyle, depth: usize) {
    if let Some(fill) = &style.fill {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.fill: \"{fill}\"\n"));
    }
    if let Some(stroke) = &style.stroke {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.stroke: \"{stroke}\"\n"));
    }
    if let Some(font_color) = &style.font_color {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.font-color: \"{font_color}\"\n"));
    }
    if let Some(pattern) = style.fill_pattern {
        push_indent(out, depth);
        push_fmt(
            out,
            format_args!("style.fill-pattern: {}\n", pattern.d2_name()),
        );
    }
    if let Some(dash) = style.stroke_dash {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.stroke-dash: {dash}\n"));
    }
    if let Some(radius) = style.border_radius {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.border-radius: {radius}\n"));
    }
    if style.double_border {
        push_indent(out, depth);
        out.push_str("style.double-border: true\n");
    }
}

fn emit_node(out: &mut String, node: &Node, depth: usize) {
    push_indent(out, depth);
    let label = escape_d2_string(&node.label);
    push_fmt(out, format_args!("{}: \"{label}\" {{\n", node.id));

    let inner = depth.saturating_add(1);
    match &node.kind {
        NodeKind::Standard(shape) => {
            push_indent(out, inner);
            push_fmt(out, format_args!("shape: {}\n", shape.d2_name()));
            if let Some(w) = node.width {
                push_indent(out, inner);
                push_fmt(out, format_args!("width: {w}\n"));
            }
            if let Some(h) = node.height {
                push_indent(out, inner);
                push_fmt(out, format_args!("height: {h}\n"));
            }
            emit_node_style(out, &node.style, Some(*shape), inner);
        }
        NodeKind::SqlTable(columns) => {
            push_indent(out, inner);
            out.push_str("shape: sql-table\n");
            emit_node_style(out, &node.style, None, inner);
            for col in columns {
                push_indent(out, inner);
                if let Some(constraint) = col.constraint {
                    push_fmt(
                        out,
                        format_args!(
                            "{}: {} {{ constraint: {} }}\n",
                            col.name,
                            col.data_type,
                            constraint.d2_name()
                        ),
                    );
                } else {
                    push_fmt(out, format_args!("{}: {}\n", col.name, col.data_type));
                }
            }
        }
        NodeKind::Class(members) => {
            push_indent(out, inner);
            out.push_str("shape: class\n");
            emit_node_style(out, &node.style, None, inner);
            for member in members {
                push_indent(out, inner);
                push_fmt(
                    out,
                    format_args!(
                        "{}{}: {}\n",
                        member.visibility.prefix(),
                        member.name,
                        member.member_type
                    ),
                );
            }
        }
    }

    push_indent(out, depth);
    out.push_str("}\n");
}

fn emit_node_style(
    out: &mut String,
    style: &NodeStyle,
    standard_shape: Option<StandardShape>,
    depth: usize,
) {
    if let Some(fill) = &style.fill {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.fill: \"{fill}\"\n"));
    }
    if let Some(stroke) = &style.stroke {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.stroke: \"{stroke}\"\n"));
    }
    if let Some(font_color) = &style.font_color {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.font-color: \"{font_color}\"\n"));
    }
    if let Some(pattern) = style.fill_pattern {
        push_indent(out, depth);
        push_fmt(
            out,
            format_args!("style.fill-pattern: {}\n", pattern.d2_name()),
        );
    }
    if let Some(width) = style.stroke_width {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.stroke-width: {width}\n"));
    }
    if let Some(dash) = style.stroke_dash {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.stroke-dash: {dash}\n"));
    }
    if let Some(radius) = style.border_radius {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.border-radius: {radius}\n"));
    }
    if let Some(font_size) = style.font_size {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.font-size: {font_size}\n"));
    }
    if let Some(opacity) = style.opacity {
        push_indent(out, depth);
        push_fmt(out, format_args!("style.opacity: {opacity:.2}\n"));
    }
    if let Some(effect) = style.effect {
        emit_shape_effect(out, effect, standard_shape, depth);
    }
    if let Some(weight) = style.text_weight {
        emit_text_weight(out, weight, depth);
    }
}

fn emit_shape_effect(
    out: &mut String,
    effect: ShapeEffect,
    standard_shape: Option<StandardShape>,
    depth: usize,
) {
    match effect {
        ShapeEffect::Shadow => {
            push_indent(out, depth);
            out.push_str("style.shadow: true\n");
        }
        ShapeEffect::ThreeD => {
            if standard_shape.is_some_and(StandardShape::supports_3d) {
                push_indent(out, depth);
                out.push_str("style.3d: true\n");
            }
        }
        ShapeEffect::Multiple => {
            push_indent(out, depth);
            out.push_str("style.multiple: true\n");
        }
        ShapeEffect::DoubleBorder => {
            if standard_shape.is_some_and(StandardShape::supports_double_border) {
                push_indent(out, depth);
                out.push_str("style.double-border: true\n");
            }
        }
    }
}

fn emit_text_weight(out: &mut String, weight: TextWeight, depth: usize) {
    match weight {
        TextWeight::Normal => {}
        TextWeight::Bold => {
            push_indent(out, depth);
            out.push_str("style.bold: true\n");
        }
        TextWeight::Italic => {
            push_indent(out, depth);
            out.push_str("style.italic: true\n");
        }
        TextWeight::Mono => {
            push_indent(out, depth);
            out.push_str("style.font: mono\n");
        }
    }
}

fn emit_edge(out: &mut String, edge: &Edge) {
    push_fmt(
        out,
        format_args!("{} {} {}", edge.source, edge.operator.symbol(), edge.target),
    );
    if let Some(label) = &edge.label {
        let escaped = escape_d2_string(label);
        push_fmt(out, format_args!(": \"{escaped}\""));
    }

    let src_block = edge
        .source_arrowhead
        .as_ref()
        .filter(|spec| has_emittable_arrowhead(spec, edge.operator.has_source_arrow()));
    let dst_block = edge
        .target_arrowhead
        .as_ref()
        .filter(|spec| has_emittable_arrowhead(spec, edge.operator.has_target_arrow()));

    let emit_animated =
        edge.style.animated && edge.operator.is_directed() && edge.style.stroke_dash.is_some();

    let has_style = edge.style.stroke.is_some()
        || edge.style.stroke_width.is_some()
        || edge.style.stroke_dash.is_some()
        || emit_animated;

    if src_block.is_none() && dst_block.is_none() && !has_style {
        out.push('\n');
        return;
    }

    out.push_str(" {\n");
    if let Some(spec) = src_block {
        emit_arrowhead(
            out,
            "source-arrowhead",
            spec,
            edge.operator.has_source_arrow(),
        );
    }
    if let Some(spec) = dst_block {
        emit_arrowhead(
            out,
            "target-arrowhead",
            spec,
            edge.operator.has_target_arrow(),
        );
    }
    if let Some(stroke) = &edge.style.stroke {
        push_fmt(out, format_args!("  style.stroke: \"{stroke}\"\n"));
    }
    if let Some(width) = edge.style.stroke_width {
        push_fmt(out, format_args!("  style.stroke-width: {width}\n"));
    }
    if let Some(dash) = edge.style.stroke_dash {
        push_fmt(out, format_args!("  style.stroke-dash: {dash}\n"));
    }
    if emit_animated {
        out.push_str("  style.animated: true\n");
    }
    out.push_str("}\n");
}

const fn has_emittable_arrowhead(spec: &ArrowheadSpec, has_arrow_end: bool) -> bool {
    spec.label.is_some() || (has_arrow_end && spec.shape.is_some())
}

fn emit_arrowhead(out: &mut String, key: &str, spec: &ArrowheadSpec, has_arrow_end: bool) {
    push_fmt(out, format_args!("  {key}: {{\n"));
    if has_arrow_end && let Some(shape) = spec.shape {
        push_fmt(out, format_args!("    shape: {}\n", shape.d2_name()));
        if spec.filled && shape.supports_filled() {
            out.push_str("    style.filled: true\n");
        }
    }
    if let Some(label) = &spec.label {
        let escaped = escape_d2_string(label);
        push_fmt(out, format_args!("    label: \"{escaped}\"\n"));
    }
    out.push_str("  }\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::config::Tier;
    use crate::corpus::model::{
        Archetype, ArrowheadShape, ClassMember, ClassVisibility, Direction, EdgeOperator,
        EdgeStyle, NodeStyle, SqlColumn, SqlConstraint,
    };

    #[test]
    fn escape_d2_string_escapes_special_characters() {
        let raw = "a\\b\"c\nd\re\tf";
        assert_eq!(escape_d2_string(raw), r#"a\\b\"c\nd\re\tf"#);
    }

    #[test]
    fn emit_d2_enforces_hyphenated_keywords_and_shape_style_gates() {
        let spec = DiagramSpec {
            id: "0001".to_owned(),
            diagram_seed: 7,
            tier: Tier::Tiny,
            archetype: Archetype::DataSchema,
            direction: Direction::Right,
            theme_id: 0,
            sketch: false,
            pad: 80,
            palette_name: "theme_only".to_owned(),
            notes: Vec::new(),
            root_nodes: vec![
                Node {
                    id: "db".to_owned(),
                    label: "Store".to_owned(),
                    kind: NodeKind::Standard(StandardShape::Cylinder),
                    width: None,
                    height: None,
                    style: NodeStyle {
                        effect: Some(ShapeEffect::ThreeD),
                        ..NodeStyle::default()
                    },
                },
                Node {
                    id: "store2".to_owned(),
                    label: "Data".to_owned(),
                    kind: NodeKind::Standard(StandardShape::StoredData),
                    width: None,
                    height: None,
                    style: NodeStyle {
                        effect: Some(ShapeEffect::DoubleBorder),
                        ..NodeStyle::default()
                    },
                },
                Node {
                    id: "actor".to_owned(),
                    label: "Client".to_owned(),
                    kind: NodeKind::Standard(StandardShape::C4Person),
                    width: None,
                    height: None,
                    style: NodeStyle::default(),
                },
                Node {
                    id: "users".to_owned(),
                    label: "users".to_owned(),
                    kind: NodeKind::SqlTable(vec![
                        SqlColumn {
                            name: "id".to_owned(),
                            data_type: "uuid".to_owned(),
                            constraint: Some(SqlConstraint::PrimaryKey),
                        },
                        SqlColumn {
                            name: "org_id".to_owned(),
                            data_type: "uuid".to_owned(),
                            constraint: Some(SqlConstraint::ForeignKey),
                        },
                    ]),
                    width: None,
                    height: None,
                    style: NodeStyle::default(),
                },
                Node {
                    id: "svc".to_owned(),
                    label: "Svc".to_owned(),
                    kind: NodeKind::Class(vec![ClassMember {
                        visibility: ClassVisibility::Public,
                        name: "run()".to_owned(),
                        member_type: "bool".to_owned(),
                    }]),
                    width: None,
                    height: None,
                    style: NodeStyle::default(),
                },
            ],
            containers: Vec::new(),
            edges: vec![Edge {
                source: "actor".to_owned(),
                target: "db".to_owned(),
                operator: EdgeOperator::Forward,
                label: Some("write".to_owned()),
                source_arrowhead: Some(ArrowheadSpec {
                    shape: Some(ArrowheadShape::Circle),
                    filled: true,
                    label: Some("1".to_owned()),
                }),
                target_arrowhead: Some(ArrowheadSpec {
                    shape: Some(ArrowheadShape::Triangle),
                    filled: true,
                    label: None,
                }),
                style: EdgeStyle::default(),
            }],
        };

        let d2 = emit_d2(&spec);
        assert!(d2.contains("shape: sql-table"));
        assert!(d2.contains("constraint: primary-key"));
        assert!(d2.contains("constraint: foreign-key"));
        assert!(d2.contains("shape: stored-data"));
        assert!(d2.contains("shape: c4-person"));
        assert!(!d2.contains("style.3d: true"));
        assert!(!d2.contains("style.double-border: true"));
        assert!(!d2.contains("shape: circle"));
        assert!(d2.contains("label: \"1\""));
        assert!(d2.contains("shape: triangle"));
    }
}
