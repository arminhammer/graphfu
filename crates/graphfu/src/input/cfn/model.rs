//! The resources of one or more stacks and what they are to each other.
//!
//! A template is a flat list of resources that refer to each other by `Ref`, `Fn::GetAtt` and
//! `Fn::Sub`. Drawn as it is, every `AWS::IAM::Role`, route table association and Lambda
//! permission is a node and every reference an edge. This module reads what the references
//! *mean* instead:
//!
//! - **Placement**: a subnet belongs to its VPC and a resource to the subnet it runs in, or to
//!   the VPC when it spans several subnets (or only has security groups). Those references are
//!   not edges; they are the layering.
//! - **Membership**: methods, stages and resolvers belong to their API, listeners to their load
//!   balancer, services to their cluster: the parent is drawn as a container holding them.
//! - **Folding**: route table associations, routes, permissions, policies, security group rules,
//!   subscriptions and event source mappings are not things but relations between things. They
//!   become the edges they stand for, and are accounted for in [`Model::folded`].
//! - **Tasks**: an ECS service runs a task definition whose containers are drawn as the pod of a
//!   workload is.
//! - Everything else that refers to another resource is an edge from the referring resource to
//!   the one it uses, labelled with the property.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::Value;

use crate::input::cfn::catalog::{self, Fold};
use crate::input::cfn::refs::{Import, Reference, Via, references};
use crate::input::cfn::template::{Resource, Template};

/// A route table: the subnets that use it and the routes it holds.
type RouteTable = (Vec<Endpoint>, Vec<(Endpoint, String)>);

/// One stack: a template with a name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stack {
    /// Stack name.
    pub name: String,
    /// What it deploys.
    pub template: Template,
}

/// Identifies one resource: its stack and logical ID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct ResourceKey {
    /// Stack name.
    pub stack: String,
    /// Logical ID.
    pub id: String,
}

impl ResourceKey {
    /// The resource `id` of `stack`.
    #[must_use]
    pub fn new(stack: &str, id: &str) -> Self {
        Self {
            stack: stack.to_owned(),
            id: id.to_owned(),
        }
    }
}

impl fmt::Display for ResourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.stack, self.id)
    }
}

/// Something outside the stacks that resources refer to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Outside {
    /// What it is: `Anywhere`, `CIDR`, `Import`.
    pub kind: String,
    /// Which one, e.g. an address block or an export name.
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

/// One end of a relation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Endpoint {
    /// A resource.
    Resource(ResourceKey),
    /// A container of an ECS task definition, by name.
    Container(ResourceKey, String),
    /// The whole of a stack (an edge to a nested stack).
    Stack(String),
    /// Something outside the stacks.
    Outside(Outside),
}

/// How one end relates to the other.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum RelationKind {
    /// A resource refers to another through a property.
    Uses {
        /// What the property is, as words.
        label: String,
    },
    /// A resource acts as a role (or instance profile).
    RunsAs,
    /// A role (or user) is allowed to act on a resource.
    Grants {
        /// What it may do: `read`, `write`, `read/write`, `admin`, or the actions.
        access: String,
    },
    /// Something calls a function, as its permission allows.
    Invokes,
    /// An event leads to a target: a rule's target, a subscription, an event source mapping, a
    /// bucket notification.
    Triggers {
        /// What the event is.
        label: String,
    },
    /// A security group rule lets traffic through.
    Allows {
        /// Protocol and ports, e.g. `tcp 80`.
        ports: String,
    },
    /// A security group guards a resource.
    Guards,
    /// A route table sends traffic for a destination to a gateway.
    Routes {
        /// The destination block.
        destination: String,
    },
    /// A load balancer target group sends traffic to a task container.
    Serves {
        /// The container port.
        port: String,
    },
}

impl RelationKind {
    /// Short edge label.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Uses { label } | Self::Triggers { label } => label.clone(),
            Self::RunsAs => "role".to_owned(),
            Self::Grants { access } => access.clone(),
            Self::Invokes => "invokes".to_owned(),
            Self::Allows { ports } => ports.clone(),
            Self::Guards => String::new(),
            Self::Routes { destination } => destination.clone(),
            Self::Serves { port } => port.clone(),
        }
    }
}

/// A directed relation between two endpoints.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Relation {
    /// Where the edge starts: who acts, or what happens first.
    pub from: Endpoint,
    /// Where the edge ends.
    pub to: Endpoint,
    /// What it means.
    pub kind: RelationKind,
}

/// A resource that is not drawn as a node, and what it became.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Folded {
    /// How it is folded.
    pub fold: Fold,
    /// What it configures, when that is a resource of the stacks.
    pub into: Option<ResourceKey>,
}

/// Where a resource stands: in a network, and in the group of resources made together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Home {
    /// The VPC it runs in.
    pub vpc: Option<ResourceKey>,
    /// The subnet it runs in, when it runs in exactly one.
    pub subnet: Option<ResourceKey>,
    /// The CDK construct it was synthesized from, when that holds several resources.
    pub component: Option<String>,
}

/// An ECS container.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContainerDef {
    /// `Name`.
    pub name: String,
    /// The image, as far as it can be read without evaluating the template.
    pub image: String,
}

/// What an ECS task definition runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Task {
    /// Its containers.
    pub containers: Vec<ContainerDef>,
    /// Names of its volumes.
    pub volumes: Vec<String>,
}

/// The stacks' resources and relations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Model {
    /// The stacks, in the order given.
    pub stacks: Vec<Stack>,
    /// Every relation, deduplicated, in a stable order.
    pub relations: Vec<Relation>,
    /// Resources drawn as relations or details rather than as nodes.
    pub folded: BTreeMap<ResourceKey, Folded>,
    /// Where each resource that is not a member of another stands.
    pub homes: BTreeMap<ResourceKey, Home>,
    /// The container each member belongs to.
    pub parents: BTreeMap<ResourceKey, ResourceKey>,
    /// ECS task definitions and what they run.
    pub tasks: BTreeMap<ResourceKey, Task>,
}

/// A reference from a resource to another resource of its stack.
#[derive(Debug, Clone)]
struct Link {
    target: ResourceKey,
    reference: Reference,
}

impl Model {
    /// Work out what the resources of `stacks` are to each other.
    #[must_use]
    pub fn new(stacks: Vec<Stack>) -> Self {
        let mut builder = Builder::new(&stacks);
        builder.fold();
        builder.members();
        builder.tasks();
        builder.place();
        builder.relate();
        let Builder {
            folded,
            homes,
            parents,
            tasks,
            relations,
            ..
        } = builder;
        Self {
            stacks,
            relations: relations.into_iter().collect(),
            folded,
            homes,
            parents,
            tasks,
        }
    }

    /// The resource with `key`.
    #[must_use]
    pub fn resource(&self, key: &ResourceKey) -> Option<&Resource> {
        self.stacks
            .iter()
            .find(|s| s.name == key.stack)?
            .template
            .resource(&key.id)
    }

    /// Every resource with its key, in stack and logical ID order.
    pub fn resources(&self) -> impl Iterator<Item = (ResourceKey, &Resource)> {
        self.stacks.iter().flat_map(|stack| {
            stack
                .template
                .resources
                .iter()
                .map(|r| (ResourceKey::new(&stack.name, &r.id), r))
        })
    }

    /// Whether `key` is the parent of other resources, and so drawn as a container.
    #[must_use]
    pub fn has_members(&self, key: &ResourceKey) -> bool {
        self.parents.values().any(|p| p == key)
    }
}

struct Builder<'a> {
    stacks: &'a [Stack],
    resources: BTreeMap<ResourceKey, &'a Resource>,
    links: BTreeMap<ResourceKey, Vec<Link>>,
    imports: BTreeMap<ResourceKey, Vec<Import>>,
    exports: BTreeMap<String, ResourceKey>,
    folded: BTreeMap<ResourceKey, Folded>,
    parents: BTreeMap<ResourceKey, ResourceKey>,
    tasks: BTreeMap<ResourceKey, Task>,
    homes: BTreeMap<ResourceKey, Home>,
    relations: BTreeSet<Relation>,
}

impl<'a> Builder<'a> {
    fn new(stacks: &'a [Stack]) -> Self {
        let mut resources = BTreeMap::new();
        let mut links: BTreeMap<ResourceKey, Vec<Link>> = BTreeMap::new();
        let mut imports = BTreeMap::new();
        let mut exports = BTreeMap::new();
        for stack in stacks {
            let known: BTreeSet<&str> = stack
                .template
                .resources
                .iter()
                .map(|r| r.id.as_str())
                .collect();
            for resource in &stack.template.resources {
                let key = ResourceKey::new(&stack.name, &resource.id);
                let (refs, imported) = references(&resource.properties);
                let found = refs
                    .into_iter()
                    .filter(|r| known.contains(r.target.as_str()) && r.target != resource.id)
                    .map(|reference| Link {
                        target: ResourceKey::new(&stack.name, &reference.target),
                        reference,
                    })
                    .collect();
                links.insert(key.clone(), found);
                imports.insert(key.clone(), imported);
                resources.insert(key, resource);
            }
            for output in &stack.template.outputs {
                let Some(Value::String(name)) = &output.export else {
                    continue;
                };
                let (refs, _) = references(&output.value);
                if let Some(reference) =
                    refs.into_iter().find(|r| known.contains(r.target.as_str()))
                {
                    exports.insert(
                        name.clone(),
                        ResourceKey::new(&stack.name, &reference.target),
                    );
                }
            }
        }
        Self {
            stacks,
            resources,
            links,
            imports,
            exports,
            folded: BTreeMap::new(),
            parents: BTreeMap::new(),
            tasks: BTreeMap::new(),
            homes: BTreeMap::new(),
            relations: BTreeSet::new(),
        }
    }

    fn kind(&self, key: &ResourceKey) -> &str {
        self.resources.get(key).map_or("", |r| r.kind.as_str())
    }

    fn links(&self, key: &ResourceKey) -> &[Link] {
        self.links.get(key).map_or(&[], Vec::as_slice)
    }

    /// The targets of `key`'s references through a property ending in `suffix`.
    fn targets(&self, key: &ResourceKey, suffix: &str) -> Vec<ResourceKey> {
        let mut found: Vec<ResourceKey> = self
            .links(key)
            .iter()
            .filter(|l| l.reference.via != Via::DependsOn && l.reference.path.ends_with(suffix))
            .map(|l| l.target.clone())
            .collect();
        found.dedup();
        found
    }

    /// The VPCs `key` names with a `VpcId` (not whatever else a `VpcId` output is called).
    fn vpcs_of(&self, key: &ResourceKey) -> Vec<ResourceKey> {
        self.targets(key, "/VpcId")
            .into_iter()
            .filter(|t| catalog::is_vpc(self.kind(t)))
            .collect()
    }

    fn is_folded(&self, key: &ResourceKey) -> bool {
        self.folded.contains_key(key)
    }

    fn relate_with(&mut self, from: Endpoint, to: Endpoint, kind: RelationKind) {
        if from != to {
            self.relations.insert(Relation { from, to, kind });
        }
    }

    fn resource_end(key: &ResourceKey) -> Endpoint {
        Endpoint::Resource(key.clone())
    }

    /// Decide which resources are folded.
    fn fold(&mut self) {
        let keys: Vec<ResourceKey> = self.resources.keys().cloned().collect();
        for key in &keys {
            let kind = self.kind(key).to_owned();
            let Some(fold) = catalog::fold(&kind) else {
                continue;
            };
            let into = self
                .links(key)
                .iter()
                .map(|l| l.target.clone())
                .find(|t| catalog::fold(self.kind(t)).is_none() && !self.kind(t).is_empty());
            self.folded.insert(key.clone(), Folded { fold, into });
        }
        // An address used only by a NAT gateway is a detail of it.
        for key in &keys {
            if self.kind(key) != "AWS::EC2::EIP" {
                continue;
            }
            let users: Vec<&ResourceKey> = keys
                .iter()
                .filter(|k| self.links(k).iter().any(|l| &l.target == key))
                .collect();
            if let [one] = users.as_slice()
                && self.kind(one) == "AWS::EC2::NatGateway"
            {
                self.folded.insert(
                    key.clone(),
                    Folded {
                        fold: Fold::Detail,
                        into: Some((*one).clone()),
                    },
                );
            }
        }
    }

    /// Resources that belong to the one they refer to as their parent.
    fn members(&mut self) {
        let keys: Vec<ResourceKey> = self.resources.keys().cloned().collect();
        for key in keys {
            if self.is_folded(&key) {
                continue;
            }
            let kind = self.kind(&key).to_owned();
            let parent = self
                .links(&key)
                .iter()
                .find(|l| {
                    catalog::is_member(&kind, &l.reference.path)
                        && !self.is_folded(&l.target)
                        && l.reference.via != Via::DependsOn
                })
                .map(|l| l.target.clone());
            if let Some(parent) = parent {
                self.parents.insert(key, parent);
            }
        }
        // No cycles: a parent chain that returns to its start is cut where it began.
        let keys: Vec<ResourceKey> = self.parents.keys().cloned().collect();
        for key in keys {
            let mut at = key.clone();
            let mut steps = 0_usize;
            while let Some(next) = self.parents.get(&at) {
                at = next.clone();
                steps = steps.saturating_add(1);
                if at == key || steps > 16 {
                    self.parents.remove(&key);
                    break;
                }
            }
        }
    }

    /// ECS task definitions: what they run, and the service that runs each.
    fn tasks(&mut self) {
        let keys: Vec<ResourceKey> = self.resources.keys().cloned().collect();
        for key in &keys {
            let Some(resource) = self.resources.get(key) else {
                continue;
            };
            if resource.kind != "AWS::ECS::TaskDefinition" {
                continue;
            }
            let containers = resource
                .property("/ContainerDefinitions")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |defs| {
                    defs.iter()
                        .filter_map(|def| {
                            Some(ContainerDef {
                                name: def.get("Name")?.as_str()?.to_owned(),
                                image: image_of(def.get("Image")?),
                            })
                        })
                        .collect()
                });
            let volumes = resource
                .property("/Volumes")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |volumes| {
                    volumes
                        .iter()
                        .filter_map(|v| Some(v.get("Name")?.as_str()?.to_owned()))
                        .collect()
                });
            self.tasks.insert(
                key.clone(),
                Task {
                    containers,
                    volumes,
                },
            );
        }
        // A service runs the task definition it names, by reference or by family.
        for key in &keys {
            let Some(resource) = self.resources.get(key) else {
                continue;
            };
            if resource.kind != "AWS::ECS::Service" {
                continue;
            }
            let by_ref = self.targets(key, "/TaskDefinition").into_iter().next();
            let by_family = resource.str_property("/TaskDefinition").and_then(|family| {
                self.tasks
                    .keys()
                    .find(|t| {
                        t.stack == key.stack
                            && self.resources.get(*t).is_some_and(|r| {
                                r.str_property("/Family") == Some(family) || r.id == family
                            })
                    })
                    .cloned()
            });
            if let Some(task) = by_ref.or(by_family).filter(|t| self.tasks.contains_key(t)) {
                self.parents.insert(task, key.clone());
            }
        }
    }

    /// The subnets `key` runs in.
    fn subnets_of(&self, key: &ResourceKey) -> Vec<ResourceKey> {
        let mut found: Vec<ResourceKey> = self
            .links(key)
            .iter()
            .filter(|l| {
                catalog::is_subnet(self.kind(&l.target))
                    && catalog::is_subnet_property(&l.reference.path)
            })
            .map(|l| l.target.clone())
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// Where every resource stands: VPC, subnet, and construct.
    fn place(&mut self) {
        let keys: Vec<ResourceKey> = self.resources.keys().cloned().collect();
        let mut vpc: BTreeMap<ResourceKey, ResourceKey> = BTreeMap::new();
        let mut subnet: BTreeMap<ResourceKey, ResourceKey> = BTreeMap::new();
        for key in &keys {
            let kind = self.kind(key);
            if catalog::is_vpc(kind) {
                vpc.insert(key.clone(), key.clone());
            } else if catalog::is_subnet(kind)
                && let Some(v) = self.vpcs_of(key).into_iter().next()
            {
                vpc.insert(key.clone(), v);
            }
        }
        for key in &keys {
            if self.is_folded(key) || catalog::is_subnet(self.kind(key)) {
                continue;
            }
            let subnets = self.subnets_of(key);
            if let [only] = subnets.as_slice() {
                subnet.insert(key.clone(), only.clone());
            }
            let network = subnets
                .iter()
                .find_map(|s| vpc.get(s).cloned())
                .or_else(|| self.vpcs_of(key).into_iter().next());
            if let Some(network) = network {
                vpc.insert(key.clone(), network);
            }
        }
        // A gateway belongs to the VPC it is attached to.
        for key in &keys {
            if self.kind(key) != "AWS::EC2::VPCGatewayAttachment" {
                continue;
            }
            let vpcs = self.vpcs_of(key);
            for gateway in self
                .targets(key, "/InternetGatewayId")
                .into_iter()
                .chain(self.targets(key, "/VpnGatewayId"))
            {
                if let Some(v) = vpcs.first() {
                    vpc.insert(gateway, v.clone());
                }
            }
        }
        // What uses a security group or subnet group lives in its network.
        for key in &keys {
            if vpc.contains_key(key) || self.is_folded(key) {
                continue;
            }
            let inherited = self.links(key).iter().find_map(|l| {
                let kind = self.kind(&l.target);
                let carries = kind == "AWS::EC2::SecurityGroup" || kind.ends_with("SubnetGroup");
                carries.then(|| vpc.get(&l.target).cloned()).flatten()
            });
            if let Some(network) = inherited {
                vpc.insert(key.clone(), network);
            }
        }
        // A parent is where its members are.
        for (child, parent) in self.parents.clone() {
            if let Some(network) = vpc.get(&child).cloned()
                && !vpc.contains_key(&parent)
            {
                vpc.insert(parent, network);
            }
        }
        // Resources made together stand together: a construct with something in a network is in
        // it, however its other resources refer to it.
        let component = |ctx: &Self, key: &ResourceKey| {
            ctx.resources
                .get(key)
                .and_then(|r| component_of(r))
                .map(|c| (key.stack.clone(), c))
        };
        let mut networks: BTreeMap<(String, String), BTreeMap<ResourceKey, usize>> =
            BTreeMap::new();
        for key in &keys {
            if let (Some(c), Some(v)) = (component(self, key), vpc.get(key))
                && !self.is_folded(key)
            {
                {
                    let slot = &mut *networks.entry(c).or_default().entry(v.clone()).or_default();
                    *slot = slot.saturating_add(1);
                };
            }
        }
        for key in &keys {
            if vpc.contains_key(key) || self.is_folded(key) || self.parents.contains_key(key) {
                continue;
            }
            if let Some(v) = component(self, key)
                .and_then(|c| networks.get(&c))
                .and_then(|n| {
                    n.iter()
                        .max_by_key(|(k, count)| (**count, std::cmp::Reverse((*k).clone())))
                })
                .map(|(v, _)| v.clone())
            {
                vpc.insert(key.clone(), v);
            }
        }
        // Components that hold a single resource are not drawn.
        let mut sizes: BTreeMap<(String, Option<ResourceKey>, Option<ResourceKey>, String), usize> =
            BTreeMap::new();
        let mut homes: BTreeMap<ResourceKey, Home> = BTreeMap::new();
        for key in &keys {
            if self.is_folded(key) || self.parents.contains_key(key) {
                continue;
            }
            let own = self.resources.get(key).and_then(|r| component_of(r));
            let home = Home {
                vpc: vpc.get(key).cloned(),
                subnet: subnet.get(key).cloned(),
                component: own,
            };
            if let Some(c) = &home.component {
                {
                    let slot = &mut *sizes
                        .entry((
                            key.stack.clone(),
                            home.vpc.clone(),
                            home.subnet.clone(),
                            c.clone(),
                        ))
                        .or_default();
                    *slot = slot.saturating_add(1);
                };
            }
            homes.insert(key.clone(), home);
        }
        for (key, home) in &mut homes {
            let Some(c) = home.component.clone() else {
                continue;
            };
            let alone = sizes
                .get(&(
                    key.stack.clone(),
                    home.vpc.clone(),
                    home.subnet.clone(),
                    c.clone(),
                ))
                .is_none_or(|n| *n < 2);
            // The VPC construct is the VPC container itself.
            let is_vpc_construct = home.vpc.as_ref().is_some_and(|v| {
                self.resources
                    .get(v)
                    .and_then(|r| component_of(r))
                    .is_some_and(|vc| vc == c)
            });
            if alone || is_vpc_construct {
                home.component = None;
            }
        }
        self.homes = homes;
    }

    /// Turn references into relations.
    fn relate(&mut self) {
        let keys: Vec<ResourceKey> = self.resources.keys().cloned().collect();
        for key in &keys {
            let Some(resource) = self.resources.get(key).copied() else {
                continue;
            };
            match self.folded.get(key).map(|f| f.fold) {
                Some(Fold::Edges) => self.fold_edges(key, resource),
                Some(Fold::Detail) => {}
                None => self.uses(key, resource),
            }
            if !self.is_folded(key) {
                self.imports_of(key);
            }
        }
        self.routes(&keys);
    }

    fn imports_of(&mut self, key: &ResourceKey) {
        for import in self.imports.get(key).cloned().unwrap_or_default() {
            let to = match self.exports.get(&import.name) {
                Some(exporter) => Endpoint::Resource(exporter.clone()),
                None => Endpoint::Outside(Outside::new("Import", &import.name)),
            };
            self.relate_with(
                Self::resource_end(key),
                to,
                RelationKind::Uses {
                    label: catalog::property_label(&import.path),
                },
            );
        }
    }

    /// The edges of a resource that uses others.
    fn uses(&mut self, key: &ResourceKey, resource: &Resource) {
        let is_role = resource.kind == "AWS::IAM::Role";
        let in_task = self.tasks.contains_key(key);
        for link in self.links(key).to_vec() {
            let (path, target) = (link.reference.path.as_str(), &link.target);
            if link.reference.via == Via::DependsOn || self.is_folded(target) {
                continue;
            }
            let target_kind = self.kind(target).to_owned();
            // Placement and membership are layering, not edges.
            if catalog::is_vpc(&target_kind)
                || (catalog::is_subnet(&target_kind) && catalog::is_subnet_property(path))
                || catalog::is_member(&resource.kind, path)
                || (is_role
                    && (path.starts_with("/Policies") || path.starts_with("/AssumeRolePolicy")))
                || (in_task && path.starts_with("/ContainerDefinitions"))
                || (resource.kind == "AWS::ECS::Service" && path.starts_with("/TaskDefinition"))
            {
                continue;
            }
            let from = Self::resource_end(key);
            let to = Self::resource_end(target);
            if target_kind == "AWS::EC2::SecurityGroup" && path_is_group(path) {
                self.relate_with(to, from, RelationKind::Guards);
            } else if catalog::is_role_property(path)
                && matches!(
                    target_kind.as_str(),
                    "AWS::IAM::Role" | "AWS::IAM::InstanceProfile"
                )
            {
                self.relate_with(from, to, RelationKind::RunsAs);
            } else if resource.kind == "AWS::Events::Rule" && path.starts_with("/Targets") {
                self.relate_with(
                    from,
                    to,
                    RelationKind::Triggers {
                        label: "target".to_owned(),
                    },
                );
            } else if resource.kind == "AWS::ECS::Service" && path.ends_with("/TargetGroupArn") {
                // Drawn from the target group to the container it reaches, below.
            } else {
                self.relate_with(
                    from,
                    to,
                    RelationKind::Uses {
                        label: edge_label(&resource.kind, path),
                    },
                );
            }
        }
        match resource.kind.as_str() {
            "AWS::IAM::Role" => {
                for statement in policy_statements(resource.property("/Policies")) {
                    self.grant(std::slice::from_ref(key), &statement);
                }
            }
            "AWS::EC2::SecurityGroup" => self.group_rules(key, resource),
            "AWS::ECS::Service" => self.service_targets(key, resource),
            "AWS::ECS::TaskDefinition" => self.container_uses(key, resource),
            "AWS::CloudFormation::Stack" => self.nested_stack(key, resource),
            _ => {}
        }
    }

    /// A nested stack deployed by `resource`: the stack named after the construct that made it.
    fn nested_stack(&mut self, key: &ResourceKey, resource: &Resource) {
        let Some(construct) = resource
            .cdk_path()
            .and_then(|path| path.split('/').nth(1))
            .map(|c| c.trim_end_matches(".NestedStack"))
        else {
            return;
        };
        let name = format!("{}/{construct}", key.stack);
        if self.stacks.iter().any(|s| s.name == name) {
            self.relate_with(
                Self::resource_end(key),
                Endpoint::Stack(name),
                RelationKind::Uses {
                    label: "nested stack".to_owned(),
                },
            );
        }
    }

    /// Edges from a target group to the container of a service it sends traffic to.
    fn service_targets(&mut self, key: &ResourceKey, resource: &Resource) {
        let task = self
            .parents
            .iter()
            .find(|(task, service)| *service == key && self.tasks.contains_key(*task))
            .map(|(task, _)| task.clone());
        let Some(task) = task else { return };
        let Some(balancers) = resource
            .property("/LoadBalancers")
            .and_then(Value::as_array)
            .cloned()
        else {
            return;
        };
        for balancer in balancers {
            let (refs, _) = references(&balancer);
            let name = balancer
                .get("ContainerName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let port = balancer
                .get("ContainerPort")
                .and_then(Value::as_u64)
                .map_or_else(String::new, |p| p.to_string());
            for reference in refs {
                let group = ResourceKey::new(&key.stack, &reference.target);
                if self.resources.contains_key(&group) && !self.is_folded(&group) {
                    let to = if self
                        .tasks
                        .get(&task)
                        .is_some_and(|t| t.containers.iter().any(|c| c.name == name))
                    {
                        Endpoint::Container(task.clone(), name.clone())
                    } else {
                        Endpoint::Resource(task.clone())
                    };
                    self.relate_with(
                        Endpoint::Resource(group),
                        to,
                        RelationKind::Serves { port: port.clone() },
                    );
                }
            }
        }
    }

    /// What each container of a task definition reads.
    fn container_uses(&mut self, key: &ResourceKey, resource: &Resource) {
        let defs = resource
            .property("/ContainerDefinitions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for def in defs {
            let Some(name) = def.get("Name").and_then(Value::as_str) else {
                continue;
            };
            let (refs, _) = references(&def);
            for reference in refs {
                let target = ResourceKey::new(&key.stack, &reference.target);
                if !self.resources.contains_key(&target) || self.is_folded(&target) {
                    continue;
                }
                let label = if reference.path.starts_with("/LogConfiguration") {
                    "logs".to_owned()
                } else if reference.path.starts_with("/Secrets") {
                    "secret".to_owned()
                } else if reference.path.starts_with("/Image") {
                    "image".to_owned()
                } else {
                    "env".to_owned()
                };
                self.relate_with(
                    Endpoint::Container(key.clone(), name.to_owned()),
                    Self::resource_end(&target),
                    RelationKind::Uses { label },
                );
            }
        }
    }

    /// The rules written inside a security group.
    fn group_rules(&mut self, key: &ResourceKey, resource: &Resource) {
        let rules = |pointer: &str| {
            resource
                .property(pointer)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        for rule in rules("/SecurityGroupIngress") {
            let ports = ports_of(&rule);
            let sources = self.rule_peers(key, &rule, "SourceSecurityGroupId");
            for peer in sources {
                self.relate_with(
                    peer,
                    Self::resource_end(key),
                    RelationKind::Allows {
                        ports: ports.clone(),
                    },
                );
            }
        }
        for rule in rules("/SecurityGroupEgress") {
            if everything(&rule) {
                continue;
            }
            let ports = ports_of(&rule);
            let peers = self.rule_peers(key, &rule, "DestinationSecurityGroupId");
            for peer in peers {
                self.relate_with(
                    Self::resource_end(key),
                    peer,
                    RelationKind::Allows {
                        ports: ports.clone(),
                    },
                );
            }
        }
    }

    /// The other end of a security group rule: another group, or an address block.
    fn rule_peers(&self, key: &ResourceKey, rule: &Value, group: &str) -> Vec<Endpoint> {
        let mut peers = Vec::new();
        if let Some(value) = rule.get(group) {
            let (refs, _) = references(value);
            for reference in refs {
                let peer = ResourceKey::new(&key.stack, &reference.target);
                if self.resources.contains_key(&peer) {
                    peers.push(Endpoint::Resource(peer));
                }
            }
        }
        for field in ["CidrIp", "CidrIpv6"] {
            if let Some(cidr) = rule.get(field).and_then(Value::as_str) {
                peers.push(Endpoint::Outside(cidr_outside(cidr)));
            }
        }
        peers
    }

    /// The edges a folded resource stands for.
    fn fold_edges(&mut self, key: &ResourceKey, resource: &Resource) {
        let end = |ctx: &Self, suffix: &str| -> Vec<Endpoint> {
            ctx.targets(key, suffix)
                .into_iter()
                .map(Endpoint::Resource)
                .collect()
        };
        match resource.kind.as_str() {
            "AWS::Lambda::Permission" => {
                let functions = end(self, "/FunctionName");
                let sources = end(self, "/SourceArn");
                for source in &sources {
                    for function in &functions {
                        self.relate_with(source.clone(), function.clone(), RelationKind::Invokes);
                    }
                }
            }
            "AWS::Lambda::EventSourceMapping" => {
                let functions = end(self, "/FunctionName");
                let sources = end(self, "/EventSourceArn");
                for source in &sources {
                    for function in &functions {
                        self.relate_with(
                            source.clone(),
                            function.clone(),
                            RelationKind::Triggers {
                                label: "event source".to_owned(),
                            },
                        );
                    }
                }
            }
            "AWS::SNS::Subscription" => {
                let topics = end(self, "/TopicArn");
                let subscribers = end(self, "/Endpoint");
                for topic in &topics {
                    for subscriber in &subscribers {
                        self.relate_with(
                            topic.clone(),
                            subscriber.clone(),
                            RelationKind::Triggers {
                                label: "subscription".to_owned(),
                            },
                        );
                    }
                }
            }
            "AWS::IAM::Policy" => {
                let principals: Vec<ResourceKey> = ["/Roles", "/Users", "/Groups"]
                    .iter()
                    .flat_map(|suffix| self.targets(key, suffix))
                    .collect();
                for statement in policy_statements(resource.property("/PolicyDocument")) {
                    self.grant(&principals, &statement);
                }
            }
            "AWS::S3::BucketPolicy" | "AWS::SQS::QueuePolicy" | "AWS::SNS::TopicPolicy" => {
                let guarded: Vec<ResourceKey> = ["/Bucket", "/Queues", "/Topics"]
                    .iter()
                    .flat_map(|suffix| self.targets(key, suffix))
                    .collect();
                for statement in policy_statements(resource.property("/PolicyDocument")) {
                    let allowed = Self::statement_access(&statement);
                    let (refs, _) = references(statement.get("Principal").unwrap_or(&Value::Null));
                    let (conditions, _) =
                        references(statement.get("Condition").unwrap_or(&Value::Null));
                    for reference in refs.into_iter().chain(conditions) {
                        let principal = ResourceKey::new(&key.stack, &reference.target);
                        if !self.resources.contains_key(&principal) || self.is_folded(&principal) {
                            continue;
                        }
                        for target in &guarded {
                            self.relate_with(
                                Self::resource_end(&principal),
                                Self::resource_end(target),
                                RelationKind::Grants {
                                    access: allowed.clone(),
                                },
                            );
                        }
                    }
                }
            }
            "AWS::EC2::SecurityGroupIngress" | "AWS::EC2::SecurityGroupEgress" => {
                let ingress = resource.kind.ends_with("Ingress");
                let group = self.targets(key, "/GroupId");
                let rule = &resource.properties;
                let peer_field = if ingress {
                    "SourceSecurityGroupId"
                } else {
                    "DestinationSecurityGroupId"
                };
                if !ingress && everything(rule) {
                    return;
                }
                let ports = ports_of(rule);
                for member in group {
                    let peers = self.rule_peers(&member, rule, peer_field);
                    for peer in peers {
                        let (from, to) = if ingress {
                            (peer, Self::resource_end(&member))
                        } else {
                            (Self::resource_end(&member), peer)
                        };
                        self.relate_with(
                            from,
                            to,
                            RelationKind::Allows {
                                ports: ports.clone(),
                            },
                        );
                    }
                }
            }
            "AWS::ApplicationAutoScaling::ScalingPolicy" | "AWS::AutoScaling::ScalingPolicy" => {
                let targets: Vec<ResourceKey> = ["/AutoScalingGroupName", "/ScalingTargetId"]
                    .iter()
                    .flat_map(|suffix| self.targets(key, suffix))
                    .collect();
                // The policy scales its group; metrics it watches are drawn as what they are.
                let _ = targets;
            }
            _ => {}
        }
    }

    /// Edges from `principals` to the resources a policy statement names.
    fn grant(&mut self, principals: &[ResourceKey], statement: &Value) {
        let Some(resource) = statement.get("Resource") else {
            return;
        };
        if statement.get("Effect").and_then(Value::as_str) == Some("Deny") {
            return;
        }
        let access = Self::statement_access(statement);
        let (refs, _) = references(resource);
        for principal in principals {
            for reference in &refs {
                let target = ResourceKey::new(&principal.stack, &reference.target);
                if self.resources.contains_key(&target) && !self.is_folded(&target) {
                    self.relate_with(
                        Self::resource_end(principal),
                        Self::resource_end(&target),
                        RelationKind::Grants {
                            access: access.clone(),
                        },
                    );
                }
            }
        }
    }

    /// What a statement lets its principal do: `read`, `write`, `read/write` or `admin`.
    fn statement_access(statement: &Value) -> String {
        let actions: Vec<&str> = match statement.get("Action") {
            Some(Value::String(one)) => vec![one.as_str()],
            Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
            Some(_) | None => Vec::new(),
        };
        access_of(&actions)
    }

    /// Route tables: from the subnets that use them to the gateways they send traffic to.
    fn routes(&mut self, keys: &[ResourceKey]) {
        let mut tables: BTreeMap<ResourceKey, RouteTable> = BTreeMap::new();
        for key in keys {
            let Some(resource) = self.resources.get(key).copied() else {
                continue;
            };
            match resource.kind.as_str() {
                "AWS::EC2::SubnetRouteTableAssociation" => {
                    let subnets = self.targets(key, "/SubnetId");
                    for table in self.targets(key, "/RouteTableId") {
                        let entry = tables.entry(table).or_default();
                        entry
                            .0
                            .extend(subnets.iter().cloned().map(Endpoint::Resource));
                    }
                }
                "AWS::EC2::Route" => {
                    let destination = resource
                        .str_property("/DestinationCidrBlock")
                        .or_else(|| resource.str_property("/DestinationIpv6CidrBlock"))
                        .unwrap_or("route")
                        .to_owned();
                    let gateways: Vec<ResourceKey> = [
                        "/GatewayId",
                        "/NatGatewayId",
                        "/VpcEndpointId",
                        "/TransitGatewayId",
                        "/InstanceId",
                        "/VpcPeeringConnectionId",
                    ]
                    .iter()
                    .flat_map(|suffix| self.targets(key, suffix))
                    .collect();
                    for table in self.targets(key, "/RouteTableId") {
                        let entry = tables.entry(table).or_default();
                        for gateway in &gateways {
                            entry
                                .1
                                .push((Endpoint::Resource(gateway.clone()), destination.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        for (table, (subnets, routes)) in tables {
            // A table nothing is associated with is its VPC's main table.
            let sources = if subnets.is_empty() {
                self.vpcs_of(&table)
                    .into_iter()
                    .map(Endpoint::Resource)
                    .collect()
            } else {
                subnets
            };
            for source in &sources {
                for (gateway, destination) in &routes {
                    self.relate_with(
                        source.clone(),
                        gateway.clone(),
                        RelationKind::Routes {
                            destination: destination.clone(),
                        },
                    );
                }
            }
        }
    }
}

/// The CDK construct a resource was synthesized from: the path segment below the stack, when
/// the resource is nested at least a level deeper.
fn component_of(resource: &Resource) -> Option<String> {
    let path = resource.cdk_path()?;
    let mut segments = path.split('/');
    segments.next()?;
    let construct = segments.next()?;
    // `Stack/Construct/Resource` is a single resource's own construct.
    let nested = segments.count();
    (nested >= 1 && !construct.is_empty()).then(|| construct.to_owned())
}

/// Whether a security group is named by a property: group IDs and security group lists.
fn path_is_group(path: &str) -> bool {
    matches!(
        catalog::property(path),
        "SecurityGroupIds"
            | "SecurityGroups"
            | "SecurityGroupId"
            | "VpcSecurityGroupIds"
            | "Groups"
            | "GroupSet"
            | "SecurityGroupIngress"
    )
}

/// The label of the edge for a reference through `path` of a `kind` resource.
fn edge_label(kind: &str, path: &str) -> String {
    let last = catalog::property(path);
    match (kind, last) {
        (_, "ServiceToken") => "provider".to_owned(),
        (_, "TargetGroupArn" | "TargetGroupARNs") => "forwards".to_owned(),
        (_, "Layers") => "layer".to_owned(),
        ("AWS::ApiGateway::Method", "Uri") => "integration".to_owned(),
        _ => catalog::property_label(path),
    }
}

/// The statements of a policy document (or of a list of inline policies).
fn policy_statements(value: Option<&Value>) -> Vec<Value> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value {
        Value::Array(policies) => policies
            .iter()
            .flat_map(|p| policy_statements(p.get("PolicyDocument")))
            .collect(),
        Value::Object(_) => match value.get("Statement") {
            Some(Value::Array(statements)) => statements.clone(),
            Some(single @ Value::Object(_)) => vec![single.clone()],
            Some(_) | None => Vec::new(),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    }
}

/// `read`, `write`, `read/write` or `admin`, from IAM actions.
fn access_of(actions: &[&str]) -> String {
    let (mut read, mut write) = (false, false);
    for action in actions {
        let verb = action.rsplit(':').next().unwrap_or(action);
        if *action == "*" || verb == "*" {
            return "admin".to_owned();
        }
        if [
            "Get",
            "List",
            "Describe",
            "Query",
            "Scan",
            "Batch Get",
            "Select",
            "Head",
        ]
        .iter()
        .any(|p| verb.starts_with(p))
        {
            read = true;
        } else {
            write = true;
        }
    }
    match (read, write) {
        (true, true) => "read/write",
        (true, false) => "read",
        (false, true) => "write",
        (false, false) => "",
    }
    .to_owned()
}

/// `tcp 80`, `tcp 80-90` or `all` for a security group rule.
fn ports_of(rule: &Value) -> String {
    let protocol = rule
        .get("IpProtocol")
        .and_then(Value::as_str)
        .unwrap_or("tcp");
    if protocol == "-1" {
        return "all".to_owned();
    }
    let number = |field: &str| rule.get(field).and_then(Value::as_i64);
    match (number("FromPort"), number("ToPort")) {
        (Some(from), Some(to)) if from == to => format!("{protocol} {from}"),
        (Some(from), Some(to)) => format!("{protocol} {from}-{to}"),
        (Some(_) | None, None) | (None, Some(_)) => protocol.to_owned(),
    }
}

/// Whether a rule lets everything through to anywhere: the default egress.
fn everything(rule: &Value) -> bool {
    rule.get("IpProtocol").and_then(Value::as_str) == Some("-1")
        && matches!(
            rule.get("CidrIp").and_then(Value::as_str),
            Some("0.0.0.0/0") | None
        )
}

/// An address block as something outside: `Anywhere` for all of them.
fn cidr_outside(cidr: &str) -> Outside {
    if cidr == "0.0.0.0/0" || cidr == "::/0" {
        Outside::new("Anywhere", "internet")
    } else {
        Outside::new("CIDR", cidr)
    }
}

/// The image of an ECS container: the literal parts of the expression, with what is computed
/// left out.
fn image_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(map) => match map.get("Fn::Join") {
            Some(Value::Array(parts)) => {
                let separator = parts.first().and_then(Value::as_str).unwrap_or("");
                parts
                    .get(1)
                    .and_then(Value::as_array)
                    .map_or_else(String::new, |items| {
                        items
                            .iter()
                            .map(|item| match item {
                                Value::String(s) => s.clone(),
                                // A reference to a repository is the repository.
                                Value::Object(o) if o.contains_key("Ref") => "…".to_owned(),
                                Value::Null
                                | Value::Bool(_)
                                | Value::Number(_)
                                | Value::Array(_)
                                | Value::Object(_) => String::new(),
                            })
                            .collect::<Vec<_>>()
                            .join(separator)
                    })
            }
            Some(_) | None => "image".to_owned(),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(text: &str) -> Stack {
        Stack {
            name: "s".to_owned(),
            template: Template::parse(text).unwrap(),
        }
    }

    #[test]
    fn access_is_read_write_or_admin() {
        assert_eq!(access_of(&["s3:GetObject*", "s3:List*"]), "read");
        assert_eq!(
            access_of(&["dynamodb:PutItem", "dynamodb:GetItem"]),
            "read/write"
        );
        assert_eq!(access_of(&["sqs:SendMessage"]), "write");
        assert_eq!(access_of(&["s3:*"]), "admin");
    }

    #[test]
    fn routes_become_edges_from_subnets_to_gateways() {
        let model = Model::new(vec![stack(
            r#"{"Resources": {
              "Vpc": {"Type": "AWS::EC2::VPC"},
              "Sub": {"Type": "AWS::EC2::Subnet", "Properties": {"VpcId": {"Ref": "Vpc"}}},
              "Rt": {"Type": "AWS::EC2::RouteTable", "Properties": {"VpcId": {"Ref": "Vpc"}}},
              "Assoc": {"Type": "AWS::EC2::SubnetRouteTableAssociation", "Properties": {"RouteTableId": {"Ref": "Rt"}, "SubnetId": {"Ref": "Sub"}}},
              "Igw": {"Type": "AWS::EC2::InternetGateway"},
              "Attach": {"Type": "AWS::EC2::VPCGatewayAttachment", "Properties": {"VpcId": {"Ref": "Vpc"}, "InternetGatewayId": {"Ref": "Igw"}}},
              "Route": {"Type": "AWS::EC2::Route", "Properties": {"DestinationCidrBlock": "0.0.0.0/0", "GatewayId": {"Ref": "Igw"}, "RouteTableId": {"Ref": "Rt"}}}
            }}"#,
        )]);
        let key = |id: &str| ResourceKey::new("s", id);
        assert_eq!(
            model.relations,
            [Relation {
                from: Endpoint::Resource(key("Sub")),
                to: Endpoint::Resource(key("Igw")),
                kind: RelationKind::Routes {
                    destination: "0.0.0.0/0".to_owned()
                },
            }]
        );
        assert_eq!(model.homes[&key("Igw")].vpc, Some(key("Vpc")));
        assert_eq!(model.homes[&key("Sub")].vpc, Some(key("Vpc")));
        assert!(model.folded.contains_key(&key("Rt")));
        assert!(model.folded.contains_key(&key("Route")));
    }

    #[test]
    fn members_belong_to_their_api_and_policies_become_grants() {
        let model = Model::new(vec![stack(
            r#"{"Resources": {
              "Api": {"Type": "AWS::ApiGateway::RestApi"},
              "Get": {"Type": "AWS::ApiGateway::Method", "Properties": {"RestApiId": {"Ref": "Api"}, "Integration": {"Uri": {"Fn::GetAtt": ["Fn", "Arn"]}}}},
              "Fn": {"Type": "AWS::Lambda::Function", "Properties": {"Role": {"Fn::GetAtt": ["Role", "Arn"]}}},
              "Role": {"Type": "AWS::IAM::Role"},
              "Table": {"Type": "AWS::DynamoDB::Table"},
              "Pol": {"Type": "AWS::IAM::Policy", "Properties": {"Roles": [{"Ref": "Role"}], "PolicyDocument": {"Statement": [{"Effect": "Allow", "Action": ["dynamodb:GetItem", "dynamodb:PutItem"], "Resource": {"Fn::GetAtt": ["Table", "Arn"]}}]}}}
            }}"#,
        )]);
        let key = |id: &str| ResourceKey::new("s", id);
        assert_eq!(model.parents[&key("Get")], key("Api"));
        assert!(model.has_members(&key("Api")));
        let labels: Vec<(String, String, String)> = model
            .relations
            .iter()
            .filter_map(|r| match (&r.from, &r.to) {
                (Endpoint::Resource(a), Endpoint::Resource(b)) => {
                    Some((a.id.clone(), b.id.clone(), r.kind.label()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                ("Fn".to_owned(), "Role".to_owned(), "role".to_owned()),
                ("Get".to_owned(), "Fn".to_owned(), "integration".to_owned()),
                (
                    "Role".to_owned(),
                    "Table".to_owned(),
                    "read/write".to_owned()
                ),
            ]
        );
    }
}
