//! Step definitions for the `CloudFormation` features.
//!
//! The templates are the CDK examples' `cdk synth` output, committed under
//! `fixtures/cloudformation` (regenerate with `mise run cfn-fixtures`). Coverage checks re-read
//! the raw templates rather than trusting the model, so a reference the model forgets fails a
//! scenario instead of silently vanishing from the drawing.

#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cucumber::{given, then, when};
use graphfu::input::cfn::refs::{Via, references};
use graphfu::input::cfn::{
    Endpoint, Graph, GraphOptions, Grouping, Model, RelationKind, ResourceKey, assembly, catalog,
    parse_stacks, to_document,
};
use graphfu_engine::{
    ContainerSpec, LayoutConfig, LayoutEngine as _, LayoutResult, PortfolioEngine,
};
use graphfu_iso::{Composition, Registry, prepare};

#[derive(Debug, Default, cucumber::World)]
pub(crate) struct StackWorld {
    text: String,
    grouping: Option<Grouping>,
    model: Option<Model>,
    graph: Option<Graph>,
    layout: Option<LayoutResult>,
    composed: Option<Composition>,
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl StackWorld {
    const fn model(&self) -> &Model {
        self.model.as_ref().expect("the stacks were not drawn")
    }

    const fn graph(&self) -> &Graph {
        self.graph.as_ref().expect("the stacks were not drawn")
    }

    /// The resource named by its logical ID, or by its CDK construct path (without the
    /// `/Resource` every L1 resource ends with).
    fn key(&self, spec: &str) -> ResourceKey {
        self.model()
            .resources()
            .find(|(_, r)| {
                r.id == spec
                    || r.cdk_path()
                        .is_some_and(|p| p == spec || p.strip_suffix("/Resource") == Some(spec))
            })
            .map_or_else(|| panic!("no resource {spec}"), |(key, _)| key)
    }

    fn id(&self, spec: &str) -> String {
        let key = self.key(spec);
        self.graph()
            .id(&Endpoint::Resource(key))
            .unwrap_or_else(|| panic!("{spec} is not drawn"))
            .to_owned()
    }

    /// The container of `spec`: where what belongs to it is, or its own ID.
    fn container(&self, spec: &str) -> String {
        let key = self.key(spec);
        self.graph()
            .floors
            .get(&key)
            .cloned()
            .unwrap_or_else(|| self.id(spec))
    }

    fn edges_between(&self, from: &str, to: &str) -> Vec<(String, Vec<RelationKind>)> {
        let graph = self.graph();
        graph
            .doc
            .edges
            .iter()
            .filter(|e| e.source.node_id == from && e.target.node_id == to)
            .map(|e| {
                let kinds = graph
                    .edges
                    .get(&e.id)
                    .map_or_else(Vec::new, |rs| rs.iter().map(|r| r.kind.clone()).collect());
                (e.label.clone().unwrap_or_default(), kinds)
            })
            .collect()
    }
}

fn is_inside(child: &str, parent: &str) -> bool {
    child.starts_with(&format!("{parent}."))
}

// ---------------------------------------------------------------- Given

#[given(expr = "the CDK example {string}")]
fn given_example(world: &mut StackWorld, example: String) {
    let dir = workspace().join("fixtures/cloudformation").join(&example);
    world.text = assembly::read_dir(&dir).unwrap_or_else(|e| panic!("{example}: {e}"));
}

#[given("the template")]
fn given_template(world: &mut StackWorld, step: &cucumber::gherkin::Step) {
    world.text = step.docstring.clone().expect("a docstring");
}

#[given("resources are not grouped by construct")]
const fn given_stack_grouping(world: &mut StackWorld) {
    world.grouping = Some(Grouping::Stack);
}

// ---------------------------------------------------------------- When

#[when("the stacks are drawn")]
fn when_drawn(world: &mut StackWorld) {
    let stacks = parse_stacks(&world.text).expect("the templates parse");
    let model = Model::new(stacks);
    let options = GraphOptions {
        grouping: world.grouping.unwrap_or_default(),
    };
    world.graph = Some(to_document(&model, &options));
    world.model = Some(model);
}

#[when("the stacks are laid out")]
fn when_laid_out(world: &mut StackWorld) {
    when_drawn(world);
    let layout = PortfolioEngine
        .layout(&world.graph().doc, &LayoutConfig::default())
        .expect("layout succeeds");
    world.layout = Some(layout);
}

#[when("the stacks are composed for the isometric view")]
fn when_composed(world: &mut StackWorld) {
    when_drawn(world);
    world.composed = Some(prepare(&world.graph().doc, &Registry::builtin(), 80.0));
}

// ---------------------------------------------------------------- Then: coverage

fn drawn_ids(doc: &graphfu_engine::GraphDocument) -> BTreeSet<String> {
    fn walk(c: &ContainerSpec, ids: &mut BTreeSet<String>) {
        ids.insert(c.id.clone());
        ids.extend(c.nodes.iter().map(|n| n.id.clone()));
        for child in &c.containers {
            walk(child, ids);
        }
    }
    let mut ids: BTreeSet<String> = doc.root_nodes.iter().map(|n| n.id.clone()).collect();
    for container in &doc.containers {
        walk(container, &mut ids);
    }
    ids
}

#[then("every resource is drawn or folded into what it stands for")]
fn every_resource_accounted(world: &mut StackWorld) {
    let (model, graph) = (world.model(), world.graph());
    let ids = drawn_ids(&graph.doc);
    for (key, resource) in model.resources() {
        let drawn = graph
            .id(&Endpoint::Resource(key.clone()))
            .is_some_and(|id| ids.contains(id));
        let folded = model.folded.contains_key(&key);
        assert!(
            drawn != folded,
            "{key} ({}) is {} but must be exactly one of drawn or folded",
            resource.kind,
            if drawn { "both" } else { "neither" }
        );
    }
}

#[then("every edge connects two drawn things")]
fn edges_connect(world: &mut StackWorld) {
    let graph = world.graph();
    let ids = drawn_ids(&graph.doc);
    for edge in &graph.doc.edges {
        for end in [&edge.source.node_id, &edge.target.node_id] {
            assert!(ids.contains(end), "edge {} ends at undrawn {end}", edge.id);
        }
    }
    assert_eq!(graph.edges.len(), graph.doc.edges.len());
}

/// Every reference between two drawn resources shows: as an edge between them (or between what
/// is inside them), as the placement of one in the network of the other, or as one belonging to
/// the other. Ordering (`DependsOn`) is not architecture and is not drawn.
#[then("every reference between drawn resources is an edge, a placement or a membership")]
fn references_shown(world: &mut StackWorld) {
    let (model, graph) = (world.model(), world.graph());
    let connected = |a: &str, b: &str| {
        graph.doc.edges.iter().any(|e| {
            let (s, t) = (&e.source.node_id, &e.target.node_id);
            let inside = |end: &str, owner: &str| end == owner || is_inside(end, owner);
            (inside(s, a) && inside(t, b)) || (inside(s, b) && inside(t, a))
        })
    };
    let mut missing = Vec::new();
    for (key, resource) in model.resources() {
        if model.folded.contains_key(&key) {
            continue;
        }
        let (refs, _) = references(&resource.properties);
        for reference in refs.iter().filter(|r| r.via != Via::DependsOn) {
            let target = ResourceKey::new(&key.stack, &reference.target);
            let Some(other) = model.resource(&target) else {
                continue;
            };
            if model.folded.contains_key(&target) || target == key {
                continue;
            }
            let placement = catalog::is_vpc(&other.kind)
                || catalog::is_subnet(&other.kind)
                || model.parents.get(&key) == Some(&target)
                || model.parents.get(&target) == Some(&key)
                // Policies and trust documents are the grants of the role.
                || reference.path.starts_with("/Policies")
                || reference.path.starts_with("/AssumeRolePolicy")
                // A task's containers read what they read as containers.
                || reference.path.starts_with("/ContainerDefinitions")
                // The service's load balancers reach its containers.
                || reference.path.ends_with("/TargetGroupArn") && resource.kind == "AWS::ECS::Service"
                || model.tasks.contains_key(&target) && resource.kind == "AWS::ECS::Service";
            if placement {
                continue;
            }
            let (Some(a), Some(b)) = (
                graph.id(&Endpoint::Resource(key.clone())),
                graph.id(&Endpoint::Resource(target.clone())),
            ) else {
                continue;
            };
            if !connected(a, b) {
                missing.push(format!("{key} -> {target} via {}", reference.path));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "references not shown:\n{}",
        missing.join("\n")
    );
}

#[then("everything with a subnet stands in it, and everything in a VPC stands in the VPC")]
fn layering(world: &mut StackWorld) {
    let model = world.model();
    for (key, home) in &model.homes {
        let Some(id) = world.graph().id(&Endpoint::Resource(key.clone())) else {
            continue;
        };
        for zone in [&home.subnet, &home.vpc]
            .into_iter()
            .flatten()
            .filter(|z| *z != key)
        {
            let zone_id = world.container(&zone.id);
            assert!(
                is_inside(id, &zone_id),
                "{key} ({id}) is not inside {zone} ({zone_id})"
            );
        }
    }
}

#[then("every resource type has an isometric icon")]
fn icons(world: &mut StackWorld) {
    let registry = Registry::builtin();
    let mut without = BTreeSet::new();
    for (_, resource) in world.model().resources() {
        match catalog::icon(&resource.kind) {
            Some(key) if registry.kind(key).is_some() => {}
            Some(key) => panic!("{} has the unknown icon {key}", resource.kind),
            None => {
                without.insert(resource.kind.clone());
            }
        }
    }
    assert!(without.is_empty(), "no icon for {without:?}");
}

// ---------------------------------------------------------------- Then: structure

#[then(expr = "{string} is inside {string}")]
fn inside(world: &mut StackWorld, child: String, parent: String) {
    let (child_id, parent_id) = (world.id(&child), world.container(&parent));
    assert!(
        is_inside(&child_id, &parent_id),
        "{child_id} is not inside {parent_id}"
    );
}

#[then(expr = "{string} has an edge to {string} labeled {string}")]
fn has_edge(world: &mut StackWorld, from: String, to: String, label: String) {
    let (a, b) = (world.id(&from), world.id(&to));
    let found = world.edges_between(&a, &b);
    assert!(
        found
            .iter()
            .any(|(l, _)| l.split(", ").any(|part| part == label)),
        "no edge {from} -> {to} labeled {label}; found {found:?}"
    );
}

#[then(expr = "{string} is connected to {string}")]
fn connected(world: &mut StackWorld, one: String, other: String) {
    let (a, b) = (world.id(&one), world.id(&other));
    assert!(
        !world.edges_between(&a, &b).is_empty() || !world.edges_between(&b, &a).is_empty(),
        "no edge between {one} and {other}"
    );
}

#[then(expr = "{string} is a container")]
fn is_container(world: &mut StackWorld, spec: String) {
    fn find<'a>(c: &'a ContainerSpec, id: &str) -> Option<&'a ContainerSpec> {
        if c.id == id {
            return Some(c);
        }
        c.containers.iter().find_map(|child| find(child, id))
    }
    let id = world.id(&spec);
    let graph = world.graph();
    let holder = graph
        .doc
        .containers
        .iter()
        .find_map(|c| find(c, &id))
        .unwrap_or_else(|| panic!("{spec} ({id}) is not a container"));
    assert_eq!(holder.id, id);
}

#[then(expr = "the Internet reaches {string} on {string}")]
fn internet_reaches(world: &mut StackWorld, spec: String, ports: String) {
    let to = world.id(&spec);
    let outside = Endpoint::Outside(graphfu::input::cfn::Outside::new("Anywhere", "internet"));
    let from = world
        .graph()
        .id(&outside)
        .expect("the Internet is drawn")
        .to_owned();
    let found = world.edges_between(&from, &to);
    assert!(found.iter().any(|(l, _)| *l == ports), "found {found:?}");
}

#[then(expr = "the stack {string} is drawn")]
fn stack_drawn(world: &mut StackWorld, name: String) {
    assert!(
        world.graph().id(&Endpoint::Stack(name.clone())).is_some(),
        "no stack {name}"
    );
}

#[then(expr = "the stack {string} has an edge to the stack {string}")]
fn stack_edge(world: &mut StackWorld, parent: String, nested: String) {
    let graph = world.graph();
    let to = graph
        .id(&Endpoint::Stack(nested.clone()))
        .expect("nested stack")
        .to_owned();
    assert!(
        graph.doc.edges.iter().any(|e| e.target.node_id == to
            && is_inside(
                &e.source.node_id,
                graph.id(&Endpoint::Stack(parent.clone())).unwrap_or("")
            )),
        "no edge into {nested}"
    );
}

// ---------------------------------------------------------------- Then: layout, isometric

#[then("every node and edge is placed")]
fn placed(world: &mut StackWorld) {
    let layout = world.layout.as_ref().expect("not laid out");
    let doc = &world.graph().doc;
    let placed: BTreeSet<&str> = layout.nodes.iter().map(|n| n.id.as_str()).collect();
    for node in doc.all_leaf_nodes() {
        assert!(
            placed.contains(node.id.as_str()),
            "{} is not placed",
            node.id
        );
    }
    assert_eq!(layout.edges.len(), doc.edges.len(), "edges routed");
}

#[then("no two nodes overlap")]
fn no_overlap(world: &mut StackWorld) {
    let layout = world.layout.as_ref().expect("not laid out");
    let leaves: Vec<_> = layout.nodes.iter().filter(|n| !n.is_container).collect();
    for (i, a) in leaves.iter().enumerate() {
        for b in leaves.iter().skip(i.saturating_add(1)) {
            assert!(
                !a.bbox.overlaps_with_margin(b.bbox, -0.5),
                "{} overlaps {}",
                a.id,
                b.id
            );
        }
    }
}

#[then(expr = "the ECS service {string} is a chassis the task's containers stand on")]
fn ecs_chassis(world: &mut StackWorld, spec: String) {
    let id = world.id(&spec);
    let composed = world.composed.as_ref().expect("not composed");
    assert!(
        composed.plates.contains_key("ecs/service"),
        "no ECS chassis skin"
    );
    assert!(
        composed
            .doc
            .containers
            .iter()
            .any(|c| has_container(c, &id)),
        "{id} is not a container of the composed document"
    );
}

fn has_container(c: &ContainerSpec, id: &str) -> bool {
    c.id == id || c.containers.iter().any(|child| has_container(child, id))
}

#[then("every drawn kind is known to the icon registry")]
fn kinds_known(world: &mut StackWorld) {
    let registry = Registry::builtin();
    let doc = &world.graph().doc;
    for node in doc.all_leaf_nodes() {
        if let Some(key) = &node.style.icon {
            assert!(
                registry.kind(key).is_some(),
                "{} has the unknown kind {key}",
                node.id
            );
        }
    }
}
