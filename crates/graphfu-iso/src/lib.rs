//! Semantic isometric scenes: know what each diagram node is and draw it.
//!
//! A node says what it is through its D2 `icon:` value, a key such as `k8s/pod`,
//! `aws/lambda` or `catalog/server/server-cube`. The [`Registry`] turns keys into
//! [`Kind`]s, and each kind's icon is generated on the fly by the [`icon`] module,
//! with its isometric drawing, its top-down drawing and its exact floor footprint.
//!
//! ```
//! use graphfu_engine::{SourceFormat, parse_graph};
//! use graphfu_iso::{Registry, generate_icons, size_leaves};
//!
//! let mut doc = parse_graph(SourceFormat::D2, "web: { icon: k8s/pod }\ndb: { icon: k8s/pv }")?;
//! let registry = Registry::builtin();
//! let icons = generate_icons(&doc, &registry);
//! assert!(icons["k8s/pod"].inline.is_some());
//! size_leaves(&mut doc, &icons, &registry, 80.0);
//! assert_eq!(doc.root_nodes[0].width, Some(60.0)); // pods stand at three quarters
//! # Ok::<(), graphfu_engine::ParseError>(())
//! ```

pub mod icon;

mod compose;
mod kind;
mod spec;

pub use crate::icon::{Container, Mount};
pub use compose::{BACK_PAD, Composition, Member, compose, prepare};
pub use kind::{Body, KUBERNETES_BLUE, Kind, POD_MARK, Registry, Role};
pub use spec::{KindSpec, SpecError};

use crate::icon::{
    Artwork, CELL, Catalog, Host, IconError, IconOptions, Placed, StackIcon, place_host, place_icon,
};
use graphfu_engine::{ContainerSpec, GraphDocument, IsoIcon, NodeShape, NodeSpec};
use std::collections::{BTreeMap, BTreeSet};

/// Generated icons by D2 `icon:` key.
pub type Icons = BTreeMap<String, IsoIcon>;

impl Kind {
    /// This kind as one icon on a shelf, with its panel (or container front) in `tint`
    /// instead of its own color.
    ///
    /// Returns `None` for kinds that are not a single icon ([`Body::Host`], [`Body::None`]).
    ///
    /// # Errors
    /// Returns an error when artwork is missing (an `aws/*` or `cncf/*` ID in a build
    /// without the `artwork` feature) or invalid.
    pub fn stack_icon(&self, tint: Option<[u8; 3]>) -> Result<Option<StackIcon>, IconError> {
        Ok(Some(match &self.body {
            Body::None | Body::Host => return Ok(None),
            Body::Artwork { id, mount, color } => {
                let art =
                    Artwork::builtin(id).ok_or_else(|| IconError::unknown_shape(id.as_str()))?;
                let mount = mount.unwrap_or(art.mount);
                art.into_icon(mount, tint.or(*color), IconOptions::default().recess_depth)?
            }
            Body::Module { svg, color } => StackIcon::Compute {
                artwork: svg.clone(),
                options: IconOptions {
                    panel_color: tint.unwrap_or(*color),
                    ..IconOptions::default()
                },
            },
            Body::Catalog(name) => StackIcon::Catalog(Catalog::load(name)?),
            Body::Container { shape, color } => StackIcon::Container {
                shape: *shape,
                color: tint.or(*color).unwrap_or_else(|| shape.default_color()),
                artwork: None,
            },
        }))
    }

    /// Draw this kind as a positioned icon whose SVG IDs all start with `id_prefix`.
    ///
    /// Returns `None` for kinds without a block of their own ([`Body::None`]).
    ///
    /// # Errors
    /// As for [`Kind::stack_icon`].
    pub fn place(&self, title: &str, id_prefix: &str) -> Result<Option<Placed>, IconError> {
        if self.body == Body::Host {
            let host = Host {
                kind: self.platform.clone().unwrap_or_default(),
                name: String::new(),
                icons: Vec::new(),
            };
            return place_host(&host, title, id_prefix).map(Some);
        }
        let Some(icon) = self.stack_icon(None)? else {
            return Ok(None);
        };
        place_icon(&icon, title, id_prefix).map(Some)
    }
}

/// The renderer's view of a generated icon: inline isometric and top-down drawings with the
/// exact footprint.
#[must_use]
pub fn to_iso_icon(placed: Placed) -> IsoIcon {
    let placement = placed.placement;
    IsoIcon {
        href: String::new(),
        view_box: placement.view_box,
        anchor: placement.anchor(),
        footprint_width: placement.footprint_width(),
        footprint: Some(placement.footprint),
        inline: Some(placed.svg),
        plan: Some(placed.plan),
        members: Vec::new(),
        body: Some(placement.body),
        named: false,
    }
}

/// The kind of every node and container whose `icon:` names one, by ID.
#[must_use]
pub fn classify(doc: &GraphDocument, registry: &Registry) -> BTreeMap<String, Kind> {
    fn walk(container: &ContainerSpec, registry: &Registry, kinds: &mut BTreeMap<String, Kind>) {
        if let Some(kind) = container
            .style
            .icon
            .as_deref()
            .and_then(|k| registry.kind(k))
        {
            kinds.insert(container.id.clone(), kind);
        }
        add_nodes(&container.nodes, registry, kinds);
        for child in &container.containers {
            walk(child, registry, kinds);
        }
    }
    fn add_nodes(nodes: &[NodeSpec], registry: &Registry, kinds: &mut BTreeMap<String, Kind>) {
        for node in nodes {
            if let Some(kind) = node.style.icon.as_deref().and_then(|k| registry.kind(k)) {
                kinds.insert(node.id.clone(), kind);
            }
        }
    }
    let mut kinds = BTreeMap::new();
    add_nodes(&doc.root_nodes, registry, &mut kinds);
    for container in &doc.containers {
        walk(container, registry, &mut kinds);
    }
    kinds
}

/// Generate the icon of every kind a leaf node's or a container's `icon:` names (a container's
/// is drawn small on its title).
///
/// Keys that name no kind, or whose icon cannot be drawn (missing artwork), are left out, so
/// another source such as an icon pack can supply them. Each icon's SVG IDs get a prefix of
/// their own, so icons can share one document.
#[must_use]
pub fn generate_icons(doc: &GraphDocument, registry: &Registry) -> Icons {
    let mut keys = BTreeSet::new();
    for_each_leaf(doc, &mut |node| {
        if let Some(key) = node.style.icon.as_deref() {
            keys.insert(key.to_owned());
        }
    });
    for_each_container(doc, &mut |container| {
        if let Some(key) = container.style.icon.as_deref() {
            keys.insert(key.to_owned());
        }
    });
    let mut icons = Icons::new();
    for key in keys {
        let Some(kind) = registry.kind(&key) else {
            continue;
        };
        let title = key.rsplit('/').next().unwrap_or(&key);
        let prefix = format!("gl-k{}-", icons.len());
        if let Ok(Some(placed)) = kind.place(title, &prefix) {
            icons.insert(key, to_iso_icon(placed));
        }
    }
    icons
}

/// Size every leaf node with a generated icon and no explicit size to the icon's footprint.
///
/// One icon cell (a compute module's footprint) becomes `side` px, scaled by the kind's
/// [`Kind::size`]; larger icons such as host chassis keep their proportions. Text, SQL table
/// and class shapes are left alone.
pub fn size_leaves(doc: &mut GraphDocument, icons: &Icons, registry: &Registry, side: f64) {
    for_each_leaf_mut(doc, &mut |node| {
        if node.width.is_some()
            || node.height.is_some()
            || matches!(
                node.shape,
                NodeShape::Text | NodeShape::SqlTable | NodeShape::Class
            )
        {
            return;
        }
        let Some(key) = node.style.icon.as_deref() else {
            return;
        };
        let (Some(icon), Some(kind)) = (icons.get(key), registry.kind(key)) else {
            return;
        };
        let Some([fx, fy]) = icon.footprint else {
            return;
        };
        let scale = side / CELL * kind.size;
        node.width = Some(fx * scale);
        node.height = Some(fy * scale);
    });
}

fn for_each_leaf(doc: &GraphDocument, visit: &mut dyn FnMut(&NodeSpec)) {
    fn walk(container: &ContainerSpec, visit: &mut dyn FnMut(&NodeSpec)) {
        container.nodes.iter().for_each(&mut *visit);
        for child in &container.containers {
            walk(child, visit);
        }
    }
    doc.root_nodes.iter().for_each(&mut *visit);
    for container in &doc.containers {
        walk(container, visit);
    }
}

fn for_each_container(doc: &GraphDocument, visit: &mut dyn FnMut(&ContainerSpec)) {
    fn walk(container: &ContainerSpec, visit: &mut dyn FnMut(&ContainerSpec)) {
        visit(container);
        for child in &container.containers {
            walk(child, visit);
        }
    }
    for container in &doc.containers {
        walk(container, visit);
    }
}

fn for_each_leaf_mut(doc: &mut GraphDocument, visit: &mut dyn FnMut(&mut NodeSpec)) {
    fn walk(container: &mut ContainerSpec, visit: &mut dyn FnMut(&mut NodeSpec)) {
        container.nodes.iter_mut().for_each(&mut *visit);
        for child in &mut container.containers {
            walk(child, visit);
        }
    }
    doc.root_nodes.iter_mut().for_each(&mut *visit);
    for container in &mut doc.containers {
        walk(container, visit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphfu_engine::{SourceFormat, parse_graph};

    fn doc(source: &str) -> GraphDocument {
        parse_graph(SourceFormat::D2, source).unwrap()
    }

    #[test]
    fn namespaced_keys_name_kinds_and_others_fall_through() {
        let registry = Registry::builtin();
        assert_eq!(registry.kind("k8s/pod").unwrap().role, Role::Workload);
        assert_eq!(registry.kind("k8s/node").unwrap().role, Role::Host);
        assert_eq!(
            registry.kind("k8s/deployment").unwrap().role,
            Role::ReplicaGroup
        );
        assert_eq!(registry.kind("k8s/namespace").unwrap().body, Body::None);
        assert_eq!(
            registry.kind("catalog/server/server-cube").unwrap().body,
            Body::Catalog("server/server-cube".to_owned())
        );
        assert!(registry.kind("container/cargo").is_some());
        // Unknown keys, bare names and icon-pack paths are left for icon packs.
        for key in [
            "pod",
            "kubernetes/resources/svc",
            "catalog/nope",
            "k8s/nope",
        ] {
            assert!(registry.kind(key).is_none(), "{key}");
        }
    }

    #[cfg(feature = "artwork")]
    #[test]
    fn artwork_keys_take_the_role_of_their_body() {
        let registry = Registry::builtin();
        assert_eq!(registry.kind("aws/lambda").unwrap().role, Role::Plain);
        assert_eq!(
            registry.kind("aws/simple-storage-service").unwrap().role,
            Role::Storage
        );
        assert_eq!(
            registry.kind("aws/application-load-balancer").unwrap().role,
            Role::Network
        );
        assert_eq!(registry.kind("aws/ec2").unwrap().role, Role::Host);
        assert!(registry.kind("aws/not-a-service").is_none());
    }

    #[test]
    fn classify_finds_nodes_and_containers() {
        let doc = doc(
            "n1: { icon: k8s/node; web: { icon: k8s/pod } }\nnote: { icon: ./x.svg }\nsvc: { icon: k8s/svc }\n",
        );
        let kinds = classify(&doc, &Registry::builtin());
        let ids: Vec<_> = kinds.keys().map(String::as_str).collect();
        assert_eq!(ids, ["n1", "n1.web", "svc"]);
    }

    #[test]
    fn leaf_icons_are_generated_with_their_own_ids() {
        let doc = doc(
            "a: { icon: k8s/pod }\nb: { icon: k8s/pod }\nc: { icon: k8s/configmap }\nd: { icon: k8s/node }\ne: { icon: pod }\nz: { icon: k8s/namespace; x }\n",
        );
        let icons = generate_icons(&doc, &Registry::builtin());
        let keys: Vec<_> = icons.keys().map(String::as_str).collect();
        // Bare `pod` is an icon-pack key; the namespace is a container, not a leaf.
        assert_eq!(keys, ["k8s/configmap", "k8s/node", "k8s/pod"]);
        let prefixes: Vec<_> = icons
            .values()
            .map(|icon| {
                let svg = icon.inline.as_deref().unwrap();
                let at = svg.find("id=\"").unwrap() + 4;
                svg.get(at..at + 5).unwrap().to_owned()
            })
            .collect();
        assert_eq!(prefixes, ["gl-k0", "gl-k1", "gl-k2"]);
        for icon in icons.values() {
            let [fx, fy] = icon.footprint.unwrap();
            let plan = icon.plan.as_deref().unwrap();
            assert!(
                plan.contains(&format!(r#"viewBox="0 0 {fx:.2} {fy:.2}""#)),
                "{plan}"
            );
        }
    }

    #[test]
    fn leaves_are_sized_from_their_kind() {
        let mut doc = doc(
            "pod: { icon: k8s/pod }\nnode: { icon: k8s/node }\nbox: { icon: catalog/server/server-cube }\nfixed: { icon: k8s/pod; width: 30 }\nplain\n",
        );
        let registry = Registry::builtin();
        let icons = generate_icons(&doc, &registry);
        size_leaves(&mut doc, &icons, &registry, 80.0);
        let size = |id: &str| {
            let node = doc.root_nodes.iter().find(|n| n.id == id).unwrap();
            (node.width, node.height)
        };
        assert_eq!(size("pod"), (Some(60.0), Some(60.0)));
        assert_eq!(size("box"), (Some(100.0), Some(100.0)));
        let (w, h) = size("node");
        let (w, h) = (w.unwrap(), h.unwrap());
        // One shelf: 385 / cos 30° floor units.
        let shelf = 385.0 / 30_f64.to_radians().cos() * 80.0 / CELL;
        assert!(
            (w - shelf).abs() < 1e-9 && (h - shelf).abs() < 1e-9,
            "{w} {h}"
        );
        assert_eq!(size("fixed"), (Some(30.0), None));
        assert_eq!(size("plain"), (None, None));
    }
}
