//! Mermaid `classDiagram`: classes with their members, and the relationships between them.
//!
//! ```text
//! classDiagram
//!     class Animal {
//!         <<abstract>>
//!         +String name
//!         +eat() void
//!     }
//!     Animal <|-- Duck
//!     Duck "1" *-- "many" Egg : lays
//!     Animal : +int age
//!     namespace Zoo {
//!         class Keeper
//!     }
//! ```
//!
//! Read: classes (`class Name`, `Name~T~` generics, `Name["Label"]` labels), members in a block
//! or as `Name : member` (a member with `(` is a method), `<<annotation>>`s, relationships with
//! their cardinalities and text, namespaces (containers), notes, and `classDef`, `cssClass`,
//! `:::` and `style`.
//!
//! A class is a box with its annotation, attributes and methods, the last two set apart by a
//! line. A relationship is an edge from the one that depends to the one depended on, with the
//! arrowhead Mermaid draws at the other end: a hollow triangle for inheritance and realization, a
//! diamond for aggregation, a filled one for composition and an open arrow for associations and
//! dependencies, and a circle for a lollipop interface (`()--`). Dashed lines (`..`) are dashed.

use std::collections::BTreeMap;

use graphfu_engine::{
    CLASS_DIVIDER, ContainerSpec, EdgeMarker, EdgeSpec, EdgeVisualStyle, EndpointRef,
    FlowDirection, GraphDocument, NodeShape, NodeSpec, VisualStyle,
};

use crate::input::mermaid::MermaidError;
use crate::input::mermaid::flowchart::Props;
use crate::input::mermaid::graph::{Graph, visual};
use crate::input::mermaid::text::{
    Cursor, Fail, Statement, clean_label, is_id_char, locate, parse_props, read_statements,
};

/// What is at the end of a relationship line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Head {
    /// Nothing.
    None,
    /// `<|` or `|>`: inheritance, or realization on a dashed line.
    Triangle,
    /// `o`: aggregation.
    Diamond,
    /// `*`: composition.
    DiamondFilled,
    /// `<` or `>`: association, or dependency on a dashed line.
    Arrow,
    /// `()`: a lollipop, the interface the other end provides.
    Lollipop,
}

impl Head {
    const fn marker(self) -> EdgeMarker {
        match self {
            Self::None | Self::Arrow => EdgeMarker::Open,
            Self::Triangle => EdgeMarker::Triangle,
            Self::Diamond => EdgeMarker::Diamond,
            Self::DiamondFilled => EdgeMarker::DiamondFilled,
            Self::Lollipop => EdgeMarker::Circle,
        }
    }
}

/// A class.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Class {
    /// ID the class is drawn with.
    pub id: String,
    /// What is drawn as its name (with generics, as `List<T>`).
    pub label: String,
    /// `<<interface>>` and the like, as `«interface»`.
    pub annotations: Vec<String>,
    /// Members without parentheses.
    pub attributes: Vec<String>,
    /// Members with parentheses.
    pub methods: Vec<String>,
    /// The namespace it is in.
    pub namespace: Option<usize>,
    /// Classes (`:::` and `cssClass`), in order.
    pub classes: Vec<String>,
}

/// A namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Namespace {
    /// Its name, also its ID.
    pub name: String,
}

/// A relationship.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Relation {
    /// The class written first.
    pub from: String,
    /// The class written last.
    pub to: String,
    /// What is at the first end.
    pub from_head: Head,
    /// What is at the last end.
    pub to_head: Head,
    /// Whether the line is dashed (`..`).
    pub dashed: bool,
    /// The cardinality written beside `from`.
    pub from_cardinality: Option<String>,
    /// The cardinality written beside `to`.
    pub to_cardinality: Option<String>,
    /// The text after `:`.
    pub label: Option<String>,
}

/// A note, free or attached to a class.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Note {
    /// Its text.
    pub text: String,
    /// The class it is for.
    pub class: Option<String>,
}

/// A class diagram as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ClassDiagram {
    /// `title` of the front matter.
    pub title: Option<String>,
    /// Flow direction.
    pub direction: FlowDirection,
    /// Classes in order of appearance.
    pub classes: Vec<Class>,
    /// Namespaces in order of appearance.
    pub namespaces: Vec<Namespace>,
    /// Relationships in order of appearance.
    pub relations: Vec<Relation>,
    /// Notes in order of appearance.
    pub notes: Vec<Note>,
    /// `classDef`s by name.
    pub class_defs: BTreeMap<String, Props>,
    /// `style` statements: class ID and style.
    pub styles: Vec<(String, Props)>,
    /// Statements that were skipped.
    pub warnings: Vec<String>,
}

/// What is being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Namespace(usize),
    Members(usize),
}

/// Read `text` as a class diagram.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is empty, another kind of diagram, or not valid.
pub fn parse(text: &str) -> Result<ClassDiagram, MermaidError> {
    let (title, statements) = read_statements(text);
    let mut parser = Parser {
        chart: ClassDiagram {
            title,
            ..ClassDiagram::default()
        },
        open: Vec::new(),
    };
    let mut statements = statements.into_iter();
    let Some(header) = statements.next() else {
        return Err(MermaidError::empty());
    };
    parser.run(&header, |_, cur| Parser::header(cur))?;
    for statement in statements {
        parser.run(&statement, Parser::statement)?;
    }
    if !parser.open.is_empty() {
        parser
            .chart
            .warnings
            .push("a `{` is not closed with `}`".to_owned());
    }
    Ok(parser.chart)
}

struct Parser {
    chart: ClassDiagram,
    open: Vec<Open>,
}

/// An ID for a class name: anything but letters, digits, `-` and `_` becomes `_`.
fn slug(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `~T~` generics as `<T>`.
fn generics(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for c in text.chars() {
        if c == '~' {
            out.push(if inside { '>' } else { '<' });
            inside = !inside;
        } else {
            out.push(c);
        }
    }
    out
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
        if word != "classDiagram" && word != "classDiagram-v2" {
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
        let rest = cur.rest();
        let rest = rest.trim();
        if rest == "}" {
            if self.open.pop().is_none() {
                return cur.fail("`}` without a `{`");
            }
            return Ok(());
        }
        if let Some(Open::Members(class)) = self.open.last().copied() {
            return self.member_line(class, cur);
        }
        let start = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        if cur.peek().is_none_or(char::is_whitespace) {
            let handled = match word.as_str() {
                "class" => Some(self.class(cur)),
                "namespace" => Some(self.namespace(cur)),
                "direction" => Some(self.direction(cur)),
                "note" => Some(self.note(cur)),
                "classDef" => Some(self.class_def(cur)),
                "cssClass" => Some(self.css_class(cur)),
                "style" => Some(self.style(cur)),
                "click" | "link" | "callback" | "accTitle" | "accDescr" => {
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
        if cur.starts_with("<<") {
            return self.annotation(cur);
        }
        self.relation_or_member(cur)
    }

    fn direction(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        self.chart.direction = FlowDirection::from_keyword(&word)
            .ok_or_else(|| (at, format!("unknown direction `{word}`")))?;
        Ok(())
    }

    fn namespace(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let name = cur.take_while(|c| is_id_char(c) || c == '.' || c == '-');
        if name.is_empty() {
            return cur.fail("`namespace` needs a name");
        }
        cur.skip_ws();
        if cur.peek() != Some('{') {
            return cur.fail("expected `{` after the namespace name");
        }
        cur.advance(1);
        cur.skip_ws();
        if !cur.at_end() {
            return cur.fail("expected the end of the line after `{`");
        }
        self.chart.namespaces.push(Namespace { name });
        self.open.push(Open::Namespace(
            self.chart.namespaces.len().saturating_sub(1),
        ));
        Ok(())
    }

    /// A class name: backticked, or letters, digits, `_`, `-` and `.`; then `~generics~`.
    fn name(cur: &mut Cursor) -> Result<(String, String), Fail> {
        let mut name = if cur.peek() == Some('`') {
            cur.advance(1);
            let name = cur.take_while(|c| c != '`');
            if cur.peek() != Some('`') {
                return cur.fail("the name is not closed with a backtick");
            }
            cur.advance(1);
            name
        } else {
            cur.take_while(|c| is_id_char(c) || c == '-' || c == '.')
        };
        if name.is_empty() {
            return cur.fail("expected a class name");
        }
        if cur.peek() == Some('~') {
            cur.advance(1);
            let inner = cur.take_while(|c| c != '~');
            if cur.peek() != Some('~') {
                return cur.fail("the generic type is not closed with `~`");
            }
            cur.advance(1);
            name = format!("{name}~{inner}~");
        }
        let label = generics(&name);
        let bare = name.split('~').next().unwrap_or(&name).to_owned();
        Ok((bare, label))
    }

    /// The class named `name`, created where the open namespace is.
    fn class_named(&mut self, name: &str, label: Option<String>) -> usize {
        let id = slug(name);
        let namespace = self.open.iter().rev().find_map(|o| match o {
            Open::Namespace(n) => Some(*n),
            Open::Members(_) => None,
        });
        let index = if let Some(i) = self.chart.classes.iter().position(|c| c.id == id) {
            i
        } else {
            self.chart.classes.push(Class {
                id,
                label: name.to_owned(),
                annotations: Vec::new(),
                attributes: Vec::new(),
                methods: Vec::new(),
                namespace: None,
                classes: Vec::new(),
            });
            self.chart.classes.len().saturating_sub(1)
        };
        if let Some(class) = self.chart.classes.get_mut(index) {
            if class.namespace.is_none() {
                class.namespace = namespace;
            }
            if let Some(label) = label {
                class.label = label;
            }
        }
        index
    }

    /// `class Name`, `class Name~T~`, `class Name["Label"]`, `class Name {`.
    fn class(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let (name, generic_label) = Self::name(cur)?;
        let label = if cur.peek() == Some('[') {
            cur.advance(1);
            let text = cur.take_while(|c| c != ']');
            if cur.peek() != Some(']') {
                return cur.fail("the label is not closed with `]`");
            }
            cur.advance(1);
            Some(clean_label(&text))
        } else {
            (generic_label != name).then_some(generic_label)
        };
        let index = self.class_named(&name, label);
        let mut classes = Vec::new();
        while cur.starts_with(":::") {
            cur.advance(3);
            classes.push(cur.take_while(|c| is_id_char(c) || c == '-'));
        }
        if let Some(class) = self.chart.classes.get_mut(index) {
            class.classes.extend(classes);
        }
        cur.skip_ws();
        if cur.peek() == Some('{') {
            cur.advance(1);
            self.open.push(Open::Members(index));
            return self.member_line(index, cur);
        }
        if cur.at_end() {
            Ok(())
        } else {
            cur.fail("expected `{` or the end of the line after the class")
        }
    }

    /// A line inside `class Name { … }`, or what follows `{` on its line; a `}` at its end
    /// closes the block, so `class A { +x }` is one line.
    fn member_line(&mut self, class: usize, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let rest = cur.rest();
        let line = rest.trim_end();
        let (line, closes) = line.strip_suffix('}').map_or_else(
            || (line.to_owned(), false),
            |inner| (inner.trim_end().to_owned(), true),
        );
        if line.starts_with("<<") {
            let mut inner = Cursor::new(&line);
            let offset = cur.pos();
            self.annotation_for(class, &mut inner)
                .map_err(|(at, message)| (offset.saturating_add(at), message))?;
        } else if !line.is_empty() {
            self.add_member(class, generics(&line));
        }
        cur.advance(usize::MAX);
        if closes {
            self.open.pop();
        }
        Ok(())
    }

    fn add_member(&mut self, class: usize, member: String) {
        if let Some(class) = self.chart.classes.get_mut(class) {
            if member.contains('(') {
                class.methods.push(member);
            } else {
                class.attributes.push(member);
            }
        }
    }

    /// `<<interface>> Name`.
    fn annotation(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let text = Self::annotation_text(cur)?;
        cur.skip_ws();
        let (name, _) = Self::name(cur)?;
        let class = self.class_named(&name, None);
        if let Some(class) = self.chart.classes.get_mut(class) {
            class.annotations.push(text);
        }
        Ok(())
    }

    /// `<<interface>>` inside the members of a class.
    fn annotation_for(&mut self, class: usize, cur: &mut Cursor) -> Result<(), Fail> {
        let text = Self::annotation_text(cur)?;
        if let Some(class) = self.chart.classes.get_mut(class) {
            class.annotations.push(text);
        }
        Ok(())
    }

    fn annotation_text(cur: &mut Cursor) -> Result<String, Fail> {
        cur.advance(2);
        let text = cur.take_while(|c| c != '>');
        if !cur.starts_with(">>") {
            return cur.fail("`<<` is not closed with `>>`");
        }
        cur.advance(2);
        Ok(format!("«{}»", text.trim()))
    }

    /// `Name : member`, or `A "1" <|-- "*" B : label`.
    fn relation_or_member(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (from, _) = Self::name(cur)?;
        cur.skip_ws();
        if cur.at_end() {
            self.class_named(&from, None);
            return Ok(());
        }
        if cur.peek() == Some(':') && !cur.starts_with(":::") {
            cur.advance(1);
            let member = generics(cur.rest().trim());
            cur.advance(usize::MAX);
            let class = self.class_named(&from, None);
            self.add_member(class, member);
            return Ok(());
        }
        if cur.starts_with(":::") {
            cur.advance(3);
            let class = cur.take_while(|c| is_id_char(c) || c == '-');
            let index = self.class_named(&from, None);
            if let Some(c) = self.chart.classes.get_mut(index) {
                c.classes.push(class);
            }
            return Ok(());
        }
        let from_cardinality = Self::cardinality(cur)?;
        let at = cur.pos();
        let token =
            cur.take_while(|c| matches!(c, '<' | '|' | '*' | 'o' | '>' | '.' | '-' | '(' | ')'));
        let Some((from_head, dashed, to_head)) = Self::arrow(&token) else {
            return Err((
                at,
                "expected a relationship such as `<|--`, `*--`, `-->` or `..>`".to_owned(),
            ));
        };
        cur.skip_ws();
        let to_cardinality = Self::cardinality(cur)?;
        let (to, _) = Self::name(cur)?;
        cur.skip_ws();
        let mut label = None;
        if cur.peek() == Some(':') {
            cur.advance(1);
            label = Some(clean_label(&cur.rest())).filter(|l| !l.is_empty());
            cur.advance(usize::MAX);
        }
        if !cur.at_end() {
            return cur.fail("expected the end of the line after the relationship");
        }
        self.class_named(&from, None);
        self.class_named(&to, None);
        self.chart.relations.push(Relation {
            from: slug(&from),
            to: slug(&to),
            from_head,
            to_head,
            dashed,
            from_cardinality,
            to_cardinality,
            label,
        });
        Ok(())
    }

    /// `"1"` or `"0..*"`, if one is written.
    fn cardinality(cur: &mut Cursor) -> Result<Option<String>, Fail> {
        cur.skip_ws();
        if cur.peek() != Some('"') {
            return Ok(None);
        }
        cur.advance(1);
        let text = cur.take_while(|c| c != '"');
        if cur.peek() != Some('"') {
            return cur.fail("the cardinality is not closed with `\"`");
        }
        cur.advance(1);
        cur.skip_ws();
        Ok(Some(text.trim().to_owned()).filter(|t| !t.is_empty()))
    }

    /// The heads and line of an arrow such as `<|--`, `*..`, `--o`.
    fn arrow(token: &str) -> Option<(Head, bool, Head)> {
        // Longest first, so `<|` is not read as `<`.
        let (left, rest) = [
            ("<|", Head::Triangle),
            ("<", Head::Arrow),
            ("*", Head::DiamondFilled),
            ("o", Head::Diamond),
            ("()", Head::Lollipop),
        ]
        .into_iter()
        .find_map(|(mark, head)| token.strip_prefix(mark).map(|rest| (head, rest)))
        .unwrap_or((Head::None, token));
        let (dashed, rest) = if let Some(rest) = rest.strip_prefix("--") {
            (false, rest)
        } else {
            (true, rest.strip_prefix("..")?)
        };
        let right = match rest {
            "" => Head::None,
            "|>" => Head::Triangle,
            ">" => Head::Arrow,
            "*" => Head::DiamondFilled,
            "o" => Head::Diamond,
            "()" => Head::Lollipop,
            _ => return None,
        };
        Some((left, dashed, right))
    }

    /// `note "text"` or `note for Name "text"`.
    fn note(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let mut class = None;
        if cur.starts_with("for") && cur.at(3).is_some_and(char::is_whitespace) {
            cur.advance(3);
            cur.skip_ws();
            let (name, _) = Self::name(cur)?;
            class = Some(self.class_named(&name, None));
            cur.skip_ws();
        }
        if cur.peek() != Some('"') {
            return cur.fail("expected the text of the note in quotes");
        }
        cur.advance(1);
        let text = cur.take_while(|c| c != '"');
        if cur.peek() != Some('"') {
            return cur.fail("the note is not closed with `\"`");
        }
        cur.advance(1);
        self.chart.notes.push(Note {
            text: clean_label(&text),
            class: class
                .and_then(|i| self.chart.classes.get(i))
                .map(|c| c.id.clone()),
        });
        Ok(())
    }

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

    /// `cssClass "A,B" name`.
    fn css_class(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (ids, class) = Self::word_and_rest(cur);
        let ids = ids.trim_matches('"').to_owned();
        if ids.is_empty() || class.is_empty() {
            return cur.fail("`cssClass` needs class names in quotes and a style class");
        }
        for id in ids.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            let index = self.class_named(id, None);
            if let Some(c) = self.chart.classes.get_mut(index) {
                c.classes.push(class.clone());
            }
        }
        Ok(())
    }

    fn style(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (id, props) = Self::word_and_rest(cur);
        if id.is_empty() {
            return cur.fail("`style` needs a class name");
        }
        self.chart.styles.push((slug(&id), parse_props(&props)));
        Ok(())
    }
}

/// Dash length of dashed relationships.
const DASH: f64 = 5.0;

/// Draw `chart`.
#[must_use]
pub fn to_document(chart: &ClassDiagram) -> Graph {
    let style = |id: &str, classes: &[String]| -> VisualStyle {
        let mut props: Props = Vec::new();
        for class in classes {
            props.extend(chart.class_defs.get(class).cloned().unwrap_or_default());
        }
        for (target, own) in &chart.styles {
            if target == id {
                props.extend(own.clone());
            }
        }
        visual(&props)
    };
    let leaf = |class: &Class| -> NodeSpec {
        let mut rows: Vec<String> = class.annotations.clone();
        rows.extend(class.attributes.iter().cloned());
        if !class.attributes.is_empty() && !class.methods.is_empty() {
            rows.push(CLASS_DIVIDER.to_owned());
        }
        rows.extend(class.methods.iter().cloned());
        NodeSpec {
            id: class.id.clone(),
            label: class.label.clone(),
            shape: if rows.is_empty() {
                NodeShape::Rectangle
            } else {
                NodeShape::Class
            },
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: rows,
            style: style(&class.id, &class.classes),
        }
    };
    let mut root_nodes: Vec<NodeSpec> = chart
        .classes
        .iter()
        .filter(|c| c.namespace.is_none())
        .map(leaf)
        .collect();
    let mut containers: Vec<ContainerSpec> = chart
        .namespaces
        .iter()
        .enumerate()
        .map(|(index, namespace)| ContainerSpec {
            id: slug(&namespace.name),
            label: namespace.name.clone(),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: chart
                .classes
                .iter()
                .filter(|c| c.namespace == Some(index))
                .map(leaf)
                .collect(),
            containers: Vec::new(),
        })
        .collect();

    let mut edges: Vec<EdgeSpec> = chart
        .relations
        .iter()
        .enumerate()
        .map(|(index, r)| relation_edge(index, r))
        .collect();

    // A note is a flag, beside the class it is for (and in its namespace).
    for (index, note) in chart.notes.iter().enumerate() {
        let id = format!("note{}", index.saturating_add(1));
        let spec = NodeSpec {
            id: id.clone(),
            label: note.text.clone(),
            shape: NodeShape::Callout,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle {
                fill: Some("#fff8c5".to_owned()),
                stroke: Some("#c9b458".to_owned()),
                ..VisualStyle::default()
            },
        };
        let namespace = note
            .class
            .as_ref()
            .and_then(|id| chart.classes.iter().find(|c| &c.id == id))
            .and_then(|c| c.namespace);
        match namespace.and_then(|n| containers.get_mut(n)) {
            Some(container) => container.nodes.push(spec),
            None => root_nodes.push(spec),
        }
        if let Some(class) = &note.class {
            edges.push(EdgeSpec {
                id: format!("n{index}"),
                source: EndpointRef::node(id),
                target: EndpointRef::node(class.clone()),
                label: None,
                directed: false,
                bidirectional: false,
                style: EdgeVisualStyle {
                    stroke_dash: Some(4.0),
                    ..EdgeVisualStyle::default()
                },
            });
        }
    }

    Graph {
        doc: GraphDocument {
            title: chart.title.clone(),
            direction: chart.direction,
            root_nodes,
            containers,
            edges,
        },
        warnings: chart.warnings.clone(),
    }
}

/// The edge a relationship draws: from the class that depends to the one it depends on, with the
/// head at the latter. With heads at both ends the head of the last is used for both.
fn relation_edge(index: usize, r: &Relation) -> EdgeSpec {
    let (source, target, head, bidirectional) = match (r.from_head, r.to_head) {
        (Head::None, Head::None) => (&r.from, &r.to, Head::None, false),
        (Head::None, to) => (&r.from, &r.to, to, false),
        (from, Head::None) => (&r.to, &r.from, from, false),
        (_, to) => (&r.from, &r.to, to, true),
    };
    let cardinalities = match (&r.from_cardinality, &r.to_cardinality) {
        (Some(a), Some(b)) => Some(format!("{a} : {b}")),
        (Some(c), None) | (None, Some(c)) => Some(c.clone()),
        (None, None) => None,
    };
    let label = match (&r.label, cardinalities) {
        (Some(text), Some(counts)) => Some(format!("{text}\n{counts}")),
        (Some(text), None) => Some(text.clone()),
        (None, counts) => counts,
    };
    EdgeSpec {
        id: format!("e{index}"),
        source: EndpointRef::node(source.clone()),
        target: EndpointRef::node(target.clone()),
        label,
        directed: head != Head::None,
        bidirectional,
        style: EdgeVisualStyle {
            head: head.marker(),
            stroke_dash: r.dashed.then_some(DASH),
            ..EdgeVisualStyle::default()
        },
    }
}
