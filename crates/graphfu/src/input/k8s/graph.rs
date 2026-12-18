//! A [`Model`] drawn as a compound graph.
//!
//! - Every namespace is a container (cluster-scoped resources share one), split by default
//!   into one container per `app.kubernetes.io/component`, packed in a grid with the most
//!   connected (usually `shared`) in the middle. Config maps, secrets, claims, service accounts
//!   and cluster roles go with the component that uses them, or into `shared` when several do.
//! - A workload (anything with a pod template) is a container holding its pod; a bare pod is
//!   its own pod. The pod holds its volumes (every volume of the pod spec) and its containers;
//!   a container with volume mounts is a container of one node per mount. Every other
//!   resource is a node.
//! - Resources referenced but not in the manifests are dashed nodes; users, groups and network
//!   peers outside the release are dashed nodes in an `outside the release` group.
//! - Relations are edges, from what is provided or who acts to what uses or is acted on:
//!   config maps, secrets and claims point at the pod volumes they back, volumes at the
//!   mounts that mount them, config maps and secrets at the containers that read them
//!   (`env`), services at the containers their ports reach. A role binding is no node but an
//!   edge from its role to each of its subjects.

use std::collections::{BTreeMap, BTreeSet};

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, GridSpec,
    NodeShape, NodeSpec, VisualStyle,
};

use crate::input::k8s::manifest::{Resource, ResourceKey};
use crate::input::k8s::model::{Endpoint, Model, Outside, Pod, Relation, RelationKind};

/// How resources are grouped inside their namespace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Grouping {
    /// All of a namespace's resources side by side.
    Namespace,
    /// One container per `app.kubernetes.io/component` label value inside each namespace;
    /// resources without the label stay directly in the namespace. Config maps, secrets,
    /// claims, service accounts and cluster roles go with the component that uses them, or
    /// into a `shared` container when several components do.
    #[default]
    Component,
}

/// Options for [`to_document`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct GraphOptions {
    /// How resources are grouped inside their namespace.
    pub grouping: Grouping,
}

/// The drawn graph, and where each part of the model went.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Graph {
    /// The document to lay out.
    pub doc: GraphDocument,
    /// Node or container ID of every endpoint drawn.
    pub ids: BTreeMap<Endpoint, String>,
    /// The edge drawn for each relation, by edge ID.
    pub edges: BTreeMap<String, Relation>,
}

impl Graph {
    /// The ID drawn for `endpoint`.
    #[must_use]
    pub fn id(&self, endpoint: &Endpoint) -> Option<&str> {
        self.ids.get(endpoint).map(String::as_str)
    }
}

/// An ID segment: dots separate path levels, so they and anything unusual become `_`.
fn segment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// The part of an image reference after the registry and repository path.
fn short_image(image: &str) -> &str {
    image.rsplit('/').next().unwrap_or(image)
}

const CLUSTER_ID: &str = "cluster";
const OUTSIDE_ID: &str = "outside";

/// The component holding shared config.
pub const SHARED: &str = "shared";

/// Kinds placed with the components that use them rather than by their own label. A
/// cluster-scoped kind goes into the namespace of its users when they share one.
const PLACED_BY_USE: &[&str] = &[
    "ConfigMap",
    "Secret",
    "PersistentVolumeClaim",
    "ServiceAccount",
    "ClusterRole",
];

/// The resource an endpoint belongs to.
const fn owner(endpoint: &Endpoint) -> Option<&ResourceKey> {
    match endpoint {
        Endpoint::Resource(key)
        | Endpoint::Pod(key)
        | Endpoint::Container(key, _)
        | Endpoint::Volume(key, _)
        | Endpoint::Mount(key, _, _) => Some(key),
        Endpoint::Namespace(_) | Endpoint::Outside(_) => None,
    }
}

const COMPONENT: &str = "app.kubernetes.io/component";

/// Where a resource placed by use goes: a namespace and a component in it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placement {
    namespace: Option<String>,
    component: String,
}

/// Where each resource used by others goes: with the one component that uses it, or in
/// [`SHARED`] when several in its namespace do. A cluster-scoped resource goes into the
/// namespace its users are in when grouping by component, or stays cluster-scoped when they
/// are in several.
fn placements(model: &Model, grouping: Grouping) -> BTreeMap<ResourceKey, Placement> {
    let mut users: BTreeMap<&ResourceKey, BTreeSet<(Option<&str>, &str)>> = BTreeMap::new();
    for relation in &model.relations {
        let Endpoint::Resource(used) = &relation.from else {
            continue;
        };
        if !PLACED_BY_USE.contains(&used.kind.as_str()) {
            continue;
        }
        let Some(consumer) = owner(&relation.to).and_then(|key| model.resource(key)) else {
            continue;
        };
        if let Some(component) = consumer.labels.get(COMPONENT) {
            users
                .entry(used)
                .or_default()
                .insert((consumer.key.namespace.as_deref(), component));
        }
    }
    users
        .into_iter()
        .filter_map(|(key, uses)| {
            let namespaces: BTreeSet<Option<&str>> = uses.iter().map(|(ns, _)| *ns).collect();
            let namespace = match (key.namespace.as_deref(), namespaces.len()) {
                (Some(own), _) => Some(own),
                (None, 1) if grouping == Grouping::Component => *namespaces.first()?,
                (None, _) => None,
            }?;
            let components: BTreeSet<&str> = uses
                .iter()
                .filter(|(ns, _)| *ns == Some(namespace))
                .map(|(_, c)| *c)
                .collect();
            let component = match components.len() {
                0 => return None,
                1 => (*components.first()?).to_owned(),
                _ => SHARED.to_owned(),
            };
            Some((
                key.clone(),
                Placement {
                    namespace: Some(namespace.to_owned()),
                    component,
                },
            ))
        })
        .collect()
}

/// A top-level group, and optionally a component container inside it.
type Slot = (usize, Option<usize>);

#[derive(Clone, Copy)]
struct Palette {
    fill: &'static str,
    stroke: &'static str,
    shape: NodeShape,
}

fn palette(kind: &str) -> Palette {
    let p = |fill, stroke, shape| Palette {
        fill,
        stroke,
        shape,
    };
    match kind {
        "ConfigMap" => p("#fff8e1", "#c99a06", NodeShape::Document),
        "Secret" => p("#fdecea", "#c0392b", NodeShape::Document),
        "Service" | "Endpoints" | "EndpointSlice" => p("#e3f2fd", "#1e6bb8", NodeShape::Hexagon),
        "Ingress" | "IngressClass" | "Gateway" | "GatewayClass" | "HTTPRoute" | "GRPCRoute"
        | "TLSRoute" | "TCPRoute" | "UDPRoute" => p("#e0f7fa", "#00838f", NodeShape::Parallelogram),
        "ServiceAccount" => p("#f3e5f5", "#7b1fa2", NodeShape::Person),
        "Role" | "ClusterRole" => p("#ede7f6", "#5e35b1", NodeShape::Rectangle),
        "RoleBinding" | "ClusterRoleBinding" => p("#f3e5f5", "#8e24aa", NodeShape::Rounded),
        "PersistentVolumeClaim" | "PersistentVolume" | "StorageClass" => {
            p("#efebe9", "#6d4c41", NodeShape::Cylinder)
        }
        "CustomResourceDefinition" => p("#eceff1", "#455a64", NodeShape::Package),
        "NetworkPolicy"
        | "PodDisruptionBudget"
        | "HorizontalPodAutoscaler"
        | "VerticalPodAutoscaler"
        | "LimitRange"
        | "ResourceQuota"
        | "PriorityClass" => p("#e8f5e9", "#2e7d32", NodeShape::Rectangle),
        _ => p("#f5f5f5", "#616161", NodeShape::Rectangle),
    }
}

/// The isometric kind key of a resource, where one exists: Kubernetes' own kinds (and the
/// well-known custom ones) by kind, Argo's by kind in its API groups, and the custom resource
/// brick for anything else from an API group Kubernetes does not serve itself.
fn icon(kind: &str, api_version: &str) -> Option<&'static str> {
    if let Some(key) = kubernetes_icon(kind) {
        return Some(key);
    }
    let group = api_version.split_once('/').map_or("", |(group, _)| group);
    if (group == "argoproj.io" || group.ends_with(".argoproj.io"))
        && let Some(key) = argo_icon(kind)
    {
        return Some(key);
    }
    is_custom_group(group).then_some("k8s/custom")
}

/// API groups Kubernetes serves itself: the core group, a few short names, and `*.k8s.io`.
fn is_custom_group(group: &str) -> bool {
    !(group.is_empty()
        || matches!(group, "apps" | "batch" | "policy" | "autoscaling")
        || group.ends_with(".k8s.io"))
}

fn argo_icon(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "Application" => "argo/application",
        "ApplicationSet" => "argo/applicationset",
        "AppProject" => "argo/appproject",
        "Rollout" => "argo/rollout",
        "AnalysisTemplate" | "ClusterAnalysisTemplate" | "AnalysisRun" => "argo/analysis",
        "Experiment" => "argo/experiment",
        "Workflow"
        | "WorkflowTemplate"
        | "ClusterWorkflowTemplate"
        | "WorkflowEventBinding"
        | "WorkflowTaskSet"
        | "WorkflowTaskResult"
        | "WorkflowArtifactGCTask" => "argo/workflow",
        "CronWorkflow" => "argo/cronworkflow",
        "EventSource" => "argo/eventsource",
        "Sensor" => "argo/sensor",
        "EventBus" => "argo/eventbus",
        "ImageUpdater" => "argo/imageupdater",
        _ => return None,
    })
}

fn kubernetes_icon(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "Deployment" => "k8s/deployment",
        "ReplicaSet" => "k8s/replicaset",
        "StatefulSet" => "k8s/statefulset",
        "DaemonSet" => "k8s/daemonset",
        "Job" => "k8s/job",
        "CronJob" => "k8s/cronjob",
        "Pod" => "k8s/pod",
        "Service" => "k8s/svc",
        "PersistentVolume" => "k8s/pv",
        "PersistentVolumeClaim" => "k8s/pvc",
        "ConfigMap" => "k8s/configmap",
        "Secret" => "k8s/secret",
        "ServiceAccount" => "k8s/serviceaccount",
        "Role" => "k8s/role",
        "ClusterRole" => "k8s/clusterrole",
        "RoleBinding" => "k8s/rolebinding",
        "ClusterRoleBinding" => "k8s/clusterrolebinding",
        "NetworkPolicy" => "k8s/networkpolicy",
        "HorizontalPodAutoscaler" | "ScaledObject" => "k8s/hpa",
        "VerticalPodAutoscaler" => "k8s/vpa",
        "PodDisruptionBudget" => "k8s/pdb",
        "CustomResourceDefinition" => "k8s/crd",
        "Endpoints" | "EndpointSlice" => "k8s/endpoints",
        "StorageClass" => "k8s/storageclass",
        "LimitRange" => "k8s/limitrange",
        "ResourceQuota" => "k8s/resourcequota",
        "PriorityClass" => "k8s/priorityclass",
        "ServiceMonitor" | "PodMonitor" => "k8s/servicemonitor",
        "PrometheusRule" => "k8s/prometheusrule",
        "ValidatingWebhookConfiguration" => "k8s/validatingwebhook",
        "MutatingWebhookConfiguration" => "k8s/mutatingwebhook",
        "APIService" => "k8s/apiservice",
        "Certificate" => "k8s/certificate",
        "Ingress" | "IngressClass" | "Gateway" | "GatewayClass" | "ListenerSet" | "HTTPRoute"
        | "GRPCRoute" | "TLSRoute" | "TCPRoute" | "UDPRoute" => "k8s/ingress",
        _ => return None,
    })
}

fn style(palette: Palette) -> VisualStyle {
    VisualStyle {
        fill: Some(palette.fill.to_owned()),
        stroke: Some(palette.stroke.to_owned()),
        ..VisualStyle::default()
    }
}

const fn node(id: String, label: String, shape: NodeShape, style: VisualStyle) -> NodeSpec {
    NodeSpec {
        id,
        label,
        shape,
        width: None,
        height: None,
        near: None,
        pinned: None,
        ports: Vec::new(),
        detail_lines: Vec::new(),
        style,
    }
}

const fn container(id: String, label: String, style: VisualStyle) -> ContainerSpec {
    ContainerSpec {
        id,
        label,
        direction: None,
        grid: None,
        near: None,
        pinned: None,
        style,
        nodes: Vec::new(),
        containers: Vec::new(),
    }
}

fn hook_note(resource: &Resource) -> String {
    let hooks = resource.hooks();
    if hooks.is_empty() {
        String::new()
    } else {
        format!("\nhook: {}", hooks.join(", "))
    }
}

struct Builder<'a> {
    model: &'a Model,
    options: &'a GraphOptions,
    ids: BTreeMap<Endpoint, String>,
    used: BTreeSet<String>,
    /// Top-level containers in order: namespaces, then cluster scope.
    groups: Vec<ContainerSpec>,
    /// Where resources placed by use go.
    placements: BTreeMap<ResourceKey, Placement>,
}

impl Builder<'_> {
    /// A fresh ID under `parent` for `local`.
    fn fresh(&mut self, parent: &str, local: &str) -> String {
        let base = format!("{parent}.{}", segment(local));
        let mut id = base.clone();
        let mut n = 2_usize;
        while self.used.contains(&id) {
            id = format!("{base}-{n}");
            n = n.saturating_add(1);
        }
        self.used.insert(id.clone());
        id
    }

    /// Index of the top-level group for `namespace` (`None` = cluster scope), creating it.
    fn group(&mut self, namespace: Option<&str>) -> usize {
        let id =
            namespace.map_or_else(|| CLUSTER_ID.to_owned(), |ns| format!("ns-{}", segment(ns)));
        if let Some(index) = self.groups.iter().position(|g| g.id == id) {
            return index;
        }
        let label = namespace.map_or_else(
            || "cluster-scoped".to_owned(),
            |ns| format!("namespace {ns}"),
        );
        let icon = if namespace.is_some() {
            "k8s/namespace"
        } else {
            "k8s/cluster"
        };
        self.used.insert(id.clone());
        if let Some(ns) = namespace {
            self.ids
                .insert(Endpoint::Namespace(ns.to_owned()), id.clone());
        }
        let mut spec = container(
            id,
            label,
            VisualStyle {
                icon: Some(icon.to_owned()),
                ..VisualStyle::default()
            },
        );
        // Components pack into a roughly square grid, the most connected (`shared`) in the
        // middle, rather than strung out along the flow.
        if namespace.is_some() && self.options.grouping == Grouping::Component {
            spec.grid = Some(GridSpec {
                columns: None,
                rows: None,
                gap: 48.0,
                flow: false,
            });
        }
        self.groups.push(spec);
        self.groups.len().saturating_sub(1)
    }

    /// Where a resource of `namespace` with `component` goes: a top-level group, and a
    /// component container inside it.
    fn parent(&mut self, namespace: Option<&str>, component: Option<&str>) -> Slot {
        let index = self.group(namespace);
        let component = match (self.options.grouping, namespace, component) {
            (Grouping::Component, Some(_), Some(c)) => c.to_owned(),
            _ => return (index, None),
        };
        let Some(group) = self.groups.get_mut(index) else {
            return (index, None);
        };
        let id = format!("{}.{}", group.id, segment(&component));
        if let Some(position) = group.containers.iter().position(|c| c.id == id) {
            return (index, Some(position));
        }
        group
            .containers
            .push(container(id.clone(), component, VisualStyle::default()));
        let position = group.containers.len().saturating_sub(1);
        self.used.insert(id);
        (index, Some(position))
    }

    fn at(&mut self, (group, component): Slot) -> Option<&mut ContainerSpec> {
        let group = self.groups.get_mut(group)?;
        match component {
            None => Some(group),
            Some(index) => group.containers.get_mut(index),
        }
    }

    fn add_resource(&mut self, resource: &Resource) {
        let key = &resource.key;
        let (namespace, component) = self.placements.get(key).map_or_else(
            || {
                (
                    key.namespace.clone(),
                    resource.labels.get(COMPONENT).cloned(),
                )
            },
            |p| (p.namespace.clone(), Some(p.component.clone())),
        );
        let slot = self.parent(namespace.as_deref(), component.as_deref());
        let parent_id = self.at(slot).map_or_default(|p| p.id.clone());
        let id = self.fresh(&parent_id, &format!("{}-{}", key.kind, key.name));
        self.ids.insert(Endpoint::Resource(key.clone()), id.clone());
        let palette = palette(&key.kind);
        let mut style = style(palette);
        style.icon = icon(&key.kind, &resource.api_version).map(str::to_owned);
        if !resource.hooks().is_empty() {
            style.stroke_dash = Some(4.0);
        }
        let note = hook_note(resource);
        if let Some(pod) = self.model.pods.get(key) {
            let workload = self.workload(&id, resource, pod, style, &note);
            if let Some(parent) = self.at(slot) {
                parent.containers.push(workload);
            }
        } else {
            let label = format!("{}\n{}{note}", key.kind, key.name);
            if let Some(parent) = self.at(slot) {
                parent.nodes.push(node(id, label, palette.shape, style));
            }
        }
    }

    fn workload(
        &mut self,
        id: &str,
        resource: &Resource,
        pod: &Pod,
        mut style: VisualStyle,
        note: &str,
    ) -> ContainerSpec {
        let key = &resource.key;
        let replicas = pod
            .replicas
            .filter(|r| *r != 1)
            .map_or_default(|r| format!(" ×{r}"));
        style.fill = Some("#eef4fb".to_owned());
        style.stroke = Some("#326ce5".to_owned());
        let label = format!("{} {}{replicas}{note}", key.kind, key.name);
        let mut spec = container(id.to_owned(), label, style);
        // A bare pod is its own pod; anything else holds the pod it runs.
        let pod_id = if key.kind == "Pod" {
            id.to_owned()
        } else {
            self.fresh(id, "pod")
        };
        self.ids.insert(Endpoint::Pod(key.clone()), pod_id.clone());
        let mut pod_spec = container(
            pod_id.clone(),
            "pod".to_owned(),
            VisualStyle {
                fill: Some("#dbe6fb".to_owned()),
                stroke: Some("#326ce5".to_owned()),
                icon: Some("k8s/pod".to_owned()),
                ..VisualStyle::default()
            },
        );
        let id = pod_id.as_str();
        // Volumes belong to the pod spec; each container lists its volume mounts.
        for c in &pod.containers {
            let child = self.fresh(id, &format!("c-{}", c.name));
            self.ids.insert(
                Endpoint::Container(key.clone(), c.name.clone()),
                child.clone(),
            );
            let prefix = if c.init { "init " } else { "" };
            let label = format!("{prefix}{}\n{}", c.name, short_image(&c.image));
            let fill = if c.init { "#f1f5f9" } else { "#ffffff" };
            let style = VisualStyle {
                fill: Some(fill.to_owned()),
                stroke: Some("#326ce5".to_owned()),
                stroke_dash: c.init.then_some(4.0),
                ..VisualStyle::default()
            };
            if c.mounts.is_empty() {
                pod_spec
                    .nodes
                    .push(node(child, label, NodeShape::Rectangle, style));
                continue;
            }
            // In 3D views a container is a thin plate its mounts stand on.
            let style = VisualStyle {
                elevation: Some(6.0),
                ..style
            };
            let mut group = container(child.clone(), label, style);
            for (index, mount) in c.mounts.iter().enumerate() {
                let mount_id = self.fresh(&child, &format!("m-{}", mount.volume));
                self.ids.insert(
                    Endpoint::Mount(key.clone(), c.name.clone(), index),
                    mount_id.clone(),
                );
                // In 3D views a mount is a low tile on its container.
                let style = VisualStyle {
                    fill: Some("#fafafa".to_owned()),
                    stroke: Some("#8d6e63".to_owned()),
                    elevation: Some(14.0),
                    icon: Some("k8s/volumemount".to_owned()),
                    ..VisualStyle::default()
                };
                group
                    .nodes
                    .push(node(mount_id, mount.label(), NodeShape::Rectangle, style));
            }
            pod_spec.containers.push(group);
        }
        for v in &pod.volumes {
            let child = self.fresh(id, &format!("v-{}", v.name));
            self.ids
                .insert(Endpoint::Volume(key.clone(), v.name.clone()), child.clone());
            let (fill, stroke, icon) = match v.source.as_str() {
                "configMap" => ("#fff8e1", "#c99a06", "configmap"),
                "secret" => ("#fdecea", "#c0392b", "secret"),
                "projected" => ("#f3e5f5", "#8e24aa", "projected"),
                "persistentVolumeClaim" | "volumeClaimTemplate" | "ephemeral" => {
                    ("#efebe9", "#6d4c41", "claim")
                }
                "emptyDir" => ("#f5f5f5", "#8d6e63", "emptydir"),
                _ => ("#f5f5f5", "#8d6e63", "other"),
            };
            let style = VisualStyle {
                fill: Some(fill.to_owned()),
                stroke: Some(stroke.to_owned()),
                icon: Some(format!("k8s/volume-{icon}")),
                ..VisualStyle::default()
            };
            let label = format!("{}\n{}", v.name, v.source);
            pod_spec
                .nodes
                .push(node(child, label, NodeShape::Cylinder, style));
        }
        if key.kind == "Pod" {
            spec.nodes = pod_spec.nodes;
            spec.containers = pod_spec.containers;
        } else {
            spec.containers.push(pod_spec);
        }
        spec
    }

    /// The node of something outside the release, creating it.
    fn outside(&mut self, outside: &Outside) -> String {
        let endpoint = Endpoint::Outside(outside.clone());
        if let Some(id) = self.ids.get(&endpoint) {
            return id.clone();
        }
        if !self.groups.iter().any(|g| g.id == OUTSIDE_ID) {
            self.used.insert(OUTSIDE_ID.to_owned());
            self.groups.push(container(
                OUTSIDE_ID.to_owned(),
                "outside the release".to_owned(),
                VisualStyle::default(),
            ));
        }
        let id = self.fresh(OUTSIDE_ID, &format!("{}-{}", outside.kind, outside.name));
        self.ids.insert(endpoint, id.clone());
        let (shape, icon) = match outside.kind.as_str() {
            "User" => (NodeShape::Person, "k8s/user"),
            "Group" => (NodeShape::Person, "k8s/group"),
            "Anywhere" => (NodeShape::Cloud, "k8s/anywhere"),
            _ => (NodeShape::Cloud, "k8s/outside"),
        };
        let style = VisualStyle {
            icon: Some(icon.to_owned()),
            fill: Some("#ffffff".to_owned()),
            stroke: Some("#757575".to_owned()),
            stroke_dash: Some(5.0),
            font_color: Some("#616161".to_owned()),
            ..VisualStyle::default()
        };
        let label = format!("{}\n{}", outside.kind, outside.name);
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == OUTSIDE_ID) {
            group.nodes.push(node(id.clone(), label, shape, style));
        }
        id
    }

    fn add_missing(&mut self, key: &ResourceKey, optional: bool) {
        let (namespace, component) = self.placements.get(key).map_or_else(
            || (key.namespace.clone(), None),
            |p| (p.namespace.clone(), Some(p.component.clone())),
        );
        let slot = self.parent(namespace.as_deref(), component.as_deref());
        let parent_id = self.at(slot).map_or_default(|p| p.id.clone());
        let id = self.fresh(&parent_id, &format!("{}-{}", key.kind, key.name));
        self.ids.insert(Endpoint::Resource(key.clone()), id.clone());
        let palette = palette(&key.kind);
        let mut style = style(palette);
        style.fill = Some("#ffffff".to_owned());
        style.stroke_dash = Some(5.0);
        style.font_color = Some("#757575".to_owned());
        // In 3D views a missing object is a ghost of its icon: fainter when it is optional.
        // What the reference names is all that is known of a missing object: no API version.
        style.icon = icon(&key.kind, "").map(str::to_owned);
        style.opacity = Some(if optional { 0.3 } else { 0.5 });
        let why = if optional {
            "optional, not in chart"
        } else {
            "not in chart"
        };
        let label = format!("{}\n{}\n({why})", key.kind, key.name);
        if let Some(parent) = self.at(slot) {
            parent.nodes.push(node(id, label, palette.shape, style));
        }
    }
}

fn edge_style(relation: &Relation) -> EdgeVisualStyle {
    let stroke = match &relation.kind {
        RelationKind::Mount { .. }
        | RelationKind::Backs { .. }
        | RelationKind::Env { .. }
        | RelationKind::EnvFrom => "#b28704",
        RelationKind::Routes { .. }
        | RelationKind::Backend
        | RelationKind::Governs
        | RelationKind::Serves => "#1e6bb8",
        RelationKind::RunsAs
        | RelationKind::Grants
        | RelationKind::Subject
        | RelationKind::Binds { .. }
        | RelationKind::Aggregates => "#7b1fa2",
        RelationKind::Selects
        | RelationKind::Scales
        | RelationKind::Scrapes
        | RelationKind::Allows { .. } => "#2e7d32",
        RelationKind::PullSecret | RelationKind::Tls => "#c0392b",
        RelationKind::Uses | RelationKind::Defines => "#616161",
    };
    let dashed = relation.optional
        || matches!(
            relation.kind,
            RelationKind::Env { .. } | RelationKind::EnvFrom | RelationKind::Defines
        );
    EdgeVisualStyle {
        stroke: Some(stroke.to_owned()),
        stroke_dash: dashed.then_some(4.0),
        ..EdgeVisualStyle::default()
    }
}

/// Draw `model` as a graph.
#[must_use]
pub fn to_document(model: &Model, options: &GraphOptions) -> Graph {
    let mut builder = Builder {
        model,
        options,
        ids: BTreeMap::new(),
        used: BTreeSet::new(),
        groups: Vec::new(),
        placements: placements(model, options.grouping),
    };
    // Bindings drawn as edges are not nodes as well.
    let bindings: BTreeSet<&ResourceKey> = model
        .relations
        .iter()
        .filter_map(|r| {
            if let RelationKind::Binds { binding } = &r.kind {
                Some(binding)
            } else {
                None
            }
        })
        .collect();
    for resource in &model.resources {
        if bindings.contains(&resource.key) {
            continue;
        }
        builder.add_resource(resource);
    }
    for (key, missing) in &model.missing {
        builder.add_missing(key, missing.optional);
    }
    let mut edges = BTreeMap::new();
    let mut specs = Vec::new();
    for relation in &model.relations {
        for end in [&relation.from, &relation.to] {
            if let Endpoint::Outside(outside) = end {
                builder.outside(outside);
            }
        }
        let (Some(from), Some(to)) = (
            builder.ids.get(&relation.from),
            builder.ids.get(&relation.to),
        ) else {
            continue;
        };
        let id = format!("e{}", specs.len());
        specs.push(EdgeSpec {
            id: id.clone(),
            source: EndpointRef::node(from.clone()),
            target: EndpointRef::node(to.clone()),
            // Volume and mount nodes say what they are, so their edges need no label.
            label: Some(relation.kind.label()).filter(|l| {
                !l.is_empty()
                    && !matches!(
                        relation.kind,
                        RelationKind::Backs { .. } | RelationKind::Mount { .. }
                    )
            }),
            directed: true,
            bidirectional: false,
            style: edge_style(relation),
        });
        edges.insert(id, relation.clone());
    }
    // Namespaces first, then cluster scope, then what is outside the release.
    builder
        .groups
        .sort_by_key(|g| (g.id == OUTSIDE_ID, g.id == CLUSTER_ID));
    Graph {
        doc: GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: Vec::new(),
            containers: builder.groups,
            edges: specs,
        },
        ids: builder.ids,
        edges,
    }
}

#[cfg(test)]
mod tests {
    use super::icon;

    #[test]
    fn argo_kinds_get_argo_icons_and_other_custom_resources_a_brick() {
        assert_eq!(
            icon("Rollout", "argoproj.io/v1alpha1"),
            Some("argo/rollout")
        );
        assert_eq!(icon("Sensor", "argoproj.io/v1alpha1"), Some("argo/sensor"));
        assert_eq!(
            icon("ImageUpdater", "argocd-image-updater.argoproj.io/v1alpha1"),
            Some("argo/imageupdater")
        );
        assert_eq!(icon("Widget", "example.com/v1"), Some("k8s/custom"));
        assert_eq!(icon("Widget", "argoproj.io/v1alpha1"), Some("k8s/custom"));
        assert_eq!(icon("Deployment", "apps/v1"), Some("k8s/deployment"));
        assert_eq!(icon("Widget", "apps/v1"), None);
    }
}
