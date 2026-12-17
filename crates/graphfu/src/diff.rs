//! Two versions of a diagram as one: what was added, removed, changed and moved.
//!
//! The old and new graphs are merged into one document, the new one with what only the old one
//! had put back where it was, and that document is laid out once. The diff, before and after
//! views are all drawn from that one layout, so switching between them moves nothing.
//!
//! What is the same thing in both versions is decided by its identity, not by where it is drawn:
//! the path of a D2 or Mermaid ID, the kind, namespace and name of a Kubernetes object, the
//! stack and logical ID of a `CloudFormation` resource. So a Deployment that moved to another
//! component is one moved thing, not one removed and one added.

use std::collections::{BTreeMap, BTreeSet};

use graphfu_engine::{
    Change, ContainerSpec, EdgeSpec, GraphDocument, LayoutResult, NodeShape, NodeSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::input::{cfn, k8s};
use crate::{ClientError, InputFormat, LayoutOptions, Scene, parse_source};

/// Which drawing of a diff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum DiffView {
    /// Both versions, with what changed marked.
    #[default]
    Diff,
    /// The old version alone.
    Before,
    /// The new version alone.
    After,
    /// The diff, played on a loop: the old version, what was removed fading out, what was
    /// added fading in, then the new version.
    Animation,
}

/// One thing that differs between the versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DiffEntry {
    /// What happened to it.
    pub change: Change,
    /// Its node, container or edge ID in the drawing.
    pub id: String,
    /// What it is called (an edge: `source -> target`).
    pub label: String,
    /// What differs, as paths into its source (`spec/replicas`), for changed things.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// The ID of an added or removed thing this one came or went with: the resource it is a
    /// part of, or for an edge, an end. [`DiffScene::summary`] leaves these out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<String>,
}

/// The labels of changed edges in the old and in the new version, by ID.
type EdgeLabels = BTreeMap<String, (Option<String>, Option<String>)>;

/// How a node looks in one version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    label: String,
    detail_lines: Vec<String>,
}

/// A laid-out diff: draw any [`DiffView`] of it with [`DiffScene::view`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiffScene {
    /// Both versions laid out as one, every part marked with its [`Change`].
    pub scene: Scene,
    /// Everything that differs, in drawing order.
    pub entries: Vec<DiffEntry>,
    /// Looks of changed nodes in the old and in the new version, by ID.
    before: BTreeMap<String, Look>,
    after: BTreeMap<String, Look>,
    edge_labels: EdgeLabels,
}

impl DiffScene {
    /// The scene of one view. Every view has the same geometry: what a version does not have is
    /// hidden, not taken away.
    #[must_use]
    pub fn view(&self, view: DiffView) -> Scene {
        let mut scene = self.scene.clone();
        let (gone, looks) = match view {
            DiffView::Diff => return scene,
            DiffView::Animation => {
                scene.play_diff = true;
                return scene;
            }
            DiffView::Before => (Change::Added, &self.before),
            DiffView::After => (Change::Removed, &self.after),
        };
        let side = |change: Option<Change>| {
            Some(if change == Some(gone) {
                Change::Absent
            } else {
                Change::Present
            })
        };
        for node in &mut scene.layout.nodes {
            node.style.change = side(node.style.change);
            if let Some(look) = looks.get(&node.id) {
                node.label.clone_from(&look.label);
                node.detail_lines.clone_from(&look.detail_lines);
            }
        }
        for edge in &mut scene.layout.edges {
            edge.style.change = side(edge.style.change);
            if let Some((old, new)) = self.edge_labels.get(&edge.id) {
                edge.label.clone_from(match view {
                    DiffView::Before => old,
                    DiffView::Diff | DiffView::After | DiffView::Animation => new,
                });
            }
        }
        scene
    }

    /// The geometry of the diff view.
    #[must_use]
    pub const fn layout(&self) -> &LayoutResult {
        &self.scene.layout
    }

    /// The differences as text, one line each, under a line counting them. What came or went
    /// with something listed (the pod of a removed Deployment, the edges of a removed node) is
    /// not listed again.
    #[must_use]
    pub fn summary(&self) -> String {
        let listed = || self.entries.iter().filter(|e| e.part_of.is_none());
        let count = |change| listed().filter(|e| e.change == change).count();
        let mut out = format!(
            "{} added, {} removed, {} changed, {} moved\n",
            count(Change::Added),
            count(Change::Removed),
            count(Change::Changed),
            count(Change::Moved),
        );
        for entry in listed() {
            let mark = match entry.change {
                Change::Added => '+',
                Change::Removed => '-',
                Change::Changed => '~',
                Change::Moved => '>',
                Change::Unchanged | Change::Absent | Change::Present | _ => continue,
            };
            out.push(mark);
            out.push(' ');
            out.push_str(&entry.label.replace('\n', " "));
            if !entry.fields.is_empty() {
                out.push_str(" (");
                out.push_str(&entry.fields.join(", "));
                out.push(')');
            }
            out.push('\n');
        }
        out
    }
}

/// One version: its document, and what identifies and describes each part of it.
#[derive(Debug, Clone, Default)]
struct Version {
    doc: GraphDocument,
    /// Identity of nodes and containers that have one besides their ID.
    keys: BTreeMap<String, String>,
    /// Source content of nodes and containers that have more than what is drawn.
    prints: BTreeMap<String, Value>,
    /// What each edge stands for, when the input says.
    relations: BTreeMap<String, String>,
}

impl Version {
    fn key<'a>(&'a self, id: &'a str) -> &'a str {
        self.keys.get(id).map_or(id, String::as_str)
    }
}

/// A node or container of a document, out of the tree.
#[derive(Debug, Clone)]
enum Element {
    Node(NodeSpec),
    Container(ContainerSpec),
}

impl Element {
    fn id(&self) -> &str {
        match self {
            Self::Node(n) => &n.id,
            Self::Container(c) => &c.id,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Node(n) => &n.label,
            Self::Container(c) => &c.label,
        }
    }

    fn print(&self) -> Value {
        match self {
            Self::Node(n) => json!({
                "label": n.label,
                "shape": n.shape,
                "style": n.style,
                "details": n.detail_lines,
                "width": n.width,
                "height": n.height,
            }),
            Self::Container(c) => json!({ "label": c.label, "style": c.style }),
        }
    }

    fn look(&self) -> Look {
        Look {
            label: self.label().to_owned(),
            detail_lines: match self {
                Self::Node(n) => n.detail_lines.clone(),
                Self::Container(_) => Vec::new(),
            },
        }
    }
}

/// Every node and container of `doc` with its parent's ID, parents before children.
fn elements(doc: &GraphDocument) -> Vec<(Option<String>, Element)> {
    fn walk(c: &ContainerSpec, parent: Option<&str>, out: &mut Vec<(Option<String>, Element)>) {
        let shell = ContainerSpec {
            nodes: Vec::new(),
            containers: Vec::new(),
            ..c.clone()
        };
        out.push((parent.map(str::to_owned), Element::Container(shell)));
        for n in &c.nodes {
            out.push((Some(c.id.clone()), Element::Node(n.clone())));
        }
        for child in &c.containers {
            walk(child, Some(&c.id), out);
        }
    }
    let mut out: Vec<_> = doc
        .root_nodes
        .iter()
        .map(|n| (None, Element::Node(n.clone())))
        .collect();
    for c in &doc.containers {
        walk(c, None, &mut out);
    }
    out
}

/// The merged tree being built: every element by ID, and the children of each parent in order.
#[derive(Debug, Default)]
struct Tree {
    elements: BTreeMap<String, Element>,
    children: BTreeMap<Option<String>, Vec<String>>,
    parents: BTreeMap<String, Option<String>>,
}

impl Tree {
    /// Put `element` under `parent`, after the sibling `after` (at the front without one).
    fn insert(&mut self, parent: Option<String>, element: Element, after: Option<&str>) {
        let id = element.id().to_owned();
        // A leaf that had children in the old version holds them as a container.
        if let Some(parent) = &parent
            && let Some(Element::Node(leaf)) = self.elements.get(parent)
        {
            let container = ContainerSpec {
                id: leaf.id.clone(),
                label: leaf.label.clone(),
                direction: None,
                grid: None,
                near: leaf.near.clone(),
                pinned: leaf.pinned,
                style: leaf.style.clone(),
                nodes: Vec::new(),
                containers: Vec::new(),
            };
            self.elements
                .insert(parent.clone(), Element::Container(container));
        }
        let siblings = self.children.entry(parent.clone()).or_default();
        let at = after
            .and_then(|after| siblings.iter().position(|s| s == after))
            .map_or(0, |i| i.saturating_add(1));
        siblings.insert(at, id.clone());
        self.parents.insert(id.clone(), parent);
        self.elements.insert(id, element);
    }

    /// The children of `parent`, as a document holds them.
    fn take(&mut self, parent: Option<&str>) -> (Vec<NodeSpec>, Vec<ContainerSpec>) {
        let ids = self
            .children
            .remove(&parent.map(str::to_owned))
            .unwrap_or_default();
        let (mut nodes, mut containers) = (Vec::new(), Vec::new());
        for id in ids {
            match self.elements.remove(&id) {
                Some(Element::Node(n)) => nodes.push(n),
                Some(Element::Container(mut c)) => {
                    (c.nodes, c.containers) = self.take(Some(&c.id));
                    containers.push(c);
                }
                None => {}
            }
        }
        (nodes, containers)
    }
}

/// The paths at which `old` and `new` differ.
fn differences(old: &Value, new: &Value, path: &str, out: &mut Vec<String>) {
    let join = |part: &str| {
        if path.is_empty() {
            part.to_owned()
        } else {
            format!("{path}/{part}")
        }
    };
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                differences(
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                    &join(key),
                    out,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                differences(a, b, &join(&i.to_string()), out);
            }
        }
        _ if old != new => out.push(path.to_owned()),
        _ => {}
    }
}

/// `old → new` for the words that differ on each line, so the drawing says what changed. Words
/// that were only appended (`×3`) speak for themselves.
fn merged_label(old: &str, new: &str) -> String {
    let (a, b): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    if a.len() != b.len() {
        return new.to_owned();
    }
    a.iter()
        .zip(&b)
        .map(|(a, b)| {
            let (a_words, b_words): (Vec<_>, Vec<_>) =
                (a.split(' ').collect(), b.split(' ').collect());
            let same = a_words
                .iter()
                .zip(&b_words)
                .take_while(|(a, b)| a == b)
                .count();
            let (kept, was) = a_words.split_at(same);
            let now = b_words.get(same..).unwrap_or_default();
            if was.is_empty() || now.is_empty() {
                return (*b).to_owned();
            }
            let mut words = kept.to_vec();
            let (was, now) = (was.join(" "), now.join(" "));
            words.extend([was.as_str(), "→", now.as_str()]);
            words.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The rows of a table or class in both versions, the ones only in one marked.
fn merged_lines(old: &[String], new: &[String]) -> Vec<String> {
    let gone = old
        .iter()
        .filter(|line| !new.contains(line))
        .map(|line| format!("\u{2212} {line}"));
    new.iter()
        .map(|line| {
            if old.contains(line) {
                line.clone()
            } else {
                format!("+ {line}")
            }
        })
        .chain(gone)
        .collect()
}

/// An ID under `parent` like `id` that nothing in `tree` has.
fn free_id(tree: &Tree, parent: Option<&str>, id: &str) -> String {
    let local = id.rsplit('.').next().unwrap_or(id);
    let base = parent.map_or_else(|| local.to_owned(), |p| format!("{p}.{local}"));
    let mut free = base.clone();
    let mut n = 2_usize;
    while tree.elements.contains_key(&free) {
        free = format!("{base}-old{n}");
        n = n.saturating_add(1);
    }
    free
}

/// The merged document, and what is needed to draw each version of it.
struct Merged {
    doc: GraphDocument,
    entries: Vec<DiffEntry>,
    before: BTreeMap<String, Look>,
    after: BTreeMap<String, Look>,
    edge_labels: EdgeLabels,
}

const fn set_change(element: &mut Element, change: Change) {
    match element {
        Element::Node(n) => n.style.change = Some(change),
        Element::Container(c) => c.style.change = Some(change),
    }
}

fn merge(old: &Version, new: &Version) -> Merged {
    let old_elements = elements(&old.doc);
    let old_by_key: BTreeMap<&str, (Option<&str>, &Element)> = old_elements
        .iter()
        .map(|(parent, e)| (old.key(e.id()), (parent.as_deref(), e)))
        .collect();

    let mut tree = Tree::default();
    let mut entries = Vec::new();
    let mut before = BTreeMap::new();
    let mut after = BTreeMap::new();
    // The merged ID of every identity.
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    let mut last: BTreeMap<Option<String>, String> = BTreeMap::new();
    for (parent, mut element) in elements(&new.doc) {
        let id = element.id().to_owned();
        let key = new.key(&id).to_owned();
        let mut fields = Vec::new();
        let change = match old_by_key.get(key.as_str()) {
            None => Change::Added,
            Some((old_parent, was)) => {
                let print = |v: &Version, e: &Element| {
                    v.prints.get(e.id()).cloned().unwrap_or_else(|| e.print())
                };
                differences(&print(old, was), &print(new, &element), "", &mut fields);
                let moved = old_parent.map(|p| old.key(p)) != parent.as_deref().map(|p| new.key(p));
                if fields.is_empty() {
                    if moved {
                        Change::Moved
                    } else {
                        Change::Unchanged
                    }
                } else {
                    let (a, b) = (was.look(), element.look());
                    if a != b {
                        match &mut element {
                            Element::Node(n) => {
                                n.label = merged_label(&a.label, &b.label);
                                if matches!(n.shape, NodeShape::SqlTable | NodeShape::Class) {
                                    n.detail_lines = merged_lines(&a.detail_lines, &b.detail_lines);
                                }
                            }
                            Element::Container(c) => {
                                c.label = merged_label(&a.label, &b.label);
                            }
                        }
                        before.insert(id.clone(), a);
                        after.insert(id.clone(), b);
                    }
                    Change::Changed
                }
            }
        };
        set_change(&mut element, change);
        if change != Change::Unchanged {
            entries.push(DiffEntry {
                change,
                id: id.clone(),
                label: element.label().to_owned(),
                fields,
                part_of: None,
            });
        }
        ids.insert(key, id.clone());
        let after_sibling = last.insert(parent.clone(), id);
        tree.insert(parent, element, after_sibling.as_deref());
    }

    // What only the old version has goes back where it was.
    let mut previous: BTreeMap<Option<&str>, String> = BTreeMap::new();
    for (parent, was) in &old_elements {
        let key = old.key(was.id());
        if let Some(id) = ids.get(key) {
            previous.insert(parent.as_deref(), id.clone());
            continue;
        }
        let parent_id = parent.as_deref().and_then(|p| ids.get(old.key(p))).cloned();
        let mut element = was.clone();
        let id = free_id(&tree, parent_id.as_deref(), was.id());
        match &mut element {
            Element::Node(n) => n.id.clone_from(&id),
            Element::Container(c) => c.id.clone_from(&id),
        }
        set_change(&mut element, Change::Removed);
        entries.push(DiffEntry {
            change: Change::Removed,
            id: id.clone(),
            label: element.label().to_owned(),
            fields: Vec::new(),
            part_of: None,
        });
        ids.insert(key.to_owned(), id.clone());
        let after_sibling = previous.insert(parent.as_deref(), id);
        tree.insert(parent_id, element, after_sibling.as_deref());
    }

    // Parts of a resource that came or went whole. Only resources have source content of their
    // own, so a new group does not swallow the resources in it.
    let resources: BTreeSet<&str> = new
        .prints
        .keys()
        .map(String::as_str)
        .chain(
            old.prints
                .keys()
                .filter_map(|id| ids.get(old.key(id)).map(String::as_str)),
        )
        .collect();
    let gone: BTreeMap<String, Change> = entries
        .iter()
        .filter(|e| matches!(e.change, Change::Added | Change::Removed))
        .map(|e| (e.id.clone(), e.change))
        .collect();
    for entry in &mut entries {
        let mut parent = tree.parents.get(&entry.id).cloned().flatten();
        while let Some(id) = parent {
            if resources.contains(id.as_str()) && gone.get(&id) == Some(&entry.change) {
                entry.part_of = Some(id);
                break;
            }
            parent = tree.parents.get(&id).cloned().flatten();
        }
    }
    let names = tree
        .elements
        .iter()
        .map(|(id, e)| (id.clone(), e.label().to_owned()))
        .collect();
    let (root_nodes, containers) = tree.take(None);
    let (edges, edge_labels) = merge_edges(old, new, &ids, &names, &mut entries);
    for edge in &edges {
        let end = [&edge.source.node_id, &edge.target.node_id]
            .into_iter()
            .find(|id| gone.get(*id).copied() == edge.style.change);
        if let Some(entry) = entries.iter_mut().find(|e| e.id == edge.id) {
            entry.part_of = end.cloned();
        }
    }
    Merged {
        doc: GraphDocument {
            title: new.doc.title.clone(),
            direction: new.doc.direction,
            root_nodes,
            containers,
            edges,
        },
        entries,
        before,
        after,
        edge_labels,
    }
}

/// An edge's identity: the identities it joins, what it stands for, and which one of those it
/// is.
fn edge_keys(version: &Version) -> Vec<(String, &EdgeSpec)> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    version
        .doc
        .edges
        .iter()
        .map(|edge| {
            let end = |e: &graphfu_engine::EndpointRef| {
                format!(
                    "{}\u{1}{}",
                    version.key(&e.node_id),
                    e.port_id.as_deref().unwrap_or_default()
                )
            };
            let base = format!(
                "{}\u{2}{}\u{2}{}",
                end(&edge.source),
                end(&edge.target),
                version.relations.get(&edge.id).map_or("", String::as_str)
            );
            let n = seen.entry(base.clone()).or_default();
            *n = n.saturating_add(1);
            (format!("{base}\u{2}{n}"), edge)
        })
        .collect()
}

fn merge_edges(
    old: &Version,
    new: &Version,
    ids: &BTreeMap<String, String>,
    names: &BTreeMap<String, String>,
    entries: &mut Vec<DiffEntry>,
) -> (Vec<EdgeSpec>, EdgeLabels) {
    let mut old_edges: BTreeMap<String, &EdgeSpec> = edge_keys(old).into_iter().collect();
    let mut edges = Vec::new();
    let mut labels = BTreeMap::new();
    let name = |e: &EdgeSpec| {
        let end = |id: &str| {
            names
                .get(id)
                .map_or_else(|| id.to_owned(), |label| label.replace('\n', " "))
        };
        format!("{} -> {}", end(&e.source.node_id), end(&e.target.node_id))
    };
    for (key, edge) in edge_keys(new) {
        let mut edge = edge.clone();
        let mut fields = Vec::new();
        let change = match old_edges.remove(&key) {
            None => Change::Added,
            Some(was) => {
                let print = |e: &EdgeSpec| {
                    json!({
                        "label": e.label,
                        "style": e.style,
                        "directed": e.directed,
                        "bidirectional": e.bidirectional,
                    })
                };
                differences(&print(was), &print(&edge), "", &mut fields);
                if fields.is_empty() {
                    Change::Unchanged
                } else {
                    if was.label != edge.label {
                        labels.insert(edge.id.clone(), (was.label.clone(), edge.label.clone()));
                        if let (Some(a), Some(b)) = (&was.label, &edge.label) {
                            edge.label = Some(merged_label(a, b));
                        }
                    }
                    Change::Changed
                }
            }
        };
        edge.style.change = Some(change);
        if change != Change::Unchanged {
            entries.push(DiffEntry {
                change,
                id: edge.id.clone(),
                label: name(&edge),
                fields,
                part_of: None,
            });
        }
        edges.push(edge);
    }
    // Removed edges, in the old version's order.
    for (key, was) in edge_keys(old) {
        if !old_edges.contains_key(&key) {
            continue;
        }
        let mut edge = was.clone();
        edge.id = format!("old-{}", was.id);
        for end in [&mut edge.source, &mut edge.target] {
            if let Some(id) = ids.get(old.key(&end.node_id)) {
                end.node_id.clone_from(id);
            }
        }
        edge.style.change = Some(Change::Removed);
        entries.push(DiffEntry {
            change: Change::Removed,
            id: edge.id.clone(),
            label: name(&edge),
            fields: Vec::new(),
            part_of: None,
        });
        edges.push(edge);
    }
    (edges, labels)
}

/// Labels and annotations that change with every chart release and say nothing about what it
/// deploys.
fn is_release_noise(key: &str) -> bool {
    matches!(
        key,
        "helm.sh/chart" | "app.kubernetes.io/version" | "app.kubernetes.io/managed-by"
    ) || key.starts_with("checksum/")
        || key.starts_with("meta.helm.sh/")
}

fn without_noise(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let mut v = without_noise(v);
                    if matches!(k.as_str(), "labels" | "annotations")
                        && let Value::Object(entries) = &mut v
                    {
                        entries.retain(|key, _| !is_release_noise(key));
                    }
                    (k.clone(), v)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_noise).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
    }
}

/// The name of an enum variant, from its `Debug` form.
fn variant(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    text.split([' ', '(', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn kubernetes_version(source: &str, options: &LayoutOptions) -> Result<Version, ClientError> {
    use k8s::Endpoint;

    let namespace = options.kubernetes.namespace.as_deref().unwrap_or("default");
    let model = k8s::Model::new(k8s::parse_manifests(source, namespace)?);
    let graph = k8s::to_document(
        &model,
        &k8s::GraphOptions {
            grouping: options.kubernetes.grouping.into(),
        },
    );
    let mut version = Version {
        doc: graph.doc,
        ..Version::default()
    };
    for (endpoint, id) in &graph.ids {
        // A mount is known by what is mounted where, not by its place in the list.
        let key = match endpoint {
            Endpoint::Mount(owner, container, index) => {
                let mount = model
                    .pods
                    .get(owner)
                    .and_then(|pod| pod.containers.iter().find(|c| &c.name == container))
                    .and_then(|c| c.mounts.get(*index));
                format!(
                    "mount {owner:?} {container} {:?}",
                    mount.map(k8s::model::Mount::label)
                )
            }
            Endpoint::Resource(_)
            | Endpoint::Pod(_)
            | Endpoint::Container(..)
            | Endpoint::Volume(..)
            | Endpoint::Namespace(_)
            | Endpoint::Outside(_) => format!("{endpoint:?}"),
        };
        version.keys.insert(id.clone(), key);
        if let Endpoint::Resource(key) = endpoint
            && let Some(resource) = model.resource(key)
        {
            let mut body = without_noise(&resource.body);
            if let Some(metadata) = body.get_mut("metadata").and_then(Value::as_object_mut) {
                metadata.remove("namespace");
                // The component label is where the resource is drawn: changing it is a move,
                // which the drawing shows as one.
                if options.kubernetes.grouping == crate::Grouping::Component
                    && let Some(labels) = metadata.get_mut("labels").and_then(Value::as_object_mut)
                {
                    labels.remove("app.kubernetes.io/component");
                }
            }
            version.prints.insert(id.clone(), body);
        }
    }
    for (id, relation) in &graph.edges {
        version
            .relations
            .insert(id.clone(), variant(&relation.kind));
    }
    Ok(version)
}

fn cloudformation_version(source: &str, options: &LayoutOptions) -> Result<Version, ClientError> {
    use cfn::model::Endpoint;

    let model = cfn::Model::new(cfn::parse_stacks(source)?);
    let graph = cfn::to_document(
        &model,
        &cfn::GraphOptions {
            grouping: options.cloudformation.grouping.into(),
        },
    );
    let mut version = Version {
        doc: graph.doc,
        ..Version::default()
    };
    for (endpoint, id) in &graph.ids {
        version.keys.insert(id.clone(), format!("{endpoint:?}"));
        if let Endpoint::Resource(key) = endpoint
            && let Some(resource) = model
                .stacks
                .iter()
                .filter(|s| s.name == key.stack)
                .flat_map(|s| &s.template.resources)
                .find(|r| r.id == key.id)
        {
            version.prints.insert(
                id.clone(),
                json!({
                    "Type": resource.kind,
                    "Properties": resource.properties,
                    "Condition": resource.condition,
                }),
            );
        }
    }
    for (key, id) in &graph.floors {
        version
            .keys
            .entry(id.clone())
            .or_insert_with(|| format!("floor {key:?}"));
    }
    for (id, relations) in &graph.edges {
        let kinds: BTreeSet<String> = relations.iter().map(|r| variant(&r.kind)).collect();
        version
            .relations
            .insert(id.clone(), kinds.into_iter().collect::<Vec<_>>().join("+"));
    }
    Ok(version)
}

fn version_of(source: &str, options: &LayoutOptions) -> Result<Version, ClientError> {
    match options.input {
        InputFormat::Kubernetes => kubernetes_version(source, options),
        InputFormat::CloudFormation => cloudformation_version(source, options),
        InputFormat::D2 | InputFormat::Mermaid => Ok(Version {
            doc: parse_source(source, options)?,
            ..Version::default()
        }),
    }
}

/// Lay out the difference between `old` and `new`, both of `options.input`.
///
/// ```
/// use graphfu::diff::{DiffView, layout_diff};
/// use graphfu::{LayoutOptions, render_scene};
///
/// let options = LayoutOptions::default();
/// let diff = layout_diff("a -> b\n", "a -> c\n", &options)?;
/// assert!(diff.summary().starts_with("1 added, 1 removed"));
/// let before = render_scene(&diff.view(DiffView::Before), &options);
/// assert!(before.contains("data-diff=\"absent\""));
/// # Ok::<(), graphfu::ClientError>(())
/// ```
///
/// # Errors
///
/// Returns [`ClientError`] if either source cannot be parsed, or the merged diagram cannot be
/// laid out.
pub fn layout_diff(
    old: &str,
    new: &str,
    options: &LayoutOptions,
) -> Result<DiffScene, ClientError> {
    let merged = merge(&version_of(old, options)?, &version_of(new, options)?);
    Ok(DiffScene {
        scene: crate::layout_document(merged.doc, options)?,
        entries: merged.entries,
        before: merged.before,
        after: merged.after,
        edge_labels: merged.edge_labels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Projection, render_scene};

    fn changes(diff: &DiffScene) -> Vec<(Change, &str)> {
        diff.entries
            .iter()
            .map(|e| (e.change, e.label.as_str()))
            .collect()
    }

    fn kubernetes() -> LayoutOptions {
        LayoutOptions {
            input: InputFormat::Kubernetes,
            ..LayoutOptions::default()
        }
    }

    const APP: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\n  labels: {app.kubernetes.io/component: web, helm.sh/chart: app-1.0.0}\nspec:\n  template:\n    metadata:\n      annotations: {checksum/config: aaa}\n    spec:\n      containers: [{name: web, image: 'nginx:1.25'}]\n";

    #[test]
    fn a_version_compared_with_itself_has_no_changes() {
        let d2 = "a -> b\ng: { c; d }\nb -> g.c\nb -> g.c: twice\n";
        let diff = layout_diff(d2, d2, &LayoutOptions::default()).unwrap();
        assert_eq!(changes(&diff), []);
    }

    #[test]
    fn additions_removals_and_edits_are_told_apart() {
        let diff = layout_diff(
            "a: A\nb\na -> b\n",
            "a: Renamed\nc\na -> c\n",
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(
            changes(&diff),
            [
                (Change::Changed, "A → Renamed"),
                (Change::Added, "c"),
                (Change::Removed, "b"),
                (Change::Added, "A → Renamed -> c"),
                (Change::Removed, "A → Renamed -> b"),
            ]
        );
    }

    #[test]
    fn removed_things_stay_in_their_container() {
        let diff = layout_diff(
            "g: { a; b: { c } }\n",
            "g: { a }\n",
            &LayoutOptions::default(),
        )
        .unwrap();
        let parent = |id: &str| {
            let node = diff.layout().nodes.iter().find(|n| n.id == id);
            node.and_then(|n| n.parent_id.clone())
        };
        assert_eq!(parent("g.b").as_deref(), Some("g"));
        assert_eq!(parent("g.b.c").as_deref(), Some("g.b"));
    }

    #[test]
    fn every_view_has_the_same_geometry() {
        let options = LayoutOptions::default();
        let diff = layout_diff("a -> b\nb -> c\n", "a -> b\nb -> d\nd -> e\n", &options).unwrap();
        let geometry = |view| {
            let layout = diff.view(view).layout;
            let nodes: Vec<_> = layout
                .nodes
                .iter()
                .map(|n| (n.id.clone(), n.bbox))
                .collect();
            let edges: Vec<_> = layout.edges.iter().map(|e| e.polyline.clone()).collect();
            (nodes, edges, layout.canvas)
        };
        assert_eq!(geometry(DiffView::Before), geometry(DiffView::Diff));
        assert_eq!(geometry(DiffView::After), geometry(DiffView::Diff));

        let size = |svg: &str| svg.lines().next().unwrap().to_owned();
        for projection in [Projection::Flat, Projection::Isometric, Projection::Plan] {
            let options = LayoutOptions {
                projection,
                ..LayoutOptions::default()
            };
            let svg = |view| render_scene(&diff.view(view), &options);
            let (both, before) = (svg(DiffView::Diff), svg(DiffView::Before));
            assert_eq!(size(&both), size(&before));
            assert!(both.contains("data-diff-legend"));
            assert!(!before.contains("data-diff-legend"));
            assert!(before.contains(r#"data-diff="absent""#));
        }
    }

    #[test]
    fn the_animation_plays_the_diff_in_place() {
        let diff = layout_diff("a -> b\n", "a -> c\n", &LayoutOptions::default()).unwrap();
        assert_eq!(diff.view(DiffView::Animation).layout, diff.scene.layout);
        for projection in [Projection::Flat, Projection::Isometric, Projection::Switch] {
            let mut options = LayoutOptions {
                projection,
                ..LayoutOptions::default()
            };
            let svg = |view, options: &LayoutOptions| render_scene(&diff.view(view), options);
            let played = svg(DiffView::Animation, &options);
            assert!(played.contains("@keyframes gl-diff-removed"));
            assert!(!svg(DiffView::Diff, &options).contains("@keyframes gl-diff"));
            // Still, it is the diff drawing.
            options.svg.animations = Some(false);
            assert_eq!(
                svg(DiffView::Animation, &options),
                svg(DiffView::Diff, &options)
            );
        }
    }

    #[test]
    fn release_noise_is_not_a_change() {
        let bumped = APP.replace("app-1.0.0", "app-2.0.0").replace("aaa", "bbb");
        let diff = layout_diff(APP, &bumped, &kubernetes()).unwrap();
        assert_eq!(changes(&diff), []);
    }

    #[test]
    fn a_new_component_is_a_move_and_a_new_image_a_change() {
        let moved = APP.replace("component: web", "component: front");
        let diff = layout_diff(APP, &moved, &kubernetes()).unwrap();
        assert!(changes(&diff).contains(&(Change::Moved, "Deployment web")));

        let diff = layout_diff(APP, &APP.replace("1.25", "1.27"), &kubernetes()).unwrap();
        assert!(diff.summary().contains("~ web nginx:1.25 → nginx:1.27"));
        assert!(
            diff.summary()
                .contains("spec/template/spec/containers/0/image")
        );
    }

    #[test]
    fn a_removed_resource_is_listed_once() {
        let other = "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: c}\n";
        let diff = layout_diff(&format!("{APP}---\n{other}"), other, &kubernetes()).unwrap();
        let summary = diff.summary();
        assert!(summary.contains("- Deployment web"), "{summary}");
        assert!(!summary.contains("nginx"), "{summary}");
        assert!(diff.entries.iter().any(|e| e.part_of.is_some()));
    }

    #[test]
    fn labels_say_only_what_differs() {
        assert_eq!(
            merged_label("Deployment web", "Deployment web ×3"),
            "Deployment web ×3"
        );
        assert_eq!(merged_label("web ×2", "web ×3"), "web ×2 → ×3");
        assert_eq!(
            merged_label("a\nnginx:1", "a\nnginx:2"),
            "a\nnginx:1 → nginx:2"
        );
    }

    #[test]
    fn cloudformation_properties_are_compared() {
        let options = LayoutOptions {
            input: InputFormat::CloudFormation,
            ..LayoutOptions::default()
        };
        let old =
            "Resources:\n  Q:\n    Type: AWS::SQS::Queue\n    Properties: {DelaySeconds: 1}\n";
        let diff = layout_diff(old, &old.replace("Seconds: 1", "Seconds: 2"), &options).unwrap();
        assert_eq!(diff.entries.len(), 1);
        assert_eq!(diff.entries[0].change, Change::Changed);
        assert_eq!(diff.entries[0].fields, ["Properties/DelaySeconds"]);
    }
}
