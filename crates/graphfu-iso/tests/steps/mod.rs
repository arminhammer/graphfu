//! Step definitions for `graphfu-iso` BDD features.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use cucumber::{gherkin::Step, given, then, when};
use graphfu_engine::{ContainerSpec, GraphDocument, NodeSpec, SourceFormat, parse_graph};
use graphfu_iso::icon::{
    Artwork, Catalog, Container, IconOptions, generate_containers, generate_mixed_stack,
};
use graphfu_iso::{Composition, Registry, prepare};

const SIDE: f64 = 80.0;

#[derive(Debug, Default, cucumber::World)]
pub(crate) struct SceneWorld {
    doc: Option<GraphDocument>,
    composed: Option<Composition>,
    /// `(name, drawing)` pairs from the last "is drawn" step.
    drawings: Vec<(String, String)>,
}

impl SceneWorld {
    const fn doc(&self) -> &GraphDocument {
        self.doc.as_ref().expect("a diagram")
    }

    const fn composed(&self) -> &Composition {
        self.composed.as_ref().expect("a composed diagram")
    }
}

fn find_container<'a>(containers: &'a [ContainerSpec], id: &str) -> Option<&'a ContainerSpec> {
    containers.iter().find_map(|c| {
        if c.id == id {
            Some(c)
        } else {
            find_container(&c.containers, id)
        }
    })
}

fn find_node<'a>(doc: &'a GraphDocument, id: &str) -> Option<&'a NodeSpec> {
    fn walk<'a>(containers: &'a [ContainerSpec], id: &str) -> Option<&'a NodeSpec> {
        containers.iter().find_map(|c| {
            c.nodes
                .iter()
                .find(|n| n.id == id)
                .or_else(|| walk(&c.containers, id))
        })
    }
    doc.root_nodes
        .iter()
        .find(|n| n.id == id)
        .or_else(|| walk(&doc.containers, id))
}

fn list(names: &str) -> Vec<&str> {
    names.split(',').map(str::trim).collect()
}

#[given("the diagram")]
fn the_diagram(world: &mut SceneWorld, step: &Step) {
    let source = step.docstring.as_deref().expect("a D2 docstring");
    world.doc = Some(parse_graph(SourceFormat::D2, source).expect("valid D2"));
}

#[when("the diagram is composed")]
fn composed(world: &mut SceneWorld) {
    world.composed = Some(prepare(world.doc(), &Registry::builtin(), SIDE));
}

#[then(expr = "{string} is a block")]
fn is_block(world: &mut SceneWorld, id: String) {
    let c = world.composed();
    let node = find_node(&c.doc, &id).unwrap_or_else(|| panic!("{id} is no leaf"));
    let key = format!("compose:{id}");
    assert_eq!(node.style.icon.as_deref(), Some(key.as_str()));
    assert!(c.icons.contains_key(&key), "no icon for {id}");
    assert!(find_container(&c.doc.containers, &id).is_none());
}

#[then(expr = "{string} is a zone")]
fn is_zone(world: &mut SceneWorld, id: String) {
    let c = world.composed();
    assert!(
        find_container(&c.doc.containers, &id).is_some(),
        "{id} is no container"
    );
    assert!(!c.icons.contains_key(&format!("compose:{id}")));
}

#[then(expr = "{string} is a level")]
fn is_level(world: &mut SceneWorld, id: String) {
    let c = world.composed();
    let level = find_container(&c.doc.containers, &id).unwrap_or_else(|| panic!("{id} is gone"));
    assert!(level.style.elevation.is_some(), "{id} is no level");
}

#[then(expr = "{string} and {string} have the same color")]
fn same_color(world: &mut SceneWorld, a: String, b: String) {
    let c = world.composed();
    let color = |id: &str| {
        find_container(&c.doc.containers, id)
            .unwrap()
            .style
            .stroke
            .clone()
    };
    assert_eq!(color(&a), color(&b));
}

#[then(expr = "{string} and {string} have different colors")]
fn different_colors(world: &mut SceneWorld, a: String, b: String) {
    let c = world.composed();
    let color = |id: &str| {
        find_container(&c.doc.containers, id)
            .unwrap()
            .style
            .stroke
            .clone()
    };
    assert_ne!(color(&a), color(&b));
}

#[then(expr = "{string} stands on {string} in slot {int}")]
fn stands_on(world: &mut SceneWorld, id: String, block: String, slot: usize) {
    let c = world.composed();
    let member = c
        .members
        .get(&id)
        .unwrap_or_else(|| panic!("{id} is no member"));
    assert_eq!(member.composite, block);
    assert_eq!(member.slot, Some(slot));
    let icon = &c.icons[&format!("compose:{block}")];
    assert!(
        icon.members.iter().any(|m| m.id == id),
        "{id} has no hover target"
    );
}

#[then(expr = "the block {string} has {int} hover targets")]
fn hover_targets(world: &mut SceneWorld, block: String, count: usize) {
    let icon = &world.composed().icons[&format!("compose:{block}")];
    assert_eq!(icon.members.len(), count);
}

#[then(expr = "{string} is a leaf of {string}")]
fn leaf_of(world: &mut SceneWorld, id: String, parent: String) {
    let c = world.composed();
    let zone = find_container(&c.doc.containers, &parent).expect("the parent zone");
    assert!(
        zone.nodes.iter().any(|n| n.id == id),
        "{id} is not in {parent}"
    );
}

#[then(expr = "{string} is not combined")]
fn not_combined(world: &mut SceneWorld, id: String) {
    let c = world.composed();
    assert!(!c.members.contains_key(&id));
    assert!(find_node(&c.doc, &id).is_some(), "{id} is gone");
}

#[then(expr = "{string} is gone")]
fn gone(world: &mut SceneWorld, id: String) {
    let c = world.composed();
    assert!(find_node(&c.doc, &id).is_none());
    assert!(find_container(&c.doc.containers, &id).is_none());
}

#[then("the edges are unchanged")]
fn edges_unchanged(world: &mut SceneWorld) {
    assert_eq!(world.composed().doc.edges, world.doc().edges);
}

#[then(expr = "the copies of {string} are {string}")]
fn copies(world: &mut SceneWorld, id: String, names: String) {
    assert_eq!(world.composed().copies[&id], list(&names));
}

#[then(expr = "the edges leave {string}")]
fn edges_leave(world: &mut SceneWorld, names: String) {
    let sources: Vec<_> = world
        .composed()
        .doc
        .edges
        .iter()
        .map(|e| e.source.node_id.as_str())
        .collect();
    assert_eq!(sources, list(&names));
}

#[then("composing it again gives the same result")]
fn deterministic(world: &mut SceneWorld) {
    let again = prepare(world.doc(), &Registry::builtin(), SIDE);
    assert_eq!(&again, world.composed());
}

#[then(expr = "there is one edge from {string} to {string} labeled {string}")]
fn one_edge(world: &mut SceneWorld, from: String, to: String, label: String) {
    let edges: Vec<_> = world
        .composed()
        .doc
        .edges
        .iter()
        .filter(|e| e.source.node_id == from && e.target.node_id == to)
        .collect();
    assert_eq!(edges.len(), 1, "edges {from} -> {to}: {edges:?}");
    assert_eq!(edges[0].label.as_deref(), Some(label.as_str()));
}

#[then(expr = "no edge ends inside {string}")]
fn no_edge_inside(world: &mut SceneWorld, block: String) {
    let prefix = format!("{block}.");
    for edge in &world.composed().doc.edges {
        for end in [&edge.source.node_id, &edge.target.node_id] {
            assert!(!end.starts_with(&prefix), "edge {} ends at {end}", edge.id);
        }
    }
}

#[then(expr = "{string} is dressed as a {string} chassis")]
fn chassis(world: &mut SceneWorld, id: String, platform: String) {
    let c = world.composed();
    let level = find_container(&c.doc.containers, &id).unwrap_or_else(|| panic!("{id} is gone"));
    assert!(level.style.elevation.is_some(), "{id} is no level");
    let key = level.style.icon.as_deref().expect("an icon");
    let skin = c
        .plates
        .get(key)
        .unwrap_or_else(|| panic!("{id} has no chassis"));
    assert_eq!(skin.platform, platform);
}

#[then(expr = "the edge from {string} to {string} is labeled {string}")]
fn edge_labeled(world: &mut SceneWorld, from: String, to: String, label: String) {
    let edges: Vec<_> = world
        .composed()
        .doc
        .edges
        .iter()
        .filter(|e| e.source.node_id == from && e.target.node_id == to)
        .map(|e| e.label.clone().unwrap_or_default())
        .collect();
    assert!(edges.contains(&label), "edges {from} -> {to}: {edges:?}");
}

#[then(expr = "no edge ends at {string}")]
fn no_edge_at(world: &mut SceneWorld, id: String) {
    for edge in &world.composed().doc.edges {
        assert!(
            edge.source.node_id != id && edge.target.node_id != id,
            "edge {} ends at {id}",
            edge.id
        );
    }
}

/// FNV-1a over the bytes: a stable fingerprint that is short enough to review.
fn fingerprint(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[when("every catalog shape is drawn")]
fn draw_catalog(world: &mut SceneWorld) {
    world.drawings = Catalog::names()
        .map(|name| {
            let svg = Catalog::load(&name).unwrap().render(&name);
            (name, svg)
        })
        .collect();
}

#[when("every container shape is drawn")]
fn draw_containers(world: &mut SceneWorld) {
    world.drawings = Container::ALL
        .into_iter()
        .map(|shape| {
            let title = format!("{} container", shape.name());
            let svg =
                generate_containers::<&str>(shape, &[], &title, shape.default_color()).unwrap();
            (shape.name().to_owned(), svg)
        })
        .collect();
}

#[when("every built-in artwork is drawn on its default body")]
fn draw_artwork(world: &mut SceneWorld) {
    world.drawings = Artwork::names()
        .map(|id| {
            let art = Artwork::builtin(id).unwrap();
            let mount = art.mount;
            let icon = art
                .into_icon(mount, None, IconOptions::default().recess_depth)
                .unwrap();
            let title = id.rsplit('/').next().unwrap_or(id);
            (id.to_owned(), generate_mixed_stack(&[icon], title).unwrap())
        })
        .collect();
}

#[then(expr = "the drawings match {string}")]
fn drawings_match(world: &mut SceneWorld, file: String) {
    // Without the embedded artwork, the artwork and the Argo shapes draw differently.
    if cfg!(not(feature = "artwork")) && file != "containers.txt" {
        return;
    }
    let path = format!("{}/tests/golden/{file}", env!("CARGO_MANIFEST_DIR"));
    let drawn: Vec<String> = world
        .drawings
        .iter()
        .map(|(name, svg)| format!("{name} {}", fingerprint(svg)))
        .collect();
    if std::env::var_os("GRAPHFU_BLESS").is_some() {
        std::fs::write(&path, drawn.join("\n") + "\n").unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path).unwrap_or_default();
    let recorded: Vec<&str> = recorded.lines().collect();
    let changed: Vec<&str> = drawn
        .iter()
        .map(String::as_str)
        .filter(|line| !recorded.contains(line))
        .collect();
    let gone: Vec<&str> = recorded
        .iter()
        .copied()
        .filter(|line| !drawn.iter().any(|d| d == line))
        .collect();
    assert!(
        changed.is_empty() && gone.is_empty(),
        "{} drawings differ from {file}; first drawn: {:?}; first recorded: {:?}",
        changed.len().max(gone.len()),
        changed.first(),
        gone.first()
    );
}
