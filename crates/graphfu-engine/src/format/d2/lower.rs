//! Lowering from parsed D2 statements into [`GraphDocument`].

use std::collections::{BTreeMap, BTreeSet};

use crate::format::d2::lexer::{AstStmt, AstValue, EdgeOp};
use crate::ir::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, GridSpec,
    NodeShape, NodeSpec, PinnedPosition, PortSide, PortSpec, VisualStyle,
};

#[derive(Debug, Clone, Default)]
struct DraftProps {
    label: Option<String>,
    raw_value: Option<String>,
    value_is_block_string: bool,
    constraint: Option<String>,
    shape: Option<NodeShape>,
    width: Option<f64>,
    height: Option<f64>,
    left: Option<f64>,
    top: Option<f64>,
    direction: Option<FlowDirection>,
    grid: Option<GridSpec>,
    style: VisualStyle,
    near: Option<String>,
    classes: Vec<String>,
    explicit: bool,
}

#[derive(Debug, Clone, Default)]
struct DraftScope {
    id: String,
    props: DraftProps,
    child_order: Vec<String>,
    children: BTreeMap<String, Self>,
}

impl DraftScope {
    fn new(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    fn child_mut(&mut self, key: &str) -> &mut Self {
        if !self.children.contains_key(key) {
            self.child_order.push(key.to_owned());
            self.children
                .insert(key.to_owned(), Self::new(key.to_owned()));
        }
        self.children
            .entry(key.to_owned())
            .or_insert_with(|| Self::new(key.to_owned()))
    }

    fn lookup_path(&self, path: &[String]) -> Option<&Self> {
        let mut cur = self;
        for seg in path {
            cur = cur.children.get(seg.as_str())?;
        }
        Some(cur)
    }

    fn materialize_path(&mut self, path: &[String]) {
        let mut cur = self;
        for seg in path {
            cur = cur.child_mut(seg);
        }
    }
}

#[derive(Debug, Clone)]
struct DraftEdge {
    scope_path: Vec<String>,
    src_path: Vec<String>,
    dst_path: Vec<String>,
    op: EdgeOp,
    label: Option<String>,
    block: Option<Vec<AstStmt>>,
}

#[derive(Default)]
struct LowerCtx {
    vars: BTreeMap<String, String>,
    classes: BTreeMap<String, DraftProps>,
    edges: Vec<DraftEdge>,
}

/// Convert parsed top-level D2 statements into a normalized [`GraphDocument`].
#[must_use]
pub(super) fn lower_statements(stmts: &[AstStmt]) -> GraphDocument {
    let mut ctx = LowerCtx::default();
    let mut root = DraftScope::new(String::new());
    let mut scope_path = Vec::new();
    eval_block(&mut ctx, &mut root, stmts, &mut scope_path);

    let classes = ctx.classes.clone();
    let vars = ctx.vars.clone();
    apply_classes_recursive(&mut root, &classes, &vars);

    let resolved_edges = build_edges(&ctx, &mut root);

    let mut containers = Vec::new();
    let mut root_nodes = Vec::new();
    for key in &root.child_order {
        if let Some(child) = root.children.get(key) {
            match lower_scope(child, None) {
                LoweredItem::Node(n) => root_nodes.push(n),
                LoweredItem::Container(c) => containers.push(c),
            }
        }
    }

    let title = root
        .props
        .label
        .clone()
        .or_else(|| find_title_node_label(&root_nodes));

    GraphDocument {
        title,
        direction: root.props.direction.unwrap_or_default(),
        root_nodes,
        containers,
        edges: resolved_edges,
    }
}

fn find_title_node_label(nodes: &[NodeSpec]) -> Option<String> {
    nodes
        .iter()
        .find(|n| n.id == "title" && n.shape == NodeShape::Text)
        .map(|n| n.label.clone())
}

enum LoweredItem {
    Node(NodeSpec),
    Container(ContainerSpec),
}

fn eval_block(
    ctx: &mut LowerCtx,
    scope: &mut DraftScope,
    stmts: &[AstStmt],
    scope_path: &mut Vec<String>,
) {
    for stmt in stmts {
        match stmt {
            AstStmt::Glob { .. } => {}
            AstStmt::Assign {
                path, value, block, ..
            } => {
                eval_assign(
                    ctx,
                    scope,
                    path,
                    value.as_ref(),
                    block.as_deref(),
                    scope_path,
                );
            }
            AstStmt::Edge {
                chain,
                label,
                block,
                ..
            } => {
                for pair in chain.windows(2) {
                    if let (Some(src), Some(dst)) = (pair.first(), pair.get(1)) {
                        ctx.edges.push(DraftEdge {
                            scope_path: scope_path.clone(),
                            src_path: src.path.clone(),
                            dst_path: dst.path.clone(),
                            op: dst.op_from_prev.unwrap_or(EdgeOp::Forward),
                            label: label.as_deref().map(|s| substitute_vars(&ctx.vars, s)),
                            block: block.clone(),
                        });
                    }
                }
            }
        }
    }
}

fn eval_assign(
    ctx: &mut LowerCtx,
    scope: &mut DraftScope,
    path: &[String],
    value: Option<&AstValue>,
    block: Option<&[AstStmt]>,
    scope_path: &mut Vec<String>,
) {
    let Some(first) = path.first() else {
        return;
    };
    let lower_first = first.to_ascii_lowercase();

    if lower_first == "vars" {
        if let Some(stmts) = block {
            collect_vars(&[], stmts, &mut ctx.vars);
        } else if let Some(rest) = path.get(1..)
            && let Some(AstValue::Scalar { text, .. }) = value
        {
            ctx.vars.insert(rest.join("."), text.clone());
        }
        return;
    }

    if lower_first == "classes" {
        collect_classes(ctx, path.get(1..).unwrap_or(&[]), value, block);
        return;
    }

    if is_ignored_meta_key(&lower_first) {
        return;
    }

    if is_property_key(&lower_first) {
        apply_property(&ctx.vars, &mut scope.props, path, value, block);
        return;
    }

    scope_path.push(first.clone());
    let child = scope.child_mut(first);
    if path.len() == 1 {
        child.props.explicit = true;
        if let Some(val) = value {
            apply_direct_value(&ctx.vars, &mut child.props, val);
        }
        if let Some(stmts) = block {
            eval_block(ctx, child, stmts, scope_path);
        }
    } else if let Some(rest) = path.get(1..) {
        eval_assign(ctx, child, rest, value, block, scope_path);
    }
    scope_path.pop();
}

fn collect_vars(prefix: &[String], stmts: &[AstStmt], out: &mut BTreeMap<String, String>) {
    for stmt in stmts {
        if let AstStmt::Assign {
            path, value, block, ..
        } = stmt
        {
            let mut full = prefix.to_vec();
            full.extend(path.iter().cloned());
            if let Some(AstValue::Scalar { text, .. }) = value {
                out.insert(full.join("."), text.clone());
            }
            if let Some(inner) = block {
                collect_vars(&full, inner, out);
            }
        }
    }
}

fn collect_classes(
    ctx: &mut LowerCtx,
    tail: &[String],
    value: Option<&AstValue>,
    block: Option<&[AstStmt]>,
) {
    if tail.is_empty() {
        let Some(stmts) = block else {
            return;
        };
        for stmt in stmts {
            if let AstStmt::Assign {
                path, value, block, ..
            } = stmt
            {
                collect_classes(ctx, path, value.as_ref(), block.as_deref());
            }
        }
        return;
    }

    let Some(class_name) = tail.first() else {
        return;
    };
    let entry = ctx.classes.entry(class_name.clone()).or_default();
    if let Some(prop_path) = tail.get(1..)
        && !prop_path.is_empty()
    {
        apply_property(&ctx.vars, entry, prop_path, value, block);
        return;
    }
    if let Some(stmts) = block {
        apply_block_props(&ctx.vars, entry, stmts);
    }
}

fn apply_block_props(vars: &BTreeMap<String, String>, props: &mut DraftProps, stmts: &[AstStmt]) {
    for stmt in stmts {
        if let AstStmt::Assign {
            path, value, block, ..
        } = stmt
        {
            apply_property(vars, props, path, value.as_ref(), block.as_deref());
        }
    }
}

fn is_ignored_meta_key(key: &str) -> bool {
    matches!(
        key,
        "d2-config" | "explanation" | "layers" | "scenarios" | "steps"
    )
}

fn is_property_key(key: &str) -> bool {
    matches!(
        key,
        "label"
            | "shape"
            | "style"
            | "width"
            | "height"
            | "top"
            | "left"
            | "direction"
            | "grid-columns"
            | "grid-rows"
            | "grid-gap"
            | "near"
            | "icon"
            | "tooltip"
            | "link"
            | "class"
            | "constraint"
            | "source-arrowhead"
            | "target-arrowhead"
    )
}

fn substitute_vars(vars: &BTreeMap<String, String>, text: &str) -> String {
    if vars.is_empty() || !text.contains("${") {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    for (k, v) in vars {
        let needle = format!("${{{k}}}");
        if out.contains(&needle) {
            out = out.replace(&needle, v);
        }
    }
    out
}

fn scalar_text(vars: &BTreeMap<String, String>, val: Option<&AstValue>) -> Option<String> {
    match val {
        Some(AstValue::Scalar { text, .. }) => Some(substitute_vars(vars, text)),
        Some(AstValue::Array(items)) => Some(
            items
                .iter()
                .map(|i| substitute_vars(vars, i))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        None => None,
    }
}

fn parse_number(val: Option<&AstValue>) -> Option<f64> {
    let AstValue::Scalar { text, .. } = val? else {
        return None;
    };
    let trimmed = text.trim();
    let stripped = trimmed.strip_suffix("px").unwrap_or(trimmed).trim();
    if stripped.eq_ignore_ascii_case("auto") {
        return None;
    }
    stripped.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Status light colors: an array (`[green; red]`) or whitespace-separated scalar.
fn led_colors(vars: &BTreeMap<String, String>, val: Option<&AstValue>) -> Vec<String> {
    match val {
        Some(AstValue::Scalar { text, .. }) => substitute_vars(vars, text)
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        Some(AstValue::Array(items)) => items
            .iter()
            .map(|i| substitute_vars(vars, i).trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect(),
        None => Vec::new(),
    }
}

fn parse_bool(val: Option<&AstValue>) -> Option<bool> {
    let AstValue::Scalar { text, .. } = val? else {
        return None;
    };
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn apply_direct_value(vars: &BTreeMap<String, String>, props: &mut DraftProps, val: &AstValue) {
    match val {
        AstValue::Scalar {
            text,
            is_block_string,
        } => {
            let expanded = substitute_vars(vars, text);
            props.raw_value = Some(expanded.clone());
            if *is_block_string {
                props.value_is_block_string = true;
            }
            if props.label.is_none() {
                props.label = Some(expanded);
            }
        }
        AstValue::Array(items) => {
            let joined = items
                .iter()
                .map(|i| substitute_vars(vars, i))
                .collect::<Vec<_>>()
                .join(", ");
            props.raw_value = Some(joined.clone());
            if props.label.is_none() {
                props.label = Some(joined);
            }
        }
    }
}

fn apply_property(
    vars: &BTreeMap<String, String>,
    props: &mut DraftProps,
    path: &[String],
    value: Option<&AstValue>,
    block: Option<&[AstStmt]>,
) {
    let Some(first) = path.first() else {
        return;
    };
    let key = first.to_ascii_lowercase();
    match key.as_str() {
        "label" if path.len() == 1 => {
            if let Some(text) = scalar_text(vars, value) {
                props.label = Some(text);
            }
        }
        "shape" => {
            if let Some(text) = scalar_text(vars, value) {
                props.shape = Some(NodeShape::from_d2_name(&text));
            }
        }
        "width" => props.width = parse_number(value),
        "height" => props.height = parse_number(value),
        "left" => props.left = parse_number(value),
        "top" => props.top = parse_number(value),
        "near" if path.len() == 1 => {
            if let Some(text) = scalar_text(vars, value) {
                props.near = Some(text);
            }
        }
        "direction" => {
            if let Some(text) = scalar_text(vars, value) {
                props.direction = FlowDirection::from_keyword(&text);
            }
        }
        "grid-columns" => {
            if let Some(n) = parse_number(value).filter(|v| *v >= 1.0) {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "validated >= 1.0"
                )]
                let cols = n.round() as usize;
                props.grid.get_or_insert_with(GridSpec::default).columns = Some(cols);
            }
        }
        "grid-rows" => {
            if let Some(n) = parse_number(value).filter(|v| *v >= 1.0) {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "validated >= 1.0"
                )]
                let rows = n.round() as usize;
                props.grid.get_or_insert_with(GridSpec::default).rows = Some(rows);
            }
        }
        "grid-gap" => {
            if let Some(gap) = parse_number(value).filter(|v| *v >= 0.0) {
                props.grid.get_or_insert_with(GridSpec::default).gap = gap;
            }
        }
        "class" => match value {
            Some(AstValue::Scalar { text, .. }) => {
                props.classes.push(substitute_vars(vars, text));
            }
            Some(AstValue::Array(items)) => {
                for item in items {
                    props.classes.push(substitute_vars(vars, item));
                }
            }
            None => {}
        },
        "constraint" => {
            props.constraint = scalar_text(vars, value);
        }
        "icon" if path.len() == 1 => props.style.icon = scalar_text(vars, value),
        "style" => apply_style_path(
            vars,
            &mut props.style,
            path.get(1..).unwrap_or(&[]),
            value,
            block,
        ),
        _ => {}
    }
}

fn apply_style_path(
    vars: &BTreeMap<String, String>,
    style: &mut VisualStyle,
    tail: &[String],
    value: Option<&AstValue>,
    block: Option<&[AstStmt]>,
) {
    if tail.is_empty() {
        if let Some(stmts) = block {
            for stmt in stmts {
                if let AstStmt::Assign {
                    path, value, block, ..
                } = stmt
                {
                    apply_style_path(vars, style, path, value.as_ref(), block.as_deref());
                }
            }
        }
        return;
    }

    let Some(prop) = tail.first() else {
        return;
    };
    match prop.to_ascii_lowercase().as_str() {
        "fill" => style.fill = scalar_text(vars, value),
        "stroke" => style.stroke = scalar_text(vars, value),
        "font-color" => style.font_color = scalar_text(vars, value),
        "stroke-width" => style.stroke_width = parse_number(value),
        "stroke-dash" => style.stroke_dash = parse_number(value),
        "border-radius" => style.border_radius = parse_number(value),
        "font-size" => style.font_size = parse_number(value),
        "opacity" => style.opacity = parse_number(value),
        "bold" => {
            if let Some(b) = parse_bool(value) {
                style.bold = b;
            }
        }
        "italic" => {
            if let Some(b) = parse_bool(value) {
                style.italic = b;
            }
        }
        "double-border" => {
            if let Some(b) = parse_bool(value) {
                style.double_border = b;
            }
        }
        "3d" => {
            if let Some(b) = parse_bool(value) {
                style.three_d = b;
            }
        }
        "elevation" => style.elevation = parse_number(value),
        "animated" => {
            if let Some(b) = parse_bool(value) {
                style.animated = b;
            }
        }
        "led" => style.led = led_colors(vars, value),
        _ => {}
    }
}

fn apply_classes_recursive(
    scope: &mut DraftScope,
    classes: &BTreeMap<String, DraftProps>,
    vars: &BTreeMap<String, String>,
) {
    if !scope.props.classes.is_empty() {
        let mut merged = DraftProps::default();
        for class_name in &scope.props.classes {
            if let Some(template) = classes.get(class_name.as_str()) {
                merge_props_overlay(&mut merged, template);
            }
        }
        merge_props_overlay(&mut merged, &scope.props);
        merged.classes.clone_from(&scope.props.classes);
        scope.props = merged;
    }
    if scope.props.shape.is_none() && scope.props.value_is_block_string {
        scope.props.shape = Some(NodeShape::Text);
    }
    let _ = vars;
    for child in scope.children.values_mut() {
        apply_classes_recursive(child, classes, vars);
    }
}

fn merge_props_overlay(dst: &mut DraftProps, src: &DraftProps) {
    if src.label.is_some() {
        dst.label.clone_from(&src.label);
    }
    if src.raw_value.is_some() {
        dst.raw_value.clone_from(&src.raw_value);
    }
    dst.value_is_block_string |= src.value_is_block_string;
    if src.constraint.is_some() {
        dst.constraint.clone_from(&src.constraint);
    }
    if src.shape.is_some() {
        dst.shape = src.shape;
    }
    if src.width.is_some() {
        dst.width = src.width;
    }
    if src.height.is_some() {
        dst.height = src.height;
    }
    if src.left.is_some() {
        dst.left = src.left;
    }
    if src.top.is_some() {
        dst.top = src.top;
    }
    if src.direction.is_some() {
        dst.direction = src.direction;
    }
    if src.grid.is_some() {
        dst.grid = src.grid;
    }
    if src.near.is_some() {
        dst.near.clone_from(&src.near);
    }
    dst.explicit |= src.explicit;
    merge_style(&mut dst.style, &src.style);
}

fn merge_style(dst: &mut VisualStyle, src: &VisualStyle) {
    if src.fill.is_some() {
        dst.fill.clone_from(&src.fill);
    }
    if src.stroke.is_some() {
        dst.stroke.clone_from(&src.stroke);
    }
    if src.font_color.is_some() {
        dst.font_color.clone_from(&src.font_color);
    }
    if src.stroke_width.is_some() {
        dst.stroke_width = src.stroke_width;
    }
    if src.stroke_dash.is_some() {
        dst.stroke_dash = src.stroke_dash;
    }
    if src.border_radius.is_some() {
        dst.border_radius = src.border_radius;
    }
    if src.font_size.is_some() {
        dst.font_size = src.font_size;
    }
    if src.opacity.is_some() {
        dst.opacity = src.opacity;
    }
    dst.bold |= src.bold;
    dst.italic |= src.italic;
    dst.double_border |= src.double_border;
    dst.three_d |= src.three_d;
    if src.icon.is_some() {
        dst.icon.clone_from(&src.icon);
    }
    if src.elevation.is_some() {
        dst.elevation = src.elevation;
    }
    dst.animated |= src.animated;
    if !src.led.is_empty() {
        dst.led.clone_from(&src.led);
    }
}

fn build_edges(ctx: &LowerCtx, root: &mut DraftScope) -> Vec<EdgeSpec> {
    let mut out = Vec::with_capacity(ctx.edges.len());
    for (idx, draft) in ctx.edges.iter().enumerate() {
        let mut src_ref = resolve_endpoint(root, &draft.scope_path, &draft.src_path);
        let mut dst_ref = resolve_endpoint(root, &draft.scope_path, &draft.dst_path);

        let (directed, bidirectional) = match draft.op {
            EdgeOp::Forward => (true, false),
            EdgeOp::Backward => {
                std::mem::swap(&mut src_ref, &mut dst_ref);
                (true, false)
            }
            EdgeOp::Both => (true, true),
            EdgeOp::Undirected => (false, false),
        };

        let mut style = EdgeVisualStyle::default();
        if let Some(stmts) = draft.block.as_deref() {
            extract_edge_style(&ctx.vars, stmts, &mut style);
        }

        out.push(EdgeSpec {
            id: format!("e{idx}"),
            source: src_ref,
            target: dst_ref,
            label: draft.label.clone(),
            directed,
            bidirectional,
            style,
        });
    }
    out
}

fn resolve_endpoint(
    root: &mut DraftScope,
    scope_path: &[String],
    endpoint: &[String],
) -> EndpointRef {
    for prefix_len in (0..=scope_path.len()).rev() {
        let prefix = scope_path.get(..prefix_len).unwrap_or(&[]);
        let mut candidate = prefix.to_vec();
        candidate.extend(endpoint.iter().cloned());

        if candidate.len() >= 2
            && let Some(parent_path) = candidate.get(..candidate.len() - 1)
            && let Some(col_name) = candidate.last()
            && let Some(parent) = root.lookup_path(parent_path)
            && parent.props.shape == Some(NodeShape::SqlTable)
        {
            return EndpointRef::port(parent_path.join("."), col_name.clone());
        }

        if root.lookup_path(&candidate).is_some() {
            return EndpointRef::node(candidate.join("."));
        }
    }

    let mut target_path = scope_path.to_vec();
    target_path.extend(endpoint.iter().cloned());
    root.materialize_path(&target_path);
    EndpointRef::node(target_path.join("."))
}

fn extract_edge_style(
    vars: &BTreeMap<String, String>,
    stmts: &[AstStmt],
    style: &mut EdgeVisualStyle,
) {
    let mut temp = VisualStyle::default();
    for stmt in stmts {
        if let AstStmt::Assign {
            path, value, block, ..
        } = stmt
            && path
                .first()
                .is_some_and(|p| p.eq_ignore_ascii_case("style"))
        {
            apply_style_path(
                vars,
                &mut temp,
                path.get(1..).unwrap_or(&[]),
                value.as_ref(),
                block.as_deref(),
            );
        }
    }
    style.animated |= temp.animated;
    style.stroke = temp.stroke;
    style.font_color = temp.font_color;
    style.stroke_width = temp.stroke_width;
    style.stroke_dash = temp.stroke_dash;
}

fn lower_scope(scope: &DraftScope, parent_id: Option<&str>) -> LoweredItem {
    let full_id = match parent_id {
        Some(prefix) => format!("{prefix}.{}", scope.id),
        None => scope.id.clone(),
    };
    let label = scope
        .props
        .label
        .clone()
        .unwrap_or_else(|| scope.id.clone());
    let pinned = if scope.props.left.is_some() || scope.props.top.is_some() {
        Some(PinnedPosition {
            left: scope.props.left,
            top: scope.props.top,
        })
    } else {
        None
    };

    let shape = scope.props.shape.unwrap_or(NodeShape::Rectangle);
    if shape == NodeShape::SqlTable {
        return LoweredItem::Node(lower_sql_table(&full_id, label, pinned, scope));
    }
    if shape == NodeShape::Class {
        return LoweredItem::Node(lower_class_node(&full_id, label, pinned, scope));
    }

    if !scope.child_order.is_empty() {
        let mut nodes = Vec::new();
        let mut containers = Vec::new();
        let mut seen = BTreeSet::new();
        for key in &scope.child_order {
            if !seen.insert(key.as_str()) {
                continue;
            }
            if let Some(child) = scope.children.get(key) {
                match lower_scope(child, Some(&full_id)) {
                    LoweredItem::Node(n) => nodes.push(n),
                    LoweredItem::Container(c) => containers.push(c),
                }
            }
        }
        return LoweredItem::Container(ContainerSpec {
            id: full_id,
            label,
            direction: scope.props.direction,
            grid: scope.props.grid,
            near: scope.props.near.clone(),
            pinned,
            style: scope.props.style.clone(),
            nodes,
            containers,
        });
    }

    LoweredItem::Node(NodeSpec {
        id: full_id,
        label,
        shape,
        width: scope.props.width,
        height: scope.props.height,
        near: scope.props.near.clone(),
        pinned,
        ports: Vec::new(),
        detail_lines: Vec::new(),
        style: scope.props.style.clone(),
    })
}

fn lower_sql_table(
    full_id: &str,
    label: String,
    pinned: Option<PinnedPosition>,
    scope: &DraftScope,
) -> NodeSpec {
    let mut ports = Vec::new();
    let mut detail_lines = Vec::new();
    for (idx, col_key) in scope.child_order.iter().enumerate() {
        if let Some(col) = scope.children.get(col_key) {
            let col_type = col.props.raw_value.as_deref().unwrap_or("any");
            let line = match col.props.constraint.as_deref() {
                Some(c) => format!("{col_key}: {col_type} [{c}]"),
                None => format!("{col_key}: {col_type}"),
            };
            detail_lines.push(line.clone());
            ports.push(PortSpec {
                id: col_key.clone(),
                label: line,
                side: if idx % 2 == 0 {
                    PortSide::Right
                } else {
                    PortSide::Left
                },
                order: idx,
            });
        }
    }
    NodeSpec {
        id: full_id.to_owned(),
        label,
        shape: NodeShape::SqlTable,
        width: scope.props.width,
        height: scope.props.height,
        near: scope.props.near.clone(),
        pinned,
        ports,
        detail_lines,
        style: scope.props.style.clone(),
    }
}

fn lower_class_node(
    full_id: &str,
    label: String,
    pinned: Option<PinnedPosition>,
    scope: &DraftScope,
) -> NodeSpec {
    let mut detail_lines = Vec::new();
    for member_key in &scope.child_order {
        if let Some(member) = scope.children.get(member_key) {
            match member.props.raw_value.as_deref() {
                Some(ty) if !ty.is_empty() => {
                    detail_lines.push(format!("{member_key}: {ty}"));
                }
                _ => detail_lines.push(member_key.clone()),
            }
        }
    }
    NodeSpec {
        id: full_id.to_owned(),
        label,
        shape: NodeShape::Class,
        width: scope.props.width,
        height: scope.props.height,
        near: scope.props.near.clone(),
        pinned,
        ports: Vec::new(),
        detail_lines,
        style: scope.props.style.clone(),
    }
}
