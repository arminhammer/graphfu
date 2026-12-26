//! Builds a [`GraphDocument`] from D2's compiled graph.

use super::blocks;
use graphfu_engine::num::Cast as _;
use graphfu_engine::{
    ContainerSpec, EdgeMarker, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection,
    GraphDocument, GridSpec, NodeShape, NodeSpec, PinnedPosition, PortSide, PortSpec, VisualStyle,
};
use serde_json::Value;

use super::compile::{Compiled, Extras, key};

/// The non-empty string at `pointer`.
fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn list<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn index(value: &Value, name: &str) -> Option<usize> {
    usize::try_from(value.get(name)?.as_u64()?).ok()
}

fn number(attributes: &Value, name: &str) -> Option<f64> {
    text(attributes, &format!("/{name}/value"))?.parse().ok()
}

fn count(attributes: &Value, name: &str) -> Option<usize> {
    number(attributes, name)
        .filter(|n| *n >= 1.0)
        .map(|n| n.round().to_usize())
}

fn icon(attributes: &Value) -> Option<String> {
    let url = attributes.get("icon").filter(|v| !v.is_null())?;
    let part = |name: &str| text(url, &format!("/{name}")).unwrap_or_default();
    let (scheme, host, path) = (part("Scheme"), part("Host"), part("Path"));
    let query = part("RawQuery");
    let mut link = match (scheme.is_empty(), part("Opaque")) {
        (true, _) => format!("{host}{path}"),
        (false, "") => format!("{scheme}://{host}{path}"),
        (false, opaque) => format!("{scheme}:{opaque}"),
    };
    if !query.is_empty() {
        link = format!("{link}?{query}");
    }
    Some(link)
}

#[expect(
    clippy::field_reassign_with_default,
    reason = "`VisualStyle` is non-exhaustive, so it has no literal form here"
)]
fn style(attributes: &Value) -> VisualStyle {
    let word = |name: &str| text(attributes, &format!("/style/{name}/value")).map(str::to_owned);
    let real = |name: &str| word(name).and_then(|v| v.parse().ok());
    let flag = |name: &str| word(name).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let mut style = VisualStyle::default();
    style.fill = word("fill");
    style.stroke = word("stroke");
    style.font_color = word("fontColor");
    style.stroke_width = real("strokeWidth");
    style.stroke_dash = real("strokeDash");
    style.border_radius = real("borderRadius");
    style.font_size = real("fontSize");
    style.opacity = real("opacity");
    style.bold = flag("bold");
    style.italic = flag("italic");
    style.double_border = flag("doubleBorder");
    style.shadow = flag("shadow");
    style.multiple = flag("multiple");
    style.three_d = flag("3d");
    style.animated = flag("animated");
    style.icon = icon(attributes);
    style
}

/// The mark D2 draws for an arrowhead's `shape` and `style.filled`.
fn marker(arrowhead: &Value) -> EdgeMarker {
    let filled = |default: bool| {
        text(arrowhead, "/style/filled/value").map_or(default, |v| v.eq_ignore_ascii_case("true"))
    };
    let pick = |solid: bool, hollow, full| if solid { full } else { hollow };
    match text(arrowhead, "/shape/value").unwrap_or_default() {
        "diamond" => pick(
            filled(false),
            EdgeMarker::Diamond,
            EdgeMarker::DiamondFilled,
        ),
        "circle" => pick(filled(false), EdgeMarker::Circle, EdgeMarker::CircleFilled),
        "box" => pick(filled(false), EdgeMarker::Box, EdgeMarker::BoxFilled),
        "cross" => EdgeMarker::Cross,
        "cf-one" => EdgeMarker::One,
        "cf-one-required" => EdgeMarker::OneRequired,
        "cf-many" => EdgeMarker::Many,
        "cf-many-required" => EdgeMarker::ManyRequired,
        "none" => EdgeMarker::Unmarked,
        "arrow" => EdgeMarker::Arrow,
        _ => pick(filled(true), EdgeMarker::Triangle, EdgeMarker::Arrow),
    }
}

/// Column or member lines of a table or class, and a table's ports.
fn rows(object: &Value, public: &[String]) -> (Vec<String>, Vec<PortSpec>) {
    let (mut lines, mut ports) = (Vec::new(), Vec::new());
    for (order, column) in list(object, "/sql_table/columns").iter().enumerate() {
        let name = text(column, "/name/label").unwrap_or_default();
        let kind = text(column, "/type/label").unwrap_or("any");
        let constraints: Vec<&str> = list(column, "/constraint")
            .iter()
            .filter_map(Value::as_str)
            // D2 hyphenates the two keys; show them as D2 sources write them.
            .map(|c| match c {
                "primary-key" => "primary_key",
                "foreign-key" => "foreign_key",
                other => other,
            })
            .collect();
        let line = if constraints.is_empty() {
            format!("{name}: {kind}")
        } else {
            format!("{name}: {kind} [{}]", constraints.join(", "))
        };
        lines.push(line.clone());
        ports.push(PortSpec {
            id: name.to_owned(),
            label: line,
            side: if order.is_multiple_of(2) {
                PortSide::Right
            } else {
                PortSide::Left
            },
            order,
        });
    }
    let members = list(object, "/class/fields")
        .iter()
        .chain(list(object, "/class/methods"));
    for member in members {
        let name = text(member, "/name").unwrap_or_default();
        let mark = match text(member, "/visibility") {
            Some("private") => "-",
            Some("protected") => "#",
            _ if public.iter().any(|p| p == name) => "+",
            _ => "",
        };
        match text(member, "/type").or_else(|| text(member, "/return")) {
            Some(kind) => lines.push(format!("{mark}{name}: {kind}")),
            None => lines.push(format!("{mark}{name}")),
        }
    }
    (lines, ports)
}

enum Item {
    Node(NodeSpec),
    Container(ContainerSpec),
}

/// Draw a markdown or LaTeX text block as the typeset picture of itself.
fn typeset(node: &mut NodeSpec, language: &str) {
    if node.shape != NodeShape::Text {
        return;
    }
    let Some(block) = blocks::render(language, &node.label, &node.style) else {
        return;
    };
    node.shape = NodeShape::Image;
    node.label = String::new();
    node.width = node.width.or(Some(block.width));
    node.height = node.height.or(Some(block.height));
    node.style.icon = Some(block.href);
}

struct Boxes<'a> {
    compiled: &'a Compiled,
    /// D2's absolute IDs, quoted and escaped where the name needs it.
    ids: Vec<String>,
    /// The same paths spelled by bare names, as the extensions are keyed.
    paths: Vec<String>,
    children: Vec<Vec<usize>>,
}

impl Boxes<'_> {
    fn object(&self, at: usize) -> &Value {
        list(&self.compiled.source, "/objects")
            .get(at)
            .unwrap_or(&Value::Null)
    }

    fn id(&self, at: usize) -> String {
        self.ids.get(at).cloned().unwrap_or_default()
    }

    /// Members written with a `+` in the box or its classes.
    fn public_marks(&self, path: &str, attributes: &Value) -> Vec<String> {
        list(attributes, "/classes")
            .iter()
            .filter_map(Value::as_str)
            .map(|class| key(&format!("classes.{class}")))
            .chain([key(path)])
            .filter_map(|name| self.compiled.extras.get(&name))
            .flat_map(|extras| extras.public.iter().cloned())
            .collect()
    }

    /// The box's style, with the extensions of its classes and then its own.
    fn style(&self, path: &str, attributes: &Value) -> VisualStyle {
        let mut style = style(attributes);
        let classes = list(attributes, "/classes")
            .iter()
            .filter_map(Value::as_str)
            .map(|class| key(&format!("classes.{class}")));
        for name in classes.chain([key(path)]) {
            let Some(Extras { led, elevation, .. }) = self.compiled.extras.get(&name) else {
                continue;
            };
            if !led.is_empty() {
                style.led.clone_from(led);
            }
            style.elevation = elevation.or(style.elevation);
        }
        style
    }

    fn item(&self, at: usize) -> Item {
        let object = self.object(at);
        let attributes = object.get("attributes").unwrap_or(&Value::Null);
        let id = self.id(at);
        let label = text(attributes, "/label/value")
            .unwrap_or_default()
            .to_owned();
        let shape = NodeShape::from_d2_name(text(attributes, "/shape/value").unwrap_or_default());
        let (left, top) = (number(attributes, "left"), number(attributes, "top"));
        let pinned = (left.is_some() || top.is_some()).then_some(PinnedPosition { left, top });
        let near: Vec<&str> = list(attributes, "/near_key/path")
            .iter()
            .filter_map(|part| part.as_object()?.values().next())
            .filter_map(|part| text(part, "/value/0/string"))
            .collect();
        let near = (!near.is_empty()).then(|| near.join("."));
        let path = self.paths.get(at).map_or("", String::as_str);
        let style = self.style(path, attributes);
        let children = self.children.get(at).map_or(&[][..], Vec::as_slice);
        let tabular = matches!(shape, NodeShape::SqlTable | NodeShape::Class);

        if !tabular && !children.is_empty() {
            let columns = count(attributes, "gridColumns");
            let grid_rows = count(attributes, "gridRows");
            let gap = number(attributes, "gridGap").filter(|g| *g >= 0.0);
            let grid = (columns.is_some() || grid_rows.is_some() || gap.is_some()).then(|| {
                let mut grid = GridSpec::default();
                grid.columns = columns;
                grid.rows = grid_rows;
                grid.gap = gap.unwrap_or(grid.gap);
                grid
            });
            let (mut nodes, mut containers) = (Vec::new(), Vec::new());
            for &child in children {
                match self.item(child) {
                    Item::Node(node) => nodes.push(node),
                    Item::Container(container) => containers.push(container),
                }
            }
            let direction =
                text(attributes, "/direction/value").and_then(FlowDirection::from_keyword);
            return Item::Container(ContainerSpec {
                id,
                label,
                direction,
                grid,
                near,
                pinned,
                style,
                nodes,
                containers,
            });
        }

        let (detail_lines, ports) = rows(object, &self.public_marks(path, attributes));
        let mut node = NodeSpec {
            id,
            label,
            shape,
            width: number(attributes, "width"),
            height: number(attributes, "height"),
            near,
            pinned,
            ports,
            detail_lines,
            style,
        };
        if let Some(language) = text(attributes, "/language") {
            typeset(&mut node, language);
        }
        Item::Node(node)
    }

    fn edge(&self, at: usize, edge: &Value) -> Option<EdgeSpec> {
        let graph = &self.compiled.graph;
        let columns = list(graph, "/edge_table_columns").get(at);
        let end = |name: &str| {
            let node = index(edge, name)?;
            let port = columns.and_then(|c| index(c, name)).and_then(|column| {
                text(
                    self.object(node),
                    &format!("/sql_table/columns/{column}/name/label"),
                )
            });
            let id = self.ids.get(node)?.clone();
            Some(match port {
                Some(port) => EndpointRef::port(id, port),
                None => EndpointRef::node(id),
            })
        };
        let (mut source, mut target) = (end("source")?, end("target")?);
        let arrows = list(graph, "/edge_arrows").get(at);
        let arrow = |name: &str| arrows.and_then(|a| a.get(name)) == Some(&Value::Bool(true));
        let (at_source, at_target) = (arrow("source"), arrow("target"));
        let reversed = at_source && !at_target;
        if reversed {
            std::mem::swap(&mut source, &mut target);
        }
        let record = list(&self.compiled.source, "/edges").get(at);
        let mut ends = [
            record.and_then(|e| e.get("srcArrowhead")),
            record.and_then(|e| e.get("dstArrowhead")),
        ];
        if reversed {
            ends.reverse();
        }
        let [tail, head] = ends.map(|end| end.map_or(EdgeMarker::Arrow, marker));
        let [tail_label, head_label] = ends.map(|end| {
            end.and_then(|e| text(e, "/label/value"))
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        });
        let attributes = list(&self.compiled.source, "/edges")
            .get(at)
            .and_then(|e| e.get("attributes"))
            .unwrap_or(&Value::Null);
        let drawn = style(attributes);
        let look = EdgeVisualStyle {
            stroke: drawn.stroke,
            font_color: drawn.font_color,
            stroke_width: drawn.stroke_width,
            stroke_dash: drawn.stroke_dash,
            animated: drawn.animated,
            head,
            tail: (tail != head).then_some(tail),
            head_label,
            tail_label,
            ..EdgeVisualStyle::default()
        };
        Some(EdgeSpec {
            id: format!("e{at}"),
            source,
            target,
            label: text(attributes, "/label/value").map(str::to_owned),
            directed: at_source || at_target,
            bidirectional: at_source && at_target,
            style: look,
        })
    }
}

/// The style of the diagram as a whole, when the source gives it one.
pub(super) fn frame(compiled: &Compiled) -> Option<VisualStyle> {
    let root = compiled.source.pointer("/root/attributes")?;
    Some(style(root)).filter(|s| *s != VisualStyle::default())
}

pub(super) fn lower(compiled: &Compiled) -> GraphDocument {
    let nodes = list(&compiled.graph, "/nodes");
    let objects = list(&compiled.source, "/objects");
    let ids: Vec<String> = nodes
        .iter()
        .map(|n| text(n, "/external_id").unwrap_or_default().to_owned())
        .collect();
    let mut paths: Vec<String> = Vec::with_capacity(nodes.len());
    let mut children = vec![Vec::new(); nodes.len()];
    let mut roots = Vec::new();
    // Parents come before their children.
    for (at, node) in nodes.iter().enumerate() {
        let name = objects
            .get(at)
            .and_then(|o| text(o, "/id_val"))
            .unwrap_or_default();
        let parent = index(node, "parent");
        paths.push(
            parent
                .and_then(|p| paths.get(p))
                .map_or_else(|| name.to_owned(), |parent| format!("{parent}.{name}")),
        );
        match parent.and_then(|p| children.get_mut(p)) {
            Some(siblings) => siblings.push(at),
            None => roots.push(at),
        }
    }
    let boxes = Boxes {
        compiled,
        ids,
        paths,
        children,
    };
    let mut doc = GraphDocument::default();
    for at in roots {
        match boxes.item(at) {
            Item::Node(node) => doc.root_nodes.push(node),
            Item::Container(container) => doc.containers.push(container),
        }
    }
    doc.edges = list(&compiled.graph, "/edges")
        .iter()
        .enumerate()
        .filter_map(|(at, edge)| boxes.edge(at, edge))
        .collect();
    let root = compiled
        .source
        .pointer("/root/attributes")
        .unwrap_or(&Value::Null);
    doc.direction = text(root, "/direction/value")
        .and_then(FlowDirection::from_keyword)
        .unwrap_or_default();
    doc.title = text(root, "/label/value").map(str::to_owned).or_else(|| {
        doc.root_nodes
            .iter()
            .find(|n| n.id == "title" && n.shape == NodeShape::Text)
            .map(|n| n.label.clone())
    });
    doc
}
