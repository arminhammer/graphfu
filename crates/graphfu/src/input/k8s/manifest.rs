//! Multi-document Kubernetes YAML, as rendered by `helm template` or `kubectl kustomize`.

use std::backtrace::Backtrace;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use serde::Deserialize as _;
use serde_json::Value;

/// Kubernetes manifests could not be read.
#[derive(Debug)]
pub struct ManifestError {
    kind: Box<ManifestErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum ManifestErrorKind {
    Yaml {
        index: usize,
        source: serde_norway::Error,
    },
    NotAnObject {
        index: usize,
        reason: String,
    },
}

impl ManifestError {
    fn of(kind: ManifestErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn yaml(index: usize, source: serde_norway::Error) -> Self {
        Self::of(ManifestErrorKind::Yaml { index, source })
    }

    pub(crate) fn not_an_object(index: usize, reason: String) -> Self {
        Self::of(ManifestErrorKind::NotAnObject { index, reason })
    }

    /// A document is not valid YAML.
    #[must_use]
    pub fn is_yaml(&self) -> bool {
        matches!(*self.kind, ManifestErrorKind::Yaml { .. })
    }

    /// A document is not a Kubernetes object.
    #[must_use]
    pub fn is_not_an_object(&self) -> bool {
        matches!(*self.kind, ManifestErrorKind::NotAnObject { .. })
    }

    /// The zero-based position of the document in the stream.
    #[must_use]
    pub const fn index(&self) -> usize {
        match *self.kind {
            ManifestErrorKind::Yaml { index, .. }
            | ManifestErrorKind::NotAnObject { index, .. } => index,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            ManifestErrorKind::Yaml { index, source } => write!(f, "document {index}: {source}"),
            ManifestErrorKind::NotAnObject { index, reason } => {
                write!(f, "document {index}: {reason}")
            }
        }
    }
}

impl Error for ManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            ManifestErrorKind::Yaml { source, .. } => Some(source),
            ManifestErrorKind::NotAnObject { .. } => None,
        }
    }
}

/// Identifies one resource: its kind, namespace (`None` when cluster-scoped) and name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct ResourceKey {
    /// Resource kind, e.g. `Deployment`.
    pub kind: String,
    /// Namespace, or `None` for cluster-scoped resources.
    pub namespace: Option<String>,
    /// Resource name.
    pub name: String,
}

impl ResourceKey {
    /// A key for `kind` `name` in `namespace`.
    #[must_use]
    pub fn new(kind: &str, namespace: Option<&str>, name: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
        }
    }
}

impl fmt::Display for ResourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.namespace {
            Some(ns) => write!(f, "{}/{ns}/{}", self.kind, self.name),
            None => write!(f, "{}/{}", self.kind, self.name),
        }
    }
}

/// One Kubernetes object.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Resource {
    /// Where it is.
    pub key: ResourceKey,
    /// `apiVersion`, e.g. `apps/v1`.
    pub api_version: String,
    /// `metadata.labels`.
    pub labels: BTreeMap<String, String>,
    /// `metadata.annotations`.
    pub annotations: BTreeMap<String, String>,
    /// The whole object.
    pub body: Value,
}

impl Resource {
    /// The resource's kind.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.key.kind
    }

    /// The resource's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.key.name
    }

    /// Helm hook phases (`helm.sh/hook`), e.g. `["pre-install", "pre-upgrade"]`; empty for
    /// ordinary chart resources.
    #[must_use]
    pub fn hooks(&self) -> Vec<&str> {
        self.annotations
            .get("helm.sh/hook")
            .map_or_default(|hooks| {
                hooks
                    .split(',')
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .collect()
            })
    }

    /// The value at JSON `pointer` (e.g. `/spec/selector`) in the object.
    #[must_use]
    pub fn get(&self, pointer: &str) -> Option<&Value> {
        self.body.pointer(pointer)
    }
}

/// Kinds that are never namespaced.
const CLUSTER_SCOPED: &[&str] = &[
    "APIService",
    "CSIDriver",
    "CSINode",
    "CertificateSigningRequest",
    "ClusterIssuer",
    "ClusterRole",
    "ClusterRoleBinding",
    "CustomResourceDefinition",
    "FlowSchema",
    "GatewayClass",
    "IngressClass",
    "MutatingWebhookConfiguration",
    "Namespace",
    "Node",
    "PersistentVolume",
    "PodSecurityPolicy",
    "PriorityClass",
    "PriorityLevelConfiguration",
    "RuntimeClass",
    "StorageClass",
    "ValidatingAdmissionPolicy",
    "ValidatingAdmissionPolicyBinding",
    "ValidatingWebhookConfiguration",
    "VolumeAttachment",
];

/// Parse every document of `text` into resources, in order.
///
/// Empty documents are skipped and `List` objects are expanded into their items. Namespaced
/// resources without `metadata.namespace` are placed in `default_namespace` (Helm leaves it to
/// the release namespace). Kinds are cluster-scoped when Kubernetes defines them so, or when a
/// `CustomResourceDefinition` in `text` declares `scope: Cluster` for them. A resource defined
/// more than once is kept once, as its last definition, the way applying the documents in order
/// leaves it.
///
/// # Errors
///
/// Returns [`ManifestError`] when a document is not YAML or not a Kubernetes object.
pub fn parse_manifests(
    text: &str,
    default_namespace: &str,
) -> Result<Vec<Resource>, ManifestError> {
    let mut objects = Vec::new();
    for (index, document) in serde_norway::Deserializer::from_str(text).enumerate() {
        let mut value =
            Value::deserialize(document).map_err(|source| ManifestError::yaml(index, source))?;
        // Sorted: `preserve_order` is on for `serde_json` in this build.
        value.sort_all_objects();
        flatten(value, index, &mut objects)?;
    }
    let cluster_crds: BTreeSet<String> = objects
        .iter()
        .filter(|(_, v)| str_at(v, "/kind") == Some("CustomResourceDefinition"))
        .filter(|(_, v)| str_at(v, "/spec/scope") == Some("Cluster"))
        .filter_map(|(_, v)| str_at(v, "/spec/names/kind").map(str::to_owned))
        .collect();
    objects
        .into_iter()
        .map(|(index, body)| {
            let missing = |what: &str| ManifestError::not_an_object(index, format!("no {what}"));
            let kind = str_at(&body, "/kind").ok_or_else(|| missing("kind"))?;
            let name = str_at(&body, "/metadata/name").ok_or_else(|| missing("metadata.name"))?;
            let namespace = if CLUSTER_SCOPED.contains(&kind) || cluster_crds.contains(kind) {
                None
            } else {
                Some(str_at(&body, "/metadata/namespace").unwrap_or(default_namespace))
            };
            Ok(Resource {
                key: ResourceKey::new(kind, namespace, name),
                api_version: str_at(&body, "/apiVersion").unwrap_or_default().to_owned(),
                labels: string_map(body.pointer("/metadata/labels")),
                annotations: string_map(body.pointer("/metadata/annotations")),
                body,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(last_definitions)
}

/// `resources` with only the last definition of each key, in the order they are defined.
fn last_definitions(resources: Vec<Resource>) -> Vec<Resource> {
    let last: BTreeMap<ResourceKey, usize> = resources
        .iter()
        .enumerate()
        .map(|(index, r)| (r.key.clone(), index))
        .collect();
    resources
        .into_iter()
        .enumerate()
        .filter(|(index, r)| last.get(&r.key) == Some(index))
        .map(|(_, r)| r)
        .collect()
}

fn flatten(value: Value, index: usize, out: &mut Vec<(usize, Value)>) -> Result<(), ManifestError> {
    match value {
        Value::Null => Ok(()),
        Value::Object(_) if str_at(&value, "/kind").is_some_and(|k| k.ends_with("List")) => {
            if let Some(Value::Array(items)) = value.get("items") {
                for item in items.clone() {
                    flatten(item, index, out)?;
                }
            }
            Ok(())
        }
        Value::Object(_) => {
            out.push((index, value));
            Ok(())
        }
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Err(
            ManifestError::not_an_object(index, "not a mapping".to_owned()),
        ),
    }
}

/// The string at JSON `pointer` in `value`.
pub(crate) fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer)?.as_str()
}

/// A mapping of strings (labels, selectors), skipping non-string values.
pub(crate) fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value.and_then(Value::as_object).map_or_default(|map| {
        map.iter()
            .filter_map(|(k, v)| {
                let v = match v {
                    Value::String(s) => s.clone(),
                    Value::Bool(_) | Value::Number(_) => v.to_string(),
                    Value::Null | Value::Array(_) | Value::Object(_) => return None,
                };
                Some((k.clone(), v))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resource_defined_twice_is_its_last_definition() {
        let text = "kind: ConfigMap\nmetadata: {name: a}\ndata: {v: '1'}\n---\nkind: Secret\nmetadata: {name: s}\n---\nkind: ConfigMap\nmetadata: {name: a}\ndata: {v: '2'}\n";
        let resources = parse_manifests(text, "ns").unwrap();
        let keys: Vec<String> = resources.iter().map(|r| r.key.to_string()).collect();
        assert_eq!(keys, ["Secret/ns/s", "ConfigMap/ns/a"]);
        assert_eq!(resources[1].get("/data/v"), Some(&Value::from("2")));
    }

    #[test]
    fn documents_lists_and_scopes() {
        let text = "---\n# empty\n---\napiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n---\napiVersion: v1\nkind: List\nitems:\n- {apiVersion: v1, kind: Secret, metadata: {name: s, namespace: other}}\n- {apiVersion: rbac.authorization.k8s.io/v1, kind: ClusterRole, metadata: {name: r}}\n---\napiVersion: apiextensions.k8s.io/v1\nkind: CustomResourceDefinition\nmetadata: {name: widgets.example.com}\nspec: {scope: Cluster, names: {kind: Widget}}\n---\nkind: Widget\napiVersion: example.com/v1\nmetadata: {name: w, labels: {replicas: 3}}\n";
        let resources = parse_manifests(text, "ns").unwrap();
        let keys: Vec<String> = resources.iter().map(|r| r.key.to_string()).collect();
        assert_eq!(
            keys,
            [
                "ConfigMap/ns/a",
                "Secret/other/s",
                "ClusterRole/r",
                "CustomResourceDefinition/widgets.example.com",
                "Widget/w"
            ]
        );
        assert_eq!(resources[4].labels["replicas"], "3");
    }

    #[test]
    fn non_objects_are_reported() {
        assert!(parse_manifests("- a\n- b\n", "ns").is_err());
        assert!(parse_manifests("kind: ConfigMap\n", "ns").is_err());
    }
}
