//! Builds a [`GraphDocument`] from D2's compiled graph.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use super::blocks;
use super::sequence::{self, Drawing, Script, Span, Step};
use graphfu_engine::layout::sizing::estimate_text_box;
use graphfu_engine::num::Cast as _;
use graphfu_engine::{
    ContainerSpec, EdgeMarker, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection,
    GraphDocument, GridSpec, NodeShape, NodeSpec, PinnedPosition, PortSide, PortSpec, VisualStyle,
};
use serde_json::Value;

use super::compile::{Compiled, Extras, Outline, Written, key};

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

/// Where D2 was told to put a box.
fn placement(attributes: &Value) -> (Option<String>, Option<PinnedPosition>) {
    let (left, top) = (number(attributes, "left"), number(attributes, "top"));
    let pinned = (left.is_some() || top.is_some()).then_some(PinnedPosition { left, top });
    let near: Vec<&str> = list(attributes, "/near_key/path")
        .iter()
        .filter_map(|part| part.as_object()?.values().next())
        .filter_map(|part| text(part, "/value/0/string"))
        .collect();
    let near = (!near.is_empty()).then(|| near.join("."));
    (near, pinned)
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
    roots: Vec<usize>,
    /// Whether to place sequence diagrams here, rather than leave them to the engine.
    draw_sequences: bool,
    sequences: RefCell<Vec<Framed>>,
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
        let (near, pinned) = placement(attributes);
        let path = self.paths.get(at).map_or("", String::as_str);
        let style = self.style(path, attributes);
        let children = self.children.get(at).map_or(&[][..], Vec::as_slice);
        let tabular = matches!(shape, NodeShape::SqlTable | NodeShape::Class);

        if self.draw_sequences && is_sequence(attributes) {
            let drawing = sequence::draw(&self.script(Some(at)));
            let title = estimate_text_box(&label, 13.0).0 + 24.0;
            let placeholder = NodeSpec {
                id: id.clone(),
                label: String::new(),
                shape: NodeShape::Rectangle,
                width: Some(drawing.width.max(title)),
                height: Some(drawing.height + HEADER),
                near,
                pinned,
                ports: Vec::new(),
                detail_lines: Vec::new(),
                style,
            };
            self.sequences
                .borrow_mut()
                .push(Framed { id, label, drawing });
            return Item::Node(placeholder);
        }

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

        Item::Node(self.leaf(at))
    }

    /// The box itself, whatever it holds.
    fn leaf(&self, at: usize) -> NodeSpec {
        let object = self.object(at);
        let attributes = object.get("attributes").unwrap_or(&Value::Null);
        let id = self.id(at);
        let label = text(attributes, "/label/value")
            .unwrap_or_default()
            .to_owned();
        let shape = NodeShape::from_d2_name(text(attributes, "/shape/value").unwrap_or_default());
        let (near, pinned) = placement(attributes);
        let path = self.paths.get(at).map_or("", String::as_str);
        let style = self.style(path, attributes);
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
        node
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
            label_fill: drawn.fill,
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
    let boxes = boxes(compiled, false);
    document(&boxes)
}

/// The diagram as `graphfu` draws it, with its sequence diagrams already placed.
pub(super) fn lower_scene(compiled: &Compiled) -> Lowered {
    let boxes = boxes(compiled, true);
    if compiled.graph.pointer("/root_sequence_diagram") == Some(&Value::Bool(true)) {
        return Lowered::Sequence(sequence::draw(&boxes.script(None)));
    }
    let doc = document(&boxes);
    let reaching = boxes.routed().1;
    let framed = boxes.sequences.into_inner();
    Lowered::Graph(doc, Sequences { framed, reaching })
}

fn boxes(compiled: &Compiled, draw_sequences: bool) -> Boxes<'_> {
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
    Boxes {
        compiled,
        ids,
        paths,
        children,
        roots,
        draw_sequences,
        sequences: RefCell::new(Vec::new()),
    }
}

fn document(boxes: &Boxes<'_>) -> GraphDocument {
    let compiled = boxes.compiled;
    let mut doc = GraphDocument::default();
    for &at in &boxes.roots {
        match boxes.item(at) {
            Item::Node(node) => doc.root_nodes.push(node),
            Item::Container(container) => doc.containers.push(container),
        }
    }
    doc.edges = boxes.routed().0;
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

/// Height of the title above a sequence diagram inside a larger diagram.
pub(super) const HEADER: f64 = 30.0;

/// A sequence diagram that is one box of a larger diagram.
pub(crate) struct Framed {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) drawing: Drawing,
}

/// A diagram ready to be laid out.
pub(super) enum Lowered {
    /// The whole diagram is a sequence diagram, so nothing is left for the engine.
    Sequence(Drawing),
    /// What the engine lays out, and the sequence diagrams to put into its placeholders.
    Graph(GraphDocument, Sequences),
}

/// An edge routed to a sequence diagram's box in place of something inside it.
pub(crate) struct Reaching {
    pub(super) edge: String,
    /// Where it really starts and ends.
    pub(super) ends: (EndpointRef, EndpointRef),
}

/// What goes back into a diagram once the engine has laid it out.
pub(crate) struct Sequences {
    pub(super) framed: Vec<Framed>,
    pub(super) reaching: Vec<Reaching>,
}

fn is_sequence(attributes: &Value) -> bool {
    text(attributes, "/shape/value").is_some_and(|s| s.eq_ignore_ascii_case("sequence_diagram"))
}

/// One sequence diagram of the graph, while its script is written.
struct Cast<'a> {
    boxes: &'a Boxes<'a>,
    /// Boxes that send or receive a message, and those holding one that does.
    speaking: BTreeSet<usize>,
    /// The actors, by box, with their place in the row.
    actors: BTreeMap<usize, usize>,
    /// Every actor's name, as groups refer to them.
    names: BTreeSet<String>,
    /// Where each message was written, in message order.
    orders: Vec<Written>,
}

impl Cast<'_> {
    fn child(&self, at: Option<usize>, name: &str) -> Option<usize> {
        let children = match at {
            Some(at) => self.boxes.children.get(at)?,
            None => &self.boxes.roots,
        };
        children
            .iter()
            .copied()
            .find(|&child| key(&self.boxes.name(child)) == key(name))
    }

    /// A group is a box that no message touches, holding messages or naming actors.
    fn is_group(&self, at: usize, written: &Outline) -> bool {
        !self.speaking.contains(&at)
            && (!written.edges.is_empty()
                || written.fields.iter().any(|field| {
                    self.names.contains(&key(&field.name))
                        || (!field.edges.is_empty() || !field.fields.is_empty())
                            && self.is_group(at, field)
                }))
    }

    fn message(&self, written: Written) -> Option<(u64, Step)> {
        let message = self.orders.binary_search(&written).ok()?;
        Some((written.0, Step::Message(message)))
    }

    /// The notes written on an actor, or on one of its spans, and the messages between its
    /// spans written there as `a.(1 -> 2)`.
    fn notes(&self, actor: usize, at: usize, written: &Outline, steps: &mut Vec<(u64, Step)>) {
        steps.extend(
            written
                .edges
                .iter()
                .filter_map(|order| self.message(*order)),
        );
        for field in &written.fields {
            let Some(child) = self.child(Some(at), &field.name) else {
                continue;
            };
            if self.speaking.contains(&child) {
                self.notes(actor, child, field, steps);
                continue;
            }
            let mut note = self.boxes.leaf(child);
            if note.shape == NodeShape::Rectangle {
                note.shape = NodeShape::Document;
            }
            steps.push((field.order, Step::Note(actor, Box::new(note))));
        }
    }

    /// What a map of the diagram or of one of its groups says, in the order written.
    fn steps(&self, at: Option<usize>, written: &Outline) -> Vec<(u64, Step)> {
        let mut steps = Vec::new();
        steps.extend(
            written
                .edges
                .iter()
                .filter_map(|order| self.message(*order)),
        );
        for field in &written.fields {
            // Inside a group, an actor's name means that actor.
            let actor = self
                .actors
                .iter()
                .find(|(box_at, _)| key(&self.boxes.name(**box_at)) == key(&field.name));
            if let Some((&box_at, &actor)) = actor {
                self.notes(actor, box_at, field, &mut steps);
                continue;
            }
            let Some(group) = self.child(at, &field.name) else {
                continue;
            };
            let leaf = self.boxes.leaf(group);
            let inner = self.steps(Some(group), field);
            steps.push((
                field.order,
                Step::Group {
                    id: leaf.id,
                    label: leaf.label,
                    style: Box::new(leaf.style),
                    steps: in_order(inner),
                },
            ));
        }
        steps
    }
}

fn in_order(mut steps: Vec<(u64, Step)>) -> Vec<Step> {
    steps.sort_by_key(|(order, _)| *order);
    steps.into_iter().map(|(_, step)| step).collect()
}

/// Every place an edge was written under `written`.
fn written_edges(written: &Outline, into: &mut Vec<Written>) {
    into.extend(&written.edges);
    for field in &written.fields {
        written_edges(field, into);
    }
}

impl Boxes<'_> {
    fn name(&self, at: usize) -> String {
        text(self.object(at), "/id_val")
            .unwrap_or_default()
            .to_owned()
    }

    fn parent(&self, at: usize) -> Option<usize> {
        index(list(&self.compiled.graph, "/nodes").get(at)?, "parent")
    }

    /// `at` and the boxes around it, innermost first.
    fn chain(&self, at: usize) -> Vec<usize> {
        std::iter::successors(Some(at), |&at| self.parent(at)).collect()
    }

    /// The outermost sequence diagram placed here that holds `at`.
    fn frame_of(&self, at: usize) -> Option<usize> {
        self.chain(at)
            .into_iter()
            .skip(1)
            .rfind(|&at| is_sequence(self.object(at).get("attributes").unwrap_or(&Value::Null)))
    }

    /// The edges the engine routes. One drawn by a sequence diagram is not among them, and one
    /// that reaches into a sequence diagram from outside is routed to its box.
    fn routed(&self) -> (Vec<EdgeSpec>, Vec<Reaching>) {
        let (mut edges, mut reaching) = (Vec::new(), Vec::new());
        for (at, edge) in list(&self.compiled.graph, "/edges").iter().enumerate() {
            let frame = |end: &str| {
                index(edge, end)
                    .filter(|_| self.draw_sequences)
                    .and_then(|at| self.frame_of(at))
            };
            let inside = frame("source");
            if inside.is_some() && inside == frame("target") {
                continue;
            }
            let Some(mut spec) = self.edge(at, edge) else {
                continue;
            };
            let ends = (spec.source.clone(), spec.target.clone());
            let mut moved = false;
            for end in [&mut spec.source, &mut spec.target] {
                let held = self.ids.iter().position(|id| *id == end.node_id);
                if let Some(frame) = held
                    .filter(|_| self.draw_sequences)
                    .and_then(|at| self.frame_of(at))
                {
                    *end = EndpointRef::node(self.id(frame));
                    moved = true;
                }
            }
            if moved {
                reaching.push(Reaching {
                    edge: spec.id.clone(),
                    ends,
                });
            }
            edges.push(spec);
        }
        (edges, reaching)
    }

    /// The script of the sequence diagram `scope`, or of the whole diagram.
    fn script(&self, scope: Option<usize>) -> Script {
        let written = scope.map_or(Some(&self.compiled.outline), |at| {
            let mut chain = self.chain(at);
            chain.reverse();
            chain
                .into_iter()
                .try_fold(&self.compiled.outline, |map, at| {
                    let name = key(&self.name(at));
                    map.fields.iter().find(|field| key(&field.name) == name)
                })
        });
        let empty = Outline::default();
        let written = written.unwrap_or(&empty);
        let within = |at: usize| scope.is_none_or(|s| s != at && self.chain(at).contains(&s));

        let mut script = Script::default();
        let mut endpoints = BTreeSet::new();
        let edges = list(&self.compiled.graph, "/edges");
        for (at, edge) in edges.iter().enumerate() {
            let (Some(source), Some(target)) = (index(edge, "source"), index(edge, "target"))
            else {
                continue;
            };
            if !within(source) || !within(target) {
                continue;
            }
            if let Some(message) = self.edge(at, edge) {
                endpoints.extend([source, target]);
                script.messages.push(message);
            }
        }
        let mut cast = Cast {
            boxes: self,
            speaking: endpoints.iter().flat_map(|&at| self.chain(at)).collect(),
            actors: BTreeMap::new(),
            names: BTreeSet::new(),
            orders: Vec::new(),
        };
        written_edges(written, &mut cast.orders);
        cast.orders.sort_unstable();

        let kids = match scope {
            Some(at) => self.children.get(at).map_or(&[][..], Vec::as_slice),
            None => &self.roots,
        };
        // Names first: a group is told apart by naming them.
        cast.names = kids.iter().map(|&at| key(&self.name(at))).collect();
        for &at in kids {
            let name = key(&self.name(at));
            let field = written.fields.iter().find(|f| key(&f.name) == name);
            if field.is_some_and(|f| cast.is_group(at, f)) {
                continue;
            }
            let actor = self.leaf(at);
            if actor.near.is_some() {
                script.titles.push(actor);
                continue;
            }
            cast.actors.insert(at, script.actors.len());
            script.actors.push(actor);
        }
        cast.names = cast.actors.keys().map(|&at| key(&self.name(at))).collect();

        for &end in &endpoints {
            let chain = self.chain(end);
            let Some(below) = chain.iter().position(|at| cast.actors.contains_key(at)) else {
                continue;
            };
            let Some(&actor) = chain.get(below).and_then(|at| cast.actors.get(at)) else {
                continue;
            };
            for (depth, &at) in chain.iter().take(below).rev().enumerate() {
                let span = self.leaf(at);
                script.spans.insert(
                    span.id,
                    Span {
                        actor,
                        depth: depth.saturating_add(1),
                        style: span.style,
                    },
                );
            }
        }
        let mut steps = cast.steps(scope, written);
        // A message D2 made without writing it here, as a glob does, goes last.
        for message in cast.orders.len()..script.messages.len() {
            steps.push((u64::MAX, Step::Message(message)));
        }
        script.steps = in_order(steps);
        script
    }
}
