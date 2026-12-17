//! A [`Model`] drawn as a compound graph.
//!
//! - Every stack is a container. A VPC is a container in its stack and its subnets are
//!   containers in the VPC; whatever runs in exactly one subnet stands in it, and what spans
//!   several (a load balancer, a fleet, a function in a VPC) stands in the VPC.
//! - By default every CDK construct that made several resources is a container too, in the VPC
//!   or stack where its resources stand.
//! - A resource that others belong to (a REST API with its methods, a load balancer with its
//!   listeners, a cluster with its services) is a container holding them. An ECS service holds
//!   its task, and the task its containers.
//! - Every other resource is a node. Route tables, associations, permissions, policies,
//!   security group rules, subscriptions and event source mappings are not nodes: they are the
//!   edges they stand for.
//! - Addresses and exports outside the stacks are dashed nodes in an `outside the stacks`
//!   group.
//! - Relations are edges from who acts or uses to what is used or acted on.

use std::collections::{BTreeMap, BTreeSet};

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, GridSpec,
    NodeShape, NodeSpec, VisualStyle,
};

use crate::input::cfn::catalog;
use crate::input::cfn::model::{
    Endpoint, Home, Model, Outside, Relation, RelationKind, ResourceKey,
};
use crate::input::cfn::template::Resource;

/// How the resources of a stack are grouped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Grouping {
    /// Only the network (VPCs and subnets) and what belongs together (APIs, load balancers,
    /// tasks) group resources.
    Stack,
    /// Also one container per CDK construct that made several resources, in templates synthesized
    /// by the CDK.
    #[default]
    Construct,
}

/// Options for [`to_document`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct GraphOptions {
    /// How the resources of a stack are grouped.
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
    /// The container of every resource that others belong to: where its members are. The
    /// resource itself stands on that floor (except a service, which is the container).
    pub floors: BTreeMap<ResourceKey, String>,
    /// The relations each edge draws, by edge ID: relations between the same two ends are one
    /// edge, their labels joined.
    pub edges: BTreeMap<String, Vec<Relation>>,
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

const OUTSIDE_ID: &str = "outside";

/// The kind of a resource as words: `Lambda function` for `AWS::Lambda::Function`.
#[must_use]
pub fn kind_label(kind: &str) -> String {
    catalog::kind_label(kind)
}

/// The CDK construct path of `resource` without the trailing `Resource` or `Default` every L1
/// resource ends with, and without the stack: `ASG/ASG`, `VPC/PublicSubnet1/Subnet`.
fn construct_path(resource: &Resource) -> Option<String> {
    let path = resource.cdk_path()?;
    let mut segments: Vec<&str> = path.split('/').collect();
    while segments.len() > 2
        && segments
            .last()
            .is_some_and(|s| matches!(*s, "Resource" | "Default"))
    {
        segments.pop();
    }
    Some(segments.join("/"))
}

/// What a resource is called: the CDK construct path below `prefix` (the construct it is drawn
/// in, or its stack); the logical ID in templates that do not come from the CDK.
#[must_use]
pub fn display_name(resource: &Resource, prefix: Option<&str>) -> String {
    let Some(path) = construct_path(resource) else {
        return resource.id.clone();
    };
    let below = |prefix: &str| {
        path.strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|rest| !rest.is_empty())
            .map(str::to_owned)
    };
    prefix
        .and_then(below)
        .or_else(|| path.split_once('/').map(|(_, rest)| rest.to_owned()))
        .unwrap_or(path)
}

/// The path of the construct a resource that holds others stands for: what resources made in it
/// have in front of their own names.
fn container_prefix(resource: &Resource) -> Option<String> {
    construct_path(resource)
}

/// A line of what matters about a resource, where there is one.
fn detail(resource: &Resource) -> Option<String> {
    let text = match resource.kind.as_str() {
        "AWS::Lambda::Function" => resource.str_property("/Runtime")?.to_owned(),
        "AWS::EC2::Instance" | "AWS::RDS::DBInstance" | "AWS::Neptune::DBInstance" => resource
            .str_property("/InstanceType")
            .or_else(|| resource.str_property("/DBInstanceClass"))?
            .to_owned(),
        "AWS::EC2::VPC" | "AWS::EC2::Subnet" => resource.str_property("/CidrBlock")?.to_owned(),
        "AWS::SQS::Queue" if resource.property("/FifoQueue").is_some() => "fifo".to_owned(),
        "AWS::DynamoDB::Table" => resource.str_property("/BillingMode")?.to_lowercase(),
        "AWS::ECS::Service" => {
            let count = resource.property("/DesiredCount")?.as_u64()?;
            let launch = resource.str_property("/LaunchType").unwrap_or("");
            format!("×{count} {}", launch.to_lowercase())
                .trim()
                .to_owned()
        }
        _ => return None,
    };
    Some(text).filter(|t| !t.is_empty())
}

fn style(kind: &str) -> VisualStyle {
    let palette = catalog::palette(kind);
    VisualStyle {
        fill: Some(palette.fill.to_owned()),
        stroke: Some(palette.stroke.to_owned()),
        icon: catalog::icon(kind).map(str::to_owned),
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

/// Where a container is: indices from the top-level groups down.
type Path = Vec<usize>;

struct Builder<'a> {
    model: &'a Model,
    options: &'a GraphOptions,
    ids: BTreeMap<Endpoint, String>,
    used: BTreeSet<String>,
    groups: Vec<ContainerSpec>,
    /// Where each container resource is.
    paths: BTreeMap<ResourceKey, Path>,
    /// The CDK path prefix of what each container stands for, to name what it holds.
    prefixes: BTreeMap<Path, String>,
}

impl Builder<'_> {
    /// A fresh ID under `parent` for `local`.
    fn fresh(&mut self, parent: &str, local: &str) -> String {
        let base = if parent.is_empty() {
            segment(local)
        } else {
            format!("{parent}.{}", segment(local))
        };
        let mut id = base.clone();
        let mut n = 2_usize;
        while self.used.contains(&id) {
            id = format!("{base}-{n}");
            n = n.saturating_add(1);
        }
        self.used.insert(id.clone());
        id
    }

    fn at(&mut self, path: &[usize]) -> Option<&mut ContainerSpec> {
        let (first, rest) = path.split_first()?;
        let mut container = self.groups.get_mut(*first)?;
        for index in rest {
            container = container.containers.get_mut(*index)?;
        }
        Some(container)
    }

    fn container_id(&self, path: &[usize]) -> Option<String> {
        let (first, rest) = path.split_first()?;
        let mut container = self.groups.get(*first)?;
        for index in rest {
            container = container.containers.get(*index)?;
        }
        Some(container.id.clone())
    }

    fn id_at(&mut self, path: &[usize]) -> String {
        self.at(path).map_or_default(|c| c.id.clone())
    }

    /// The index of the top-level group of `stack`, creating it.
    fn stack(&mut self, stack: &str) -> Path {
        let id = format!("stack-{}", segment(stack));
        if let Some(index) = self.groups.iter().position(|g| g.id == id) {
            return vec![index];
        }
        self.used.insert(id.clone());
        self.ids
            .insert(Endpoint::Stack(stack.to_owned()), id.clone());
        self.groups.push(container(
            id,
            format!("stack {stack}"),
            VisualStyle {
                icon: Some("aws/stack".to_owned()),
                ..VisualStyle::default()
            },
        ));
        let path = vec![self.groups.len().saturating_sub(1)];
        self.prefixes.insert(path.clone(), stack.to_owned());
        path
    }

    /// The container `local` under `parent`, created with `make` when there is none.
    fn child(
        &mut self,
        parent: &[usize],
        local: &str,
        make: impl FnOnce(String) -> ContainerSpec,
    ) -> Path {
        let parent_id = self.id_at(parent);
        let wanted = if parent_id.is_empty() {
            segment(local)
        } else {
            format!("{parent_id}.{}", segment(local))
        };
        let existing = self
            .at(parent)
            .and_then(|p| p.containers.iter().position(|c| c.id == wanted));
        let index = if let Some(index) = existing {
            index
        } else {
            let id = self.fresh(&parent_id, local);
            let spec = make(id);
            let Some(parent) = self.at(parent) else {
                return parent.to_vec();
            };
            parent.containers.push(spec);
            parent.containers.len().saturating_sub(1)
        };
        let mut path = parent.to_vec();
        path.push(index);
        path
    }

    /// The container of a VPC or subnet resource, creating it where it stands.
    fn zone(&mut self, key: &ResourceKey) -> Path {
        if let Some(path) = self.paths.get(key) {
            return path.clone();
        }
        let Some(resource) = self.model.resource(key) else {
            return self.stack(&key.stack);
        };
        let parent = if catalog::is_subnet(&resource.kind) {
            match self.model.homes.get(key).and_then(|h| h.vpc.clone()) {
                Some(vpc) => self.zone(&vpc),
                None => self.stack(&key.stack),
            }
        } else {
            self.stack(&key.stack)
        };
        let (icon, word) = if catalog::is_subnet(&resource.kind) {
            ("aws/subnet", "subnet")
        } else {
            ("aws/vpc", "VPC")
        };
        let prefix = self.prefixes.get(&parent).cloned();
        let mut name = display_name(resource, prefix.as_deref());
        if catalog::is_subnet(&resource.kind) {
            // `PublicSubnet1/Subnet` is the subnet `PublicSubnet1`.
            if let Some(stem) = name.strip_suffix("/Subnet") {
                name = stem.to_owned();
            }
        }
        let name = if name.eq_ignore_ascii_case(word) {
            String::new()
        } else {
            format!(" {name}")
        };
        let label = detail(resource).map_or_else(
            || format!("{word}{name}"),
            |cidr| format!("{word}{name}\n{cidr}"),
        );
        let local = format!("{}-{}", word.to_lowercase(), key.id);
        let path = self.child(&parent, &local, |id| {
            container(
                id,
                label,
                VisualStyle {
                    icon: Some(icon.to_owned()),
                    ..VisualStyle::default()
                },
            )
        });
        let id = self.id_at(&path);
        self.ids.insert(Endpoint::Resource(key.clone()), id);
        self.paths.insert(key.clone(), path.clone());
        if let Some(prefix) = container_prefix(resource) {
            let prefix = prefix
                .strip_suffix("/Subnet")
                .map_or_else(|| prefix.clone(), str::to_owned);
            self.prefixes.insert(path.clone(), prefix);
        }
        path
    }

    /// The container a root resource at `home` goes in.
    fn parent(&mut self, key: &ResourceKey, home: &Home) -> Path {
        let mut path = match (&home.subnet, &home.vpc) {
            (Some(subnet), _) => self.zone(subnet),
            (None, Some(vpc)) => self.zone(vpc),
            (None, None) => self.stack(&key.stack),
        };
        if self.options.grouping == Grouping::Construct
            && let Some(component) = &home.component
        {
            let label = component.clone();
            let before = path.clone();
            path = self.child(&path, &format!("c-{component}"), |id| {
                container(id, label, VisualStyle::default())
            });
            if let Some(stack) = self.prefixes.get(&before).and_then(|p| p.split('/').next()) {
                let prefix = format!("{stack}/{component}");
                self.prefixes.insert(path.clone(), prefix);
            }
        }
        path
    }

    fn add_resource(&mut self, key: &ResourceKey, resource: &Resource) {
        let model = self.model;
        if model.folded.contains_key(key) {
            return;
        }
        if catalog::is_vpc(&resource.kind) || catalog::is_subnet(&resource.kind) {
            self.zone(key);
            return;
        }
        let parent = if let Some(owner) = model.parents.get(key) {
            let Some(path) = self.paths.get(owner) else {
                return;
            };
            path.clone()
        } else {
            let home = model.homes.get(key).cloned().unwrap_or_default();
            self.parent(key, &home)
        };
        let prefix = self.prefixes.get(&parent).cloned();
        let parent_id = self.id_at(&parent);
        let id = self.fresh(&parent_id, &resource.id);
        self.ids.insert(Endpoint::Resource(key.clone()), id.clone());
        let name = display_name(resource, prefix.as_deref());
        let style = style(&resource.kind);
        let palette = catalog::palette(&resource.kind);
        let label = |extra: Option<String>| {
            let mut label = format!("{}\n{name}", kind_label(&resource.kind));
            if let Some(extra) = extra {
                label.push('\n');
                label.push_str(&extra);
            }
            label
        };
        if let Some(task) = model.tasks.get(key) {
            self.add_task(key, resource, task, &parent, &id, &name);
            return;
        }
        if model.has_members(key) {
            // A service is a set: a container its task stands in. Any other owner is a node
            // standing on the floor of the container that holds what belongs to it.
            let (spec, own) = if resource.kind == "AWS::ECS::Service" {
                (container(id, label(detail(resource)), style), None)
            } else {
                let floor = self.fresh(&parent_id, &format!("{}-members", resource.id));
                let own_id = self.fresh(&floor, &resource.id);
                self.ids
                    .insert(Endpoint::Resource(key.clone()), own_id.clone());
                let own = node(own_id, label(detail(resource)), palette.shape, style);
                (
                    container(floor, name.clone(), VisualStyle::default()),
                    Some(own),
                )
            };
            let Some(holder) = self.at(&parent) else {
                return;
            };
            let mut spec = spec;
            spec.nodes.extend(own);
            holder.containers.push(spec);
            let index = holder.containers.len().saturating_sub(1);
            let mut path = parent;
            path.push(index);
            if let Some(prefix) = container_prefix(resource) {
                self.prefixes.insert(path.clone(), prefix);
            }
            self.paths.insert(key.clone(), path);
            return;
        }
        if let Some(holder) = self.at(&parent) {
            holder
                .nodes
                .push(node(id, label(detail(resource)), palette.shape, style));
        }
    }

    /// An ECS task definition: a container of the task's containers, in its service when it has
    /// one.
    fn add_task(
        &mut self,
        key: &ResourceKey,
        resource: &Resource,
        task: &crate::input::cfn::model::Task,
        parent: &[usize],
        id: &str,
        name: &str,
    ) {
        let in_service = self.model.parents.contains_key(key);
        let label = if in_service {
            "task".to_owned()
        } else {
            format!("{}\n{name}", kind_label(&resource.kind))
        };
        let mut spec = container(id.to_owned(), label, style(&resource.kind));
        for def in &task.containers {
            let child = self.fresh(id, &format!("c-{}", def.name));
            self.ids.insert(
                Endpoint::Container(key.clone(), def.name.clone()),
                child.clone(),
            );
            let image = def.image.rsplit('/').next().unwrap_or(&def.image);
            spec.nodes.push(node(
                child,
                format!("{}\n{image}", def.name),
                NodeShape::Rectangle,
                VisualStyle {
                    fill: Some("#ffffff".to_owned()),
                    stroke: Some("#ed7100".to_owned()),
                    ..VisualStyle::default()
                },
            ));
        }
        for volume in &task.volumes {
            let child = self.fresh(id, &format!("v-{volume}"));
            spec.nodes.push(node(
                child,
                format!("{volume}\nvolume"),
                NodeShape::Cylinder,
                VisualStyle {
                    fill: Some("#e8f5e9".to_owned()),
                    stroke: Some("#3f8624".to_owned()),
                    icon: Some("k8s/volume-emptydir".to_owned()),
                    ..VisualStyle::default()
                },
            ));
        }
        let Some(holder) = self.at(parent) else {
            return;
        };
        holder.containers.push(spec);
        let index = holder.containers.len().saturating_sub(1);
        let mut path = parent.to_vec();
        path.push(index);
        self.paths.insert(key.clone(), path);
    }

    /// The node of something outside the stacks, creating it.
    fn outside(&mut self, outside: &Outside) -> String {
        let endpoint = Endpoint::Outside(outside.clone());
        if let Some(id) = self.ids.get(&endpoint) {
            return id.clone();
        }
        if !self.groups.iter().any(|g| g.id == OUTSIDE_ID) {
            self.used.insert(OUTSIDE_ID.to_owned());
            self.groups.push(container(
                OUTSIDE_ID.to_owned(),
                "outside the stacks".to_owned(),
                VisualStyle::default(),
            ));
        }
        let id = self.fresh(OUTSIDE_ID, &format!("{}-{}", outside.kind, outside.name));
        self.ids.insert(endpoint, id.clone());
        let (shape, icon, label) = match outside.kind.as_str() {
            "Anywhere" => (NodeShape::Cloud, "k8s/anywhere", "Internet".to_owned()),
            "CIDR" => (
                NodeShape::Cloud,
                "k8s/outside",
                format!("Address block\n{}", outside.name),
            ),
            _ => (
                NodeShape::Cloud,
                "k8s/outside",
                format!("{}\n{}", outside.kind, outside.name),
            ),
        };
        let style = VisualStyle {
            icon: Some(icon.to_owned()),
            fill: Some("#ffffff".to_owned()),
            stroke: Some("#757575".to_owned()),
            stroke_dash: Some(5.0),
            font_color: Some("#616161".to_owned()),
            ..VisualStyle::default()
        };
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == OUTSIDE_ID) {
            group.nodes.push(node(id.clone(), label, shape, style));
        }
        id
    }
}

fn edge_style(relation: &Relation) -> EdgeVisualStyle {
    let (stroke, dashed) = match &relation.kind {
        RelationKind::Uses { .. } => ("#616161", false),
        RelationKind::RunsAs | RelationKind::Grants { .. } => ("#7b1fa2", false),
        RelationKind::Invokes | RelationKind::Triggers { .. } => ("#e65100", false),
        RelationKind::Allows { .. } | RelationKind::Routes { .. } => ("#2e7d32", false),
        RelationKind::Guards => ("#2e7d32", true),
        RelationKind::Serves { .. } => ("#1e6bb8", false),
    };
    EdgeVisualStyle {
        stroke: Some(stroke.to_owned()),
        stroke_dash: dashed.then_some(4.0),
        ..EdgeVisualStyle::default()
    }
}

/// Containers that hold several others pack them in a roughly square grid.
fn pack(container: &mut ContainerSpec) {
    for child in &mut container.containers {
        pack(child);
    }
    if container.containers.len() >= 3 && container.grid.is_none() {
        container.grid = Some(GridSpec {
            columns: None,
            rows: None,
            gap: 48.0,
            flow: false,
        });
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
        paths: BTreeMap::new(),
        prefixes: BTreeMap::new(),
    };
    for stack in &model.stacks {
        builder.stack(&stack.name);
    }
    // Zones first, then owners before their members, then the rest.
    let depth = |key: &ResourceKey| {
        let mut depth = 0_usize;
        let mut at = key;
        while let Some(parent) = model.parents.get(at) {
            depth = depth.saturating_add(1);
            at = parent;
        }
        depth
    };
    let mut order: Vec<(ResourceKey, &Resource)> = model.resources().collect();
    order.sort_by_key(|(key, _)| depth(key));
    for (key, resource) in &order {
        builder.add_resource(key, resource);
    }
    // Relations between the same two ends and of one color are one edge, their labels joined.
    let mut merged: Vec<(String, String, EdgeVisualStyle, Vec<Relation>)> = Vec::new();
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
        let style = edge_style(relation);
        match merged
            .iter_mut()
            .find(|(f, t, s, _)| f == from && t == to && *s == style)
        {
            Some((_, _, _, relations)) => relations.push(relation.clone()),
            None => merged.push((from.clone(), to.clone(), style, vec![relation.clone()])),
        }
    }
    let mut edges = BTreeMap::new();
    let mut specs = Vec::new();
    for (from, to, style, relations) in merged {
        let id = format!("e{}", specs.len());
        let mut labels: Vec<String> = Vec::new();
        for label in relations.iter().map(|r| r.kind.label()) {
            if !label.is_empty() && !labels.contains(&label) {
                labels.push(label);
            }
        }
        let label = match labels.as_slice() {
            [] => None,
            [_] | [_, _] | [_, _, _] => Some(labels.join(", ")),
            [first, second, rest @ ..] => Some(format!("{first}, {second} +{}", rest.len())),
        };
        specs.push(EdgeSpec {
            id: id.clone(),
            source: EndpointRef::node(from),
            target: EndpointRef::node(to),
            label,
            directed: true,
            bidirectional: false,
            style,
        });
        edges.insert(id, relations);
    }
    // Stacks first, then what is outside them.
    builder.groups.sort_by_key(|g| g.id == OUTSIDE_ID);
    for group in &mut builder.groups {
        pack(group);
    }
    let floors = builder
        .paths
        .iter()
        .filter(|(key, _)| model.has_members(key) || model.tasks.contains_key(*key))
        .filter_map(|(key, path)| Some((key.clone(), builder.container_id(path)?)))
        .collect();
    Graph {
        doc: GraphDocument {
            title: None,
            direction: FlowDirection::Right,
            root_nodes: Vec::new(),
            containers: builder.groups,
            edges: specs,
        },
        floors,
        ids: builder.ids,
        edges,
    }
}
