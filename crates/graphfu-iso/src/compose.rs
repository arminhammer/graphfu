//! Combine hosts with their workloads, and replica groups, into single blocks before layout.
use crate::icon::{CELL, Host, Placed, StackIcon, place_host, platform, tone};
use crate::{Icons, Kind, Registry, Role, generate_icons, size_leaves, to_iso_icon};
use graphfu_engine::{
    Change, ContainerSpec, EdgeSpec, EndpointRef, GraphDocument, GridSpec, IconMember, NodeShape,
    NodeSpec, PlateSkin, VisualStyle,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Empty floor reserved behind a composite, as a fraction of its height: a tall block hides
/// the floor behind it, so neighbours and labels keep out of its shadow.
pub const BACK_PAD: f64 = 0.35;

/// Tints for the pods of replica groups on hosts, given out by group name in order of first
/// appearance, so a deployment spread over several hosts has one color.
/// Plate thickness of a level (a host or set drawn under its children), per icon cell.
const PLATE: f64 = 0.1;

/// Plate thickness of a host level, dressed as a chassis, per icon cell.
const CHASSIS_PLATE: f64 = 0.4;

/// Plate color of levels that have no color of their own.
const SLATE: [u8; 3] = [0x64, 0x74, 0x8b];

fn kind_role(ctx: &Context<'_>, style: &VisualStyle) -> Option<Role> {
    ctx.kind(style).map(|k| k.role)
}

/// Nearly square rows for the pods of a set.
fn square_grid(count: usize, side: f64) -> GridSpec {
    let mut columns = 1;
    while columns * columns < count {
        columns += 1;
    }
    GridSpec {
        columns: Some(columns),
        rows: None,
        gap: side * 0.3,
        flow: true,
    }
}

/// `color` mixed toward white by `amount` (0..1).
fn mix(color: [u8; 3], amount: f64) -> [u8; 3] {
    color.map(|c| {
        let c = f64::from(c);
        // In 0..=255 by construction.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "0..=255"
        )]
        let mixed = (c + (255.0 - c) * amount).round() as u8;
        mixed
    })
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

const GROUP_TONES: [&str; 6] = [
    "grape", "emeraude", "carrot", "magenta", "lagoon", "poussin",
];

/// Where a node of the source document went when it was combined into a host block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Member {
    /// ID of the composite block (the host container's ID).
    pub composite: String,
    /// Index of the member's icon among the composite's icons in fill order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<usize>,
}

/// A document rewritten for a spatial layout.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Composition {
    /// The rewritten document: blocks are leaf nodes with their size set, levels are
    /// containers with `style.elevation`.
    pub doc: GraphDocument,
    /// Generated icons by `icon:` key: one per composite (`compose:<id>`), plus, after
    /// [`prepare`], one per kind used by a leaf.
    pub icons: Icons,
    /// Nodes combined into a host block, by their source ID.
    pub members: BTreeMap<String, Member>,
    /// `DaemonSet`s and their pods copied onto every host beside them: source ID to the IDs of
    /// the copies, one per host.
    pub copies: BTreeMap<String, Vec<String>>,
    /// Chassis skins for host levels, by the hosts' `icon:` key.
    pub plates: BTreeMap<String, PlateSkin>,
}

/// Decide what each host and set of the document becomes, from what it holds.
///
/// - **Block**: a host container (`k8s/node`, `ecs/instance`, `aws/ec2`, …) that holds only
///   leaves becomes one block: its workloads (pods, tasks) stand on its shelves in order. Its
///   other leaves (services, config maps, …) move out next to it, keeping their IDs and edges.
/// - **Level**: a host that holds other groupings (a deployment, a daemon set), and every set
///   (`k8s/deployment`, `k8s/daemonset`, …, or a pod that lists its containers), stays a
///   container that the layout places its children in, drawn as a plate under them: it gets
///   `style.elevation` (the plate's thickness) and a fill and stroke, unless the author set them.
///   Hosts are the platform's color; sets get one color per name, so a deployment spread over
///   several nodes reads as one. A set's pods are laid out in a near-square grid.
/// - Any other container stays a floor zone.
///
/// What the shelf is depends on context. When the document has hosts, hosts are the shelves
/// and sets are levels on them. When it has none (a Helm chart, a list of manifests), each
/// set is the shelf instead. A set of pod leaves becomes one block with its pods standing on
/// it. A set holding a pod that lists what runs in it (a pod container: its containers,
/// volumes, mounts) is a level dressed as a chassis, and the pod dissolves into it: its
/// contents stand on the shelf with their edges, and edges to the pod end at the set, with
/// the labels of edges that now run between the same two ends joined into one.
///
/// Only things that are connected to as a whole are combined into a block: a host with an edge
/// to one of its workloads is a level instead, so no edge ever has to reach into a block.
///
/// A set whose kind runs on every host ([`Kind::every_host`], `k8s/daemonset`) is first copied
/// into every host beside it, as `<host>.<name>`, which makes those hosts levels; an edge to it
/// becomes one edge per copy, with IDs `<id>#1`, `<id>#2`, ….
///
/// Blocks are sized from their footprint: one icon cell is `side` px, with [`BACK_PAD`] of
/// empty floor behind them.
#[must_use]
pub fn compose(doc: &GraphDocument, registry: &Registry, side: f64) -> Composition {
    let mut ctx = Context {
        registry,
        side,
        icons: Icons::new(),
        members: BTreeMap::new(),
        tints: BTreeMap::new(),
        copies: BTreeMap::new(),
        plates: BTreeMap::new(),
        host_platforms: host_platforms(doc, registry),
        folded: BTreeMap::new(),
        chassis: BTreeSet::new(),
        connected: doc
            .edges
            .iter()
            .flat_map(|e| [e.source.node_id.clone(), e.target.node_id.clone()])
            .collect(),
    };
    let (root_nodes, containers) = ctx.children(doc.root_nodes.clone(), doc.containers.clone());
    let edges = retarget(&fan_out(&doc.edges, &ctx.copies), &ctx.folded);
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
        plates: ctx.plates,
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

/// The platforms of the hosts of `doc`.
fn host_platforms(doc: &GraphDocument, registry: &Registry) -> BTreeSet<Option<String>> {
    fn walk(
        c: &ContainerSpec,
        host: &dyn Fn(&VisualStyle) -> Option<Option<String>>,
        found: &mut BTreeSet<Option<String>>,
    ) {
        found.extend(host(&c.style));
        found.extend(c.nodes.iter().filter_map(|n| host(&n.style)));
        for child in &c.containers {
            walk(child, host, found);
        }
    }
    let host = |style: &VisualStyle| {
        let kind = style.icon.as_deref().and_then(|key| registry.kind(key))?;
        (kind.role == Role::Host).then_some(kind.platform)
    };
    let mut found = BTreeSet::new();
    found.extend(doc.root_nodes.iter().filter_map(|n| host(&n.style)));
    for container in &doc.containers {
        walk(container, &host, &mut found);
    }
    found
}

/// Edges with endpoints folded into a block moved to the block. Edges that now start and end
/// at the same block are dropped; edges that now run between the same two ends with the same
/// style become one, their labels joined.
fn retarget(edges: &[EdgeSpec], folded: &BTreeMap<String, String>) -> Vec<EdgeSpec> {
    if folded.is_empty() {
        return edges.to_vec();
    }
    let mut out: Vec<EdgeSpec> = Vec::with_capacity(edges.len());
    for edge in edges {
        let source = folded.get(&edge.source.node_id);
        let target = folded.get(&edge.target.node_id);
        if source.is_none() && target.is_none() {
            out.push(edge.clone());
            continue;
        }
        let mut moved = edge.clone();
        if let Some(block) = source {
            moved.source = EndpointRef::node(block.clone());
        }
        if let Some(block) = target {
            moved.target = EndpointRef::node(block.clone());
        }
        if moved.source.node_id == moved.target.node_id {
            continue;
        }
        let same = out.iter_mut().find(|e| {
            e.source == moved.source && e.target == moved.target && e.style == moved.style
        });
        match same {
            Some(existing) => {
                if let Some(label) = moved.label.filter(|l| !l.is_empty()) {
                    let labels = existing.label.get_or_insert_with(String::new);
                    if !labels.split(", ").any(|l| l == label) {
                        if !labels.is_empty() {
                            labels.push_str(", ");
                        }
                        labels.push_str(&label);
                    }
                }
            }
            None => out.push(moved),
        }
    }
    out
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
    plates: BTreeMap<String, PlateSkin>,
    /// IDs edges end at, including copies of them.
    connected: BTreeSet<String>,
    /// Platforms of the document's hosts (`None` for hosts without one). A set is the shelf
    /// unless a host runs its platform; a set without a platform, only when there are no hosts.
    host_platforms: BTreeSet<Option<String>>,
    /// IDs folded away (pods dissolved into their set), to the ID that stands for them.
    folded: BTreeMap<String, String>,
    /// Sets that are the shelf for their pod's contents, dressed as a chassis.
    chassis: BTreeSet<String>,
}

impl Context<'_> {
    /// Compose the containers among a parent's children, bottom-up.
    fn children(
        &mut self,
        mut nodes: Vec<NodeSpec>,
        mut containers: Vec<ContainerSpec>,
    ) -> (Vec<NodeSpec>, Vec<ContainerSpec>) {
        self.copy_to_hosts(&mut nodes, &mut containers);
        // A host with nothing on it is still a chassis with its name on it.
        for node in &mut nodes {
            if let Some(block) = self.bare_host(node) {
                *node = block;
            }
        }
        let mut kept = Vec::with_capacity(containers.len());
        for container in containers {
            let container = self.open_pod(container);
            if let Some((block, hoisted)) = self.collapse(&container) {
                nodes.push(block);
                nodes.extend(hoisted);
            } else {
                let kind = self.kind(&container.style);
                let style = match kind {
                    Some(kind) => self.level(&container, &kind),
                    None => container.style.clone(),
                };
                let (inner_nodes, inner) = self.children(container.nodes, container.containers);
                let grid = container.grid.or_else(|| {
                    let set = kind_role(self, &container.style)
                        .is_some_and(|r| matches!(r, Role::ReplicaGroup | Role::Workload));
                    (set && inner.is_empty() && inner_nodes.len() > 1)
                        .then(|| square_grid(inner_nodes.len(), self.side))
                });
                kept.push(ContainerSpec {
                    nodes: inner_nodes,
                    containers: inner,
                    style,
                    grid,
                    ..container
                });
            }
        }
        (nodes, kept)
    }

    /// The style of a host or set that stays a container: a level, drawn as a plate under its
    /// children. Other containers keep their style.
    /// Without hosts, a set holding a pod that lists what runs in it is the shelf for those
    /// contents: the pod dissolves into the set, which keeps the pod's containers, volumes and
    /// whatever they hold (with their edges), and is dressed as a chassis. Edges to the pod
    /// end at the set.
    fn open_pod(&mut self, mut container: ContainerSpec) -> ContainerSpec {
        let is_set = self
            .kind(&container.style)
            .is_some_and(|k| k.role == Role::ReplicaGroup && self.sets_are_shelves(&k));
        let pods_only = !container.containers.is_empty()
            && container.containers.iter().all(|c| {
                self.kind(&c.style)
                    .is_some_and(|k| k.role == Role::Workload)
            });
        if !is_set || !pods_only {
            return container;
        }
        for pod in std::mem::take(&mut container.containers) {
            self.folded.insert(pod.id.clone(), container.id.clone());
            container.nodes.extend(pod.nodes);
            container.containers.extend(pod.containers);
        }
        self.chassis.insert(container.id.clone());
        container
    }

    fn level(&mut self, container: &ContainerSpec, kind: &Kind) -> VisualStyle {
        let role = if self.chassis.contains(&container.id) {
            Role::Host
        } else {
            kind.role
        };
        let color = match role {
            // A host level is dressed as its machine's chassis, as thick as the plate allows;
            // so is a set that is the shelf for its pod's contents.
            Role::Host => {
                if let Some(key) = &container.style.icon {
                    let (name, accent, badge) = platform(kind.platform.as_deref().unwrap_or(""));
                    self.plates.entry(key.clone()).or_insert_with(|| PlateSkin {
                        top: "#d5dfe4".to_owned(),
                        front: "#354854".to_owned(),
                        side: "#263640".to_owned(),
                        vent: "#121f27".to_owned(),
                        accent: accent.to_owned(),
                        platform: name.to_owned(),
                        badge: badge.to_owned(),
                    });
                }
                return VisualStyle {
                    elevation: container
                        .style
                        .elevation
                        .or(Some(CHASSIS_PLATE * self.side)),
                    ..container.style.clone()
                };
            }
            // Sets get one color per name, so a deployment spread over nodes reads as one.
            Role::ReplicaGroup | Role::Workload => self.tint(&container.label).unwrap_or(SLATE),
            Role::Resource | Role::Network | Role::Storage | Role::Plain | Role::Zone => {
                return container.style.clone();
            }
        };
        let style = &container.style;
        VisualStyle {
            fill: style.fill.clone().or_else(|| Some(hex(mix(color, 0.82)))),
            stroke: style.stroke.clone().or_else(|| Some(hex(color))),
            elevation: style.elevation.or(Some(PLATE * self.side)),
            ..style.clone()
        }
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

    /// Whether a set of `kind` is the shelf for its workloads: no host runs what it runs on.
    /// Hosts of another platform do not count: an EC2 instance does not make an ECS service a
    /// level.
    fn sets_are_shelves(&self, kind: &Kind) -> bool {
        match &kind.platform {
            Some(_) => !self.host_platforms.contains(&kind.platform),
            None => self.host_platforms.is_empty(),
        }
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

    /// The block replacing `container`, and the leaves moved out of it.
    fn collapse(&mut self, container: &ContainerSpec) -> Option<(NodeSpec, Vec<NodeSpec>)> {
        let kind = self.kind(&container.style)?;
        let id = container.id.clone();
        match kind.role {
            Role::Host => {
                // A host holding sets, or connected to one of its workloads, is a level.
                if !container.containers.is_empty()
                    || container
                        .nodes
                        .iter()
                        .filter(|n| self.workload(n, None).is_some())
                        .any(|n| self.connected.contains(&n.id))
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
                let host = Host {
                    kind: kind.platform.unwrap_or_default(),
                    name: container.label.clone(),
                    icons,
                };
                let placed = place_host(&host, &container.label, &self.prefix()).ok()?;
                for (slot, member) in workloads.iter().enumerate() {
                    self.join(&member.id, &id, Some(slot));
                }
                let block = self.block(container, placed, &workloads);
                // The chassis's name plate shows the host's name.
                if let Some(icon) = self.icons.get_mut(&format!("compose:{id}")) {
                    icon.named = !container.label.is_empty();
                }
                Some((block, hoisted))
            }
            Role::ReplicaGroup if self.sets_are_shelves(&kind) => self.shelf(container, &kind),
            Role::ReplicaGroup
            | Role::Workload
            | Role::Resource
            | Role::Network
            | Role::Storage
            | Role::Plain
            | Role::Zone => None,
        }
    }

    /// A set of pod leaves drawn as the shelf its pods stand on, when the document has no
    /// hosts.
    fn shelf(
        &mut self,
        container: &ContainerSpec,
        kind: &Kind,
    ) -> Option<(NodeSpec, Vec<NodeSpec>)> {
        let id = container.id.clone();
        let mut icons = Vec::new();
        let mut workloads: Vec<NodeSpec> = Vec::new();
        let mut hoisted = Vec::new();
        let mut inside = Vec::new();
        if !container.containers.is_empty() {
            return None;
        }
        for node in &container.nodes {
            if let Some(icon) = self.workload(node, None) {
                icons.push(icon);
                inside.push(node.id.clone());
                workloads.push(node.clone());
            } else {
                hoisted.push(node.clone());
            }
        }
        if icons.is_empty() {
            return None;
        }
        let host = Host {
            kind: kind.platform.clone().unwrap_or_default(),
            name: container.label.clone(),
            icons,
        };
        let placed = place_host(&host, &container.label, &self.prefix()).ok()?;
        let members: Vec<&NodeSpec> = workloads.iter().collect();
        for (slot, member) in workloads.iter().enumerate() {
            self.join(&member.id, &id, Some(slot));
        }
        for member in inside {
            if !self.members.contains_key(&member) {
                // What a pod lists stands on the shelf with the pod.
                let slot = self.members.iter().find_map(|(m, info)| {
                    (info.composite == id && member.starts_with(&format!("{m}.")))
                        .then_some(info.slot)
                });
                self.join(&member, &id, slot.flatten());
            }
            self.folded.insert(member, id.clone());
        }
        let block = self.block(container, placed, &members);
        if let Some(icon) = self.icons.get_mut(&format!("compose:{id}")) {
            icon.named = !container.label.is_empty();
        }
        Some((block, hoisted))
    }

    /// The block of a host drawn as a leaf: an empty chassis carrying the host's name.
    fn bare_host(&mut self, node: &NodeSpec) -> Option<NodeSpec> {
        let kind = self.kind(&node.style)?;
        if kind.role != Role::Host || node.label.is_empty() {
            return None;
        }
        let host = Host {
            kind: kind.platform.unwrap_or_default(),
            name: node.label.clone(),
            icons: Vec::new(),
        };
        let placed = place_host(&host, &node.label, &self.prefix()).ok()?;
        let container = ContainerSpec {
            id: node.id.clone(),
            label: node.label.clone(),
            direction: None,
            grid: None,
            near: node.near.clone(),
            pinned: node.pinned,
            style: node.style.clone(),
            nodes: Vec::new(),
            containers: Vec::new(),
        };
        let mut block = self.block(&container, placed, &[]);
        block.ports.clone_from(&node.ports);
        if let Some(icon) = self.icons.get_mut(&format!("compose:{}", node.id)) {
            icon.named = true;
        }
        Some(block)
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
        let mut style = VisualStyle {
            icon: Some(key),
            ..container.style.clone()
        };
        // In a diff, a block whose members differ is a changed block, even if the host is not.
        if matches!(style.change, None | Some(Change::Unchanged))
            && members
                .iter()
                .any(|n| !matches!(n.style.change, None | Some(Change::Unchanged)))
        {
            style.change = Some(Change::Changed);
        }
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
            style,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphfu_engine::{SourceFormat, parse_graph};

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
  n2: { icon: k8s/node; db: { icon: k8s/pod }; cfg: { icon: k8s/configmap } }
  n3: { icon: k8s/node; shop: { icon: k8s/deployment; s3: { icon: k8s/pod } } }
  svc: { icon: k8s/svc }
  svc -> n1
  n1 -> n2
  n2.cfg -> svc
}
batch: { icon: k8s/deployment; j1: { icon: k8s/pod }; j2: { icon: k8s/pod }; j3: { icon: k8s/pod } }
ns: { icon: k8s/namespace; a: { icon: k8s/pod } }
";

    fn composed() -> Composition {
        let doc = parse_graph(SourceFormat::D2, CLUSTER).unwrap();
        prepare(&doc, &Registry::builtin(), 80.0)
    }

    fn ids(nodes: &[NodeSpec]) -> Vec<&str> {
        let mut ids: Vec<_> = nodes.iter().map(|n| n.id.as_str()).collect();
        ids.sort_unstable();
        ids
    }

    fn container<'a>(containers: &'a [ContainerSpec], id: &str) -> &'a ContainerSpec {
        fn find<'a>(containers: &'a [ContainerSpec], id: &str) -> Option<&'a ContainerSpec> {
            containers.iter().find_map(|c| {
                if c.id == id {
                    Some(c)
                } else {
                    find(&c.containers, id)
                }
            })
        }
        find(containers, id).unwrap()
    }

    #[test]
    fn hosts_of_pods_become_blocks_and_their_other_leaves_move_out() {
        let c = composed();
        let cluster = container(&c.doc.containers, "cluster");
        assert_eq!(
            ids(&cluster.nodes),
            ["cluster.n2", "cluster.n2.cfg", "cluster.svc"]
        );
        let n2 = cluster.nodes.iter().find(|n| n.id == "cluster.n2").unwrap();
        assert_eq!(n2.style.icon.as_deref(), Some("compose:cluster.n2"));
        let icon = &c.icons["compose:cluster.n2"];
        let [fx, fy] = icon.footprint.unwrap();
        let scale = 80.0 / CELL;
        assert!((n2.width.unwrap() - fx * scale).abs() < 1e-9);
        assert!((n2.height.unwrap() - fy * scale).abs() < 1e-9);
        assert_eq!(c.members["cluster.n2.db"].composite, "cluster.n2");
        assert_eq!(c.members["cluster.n2.db"].slot, Some(0));
        assert!(!c.members.contains_key("cluster.n2.cfg"));
        let plan = icon.plan.as_deref().unwrap();
        assert!(plan.contains("<g transform=\"translate("));
        // The chassis shows the host's name in both views, so it needs no floor label.
        assert!(icon.named);
        assert!(plan.contains(">n2</text>"));
    }

    #[test]
    fn hosts_holding_sets_and_sets_are_levels_under_their_children() {
        let c = composed();
        let cluster = container(&c.doc.containers, "cluster");
        let levels: Vec<_> = cluster.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(levels, ["cluster.n1", "cluster.n3"]);
        let n1 = container(&c.doc.containers, "cluster.n1");
        // Everything stays where the author put it, the config map too.
        assert_eq!(
            ids(&n1.nodes),
            ["cluster.n1.api", "cluster.n1.cm", "cluster.n1.web"]
        );
        // A host level is dressed as its chassis.
        assert_eq!(n1.style.elevation, Some(CHASSIS_PLATE * 80.0));
        assert_eq!(n1.style.fill, None);
        let skin = &c.plates["k8s/node"];
        assert_eq!(skin.platform, "Kubernetes");
        let shop = container(&c.doc.containers, "cluster.n1.shop");
        assert!(shop.style.elevation.is_some());
        assert_eq!(shop.grid.as_ref().unwrap().columns, Some(2));
        let batch = container(&c.doc.containers, "batch");
        assert_eq!(batch.grid.as_ref().unwrap().columns, Some(2));
        // One color per set name, the same on every node.
        let n3 = container(&c.doc.containers, "cluster.n3.shop");
        assert_eq!(n3.style.stroke, shop.style.stroke);
        assert_ne!(batch.style.stroke, shop.style.stroke);
        assert!(n3.grid.is_none());
        // A namespace stays a plain zone.
        let ns = container(&c.doc.containers, "ns");
        assert_eq!(ns.style.elevation, None);
        assert!(c.members.keys().all(|id| id.starts_with("cluster.n2.")));
        assert!(c.icons.contains_key("k8s/pod"));
    }

    #[test]
    fn edges_are_kept_as_they_are() {
        let c = composed();
        let source = parse_graph(SourceFormat::D2, CLUSTER).unwrap();
        assert_eq!(c.doc.edges, source.edges);
    }

    #[test]
    fn hosts_connected_to_one_of_their_pods_are_levels() {
        let source = "
c: {
  n1: { icon: k8s/node; web: { icon: k8s/pod }; api: { icon: k8s/pod } }
  n3: { icon: k8s/node; q: { icon: k8s/pod }; cm: { icon: k8s/configmap } }
  svc: { icon: k8s/svc }
  svc -> n1.web
  svc -> n3.cm
}
";
        let doc = parse_graph(SourceFormat::D2, source).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
        let zone = &c.doc.containers[0];
        let levels: Vec<_> = zone.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(levels, ["c.n1"]);
        assert!(zone.containers[0].style.elevation.is_some());
        // A connected leaf moved out of a host does not keep the host from being combined.
        assert_eq!(ids(&zone.nodes), ["c.n3", "c.n3.cm", "c.svc"]);
        assert_eq!(c.doc.edges, doc.edges);
        assert!(!c.members.contains_key("c.n1.web"));
    }

    #[test]
    fn hosts_with_nothing_on_them_carry_their_name_on_the_chassis() {
        let source =
            "web: { icon: k8s/pod }\nspare: \"spare node\" { icon: k8s/node }\nweb -> spare\n";
        let doc = parse_graph(SourceFormat::D2, source).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
        let spare = c.doc.root_nodes.iter().find(|n| n.id == "spare").unwrap();
        assert_eq!(spare.style.icon.as_deref(), Some("compose:spare"));
        let icon = &c.icons["compose:spare"];
        assert!(icon.named);
        assert!(icon.plan.as_deref().unwrap().contains(">spare node</text>"));
        assert!(icon.inline.as_deref().unwrap().contains("spare node"));
        assert!(!c.icons.contains_key("k8s/node"));
        assert_eq!(c.doc.edges, doc.edges);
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
        // Each host now holds a set, so it is a level with the set on it.
        let zone = &c.doc.containers[0];
        let hosts: Vec<_> = zone.containers.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(hosts, ["c.n1", "c.n2"]);
        assert_eq!(ids(&zone.nodes), ["c.sink"]);
        let n2 = container(&c.doc.containers, "c.n2");
        assert_eq!(ids(&n2.nodes), ["c.n2.probe"]);
        assert_eq!(
            ids(&container(&c.doc.containers, "c.n2.logs").nodes),
            ["c.n2.logs.agent"]
        );
        assert_eq!(c.doc.edges, doc.edges);

        // An edge to a daemon set becomes one edge per copy.
        let doc = parse_graph(SourceFormat::D2, &source("logs -> sink")).unwrap();
        let c = prepare(&doc, &Registry::builtin(), 80.0);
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
    fn generated_documents_never_share_ids() {
        let c = composed();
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
