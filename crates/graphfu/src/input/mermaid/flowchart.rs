//! Mermaid flowcharts (`flowchart` and `graph`) read into a [`Flowchart`].
//!
//! Read: nodes in their shapes (bracketed, or named in `@{ shape: …, label: …, icon: … }`), links (`-->`, `---`, `-.->`, `==>`, `~~~`, `--o`, `<-->`, with
//! text as `-->|text|` or `-- text -->`, chained and joined with `&`), nested subgraphs with their
//! own `direction`, and `classDef`, `class`, `:::`, `style` and `linkStyle`. Front matter supplies
//! the title. Statements that only matter in a browser (`click`, accessibility text) are skipped
//! and reported in [`Flowchart::warnings`].

use std::collections::BTreeMap;

use graphfu_engine::{FlowDirection, NodeShape};

use crate::input::mermaid::MermaidError;
use crate::input::mermaid::text::{
    Cursor, Fail, Statement, clean_label, is_id_char, locate, parse_props, read_statements,
};

/// `key:value` style declarations, in the order written.
pub type Props = Vec<(String, String)>;

/// How a link is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stroke {
    /// `-->`, `---`
    Normal,
    /// `-.->`
    Dotted,
    /// `==>`
    Thick,
    /// `~~~`: no line, only a hint to the layout.
    Invisible,
}

/// The line between two nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Link {
    /// How the line is drawn.
    pub stroke: Stroke,
    /// An arrowhead (or `x`, `o` end) at the target.
    pub head_end: bool,
    /// An arrowhead at the source.
    pub head_start: bool,
    /// Text on the line.
    pub label: Option<String>,
}

/// A node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Node {
    /// ID in the source.
    pub id: String,
    /// Text drawn in it.
    pub label: String,
    /// Its shape.
    pub shape: NodeShape,
    /// Whether the shape has a second outline (subroutines, double circles).
    pub double_border: bool,
    /// Icon from `@{ icon: … }`.
    pub icon: Option<String>,
    /// Classes (`:::` and `class`), in the order given.
    pub classes: Vec<String>,
    /// The subgraph it is listed in.
    pub parent: Option<usize>,
    /// Whether the node was written with a shape or label, not only mentioned.
    pub explicit: bool,
    /// A node later found to be a subgraph, mentioned before that was declared.
    pub removed: bool,
}

/// A subgraph.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Subgraph {
    /// ID in the source.
    pub id: String,
    /// Title drawn on it.
    pub title: String,
    /// Its own `direction`.
    pub direction: Option<FlowDirection>,
    /// The subgraph it is in.
    pub parent: Option<usize>,
}

/// A link between two nodes or subgraphs, by their IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edge {
    /// Source ID.
    pub from: String,
    /// Target ID.
    pub to: String,
    /// The line.
    pub link: Link,
}

/// A `linkStyle`: the links (by order in the source; all when `None`) and their style.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LinkStyle {
    /// Link indices, or `None` for `default`.
    pub which: Option<Vec<usize>>,
    /// The style.
    pub props: Props,
}

/// A flowchart as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Flowchart {
    /// `title` of the front matter.
    pub title: Option<String>,
    /// Flow direction of the diagram.
    pub direction: FlowDirection,
    /// Nodes in order of appearance.
    pub nodes: Vec<Node>,
    /// Subgraphs in order of appearance.
    pub subgraphs: Vec<Subgraph>,
    /// Links in order of appearance.
    pub edges: Vec<Edge>,
    /// `classDef`s by name.
    pub class_defs: BTreeMap<String, Props>,
    /// `class` statements: the ID of a node or subgraph, and the class.
    pub assigned: Vec<(String, String)>,
    /// `style` statements: the ID of a node or subgraph, and the style.
    pub styles: Vec<(String, Props)>,
    /// `linkStyle` statements.
    pub link_styles: Vec<LinkStyle>,
    /// Statements that were skipped.
    pub warnings: Vec<String>,
}

/// The brackets that open a node's label, the ones that close it and the shapes they make.
type Closer = (&'static str, NodeShape, bool);
const SHAPES: &[(&str, &[Closer])] = &[
    ("(((", &[(")))", NodeShape::Circle, true)]),
    ("((", &[("))", NodeShape::Circle, false)]),
    ("([", &[("])", NodeShape::Rounded, false)]),
    ("(", &[(")", NodeShape::Rounded, false)]),
    ("[[", &[("]]", NodeShape::Rectangle, true)]),
    ("[(", &[(")]", NodeShape::Cylinder, false)]),
    (
        "[/",
        &[
            ("/]", NodeShape::Parallelogram, false),
            ("\\]", NodeShape::Step, false),
        ],
    ),
    (
        "[\\",
        &[
            ("\\]", NodeShape::Parallelogram, false),
            ("/]", NodeShape::Step, false),
        ],
    ),
    ("[", &[("]", NodeShape::Rectangle, false)]),
    ("{{", &[("}}", NodeShape::Hexagon, false)]),
    ("{", &[("}", NodeShape::Diamond, false)]),
    (">", &[("]", NodeShape::Callout, false)]),
];

/// What a statement says about a node: its label and shape, when written.
struct Written {
    label: String,
    shape: NodeShape,
    double_border: bool,
    icon: Option<String>,
}

/// The engine shape for a Mermaid shape name (`@{ shape: … }`), and whether it is drawn with a
/// second outline. Shapes the engine lacks take the nearest one.
fn named_shape(name: &str) -> Option<(NodeShape, bool)> {
    let shape = match name.trim().to_ascii_lowercase().as_str() {
        "rect" | "rectangle" | "proc" | "process" | "notch-rect" | "card" | "notched-rectangle"
        | "tag-rect" | "tagged-rectangle" | "tag-proc" | "tri" | "triangle" | "extract"
        | "flip-tri" | "flipped-triangle" | "manual-file" | "win-pane" | "internal-storage"
        | "div-rect" | "divided-rectangle" | "div-proc" | "lined-proc" | "lin-rect"
        | "lined-rectangle" | "shaded-process" | "fork" | "join" | "hourglass" | "collate"
        | "bolt" | "com-link" | "lightning-bolt" => (NodeShape::Rectangle, false),
        "fr-rect" | "subproc" | "subprocess" | "subroutine" | "framed-rectangle" | "st-rect"
        | "procs" | "processes" | "stacked-rectangle" => (NodeShape::Rectangle, true),
        "rounded"
        | "event"
        | "stadium"
        | "pill"
        | "terminal"
        | "delay"
        | "half-rounded-rectangle" => (NodeShape::Rounded, false),
        "circle" | "circ" | "sm-circ" | "small-circle" | "start" | "f-circ" | "filled-circle"
        | "junction" | "cross-circ" | "crossed-circle" | "summary" => (NodeShape::Circle, false),
        "dbl-circ" | "double-circle" | "fr-circ" | "framed-circle" | "stop" => {
            (NodeShape::Circle, true)
        }
        "diam" | "diamond" | "decision" | "question" => (NodeShape::Diamond, false),
        "hex" | "hexagon" | "prepare" => (NodeShape::Hexagon, false),
        "cyl" | "cylinder" | "database" | "db" | "lin-cyl" | "disk" | "lined-cylinder" => {
            (NodeShape::Cylinder, false)
        }
        "h-cyl" | "das" | "horizontal-cylinder" => (NodeShape::Queue, false),
        "lean-r" | "lean-right" | "in-out" => (NodeShape::Parallelogram, false),
        "lean-l" | "lean-left" | "out-in" | "trap-b" | "trapezoid" | "priority"
        | "trapezoid-bottom" | "trap-t" | "manual" | "inv-trapezoid" | "trapezoid-top"
        | "sl-rect" | "sloped-rectangle" | "manual-input" => (NodeShape::Step, false),
        "doc" | "document" | "docs" | "documents" | "st-doc" | "stacked-document" | "lin-doc"
        | "lined-document" | "tag-doc" | "tagged-document" | "flag" | "paper-tape"
        | "wave-rectangle" => (NodeShape::Document, false),
        "bow-rect" | "stored-data" | "bow-tie-rectangle" => (NodeShape::StoredData, false),
        "odd" => (NodeShape::Callout, false),
        "cloud" => (NodeShape::Cloud, false),
        "text" | "brace" | "brace-l" | "brace-r" | "braces" | "comment" => (NodeShape::Text, false),
        _ => return None,
    };
    Some(shape)
}

/// The engine icon for a Mermaid icon name: AWS, CNCF and Kubernetes ones, as
/// `architecture-beta` names them. Others (`fa:user`) are not drawn.
fn known_icon(name: &str) -> Option<String> {
    let (prefix, rest) = name.split_once(':')?;
    let known = matches!(prefix, "aws" | "cncf" | "k8s" | "kubernetes")
        || (prefix == "logos" && rest.starts_with("aws-"));
    if known {
        crate::input::mermaid::architecture::icon(Some(name)).1
    } else {
        None
    }
}

/// Read `text` as a flowchart.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is empty, another kind of diagram, or not valid.
pub fn parse(text: &str) -> Result<Flowchart, MermaidError> {
    let mut parser = Parser::default();
    let (title, mut statements) = read_statements(text);
    parser.chart.title = title;
    if statements.is_empty() {
        return Err(MermaidError::empty());
    }
    let header = statements.remove(0);
    parser.at(&header, Parser::header)?;
    for statement in &statements {
        parser.at(statement, Parser::statement)?;
    }
    if !parser.open.is_empty() {
        parser
            .chart
            .warnings
            .push("a `subgraph` is not closed with `end`".to_owned());
    }
    Ok(parser.chart)
}

#[derive(Default)]
struct Parser {
    chart: Flowchart,
    /// Subgraphs being read, innermost last.
    open: Vec<usize>,
    nodes: BTreeMap<String, usize>,
    subgraphs: BTreeMap<String, usize>,
}

impl Parser {
    /// Run `read` on `statement`, giving a failure the line and column it happened at.
    fn at(
        &mut self,
        statement: &Statement,
        read: impl FnOnce(&mut Self, &mut Cursor) -> Result<(), Fail>,
    ) -> Result<(), MermaidError> {
        let mut cursor = Cursor::new(&statement.text);
        let result = read(self, &mut cursor);
        result.map_err(|fail| locate(statement, fail))
    }

    /// `flowchart TD`, `graph LR`.
    fn header(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let word = cur.take_while(|c| c.is_alphanumeric() || c == '-');
        if !matches!(word.as_str(), "flowchart" | "graph" | "flowchart-v2") {
            return Err((0, format!("unsupported:{word}")));
        }
        cur.skip_ws();
        let direction = cur.take_while(char::is_alphanumeric);
        if !direction.is_empty() {
            self.chart.direction = FlowDirection::from_keyword(&direction)
                .ok_or_else(|| (cur.pos(), format!("unknown direction `{direction}`")))?;
        }
        cur.skip_ws();
        if cur.at_end() {
            return Ok(());
        }
        // More statements on the header line, after `;`, are separate statements already.
        cur.fail("expected the end of the line after the diagram type")
    }

    fn statement(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let start = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        let keyword = cur.peek().is_none_or(|c| c.is_whitespace() || c == ':');
        if keyword {
            let handled = match word.as_str() {
                "subgraph" => Some(self.subgraph(cur)),
                "end" => Some(self.end(cur)),
                "direction" => Some(self.direction(cur)),
                "classDef" => Some(self.class_def(cur)),
                "class" => Some(self.class(cur)),
                "style" => Some(self.style(cur)),
                "linkStyle" => Some(self.link_style(cur)),
                "click" | "accTitle" | "accDescr" | "callback" => {
                    self.chart
                        .warnings
                        .push(format!("`{word}` is not drawn: {}", cur.rest().trim()));
                    cur.advance(usize::MAX);
                    Some(Ok(()))
                }
                _ => None,
            };
            if let Some(result) = handled {
                return result;
            }
        }
        cur.set_pos(start);
        self.chain(cur)
    }

    fn subgraph(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let rest = cur.rest();
        let rest = rest.trim();
        if rest.is_empty() {
            return cur.fail("`subgraph` needs an ID or a title");
        }
        let mut inner = Cursor::new(rest);
        let id = inner.take_id();
        inner.skip_ws();
        let (id, title) = if !id.is_empty() && inner.peek() == Some('[') {
            let bracketed = inner.rest();
            let title = bracketed
                .strip_prefix('[')
                .map(|t| t.trim_end().strip_suffix(']').unwrap_or(t));
            (id, clean_label(title.unwrap_or_default()))
        } else if !id.is_empty() && inner.at_end() {
            (id.clone(), id)
        } else {
            let title = clean_label(rest);
            (slug(&title), title)
        };
        let index = self.chart.subgraphs.len();
        if let Some(node) = self.nodes.remove(&id)
            && let Some(n) = self.chart.nodes.get_mut(node)
        {
            n.removed = true;
        }
        self.subgraphs.entry(id.clone()).or_insert(index);
        self.chart.subgraphs.push(Subgraph {
            id,
            title,
            direction: None,
            parent: self.open.last().copied(),
        });
        self.open.push(index);
        Ok(())
    }

    fn end(&mut self, cur: &Cursor) -> Result<(), Fail> {
        if self.open.pop().is_none() {
            return Err((
                cur.pos().saturating_sub(3),
                "`end` without a `subgraph`".to_owned(),
            ));
        }
        Ok(())
    }

    fn direction(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let word = cur.take_while(char::is_alphanumeric);
        let direction = FlowDirection::from_keyword(&word)
            .ok_or_else(|| (cur.pos(), format!("unknown direction `{word}`")))?;
        match self
            .open
            .last()
            .and_then(|&i| self.chart.subgraphs.get_mut(i))
        {
            Some(subgraph) => subgraph.direction = Some(direction),
            None => self.chart.direction = direction,
        }
        Ok(())
    }

    /// The first word of what is left, and the rest after it.
    fn word_and_rest(cur: &mut Cursor) -> (String, String) {
        cur.skip_ws();
        let word = cur.take_while(|c| !c.is_whitespace());
        (word, cur.rest().trim().to_owned())
    }

    fn class_def(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (names, props) = Self::word_and_rest(cur);
        if names.is_empty() {
            return cur.fail("`classDef` needs a class name");
        }
        for name in names.split(',').filter(|n| !n.is_empty()) {
            self.chart
                .class_defs
                .insert(name.to_owned(), parse_props(&props));
        }
        Ok(())
    }

    fn class(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (ids, class) = Self::word_and_rest(cur);
        if ids.is_empty() || class.is_empty() {
            return cur.fail("`class` needs node IDs and a class name");
        }
        for id in ids.split(',').filter(|i| !i.is_empty()) {
            self.chart.assigned.push((id.to_owned(), class.clone()));
        }
        Ok(())
    }

    fn style(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (id, props) = Self::word_and_rest(cur);
        if id.is_empty() {
            return cur.fail("`style` needs a node ID");
        }
        self.chart.styles.push((id, parse_props(&props)));
        Ok(())
    }

    fn link_style(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (which, props) = Self::word_and_rest(cur);
        let which = if which == "default" {
            None
        } else {
            let indices: Result<Vec<usize>, _> = which.split(',').map(str::parse).collect();
            Some(indices.map_err(|e| (cur.pos(), format!("bad link number `{which}`: {e}")))?)
        };
        self.chart.link_styles.push(LinkStyle {
            which,
            props: parse_props(&props),
        });
        Ok(())
    }

    /// `a --> b & c --> d`: nodes joined by links.
    fn chain(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let mut sources = self.group(cur)?;
        loop {
            cur.skip_ws();
            if cur.at_end() {
                return Ok(());
            }
            let link = Self::link(cur)?;
            cur.skip_ws();
            let targets = self.group(cur)?;
            for from in &sources {
                for to in &targets {
                    self.chart.edges.push(Edge {
                        from: from.clone(),
                        to: to.clone(),
                        link: link.clone(),
                    });
                }
            }
            sources = targets;
        }
    }

    /// `a & b & c`.
    fn group(&mut self, cur: &mut Cursor) -> Result<Vec<String>, Fail> {
        let mut ids = vec![self.node(cur)?];
        loop {
            let before = cur.pos();
            cur.skip_ws();
            if cur.peek() == Some('&') {
                cur.advance(1);
                cur.skip_ws();
                ids.push(self.node(cur)?);
            } else {
                cur.set_pos(before);
                return Ok(ids);
            }
        }
    }

    /// A node: its ID, and when written its shape and label, then `:::class`es.
    fn node(&mut self, cur: &mut Cursor) -> Result<String, Fail> {
        let id = cur.take_id();
        if id.is_empty() {
            return cur.fail("expected a node ID");
        }
        let mut written = Self::shape(cur)?;
        if cur.starts_with("@{") {
            written = Some(self.attributes(&id, written, cur)?);
        }
        let mut classes = Vec::new();
        while cur.starts_with(":::") {
            cur.advance(3);
            classes.push(cur.take_while(|c| is_id_char(c) || c == '-'));
        }
        self.mention(&id, written, classes);
        Ok(id)
    }

    /// `@{ shape: cyl, label: "Orders", icon: "aws:s3" }` after a node's ID, over what its
    /// brackets said.
    fn attributes(
        &mut self,
        id: &str,
        written: Option<Written>,
        cur: &mut Cursor,
    ) -> Result<Written, Fail> {
        let at = cur.pos();
        cur.advance(2);
        let mut quoted = false;
        let body = cur.take_while(|c| {
            if c == '"' {
                quoted = !quoted;
            }
            quoted || c != '}'
        });
        if cur.peek() != Some('}') {
            return Err((at, "`@{` is not closed with `}`".to_owned()));
        }
        cur.advance(1);
        let mut written = written.unwrap_or(Written {
            label: String::new(),
            shape: NodeShape::Rectangle,
            double_border: false,
            icon: None,
        });
        for (key, value) in parse_props(&body) {
            let value = clean_label(&value);
            match key.as_str() {
                "shape" => match named_shape(&value) {
                    Some((shape, double_border)) => {
                        written.shape = shape;
                        written.double_border = double_border;
                    }
                    None => self.chart.warnings.push(format!(
                        "shape `{value}` of `{id}` is not known; it is drawn as a rectangle"
                    )),
                },
                "label" => written.label = value,
                "icon" | "img" => match known_icon(&value) {
                    Some(icon) => written.icon = Some(icon),
                    None => self
                        .chart
                        .warnings
                        .push(format!("icon `{value}` of `{id}` is not drawn")),
                },
                _ => self
                    .chart
                    .warnings
                    .push(format!("attribute `{key}` of `{id}` is not drawn")),
            }
        }
        Ok(written)
    }

    /// The label and shape written after a node's ID, if any.
    fn shape(cur: &mut Cursor) -> Result<Option<Written>, Fail> {
        for (open, closers) in SHAPES {
            if !cur.starts_with(open) {
                continue;
            }
            let from = cur.pos().saturating_add(open.chars().count());
            let mut quoted = false;
            let mut at = from;
            loop {
                let Some(c) = cur.at(at.saturating_sub(cur.pos())) else {
                    return cur.fail(format!("`{open}` is not closed"));
                };
                if c == '"' {
                    quoted = !quoted;
                }
                if !quoted {
                    let here = cur.slice(at, at.saturating_add(3));
                    if let Some((close, shape, double_border)) =
                        closers.iter().find(|(close, _, _)| here.starts_with(close))
                    {
                        let label = clean_label(&cur.slice(from, at));
                        cur.set_pos(at.saturating_add(close.chars().count()));
                        return Ok(Some(Written {
                            label,
                            shape: *shape,
                            double_border: *double_border,
                            icon: None,
                        }));
                    }
                }
                at = at.saturating_add(1);
            }
        }
        Ok(None)
    }

    /// Record a mention of node `id`, creating it where the open subgraph is.
    fn mention(&mut self, id: &str, written: Option<Written>, classes: Vec<String>) {
        if self.subgraphs.contains_key(id) {
            for class in classes {
                self.chart.assigned.push((id.to_owned(), class));
            }
            return;
        }
        let parent = self.open.last().copied();
        let index = *self.nodes.entry(id.to_owned()).or_insert_with(|| {
            self.chart.nodes.push(Node {
                id: id.to_owned(),
                label: id.to_owned(),
                shape: NodeShape::Rectangle,
                double_border: false,
                icon: None,
                classes: Vec::new(),
                parent: None,
                explicit: false,
                removed: false,
            });
            self.chart.nodes.len().saturating_sub(1)
        });
        let Some(node) = self.chart.nodes.get_mut(index) else {
            return;
        };
        if node.parent.is_none() {
            node.parent = parent;
        }
        if let Some(written) = written {
            node.label = if written.label.is_empty() {
                id.to_owned()
            } else {
                written.label
            };
            node.shape = written.shape;
            node.double_border = written.double_border;
            if written.icon.is_some() {
                node.icon = written.icon;
            }
            node.explicit = true;
        }
        node.classes.extend(classes);
    }

    /// A link: `-->`, `---`, `-.->`, `==>`, `~~~`, `--o`, `<-->`, `-- text -->`, `-->|text|`.
    fn link(cur: &mut Cursor) -> Result<Link, Fail> {
        let mut head_start = false;
        if matches!(cur.peek(), Some('<' | 'x' | 'o')) && matches!(cur.at(1), Some('-' | '=')) {
            head_start = true;
            cur.advance(1);
        }
        let (stroke, mut label) = match (cur.peek(), cur.at(1)) {
            (Some('~'), _) => {
                if cur.take_while(|c| c == '~').chars().count() < 3 {
                    return cur.fail("an invisible link needs `~~~`");
                }
                (Stroke::Invisible, None)
            }
            (Some('-'), Some('.')) => (Stroke::Dotted, Self::dotted(cur)?),
            (Some(c @ ('-' | '=')), _) => {
                let stroke = if c == '=' {
                    Stroke::Thick
                } else {
                    Stroke::Normal
                };
                (stroke, Self::plain(cur, c)?)
            }
            _ => return cur.fail("expected a link such as `-->`"),
        };
        let head_end = if stroke == Stroke::Invisible {
            false
        } else if matches!(cur.peek(), Some('>' | 'x' | 'o')) {
            cur.advance(1);
            true
        } else {
            false
        };
        cur.skip_ws();
        if cur.peek() == Some('|') {
            cur.advance(1);
            let from = cur.pos();
            let mut quoted = false;
            let text = cur.take_while(|c| {
                quoted ^= c == '"';
                quoted || c != '|'
            });
            if cur.peek() != Some('|') {
                return Err((from, "the text of a link is not closed with `|`".to_owned()));
            }
            cur.advance(1);
            label = Some(clean_label(&text)).filter(|t| !t.is_empty());
        }
        Ok(Link {
            stroke,
            head_end,
            head_start,
            label,
        })
    }

    /// `--` / `==` and longer, up to before the arrowhead, with the text of `-- text -->`.
    fn plain(cur: &mut Cursor, stroke: char) -> Result<Option<String>, Fail> {
        let run = cur.take_while(|c| c == stroke).chars().count();
        if run < 2 {
            return cur.fail(format!("a link needs `{stroke}{stroke}`"));
        }
        if run == 2 && cur.peek().is_some_and(char::is_whitespace) {
            let text = Self::text_until(cur, |c, next| c == stroke && next == Some(stroke))?;
            cur.take_while(|c| c == stroke);
            return Ok(Some(clean_label(&text)).filter(|t| !t.is_empty()));
        }
        if run == 2 && !matches!(cur.peek(), Some('>' | 'x' | 'o')) {
            return cur.fail(format!(
                "a link needs `{stroke}{stroke}>` or `{stroke}{stroke}{stroke}`"
            ));
        }
        Ok(None)
    }

    /// `-.`, `-..-` and so on, up to before the arrowhead, with the text of `-. text .->`.
    fn dotted(cur: &mut Cursor) -> Result<Option<String>, Fail> {
        cur.advance(2);
        cur.take_while(|c| c == '.');
        if cur.peek() == Some('-') {
            cur.advance(1);
            return Ok(None);
        }
        let text = Self::text_until(cur, |c, next| c == '.' && matches!(next, Some('.' | '-')))?;
        cur.take_while(|c| c == '.');
        if cur.peek() != Some('-') {
            return cur.fail("a dotted link ends with `.-` or `.->`");
        }
        cur.advance(1);
        Ok(Some(clean_label(&text)).filter(|t| !t.is_empty()))
    }

    /// Read up to the first place `ends(char, next char)` holds.
    fn text_until(
        cur: &mut Cursor,
        ends: impl Fn(char, Option<char>) -> bool,
    ) -> Result<String, Fail> {
        let from = cur.pos();
        loop {
            match cur.peek() {
                None => return Err((from, "the text of a link is not closed".to_owned())),
                Some(c) if ends(c, cur.at(1)) => return Ok(cur.slice(from, cur.pos())),
                Some(_) => cur.advance(1),
            }
        }
    }
}

/// An ID for a subgraph known only by its title.
fn slug(title: &str) -> String {
    let id: String = title
        .chars()
        .map(|c| if is_id_char(c) { c } else { '_' })
        .collect();
    if id.is_empty() {
        "subgraph".to_owned()
    } else {
        id
    }
}
