//! What a node is, keyed by its D2 `icon:` value.
use crate::icon::{Artwork, Catalog, Container, Mount};
use std::collections::BTreeMap;

/// What a kind does in a scene. Composition (stacking workloads on hosts) is driven by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A machine that runs workloads: a Kubernetes node, an EC2 or ECS instance.
    Host,
    /// A unit of work placed on a host: a pod, a task.
    Workload,
    /// A set of identical workloads: a deployment, replica set or stateful set.
    ReplicaGroup,
    /// A configuration or policy object: a config map, a secret.
    Resource,
    /// Something traffic passes through: a service, an ingress, a load balancer.
    Network,
    /// Somewhere data lives: a volume, a bucket, a database.
    Storage,
    /// Anything else with a generated icon.
    Plain,
    /// A grouping drawn as a floor zone, never as a block: a cluster, a namespace.
    Zone,
}

/// The isometric body a kind is drawn as.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// Embedded artwork (see [`Artwork::builtin`]) on its default body or on `mount`, in
    /// its own color or `color`.
    Artwork {
        /// Artwork ID, e.g. `aws/lambda`.
        id: String,
        /// Body to draw it on instead of the artwork's default.
        mount: Option<Mount>,
        /// Panel color instead of the artwork's own.
        color: Option<[u8; 3]>,
    },
    /// A compute module carrying a self-contained SVG mark.
    Module {
        /// Self-contained SVG artwork.
        svg: String,
        /// Panel color.
        color: [u8; 3],
    },
    /// A built-in catalog shape (see [`Catalog::names`]), e.g. `server/server-cube`.
    Catalog(String),
    /// A container shape with its default mark.
    Container {
        /// Container geometry.
        shape: Container,
        /// Front color instead of the shape's default.
        color: Option<[u8; 3]>,
    },
    /// An empty host chassis.
    Host,
    /// No block: the node is drawn as the engine's plain block, or as a floor zone.
    None,
}

/// A kind of node: its role, how it is drawn, and how large it stands on the floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    /// Role in composition.
    pub role: Role,
    /// Body drawn for a node of this kind.
    pub body: Body,
    /// Runtime platform shown on host chassis, e.g. `kubernetes` or `ecs`.
    pub platform: Option<String>,
    /// Footprint scale relative to the generated icon's own footprint: pods stand a little
    /// smaller than other modules, servers a little larger.
    pub size: f64,
    /// A replica group that runs one copy on every host beside it (a `DaemonSet`).
    pub every_host: bool,
}

impl Kind {
    /// A kind of `role` drawn as `body`, at its natural size.
    #[must_use]
    pub const fn new(role: Role, body: Body) -> Self {
        Self {
            role,
            body,
            platform: None,
            size: 1.0,
            every_host: false,
        }
    }

    /// The same kind, scaled by `size`.
    #[must_use]
    pub const fn sized(mut self, size: f64) -> Self {
        self.size = size;
        self
    }

    /// The same kind, with one copy on every host beside it.
    #[must_use]
    pub const fn on_every_host(mut self) -> Self {
        self.every_host = true;
        self
    }

    /// The same kind, running workloads of `platform`.
    #[must_use]
    pub fn on(mut self, platform: &str) -> Self {
        self.platform = Some(platform.to_owned());
        self
    }
}

/// Kubernetes blue, for pods and their controllers.
pub const KUBERNETES_BLUE: [u8; 3] = [0x32, 0x6c, 0xe5];

/// A white steering wheel, drawn without the embedded artwork so pods work in slim builds.
pub const POD_MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-20 -20 40 40"><g fill="none" stroke="#fff" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"><path d="M0-16 12.5-10 15.6 3.6 7 14.4H-7L-15.6 3.6-12.5-10Z"/><path d="M0-4.5V-11M4.4-1.4 10.7-3.5M2.7 3.6 6.6 9M-2.7 3.6-6.6 9M-4.4-1.4-10.7-3.5"/><circle r="4.5" fill="#fff"/></g></svg>"##;

/// Kinds by key, with the embedded artwork and catalog shapes as fallbacks.
///
/// Lookup order for a key:
/// 1. an entry of the table (the Kubernetes and ECS kinds, plus overrides);
/// 2. `aws/<id>` and `cncf/<id>`: embedded artwork on its default body (needs the
///    `artwork` feature);
/// 3. `catalog/<id>`: a built-in catalog shape, e.g. `catalog/server/server-cube`;
/// 4. `container/<shape>`: a container shape, e.g. `container/software-package`.
#[derive(Clone, Debug, PartialEq)]
pub struct Registry {
    kinds: BTreeMap<String, Kind>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl Registry {
    /// A registry without table entries; only the fallbacks resolve.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            kinds: BTreeMap::new(),
        }
    }

    /// The built-in kinds.
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "one flat table of kinds")]
    pub fn builtin() -> Self {
        let pod = || Body::Module {
            svg: POD_MARK.to_owned(),
            color: KUBERNETES_BLUE,
        };
        let resource = |name: &str| Body::Catalog(format!("kubernetes/resources/{name}"));
        let artwork = |id: &str| Body::Artwork {
            id: id.to_owned(),
            mount: None,
            color: None,
        };
        let mut registry = Self::empty();
        let mut add = |key: &str, kind: Kind| {
            registry.insert(key, kind);
        };
        add(
            "k8s/node",
            Kind::new(Role::Host, Body::Host).on("kubernetes"),
        );
        add("k8s/pod", Kind::new(Role::Workload, pod()).sized(0.75));
        for group in [
            "k8s/deployment",
            "k8s/replicaset",
            "k8s/statefulset",
            "k8s/job",
            "k8s/cronjob",
        ] {
            add(
                group,
                Kind::new(Role::ReplicaGroup, pod())
                    .sized(0.75)
                    .on("kubernetes"),
            );
        }
        add(
            "k8s/daemonset",
            Kind::new(Role::ReplicaGroup, pod())
                .sized(0.75)
                .on("kubernetes")
                .on_every_host(),
        );
        for zone in ["k8s/cluster", "k8s/namespace"] {
            add(zone, Kind::new(Role::Zone, Body::None));
        }
        for name in ["svc", "ingress"] {
            add(
                &format!("k8s/{name}"),
                Kind::new(Role::Network, resource(name)),
            );
        }
        for name in ["pv", "pvc"] {
            add(
                &format!("k8s/{name}"),
                Kind::new(Role::Storage, resource(name)),
            );
        }
        // The config map's file box is drawn larger than the other icons.
        for (name, size) in [("configmap", 0.85), ("secret", 1.0)] {
            add(
                &format!("k8s/{name}"),
                Kind::new(Role::Resource, resource(name)).sized(size),
            );
        }
        for (key, role, size) in [
            ("serviceaccount", Role::Resource, 1.0),
            ("role", Role::Resource, 1.0),
            ("clusterrole", Role::Resource, 1.0),
            ("rolebinding", Role::Resource, 1.0),
            ("clusterrolebinding", Role::Resource, 1.0),
            ("networkpolicy", Role::Network, 1.0),
            ("hpa", Role::Plain, 1.0),
            ("vpa", Role::Plain, 1.0),
            ("pdb", Role::Plain, 1.0),
            ("crd", Role::Plain, 1.0),
            ("user", Role::Plain, 1.0),
            ("group", Role::Plain, 1.0),
            ("anywhere", Role::Network, 1.0),
            ("volumemount", Role::Storage, 0.8),
            ("endpoints", Role::Network, 1.0),
            ("storageclass", Role::Storage, 1.0),
            ("limitrange", Role::Resource, 1.0),
            ("resourcequota", Role::Resource, 1.0),
            ("priorityclass", Role::Resource, 1.0),
            ("servicemonitor", Role::Plain, 1.0),
            ("prometheusrule", Role::Plain, 1.0),
            ("validatingwebhook", Role::Plain, 1.0),
            ("mutatingwebhook", Role::Plain, 1.0),
            ("apiservice", Role::Plain, 1.0),
            ("certificate", Role::Resource, 1.0),
        ] {
            add(
                &format!("k8s/{key}"),
                Kind::new(role, resource(key)).sized(size),
            );
        }
        for source in [
            "configmap",
            "secret",
            "projected",
            "claim",
            "emptydir",
            "other",
        ] {
            add(
                &format!("k8s/volume-{source}"),
                Kind::new(Role::Storage, resource(&format!("volume_{source}"))).sized(0.8),
            );
        }
        // Argo's own custom resources, and the brick any other custom resource is.
        for name in [
            "analysis",
            "application",
            "applicationset",
            "appproject",
            "cronworkflow",
            "eventbus",
            "eventsource",
            "experiment",
            "imageupdater",
            "rollout",
            "sensor",
            "workflow",
        ] {
            add(
                &format!("argo/{name}"),
                Kind::new(Role::Plain, resource(&format!("argo_{name}"))),
            );
        }
        add("k8s/custom", Kind::new(Role::Plain, resource("custom")));
        add(
            "k8s/outside",
            Kind::new(
                Role::Network,
                Body::Catalog("cloud/cloud_white_side".to_owned()),
            ),
        );
        // AWS resources that have no service icon: drawn as the closest thing to what they do,
        // so a security group is a wall with a gate, a role a hard hat and an internet gateway
        // a globe.
        for (key, role, shape) in [
            ("aws/security-group", Role::Network, "networkpolicy"),
            ("aws/internet-gateway", Role::Network, "anywhere"),
            ("aws/iam-role", Role::Resource, "role"),
            ("aws/iam-policy", Role::Resource, "rolebinding"),
            ("aws/custom-resource", Role::Plain, "custom"),
        ] {
            add(key, Kind::new(role, resource(shape)));
        }
        add(
            "aws/nat-gateway",
            Kind::new(
                Role::Network,
                Body::Artwork {
                    id: "aws/virtual-private-cloud".to_owned(),
                    mount: Some(Mount::Network),
                    color: None,
                },
            ),
        );
        // What stacks, VPCs and subnets are is the floor they hold.
        for zone in ["aws/stack", "aws/vpc", "aws/subnet"] {
            add(zone, Kind::new(Role::Zone, Body::None));
        }
        add("ecs/instance", Kind::new(Role::Host, Body::Host).on("ecs"));
        let task = Body::Container {
            shape: Container::Cargo,
            color: None,
        };
        add("ecs/task", Kind::new(Role::Workload, task).sized(0.75));
        add(
            "ecs/service",
            Kind::new(Role::ReplicaGroup, artwork("aws/elastic-container-service"))
                .sized(0.75)
                .on("ecs"),
        );
        add(
            "aws/ec2",
            Kind::new(Role::Host, artwork("aws/ec2"))
                .on("ec2")
                .sized(1.25),
        );
        add(
            "aws/ec2-auto-scaling",
            Kind::new(Role::ReplicaGroup, artwork("aws/ec2-auto-scaling")),
        );
        registry
    }

    /// Add or replace the kind for `key`.
    pub fn insert(&mut self, key: &str, kind: Kind) {
        self.kinds.insert(key.to_owned(), kind);
    }

    /// The kind for a D2 `icon:` value, if it names one.
    #[must_use]
    pub fn kind(&self, key: &str) -> Option<Kind> {
        let key = key.trim();
        if let Some(kind) = self.kinds.get(key) {
            return Some(kind.clone());
        }
        if key.starts_with("aws/") || key.starts_with("cncf/") {
            let art = Artwork::builtin(key)?;
            let role = match art.mount {
                Mount::Network => Role::Network,
                Mount::Bucket | Mount::DiskStack => Role::Storage,
                Mount::Compute => Role::Plain,
            };
            return Some(Kind::new(
                role,
                Body::Artwork {
                    id: key.to_owned(),
                    mount: None,
                    color: None,
                },
            ));
        }
        if let Some(name) = key.strip_prefix("catalog/") {
            // Validate the name here, so unknown shapes fall through to icon packs.
            Catalog::load(name).ok()?;
            let size = if name.starts_with("server/") {
                1.25
            } else {
                1.0
            };
            return Some(Kind::new(Role::Plain, Body::Catalog(name.to_owned())).sized(size));
        }
        let shape = Container::from_name(key.strip_prefix("container/")?)?;
        Some(Kind::new(
            Role::Plain,
            Body::Container { shape, color: None },
        ))
    }
}
