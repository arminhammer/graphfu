//! Step definitions for the Mermaid features.

#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cucumber::gherkin::Step;
use cucumber::{given, then, when};
use graph_layout::input::mermaid::{Graph, MermaidError, mermaid_to_graph};
use graph_layout_engine::{
    ContainerSpec, GraphDocument, LayoutConfig, LayoutEngine as _, LayoutResult, NodeSpec,
    PortfolioEngine, SvgRenderOptions, render_svg,
};

#[derive(Debug, Default, cucumber::World)]
pub struct DiagramWorld {
    text: String,
    graph: Option<Graph>,
    error: Option<MermaidError>,
    layout: Option<LayoutResult>,
}

impl DiagramWorld {
    fn graph(&self) -> &Graph {
        self.graph.as_ref().unwrap_or_else(|| {
            panic!("the diagram was not drawn: {:?}", self.error);
        })
    }

    fn doc(&self) -> &GraphDocument {
        &self.graph().doc
    }

    fn node(&self, id: &str) -> &NodeSpec {
        self.doc()
            .all_leaf_nodes()
            .into_iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("no node `{id}`"))
    }
}

fn containers(doc: &GraphDocument) -> Vec<&ContainerSpec> {
    fn walk<'a>(container: &'a ContainerSpec, out: &mut Vec<&'a ContainerSpec>) {
        out.push(container);
        for child in &container.containers {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    for container in &doc.containers {
        walk(container, &mut out);
    }
    out
}

fn container<'a>(doc: &'a GraphDocument, id: &str) -> &'a ContainerSpec {
    containers(doc)
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no subgraph `{id}`"))
}

/// The container something stands directly in.
fn parent_of(doc: &GraphDocument, id: &str) -> Option<String> {
    containers(doc).into_iter().find_map(|c| {
        (c.nodes.iter().any(|n| n.id == id) || c.containers.iter().any(|k| k.id == id))
            .then(|| c.id.clone())
    })
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mermaid")
}

// ---------------------------------------------------------------- Given / When

#[given("the diagram:")]
fn given_diagram(world: &mut DiagramWorld, step: &Step) {
    let text = step.docstring.as_deref().expect("a doc string");
    text.trim_start_matches('\n').clone_into(&mut world.text);
}

#[given(expr = "the fixture {string}")]
fn given_fixture(world: &mut DiagramWorld, name: String) {
    world.text = std::fs::read_to_string(fixtures().join(&name))
        .unwrap_or_else(|e| panic!("reading fixture {name}: {e}"));
}

#[when("the diagram is drawn")]
fn drawn(world: &mut DiagramWorld) {
    match mermaid_to_graph(&world.text) {
        Ok(graph) => world.graph = Some(graph),
        Err(error) => world.error = Some(error),
    }
}

#[when("the diagram is laid out")]
fn laid_out(world: &mut DiagramWorld) {
    drawn(world);
    let layout = PortfolioEngine
        .layout(&world.doc().clone(), &LayoutConfig::default())
        .expect("layout succeeds");
    world.layout = Some(layout);
}

// ---------------------------------------------------------------- Then: nodes

#[then(expr = "there are {int} nodes, {int} subgraphs and {int} edges")]
fn counts(world: &mut DiagramWorld, nodes: usize, subgraphs: usize, edges: usize) {
    let doc = world.doc();
    assert_eq!(doc.leaf_node_count(), nodes, "nodes");
    assert_eq!(doc.container_count(), subgraphs, "subgraphs");
    assert_eq!(doc.edges.len(), edges, "edges");
}

#[then(expr = "{string} is labeled {string}")]
fn labeled(world: &mut DiagramWorld, id: String, label: String) {
    assert_eq!(world.node(&id).label.replace('\n', "|"), label);
}

#[then(expr = "the subgraph {string} is titled {string}")]
fn titled(world: &mut DiagramWorld, id: String, title: String) {
    assert_eq!(container(world.doc(), &id).label, title);
}

#[then(expr = "{string} is a {word}")]
fn shaped(world: &mut DiagramWorld, id: String, shape: String) {
    let actual = format!("{:?}", world.node(&id).shape).to_lowercase();
    assert_eq!(actual, shape, "shape of {id}");
}

#[then(expr = "{string} has a double border")]
fn double_border(world: &mut DiagramWorld, id: String) {
    assert!(world.node(&id).style.double_border, "{id} has one outline");
}

#[then(expr = "{string} is inside {string}")]
fn inside(world: &mut DiagramWorld, id: String, parent: String) {
    assert_eq!(parent_of(world.doc(), &id), Some(parent), "parent of {id}");
}

#[then(expr = "{string} is not inside any subgraph")]
fn outside(world: &mut DiagramWorld, id: String) {
    assert_eq!(parent_of(world.doc(), &id), None, "parent of {id}");
}

#[then(expr = "{string} has the {word} {string}")]
fn styled(world: &mut DiagramWorld, id: String, property: String, value: String) {
    let style = &world.node(&id).style;
    let actual = match property.as_str() {
        "fill" => style.fill.clone(),
        "stroke" => style.stroke.clone(),
        "color" => style.font_color.clone(),
        "stroke-width" => style.stroke_width.map(|w| w.to_string()),
        "dash" => style.stroke_dash.map(|w| w.to_string()),
        other => panic!("unknown property {other}"),
    };
    assert_eq!(
        actual.as_deref(),
        Some(value.as_str()),
        "{property} of {id}"
    );
}

#[then(expr = "the subgraph {string} has the {word} {string}")]
fn subgraph_styled(world: &mut DiagramWorld, id: String, property: String, value: String) {
    let style = &container(world.doc(), &id).style;
    let actual = match property.as_str() {
        "fill" => style.fill.clone(),
        "stroke" => style.stroke.clone(),
        "icon" => style.icon.clone(),
        other => panic!("unknown property {other}"),
    };
    assert_eq!(
        actual.as_deref(),
        Some(value.as_str()),
        "{property} of {id}"
    );
}

// ---------------------------------------------------------------- Then: edges, flow

fn edge<'a>(doc: &'a GraphDocument, from: &str, to: &str) -> &'a graph_layout_engine::EdgeSpec {
    doc.edges
        .iter()
        .find(|e| e.source.node_id == from && e.target.node_id == to)
        .unwrap_or_else(|| panic!("no edge from `{from}` to `{to}`"))
}

#[then(expr = "there is an edge from {string} to {string}")]
fn has_edge(world: &mut DiagramWorld, from: String, to: String) {
    edge(world.doc(), &from, &to);
}

#[then(expr = "there is no edge from {string} to {string}")]
fn no_edge(world: &mut DiagramWorld, from: String, to: String) {
    assert!(
        !world
            .doc()
            .edges
            .iter()
            .any(|e| e.source.node_id == from && e.target.node_id == to),
        "edge from {from} to {to}"
    );
}

#[then(expr = "the edge from {string} to {string} is labeled {string}")]
fn edge_labeled(world: &mut DiagramWorld, from: String, to: String, label: String) {
    let actual = edge(world.doc(), &from, &to)
        .label
        .clone()
        .unwrap_or_default();
    assert_eq!(actual.replace('\n', "|"), label);
}

#[then(expr = "the edge from {string} to {string} is {word}")]
fn edge_is(world: &mut DiagramWorld, from: String, to: String, kind: String) {
    let e = edge(world.doc(), &from, &to);
    let holds = match kind.as_str() {
        "dotted" => e.style.stroke_dash.is_some(),
        "solid" => e.style.stroke_dash.is_none(),
        "thick" => e.style.stroke_width.is_some_and(|w| w > 2.0),
        "invisible" => e.style.stroke.as_deref() == Some("transparent"),
        "bidirectional" => e.bidirectional && e.directed,
        "directed" => e.directed && !e.bidirectional,
        "undirected" => !e.directed,
        other => panic!("unknown kind {other}"),
    };
    assert!(holds, "the edge from {from} to {to} is not {kind}: {e:?}");
}

#[then(expr = "the edge from {string} to {string} has the {word} {string}")]
fn edge_styled(
    world: &mut DiagramWorld,
    from: String,
    to: String,
    property: String,
    value: String,
) {
    let style = &edge(world.doc(), &from, &to).style;
    let actual = match property.as_str() {
        "stroke" => style.stroke.clone(),
        "stroke-width" => style.stroke_width.map(|w| w.to_string()),
        other => panic!("unknown property {other}"),
    };
    assert_eq!(actual.as_deref(), Some(value.as_str()));
}

#[then(expr = "the diagram flows {word}")]
fn flows(world: &mut DiagramWorld, direction: String) {
    assert_eq!(
        format!("{:?}", world.doc().direction).to_lowercase(),
        direction
    );
}

#[then(expr = "the subgraph {string} flows {word}")]
fn subgraph_flows(world: &mut DiagramWorld, id: String, direction: String) {
    let actual = container(world.doc(), &id).direction;
    assert_eq!(
        actual.map(|d| format!("{d:?}").to_lowercase()),
        Some(direction)
    );
}

#[then(expr = "the title is {string}")]
fn has_title(world: &mut DiagramWorld, title: String) {
    assert_eq!(world.doc().title.as_deref(), Some(title.as_str()));
}

#[then(expr = "there is a warning about {string}")]
fn warning(world: &mut DiagramWorld, text: String) {
    assert!(
        world.graph().warnings.iter().any(|w| w.contains(&text)),
        "no warning about {text}: {:?}",
        world.graph().warnings
    );
}

// ---------------------------------------------------------------- Then: errors

#[then(expr = "reading fails at line {int}, column {int}")]
fn fails_at(world: &mut DiagramWorld, line: usize, column: usize) {
    match &world.error {
        Some(MermaidError::Syntax {
            line: l, column: c, ..
        }) => {
            assert_eq!((*l, *c), (line, column), "{:?}", world.error);
        }
        other => panic!("expected a syntax error, got {other:?}"),
    }
}

#[then(expr = "reading fails because of {string}")]
fn fails_because(world: &mut DiagramWorld, text: String) {
    let message = world.error.as_ref().expect("reading failed").to_string();
    assert!(message.contains(&text), "{message}");
}

// ---------------------------------------------------------------- Then: layout

#[then("every node and edge is placed")]
fn placed(world: &mut DiagramWorld) {
    let layout = world.layout.as_ref().expect("not laid out");
    let doc = world.doc();
    let placed: BTreeSet<&str> = layout.nodes.iter().map(|n| n.id.as_str()).collect();
    for node in doc.all_leaf_nodes() {
        assert!(
            placed.contains(node.id.as_str()),
            "{} is not placed",
            node.id
        );
    }
    for c in containers(doc) {
        assert!(placed.contains(c.id.as_str()), "{} is not placed", c.id);
    }
    assert_eq!(layout.edges.len(), doc.edges.len(), "edges routed");
}

/// The shapes drawn for node `id` in the SVG.
fn outlines(world: &DiagramWorld, id: &str) -> usize {
    let layout = world.layout.as_ref().expect("not laid out");
    let svg = render_svg(layout, &SvgRenderOptions::default());
    let group = svg
        .split("<g data-node-id=\"")
        .find(|g| g.starts_with(&format!("{id}\"")))
        .and_then(|g| g.split("</g>").next())
        .unwrap_or_else(|| panic!("{id} is not drawn"));
    ["<rect", "<circle", "<polygon", "<path"]
        .iter()
        .map(|tag| group.matches(tag).count())
        .sum()
}

#[then(expr = "{string} is drawn with {int} outline(s)")]
fn drawn_outlines(world: &mut DiagramWorld, id: String, count: usize) {
    assert_eq!(outlines(world, &id), count, "outlines of {id}");
}

// ---------------------------------------------------------------- Then: architecture

#[then(expr = "{string} is drawn as {string}")]
fn has_icon(world: &mut DiagramWorld, id: String, icon: String) {
    assert_eq!(world.node(&id).style.icon.as_deref(), Some(icon.as_str()));
}

#[then(expr = "{string} has ports on {word}")]
fn has_ports(world: &mut DiagramWorld, id: String, sides: String) {
    let mut actual: Vec<String> = world
        .node(&id)
        .ports
        .iter()
        .map(|p| format!("{:?}", p.side).to_lowercase())
        .collect();
    actual.sort();
    let mut expected: Vec<String> = sides.split(',').map(str::to_owned).collect();
    expected.sort();
    assert_eq!(actual, expected, "ports of {id}");
}

#[then(expr = "the edge from {string} to {string} leaves by {string} and enters by {string}")]
fn edge_ports(world: &mut DiagramWorld, from: String, to: String, out: String, into: String) {
    let e = edge(world.doc(), &from, &to);
    assert_eq!(e.source.port_id.as_deref(), Some(out.as_str()), "{e:?}");
    assert_eq!(e.target.port_id.as_deref(), Some(into.as_str()), "{e:?}");
}

#[then(expr = "the edge from {string} to {string} has no ports")]
fn edge_without_ports(world: &mut DiagramWorld, from: String, to: String) {
    let e = edge(world.doc(), &from, &to);
    assert!(
        e.source.port_id.is_none() && e.target.port_id.is_none(),
        "{e:?}"
    );
}

// ---------------------------------------------------------------- Then: entities

#[then(expr = "{string} has {int} rows")]
fn has_rows(world: &mut DiagramWorld, id: String, count: usize) {
    assert_eq!(world.node(&id).detail_lines.len(), count, "rows of {id}");
}

#[then(expr = "{string} contains the row {string}")]
fn has_row(world: &mut DiagramWorld, id: String, row: String) {
    let rows = &world.node(&id).detail_lines;
    assert!(rows.contains(&row), "{id} has {rows:?}");
}

#[then("no edge label overlaps a node")]
fn labels_clear(world: &mut DiagramWorld) {
    use graph_layout_engine::Rect;
    use graph_layout_engine::layout::sizing::estimate_text_box;
    let layout = world.layout.as_ref().expect("not laid out");
    for edge in &layout.edges {
        let (Some(text), Some(at)) = (edge.label.as_deref(), edge.label_pos) else {
            continue;
        };
        let (w, h) = estimate_text_box(text, 11.5);
        let label = Rect::new(at.x - w * 0.5, at.y - h * 0.5, w, h);
        for node in layout.nodes.iter().filter(|n| !n.is_container) {
            assert!(
                !label.overlaps_with_margin(node.bbox, 0.0),
                "the label {text:?} overlaps {}",
                node.id
            );
        }
    }
}

// ---------------------------------------------------------------- Then: classes

#[then(expr = "the edge from {string} to {string} ends in a {word}")]
fn edge_head(world: &mut DiagramWorld, from: String, to: String, head: String) {
    let e = edge(world.doc(), &from, &to);
    let actual = format!("{:?}", e.style.head).to_lowercase();
    assert_eq!(actual, head, "{e:?}");
}

#[then(expr = "{string} has no rows")]
fn has_no_rows(world: &mut DiagramWorld, id: String) {
    assert!(world.node(&id).detail_lines.is_empty(), "rows of {id}");
}

#[then(expr = "{string} lists {string}")]
fn lists_rows(world: &mut DiagramWorld, id: String, rows: String) {
    let expected: Vec<&str> = rows.split(" / ").collect();
    let actual: Vec<&str> = world
        .node(&id)
        .detail_lines
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(actual, expected, "rows of {id}");
}
