//! Mermaid `architecture-beta` diagrams: services in groups, joined at the sides of their icons.
//!
//! ```text
//! architecture-beta
//!     group api(cloud)[API]
//!     service db(database)[Database] in api
//!     service server(server)[Server] in api
//!     junction fork in api
//!     db:L -- R:server
//!     server:B --> T:fork
//! ```
//!
//! Services are nodes and groups are containers (nested with `in`). An edge joins two services,
//! junctions or, with `{group}`, groups (drawn dashed and heavier), and may point at either end (`<--`, `-->`, `<-->`). The
//! sides an edge leaves and enters by (`L`, `R`, `T`, `B`) become ports on the nodes, so the
//! layout keeps them. A service's icon is drawn as the isometric block it names: the built-in
//! `server`, `database`, `disk`, `cloud` and `internet`, or an icon of the form `aws:lambda`,
//! `logos:aws-lambda`, `cncf:argo` or `k8s:pod`.

use std::collections::BTreeMap;

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, NodeShape,
    NodeSpec, PortSide, PortSpec, VisualStyle,
};

use crate::input::mermaid::MermaidError;
use crate::input::mermaid::graph::Graph;
use crate::input::mermaid::text::{Cursor, Fail, Statement, clean_label, locate, read_statements};

/// A side of a service an edge attaches to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Side {
    /// `L`
    Left,
    /// `R`
    Right,
    /// `T`
    Top,
    /// `B`
    Bottom,
}

impl Side {
    const fn letter(self) -> char {
        match self {
            Self::Left => 'L',
            Self::Right => 'R',
            Self::Top => 'T',
            Self::Bottom => 'B',
        }
    }

    const fn port_side(self) -> PortSide {
        match self {
            Self::Left => PortSide::Left,
            Self::Right => PortSide::Right,
            Self::Top => PortSide::Top,
            Self::Bottom => PortSide::Bottom,
        }
    }

    const fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// A group of services.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Group {
    /// ID in the source.
    pub id: String,
    /// Title drawn on it.
    pub title: String,
    /// The icon as written, drawn small on its title.
    pub icon: Option<String>,
    /// The group it is in.
    pub parent: Option<String>,
}

/// A service.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Service {
    /// ID in the source.
    pub id: String,
    /// Text drawn with it.
    pub title: String,
    /// The icon as written (`database`, `logos:aws-lambda`).
    pub icon: Option<String>,
    /// The group it is in.
    pub parent: Option<String>,
}

/// A junction: a point edges meet at.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Junction {
    /// ID in the source.
    pub id: String,
    /// The group it is in.
    pub parent: Option<String>,
}

/// One end of an edge.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct End {
    /// The service, junction or group.
    pub id: String,
    /// The side it is joined at.
    pub side: Side,
    /// Whether `id` is a group (`id{group}`).
    pub group: bool,
}

/// An edge.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edge {
    /// Where it starts.
    pub from: End,
    /// Where it ends.
    pub to: End,
    /// An arrowhead at the start (`<--`).
    pub arrow_from: bool,
    /// An arrowhead at the end (`-->`).
    pub arrow_to: bool,
}

/// An architecture diagram as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Architecture {
    /// `title` of the front matter.
    pub title: Option<String>,
    /// Groups in order of appearance.
    pub groups: Vec<Group>,
    /// Services in order of appearance.
    pub services: Vec<Service>,
    /// Junctions in order of appearance.
    pub junctions: Vec<Junction>,
    /// Edges in order of appearance.
    pub edges: Vec<Edge>,
}

/// Read `text` as an architecture diagram.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is empty, another kind of diagram, or not valid.
pub fn parse(text: &str) -> Result<Architecture, MermaidError> {
    let (title, statements) = read_statements(text);
    let mut parser = Parser {
        chart: Architecture {
            title,
            ..Architecture::default()
        },
        ..Parser::default()
    };
    let mut statements = statements.into_iter();
    let Some(header) = statements.next() else {
        return Err(MermaidError::empty());
    };
    parser.run(&header, |_, cur| Parser::header(cur))?;
    for statement in statements {
        parser.run(&statement, Parser::statement)?;
    }
    Ok(parser.chart)
}

/// Marks an edge end as a whole group.
const GROUP_MARK: &str = "{group}";

/// What an ID names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    Group,
    Node,
}

#[derive(Default)]
struct Parser {
    chart: Architecture,
    names: BTreeMap<String, Named>,
}

/// Characters of an ID: unlike in flowcharts, hyphens are part of it.
fn is_id(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

impl Parser {
    fn run(
        &mut self,
        statement: &Statement,
        read: impl FnOnce(&mut Self, &mut Cursor) -> Result<(), Fail>,
    ) -> Result<(), MermaidError> {
        let mut cursor = Cursor::new(&statement.text);
        read(self, &mut cursor).map_err(|fail| locate(statement, fail))
    }

    fn header(cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let word = cur.take_while(|c| c.is_alphanumeric() || c == '-');
        if word != "architecture-beta" && word != "architecture" {
            return Err((0, format!("unsupported:{word}")));
        }
        cur.skip_ws();
        if cur.at_end() {
            Ok(())
        } else {
            cur.fail("expected the end of the line after the diagram type")
        }
    }

    fn statement(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let start = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        let keyword = cur.peek().is_some_and(char::is_whitespace);
        match word.as_str() {
            "group" if keyword => self.group(cur),
            "service" if keyword => self.service(cur),
            "junction" if keyword => self.junction(cur),
            _ => {
                cur.set_pos(start);
                self.edge(cur)
            }
        }
    }

    /// `id`, then `(icon)` and `[title]`, each when written.
    fn declaration(
        cur: &mut Cursor,
        what: &str,
    ) -> Result<(String, Option<String>, Option<String>), Fail> {
        cur.skip_ws();
        let id = cur.take_while(is_id);
        if id.is_empty() {
            return cur.fail(format!("`{what}` needs an ID"));
        }
        cur.skip_ws();
        let mut icon = None;
        if cur.peek() == Some('(') {
            cur.advance(1);
            let name = cur.take_while(|c| c != ')');
            if cur.peek() != Some(')') {
                return cur.fail("the icon is not closed with `)`");
            }
            cur.advance(1);
            icon = Some(name.trim().to_owned()).filter(|n| !n.is_empty());
            cur.skip_ws();
        }
        let title = if cur.peek() == Some('[') {
            cur.advance(1);
            let mut quoted = false;
            let text = cur.take_while(|c| {
                quoted ^= c == '"';
                quoted || c != ']'
            });
            if cur.peek() != Some(']') {
                return cur.fail("the title is not closed with `]`");
            }
            cur.advance(1);
            Some(clean_label(&text))
        } else {
            None
        };
        Ok((id, icon, title))
    }

    /// The `in group` that ends a declaration.
    fn parent(&self, cur: &mut Cursor) -> Result<Option<String>, Fail> {
        cur.skip_ws();
        if cur.at_end() {
            return Ok(None);
        }
        if cur.take_while(char::is_alphabetic) != "in" {
            return cur.fail("expected `in` and a group, or the end of the line");
        }
        cur.skip_ws();
        let at = cur.pos();
        let parent = cur.take_while(is_id);
        match self.names.get(&parent) {
            Some(Named::Group) => Ok(Some(parent)),
            Some(Named::Node) => Err((at, format!("`{parent}` is not a group"))),
            None => Err((at, format!("unknown group `{parent}`"))),
        }
    }

    fn name(&mut self, id: &str, kind: Named, at: usize) -> Result<(), Fail> {
        if self.names.insert(id.to_owned(), kind).is_some() {
            return Err((at, format!("`{id}` is already defined")));
        }
        Ok(())
    }

    fn group(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let (id, icon, title) = Self::declaration(cur, "group")?;
        let parent = self.parent(cur)?;
        self.name(&id, Named::Group, at)?;
        self.chart.groups.push(Group {
            title: title.unwrap_or_else(|| id.clone()),
            id,
            icon,
            parent,
        });
        Ok(())
    }

    fn service(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let (id, icon, title) = Self::declaration(cur, "service")?;
        let parent = self.parent(cur)?;
        self.name(&id, Named::Node, at)?;
        self.chart.services.push(Service {
            title: title.unwrap_or_else(|| id.clone()),
            id,
            icon,
            parent,
        });
        Ok(())
    }

    fn junction(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let id = cur.take_while(is_id);
        if id.is_empty() {
            return cur.fail("`junction` needs an ID");
        }
        let parent = self.parent(cur)?;
        self.name(&id, Named::Node, at)?;
        self.chart.junctions.push(Junction { id, parent });
        Ok(())
    }

    fn side(cur: &mut Cursor) -> Result<Side, Fail> {
        let side = match cur.peek() {
            Some('L') => Side::Left,
            Some('R') => Side::Right,
            Some('T') => Side::Top,
            Some('B') => Side::Bottom,
            _ => return cur.fail("expected a side: `L`, `R`, `T` or `B`"),
        };
        cur.advance(1);
        Ok(side)
    }

    /// `id{group}`, checked to name what it says.
    fn target(&self, cur: &mut Cursor) -> Result<(String, bool), Fail> {
        let at = cur.pos();
        let id = cur.take_while(is_id);
        if id.is_empty() {
            return cur.fail("expected a service, junction or group");
        }
        let group = cur.starts_with(GROUP_MARK);
        if group {
            cur.advance(GROUP_MARK.len());
        }
        match (self.names.get(&id), group) {
            (Some(Named::Group), true) | (Some(Named::Node), false) => Ok((id, group)),
            (Some(Named::Node), true) => Err((at, format!("`{id}` is not a group"))),
            (Some(Named::Group), false) => {
                Err((at, format!("`{id}` is a group: write `{id}{{group}}`")))
            }
            (None, _) => Err((at, format!("unknown `{id}`"))),
        }
    }

    /// `a:R -- L:b`, `a{group}:B --> T:b{group}`, `a:R <--> L:b`.
    fn edge(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (from_id, from_group) = self.target(cur)?;
        if cur.peek() != Some(':') {
            return cur.fail("expected `:` and a side after the service");
        }
        cur.advance(1);
        let from_side = Self::side(cur)?;
        cur.skip_ws();
        let arrow_from = cur.peek() == Some('<');
        if arrow_from {
            cur.advance(1);
        }
        if cur.take_while(|c| c == '-').chars().count() < 2 {
            return cur.fail("expected `--`");
        }
        let arrow_to = cur.peek() == Some('>');
        if arrow_to {
            cur.advance(1);
        }
        cur.skip_ws();
        let to_side = Self::side(cur)?;
        if cur.peek() != Some(':') {
            return cur.fail("expected `:` and a service after the side");
        }
        cur.advance(1);
        let (to_id, to_group) = self.target(cur)?;
        cur.skip_ws();
        if !cur.at_end() {
            return cur.fail("expected the end of the line after the edge");
        }
        self.chart.edges.push(Edge {
            from: End {
                id: from_id,
                side: from_side,
                group: from_group,
            },
            to: End {
                id: to_id,
                side: to_side,
                group: to_group,
            },
            arrow_from,
            arrow_to,
        });
        Ok(())
    }
}

/// The short names Iconify and AWS use, and what the artwork calls them.
const AWS_NAMES: &[(&str, &str)] = &[
    ("alb", "elastic-load-balancing"),
    ("apigateway", "api-gateway"),
    ("ebs", "elastic-block-store"),
    ("ecr", "elastic-container-registry"),
    ("ecs", "elastic-container-service"),
    ("eks", "elastic-kubernetes-service"),
    ("elb", "elastic-load-balancing"),
    ("kms", "key-management-service"),
    ("nlb", "elastic-load-balancing"),
    ("route53", "route-53"),
    ("s3", "simple-storage-service"),
    ("secretsmanager", "secrets-manager"),
    ("ses", "simple-email-service"),
    ("sns", "simple-notification-service"),
    ("sqs", "simple-queue-service"),
    ("stepfunctions", "step-functions"),
];

/// The shape and isometric icon of a service's icon as written.
///
/// The built-ins: `server`, `database`, `disk`, `cloud`, `internet`. Others name an icon of the
/// artwork: `aws:lambda`, `logos:aws-lambda` or `aws-lambda` is `aws/lambda` (short names such as `s3`, `sqs`, `elb`
/// and `ecs` are the artwork's `simple-storage-service` and so on); `cncf:argo` is
/// `cncf/argo`; `k8s:pod` is `k8s/pod`.
#[must_use]
pub fn icon(written: Option<&str>) -> (NodeShape, Option<String>) {
    let catalog = |name: &str| Some(format!("catalog/{name}"));
    match written {
        None | Some("server") => (NodeShape::Rectangle, catalog("server/server-cube")),
        Some("database") => (NodeShape::Cylinder, catalog("server/storage-server-ssd")),
        Some("disk") => (NodeShape::Cylinder, catalog("server/storage-server-hdd")),
        Some("cloud") => (NodeShape::Cloud, catalog("cloud/cloud_cyan_front")),
        Some("internet") => (NodeShape::Cloud, catalog("cloud/cloud_white_front")),
        Some(name) => {
            let (prefix, rest) = name.split_once(':').unwrap_or(("", name));
            let key = match (prefix, rest.strip_prefix("aws-")) {
                ("aws" | "logos", _) | ("", Some(_)) => {
                    let service = rest.strip_prefix("aws-").unwrap_or(rest);
                    let service = AWS_NAMES
                        .iter()
                        .find_map(|(short, full)| (*short == service).then_some(*full))
                        .unwrap_or(service);
                    format!("aws/{service}")
                }
                ("cncf", _) => format!("cncf/{rest}"),
                ("k8s" | "kubernetes", _) => format!("k8s/{rest}"),
                _ => name.to_owned(),
            };
            (NodeShape::Rectangle, Some(key))
        }
    }
}

/// Draw `chart`.
#[must_use]
pub fn to_document(chart: &Architecture) -> Graph {
    // Ports: one per side an edge uses on a node.
    let mut sides: BTreeMap<&str, Vec<Side>> = BTreeMap::new();
    for edge in &chart.edges {
        for end in [&edge.from, &edge.to] {
            if !end.group {
                let used = sides.entry(end.id.as_str()).or_default();
                if !used.contains(&end.side) {
                    used.push(end.side);
                }
            }
        }
    }
    let ports = |id: &str| -> Vec<PortSpec> {
        sides
            .get(id)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(order, side)| PortSpec {
                id: side.letter().to_string(),
                label: String::new(),
                side: side.port_side(),
                order,
            })
            .collect()
    };
    let node = |id: &str, label: &str, shape, icon, size: Option<f64>| NodeSpec {
        id: id.to_owned(),
        label: label.to_owned(),
        shape,
        width: size,
        height: size,
        near: None,
        pinned: None,
        ports: ports(id),
        detail_lines: Vec::new(),
        style: VisualStyle {
            icon,
            ..VisualStyle::default()
        },
    };
    let nodes_in = |parent: Option<&str>| -> Vec<NodeSpec> {
        let services = chart
            .services
            .iter()
            .filter(|s| s.parent.as_deref() == parent)
            .map(|s| {
                let (shape, icon) = icon(s.icon.as_deref());
                node(&s.id, &s.title, shape, icon, None)
            });
        let junctions = chart
            .junctions
            .iter()
            .filter(|j| j.parent.as_deref() == parent)
            .map(|j| node(&j.id, "", NodeShape::Circle, None, Some(JUNCTION)));
        services.chain(junctions).collect()
    };
    let edges = chart
        .edges
        .iter()
        .enumerate()
        .map(|(index, edge)| {
            let end = |end: &End| {
                if end.group {
                    EndpointRef::node(end.id.clone())
                } else {
                    EndpointRef::port(end.id.clone(), end.side.letter().to_string())
                }
            };
            let (source, target) = if edge.arrow_from && !edge.arrow_to {
                (&edge.to, &edge.from)
            } else {
                (&edge.from, &edge.to)
            };
            EdgeSpec {
                id: format!("e{index}"),
                source: end(source),
                target: end(target),
                label: None,
                directed: edge.arrow_from || edge.arrow_to,
                bidirectional: edge.arrow_from && edge.arrow_to,
                style: if edge.from.group || edge.to.group {
                    // Between groups: dashed, so it is not mistaken for a link of two services.
                    EdgeVisualStyle {
                        stroke_dash: Some(GROUP_DASH),
                        stroke_width: Some(GROUP_WIDTH),
                        ..EdgeVisualStyle::default()
                    }
                } else {
                    EdgeVisualStyle::default()
                },
            }
        })
        .collect();

    // Edges mostly leaving by the sides flow across; otherwise down.
    let horizontal = chart
        .edges
        .iter()
        .filter(|e| e.from.side.horizontal() && e.to.side.horizontal())
        .count();
    let direction = if horizontal.saturating_mul(2) > chart.edges.len() {
        FlowDirection::Right
    } else {
        FlowDirection::Down
    };

    Graph {
        doc: GraphDocument {
            title: chart.title.clone(),
            direction,
            root_nodes: nodes_in(None),
            containers: chart
                .groups
                .iter()
                .filter(|g| g.parent.is_none())
                .map(|g| container(g, chart, &nodes_in))
                .collect(),
            edges,
        },
        warnings: Vec::new(),
    }
}

/// Group `group` with what is in it.
fn container(
    group: &Group,
    chart: &Architecture,
    nodes_in: &dyn Fn(Option<&str>) -> Vec<NodeSpec>,
) -> ContainerSpec {
    ContainerSpec {
        id: group.id.clone(),
        label: group.title.clone(),
        direction: None,
        grid: None,
        near: None,
        pinned: None,
        style: VisualStyle {
            icon: group.icon.as_deref().and_then(|i| icon(Some(i)).1),
            ..VisualStyle::default()
        },
        nodes: nodes_in(Some(&group.id)),
        containers: chart
            .groups
            .iter()
            .filter(|g| g.parent.as_deref() == Some(&group.id))
            .map(|g| container(g, chart, nodes_in))
            .collect(),
    }
}

/// Dash length of an edge between groups.
const GROUP_DASH: f64 = 6.0;
/// Stroke width of an edge between groups.
const GROUP_WIDTH: f64 = 2.5;

/// Side of a junction's dot.
const JUNCTION: f64 = 10.0;
