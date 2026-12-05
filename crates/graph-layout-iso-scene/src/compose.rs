//! Combine hosts with their workloads, and replica groups, into single blocks before layout.
use crate::{Icons, Kind, Registry, Role, generate_icons, size_leaves, to_iso_icon};
use graph_layout_engine::{
    ContainerSpec, EdgeSpec, GraphDocument, IconMember, NodeShape, NodeSpec, VisualStyle,
};
use graph_layout_iso_icon::{CELL, Host, Placed, StackIcon, place_host, place_stack, tone};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
    /// `DaemonSet`s and their pods copied onto every host beside them: source ID to the IDs of
    /// the copies, one per host.
    pub copies: BTreeMap<String, Vec<String>>,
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
/// Only things that are connected to as a whole are combined: a host or group is left as it is
/// when an edge touches anything that would end up inside its block (a pod, or a replica group
/// on a host). Edges may end at the host or group itself, and at the leaves moved out of a
/// host. So no edge ever has to reach into a block.
///
/// A replica group whose kind runs on every host ([`Kind::every_host`], `k8s/daemonset`) is
/// first copied into every host beside it, as `<host>.<name>`; an edge to it becomes one edge
/// per copy, with IDs `<id>#1`, `<id>#2`, ….
///
/// Composites are sized from their footprint: one icon cell is `side` px, with [`BACK_PAD`]
/// of empty floor behind them.
#[must_use]
pub fn compose(doc: &GraphDocument, registry: &Registry, side: f64) -> Composition {
    let mut ctx = Context {
        registry,
        side,
        icons: Icons::new(),
        members: BTreeMap::new(),
        tints: BTreeMap::new(),
        copies: BTreeMap::new(),
        connected: doc
            .edges
            .iter()
            .flat_map(|e| [e.source.node_id.clone(), e.target.node_id.clone()])
            .collect(),
    };
    let (root_nodes, containers) = ctx.children(doc.root_nodes.clone(), doc.containers.clone());
    let edges = fan_out(&doc.edges, &ctx.copies);
    Composition {
        doc: GraphDocument {
            root_nodes,
            containers,
            edges,
            ..doc.clone()
        },
        icons: ctx.icons,
        members: ctx.members,
        copies: ctx.copies,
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

/// One edge per copy of a copied endpoint, paired in host order.
fn fan_out(edges: &[EdgeSpec], copies: &BTreeMap<String, Vec<String>>) -> Vec<EdgeSpec> {
    let mut out = Vec::with_capacity(edges.len());
    for edge in edges {
        let source = copies.get(&edge.source.node_id);
        let target = copies.get(&edge.target.node_id);
        if source.is_none() && target.is_none() {
            out.push(edge.clone());
            continue;
        }
        let n = source.map_or(1, Vec::len).max(target.map_or(1, Vec::len));
        let pick = |list: Option<&Vec<String>>, i: usize, own: &str| {
            list.and_then(|l| l.get(i % l.len().max(1)))
                .map_or_else(|| own.to_owned(), Clone::clone)
        };
        for i in 0..n {
            let mut copy = edge.clone();
            copy.id = format!("{}#{}", edge.id, i + 1);
            copy.source.node_id = pick(source, i, &edge.source.node_id);
            copy.target.node_id = pick(target, i, &edge.target.node_id);
            out.push(copy);
        }
    }
    out
}

/// The last segment of a hierarchical ID.
fn local_name(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id)
}

struct Context<'a> {
    registry: &'a Registry,
    side: f64,
    icons: Icons,
    members: BTreeMap<String, Member>,
    tints: BTreeMap<String, [u8; 3]>,
    copies: BTreeMap<String, Vec<String>>,
    /// IDs edges end at, including copies of them.
    connected: BTreeSet<String>,
}

impl Context<'_> {
    /// Compose the containers among a parent's children, bottom-up.
    fn children(
        &mut self,
        mut nodes: Vec<NodeSpec>,
        mut containers: Vec<ContainerSpec>,
    ) -> (Vec<NodeSpec>, Vec<ContainerSpec>) {
        self.copy_to_hosts(&mut nodes, &mut containers);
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

    /// Copy the replica groups that run on every host into each host container among the same
    /// children, and drop the originals.
    fn copy_to_hosts(&mut self, nodes: &mut Vec<NodeSpec>, containers: &mut Vec<ContainerSpec>) {
        let role =
            |ctx: &Self, style: &VisualStyle| ctx.kind(style).map(|k| (k.role, k.every_host));
        let every = |ctx: &Self, style: &VisualStyle| {
            role(ctx, style).is_some_and(|(r, every)| every && r == Role::ReplicaGroup)
        };
        if !nodes.iter().any(|n| every(self, &n.style))
            && !containers.iter().any(|c| every(self, &c.style))
        {
            return;
        }
        // Hosts drawn as leaves (no workloads of their own) become containers for the copies.
        let is_host = |ctx: &Self, style: &VisualStyle| {
            role(ctx, style).is_some_and(|(r, _)| r == Role::Host)
        };
        let mut i = 0;
        while i < nodes.len() {
            if nodes.get(i).is_some_and(|n| is_host(self, &n.style)) {
                let host = nodes.remove(i);
                containers.push(ContainerSpec {
                    id: host.id,
                    label: host.label,
                    direction: None,
                    grid: None,
                    near: host.near,
                    pinned: host.pinned,
                    style: host.style,
                    nodes: Vec::new(),
                    containers: Vec::new(),
                });
            } else {
                i += 1;
            }
        }
        let hosts: Vec<bool> = containers.iter().map(|c| is_host(self, &c.style)).collect();
        if !hosts.contains(&true) {
            return;
        }
        let set_flags: Vec<bool> = containers
            .iter()
            .map(|c| every(self, &c.style) && c.containers.is_empty())
            .collect();
        let leaf_flags: Vec<bool> = nodes.iter().map(|n| every(self, &n.style)).collect();
        if !set_flags.contains(&true) && !leaf_flags.contains(&true) {
            return;
        }
        let sets: Vec<ContainerSpec> = containers
            .iter()
            .zip(&set_flags)
            .filter(|(_, set)| **set)
            .map(|(c, _)| c.clone())
            .collect();
        let leaves: Vec<NodeSpec> = nodes
            .iter()
            .zip(&leaf_flags)
            .filter(|(_, set)| **set)
            .map(|(n, _)| n.clone())
            .collect();
        let mut kept = Vec::with_capacity(containers.len());
        for (container, (host, set)) in containers.drain(..).zip(hosts.into_iter().zip(set_flags)) {
            if set {
                continue;
            }
            let mut container = container;
            if host {
                for set in &sets {
                    let group = format!("{}.{}", container.id, local_name(&set.id));
                    self.copy(&set.id, &group);
                    let pods = set
                        .nodes
                        .iter()
                        .map(|pod| {
                            let id = format!("{group}.{}", local_name(&pod.id));
                            self.copy(&pod.id, &id);
                            NodeSpec { id, ..pod.clone() }
                        })
                        .collect();
                    container.containers.push(ContainerSpec {
                        id: group,
                        nodes: pods,
                        containers: Vec::new(),
                        ..set.clone()
                    });
                }
                for leaf in &leaves {
                    let id = format!("{}.{}", container.id, local_name(&leaf.id));
                    self.copy(&leaf.id, &id);
                    container.nodes.push(NodeSpec { id, ..leaf.clone() });
                }
            }
            kept.push(container);
        }
        *containers = kept;
        let mut flags = leaf_flags.into_iter();
        nodes.retain(|_| !flags.next().unwrap_or(false));
    }

    fn copy(&mut self, source: &str, copy: &str) {
        if self.connected.contains(source) {
            self.connected.insert(copy.to_owned());
        }
        self.copies
            .entry(source.to_owned())
            .or_default()
            .push(copy.to_owned());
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
                if container
                    .nodes
                    .iter()
                    .any(|n| self.connected.contains(&n.id))
                {
                    return None;
                }
                let icons = self.group(container, None)?;
                let placed = place_stack(&icons, &container.label, &self.prefix()).ok()?;
                let members: Vec<&NodeSpec> = container.nodes.iter().collect();
                for (slot, node) in members.iter().enumerate() {
                    self.join(&node.id, &id, Some(slot));
                }
                Some((self.block(container, placed, &members), Vec::new()))
            }
            Role::Host => {
                let inside = container.containers.iter().flat_map(|group| {
                    std::iter::once(&group.id).chain(group.nodes.iter().map(|n| &n.id))
                });
                if inside
                    .chain(
                        container
                            .nodes
                            .iter()
                            .filter(|n| self.workload(n, None).is_some())
                            .map(|n| &n.id),
                    )
                    .any(|id| self.connected.contains(id))
                {
                    return None;
                }
                let mut icons = Vec::new();
                let mut workloads = Vec::new();
                let mut hoisted = Vec::new();
                for node in &container.nodes {
                    if let Some(icon) = self.workload(node, None) {
                        icons.push(icon);
                        workloads.push(node);
                    } else {
                        hoisted.push(node.clone());
                    }
                }
                for group in &container.containers {
                    let tint = self.tint(&group.label);
                    icons.extend(self.group(group, tint)?);
                    workloads.extend(group.nodes.iter());
                }
                let host = Host {
                    kind: kind.platform.unwrap_or_default(),
                    name: container.label.clone(),
                    icons,
                };
                let placed = place_host(&host, &container.label, &self.prefix()).ok()?;
                for (slot, member) in workloads.iter().enumerate() {
                    self.join(&member.id, &id, Some(slot));
                }
                for group in &container.containers {
                    self.join(&group.id, &id, None);
                }
                Some((self.block(container, placed, &workloads), hoisted))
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

    /// A leaf standing in for `container`, drawn as `placed`, whose slots hold `members` in
    /// order.
    fn block(
        &mut self,
        container: &ContainerSpec,
        placed: Placed,
        members: &[&NodeSpec],
    ) -> NodeSpec {
        let pad = BACK_PAD * placed.placement.height;
        let placed = placed.pad_back(pad);
        let [fx, fy] = placed.placement.footprint;
        let scale = self.side / CELL;
        let key = format!("compose:{}", container.id);
        let slots = placed.placement.slots.clone();
        let mut icon = to_iso_icon(placed);
        icon.members = slots
            .iter()
            .zip(members)
            .map(|(slot, node)| IconMember {
                id: node.id.clone(),
                label: node.label.clone(),
                x: slot.x,
                y: slot.y,
                width: slot.width,
                depth: slot.depth,
                z: slot.z,
                height: slot.height,
            })
            .collect();
        self.icons.insert(key.clone(), icon);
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
  }
  n2: { icon: k8s/node; db: { icon: k8s/pod } }
  svc: { icon: k8s/svc }
  svc -> n1
  n1 -> n2
  n1.cm -> svc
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
    fn edges_are_kept_as_they_are() {
        let c = composed();
        let source = parse_graph(SourceFormat::D2, CLUSTER).unwrap();
        assert_eq!(c.doc.edges, source.edges);
    }

    #[test]
    fn hosts_and_groups_connected_inside_stay_zones() {
        let source = "
c: {
  n1: { icon: k8s/node; web: { icon: k8s/pod }; api: { icon: k8s/pod } }
  n2: { icon: k8s/node; d: { icon: k8s/deployment; p: { icon: k8s/pod } } }
  n3: { icon: k8s/node; q: { icon: k8s/pod }; cm: { icon: k8s/configmap } }
  jobs: { icon: k8s/cronjob; j1: { icon: k8s/pod }; j2: { icon: k8s/pod } }
  svc: { icon: k8s/svc }
  svc -> n1.web
  svc -> n2.d
  svc -> jobs.j2
  svc -> n3.cm
}
";
        let doc = parse_graph(SourceFormat::D2, source).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
        let zone = &c.doc.containers[0];
        let zones: Vec<_> = zone.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(zones, ["c.n1", "c.n2", "c.jobs"]);
        // A connected leaf moved out of a host does not keep the host from being combined.
        assert!(zone.nodes.iter().any(|n| n.id == "c.n3"));
        assert!(zone.nodes.iter().any(|n| n.id == "c.n3.cm"));
        assert_eq!(c.doc.edges, doc.edges);
        // The pods of hosts left as zones still get their own icons.
        assert!(c.icons.contains_key("k8s/pod"));
        assert!(!c.members.contains_key("c.n1.web"));
    }

    #[test]
    fn daemonsets_put_one_copy_on_every_host_beside_them() {
        let source = |edge: &str| {
            format!(
                "c: {{
  n1: {{ icon: k8s/node; web: {{ icon: k8s/pod }} }}
  n2: {{ icon: k8s/node }}
  logs: {{ icon: k8s/daemonset; agent: {{ icon: k8s/pod }} }}
  probe: {{ icon: k8s/daemonset }}
  sink: {{ icon: k8s/svc }}
  n1 -> sink
  {edge}
}}"
            )
        };
        let doc = parse_graph(SourceFormat::D2, &source("")).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
        assert_eq!(
            c.copies["c.logs.agent"],
            ["c.n1.logs.agent", "c.n2.logs.agent"]
        );
        assert_eq!(c.copies["c.probe"], ["c.n1.probe", "c.n2.probe"]);
        assert_eq!(c.members["c.n1.logs.agent"].composite, "c.n1");
        // n2: the probe (a leaf, so a workload of the host) first, then the agent's group.
        assert_eq!(c.members["c.n2.logs.agent"].slot, Some(1));
        let zone = &c.doc.containers[0];
        let mut ids: Vec<_> = zone.nodes.iter().map(|n| n.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["c.n1", "c.n2", "c.sink"]);
        assert_eq!(c.doc.edges, doc.edges);

        // Connected to, a daemon set's copies are inside the hosts, so the hosts stay zones and
        // the edge becomes one edge per copy.
        let doc = parse_graph(SourceFormat::D2, &source("logs -> sink")).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
        let zone = &c.doc.containers[0];
        let hosts: Vec<_> = zone.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(hosts, ["c.n1", "c.n2"]);
        let fanned: Vec<_> = c
            .doc
            .edges
            .iter()
            .filter(|e| e.id.contains('#'))
            .map(|e| e.source.node_id.as_str())
            .collect();
        assert_eq!(fanned, ["c.n1.logs", "c.n2.logs"]);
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
