//! Runs D2's compiler (`d2-rs`) over a source, keeping the style keys that only `graphfu` has.

use std::collections::BTreeMap;

use d2_rs_core::ast::{self, Shared};
use d2_rs_core::ir::{Node, NodeId as IrId};
use d2_rs_core::{EdgeId, Graph, NodeId, Size};
use d2_rs_language::compiler::{self, Compiler, GraphCompileError};
use d2_rs_language::parse;
use serde_json::{Value, json};

use super::D2Error;

/// `style.led` and `style.elevation`, which D2 rejects.
#[derive(Debug, Default, Clone)]
pub(super) struct Extras {
    pub(super) led: Vec<String>,
    pub(super) elevation: Option<f64>,
    /// Class members written with a `+`.
    pub(super) public: Vec<String>,
}

/// What D2 compiled: `graph` holds nesting, edge ends and arrows; `source` holds the text and
/// styles of the root (`root`), of each box (`objects`) and of each edge (`edges`), in the
/// graph's order.
#[derive(Debug)]
pub(super) struct Compiled {
    pub(super) graph: Value,
    pub(super) source: Value,
    /// By [`key`] of a box, or `classes.<name>` for a class.
    pub(super) extras: BTreeMap<String, Extras>,
    pub(super) outline: Outline,
}

/// A position in the source, then a serial number.
pub(super) type Written = (u64, usize);

/// The declarations of one map, in the order D2 read them. A sequence diagram runs down the
/// page in that order, and its groups hold what was written inside them; the graph keeps neither.
#[derive(Debug, Default)]
pub(super) struct Outline {
    pub(super) name: String,
    pub(super) order: u64,
    pub(super) fields: Vec<Self>,
    /// Where each edge of this map was written, and its number among all of them: the links
    /// of a chain `a -> b -> c` are written in one place.
    pub(super) edges: Vec<Written>,
}

fn outline(compiler: &Compiler, map: IrId, name: String, order: u64, count: &mut usize) -> Outline {
    let mut found = Outline {
        name,
        order,
        ..Outline::default()
    };
    let Node::Map(entries) = compiler.arena.node(map) else {
        return found;
    };
    for &id in entries.fields.iter().flatten() {
        let Node::Field(field) = compiler.arena.node(id) else {
            continue;
        };
        let (name, order) = (field.name.scalar_string(), field.declaration.sequence);
        found.fields.push(match field.composite {
            Some(inner) => outline(compiler, inner, name, order, count),
            None => Outline {
                name,
                order,
                ..Outline::default()
            },
        });
    }
    for &id in entries.edges.iter().flatten() {
        let Node::Edge(edge) = compiler.arena.node(id) else {
            continue;
        };
        // A glob that styles an edge refers to it too, from wherever the glob is.
        let written = |by_glob: bool| {
            edge.references
                .iter()
                .flatten()
                .map(|r| r.read())
                .filter(|r| by_glob || !(r.due_to_glob || r.due_to_lazy_glob))
                .map(|r| r.order.sequence)
                .min()
        };
        if let Some(order) = written(false).or_else(|| written(true)) {
            *count = count.saturating_add(1);
            found.edges.push((order, *count));
        }
    }
    found
}

/// D2 names ignore case, and quoting is not part of them.
pub(super) fn key(path: &str) -> String {
    path.replace(['"', '\''], "").to_lowercase()
}

fn at(errors: &[ast::Error]) -> D2Error {
    let Some(first) = errors.first() else {
        return D2Error::new(1, "D2 rejected the diagram");
    };
    let line = first.range.start.line;
    // D2 prefixes messages with `file:line:column: `.
    let message = first
        .message
        .split_once(": ")
        .map_or(first.message.as_str(), |(_, m)| m);
    D2Error::new(
        usize::try_from(line).map_or(1, |l| l.saturating_add(1)),
        message,
    )
}

fn rejected(error: &GraphCompileError) -> D2Error {
    if let GraphCompileError::InvalidAttributes(errors) = error {
        return at(errors);
    }
    D2Error::new(1, format!("{error:?}"))
}

fn name(compiler: &Compiler, id: IrId) -> String {
    match compiler.arena.node(id) {
        Node::Field(field) => field.name.scalar_string(),
        Node::Scalar(_) | Node::Edge(_) | Node::Array(_) | Node::Map(_) => String::new(),
    }
}

/// A field's value, or the values of its array.
fn values(compiler: &Compiler, id: IrId) -> Vec<String> {
    let scalar = |id: IrId| match compiler.arena.node(id) {
        Node::Scalar(scalar) => Some(scalar.value.scalar_string()),
        Node::Field(_) | Node::Edge(_) | Node::Array(_) | Node::Map(_) => None,
    };
    let Node::Field(field) = compiler.arena.node(id) else {
        return Vec::new();
    };
    if let Some(value) = field.primary.and_then(scalar) {
        return vec![value];
    }
    let Some(Node::Array(array)) = field.composite.map(|c| compiler.arena.node(c)) else {
        return Vec::new();
    };
    array
        .values
        .iter()
        .flatten()
        .copied()
        .filter_map(scalar)
        .collect()
}

/// Keep only the entries of the map `map` that `keep` accepts.
fn retain(compiler: &mut Compiler, map: IrId, keep: &[IrId]) {
    if let Node::Map(map) = compiler.arena.node_mut(map) {
        map.fields = Some(keep.to_vec());
        map.structure_version = map.structure_version.wrapping_add(1);
    }
}

/// Remove `led` and `elevation` from the `style` map `style`, returning them and whether
/// that emptied it.
fn strip(compiler: &mut Compiler, style: IrId) -> (Extras, bool) {
    let mut extras = Extras::default();
    let Node::Map(map) = compiler.arena.node(style) else {
        return (extras, false);
    };
    let fields = map.fields.clone().unwrap_or_default();
    let mut kept = Vec::new();
    for &field in &fields {
        match name(compiler, field).to_ascii_lowercase().as_str() {
            "led" => extras.led = values(compiler, field),
            "elevation" => {
                extras.elevation = values(compiler, field).first().and_then(|v| v.parse().ok());
            }
            _ => kept.push(field),
        }
    }
    if kept.len() == fields.len() {
        return (extras, false);
    }
    retain(compiler, style, &kept);
    (extras, kept.is_empty())
}

/// Strip the extensions from everything under `map`, the map of the box at `path`.
fn collect(
    compiler: &mut Compiler,
    map: IrId,
    path: &mut Vec<String>,
    found: &mut BTreeMap<String, Extras>,
) {
    let Node::Map(entries) = compiler.arena.node(map) else {
        return;
    };
    let fields = entries.fields.clone().unwrap_or_default();
    let edges = entries.edges.clone().unwrap_or_default();
    let mut emptied = Vec::new();
    for &field in &fields {
        let name = name(compiler, field);
        let Node::Field(node) = compiler.arena.node(field) else {
            continue;
        };
        // The graph records `+x` and `x` alike as public.
        if name.starts_with('+') {
            let members = &mut found.entry(key(&path.join("."))).or_default().public;
            members.push(name.trim_start_matches('+').trim().to_owned());
        }
        let Some(inner) = node.composite else {
            continue;
        };
        if name.eq_ignore_ascii_case("style") {
            let (extras, empty) = strip(compiler, inner);
            // D2 rejects a `style` with nothing left in it.
            if empty {
                emptied.push(field);
            }
            if !extras.led.is_empty() || extras.elevation.is_some() {
                let entry = found.entry(key(&path.join("."))).or_default();
                (entry.led, entry.elevation) = (extras.led, extras.elevation);
            }
        } else {
            path.push(name);
            collect(compiler, inner, path, found);
            path.pop();
        }
    }
    if !emptied.is_empty() {
        let kept: Vec<IrId> = fields
            .into_iter()
            .filter(|f| !emptied.contains(f))
            .collect();
        retain(compiler, map, &kept);
    }
    // Edges have neither extension, so what they carry is dropped.
    for edge in edges {
        let Node::Edge(node) = compiler.arena.node(edge) else {
            continue;
        };
        if let Some(inner) = node.map {
            collect(compiler, inner, &mut Vec::new(), &mut BTreeMap::new());
        }
    }
}

fn text_and_styles(graph: &Graph) -> Value {
    let metadata = graph.source_metadata.as_deref();
    // The graph numbers boxes and edges by position.
    let positions = |count: usize| (0..count).map_while(|at| u32::try_from(at).ok());
    let objects: Vec<Value> = positions(graph.nodes.len())
        .map(|at| {
            metadata
                .and_then(|m| m.objects.get(&NodeId(at)))
                .map_or(Value::Null, |o| o.value.clone())
        })
        .collect();
    let edges: Vec<Value> = positions(graph.edges.len())
        .map(|at| {
            metadata
                .and_then(|m| m.edges.get(&EdgeId(at)))
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    json!({ "root": graph.source_root, "objects": objects, "edges": edges })
}

pub(super) fn compile(source: &str) -> Result<Compiled, D2Error> {
    let parsed = parse("input.d2", source.as_bytes(), None);
    if let Some(error) = parsed.error {
        return Err(at(&error.errors.unwrap_or_default()));
    }
    let ast = Shared::new(parsed.map);
    let (mut compiler, root) =
        compiler::compile_ir(ast).map_err(|e| D2Error::new(1, e.to_string()))?;
    if !compiler.errors.is_empty() {
        return Err(at(&compiler.errors));
    }
    let outline = outline(&compiler, root, String::new(), 0, &mut 0);
    let mut extras = BTreeMap::new();
    collect(&mut compiler, root, &mut Vec::new(), &mut extras);
    // Only the measured lowering records text and styles. `graphfu` does its own measuring.
    let unmeasured = |_: &str| Size {
        width: 0.0,
        height: 0.0,
    };
    let (graph, ..) = compiler::lower_graph_with_measurer_and_labels(&compiler, root, &unmeasured)
        .map_err(|e| rejected(&e))?;
    let source = text_and_styles(&graph);
    let graph = serde_json::to_value(&graph).map_err(|e| D2Error::new(1, e.to_string()))?;
    Ok(Compiled {
        graph,
        source,
        extras,
        outline,
    })
}
