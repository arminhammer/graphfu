//! Kubernetes manifests and Helm charts as compound graphs.
//!
//! A chart is rendered by Helm ([`helm::Chart`], native targets only) into manifests; the
//! manifests are parsed ([`parse_manifests`]), related to each other ([`Model`]: the pods
//! workloads run, what they mount and read, what selects, binds, routes to or scales what),
//! and drawn as a [`GraphDocument`](graph_layout_engine::GraphDocument) ([`to_document`]) for
//! the layout engine. Nothing is translated to D2 on the way.
//!
//! ```
//! use graph_layout_k8s::{GraphOptions, manifests_to_graph};
//!
//! let yaml = "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: settings}\n";
//! let graph = manifests_to_graph(yaml, "default", &GraphOptions::default())?;
//! assert_eq!(graph.doc.leaf_node_count(), 1);
//! # Ok::<(), graph_layout_k8s::ManifestError>(())
//! ```

pub mod graph;
#[cfg(all(feature = "helm", not(target_arch = "wasm32")))]
pub mod helm;
pub mod manifest;
pub mod model;

pub use graph::{Graph, GraphOptions, Grouping, to_document};
pub use manifest::{ManifestError, Resource, ResourceKey, parse_manifests};
pub use model::{Endpoint, Model, Relation, RelationKind};

/// Parse multi-document YAML `text` and draw it. Resources without a namespace go in
/// `namespace`.
///
/// # Errors
///
/// Returns [`ManifestError`] when a document is not a Kubernetes object.
pub fn manifests_to_graph(
    text: &str,
    namespace: &str,
    options: &GraphOptions,
) -> Result<Graph, ManifestError> {
    let model = Model::new(parse_manifests(text, namespace)?);
    Ok(to_document(&model, options))
}
