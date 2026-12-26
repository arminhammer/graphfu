//! Geometry of a D2 sequence diagram: actors in a row, their lifelines, and the messages,
//! notes, activation spans and groups down them, in the order they are written.
//!
//! D2 places these itself, whichever layout engine draws the rest of a diagram, so they do not
//! go through `graphfu`'s placement or routing.

use std::collections::BTreeMap;

use graphfu_engine::layout::sizing::{clean_display_text, compute_node_size, estimate_text_box};
use graphfu_engine::num::Cast as _;
use graphfu_engine::{
    EdgeLayout, EdgeSpec, NodeLayout, NodeShape, NodeSpec, Point, Rect, VisualStyle,
};

const MARGIN: f64 = 24.0;
/// Clear space between neighbouring actor boxes.
const ACTOR_GAP: f64 = 50.0;
/// Font size the column widths allow for in a message label.
const LABEL_SIZE: f64 = 13.0;
const SPAN_WIDTH: f64 = 12.0;
/// How far a nested span sits to the right of the one around it.
const SPAN_STEP: f64 = 6.0;
/// Reach and drop of a message from an actor to itself.
const LOOP_WIDTH: f64 = 50.0;
const LOOP_DROP: f64 = 24.0;
const GROUP_PAD: f64 = 14.0;
/// Room above a group's content for its title.
const GROUP_HEADER: f64 = 28.0;

/// One thing down the diagram.
pub(super) enum Step {
    /// The message at this index of [`Script::messages`].
    Message(usize),
    /// A note on the actor at this index of [`Script::actors`].
    Note(usize, Box<NodeSpec>),
    /// A titled frame around some steps.
    Group {
        id: String,
        label: String,
        style: Box<VisualStyle>,
        steps: Vec<Self>,
    },
}

/// An activation span: a stretch of an actor's lifeline.
pub(super) struct Span {
    pub(super) actor: usize,
    /// How many spans it sits inside, counting itself.
    pub(super) depth: usize,
    pub(super) style: VisualStyle,
}

#[derive(Default)]
pub(super) struct Script {
    /// Left to right.
    pub(super) actors: Vec<NodeSpec>,
    /// By ID, as messages name them.
    pub(super) spans: BTreeMap<String, Span>,
    pub(super) messages: Vec<EdgeSpec>,
    pub(super) steps: Vec<Step>,
    /// Boxes placed `near` an edge of the diagram, not in its row.
    pub(super) titles: Vec<NodeSpec>,
}

/// A placed sequence diagram, its top left at the origin.
pub(super) struct Drawing {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) nodes: Vec<NodeLayout>,
    pub(super) edges: Vec<EdgeLayout>,
}

fn label_box(label: Option<&str>) -> (f64, f64) {
    label.filter(|l| !l.is_empty()).map_or((0.0, 0.0), |label| {
        estimate_text_box(&clean_display_text(NodeShape::Text, label), LABEL_SIZE)
    })
}

fn placed(node: &NodeSpec, bbox: Rect, parent: Option<&str>) -> NodeLayout {
    NodeLayout {
        id: node.id.clone(),
        parent_id: parent.map(str::to_owned),
        is_container: false,
        label: node.label.clone(),
        shape: node.shape,
        bbox,
        detail_lines: node.detail_lines.clone(),
        style: node.style.clone(),
    }
}

impl Script {
    /// The actor an endpoint sits on, and how deep in its spans.
    fn end(&self, id: &str) -> Option<(usize, usize)> {
        if let Some(span) = self.spans.get(id) {
            return Some((span.actor, span.depth));
        }
        let actor = self.actors.iter().position(|a| a.id == id)?;
        Some((actor, 0))
    }

    /// Where each actor's lifeline stands: far enough apart for the boxes, the messages
    /// between them and the notes beside them.
    fn columns(&self, sizes: &[(f64, f64)]) -> Vec<f64> {
        let width = |at: usize| sizes.get(at).map_or(0.0, |s| s.0);
        // The least distance from column `.0` to column `.1`.
        let mut apart: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        let mut need = |from: usize, to: usize, distance: f64| {
            let least = apart.entry((from, to)).or_insert(distance);
            *least = least.max(distance);
        };
        for at in 1..sizes.len() {
            let left = at.saturating_sub(1);
            need(left, at, f64::midpoint(width(left), width(at)) + ACTOR_GAP);
        }
        for message in &self.messages {
            let (Some((a, _)), Some((b, _))) = (
                self.end(&message.source.node_id),
                self.end(&message.target.node_id),
            ) else {
                continue;
            };
            let (w, _) = label_box(message.label.as_deref());
            if a == b {
                need(a, a.saturating_add(1), w + LOOP_WIDTH + 30.0);
            } else {
                need(a.min(b), a.max(b), w + 40.0);
            }
        }
        let mut pending: Vec<&Step> = self.steps.iter().collect();
        while let Some(step) = pending.pop() {
            match step {
                Step::Message(_) => {}
                Step::Note(actor, note) => {
                    let half = compute_node_size(note).0 * 0.5 + 15.0;
                    if let Some(left) = actor.checked_sub(1) {
                        need(left, *actor, half + width(left) * 0.5);
                    }
                    let right = actor.saturating_add(1);
                    need(*actor, right, half + width(right) * 0.5);
                }
                Step::Group { steps, .. } => pending.extend(steps),
            }
        }
        let mut columns: Vec<f64> = Vec::with_capacity(sizes.len());
        for at in 0..sizes.len() {
            let x = apart
                .iter()
                .filter(|((_, to), _)| *to == at)
                .filter_map(|((from, _), distance)| Some(columns.get(*from)? + distance))
                .fold(0.0, f64::max);
            columns.push(x);
        }
        columns
    }
}

/// The diagram being written down, top to bottom.
struct Pen<'a> {
    script: &'a Script,
    columns: Vec<f64>,
    nodes: Vec<NodeLayout>,
    edges: Vec<EdgeLayout>,
    /// The vertical stretch each span covers.
    active: BTreeMap<&'a str, (f64, f64)>,
    y: f64,
}

impl Pen<'_> {
    fn column(&self, actor: usize) -> f64 {
        self.columns.get(actor).copied().unwrap_or_default()
    }

    /// Where a message leaves or meets an end, on the side facing `rightward`.
    fn face(&self, actor: usize, depth: usize, rightward: bool) -> f64 {
        let x = self.column(actor);
        let Some(nested) = depth.checked_sub(1) else {
            return x;
        };
        let left = x - SPAN_WIDTH * 0.5 + SPAN_STEP * nested.to_f64();
        if rightward { left + SPAN_WIDTH } else { left }
    }

    /// Stretch every span holding `id` over `y`.
    fn activate(&mut self, id: &str, y: f64) {
        let script = self.script;
        for span in script.spans.keys() {
            let holds = id == span
                || id
                    .strip_prefix(span.as_str())
                    .is_some_and(|rest| rest.starts_with('.'));
            if holds {
                let stretch = self.active.entry(span).or_insert((y, y));
                *stretch = (stretch.0.min(y), stretch.1.max(y));
            }
        }
    }

    fn message(&mut self, at: usize) -> Option<Rect> {
        let script = self.script;
        let message = script.messages.get(at)?;
        let (from, from_depth) = script.end(&message.source.node_id)?;
        let (to, to_depth) = script.end(&message.target.node_id)?;
        let (w, h) = label_box(message.label.as_deref());
        self.y += h + 16.0;
        let y = self.y;
        let (polyline, centre) = if from == to {
            let start = self.face(from, from_depth, true);
            let back = self.face(to, to_depth, true);
            let out = start.max(back) + LOOP_WIDTH;
            self.y += LOOP_DROP + 12.0;
            (
                vec![
                    Point::new(start, y),
                    Point::new(out, y),
                    Point::new(out, y + LOOP_DROP),
                    Point::new(back, y + LOOP_DROP),
                ],
                Point::new(out + w * 0.5 + 8.0, y + LOOP_DROP * 0.5),
            )
        } else {
            let rightward = self.column(to) > self.column(from);
            let start = self.face(from, from_depth, rightward);
            let end = self.face(to, to_depth, !rightward);
            self.y += 14.0;
            (
                vec![Point::new(start, y), Point::new(end, y)],
                Point::new(f64::midpoint(start, end), y - h * 0.5 - 3.0),
            )
        };
        let last = polyline.last().map_or(y, |p| p.y);
        self.activate(&message.source.node_id, y);
        self.activate(&message.target.node_id, last);
        let xs = || polyline.iter().map(|p| p.x);
        let mut left = xs().fold(f64::INFINITY, f64::min);
        let mut right = xs().fold(f64::NEG_INFINITY, f64::max);
        if w > 0.0 {
            left = left.min(centre.x - w * 0.5);
            right = right.max(centre.x + w * 0.5);
        }
        let top = y - h - 6.0;
        self.edges.push(EdgeLayout {
            id: message.id.clone(),
            source: message.source.clone(),
            target: message.target.clone(),
            label: message.label.clone(),
            label_pos: (w > 0.0).then_some(centre),
            directed: message.directed,
            bidirectional: message.bidirectional,
            polyline,
            style: message.style.clone(),
        });
        Some(Rect::new(left, top, right - left, last - top))
    }

    /// Write `steps` inside `parent`, returning the box around what they drew.
    fn write(&mut self, steps: &[Step], parent: Option<&str>) -> Option<Rect> {
        let mut around: Option<Rect> = None;
        for step in steps {
            let drawn = match step {
                Step::Message(at) => self.message(*at),
                Step::Note(actor, note) => {
                    let (w, h) = compute_node_size(note);
                    self.y += 10.0;
                    let bbox = Rect::new(self.column(*actor) - w * 0.5, self.y, w, h);
                    self.nodes.push(placed(note, bbox, parent));
                    self.y += h + 10.0;
                    Some(bbox)
                }
                Step::Group {
                    id,
                    label,
                    style,
                    steps,
                } => {
                    self.y += 10.0;
                    let top = self.y;
                    self.y += GROUP_HEADER;
                    // Listed before what it holds, so that it is painted behind.
                    let at = self.nodes.len();
                    self.nodes.push(NodeLayout {
                        id: id.clone(),
                        parent_id: parent.map(str::to_owned),
                        is_container: true,
                        label: label.clone(),
                        shape: NodeShape::Rectangle,
                        bbox: Rect::new(0.0, top, 0.0, 0.0),
                        detail_lines: Vec::new(),
                        style: style.as_ref().clone(),
                    });
                    let inner = self.write(steps, Some(id));
                    self.y += GROUP_PAD;
                    let (x, right) = inner.map_or_else(
                        || {
                            let x = self.column(0);
                            (x, x + 100.0)
                        },
                        |r| (r.x, r.right()),
                    );
                    let title = estimate_text_box(label, LABEL_SIZE).0 + 24.0;
                    let width = (right - x + 2.0 * GROUP_PAD).max(title);
                    let bbox = Rect::new(x - GROUP_PAD, top, width, self.y - top);
                    if let Some(frame) = self.nodes.get_mut(at) {
                        frame.bbox = bbox;
                    }
                    Some(bbox)
                }
            };
            around = match (around, drawn) {
                (Some(a), Some(b)) => Some(union(a, b)),
                (a, b) => a.or(b),
            };
        }
        around
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

/// Place `script`.
pub(super) fn draw(script: &Script) -> Drawing {
    let sizes: Vec<(f64, f64)> = script.actors.iter().map(compute_node_size).collect();
    let row = sizes.iter().map(|s| s.1).fold(0.0, f64::max);
    let mut pen = Pen {
        script,
        columns: script.columns(&sizes),
        nodes: Vec::new(),
        edges: Vec::new(),
        active: BTreeMap::new(),
        y: row + 20.0,
    };
    let actors: Vec<NodeLayout> = script
        .actors
        .iter()
        .zip(&sizes)
        .enumerate()
        .map(|(at, (actor, &(w, h)))| {
            // Actors stand on one line, whatever their heights.
            placed(
                actor,
                Rect::new(pen.column(at) - w * 0.5, row - h, w, h),
                None,
            )
        })
        .collect();
    pen.write(&script.steps, None);
    let end = pen.y + 20.0;

    let mut lifelines: Vec<EdgeLayout> = script
        .actors
        .iter()
        .enumerate()
        .map(|(at, actor)| {
            let x = pen.column(at);
            let mut lifeline = EdgeLayout {
                id: format!("lifeline:{}", actor.id),
                source: graphfu_engine::EndpointRef::node(actor.id.clone()),
                target: graphfu_engine::EndpointRef::node(actor.id.clone()),
                label: None,
                label_pos: None,
                directed: false,
                bidirectional: false,
                polyline: vec![Point::new(x, row), Point::new(x, end)],
                style: graphfu_engine::EdgeVisualStyle::default(),
            };
            lifeline.style.lifeline = true;
            lifeline.style.stroke.clone_from(&actor.style.stroke);
            lifeline.style.stroke_width = Some(1.2);
            lifeline.style.stroke_dash = Some(6.0);
            lifeline
        })
        .collect();

    // Outer spans first, so that the ones inside them are painted over them.
    let mut spans: Vec<(&&str, &(f64, f64))> = pen.active.iter().collect();
    spans.sort_by_key(|(id, _)| script.spans.get(**id).map_or(0, |s| s.depth));
    let spans: Vec<NodeLayout> = spans
        .into_iter()
        .filter_map(|(&id, &(top, bottom))| {
            let span = script.spans.get(id)?;
            let x = pen.face(span.actor, span.depth, false);
            Some(NodeLayout {
                id: id.to_owned(),
                parent_id: None,
                is_container: false,
                label: String::new(),
                shape: NodeShape::Rectangle,
                bbox: Rect::new(x, top - 6.0, SPAN_WIDTH, (bottom - top + 12.0).max(24.0)),
                detail_lines: Vec::new(),
                style: span.style.clone(),
            })
        })
        .collect();

    lifelines.append(&mut pen.edges);
    let mut nodes = actors;
    nodes.append(&mut pen.nodes);
    nodes.extend(spans);
    settle(nodes, lifelines, &script.titles)
}

/// Move the whole drawing to sit a margin in from the origin.
fn settle(mut nodes: Vec<NodeLayout>, mut edges: Vec<EdgeLayout>, titles: &[NodeSpec]) -> Drawing {
    let labels = edges.iter().filter_map(|e| {
        let at = e.label_pos?;
        let (w, h) = label_box(e.label.as_deref());
        Some(Rect::new(at.x - w * 0.5, at.y - h * 0.5, w, h))
    });
    let points = edges
        .iter()
        .flat_map(|e| e.polyline.iter().map(|p| Rect::new(p.x, p.y, 0.0, 0.0)));
    let around = nodes
        .iter()
        .map(|n| n.bbox)
        .chain(labels)
        .chain(points)
        .reduce(union)
        .unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0));
    let around = place_titles(&mut nodes, titles, around);
    let (dx, dy) = (MARGIN - around.x, MARGIN - around.y);
    for node in &mut nodes {
        node.bbox.x += dx;
        node.bbox.y += dy;
    }
    for edge in &mut edges {
        for p in edge.polyline.iter_mut().chain(edge.label_pos.as_mut()) {
            p.x += dx;
            p.y += dy;
        }
    }
    Drawing {
        width: around.width + 2.0 * MARGIN,
        height: around.height + 2.0 * MARGIN,
        nodes,
        edges,
    }
}

/// Put each title beside the diagram, on the side its `near` names, and return the box
/// around everything.
fn place_titles(nodes: &mut Vec<NodeLayout>, titles: &[NodeSpec], mut around: Rect) -> Rect {
    for title in titles {
        let near = title.near.as_deref().unwrap_or_default();
        let (w, h) = compute_node_size(title);
        let across = if near.ends_with("-left") {
            around.x
        } else if near.ends_with("-right") {
            around.right() - w
        } else {
            around.x + (around.width - w) * 0.5
        };
        let (x, y) = if near.starts_with("top") {
            (across, around.y - h - 16.0)
        } else if near.starts_with("bottom") {
            (across, around.bottom() + 16.0)
        } else if near.ends_with("-left") {
            (around.x - w - 16.0, around.y + (around.height - h) * 0.5)
        } else {
            (around.right() + 16.0, around.y + (around.height - h) * 0.5)
        };
        let bbox = Rect::new(x, y, w, h);
        nodes.push(placed(title, bbox, None));
        around = union(around, bbox);
    }
    around
}

#[cfg(test)]
mod tests {
    use super::super::{Plan, plan, splice};
    use graphfu_engine::{EdgeLayout, LayoutResult, NodeLayout, Rect, StrategyKind};

    const SOURCE: &str = "shape: sequence_diagram\n\
        alice; bob; carol\n\
        alice -> bob: hello\n\
        alice.first note\n\
        retry: {\n  bob -> carol.work: ask\n  carol.work -> bob: answer\n}\n\
        bob -> bob: think\n";

    fn placed(source: &str) -> LayoutResult {
        match plan(source).unwrap() {
            Plan::Placed(layout) => layout,
            Plan::Lay(..) => panic!("not placed as a sequence diagram"),
        }
    }

    fn node<'a>(layout: &'a LayoutResult, id: &str) -> &'a NodeLayout {
        layout.nodes.iter().find(|n| n.id == id).unwrap()
    }

    fn message<'a>(layout: &'a LayoutResult, label: &str) -> &'a EdgeLayout {
        let named = |e: &&EdgeLayout| e.label.as_deref() == Some(label);
        layout.edges.iter().find(named).unwrap()
    }

    fn height(edge: &EdgeLayout) -> f64 {
        edge.polyline.first().unwrap().y
    }

    fn holds(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x
            && inner.right() <= outer.right()
            && inner.y >= outer.y
            && inner.bottom() <= outer.bottom()
    }

    #[test]
    fn a_sequence_diagram_runs_across_in_actors_and_down_in_the_order_written() {
        let layout = placed(SOURCE);
        let x = |id| node(&layout, id).bbox.center().x;
        assert!(x("alice") < x("bob") && x("bob") < x("carol"));
        let note = node(&layout, "alice.first note").bbox;
        let group = node(&layout, "retry").bbox;
        assert!(height(message(&layout, "hello")) < note.y);
        assert!(note.bottom() <= group.y);
        assert!(height(message(&layout, "ask")) < height(message(&layout, "answer")));
        assert!(height(message(&layout, "think")) > group.bottom());
    }

    #[test]
    fn a_group_frames_its_messages_and_a_span_covers_them() {
        let layout = placed(SOURCE);
        let group = node(&layout, "retry").bbox;
        for label in ["ask", "answer"] {
            for p in &message(&layout, label).polyline {
                assert!(group.x < p.x && p.x < group.right(), "{label} at {p:?}");
                assert!(group.y < p.y && p.y < group.bottom(), "{label} at {p:?}");
            }
        }
        let span = node(&layout, "carol.work").bbox;
        assert!(holds(group, span), "{span:?} in {group:?}");
        let ask = message(&layout, "ask").polyline.last().unwrap();
        assert!(
            (ask.x - span.x).abs() < 0.01,
            "ends on the span's near side"
        );
    }

    #[test]
    fn a_message_to_itself_loops_and_every_actor_has_a_lifeline() {
        let layout = placed(SOURCE);
        assert_eq!(message(&layout, "think").polyline.len(), 4);
        let lifelines = layout.edges.iter().filter(|e| e.style.lifeline).count();
        assert_eq!(lifelines, 3);
        assert_eq!(layout.edges.len(), 7);
    }

    #[test]
    fn a_sequence_diagram_inside_another_diagram_fills_its_own_box() {
        let source = "seq: {\n  shape: sequence_diagram\n  a -> b: hi\n}\nx -> seq\n";
        let Plan::Lay(doc, sequences) = plan(source).unwrap() else {
            panic!("the outer diagram is laid out by the engine");
        };
        assert_eq!(doc.edges.len(), 1, "the message is not the engine's");
        let frame = doc.root_nodes.iter().find(|n| n.id == "seq").unwrap();
        let bbox = Rect::new(100.0, 100.0, frame.width.unwrap(), frame.height.unwrap());
        let mut layout = LayoutResult {
            winning_strategy: StrategyKind::Layered,
            canvas: bbox,
            nodes: vec![NodeLayout {
                id: "seq".to_owned(),
                parent_id: None,
                is_container: false,
                label: String::new(),
                shape: frame.shape,
                bbox,
                detail_lines: Vec::new(),
                style: frame.style.clone(),
            }],
            ports: Vec::new(),
            edges: Vec::new(),
            portfolio_score: 0.0,
        };
        splice(&mut layout, sequences);
        for id in ["seq.a", "seq.b"] {
            assert!(holds(bbox, node(&layout, id).bbox), "{id}");
            assert_eq!(node(&layout, id).parent_id.as_deref(), Some("seq"));
        }
        assert!(node(&layout, "seq").is_container);
        assert!(height(message(&layout, "hi")) < bbox.bottom());
    }

    #[test]
    fn messages_between_spans_and_under_a_glob_are_all_kept_in_order() {
        let layout = placed(
            "shape: sequence_diagram\n(* -> *)[*].style.stroke: red\na; b\n\
             a -> b: one\nb.1 -> b.1.2: two\nb.1 -> b.1: three\nb -> a: four\n",
        );
        let ys: Vec<f64> = ["one", "two", "three", "four"]
            .map(|label| height(message(&layout, label)))
            .to_vec();
        assert!(ys.is_sorted_by(|a, b| a < b), "{ys:?}");
    }

    #[test]
    fn every_link_of_a_chain_is_its_own_message() {
        let layout = placed("shape: sequence_diagram\na -> b -> c -> a\n");
        let messages: Vec<(&str, &str, f64)> = layout
            .edges
            .iter()
            .filter(|e| !e.style.lifeline)
            .map(|e| (&*e.source.node_id, &*e.target.node_id, height(e)))
            .collect();
        let ends: Vec<_> = messages.iter().map(|m| (m.0, m.1)).collect();
        assert_eq!(ends, [("a", "b"), ("b", "c"), ("c", "a")]);
        assert!(messages.is_sorted_by(|a, b| a.2 < b.2), "{messages:?}");
    }

    #[test]
    fn an_edge_from_outside_keeps_its_end_inside_the_sequence_diagram() {
        let source = "seq: {\n  shape: sequence_diagram\n  a -> b\n}\nx -> seq.b\n";
        let Plan::Lay(doc, sequences) = plan(source).unwrap() else {
            panic!("the outer diagram is laid out by the engine");
        };
        let routed = doc.edges.first().unwrap();
        assert_eq!(routed.target.node_id, "seq", "the engine sees only the box");
        let mut layout = placed("shape: sequence_diagram\nq\n");
        layout.edges = vec![EdgeLayout {
            id: routed.id.clone(),
            source: routed.source.clone(),
            target: routed.target.clone(),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            polyline: Vec::new(),
            style: routed.style.clone(),
        }];
        splice(&mut layout, sequences);
        let edge = layout.edges.iter().find(|e| e.id == routed.id).unwrap();
        assert_eq!(edge.target.node_id, "seq.b");
    }
}
