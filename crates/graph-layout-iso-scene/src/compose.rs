//! Combine hosts with their workloads, and replica groups, into single blocks before layout.
use crate::{Icons, Kind, Registry, Role, generate_icons, size_leaves, to_iso_icon};
use graph_layout_engine::{ContainerSpec, GraphDocument, NodeShape, NodeSpec, VisualStyle};
use graph_layout_iso_icon::{CELL, Host, Placed, StackIcon, place_host, place_stack, tone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Empty floor reserved behind a composite, as a fraction of its height: a tall block hides
/// the floor behind it, so neighbours and labels keep out of its shadow.
pub const BACK_PAD: f64 = 0.35;

/// Tints for the pods of replica groups on hosts, given out by group name in order of first
/// appearance, so a deployment spread over several hosts has one color.
const GROUP_TONES: [&str; 6] = [
    "grape", "emeraude", "carrot", "magenta", "lagoon", "poussin",
];

/// Where a node of the source document went when it was combined into a composite block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// ID of the composite block (the host or replica group container's ID).
    pub composite: String,
    /// Index of the member's icon among the composite's icons in fill order, or `None` for a
    /// replica group flattened onto a host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<usize>,
}

/// A document rewritten for a spatial layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Composition {
    /// The rewritten document: composites are leaf nodes with their size set.
    pub doc: GraphDocument,
    /// Generated icons by `icon:` key: one per composite (`compose:<id>`), plus, after
    /// [`prepare`], one per kind used by a leaf.
    pub icons: Icons,
    /// Combined nodes and groups by their source ID.
    pub members: BTreeMap<String, Member>,
    /// IDs of edges between members of the same composite, by composite ID. They are removed
    /// from the document.
    pub internal_edges: BTreeMap<String, Vec<String>>,
}

/// Combine composable containers into single leaf blocks.
///
/// - A host container (`k8s/node`, `ecs/instance`, `aws/ec2`, …) becomes one block: its
///   workloads (pods, tasks) stand on its shelves in order, followed by the pods of each
///   replica group inside it, tinted per group. Its other leaves (services, config maps, …)
///   move out next to it, keeping their IDs and edges.
/// - A replica group container (`k8s/deployment`, …) of workloads that is not on a host
///   becomes one stack of its pods.
/// - Any other container stays a floor zone. A host or group whose children don't fit these
///   rules is left as it is.
///
/// Edges to members end at their composite instead; edges inside one composite are removed
/// and listed in [`Composition::internal_edges`]. Composites are sized from their footprint:
/// one icon cell is `side` px, with [`BACK_PAD`] of empty floor behind them.
#[must_use]
pub fn compose(doc: &GraphDocument, registry: &Registry, side: f64) -> Composition {
    let mut ctx = Context {
        registry,
        side,
        icons: Icons::new(),
        members: BTreeMap::new(),
        tints: BTreeMap::new(),
    };
    let (root_nodes, containers) = ctx.children(doc.root_nodes.clone(), doc.containers.clone());
    let mut internal_edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut edges = Vec::with_capacity(doc.edges.len());
    for edge in &doc.edges {
        let mut edge = edge.clone();
        let mut moved = false;
        for end in [&mut edge.source, &mut edge.target] {
            if let Some(member) = ctx.members.get(&end.node_id) {
                end.node_id.clone_from(&member.composite);
                end.port_id = None;
                moved = true;
            }
        }
        if moved && edge.source.node_id == edge.target.node_id {
            internal_edges
                .entry(edge.source.node_id.clone())
                .or_default()
                .push(edge.id);
        } else {
            edges.push(edge);
        }
    }
    Composition {
        doc: GraphDocument {
            root_nodes,
            containers,
            edges,
            ..doc.clone()
        },
        icons: ctx.icons,
        members: ctx.members,
        internal_edges,
    }
}

/// Everything a spatial layout needs: [`compose`], then generate the icons of the remaining
/// leaves' kinds and size those leaves ([`generate_icons`], [`size_leaves`]).
#[must_use]
pub fn prepare(doc: &GraphDocument, registry: &Registry, side: f64) -> Composition {
    let mut composition = compose(doc, registry, side);
    let leaves = generate_icons(&composition.doc, registry);
    size_leaves(&mut composition.doc, &leaves, registry, side);
    composition.icons.extend(leaves);
    composition
}

struct Context<'a> {
    registry: &'a Registry,
    side: f64,
    icons: Icons,
    members: BTreeMap<String, Member>,
    tints: BTreeMap<String, [u8; 3]>,
}

impl Context<'_> {
    /// Compose the containers among a parent's children, bottom-up.
    fn children(
        &mut self,
        mut nodes: Vec<NodeSpec>,
        containers: Vec<ContainerSpec>,
    ) -> (Vec<NodeSpec>, Vec<ContainerSpec>) {
        let mut kept = Vec::with_capacity(containers.len());
        for container in containers {
            if let Some((block, hoisted)) = self.collapse(&container) {
                nodes.push(block);
                nodes.extend(hoisted);
            } else {
                let (inner_nodes, inner) = self.children(container.nodes, container.containers);
                kept.push(ContainerSpec {
                    nodes: inner_nodes,
                    containers: inner,
                    ..container
                });
            }
        }
        (nodes, kept)
    }

    fn kind(&self, style: &VisualStyle) -> Option<Kind> {
        style
            .icon
            .as_deref()
            .and_then(|key| self.registry.kind(key))
    }

    /// The icon of a workload leaf (a pod, a task, or a replica group drawn as one pod).
    fn workload(&self, node: &NodeSpec, tint: Option<[u8; 3]>) -> Option<StackIcon> {
        let kind = self.kind(&node.style)?;
        if !matches!(kind.role, Role::Workload | Role::ReplicaGroup) {
            return None;
        }
        kind.stack_icon(tint).ok().flatten()
    }

    /// The pods of a replica group container, if it holds only workload leaves.
    fn group(&self, container: &ContainerSpec, tint: Option<[u8; 3]>) -> Option<Vec<StackIcon>> {
        if self.kind(&container.style)?.role != Role::ReplicaGroup
            || !container.containers.is_empty()
            || container.nodes.is_empty()
        {
            return None;
        }
        container
            .nodes
            .iter()
            .map(|node| self.workload(node, tint))
            .collect()
    }

    /// The block replacing `container`, and the leaves moved out of it.
    fn collapse(&mut self, container: &ContainerSpec) -> Option<(NodeSpec, Vec<NodeSpec>)> {
        let kind = self.kind(&container.style)?;
        let id = container.id.clone();
        match kind.role {
            Role::ReplicaGroup => {
                let icons = self.group(container, None)?;
                let placed = place_stack(&icons, &container.label, &self.prefix()).ok()?;
                for (slot, node) in container.nodes.iter().enumerate() {
                    self.join(&node.id, &id, Some(slot));
                }
                Some((self.block(container, placed), Vec::new()))
            }
            Role::Host => {
                let mut icons = Vec::new();
                let mut workloads = Vec::new();
                let mut hoisted = Vec::new();
                for node in &container.nodes {
                    if let Some(icon) = self.workload(node, None) {
                        icons.push(icon);
                        workloads.push(node.id.as_str());
                    } else {
                        hoisted.push(node.clone());
                    }
                }
                for group in &container.containers {
                    let tint = self.tint(&group.label);
                    icons.extend(self.group(group, tint)?);
                    workloads.extend(group.nodes.iter().map(|n| n.id.as_str()));
                }
                let host = Host {
                    kind: kind.platform.unwrap_or_default(),
                    name: container.label.clone(),
                    icons,
                };
                let placed = place_host(&host, &container.label, &self.prefix()).ok()?;
                for (slot, member) in workloads.into_iter().enumerate() {
                    self.join(member, &id, Some(slot));
                }
                for group in &container.containers {
                    self.join(&group.id, &id, None);
                }
                Some((self.block(container, placed), hoisted))
            }
            Role::Workload
            | Role::Resource
            | Role::Network
            | Role::Storage
            | Role::Plain
            | Role::Zone => None,
        }
    }

    /// The tint of the replica group named `name`.
    fn tint(&mut self, name: &str) -> Option<[u8; 3]> {
        if let Some(tint) = self.tints.get(name) {
            return Some(*tint);
        }
        let tone = GROUP_TONES
            .get(self.tints.len() % GROUP_TONES.len())
            .and_then(|name| tone(name))?;
        self.tints.insert(name.to_owned(), tone);
        Some(tone)
    }

    fn prefix(&self) -> String {
        format!("gl-c{}-", self.icons.len())
    }

    fn join(&mut self, member: &str, composite: &str, slot: Option<usize>) {
        self.members.insert(
            member.to_owned(),
            Member {
                composite: composite.to_owned(),
                slot,
            },
        );
    }

    /// A leaf standing in for `container`, drawn as `placed`.
    fn block(&mut self, container: &ContainerSpec, placed: Placed) -> NodeSpec {
        let pad = BACK_PAD * placed.placement.height;
        let placed = placed.pad_back(pad);
        let [fx, fy] = placed.placement.footprint;
        let scale = self.side / CELL;
        let key = format!("compose:{}", container.id);
        self.icons.insert(key.clone(), to_iso_icon(placed));
        NodeSpec {
            id: container.id.clone(),
            label: container.label.clone(),
            shape: NodeShape::Rectangle,
            width: Some(fx * scale),
            height: Some(fy * scale),
            near: container.near.clone(),
            pinned: container.pinned,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle {
                icon: Some(key),
                ..container.style.clone()
            },
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test assertions"
)]
mod tests {
    use super::*;
    use graph_layout_engine::{SourceFormat, parse_graph};

    const CLUSTER: &str = "
cluster: {
  icon: k8s/cluster
  n1: {
    icon: k8s/node
    web: { icon: k8s/pod }
    api: { icon: k8s/pod }
    cm: { icon: k8s/configmap }
    shop: { icon: k8s/deployment; s1: { icon: k8s/pod }; s2: { icon: k8s/pod } }
    web -> api
    api -> cm
  }
  n2: { icon: k8s/node; db: { icon: k8s/pod } }
  svc: { icon: k8s/svc }
  svc -> n1.web
  svc -> n1.shop
  n1.shop.s1 -> n2.db
}
batch: { icon: k8s/deployment; j1: { icon: k8s/pod }; j2: { icon: k8s/pod }; j3: { icon: k8s/pod } }
ns: { icon: k8s/namespace; a: { icon: k8s/pod } }
odd: { icon: k8s/node; inner: { x } }
";

    fn composed() -> Composition {
        let doc = parse_graph(SourceFormat::D2, CLUSTER).unwrap();
        prepare(&doc, &Registry::builtin(), 80.0)
    }

    fn ids(nodes: &[NodeSpec]) -> Vec<&str> {
        nodes.iter().map(|n| n.id.as_str()).collect()
    }

    #[test]
    fn hosts_and_groups_become_blocks_and_other_leaves_move_out() {
        let c = composed();
        let cluster = c.doc.containers.iter().find(|x| x.id == "cluster").unwrap();
        assert_eq!(cluster.containers.len(), 0);
        let mut inside = ids(&cluster.nodes);
        inside.sort_unstable();
        assert_eq!(
            inside,
            ["cluster.n1", "cluster.n1.cm", "cluster.n2", "cluster.svc"]
        );
        let mut root = ids(&c.doc.root_nodes);
        root.sort_unstable();
        assert_eq!(root, ["batch"]);
        // A namespace stays a zone; a host with a non-workload container is left alone.
        let zones: Vec<_> = c.doc.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(zones, ["cluster", "ns", "odd"]);

        let n1 = cluster.nodes.iter().find(|n| n.id == "cluster.n1").unwrap();
        assert_eq!(n1.style.icon.as_deref(), Some("compose:cluster.n1"));
        let icon = &c.icons["compose:cluster.n1"];
        let [fx, fy] = icon.footprint.unwrap();
        let scale = 80.0 / CELL;
        assert!((n1.width.unwrap() - fx * scale).abs() < 1e-9);
        assert!((n1.height.unwrap() - fy * scale).abs() < 1e-9);
        // The leaf pod outside any host keeps its kind's icon.
        assert!(c.icons.contains_key("k8s/pod"));
        assert!(c.icons.contains_key("k8s/configmap"));
    }

    #[test]
    fn members_record_their_slots_in_fill_order() {
        let c = composed();
        let slot = |id: &str| c.members[id].slot;
        assert_eq!(c.members["cluster.n1.web"].composite, "cluster.n1");
        assert_eq!(
            [
                slot("cluster.n1.web"),
                slot("cluster.n1.api"),
                slot("cluster.n1.shop.s1"),
                slot("cluster.n1.shop.s2"),
            ],
            [Some(0), Some(1), Some(2), Some(3)]
        );
        assert_eq!(slot("cluster.n1.shop"), None);
        assert_eq!(c.members["batch.j3"].slot, Some(2));
        assert!(!c.members.contains_key("cluster.n1.cm"));
        assert!(!c.members.contains_key("ns.a"));
    }

    #[test]
    fn edges_end_at_composites_and_internal_ones_are_dropped() {
        let c = composed();
        let ends: Vec<_> = c
            .doc
            .edges
            .iter()
            .map(|e| (e.source.node_id.as_str(), e.target.node_id.as_str()))
            .collect();
        assert!(ends.contains(&("cluster.n1", "cluster.n1.cm")));
        assert!(ends.contains(&("cluster.svc", "cluster.n1")));
        assert!(ends.contains(&("cluster.n1", "cluster.n2")));
        assert_eq!(ends.iter().filter(|e| e.1 == "cluster.n1").count(), 2);
        assert_eq!(c.internal_edges["cluster.n1"].len(), 1);
        let kept: usize =
            c.doc.edges.len() + c.internal_edges.values().map(Vec::len).sum::<usize>();
        let source = parse_graph(SourceFormat::D2, CLUSTER).unwrap();
        assert_eq!(kept, source.edges.len());
    }

    #[test]
    fn group_pods_on_a_host_are_tinted_and_tall_blocks_reserve_floor_behind() {
        let c = composed();
        let n1 = c.icons["compose:cluster.n1"].inline.as_deref().unwrap();
        // Pods of the first group are grape; loose pods keep Kubernetes blue.
        let grape = tone("grape").unwrap();
        let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
        assert!(n1.to_ascii_lowercase().contains(&hex(grape)));
        assert!(
            n1.to_ascii_lowercase()
                .contains(&hex(crate::KUBERNETES_BLUE))
        );
        let plan = c.icons["compose:cluster.n1"].plan.as_deref().unwrap();
        assert!(plan.contains("<g transform=\"translate("));
        // Generated documents never share IDs.
        let prefixes: Vec<_> = c
            .icons
            .values()
            .filter_map(|i| i.inline.as_deref())
            .filter_map(|svg| {
                svg.split("id=\"")
                    .nth(1)?
                    .split('-')
                    .nth(1)
                    .map(str::to_owned)
            })
            .collect();
        let mut unique = prefixes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), prefixes.len(), "{prefixes:?}");
    }
}
