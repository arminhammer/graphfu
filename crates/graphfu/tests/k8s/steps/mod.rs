//! Step definitions for the Helm chart features.
//!
//! Charts live in `fixtures/` (the `argo-helm` submodule); they are rendered with the real
//! `helm` binary, so every scenario sees exactly what `helm template` produces. Coverage checks
//! re-read the raw manifests rather than trusting the model, so a reference the model forgets
//! fails a scenario instead of silently vanishing from the drawing.

#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use cucumber::gherkin::Step;
use cucumber::{given, then, when};
use graphfu::input::k8s::helm::Chart;
use graphfu::input::k8s::model::Outside;
use graphfu::input::k8s::{
    Endpoint, Graph, GraphOptions, Grouping, Model, RelationKind, Resource, ResourceKey,
    parse_manifests, to_document,
};
use graphfu_engine::{
    ContainerSpec, GraphDocument, LayoutConfig, LayoutEngine as _, LayoutResult, PortfolioEngine,
    SvgRenderOptions, render_svg,
};
use graphfu_iso::{Composition, Registry, prepare};
use serde_json::Value;

#[derive(Debug, Default, cucumber::World)]
pub(crate) struct ChartWorld {
    chart: Option<Chart>,
    grouping: Grouping,
    model: Option<Model>,
    graph: Option<Graph>,
    layout: Option<LayoutResult>,
    composed: Option<Composition>,
    name: String,
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Fetch a chart's subcharts once, so later renders work offline.
fn ensure_dependencies(chart: &Path) {
    let lock = std::fs::read_to_string(chart.join("Chart.lock")).unwrap_or_default();
    let wanted: Vec<(String, String)> = serde_norway::from_str::<Value>(&lock)
        .ok()
        .and_then(|v| v.get("dependencies").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|d| {
            Some((
                d.get("name")?.as_str()?.to_owned(),
                d.get("version")?.as_str()?.to_owned(),
            ))
        })
        .collect();
    let have = |(name, version): &(String, String)| {
        chart
            .join("charts")
            .join(format!("{name}-{version}.tgz"))
            .is_file()
    };
    if wanted.iter().all(have) {
        return;
    }
    let bin = std::env::var("HELM_BIN").unwrap_or_else(|_| "helm".to_owned());
    let status = Command::new(&bin)
        .args(["dependency", "update"])
        .arg(chart)
        .status()
        .unwrap_or_else(|e| panic!("could not run {bin} (run `mise install`): {e}"));
    assert!(
        status.success(),
        "helm dependency update {} failed",
        chart.display()
    );
}

impl ChartWorld {
    const fn chart_mut(&mut self) -> &mut Chart {
        self.chart.as_mut().expect("no chart given")
    }

    const fn model(&self) -> &Model {
        self.model.as_ref().expect("the chart was not rendered")
    }

    const fn graph(&self) -> &Graph {
        self.graph.as_ref().expect("the chart was not rendered")
    }

    /// The key of `Kind/name`: a resource of the release, or one it references.
    /// The resource `Kind/name`, or `namespace/Kind/name` when the name is in several.
    fn key(&self, spec: &str) -> ResourceKey {
        let parts: Vec<&str> = spec.split('/').collect();
        let (namespace, kind, name) = match parts.as_slice() {
            [kind, name] => (None, *kind, *name),
            [ns, kind, name] => (Some(*ns), *kind, *name),
            _ => panic!("expected Kind/name or namespace/Kind/name, got {spec}"),
        };
        let model = self.model();
        model
            .resources
            .iter()
            .map(|r| &r.key)
            .chain(model.missing.keys())
            .find(|k| {
                k.kind == kind
                    && k.name == name
                    && namespace.is_none_or(|ns| k.namespace.as_deref() == Some(ns))
            })
            .cloned()
            .unwrap_or_else(|| panic!("{spec} is neither in the release nor referenced by it"))
    }

    fn id(&self, endpoint: &Endpoint) -> String {
        self.graph()
            .id(endpoint)
            .unwrap_or_else(|| panic!("{endpoint:?} is not drawn"))
            .to_owned()
    }

    /// Labels of the edges drawn from `from` to `to`.
    fn edge_labels(&self, from: &Endpoint, to: &Endpoint) -> Vec<String> {
        let (from, to) = (self.id(from), self.id(to));
        self.graph()
            .doc
            .edges
            .iter()
            .filter(|e| e.source.node_id == from && e.target.node_id == to)
            .map(|e| e.label.clone().unwrap_or_default())
            .collect()
    }

    fn assert_linked(&self, from: &Endpoint, to: &Endpoint) {
        let (a, b) = (self.id(from), self.id(to));
        assert!(
            self.graph()
                .doc
                .edges
                .iter()
                .any(|e| e.source.node_id == a && e.target.node_id == b),
            "no edge {from:?} -> {to:?}"
        );
    }

    /// The mount of `container` in `workload` at `path`, and the volume it mounts.
    fn mount_at(&self, workload: &str, container: &str, path: &str) -> (Endpoint, String) {
        let key = self.key(workload);
        let pod = self.model().pods.get(&key).expect("a workload");
        let c = pod
            .containers
            .iter()
            .find(|c| c.name == container)
            .unwrap_or_else(|| panic!("{workload} has no container {container}"));
        let (index, mount) = c
            .mounts
            .iter()
            .enumerate()
            .find(|(_, m)| m.path == path)
            .unwrap_or_else(|| panic!("{container} mounts nothing at {path}"));
        (
            Endpoint::Mount(key, container.to_owned(), index),
            mount.volume.clone(),
        )
    }

    fn assert_edge(&self, from: &Endpoint, to: &Endpoint, label: &str) {
        let labels = self.edge_labels(from, to);
        assert!(
            labels.iter().any(|l| l == label),
            "no edge {from:?} -> {to:?} labeled {label:?}; edges between them: {labels:?}"
        );
    }
}

fn container_ids(doc: &GraphDocument) -> BTreeSet<String> {
    fn walk(c: &ContainerSpec, out: &mut BTreeSet<String>) {
        out.insert(c.id.clone());
        for child in &c.containers {
            walk(child, out);
        }
    }
    let mut out = BTreeSet::new();
    for c in &doc.containers {
        walk(c, &mut out);
    }
    out
}

fn find_container<'a>(doc: &'a GraphDocument, id: &str) -> Option<&'a ContainerSpec> {
    fn walk<'a>(c: &'a ContainerSpec, id: &str) -> Option<&'a ContainerSpec> {
        if c.id == id {
            return Some(c);
        }
        c.containers.iter().find_map(|child| walk(child, id))
    }
    doc.containers.iter().find_map(|c| walk(c, id))
}

/// The raw pod spec of a resource, read independently of the model.
fn raw_pod_spec(resource: &Resource) -> Option<&Value> {
    let spec = match resource.kind() {
        "Pod" => resource.get("/spec"),
        "CronJob" => resource.get("/spec/jobTemplate/spec/template/spec"),
        _ => resource.get("/spec/template/spec"),
    }?;
    spec.get("containers").map(|_| spec)
}

fn items<'a>(value: &'a Value, key: &str) -> Vec<&'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or_default(|a| a.iter().collect())
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

// ---------------------------------------------------------------- Given

#[given(expr = "the {string} chart")]
fn given_chart(world: &mut ChartWorld, name: String) {
    let path = workspace().join("fixtures/argo-helm/charts").join(&name);
    assert!(
        path.join("Chart.yaml").is_file(),
        "{} is missing: run `git submodule update --init fixtures/argo-helm`",
        path.display()
    );
    ensure_dependencies(&path);
    world.name.clone_from(&name);
    // Released under its usual name, so resource names read as they do in a real install
    // (`argocd-server`, `argo-workflows-server`).
    let release = if name == "argo-cd" { "argocd" } else { &name };
    world.chart = Some(Chart::new(path, release, release));
}

#[given(expr = "the chart's values file {string}")]
fn given_values(world: &mut ChartWorld, file: String) {
    let path = world.chart_mut().path.join(&file);
    assert!(path.is_file(), "{} does not exist", path.display());
    world.name = format!(
        "{}-{}",
        world.name,
        Path::new(&file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("values")
    );
    world.chart_mut().values.push(path);
}

#[given(expr = "the value {string}")]
fn given_set(world: &mut ChartWorld, set: String) {
    world.chart_mut().set.push(set);
}

#[given("resources grouped by namespace")]
fn given_grouping(world: &mut ChartWorld) {
    world.grouping = Grouping::Namespace;
    world.name = format!("{}-by-namespace", world.name);
}

#[given("the manifests")]
fn given_manifests(world: &mut ChartWorld, step: &Step) {
    let yaml = step.docstring.as_deref().expect("a docstring");
    let resources = parse_manifests(yaml, "default").expect("manifests parse");
    let model = Model::new(resources);
    let graph = to_document(
        &model,
        &GraphOptions {
            grouping: world.grouping,
        },
    );
    world.model = Some(model);
    world.graph = Some(graph);
}

// ---------------------------------------------------------------- When

#[when("the chart is rendered")]
fn when_rendered(world: &mut ChartWorld) {
    let chart = world.chart.as_ref().expect("no chart given");
    let yaml = chart.render().unwrap_or_else(|e| panic!("{e}"));
    let resources = parse_manifests(&yaml, &chart.namespace).expect("manifests parse");
    let model = Model::new(resources);
    let graph = to_document(
        &model,
        &GraphOptions {
            grouping: world.grouping,
        },
    );
    world.model = Some(model);
    world.graph = Some(graph);
}

#[when("the chart is laid out")]
fn when_laid_out(world: &mut ChartWorld) {
    when_rendered(world);
    let layout = PortfolioEngine
        .layout(&world.graph().doc, &LayoutConfig::default())
        .expect("layout succeeds");
    // Keep the drawing for review: `out/helm/<chart>[-<values>].svg`.
    let dir = workspace().join("out/helm");
    std::fs::create_dir_all(&dir).expect("create out/helm");
    let svg = render_svg(&layout, &SvgRenderOptions::default());
    std::fs::write(dir.join(format!("{}.svg", world.name)), svg).expect("write svg");
    world.layout = Some(layout);
}

// ---------------------------------------------------------------- Then: coverage

#[then("every resource in the manifests is drawn exactly once")]
fn every_resource_drawn(world: &mut ChartWorld) {
    let graph = world.graph();
    // A binding with a role and subjects is drawn as edges instead of a node.
    let bindings: BTreeSet<&ResourceKey> = graph
        .edges
        .values()
        .filter_map(|r| {
            if let RelationKind::Binds { binding } = &r.kind {
                Some(binding)
            } else {
                None
            }
        })
        .collect();
    let mut seen = BTreeSet::new();
    for resource in &world.model().resources {
        assert!(
            seen.insert(resource.key.clone()),
            "{} appears twice in the manifests",
            resource.key
        );
        let endpoint = Endpoint::Resource(resource.key.clone());
        assert!(
            graph.id(&endpoint).is_some() != bindings.contains(&resource.key),
            "{} is not drawn",
            resource.key
        );
    }
    // A bare pod is its own pod; every other endpoint has an ID of its own.
    let drawn: Vec<&str> = graph
        .ids
        .iter()
        .filter(|(e, _)| !matches!(e, Endpoint::Pod(key) if key.kind == "Pod"))
        .map(|(_, id)| id.as_str())
        .collect();
    let ids: BTreeSet<&str> = drawn.iter().copied().collect();
    assert_eq!(ids.len(), drawn.len(), "two endpoints share a drawn ID");
}

#[then("every pod's containers are drawn inside their workload")]
fn containers_inside(world: &mut ChartWorld) {
    let graph = world.graph();
    for resource in &world.model().resources {
        let Some(spec) = raw_pod_spec(resource) else {
            continue;
        };
        let workload_id = world.id(&Endpoint::Resource(resource.key.clone()));
        let pod_id = world.id(&Endpoint::Pod(resource.key.clone()));
        let outer = find_container(&graph.doc, &workload_id)
            .unwrap_or_else(|| panic!("{} is not drawn as a container", resource.key));
        if pod_id != workload_id {
            assert!(
                outer.containers.iter().any(|c| c.id == pod_id),
                "the pod of {} is not inside it",
                resource.key
            );
        }
        let workload = find_container(&graph.doc, &pod_id).expect("the pod is drawn");
        for field in ["initContainers", "containers"] {
            for container in items(spec, field) {
                let name = text(container, "name");
                let id = world.id(&Endpoint::Container(resource.key.clone(), name.to_owned()));
                assert!(
                    workload.nodes.iter().any(|n| n.id == id)
                        || workload.containers.iter().any(|c| c.id == id),
                    "container {name} of {} is not inside its pod",
                    resource.key
                );
            }
        }
        for volume in items(spec, "volumes") {
            let name = text(volume, "name");
            let id = world.id(&Endpoint::Volume(resource.key.clone(), name.to_owned()));
            assert!(
                workload.nodes.iter().any(|n| n.id == id),
                "volume {name} of {} is not inside its pod",
                resource.key
            );
        }
    }
}

#[then("every volume mount is a node of its container, mounting its pod volume")]
fn every_mount(world: &mut ChartWorld) {
    let doc = &world.graph().doc;
    let mut checked = 0_usize;
    for resource in &world.model().resources {
        let Some(spec) = raw_pod_spec(resource) else {
            continue;
        };
        let volumes: BTreeSet<&str> = items(spec, "volumes")
            .into_iter()
            .map(|v| text(v, "name"))
            .collect();
        for field in ["initContainers", "containers"] {
            for container in items(spec, field) {
                let name = text(container, "name");
                let container_id =
                    world.id(&Endpoint::Container(resource.key.clone(), name.to_owned()));
                for (index, mount) in items(container, "volumeMounts").into_iter().enumerate() {
                    let at = Endpoint::Mount(resource.key.clone(), name.to_owned(), index);
                    let id = world.id(&at);
                    let group = find_container(doc, &container_id).unwrap_or_else(|| {
                        panic!("container {name} of {} has no mounts drawn", resource.key)
                    });
                    let node = group
                        .nodes
                        .iter()
                        .find(|n| n.id == id)
                        .unwrap_or_else(|| panic!("{at:?} is not inside its container"));
                    let path = text(mount, "mountPath");
                    assert!(node.label.starts_with(path), "{:?} for {path}", node.label);
                    let volume = text(mount, "name");
                    if volumes.contains(volume) {
                        let from = Endpoint::Volume(resource.key.clone(), volume.to_owned());
                        world.assert_linked(&from, &at);
                    }
                    checked = checked.saturating_add(1);
                }
            }
        }
    }
    assert!(checked > 0, "no mounts were checked");
}

#[then("every volume backed by a config map, secret or claim is fed by it")]
fn every_backed_volume(world: &mut ChartWorld) {
    let mut checked = 0_usize;
    for resource in &world.model().resources {
        let Some(spec) = raw_pod_spec(resource) else {
            continue;
        };
        let ns = resource.key.namespace.as_deref();
        for volume in items(spec, "volumes") {
            let to = Endpoint::Volume(resource.key.clone(), text(volume, "name").to_owned());
            let mut sources = Vec::new();
            if let Some(cm) = volume.get("configMap") {
                sources.push(ResourceKey::new("ConfigMap", ns, text(cm, "name")));
            }
            if let Some(secret) = volume.get("secret") {
                sources.push(ResourceKey::new("Secret", ns, text(secret, "secretName")));
            }
            if let Some(claim) = volume.get("persistentVolumeClaim") {
                let name = text(claim, "claimName");
                sources.push(ResourceKey::new("PersistentVolumeClaim", ns, name));
            }
            for source in volume
                .pointer("/projected/sources")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(cm) = source.get("configMap") {
                    sources.push(ResourceKey::new("ConfigMap", ns, text(cm, "name")));
                }
                if let Some(secret) = source.get("secret") {
                    sources.push(ResourceKey::new("Secret", ns, text(secret, "name")));
                }
            }
            for source in sources {
                world.assert_linked(&Endpoint::Resource(source), &to);
                checked = checked.saturating_add(1);
            }
        }
    }
    assert!(checked > 0, "no backed volumes were checked");
}

#[then("every environment reference is an edge into its container")]
fn every_env(world: &mut ChartWorld) {
    for resource in &world.model().resources {
        let Some(spec) = raw_pod_spec(resource) else {
            continue;
        };
        let ns = resource.key.namespace.as_deref();
        for field in ["initContainers", "containers"] {
            for container in items(spec, field) {
                let to =
                    Endpoint::Container(resource.key.clone(), text(container, "name").to_owned());
                let mut sources = BTreeSet::new();
                for env in items(container, "env") {
                    for (field, kind) in
                        [("configMapKeyRef", "ConfigMap"), ("secretKeyRef", "Secret")]
                    {
                        if let Some(r) = env.pointer(&format!("/valueFrom/{field}")) {
                            sources.insert(ResourceKey::new(kind, ns, text(r, "name")));
                        }
                    }
                }
                for env in items(container, "envFrom") {
                    for (field, kind) in [("configMapRef", "ConfigMap"), ("secretRef", "Secret")] {
                        if let Some(r) = env.get(field) {
                            sources.insert(ResourceKey::new(kind, ns, text(r, "name")));
                        }
                    }
                }
                for key in sources {
                    let from = Endpoint::Resource(key.clone());
                    let labels = world.edge_labels(&from, &to);
                    assert!(
                        labels.iter().any(|l| l.starts_with("env")),
                        "{key} is read by {to:?} but no env edge is drawn ({labels:?})"
                    );
                }
            }
        }
    }
}

#[then("every edge connects two drawn things")]
fn edges_valid(world: &mut ChartWorld) {
    let doc = &world.graph().doc;
    let mut ids = container_ids(doc);
    ids.extend(doc.all_leaf_nodes().into_iter().map(|n| n.id.clone()));
    for edge in &doc.edges {
        assert!(
            ids.contains(&edge.source.node_id),
            "edge {} starts nowhere",
            edge.id
        );
        assert!(
            ids.contains(&edge.target.node_id),
            "edge {} ends nowhere",
            edge.id
        );
    }
}

#[then(expr = "the release has {int} {string} resource(s)")]
fn kind_count(world: &mut ChartWorld, count: usize, kind: String) {
    let actual = world
        .model()
        .resources
        .iter()
        .filter(|r| r.kind() == kind)
        .count();
    assert_eq!(actual, count, "{kind} count");
}

#[then(expr = "every {string} is drawn as {string}")]
fn kind_icon(world: &mut ChartWorld, kind: String, icon: String) {
    let doc = &world.graph().doc;
    let mut checked = 0_usize;
    for resource in world.model().resources.iter().filter(|r| r.kind() == kind) {
        let id = world.id(&Endpoint::Resource(resource.key.clone()));
        let drawn = find_container(doc, &id)
            .map(|c| c.style.icon.clone())
            .or_else(|| {
                doc.all_leaf_nodes()
                    .into_iter()
                    .find(|n| n.id == id)
                    .map(|n| n.style.icon.clone())
            })
            .expect("drawn");
        assert_eq!(drawn.as_deref(), Some(icon.as_str()), "{}", resource.key);
        checked = checked.saturating_add(1);
    }
    assert!(checked > 0, "no {kind} was checked");
}

// ---------------------------------------------------------------- Then: specific relations

#[then(expr = "container {string} of {string} mounts {string} at {string}")]
fn mounts(
    world: &mut ChartWorld,
    container: String,
    workload: String,
    source: String,
    path: String,
) {
    let (mount, volume) = world.mount_at(&workload, &container, &path);
    let volume = Endpoint::Volume(world.key(&workload), volume);
    world.assert_linked(&Endpoint::Resource(world.key(&source)), &volume);
    world.assert_linked(&volume, &mount);
}

#[then(expr = "container {string} of {string} mounts the pod volume {string} at {string}")]
fn mounts_local(
    world: &mut ChartWorld,
    container: String,
    workload: String,
    volume: String,
    path: String,
) {
    let (mount, mounted) = world.mount_at(&workload, &container, &path);
    assert_eq!(mounted, volume);
    world.assert_linked(&Endpoint::Volume(world.key(&workload), volume), &mount);
}

#[then(expr = "container {string} of {string} reads {int} variable(s) from {string}")]
fn reads_env(
    world: &mut ChartWorld,
    container: String,
    workload: String,
    count: usize,
    source: String,
) {
    let to = Endpoint::Container(world.key(&workload), container);
    let from = Endpoint::Resource(world.key(&source));
    let vars = world
        .model()
        .relations
        .iter()
        .filter(|r| r.from == from && r.to == to)
        .find_map(|r| {
            let RelationKind::Env { vars } = &r.kind else {
                return None;
            };
            Some(vars)
        })
        .unwrap_or_else(|| panic!("no env relation {from:?} -> {to:?}"));
    assert_eq!(vars.len(), count, "{vars:?}");
}

#[then(expr = "{string} routes {string} to container {string} of {string}")]
fn routes(
    world: &mut ChartWorld,
    service: String,
    ports: String,
    container: String,
    workload: String,
) {
    let to = Endpoint::Container(world.key(&workload), container);
    world.assert_edge(&Endpoint::Resource(world.key(&service)), &to, &ports);
}

#[then(expr = "{string} points to {string} as {string}")]
fn related(world: &mut ChartWorld, from: String, to: String, label: String) {
    let to = world.key(&to);
    let from = world.key(&from);
    world.assert_edge(&Endpoint::Resource(from), &Endpoint::Resource(to), &label);
}

#[then(expr = "{string} points to the pod of {string} as {string}")]
fn to_pod(world: &mut ChartWorld, from: String, to: String, label: String) {
    let from = Endpoint::Resource(world.key(&from));
    world.assert_edge(&from, &Endpoint::Pod(world.key(&to)), &label);
}

#[then(expr = "the pod of {string} points to {string} as {string}")]
fn from_pod(world: &mut ChartWorld, from: String, to: String, label: String) {
    let to = Endpoint::Resource(world.key(&to));
    world.assert_edge(&Endpoint::Pod(world.key(&from)), &to, &label);
}

#[then(expr = "{word} {string} outside the release points to {string} as {string}")]
fn from_outside(world: &mut ChartWorld, kind: String, name: String, to: String, label: String) {
    let from = Endpoint::Outside(Outside::new(&kind, &name));
    let to = Endpoint::Resource(world.key(&to));
    world.assert_edge(&from, &to, &label);
}

#[then(expr = "{string} points to {word} {string} outside the release as {string}")]
fn to_outside(world: &mut ChartWorld, from: String, kind: String, name: String, label: String) {
    let from = Endpoint::Resource(world.key(&from));
    let to = Endpoint::Outside(Outside::new(&kind, &name));
    world.assert_edge(&from, &to, &label);
}

#[then(expr = "{string} has no edge to the pod of {string}")]
fn not_to_pod(world: &mut ChartWorld, from: String, to: String) {
    let from = Endpoint::Resource(world.key(&from));
    let labels = world.edge_labels(&from, &Endpoint::Pod(world.key(&to)));
    assert!(labels.is_empty(), "{labels:?}");
}

#[then(expr = "{string} backs the volume {string} of {string}")]
fn backs(world: &mut ChartWorld, source: String, volume: String, workload: String) {
    let to = Endpoint::Volume(world.key(&workload), volume);
    world.assert_linked(&Endpoint::Resource(world.key(&source)), &to);
}

#[then(expr = "{string} selects every pod of its namespace")]
fn selects_namespace(world: &mut ChartWorld, policy: String) {
    let key = world.key(&policy);
    let ns = Endpoint::Namespace(key.namespace.clone().unwrap_or_default());
    world.assert_edge(&Endpoint::Resource(key), &ns, "selects");
}

#[then(expr = "{string} is drawn as missing")]
fn missing(world: &mut ChartWorld, spec: String) {
    let key = world.key(&spec);
    let entry = world
        .model()
        .missing
        .get(&key)
        .unwrap_or_else(|| panic!("{spec} is not missing"));
    assert!(!entry.optional, "{spec} is only optionally referenced");
    assert!(world.graph().id(&Endpoint::Resource(key)).is_some());
}

#[then(expr = "{string} is drawn as missing but optional")]
fn missing_optional(world: &mut ChartWorld, spec: String) {
    let key = world.key(&spec);
    let entry = world
        .model()
        .missing
        .get(&key)
        .unwrap_or_else(|| panic!("{spec} is not missing"));
    assert!(entry.optional, "{spec} is required by some reference");
}

#[then(expr = "{string} is a ghost of {string}")]
fn ghost(world: &mut ChartWorld, spec: String, icon: String) {
    let key = world.key(&spec);
    let optional = world.model().missing.get(&key).expect("missing").optional;
    let id = world.id(&Endpoint::Resource(key));
    let node = world
        .graph()
        .doc
        .all_leaf_nodes()
        .into_iter()
        .find(|n| n.id == id)
        .cloned()
        .expect("a leaf");
    assert_eq!(node.style.icon.as_deref(), Some(icon.as_str()), "{spec}");
    let opacity = node.style.opacity.expect("see-through");
    // Something only optionally referenced is fainter than something required.
    let limit = if optional { 0.4 } else { 0.6 };
    assert!(
        opacity < limit && opacity > 0.1,
        "{spec}: opacity {opacity}"
    );
    assert!(node.style.stroke_dash.is_some(), "{spec} is not dashed");
}

#[then(expr = "{string} is drawn as a helm hook")]
fn hook(world: &mut ChartWorld, spec: String) {
    let key = world.key(&spec);
    let resource = world.model().resource(&key).expect("in the release");
    assert!(!resource.hooks().is_empty(), "{spec} is not a hook");
    let id = world.id(&Endpoint::Resource(key));
    let doc = &world.graph().doc;
    let label = find_container(doc, &id)
        .map(|c| c.label.clone())
        .or_else(|| {
            doc.all_leaf_nodes()
                .into_iter()
                .find(|n| n.id == id)
                .map(|n| n.label.clone())
        })
        .expect("drawn");
    assert!(label.contains("hook:"), "{label:?}");
}

#[then(expr = "{string} is inside the group {string}")]
fn inside_group(world: &mut ChartWorld, spec: String, group: String) {
    let id = world.id(&Endpoint::Resource(world.key(&spec)));
    let doc = &world.graph().doc;
    let found = doc
        .containers
        .iter()
        .flat_map(|ns| &ns.containers)
        .find(|c| c.label == group);
    let group = found.unwrap_or_else(|| panic!("no group {group}"));
    let inside =
        group.nodes.iter().any(|n| n.id == id) || group.containers.iter().any(|c| c.id == id);
    assert!(inside, "{spec} is not in {}", group.label);
}

// ---------------------------------------------------------------- Then: layout

#[then(expr = "the release spans the namespaces {string}")]
fn spans_namespaces(world: &mut ChartWorld, expected: String) {
    let namespaces: BTreeSet<&str> = world
        .model()
        .resources
        .iter()
        .filter_map(|r| r.key.namespace.as_deref())
        .collect();
    let expected: BTreeSet<&str> = expected.split(", ").collect();
    assert_eq!(namespaces, expected);
    for ns in expected {
        let drawn = world.graph().id(&Endpoint::Namespace(ns.to_owned()));
        assert!(drawn.is_some(), "namespace {ns} is not drawn");
    }
}

#[then("the release is empty")]
fn release_empty(world: &mut ChartWorld) {
    let resources = &world.model().resources;
    assert!(resources.is_empty(), "{} resources", resources.len());
    let groups = &world.graph().doc.containers;
    assert_eq!(groups.len(), 0, "{} groups drawn", groups.len());
}

#[then(expr = "the group {string} is in the middle of its namespace")]
fn group_in_middle(world: &mut ChartWorld, group: String) {
    let doc = &world.graph().doc;
    let (namespace, inner) = doc
        .containers
        .iter()
        .find_map(|ns| Some((ns, ns.containers.iter().find(|c| c.label == group)?)))
        .unwrap_or_else(|| panic!("no group {group}"));
    let layout = world.layout.as_ref().expect("not laid out");
    let bbox = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("{id} is not placed"))
            .bbox
    };
    let (outer, inner) = (bbox(&namespace.id), bbox(&inner.id));
    let x = (inner.x + inner.width / 2.0 - outer.x) / outer.width;
    let y = (inner.y + inner.height / 2.0 - outer.y) / outer.height;
    assert!(
        (0.25..=0.75).contains(&x) && (0.25..=0.75).contains(&y),
        "{group} sits at ({x:.2}, {y:.2}) of its namespace"
    );
}

#[then("every node and edge is placed")]
fn placed(world: &mut ChartWorld) {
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
fn no_overlap(world: &mut ChartWorld) {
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

// ---------------------------------------------------------------- Isometric view

#[when("the chart is composed for the isometric view")]
fn when_composed(world: &mut ChartWorld) {
    when_rendered(world);
    world.composed = Some(prepare(&world.graph().doc, &Registry::builtin(), 80.0));
}

#[then("every workload is a chassis with its pod's contents standing on it")]
fn shelves(world: &mut ChartWorld) {
    let composed = world.composed.as_ref().expect("not composed");
    for resource in &world.model().resources {
        let Some(pod) = world.model().pods.get(&resource.key) else {
            continue;
        };
        if resource.kind() == "Pod" {
            continue;
        }
        let shelf_id = world.id(&Endpoint::Resource(resource.key.clone()));
        let shelf = find_container(&composed.doc, &shelf_id)
            .unwrap_or_else(|| panic!("{} is not a level", resource.key));
        assert!(shelf.style.elevation.is_some(), "{} is flat", resource.key);
        let icon = shelf.style.icon.as_deref().expect("an icon");
        assert!(
            composed.plates.contains_key(icon),
            "{} has no chassis",
            resource.key
        );
        let pod_id = world.id(&Endpoint::Pod(resource.key.clone()));
        assert!(
            find_container(&composed.doc, &pod_id).is_none(),
            "the pod of {} is left",
            resource.key
        );
        for c in &pod.containers {
            let id = world.id(&Endpoint::Container(resource.key.clone(), c.name.clone()));
            assert!(
                shelf.nodes.iter().any(|n| n.id == id)
                    || shelf.containers.iter().any(|x| x.id == id),
                "container {} does not stand on {}",
                c.name,
                resource.key
            );
        }
        for v in &pod.volumes {
            let id = world.id(&Endpoint::Volume(resource.key.clone(), v.name.clone()));
            assert!(
                shelf.nodes.iter().any(|n| n.id == id),
                "volume {} does not stand on {}",
                v.name,
                resource.key
            );
        }
        for edge in &composed.doc.edges {
            assert!(
                edge.source.node_id != pod_id && edge.target.node_id != pod_id,
                "edge {} ends at the dissolved pod of {}",
                edge.id,
                resource.key
            );
        }
    }
}

#[then("every edge of the flat view is kept, or moved from a pod to its workload")]
fn edges_kept(world: &mut ChartWorld) {
    let composed = world.composed.as_ref().expect("not composed");
    let flat = &world.graph().doc;
    let pods: BTreeSet<&str> = world
        .graph()
        .ids
        .iter()
        .filter(|(e, _)| matches!(e, Endpoint::Pod(k) if k.kind != "Pod"))
        .map(|(_, id)| id.as_str())
        .collect();
    let kept = composed
        .doc
        .edges
        .iter()
        .map(|e| (e.source.node_id.as_str(), e.target.node_id.as_str()))
        .collect::<BTreeSet<_>>();
    let parent = |id: &str| id.rsplit_once('.').map_or(id, |(p, _)| p).to_owned();
    for edge in &flat.edges {
        let end = |id: &str| {
            if pods.contains(id) {
                parent(id)
            } else {
                id.to_owned()
            }
        };
        let (a, b) = (end(&edge.source.node_id), end(&edge.target.node_id));
        assert!(
            kept.contains(&(a.as_str(), b.as_str())),
            "edge {} ({a} -> {b}) is lost",
            edge.id
        );
    }
}

#[then(expr = "{string} is an edge, not a node")]
fn edge_not_node(world: &mut ChartWorld, spec: String) {
    let key = world.key(&spec);
    assert!(
        world.model().resource(&key).is_some(),
        "{spec} is not in the chart"
    );
    assert!(
        world.graph().id(&Endpoint::Resource(key.clone())).is_none(),
        "{spec} is drawn as a node"
    );
    assert!(
        world
            .graph()
            .edges
            .values()
            .any(|r| matches!(&r.kind, RelationKind::Binds { binding } if *binding == key)),
        "{spec} draws no edge"
    );
}
