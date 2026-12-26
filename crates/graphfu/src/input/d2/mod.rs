//! D2 reader: turns a [D2](https://d2lang.com) diagram into a [`GraphDocument`].
//!
//! D2's own compiler, ported to Rust as [`d2-rs`](https://github.com/nelsonjchen/d2-rs), reads the
//! source, so names, variables, globs, classes and errors follow D2. `style.led` and
//! `style.elevation` are accepted on top. Only the root board is drawn, and imports are not
//! resolved.
//!
//! ```
//! use graphfu::input::d2::d2_to_document;
//!
//! let doc = d2_to_document("a -> b -> c\n")?;
//! assert_eq!(doc.edges.len(), 2);
//! # Ok::<(), graphfu::input::d2::D2Error>(())
//! ```

mod blocks;
mod compile;
mod lower;
mod sequence;

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

use graphfu_engine::{GraphDocument, LayoutResult, Rect, StrategyKind, VisualStyle};

/// D2 rejects the source.
#[derive(Debug)]
pub struct D2Error {
    line: usize,
    message: String,
    captured: Backtrace,
}

impl D2Error {
    /// An error at 1-based source `line`.
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
            captured: Backtrace::capture(),
        }
    }

    /// The 1-based source line where parsing failed.
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    /// What is wrong with the syntax.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for D2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "D2 error at line {}: {}", self.line, self.message)
    }
}

impl Error for D2Error {}

/// The style D2 `source` gives the diagram as a whole, if any.
pub(crate) fn frame(source: &str) -> Result<Option<VisualStyle>, D2Error> {
    Ok(lower::frame(&compile::compile(source)?))
}

/// What `graphfu` draws D2 `source` from.
pub(crate) enum Plan {
    /// A sequence diagram, already placed.
    Placed(LayoutResult),
    /// A document for the engine, and what to put into its placeholders afterwards.
    Lay(Box<GraphDocument>, lower::Sequences),
}

pub(crate) fn plan(source: &str) -> Result<Plan, D2Error> {
    Ok(match lower::lower_scene(&compile::compile(source)?) {
        lower::Lowered::Sequence(drawing) => Plan::Placed(LayoutResult {
            winning_strategy: StrategyKind::Layered,
            canvas: Rect::new(0.0, 0.0, drawing.width, drawing.height),
            nodes: drawing.nodes,
            ports: Vec::new(),
            edges: drawing.edges,
            portfolio_score: 0.0,
        }),
        lower::Lowered::Graph(doc, sequences) => Plan::Lay(Box::new(doc), sequences),
    })
}

/// Fill each placeholder of a laid-out diagram with its sequence diagram.
pub(crate) fn splice(layout: &mut LayoutResult, sequences: lower::Sequences) {
    for lower::Reaching { edge, ends } in sequences.reaching {
        if let Some(found) = layout.edges.iter_mut().find(|e| e.id == edge) {
            (found.source, found.target) = ends;
        }
    }
    for lower::Framed { id, label, drawing } in sequences.framed {
        let Some(frame) = layout.nodes.iter_mut().find(|n| n.id == id) else {
            continue;
        };
        frame.is_container = true;
        frame.label = label;
        let (dx, dy) = (
            frame.bbox.x + (frame.bbox.width - drawing.width) * 0.5,
            frame.bbox.y + lower::HEADER,
        );
        layout
            .nodes
            .extend(drawing.nodes.into_iter().map(|mut node| {
                node.bbox.x += dx;
                node.bbox.y += dy;
                node.parent_id.get_or_insert_with(|| id.clone());
                node
            }));
        layout
            .edges
            .extend(drawing.edges.into_iter().map(|mut edge| {
                for p in edge.polyline.iter_mut().chain(edge.label_pos.as_mut()) {
                    p.x += dx;
                    p.y += dy;
                }
                edge
            }));
    }
}

/// Parse D2 `source` into the document the engine lays out.
///
/// # Errors
///
/// Returns [`D2Error`] when D2 rejects the source: bad syntax or an invalid attribute.
pub fn d2_to_document(source: &str) -> Result<GraphDocument, D2Error> {
    Ok(lower::lower(&compile::compile(source)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphfu_engine::{EdgeMarker, NodeShape};

    #[test]
    fn parser_rejects_unclosed_brace_with_line_number() {
        let src = "direction: down\na: \"Start\" {\n  shape: rectangle\n";
        let err = d2_to_document(src).unwrap_err();
        assert_eq!(err.line(), 2);
    }

    #[test]
    fn parser_rejects_unterminated_pipe_block() {
        let src = "note: |md\n  unterminated markdown";
        let err = d2_to_document(src).unwrap_err();
        assert!(err.message().contains("block string"), "{}", err.message());
    }

    #[test]
    fn parser_normalizes_reverse_edges_and_chains() {
        let src = "a <- b -> c: \"flow\"";
        let doc = d2_to_document(src).unwrap();
        assert_eq!(doc.edges.len(), 2);
        assert_eq!(doc.edges.first().unwrap().source.node_id, "b");
        assert_eq!(doc.edges.first().unwrap().target.node_id, "a");
        assert!(doc.edges.first().unwrap().directed);
        let second = &doc.edges[1];
        assert_eq!(second.source.node_id, "b");
        assert_eq!(second.target.node_id, "c");
        assert_eq!(second.label.as_deref(), Some("flow"));
    }

    #[test]
    fn parser_handles_markdown_block_inside_node() {
        let src = r"
react_query: {
  label: React Query Cache
  description: |md
    - line one
    - line two
  |
}
";
        let doc = d2_to_document(src).unwrap();
        assert_eq!(doc.containers.len(), 1);
        let desc = doc.containers.first().unwrap().nodes.first().unwrap();
        assert_eq!(desc.shape, NodeShape::Image);
        assert!(desc.style.icon.is_some(), "the block is typeset");
    }

    #[test]
    fn parser_reads_animation_and_status_lights() {
        let src = r##"
api: {style.animated: true; style.led: "#22c55e"}
worker: {style: {animated: true; led: ["#22c55e"; "#ef4444"]}}
db
api -> db: {style.animated: true}
worker -> db: {style: {animated: true}}
"##;
        let doc = d2_to_document(src).unwrap();
        let node = |id: &str| doc.root_nodes.iter().find(|n| n.id == id).unwrap();
        assert!(node("api").style.animated);
        assert_eq!(node("api").style.led, ["#22c55e"]);
        assert!(node("worker").style.animated);
        assert_eq!(node("worker").style.led, ["#22c55e", "#ef4444"]);
        assert!(!node("db").style.animated && node("db").style.led.is_empty());
        assert!(doc.edges.iter().all(|e| e.style.animated));
    }

    fn ids(source: &str) -> (Vec<String>, Vec<(String, String)>) {
        fn walk(c: &graphfu_engine::ContainerSpec, out: &mut Vec<String>) {
            out.push(c.id.clone());
            out.extend(c.nodes.iter().map(|n| n.id.clone()));
            c.containers.iter().for_each(|c| walk(c, out));
        }
        let doc = d2_to_document(source).unwrap();
        let mut nodes: Vec<String> = doc.root_nodes.iter().map(|n| n.id.clone()).collect();
        doc.containers.iter().for_each(|c| walk(c, &mut nodes));
        nodes.sort();
        let edges = doc.edges.into_iter();
        (
            nodes,
            edges
                .map(|e| (e.source.node_id, e.target.node_id))
                .collect(),
        )
    }

    fn pair(from: &str, to: &str) -> (String, String) {
        (from.to_owned(), to.to_owned())
    }

    #[test]
    fn a_name_in_a_container_is_local_even_if_it_exists_outside() {
        let (_, edges) = ids("x\nb: {\n  c: {\n    x -> y\n  }\n}\n");
        assert_eq!(edges, [pair("b.c.x", "b.c.y")]);
    }

    #[test]
    fn an_underscore_names_the_enclosing_container() {
        let (nodes, edges) = ids("x\nb: {\n  k -> _.x\n}\n");
        assert_eq!(edges, [pair("b.k", "x")]);
        assert_eq!(nodes, ["b", "b.k", "x"]);
    }

    #[test]
    fn a_spread_variable_adds_its_boxes_where_it_is_written() {
        let (nodes, _) = ids("vars: {\n  g: {\n    p\n  }\n}\nb: {\n  ...${g}\n}\n");
        assert_eq!(nodes, ["b", "b.p"]);
    }

    #[test]
    fn status_lights_and_elevation_come_from_classes_and_globs() {
        let src = "classes: {\n  up: {style.led: \"#111\"; style.elevation: 8}\n}\n\
                   a: {class: up}\nb: {class: up; style.led: \"#222\"}\n\
                   c: {\n  d\n  *.style.led: \"#333\"\n}\n";
        let doc = d2_to_document(src).unwrap();
        let node = |id: &str| doc.root_nodes.iter().find(|n| n.id == id).unwrap();
        assert_eq!(node("a").style.led, ["#111"]);
        assert_eq!(node("a").style.elevation, Some(8.0));
        assert_eq!(node("b").style.led, ["#222"]);
        assert_eq!(doc.containers[0].nodes[0].style.led, ["#333"]);
    }

    #[test]
    fn an_invalid_keyword_is_reported_on_its_line() {
        let err = d2_to_document("a\nb: {style.wobble: 1}\n").unwrap_err();
        assert_eq!(err.line(), 2);
        assert!(err.message().contains("wobble"), "{}", err.message());
    }

    #[test]
    fn each_box_keeps_its_own_label_shape_and_edges_when_nesting_reorders_them() {
        let src = "direction: right\nb: Bee\nz: Zed {shape: oval}\nb.c: Cee {shape: diamond}\n\
                   z -> b.c: go {style.stroke: red}\n";
        let doc = d2_to_document(src).unwrap();
        let container = &doc.containers[0];
        let child = &container.nodes[0];
        assert_eq!(
            (container.id.as_str(), container.label.as_str()),
            ("b", "Bee")
        );
        assert_eq!((child.id.as_str(), child.label.as_str()), ("b.c", "Cee"));
        assert_eq!(child.shape, NodeShape::Diamond);
        assert_eq!(doc.root_nodes[0].label, "Zed");
        assert_eq!(doc.root_nodes[0].shape, NodeShape::Oval);
        assert_eq!(doc.edges[0].label.as_deref(), Some("go"));
        assert_eq!(doc.edges[0].style.stroke.as_deref(), Some("red"));
        assert_eq!(doc.direction, graphfu_engine::FlowDirection::Right);
    }

    #[test]
    fn a_tables_key_constraints_keep_their_underscores() {
        let src = "t: {\n  shape: sql_table\n  id: int {constraint: primary_key}\n  u: int {constraint: [foreign_key; unique]}\n}\n";
        let doc = d2_to_document(src).unwrap();
        let lines = &doc.root_nodes[0].detail_lines;
        assert_eq!(
            lines,
            &["id: int [primary_key]", "u: int [foreign_key, unique]"]
        );
    }

    #[test]
    fn class_members_keep_the_visibility_marks_they_were_written_with() {
        let src = "c: {\n  shape: class\n  -repo: Store\n  \\#seed: int\n  +run(): bool\n  name: string\n}\n";
        let doc = d2_to_document(src).unwrap();
        let lines = &doc.root_nodes[0].detail_lines;
        assert_eq!(
            lines,
            &["-repo: Store", "#seed: int", "name: string", "+run(): bool"]
        );
    }

    #[test]
    fn arrowheads_keep_their_shapes_and_text_at_the_right_end() {
        let src = "a <-> b: {\n  source-arrowhead: 1 {shape: cf-one-required}\n  target-arrowhead: * {shape: diamond; style.filled: true}\n}\nc <- d: {\n  source-arrowhead: {shape: circle}\n}\n";
        let doc = d2_to_document(src).unwrap();
        let first = &doc.edges[0].style;
        assert_eq!(first.head, EdgeMarker::DiamondFilled);
        assert_eq!(first.tail, Some(EdgeMarker::OneRequired));
        assert_eq!(first.head_label.as_deref(), Some("*"));
        assert_eq!(first.tail_label.as_deref(), Some("1"));
        // `c <- d` runs from d to c, so c's arrowhead is the head.
        assert_eq!(doc.edges[1].target.node_id, "c");
        assert_eq!(doc.edges[1].style.head, EdgeMarker::Circle);
    }

    #[test]
    fn stacking_shadows_pictures_and_the_root_style_are_read() {
        let src = "style.fill: \"#eee\"\nstyle.stroke: red\na: {style.shadow: true; style.multiple: true}\nb: {shape: image; icon: https://example.com/b.svg}\n";
        let doc = d2_to_document(src).unwrap();
        let (a, b) = (&doc.root_nodes[0], &doc.root_nodes[1]);
        assert!(a.style.shadow && a.style.multiple);
        assert_eq!(b.shape, NodeShape::Image);
        let root = frame(src).unwrap().unwrap();
        assert_eq!(
            (root.fill.as_deref(), root.stroke.as_deref()),
            (Some("#eee"), Some("red"))
        );
        assert_eq!(frame("a").unwrap(), None);
    }

    fn picture(source: &str) -> (graphfu_engine::NodeSpec, String) {
        use base64::Engine as _;
        let doc = d2_to_document(source).unwrap();
        let node = doc.root_nodes.into_iter().next().unwrap();
        let data = node.style.icon.as_deref().unwrap_or_default();
        let data = data.strip_prefix("data:image/svg+xml;base64,").unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        (node, String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn markdown_is_typeset_rather_than_shown_as_source() {
        let (node, svg) = picture(
            "a: |||md\n  # Title\n  - [one](#x) and **two**\n    - `three`\n\n  | h | k |\n  |---|---|\n  | 1 | 2 |\n|||\n",
        );
        assert_eq!(node.shape, NodeShape::Image);
        assert_eq!(node.label, "");
        for text in ["Title", "\u{2022}", "one", "two", "three", ">h<", ">2<"] {
            assert!(svg.contains(text), "{text} in {svg}");
        }
        for source in ["](", "**", "# ", "|--", "`"] {
            assert!(!svg.contains(source), "{source} left in {svg}");
        }
        assert!(node.width.unwrap() > 60.0 && node.height.unwrap() > 100.0);
        roxmltree::Document::parse(&svg).unwrap();
    }

    #[test]
    fn latex_is_typeset_rather_than_shown_as_source() {
        let (node, svg) = picture("a: |latex e = mc^2 |\n");
        assert_eq!(node.shape, NodeShape::Image);
        assert!(svg.contains("<path"), "{svg}");
        assert!(node.width.unwrap() > 20.0);
    }
}
