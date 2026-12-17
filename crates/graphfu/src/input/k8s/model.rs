//! What the resources of a release are to each other: the pods workloads run, what those pods
//! mount and read, and which objects select, bind, route to or scale which.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::input::k8s::manifest::{Resource, ResourceKey, str_at, string_map};

/// A pod a workload runs (its pod template), or a bare `Pod`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Pod {
    /// Labels of the pods (what selectors match).
    pub labels: BTreeMap<String, String>,
    /// `spec.replicas` (or `parallelism` for jobs), when set.
    pub replicas: Option<u64>,
    /// Init containers first, then app containers, in declaration order.
    pub containers: Vec<Container>,
    /// Every volume of the pod spec (and a stateful set's claim templates), in order.
    /// Volumes backed by objects (config maps, secrets, claims) are also related to them.
    pub volumes: Vec<Volume>,
    /// `serviceAccountName`, or `default`.
    pub service_account: String,
}

/// One container of a pod.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Container {
    /// Container name.
    pub name: String,
    /// Image reference.
    pub image: String,
    /// An init container (runs to completion before the app containers start).
    pub init: bool,
    /// Declared ports: name (if any) and number.
    pub ports: Vec<(Option<String>, u64)>,
    /// Volume mounts, in order.
    pub mounts: Vec<Mount>,
}

/// A volume mounted into a container.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Mount {
    /// The pod volume mounted.
    pub volume: String,
    /// Where, in the container.
    pub path: String,
    /// The part of the volume mounted, if not all of it.
    pub sub_path: Option<String>,
    /// Mounted read-only.
    pub read_only: bool,
}

impl Mount {
    /// The mount path, with the sub path and read-only flag when set.
    #[must_use]
    pub fn label(&self) -> String {
        let mut label = self.path.clone();
        if let Some(sub) = &self.sub_path {
            label = format!("{label} ({sub})");
        }
        if self.read_only {
            label.push_str(" ro");
        }
        label
    }
}

/// A volume of a pod.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Volume {
    /// Volume name.
    pub name: String,
    /// Source type, e.g. `configMap`, `secret`, `projected`, `emptyDir`,
    /// `volumeClaimTemplate`.
    pub source: String,
}

/// One end of a relation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Endpoint {
    /// A resource (or a referenced resource the manifests do not contain).
    Resource(ResourceKey),
    /// The pod a workload runs (its pod template), or a bare pod itself.
    Pod(ResourceKey),
    /// A container of a workload's pod.
    Container(ResourceKey, String),
    /// A volume of a workload's pod.
    Volume(ResourceKey, String),
    /// A volume mount of a container: workload, container name, and position among the
    /// container's mounts.
    Mount(ResourceKey, String, usize),
    /// Every pod of a namespace (an empty pod selector).
    Namespace(String),
    /// Something outside the release that resources refer to: a user or group a binding
    /// grants a role to, or a network peer a policy allows (other namespaces, address blocks,
    /// anywhere).
    Outside(Outside),
}

/// Something outside the release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Outside {
    /// What it is: `User`, `Group`, `Namespaces`, `Pods`, `IPBlock` or `Anywhere`.
    pub kind: String,
    /// Which one, e.g. a user name, a label selector or a CIDR.
    pub name: String,
}

impl Outside {
    /// `kind` `name`.
    #[must_use]
    pub fn new(kind: &str, name: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            name: name.to_owned(),
        }
    }
}

/// Which way a network policy rule lets traffic through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Direction {
    /// Traffic into the selected pods.
    Ingress,
    /// Traffic out of the selected pods.
    Egress,
}

/// How one end relates to the other.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum RelationKind {
    /// A config map, secret or claim backs a pod volume.
    Backs {
        /// The volume source field, e.g. `configMap` or `projected`.
        source: String,
    },
    /// A pod volume is mounted by a container's volume mount at `path`.
    Mount {
        /// Mount path in the container.
        path: String,
    },
    /// Environment variables read from keys of a config map or secret.
    Env {
        /// The variables, in declaration order.
        vars: Vec<String>,
    },
    /// All keys of a config map or secret as environment variables (`envFrom`).
    EnvFrom,
    /// Pods run as a service account.
    RunsAs,
    /// Pods pull images with a secret.
    PullSecret,
    /// A service sends traffic to a container (or a whole pod).
    Routes {
        /// Port mappings, e.g. `http 80→8080`.
        ports: Vec<String>,
    },
    /// An ingress or route sends traffic to a service.
    Backend,
    /// A statefulset's governing service.
    Governs,
    /// A binding grants a role (a binding without subjects).
    Grants,
    /// A binding's subject (a binding without a role).
    Subject,
    /// A role is granted to a subject by `binding`: a binding with a role and subjects is
    /// not a thing of its own but one edge per subject, drawn role → subject.
    Binds {
        /// The `RoleBinding` or `ClusterRoleBinding`.
        binding: ResourceKey,
    },
    /// A policy or budget applies to the pods of a workload.
    Selects,
    /// A network policy lets traffic from a peer through to the pods it selects (ingress,
    /// drawn peer → policy) or from those pods to a peer (egress, drawn policy → peer).
    Allows {
        /// Ingress or egress.
        direction: Direction,
        /// Allowed ports (numbers or names); empty means all.
        ports: Vec<String>,
    },
    /// An autoscaler scales a workload.
    Scales,
    /// A TLS certificate secret.
    Tls,
    /// An ingress class, gateway or issuer a resource belongs to.
    Uses,
    /// A custom resource definition defines a custom resource.
    Defines,
    /// A role aggregates another (`aggregationRule`).
    Aggregates,
    /// A monitor scrapes a service or pods.
    Scrapes,
    /// An admission webhook or API service is served by a service.
    Serves,
}

impl RelationKind {
    /// Short edge label.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Backs { source } => source.clone(),
            Self::Mount { path } => path.clone(),
            Self::Env { vars } => match vars.as_slice() {
                [one] => format!("env {one}"),
                many => format!("env ×{}", many.len()),
            },
            Self::EnvFrom => "envFrom".to_owned(),
            Self::RunsAs => "runs as".to_owned(),
            Self::PullSecret => "pulls with".to_owned(),
            Self::Routes { ports } => ports.join(", "),
            Self::Backend => "backend".to_owned(),
            Self::Governs => "governs".to_owned(),
            Self::Grants => "grants".to_owned(),
            Self::Subject => "subject".to_owned(),
            // Just the name: the edge runs from the role, which says what it grants.
            Self::Binds { binding } => binding.name.clone(),
            Self::Selects => "selects".to_owned(),
            Self::Allows { direction, ports } => {
                let way = match direction {
                    Direction::Ingress => "ingress",
                    Direction::Egress => "egress",
                };
                if ports.is_empty() {
                    format!("{way} all ports")
                } else {
                    format!("{way} {}", ports.join(", "))
                }
            }
            Self::Scales => "scales".to_owned(),
            Self::Tls => "tls".to_owned(),
            Self::Uses => "uses".to_owned(),
            Self::Defines => "defines".to_owned(),
            Self::Aggregates => "aggregates".to_owned(),
            Self::Scrapes => "scrapes".to_owned(),
            Self::Serves => "serves".to_owned(),
        }
    }
}

/// A directed relation between two endpoints.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Relation {
    /// Where the edge starts: what is provided, or who acts.
    pub from: Endpoint,
    /// Where the edge ends.
    pub to: Endpoint,
    /// What it means.
    pub kind: RelationKind,
    /// The reference tolerates a missing target (`optional: true`).
    pub optional: bool,
}

/// A resource that is referenced but not part of the manifests.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Missing {
    /// Every reference to it is `optional: true`.
    pub optional: bool,
}

/// The resources of a release and what they are to each other.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Model {
    /// Every resource, in manifest order.
    pub resources: Vec<Resource>,
    /// Pods of workloads and bare pods, by resource.
    pub pods: BTreeMap<ResourceKey, Pod>,
    /// Every relation, deduplicated, in a stable order.
    pub relations: Vec<Relation>,
    /// Resources referenced but not in the manifests (created at runtime, by an operator, or
    /// expected to exist), by key.
    pub missing: BTreeMap<ResourceKey, Missing>,
}

/// Kinds whose absence from the manifests is worth showing: something mounts or reads them.
const SHOWN_WHEN_MISSING: &[&str] = &[
    "ConfigMap",
    "Secret",
    "PersistentVolumeClaim",
    "ServiceAccount",
    "Service",
    "Role",
    "ClusterRole",
];

impl Model {
    /// Work out the pods and relations of `resources`.
    #[must_use]
    pub fn new(resources: Vec<Resource>) -> Self {
        let mut builder = Builder {
            known: resources.iter().map(|r| r.key.clone()).collect(),
            pods: BTreeMap::new(),
            relations: BTreeMap::new(),
        };
        for resource in &resources {
            if let Some(spec) = pod_spec(resource) {
                builder.pod(resource, spec);
            }
        }
        for resource in &resources {
            builder.references(resource, &resources);
        }
        let Builder {
            known,
            pods,
            relations,
        } = builder;
        let mut missing: BTreeMap<ResourceKey, Missing> = BTreeMap::new();
        let mut kept = Vec::new();
        for relation in relations.into_values() {
            let target = match (&relation.from, &relation.to) {
                (Endpoint::Resource(key), _) | (_, Endpoint::Resource(key))
                    if !known.contains(key) =>
                {
                    key
                }
                _ => {
                    kept.push(relation);
                    continue;
                }
            };
            let default_sa = target.kind == "ServiceAccount" && target.name == "default";
            if default_sa || !SHOWN_WHEN_MISSING.contains(&target.kind.as_str()) {
                continue;
            }
            missing
                .entry(target.clone())
                .and_modify(|m| m.optional &= relation.optional)
                .or_insert(Missing {
                    optional: relation.optional,
                });
            kept.push(relation);
        }
        Self {
            resources,
            pods,
            relations: kept,
            missing,
        }
    }

    /// The resource with `key`, if the manifests contain it.
    #[must_use]
    pub fn resource(&self, key: &ResourceKey) -> Option<&Resource> {
        self.resources.iter().find(|r| &r.key == key)
    }
}

struct Builder {
    known: BTreeSet<ResourceKey>,
    pods: BTreeMap<ResourceKey, Pod>,
    /// Keyed by (from, to, discriminant) so repeated references merge.
    relations: BTreeMap<(Endpoint, Endpoint, String), Relation>,
}

/// The pod spec of a workload: `spec.template.spec` (deployments, stateful sets, daemon sets,
/// jobs, replica sets, and custom workloads such as Argo Rollouts), a cron job's job template,
/// or a bare pod's `spec`.
fn pod_spec(resource: &Resource) -> Option<&Value> {
    let spec = match resource.kind() {
        "Pod" => resource.get("/spec"),
        "CronJob" => resource.get("/spec/jobTemplate/spec/template/spec"),
        _ => resource.get("/spec/template/spec"),
    }?;
    spec.get("containers")?.as_array()?;
    Some(spec)
}

fn pod_labels(resource: &Resource) -> BTreeMap<String, String> {
    match resource.kind() {
        "Pod" => resource.labels.clone(),
        "CronJob" => string_map(resource.get("/spec/jobTemplate/spec/template/metadata/labels")),
        _ => string_map(resource.get("/spec/template/metadata/labels")),
    }
}

fn array<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The items of the array at JSON `pointer` in `value` (none if absent).
fn list<'a>(value: &'a Value, pointer: &str) -> impl Iterator<Item = &'a Value> {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn optional(value: &Value) -> bool {
    value.get("optional").and_then(Value::as_bool) == Some(true)
}

/// An object a volume source names, and whether it is optional.
fn volume_objects(volume: &Value, ns: &str) -> Vec<(ResourceKey, bool)> {
    let mut out = Vec::new();
    let mut add = |kind: &str, source: &Value, field: &str| {
        if let Some(name) = str_at(source, &format!("/{field}")) {
            out.push((ResourceKey::new(kind, Some(ns), name), optional(source)));
        }
    };
    if let Some(src) = volume.get("configMap") {
        add("ConfigMap", src, "name");
    }
    if let Some(src) = volume.get("secret") {
        add("Secret", src, "secretName");
    }
    if let Some(src) = volume.get("persistentVolumeClaim") {
        add("PersistentVolumeClaim", src, "claimName");
    }
    for source in list(volume, "/projected/sources") {
        if let Some(src) = source.get("configMap") {
            add("ConfigMap", src, "name");
        }
        if let Some(src) = source.get("secret") {
            add("Secret", src, "name");
        }
    }
    out
}

/// The source type of a volume backed by nothing in the manifests.
fn local_source(volume: &Value) -> String {
    volume
        .as_object()
        .and_then(|map| map.keys().find(|k| *k != "name"))
        .cloned()
        .unwrap_or_else(|| "volume".to_owned())
}

fn selector_matches(selector: &Value, labels: &BTreeMap<String, String>) -> bool {
    // A bare map (Service selectors) or a LabelSelector with matchLabels / matchExpressions.
    let is_label_selector =
        selector.get("matchLabels").is_some() || selector.get("matchExpressions").is_some();
    let match_labels = if is_label_selector {
        string_map(selector.get("matchLabels"))
    } else {
        string_map(Some(selector))
    };
    let labels_ok = match_labels
        .iter()
        .all(|(k, v)| labels.get(k).is_some_and(|l| l == v));
    let expressions_ok = array(selector, "matchExpressions").all(|expr| {
        let key = str_at(expr, "/key").unwrap_or_default();
        let values: Vec<&str> = array(expr, "values").filter_map(Value::as_str).collect();
        let actual = labels.get(key).map(String::as_str);
        match str_at(expr, "/operator").unwrap_or_default() {
            "In" => actual.is_some_and(|a| values.contains(&a)),
            "NotIn" => !actual.is_some_and(|a| values.contains(&a)),
            "Exists" => actual.is_some(),
            "DoesNotExist" => actual.is_none(),
            _ => false,
        }
    });
    labels_ok && expressions_ok
}

/// A label selector in a few words, e.g. `kubernetes.io/metadata.name=monitoring`.
fn describe(selector: &Value) -> String {
    let base = selector.get("matchLabels").or(Some(selector));
    let mut parts: Vec<String> = string_map(base)
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    for expr in array(selector, "matchExpressions") {
        let values: Vec<&str> = array(expr, "values").filter_map(Value::as_str).collect();
        parts.push(format!(
            "{} {} {}",
            str_at(expr, "/key").unwrap_or_default(),
            str_at(expr, "/operator").unwrap_or_default(),
            values.join(",")
        ));
    }
    if parts.is_empty() {
        "all".to_owned()
    } else {
        parts.join(", ")
    }
}

fn is_empty_selector(selector: &Value) -> bool {
    selector.as_object().is_none_or(|map| {
        map.values()
            .all(|v| v.as_object().is_some_and(serde_json::Map::is_empty) || v.is_null())
    })
}

impl Builder {
    fn relate(&mut self, from: Endpoint, to: Endpoint, kind: RelationKind, optional: bool) {
        let discriminant = match &kind {
            RelationKind::Env { .. } => "env".to_owned(),
            RelationKind::Routes { .. } => "routes".to_owned(),
            RelationKind::Allows { direction, .. } => format!("allows {direction:?}"),
            RelationKind::Mount { .. }
            | RelationKind::Backs { .. }
            | RelationKind::EnvFrom
            | RelationKind::RunsAs
            | RelationKind::PullSecret
            | RelationKind::Backend
            | RelationKind::Governs
            | RelationKind::Grants
            | RelationKind::Subject
            | RelationKind::Binds { .. }
            | RelationKind::Selects
            | RelationKind::Scales
            | RelationKind::Tls
            | RelationKind::Uses
            | RelationKind::Defines
            | RelationKind::Aggregates
            | RelationKind::Scrapes
            | RelationKind::Serves => format!("{kind:?}"),
        };
        let key = (from.clone(), to.clone(), discriminant);
        match self.relations.get_mut(&key) {
            Some(existing) => {
                existing.optional &= optional;
                match (&mut existing.kind, kind) {
                    (RelationKind::Env { vars }, RelationKind::Env { vars: more }) => {
                        vars.extend(more);
                    }
                    (RelationKind::Routes { ports }, RelationKind::Routes { ports: more })
                    | (
                        RelationKind::Allows { ports, .. },
                        RelationKind::Allows { ports: more, .. },
                    ) => {
                        for port in more {
                            if !ports.contains(&port) {
                                ports.push(port);
                            }
                        }
                    }
                    _ => {}
                }
            }
            None => {
                self.relations.insert(
                    key,
                    Relation {
                        from,
                        to,
                        kind,
                        optional,
                    },
                );
            }
        }
    }

    fn pod(&mut self, resource: &Resource, spec: &Value) {
        let owner = &resource.key;
        let ns = owner.namespace.clone().unwrap_or_default();
        let mut pod = Pod {
            labels: pod_labels(resource),
            replicas: resource
                .get("/spec/replicas")
                .or_else(|| resource.get("/spec/parallelism"))
                .and_then(Value::as_u64),
            service_account: str_at(spec, "/serviceAccountName")
                .or_else(|| str_at(spec, "/serviceAccount"))
                .unwrap_or("default")
                .to_owned(),
            ..Pod::default()
        };
        let pod_end = Endpoint::Pod(owner.clone());

        // Every volume belongs to the pod; objects back the volumes that name them.
        for volume in array(spec, "volumes") {
            let Some(name) = str_at(volume, "/name") else {
                continue;
            };
            let source = local_source(volume);
            let end = Endpoint::Volume(owner.clone(), name.to_owned());
            for (key, opt) in volume_objects(volume, &ns) {
                let kind = RelationKind::Backs {
                    source: source.clone(),
                };
                self.relate(Endpoint::Resource(key), end.clone(), kind, opt);
            }
            pod.volumes.push(Volume {
                name: name.to_owned(),
                source,
            });
        }
        for template in list(&resource.body, "/spec/volumeClaimTemplates") {
            if let Some(name) = str_at(template, "/metadata/name") {
                pod.volumes.push(Volume {
                    name: name.to_owned(),
                    source: "volumeClaimTemplate".to_owned(),
                });
            }
        }

        for (field, init) in [("initContainers", true), ("containers", false)] {
            for container in array(spec, field) {
                let Some(name) = str_at(container, "/name") else {
                    continue;
                };
                let end = Endpoint::Container(owner.clone(), name.to_owned());
                let mut entry = Container {
                    name: name.to_owned(),
                    image: str_at(container, "/image").unwrap_or_default().to_owned(),
                    init,
                    ports: array(container, "ports")
                        .filter_map(|p| {
                            let number = p.get("containerPort")?.as_u64()?;
                            Some((str_at(p, "/name").map(str::to_owned), number))
                        })
                        .collect(),
                    mounts: Vec::new(),
                };
                for mount in array(container, "volumeMounts") {
                    let (Some(volume), Some(path)) =
                        (str_at(mount, "/name"), str_at(mount, "/mountPath"))
                    else {
                        continue;
                    };
                    let mount = Mount {
                        volume: volume.to_owned(),
                        path: path.to_owned(),
                        sub_path: str_at(mount, "/subPath")
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                        read_only: mount.get("readOnly").and_then(Value::as_bool) == Some(true),
                    };
                    let to = Endpoint::Mount(owner.clone(), name.to_owned(), entry.mounts.len());
                    if pod.volumes.iter().any(|v| v.name == volume) {
                        let from = Endpoint::Volume(owner.clone(), volume.to_owned());
                        let kind = RelationKind::Mount {
                            path: mount.label(),
                        };
                        self.relate(from, to, kind, false);
                    }
                    entry.mounts.push(mount);
                }
                pod.containers.push(entry);
                for env in array(container, "env") {
                    let var = str_at(env, "/name").unwrap_or_default().to_owned();
                    for (field, kind) in
                        [("configMapKeyRef", "ConfigMap"), ("secretKeyRef", "Secret")]
                    {
                        let Some(src) = env.pointer(&format!("/valueFrom/{field}")) else {
                            continue;
                        };
                        if let Some(source) = str_at(src, "/name") {
                            let from =
                                Endpoint::Resource(ResourceKey::new(kind, Some(&ns), source));
                            let rel = RelationKind::Env {
                                vars: vec![var.clone()],
                            };
                            self.relate(from, end.clone(), rel, optional(src));
                        }
                    }
                }
                for env in array(container, "envFrom") {
                    for (field, kind) in [("configMapRef", "ConfigMap"), ("secretRef", "Secret")] {
                        let Some(src) = env.get(field) else {
                            continue;
                        };
                        if let Some(source) = str_at(src, "/name") {
                            let from =
                                Endpoint::Resource(ResourceKey::new(kind, Some(&ns), source));
                            self.relate(from, end.clone(), RelationKind::EnvFrom, optional(src));
                        }
                    }
                }
            }
        }

        let sa = ResourceKey::new("ServiceAccount", Some(&ns), &pod.service_account);
        self.relate(
            Endpoint::Resource(sa),
            pod_end.clone(),
            RelationKind::RunsAs,
            false,
        );
        for secret in array(spec, "imagePullSecrets") {
            if let Some(name) = str_at(secret, "/name") {
                let key = ResourceKey::new("Secret", Some(&ns), name);
                self.relate(
                    Endpoint::Resource(key),
                    pod_end.clone(),
                    RelationKind::PullSecret,
                    false,
                );
            }
        }
        self.pods.insert(owner.clone(), pod);
    }

    /// Workloads in `ns` whose pods `selector` matches.
    fn selected(&self, selector: &Value, ns: Option<&str>) -> Vec<ResourceKey> {
        self.pods
            .iter()
            .filter(|(key, _)| key.namespace.as_deref() == ns)
            .filter(|(_, pod)| selector_matches(selector, &pod.labels))
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn select(&mut self, resource: &Resource, selector: Option<&Value>, kind: &RelationKind) {
        let Some(selector) = selector else {
            return;
        };
        let ns = resource.key.namespace.as_deref();
        let from = Endpoint::Resource(resource.key.clone());
        if is_empty_selector(selector) {
            let all = Endpoint::Namespace(ns.unwrap_or_default().to_owned());
            self.relate(from, all, kind.clone(), false);
            return;
        }
        for target in self.selected(selector, ns) {
            self.relate(from.clone(), Endpoint::Pod(target), kind.clone(), false);
        }
    }

    /// The peers of one network policy rule: pods of the release, or things outside it.
    fn peers(&self, policy: &Resource, rule: &Value, field: &str) -> Vec<Endpoint> {
        let ns = policy.key.namespace.as_deref();
        let peers: Vec<&Value> = array(rule, field).collect();
        if peers.is_empty() {
            return vec![Endpoint::Outside(Outside::new(
                "Anywhere",
                "any source or destination",
            ))];
        }
        let mut out = Vec::new();
        for peer in peers {
            if let Some(cidr) = str_at(peer, "/ipBlock/cidr") {
                let except: Vec<&str> = list(peer, "/ipBlock/except")
                    .filter_map(Value::as_str)
                    .collect();
                let name = if except.is_empty() {
                    cidr.to_owned()
                } else {
                    format!("{cidr} except {}", except.join(", "))
                };
                out.push(Endpoint::Outside(Outside::new("IPBlock", &name)));
                continue;
            }
            let pods = peer.get("podSelector");
            match peer.get("namespaceSelector") {
                None => {
                    let selector = pods.cloned().unwrap_or_default();
                    let matched = self.selected(&selector, ns);
                    if matched.is_empty() {
                        let name = format!("{} in {}", describe(&selector), ns.unwrap_or_default());
                        out.push(Endpoint::Outside(Outside::new("Pods", &name)));
                    }
                    out.extend(matched.into_iter().map(Endpoint::Pod));
                }
                Some(namespaces) => {
                    let mut name = if is_empty_selector(namespaces) {
                        "all".to_owned()
                    } else {
                        describe(namespaces)
                    };
                    if let Some(pods) = pods.filter(|p| !is_empty_selector(p)) {
                        name = format!("{name}, pods {}", describe(pods));
                    }
                    out.push(Endpoint::Outside(Outside::new("Namespaces", &name)));
                }
            }
        }
        out
    }

    fn network_policy(&mut self, resource: &Resource) {
        self.select(
            resource,
            resource.get("/spec/podSelector"),
            &RelationKind::Selects,
        );
        let me = Endpoint::Resource(resource.key.clone());
        for (field, peer_field, direction) in [
            ("/spec/ingress", "from", Direction::Ingress),
            ("/spec/egress", "to", Direction::Egress),
        ] {
            for rule in list(&resource.body, field) {
                let ports: Vec<String> = array(rule, "ports")
                    .filter_map(|p| match p.get("port")? {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
                    })
                    .collect();
                for peer in self.peers(resource, rule, peer_field) {
                    let kind = RelationKind::Allows {
                        direction,
                        ports: ports.clone(),
                    };
                    match direction {
                        Direction::Ingress => self.relate(peer, me.clone(), kind, false),
                        Direction::Egress => self.relate(me.clone(), peer, kind, false),
                    }
                }
            }
        }
    }

    /// `kind`/`name` in the namespace of `resource`, or cluster-scoped if `kind` is.
    fn key_near(&self, resource: &Resource, kind: &str, name: &str) -> ResourceKey {
        let namespaced = ResourceKey::new(kind, resource.key.namespace.as_deref(), name);
        let cluster = ResourceKey::new(kind, None, name);
        if !self.known.contains(&namespaced) && self.known.contains(&cluster) {
            cluster
        } else {
            namespaced
        }
    }

    fn service_ref(&mut self, resource: &Resource, name: Option<&str>, kind: RelationKind) {
        if let Some(name) = name {
            let to = Endpoint::Resource(self.key_near(resource, "Service", name));
            self.relate(Endpoint::Resource(resource.key.clone()), to, kind, false);
        }
    }

    fn references(&mut self, resource: &Resource, all: &[Resource]) {
        let me = Endpoint::Resource(resource.key.clone());
        let ns = resource.key.namespace.clone();
        match resource.kind() {
            "Service" => self.service(resource),
            "StatefulSet" => {
                let name = str_at(&resource.body, "/spec/serviceName");
                self.service_ref(resource, name, RelationKind::Governs);
            }
            "RoleBinding" | "ClusterRoleBinding" => self.binding(resource),
            "ClusterRole" => {
                for selector in list(&resource.body, "/aggregationRule/clusterRoleSelectors") {
                    for role in all.iter().filter(|r| r.kind() == "ClusterRole") {
                        if role.key != resource.key && selector_matches(selector, &role.labels) {
                            let to = Endpoint::Resource(role.key.clone());
                            self.relate(me.clone(), to, RelationKind::Aggregates, false);
                        }
                    }
                }
            }
            "NetworkPolicy" => self.network_policy(resource),
            "PodDisruptionBudget" | "PodMonitor" => {
                let kind = if resource.kind() == "PodMonitor" {
                    RelationKind::Scrapes
                } else {
                    RelationKind::Selects
                };
                self.select(resource, resource.get("/spec/selector"), &kind);
            }
            "HorizontalPodAutoscaler" | "VerticalPodAutoscaler" | "ScaledObject" => {
                let target = resource
                    .get("/spec/scaleTargetRef")
                    .or_else(|| resource.get("/spec/targetRef"));
                if let Some(target) = target
                    && let Some(name) = str_at(target, "/name")
                {
                    let kind = str_at(target, "/kind").unwrap_or("Deployment");
                    let key = self.key_near(resource, kind, name);
                    self.relate(me, Endpoint::Resource(key), RelationKind::Scales, false);
                }
            }
            "Ingress" => self.ingress(resource),
            "HTTPRoute" | "GRPCRoute" | "TLSRoute" | "TCPRoute" | "UDPRoute" => {
                self.route(resource);
            }
            "ServiceMonitor" => {
                if let Some(selector) = resource.get("/spec/selector") {
                    let services: Vec<ResourceKey> = all
                        .iter()
                        .filter(|r| r.kind() == "Service" && r.key.namespace == ns)
                        .filter(|r| selector_matches(selector, &r.labels))
                        .map(|r| r.key.clone())
                        .collect();
                    for service in services {
                        let to = Endpoint::Resource(service);
                        self.relate(me.clone(), to, RelationKind::Scrapes, false);
                    }
                }
            }
            "ValidatingWebhookConfiguration" | "MutatingWebhookConfiguration" => {
                for hook in list(&resource.body, "/webhooks") {
                    if let Some(svc) = hook.pointer("/clientConfig/service")
                        && let Some(name) = str_at(svc, "/name")
                    {
                        let key = ResourceKey::new("Service", str_at(svc, "/namespace"), name);
                        self.relate(
                            Endpoint::Resource(key),
                            me.clone(),
                            RelationKind::Serves,
                            false,
                        );
                    }
                }
            }
            "APIService" => {
                if let Some(svc) = resource.get("/spec/service")
                    && let Some(name) = str_at(svc, "/name")
                {
                    let key = ResourceKey::new("Service", str_at(svc, "/namespace"), name);
                    self.relate(Endpoint::Resource(key), me, RelationKind::Serves, false);
                }
            }
            "Certificate" => {
                if let Some(secret) = str_at(&resource.body, "/spec/secretName") {
                    let key = ResourceKey::new("Secret", ns.as_deref(), secret);
                    self.relate(
                        me.clone(),
                        Endpoint::Resource(key),
                        RelationKind::Tls,
                        false,
                    );
                }
                if let Some(issuer) = resource.get("/spec/issuerRef")
                    && let Some(name) = str_at(issuer, "/name")
                {
                    let kind = str_at(issuer, "/kind").unwrap_or("Issuer");
                    let key = self.key_near(resource, kind, name);
                    self.relate(me, Endpoint::Resource(key), RelationKind::Uses, false);
                }
            }
            _ => {}
        }
        // Every custom resource is defined by its CRD, when the chart ships it.
        let defined_by = all.iter().find(|r| {
            r.kind() == "CustomResourceDefinition"
                && str_at(&r.body, "/spec/names/kind") == Some(resource.kind())
                && str_at(&r.body, "/spec/group")
                    .is_some_and(|g| resource.api_version.starts_with(&format!("{g}/")))
        });
        if let Some(crd) = defined_by {
            let from = Endpoint::Resource(crd.key.clone());
            self.relate(
                from,
                Endpoint::Resource(resource.key.clone()),
                RelationKind::Defines,
                false,
            );
        }
    }

    fn service(&mut self, resource: &Resource) {
        let Some(selector) = resource.get("/spec/selector") else {
            return;
        };
        if is_empty_selector(selector) {
            return;
        }
        let me = Endpoint::Resource(resource.key.clone());
        let ports: Vec<&Value> = resource
            .get("/spec/ports")
            .and_then(Value::as_array)
            .map_or_default(|p| p.iter().collect());
        for workload in self.selected(selector, resource.key.namespace.as_deref()) {
            let Some(pod) = self.pods.get(&workload).cloned() else {
                continue;
            };
            let mut routed = false;
            for port in &ports {
                let number = port.get("port").and_then(Value::as_u64).unwrap_or_default();
                let target = port
                    .get("targetPort")
                    .cloned()
                    .unwrap_or_else(|| Value::from(number));
                let container = pod.containers.iter().filter(|c| !c.init).find(|c| {
                    c.ports.iter().any(|(name, n)| match &target {
                        Value::String(t) => name.as_deref() == Some(t.as_str()),
                        Value::Number(t) => t.as_u64() == Some(*n),
                        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
                    })
                });
                // A single app container receives everything, declared or not.
                let apps: Vec<_> = pod.containers.iter().filter(|c| !c.init).collect();
                let container = container.or(match apps.as_slice() {
                    [only] => Some(*only),
                    _ => None,
                });
                let label = port_label(port, number, &target);
                let to = container.map_or_else(
                    || Endpoint::Pod(workload.clone()),
                    |c| Endpoint::Container(workload.clone(), c.name.clone()),
                );
                let kind = RelationKind::Routes { ports: vec![label] };
                self.relate(me.clone(), to, kind, false);
                routed = true;
            }
            if !routed {
                let to = Endpoint::Pod(workload);
                self.relate(
                    me.clone(),
                    to,
                    RelationKind::Routes { ports: Vec::new() },
                    false,
                );
            }
        }
    }

    fn binding(&mut self, resource: &Resource) {
        let me = Endpoint::Resource(resource.key.clone());
        let ns = resource.key.namespace.clone();
        let role = match (
            resource.get("/roleRef/kind").and_then(Value::as_str),
            resource.get("/roleRef/name").and_then(Value::as_str),
        ) {
            (Some(kind), Some(name)) if kind == "ClusterRole" => {
                Some(Endpoint::Resource(ResourceKey::new(kind, None, name)))
            }
            (Some(kind), Some(name)) => Some(Endpoint::Resource(ResourceKey::new(
                kind,
                ns.as_deref(),
                name,
            ))),
            _ => None,
        };
        let subjects: Vec<Endpoint> = list(&resource.body, "/subjects")
            .filter_map(|subject| {
                let (kind, name) = (str_at(subject, "/kind")?, str_at(subject, "/name")?);
                Some(if kind == "ServiceAccount" {
                    let sa_ns = str_at(subject, "/namespace").or(ns.as_deref());
                    Endpoint::Resource(ResourceKey::new(kind, sa_ns, name))
                } else {
                    Endpoint::Outside(Outside::new(kind, name))
                })
            })
            .collect();
        match role {
            // A whole binding is an edge from its role to each subject.
            Some(role) if !subjects.is_empty() => {
                for subject in subjects {
                    let kind = RelationKind::Binds {
                        binding: resource.key.clone(),
                    };
                    self.relate(role.clone(), subject, kind, false);
                }
            }
            role => {
                if let Some(role) = role {
                    self.relate(me.clone(), role, RelationKind::Grants, false);
                }
                for subject in subjects {
                    self.relate(me.clone(), subject, RelationKind::Subject, false);
                }
            }
        }
    }

    /// A Gateway API route: its backends and the gateways it attaches to.
    fn route(&mut self, resource: &Resource) {
        let me = Endpoint::Resource(resource.key.clone());
        for rule in list(&resource.body, "/spec/rules") {
            for backend in array(rule, "backendRefs") {
                if str_at(backend, "/kind").is_none_or(|k| k == "Service") {
                    self.service_ref(resource, str_at(backend, "/name"), RelationKind::Backend);
                }
            }
        }
        for parent in list(&resource.body, "/spec/parentRefs") {
            if let Some(name) = str_at(parent, "/name") {
                let kind = str_at(parent, "/kind").unwrap_or("Gateway");
                let key = self.key_near(resource, kind, name);
                self.relate(
                    me.clone(),
                    Endpoint::Resource(key),
                    RelationKind::Uses,
                    false,
                );
            }
        }
    }

    fn ingress(&mut self, resource: &Resource) {
        let me = Endpoint::Resource(resource.key.clone());
        let mut services = Vec::new();
        if let Some(name) = str_at(&resource.body, "/spec/defaultBackend/service/name") {
            services.push(name.to_owned());
        }
        for rule in list(&resource.body, "/spec/rules") {
            for path in list(rule, "/http/paths") {
                if let Some(name) = str_at(path, "/backend/service/name")
                    .or_else(|| str_at(path, "/backend/serviceName"))
                {
                    services.push(name.to_owned());
                }
            }
        }
        for name in services {
            self.service_ref(resource, Some(&name), RelationKind::Backend);
        }
        for tls in list(&resource.body, "/spec/tls") {
            if let Some(secret) = str_at(tls, "/secretName") {
                let key = ResourceKey::new("Secret", resource.key.namespace.as_deref(), secret);
                self.relate(
                    Endpoint::Resource(key),
                    me.clone(),
                    RelationKind::Tls,
                    false,
                );
            }
        }
        if let Some(class) = str_at(&resource.body, "/spec/ingressClassName") {
            let key = ResourceKey::new("IngressClass", None, class);
            self.relate(me, Endpoint::Resource(key), RelationKind::Uses, false);
        }
    }
}

fn port_label(port: &Value, number: u64, target: &Value) -> String {
    let name = str_at(port, "/name").map_or_default(|n| format!("{n} "));
    let target = match target {
        Value::String(t) => t.clone(),
        Value::Number(t) => t.to_string(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => String::new(),
    };
    if target.is_empty() || target == number.to_string() {
        format!("{name}{number}")
    } else {
        format!("{name}{number}→{target}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::k8s::manifest::parse_manifests;

    const APP: &str = r"
apiVersion: apps/v1
kind: Deployment
metadata: {name: web}
spec:
  replicas: 2
  selector: {matchLabels: {app: web}}
  template:
    metadata: {labels: {app: web, tier: front}}
    spec:
      serviceAccountName: web
      volumes:
      - {name: cfg, configMap: {name: web-cm}}
      - {name: tls, secret: {secretName: web-tls, optional: true}}
      - {name: tmp, emptyDir: {}}
      initContainers:
      - {name: init, image: busybox, volumeMounts: [{name: tmp, mountPath: /work}]}
      containers:
      - name: app
        image: nginx:1.27
        ports: [{name: http, containerPort: 8080}]
        volumeMounts:
        - {name: cfg, mountPath: /etc/web}
        - {name: tls, mountPath: /tls}
        - {name: tmp, mountPath: /tmp}
        env:
        - {name: A, valueFrom: {configMapKeyRef: {name: web-cm, key: a}}}
        - {name: B, valueFrom: {configMapKeyRef: {name: web-cm, key: b}}}
        envFrom: [{secretRef: {name: web-env}}]
---
apiVersion: v1
kind: ConfigMap
metadata: {name: web-cm}
---
apiVersion: v1
kind: Service
metadata: {name: web}
spec:
  selector: {app: web}
  ports: [{name: http, port: 80, targetPort: http}]
";

    fn model() -> Model {
        Model::new(parse_manifests(APP, "ns").unwrap())
    }

    fn key(kind: &str, name: &str) -> ResourceKey {
        ResourceKey::new(kind, Some("ns"), name)
    }

    fn has(model: &Model, from: &Endpoint, to: &Endpoint, label: &str) -> bool {
        model
            .relations
            .iter()
            .any(|r| &r.from == from && &r.to == to && r.kind.label() == label)
    }

    #[test]
    fn pods_list_containers_and_local_volumes() {
        let model = model();
        let pod = &model.pods[&key("Deployment", "web")];
        assert_eq!(pod.replicas, Some(2));
        let names: Vec<_> = pod
            .containers
            .iter()
            .map(|c| (c.name.as_str(), c.init))
            .collect();
        assert_eq!(names, [("init", true), ("app", false)]);
        let volumes: Vec<_> = pod
            .volumes
            .iter()
            .map(|v| (v.name.as_str(), v.source.as_str()))
            .collect();
        assert_eq!(
            volumes,
            [("cfg", "configMap"), ("tls", "secret"), ("tmp", "emptyDir")]
        );
        let app = &pod.containers[1];
        let mounts: Vec<_> = app.mounts.iter().map(|m| m.volume.as_str()).collect();
        assert_eq!(mounts, ["cfg", "tls", "tmp"]);
        assert_eq!(pod.service_account, "web");
    }

    #[test]
    fn objects_back_volumes_and_volumes_are_mounted() {
        let model = model();
        let web = key("Deployment", "web");
        let app = Endpoint::Container(web.clone(), "app".to_owned());
        let volume = |name: &str| Endpoint::Volume(web.clone(), name.to_owned());
        let mount = |container: &str, i| Endpoint::Mount(web.clone(), container.to_owned(), i);
        let cm = Endpoint::Resource(key("ConfigMap", "web-cm"));
        assert!(has(&model, &cm, &volume("cfg"), "configMap"));
        assert!(has(&model, &volume("cfg"), &mount("app", 0), "/etc/web"));
        let tls = Endpoint::Resource(key("Secret", "web-tls"));
        let backs = model
            .relations
            .iter()
            .find(|r| r.from == tls && r.to == volume("tls"))
            .unwrap();
        assert!(backs.optional);
        assert!(has(&model, &cm, &app, "env ×2"));
        // One volume, mounted by two containers.
        assert!(has(&model, &volume("tmp"), &mount("app", 2), "/tmp"));
        assert!(has(&model, &volume("tmp"), &mount("init", 0), "/work"));
        let svc = Endpoint::Resource(key("Service", "web"));
        assert!(has(&model, &svc, &app, "http 80→http"));
    }

    #[test]
    fn references_outside_the_manifests_are_missing() {
        let model = model();
        assert_eq!(
            model.missing[&key("Secret", "web-tls")],
            Missing { optional: true }
        );
        assert_eq!(
            model.missing[&key("Secret", "web-env")],
            Missing { optional: false }
        );
        assert_eq!(
            model.missing[&key("ServiceAccount", "web")],
            Missing { optional: false }
        );
        assert!(!model.missing.contains_key(&key("ConfigMap", "web-cm")));
    }

    #[test]
    fn selectors() {
        let labels: BTreeMap<String, String> = [("app", "web"), ("tier", "front")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        let sel = |s: &str| serde_norway::from_str::<Value>(s).unwrap();
        assert!(selector_matches(&sel("{app: web}"), &labels));
        assert!(selector_matches(&sel("{matchLabels: {app: web}}"), &labels));
        assert!(!selector_matches(
            &sel("{matchLabels: {app: api}}"),
            &labels
        ));
        assert!(selector_matches(
            &sel("{matchExpressions: [{key: tier, operator: In, values: [front, back]}]}"),
            &labels
        ));
        assert!(!selector_matches(
            &sel("{matchExpressions: [{key: tier, operator: DoesNotExist}]}"),
            &labels
        ));
        assert!(is_empty_selector(&sel("{}")));
    }

    #[test]
    fn users_groups_and_network_peers_are_outside_the_release() {
        let text = r"
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: {name: admins}
roleRef: {kind: ClusterRole, name: admin}
subjects:
- {kind: User, name: alice}
- {kind: Group, name: 'system:masters'}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: {name: admin}
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: web}
spec:
  podSelector: {matchLabels: {app: web}}
  ingress:
  - from: [{ipBlock: {cidr: 10.0.0.0/8, except: [10.1.0.0/16]}}, {podSelector: {matchLabels: {app: nobody}}}]
    ports: [{port: 8080}]
  egress:
  - to: [{namespaceSelector: {matchLabels: {team: db}}, podSelector: {matchLabels: {app: pg}}}]
    ports: [{port: 5432}]
";
        let model = Model::new(parse_manifests(text, "ns").unwrap());
        let role = Endpoint::Resource(ResourceKey::new("ClusterRole", None, "admin"));
        let policy = Endpoint::Resource(key("NetworkPolicy", "web"));
        let outside = |kind, name| Endpoint::Outside(Outside::new(kind, name));
        let binds = "admins";
        assert!(has(&model, &role, &outside("User", "alice"), binds));
        assert!(has(
            &model,
            &role,
            &outside("Group", "system:masters"),
            binds
        ));
        assert!(has(
            &model,
            &outside("IPBlock", "10.0.0.0/8 except 10.1.0.0/16"),
            &policy,
            "ingress 8080"
        ));
        assert!(has(
            &model,
            &outside("Pods", "app=nobody in ns"),
            &policy,
            "ingress 8080"
        ));
        assert!(has(
            &model,
            &policy,
            &outside("Namespaces", "team=db, pods app=pg"),
            "egress 5432"
        ));
        assert!(model.missing.is_empty(), "{:?}", model.missing);
    }
}
