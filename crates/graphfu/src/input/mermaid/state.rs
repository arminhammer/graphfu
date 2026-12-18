//! Mermaid `stateDiagram-v2`: states, transitions and composite states.
//!
//! ```text
//! stateDiagram-v2
//!     [*] --> Idle
//!     Idle --> Running : start
//!     state Running {
//!         [*] --> Working
//!         Working --> Paused
//!     }
//!     state check <<choice>>
//!     Running --> check
//!     check --> [*]
//! ```
//!
//! Read: transitions (with text), `[*]` start and end states (one pair per composite state and
//! region), `state "Title" as id`, descriptions (`id : text`), composite states (containers,
//! nested, with their own `direction` and `--` concurrent regions), `<<choice>>`, `<<fork>>` and
//! `<<join>>`, notes (`note right of id : text`, or up to `end note`), and `classDef`, `class`,
//! `:::` and `style`. A start state is a small filled circle, an end state a ringed one, a choice
//! a small diamond, and a fork or join a bar across the flow.

use std::collections::BTreeMap;

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, NodeShape,
    NodeSpec, VisualStyle,
};

use crate::input::mermaid::MermaidError;
use crate::input::mermaid::flowchart::Props;
use crate::input::mermaid::graph::{Graph, visual};
use crate::input::mermaid::text::{
    Cursor, Fail, Statement, clean_label, is_id_char, locate, parse_props, read_statements,
};

/// What a state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// A state with a name.
    Normal,
    /// `[*]` as a source.
    Start,
    /// `[*]` as a target.
    End,
    /// `<<choice>>`
    Choice,
    /// `<<fork>>`
    Fork,
    /// `<<join>>`
    Join,
    /// What a note is written next to.
    Note,
}

/// Where something is: the composite state it is in (none at the top) and its region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[non_exhaustive]
pub struct Scope {
    /// The composite state, by index.
    pub composite: Option<usize>,
    /// The concurrent region of it, from 0.
    pub region: usize,
}

/// A state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct State {
    /// ID the state is drawn with.
    pub id: String,
    /// Its title (`state "Title" as id`), the ID by default.
    pub title: String,
    /// Description lines (`id : text`).
    pub descriptions: Vec<String>,
    /// What it is.
    pub kind: Kind,
    /// Where it is.
    pub scope: Scope,
    /// Classes, in order given.
    pub classes: Vec<String>,
    /// A state later found to be a composite state, mentioned before it was declared.
    pub removed: bool,
}

/// A composite state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Composite {
    /// ID in the source.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Where it is.
    pub scope: Scope,
    /// Its own `direction`.
    pub direction: Option<FlowDirection>,
    /// How many concurrent regions it has (`--` starts the next).
    pub regions: usize,
}

/// A transition.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Transition {
    /// Source: a state or composite state ID.
    pub from: String,
    /// Target.
    pub to: String,
    /// Text on it.
    pub label: Option<String>,
}

/// A note.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Note {
    /// The state it is next to.
    pub state: String,
    /// Whether it is on the left (else the right).
    pub left: bool,
    /// Its text, lines joined by newlines.
    pub text: String,
}

/// A state diagram as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct StateDiagram {
    /// `title` of the front matter.
    pub title: Option<String>,
    /// Flow direction.
    pub direction: FlowDirection,
    /// States in order of appearance.
    pub states: Vec<State>,
    /// Composite states in order of appearance.
    pub composites: Vec<Composite>,
    /// Transitions in order of appearance.
    pub transitions: Vec<Transition>,
    /// Notes in order of appearance.
    pub notes: Vec<Note>,
    /// `classDef`s by name.
    pub class_defs: BTreeMap<String, Props>,
    /// `class` statements: ID and class.
    pub assigned: Vec<(String, String)>,
    /// `style` statements: ID and style.
    pub styles: Vec<(String, Props)>,
    /// Statements that were skipped.
    pub warnings: Vec<String>,
}

/// Read `text` as a state diagram.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is empty, another kind of diagram, or not valid.
pub fn parse(text: &str) -> Result<StateDiagram, MermaidError> {
    let (title, statements) = read_statements(text);
    let mut parser = Parser {
        chart: StateDiagram {
            title,
            ..StateDiagram::default()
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
    if parser.note.is_some() {
        parser
            .chart
            .warnings
            .push("a `note` is not closed with `end note`".to_owned());
    }
    if !parser.open.is_empty() {
        parser
            .chart
            .warnings
            .push("a composite state is not closed with `}`".to_owned());
    }
    Ok(parser.chart)
}

/// A note being read up to `end note`.
struct OpenNote {
    state: String,
    left: bool,
    lines: Vec<String>,
}

#[derive(Default)]
struct Parser {
    chart: StateDiagram,
    /// Composite states being read, innermost last.
    open: Vec<usize>,
    states: BTreeMap<String, usize>,
    composites: BTreeMap<String, usize>,
    note: Option<OpenNote>,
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
        if word != "stateDiagram-v2" && word != "stateDiagram" {
            return Err((0, format!("unsupported:{word}")));
        }
        cur.skip_ws();
        if cur.at_end() {
            Ok(())
        } else {
            cur.fail("expected the end of the line after the diagram type")
        }
    }

    /// Where a state written now goes.
    fn scope(&self) -> Scope {
        self.open.last().map_or_else(Scope::default, |&i| Scope {
            composite: Some(i),
            region: self
                .chart
                .composites
                .get(i)
                .map_or(0, |c| c.regions.saturating_sub(1)),
        })
    }

    /// An ID safe for the scope: start and end states are one per scope.
    fn scoped_id(&self, what: &str, scope: Scope) -> String {
        scope
            .composite
            .and_then(|i| self.chart.composites.get(i))
            .map_or_else(
                || format!("{what}_root"),
                |c| format!("{}_{}{}", c.id, what, scope.region),
            )
    }

    fn statement(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let start = cur.pos();
        if let Some(note) = self.note.as_mut() {
            let line = cur.rest().trim().to_owned();
            if line == "end note" {
                let done = self.note.take();
                if let Some(n) = done {
                    self.add_note(&n.state, n.left, &n.lines.join("\n"));
                }
            } else {
                note.lines.push(clean_label(&line));
            }
            cur.advance(usize::MAX);
            return Ok(());
        }
        let rest = cur.rest();
        let rest = rest.trim();
        if rest == "}" {
            return self.close(cur);
        }
        if rest.starts_with("--") && rest.chars().all(|c| c == '-') {
            return self.region(cur);
        }
        let word = cur.take_while(char::is_alphanumeric);
        let keyword = cur.peek().is_none_or(char::is_whitespace);
        if keyword {
            let handled = match word.as_str() {
                "state" => Some(self.state(cur)),
                "direction" => Some(self.direction(cur)),
                "note" => Some(self.note(cur)),
                "classDef" => Some(self.class_def(cur)),
                "class" => Some(self.class(cur)),
                "style" => Some(self.style(cur)),
                "click" | "accTitle" | "accDescr" | "scale" | "hide" => {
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
        self.transition(cur)
    }

    fn close(&mut self, cur: &Cursor) -> Result<(), Fail> {
        if self.open.pop().is_none() {
            return Err((cur.pos(), "`}` without a `state`".to_owned()));
        }
        Ok(())
    }

    /// `--` inside a composite state starts the next concurrent region.
    fn region(&mut self, cur: &Cursor) -> Result<(), Fail> {
        let Some(composite) = self
            .open
            .last()
            .and_then(|&i| self.chart.composites.get_mut(i))
        else {
            return Err((
                cur.pos(),
                "`--` is only for the regions of a composite state".to_owned(),
            ));
        };
        composite.regions = composite.regions.saturating_add(1);
        Ok(())
    }

    fn direction(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        let direction = FlowDirection::from_keyword(&word)
            .ok_or_else(|| (at, format!("unknown direction `{word}`")))?;
        match self
            .open
            .last()
            .and_then(|&i| self.chart.composites.get_mut(i))
        {
            Some(composite) => composite.direction = Some(direction),
            None => self.chart.direction = direction,
        }
        Ok(())
    }

    /// The state `id`, created where the open composite state is. A composite state's ID is
    /// not a state.
    fn mention(&mut self, id: &str) -> String {
        if self.composites.contains_key(id) {
            return id.to_owned();
        }
        if !self.states.contains_key(id) {
            let scope = self.scope();
            self.states.insert(id.to_owned(), self.chart.states.len());
            self.chart.states.push(State {
                id: id.to_owned(),
                title: id.to_owned(),
                descriptions: Vec::new(),
                kind: Kind::Normal,
                scope,
                classes: Vec::new(),
                removed: false,
            });
        }
        id.to_owned()
    }

    fn state_mut(&mut self, id: &str) -> Option<&mut State> {
        let index = *self.states.get(id)?;
        self.chart.states.get_mut(index)
    }

    /// `state "Title" as id`, `state id { … }`, `state id <<choice>>`.
    fn state(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let mut title = None;
        if cur.peek() == Some('"') {
            cur.advance(1);
            let text = cur.take_while(|c| c != '"');
            if cur.peek() != Some('"') {
                return cur.fail("the title is not closed with `\"`");
            }
            cur.advance(1);
            cur.skip_ws();
            let at = cur.pos();
            if cur.take_while(char::is_alphabetic) != "as" {
                return Err((at, "expected `as` and an ID after the title".to_owned()));
            }
            title = Some(clean_label(&text));
            cur.skip_ws();
        }
        let id = cur.take_while(|c| is_id_char(c) || c == '-');
        if id.is_empty() {
            return cur.fail("expected a state ID");
        }
        cur.skip_ws();
        if cur.peek() == Some('{') {
            return self.composite(&id, title, cur);
        }
        self.mention(&id);
        let mut kind = None;
        if cur.starts_with("<<") {
            cur.advance(2);
            let name = cur.take_while(|c| c != '>');
            if !cur.starts_with(">>") {
                return cur.fail("`<<` is not closed with `>>`");
            }
            cur.advance(2);
            kind = Some(match name.trim() {
                "choice" => Kind::Choice,
                "fork" => Kind::Fork,
                "join" => Kind::Join,
                other => return cur.fail(format!("unknown state type `<<{other}>>`")),
            });
            cur.skip_ws();
        }
        if cur.peek() == Some(':') {
            cur.advance(1);
            let line = clean_label(&cur.rest());
            cur.advance(usize::MAX);
            if let Some(state) = self.state_mut(&id) {
                state.descriptions.push(line);
            }
        }
        if let Some(state) = self.state_mut(&id) {
            if let Some(title) = title {
                state.title = title;
            }
            if let Some(kind) = kind {
                state.kind = kind;
            }
        }
        if cur.at_end() {
            Ok(())
        } else {
            cur.fail("expected the end of the line after the state")
        }
    }

    /// `state id {`, with what follows `{` on its line read as a statement of the composite:
    /// `state A { B --> C }` is one line.
    fn composite(&mut self, id: &str, title: Option<String>, cur: &mut Cursor) -> Result<(), Fail> {
        cur.advance(1);
        cur.skip_ws();
        let offset = cur.pos();
        let rest = cur.rest().trim_end().to_owned();
        cur.advance(usize::MAX);
        let trimmed = rest
            .strip_suffix('}')
            .map(|inner| (inner.trim_end().to_owned(), true));
        let (inner, closes) = trimmed.unwrap_or((rest, false));
        self.open_composite(id, title);
        if !inner.is_empty() {
            let mut inner_cur = Cursor::new(&inner);
            self.statement(&mut inner_cur)
                .map_err(|(at, message)| (offset.saturating_add(at), message))?;
        }
        if closes {
            self.open.pop();
        }
        Ok(())
    }

    fn open_composite(&mut self, id: &str, title: Option<String>) {
        if let Some(index) = self.states.remove(id)
            && let Some(state) = self.chart.states.get_mut(index)
        {
            state.removed = true;
        }
        let scope = self.scope();
        let index = self.chart.composites.len();
        self.composites.entry(id.to_owned()).or_insert(index);
        self.chart.composites.push(Composite {
            id: id.to_owned(),
            title: title.unwrap_or_else(|| id.to_owned()),
            scope,
            direction: None,
            regions: 1,
        });
        self.open.push(index);
    }

    /// `[*]` or a state ID.
    fn endpoint(&mut self, cur: &mut Cursor, target: bool) -> Result<String, Fail> {
        if cur.starts_with("[*]") {
            cur.advance(3);
            let scope = self.scope();
            let (what, kind) = if target {
                ("end", Kind::End)
            } else {
                ("start", Kind::Start)
            };
            let id = self.scoped_id(what, scope);
            if !self.states.contains_key(&id) {
                self.states.insert(id.clone(), self.chart.states.len());
                self.chart.states.push(State {
                    id: id.clone(),
                    title: String::new(),
                    descriptions: Vec::new(),
                    kind,
                    scope,
                    classes: Vec::new(),
                    removed: false,
                });
            }
            return Ok(id);
        }
        let id = cur.take_while(|c| is_id_char(c) || c == '-');
        if id.is_empty() {
            return cur.fail("expected a state ID or `[*]`");
        }
        let id = self.mention(&id);
        let mut classes = Vec::new();
        while cur.starts_with(":::") {
            cur.advance(3);
            classes.push(cur.take_while(|c| is_id_char(c) || c == '-'));
        }
        for class in classes {
            self.chart.assigned.push((id.clone(), class));
        }
        Ok(id)
    }

    /// `a --> b : text`, a description `a : text`, or a bare `a`.
    fn transition(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let from = self.endpoint(cur, false)?;
        cur.skip_ws();
        if cur.at_end() {
            return Ok(());
        }
        if cur.peek() == Some(':') {
            cur.advance(1);
            let line = clean_label(&cur.rest());
            cur.advance(usize::MAX);
            return match self.state_mut(&from) {
                Some(state) => {
                    state.descriptions.push(line);
                    Ok(())
                }
                None => Err((
                    0,
                    format!("`{from}` is a composite state: it has no description"),
                )),
            };
        }
        if !cur.starts_with("-->") {
            return cur.fail("expected `-->`, `:` or the end of the line");
        }
        cur.advance(3);
        cur.skip_ws();
        // A source written `[*]` was a start; the target is rewritten if it is `[*]` too.
        let to = self.endpoint(cur, true)?;
        cur.skip_ws();
        let mut label = None;
        if cur.peek() == Some(':') {
            cur.advance(1);
            label = Some(clean_label(&cur.rest())).filter(|l| !l.is_empty());
            cur.advance(usize::MAX);
        }
        if !cur.at_end() {
            return cur.fail("expected the end of the line after the transition");
        }
        self.chart.transitions.push(Transition { from, to, label });
        Ok(())
    }

    /// `note right of id : text`, or `note left of id` up to `end note`.
    fn note(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let side = cur.take_while(char::is_alphabetic);
        let left = match side.as_str() {
            "left" => true,
            "right" => false,
            _ => {
                return Err((
                    at,
                    "expected `left of` or `right of` after `note`".to_owned(),
                ));
            }
        };
        cur.skip_ws();
        let at = cur.pos();
        if cur.take_while(char::is_alphabetic) != "of" {
            return Err((at, "expected `of` and a state".to_owned()));
        }
        cur.skip_ws();
        let state = cur.take_while(|c| is_id_char(c) || c == '-');
        if state.is_empty() {
            return cur.fail("expected a state");
        }
        cur.skip_ws();
        if cur.peek() == Some(':') {
            cur.advance(1);
            let text = clean_label(&cur.rest());
            cur.advance(usize::MAX);
            self.mention(&state);
            self.add_note(&state, left, &text);
        } else if cur.at_end() {
            self.mention(&state);
            self.note = Some(OpenNote {
                state,
                left,
                lines: Vec::new(),
            });
        } else {
            return cur.fail("expected `:` and the text, or the end of the line");
        }
        Ok(())
    }

    fn add_note(&mut self, state: &str, left: bool, text: &str) {
        self.chart.notes.push(Note {
            state: state.to_owned(),
            left,
            text: text.to_owned(),
        });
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

    fn class(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (ids, class) = Self::word_and_rest(cur);
        if ids.is_empty() || class.is_empty() {
            return cur.fail("`class` needs state IDs and a class name");
        }
        for id in ids.split(',').filter(|i| !i.is_empty()) {
            self.chart.assigned.push((id.to_owned(), class.clone()));
        }
        Ok(())
    }

    fn style(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let (id, props) = Self::word_and_rest(cur);
        if id.is_empty() {
            return cur.fail("`style` needs a state ID");
        }
        self.chart.styles.push((id, parse_props(&props)));
        Ok(())
    }
}

/// Side of a start state's dot.
const START: f64 = 16.0;
/// Side of an end state's ringed dot.
const END: f64 = 22.0;
/// Side of a choice's diamond.
const CHOICE: f64 = 28.0;
/// Length and thickness of a fork or join bar.
const BAR: (f64, f64) = (72.0, 8.0);
/// The color of start states, end states and bars.
const INK: &str = "#0f172a";

/// Draw `chart`.
#[must_use]
pub fn to_document(chart: &StateDiagram) -> Graph {
    Drawing { chart }.draw()
}

struct Drawing<'a> {
    chart: &'a StateDiagram,
}

impl Drawing<'_> {
    fn style(&self, id: &str, base: VisualStyle) -> VisualStyle {
        let mut props: Props = Vec::new();
        for (target, class) in &self.chart.assigned {
            if target == id {
                props.extend(
                    self.chart
                        .class_defs
                        .get(class)
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        for (target, own) in &self.chart.styles {
            if target == id {
                props.extend(own.clone());
            }
        }
        let styled = visual(&props);
        VisualStyle {
            fill: styled.fill.or(base.fill),
            stroke: styled.stroke.or(base.stroke),
            ..styled
        }
    }

    /// The direction a scope flows: its composite state's own, or the enclosing one.
    fn direction_of(&self, composite: Option<usize>) -> FlowDirection {
        let mut at = composite;
        while let Some(c) = at.and_then(|i| self.chart.composites.get(i)) {
            if let Some(direction) = c.direction {
                return direction;
            }
            at = c.scope.composite;
        }
        self.chart.direction
    }

    fn leaf(&self, state: &State) -> NodeSpec {
        let across = matches!(
            self.direction_of(state.scope.composite),
            FlowDirection::Right | FlowDirection::Left
        );
        let ink = VisualStyle {
            fill: Some(INK.to_owned()),
            stroke: Some(INK.to_owned()),
            ..VisualStyle::default()
        };
        let (label, shape, size, base, double_border) = match state.kind {
            Kind::Normal => {
                let mut label = state.title.clone();
                for line in &state.descriptions {
                    label.push('\n');
                    label.push_str(line);
                }
                (
                    label,
                    NodeShape::Rounded,
                    None,
                    VisualStyle::default(),
                    false,
                )
            }
            Kind::Start => (
                String::new(),
                NodeShape::Circle,
                Some((START, START)),
                ink,
                false,
            ),
            Kind::End => (
                String::new(),
                NodeShape::Circle,
                Some((END, END)),
                ink,
                true,
            ),
            Kind::Choice => (
                String::new(),
                NodeShape::Diamond,
                Some((CHOICE, CHOICE)),
                VisualStyle::default(),
                false,
            ),
            Kind::Fork | Kind::Join => {
                let (length, thickness) = BAR;
                let size = if across {
                    (thickness, length)
                } else {
                    (length, thickness)
                };
                (String::new(), NodeShape::Rectangle, Some(size), ink, false)
            }
            Kind::Note => (
                state.title.clone(),
                NodeShape::Callout,
                None,
                VisualStyle {
                    fill: Some("#fff8c5".to_owned()),
                    stroke: Some("#c9b458".to_owned()),
                    ..VisualStyle::default()
                },
                false,
            ),
        };
        let mut style = self.style(&state.id, base);
        style.double_border |= double_border;
        NodeSpec {
            id: state.id.clone(),
            label,
            shape,
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style,
        }
    }

    /// What stands directly in `scope`: its states, and the composite states in it.
    fn contents(&self, scope: Scope) -> (Vec<NodeSpec>, Vec<ContainerSpec>) {
        let nodes = self
            .chart
            .states
            .iter()
            .filter(|s| !s.removed && s.scope == scope)
            .map(|s| self.leaf(s))
            .collect();
        let containers = self
            .chart
            .composites
            .iter()
            .enumerate()
            .filter(|(_, c)| c.scope == scope)
            .map(|(i, _)| self.composite(i))
            .collect();
        (nodes, containers)
    }

    fn composite(&self, index: usize) -> ContainerSpec {
        let Some(composite) = self.chart.composites.get(index) else {
            return ContainerSpec {
                id: String::new(),
                label: String::new(),
                direction: None,
                grid: None,
                near: None,
                pinned: None,
                style: VisualStyle::default(),
                nodes: Vec::new(),
                containers: Vec::new(),
            };
        };
        let (nodes, containers) = if composite.regions == 1 {
            self.contents(Scope {
                composite: Some(index),
                region: 0,
            })
        } else {
            // Concurrent regions: one dashed container each.
            let regions = (0..composite.regions)
                .map(|region| {
                    let (nodes, containers) = self.contents(Scope {
                        composite: Some(index),
                        region,
                    });
                    ContainerSpec {
                        id: format!("{}_region{region}", composite.id),
                        label: String::new(),
                        direction: None,
                        grid: None,
                        near: None,
                        pinned: None,
                        style: VisualStyle {
                            stroke_dash: Some(5.0),
                            ..VisualStyle::default()
                        },
                        nodes,
                        containers,
                    }
                })
                .collect();
            (Vec::new(), regions)
        };
        ContainerSpec {
            id: composite.id.clone(),
            label: composite.title.clone(),
            direction: composite.direction,
            grid: None,
            near: None,
            pinned: None,
            style: self.style(&composite.id, VisualStyle::default()),
            nodes,
            containers,
        }
    }

    fn draw(&self) -> Graph {
        let chart = self.chart;
        let (mut root_nodes, containers) = self.contents(Scope::default());
        let mut containers = containers;
        let mut edges: Vec<EdgeSpec> = chart
            .transitions
            .iter()
            .enumerate()
            .map(|(index, t)| EdgeSpec {
                id: format!("e{index}"),
                source: EndpointRef::node(t.from.clone()),
                target: EndpointRef::node(t.to.clone()),
                label: t.label.clone(),
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            })
            .collect();
        // A note is a flag next to its state, in the state's own container.
        for (index, note) in chart.notes.iter().enumerate() {
            let id = format!("note{}", index.saturating_add(1));
            // A note on a composite state sits beside the composite, in its parent.
            let scope = chart
                .composites
                .iter()
                .find(|c| c.id == note.state)
                .map(|c| c.scope)
                .or_else(|| {
                    chart
                        .states
                        .iter()
                        .find(|s| s.id == note.state && !s.removed)
                        .map(|s| s.scope)
                })
                .unwrap_or_default();
            let spec = self.leaf(&State {
                id: id.clone(),
                title: note.text.clone(),
                descriptions: Vec::new(),
                kind: Kind::Note,
                scope,
                classes: Vec::new(),
                removed: false,
            });
            let placed = if scope == Scope::default() {
                root_nodes.push(spec);
                true
            } else {
                place_note(&mut containers, scope, chart, spec)
            };
            if placed {
                let (source, target) = if note.left {
                    (id, note.state.clone())
                } else {
                    (note.state.clone(), id)
                };
                edges.push(EdgeSpec {
                    id: format!("n{index}"),
                    source: EndpointRef::node(source),
                    target: EndpointRef::node(target),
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
}

/// The container `id`, anywhere in `containers`.
fn find<'a>(containers: &'a mut [ContainerSpec], id: &str) -> Option<&'a mut ContainerSpec> {
    for container in containers {
        if container.id == id {
            return Some(container);
        }
        if let Some(found) = find(&mut container.containers, id) {
            return Some(found);
        }
    }
    None
}

/// Put `note` in the container `scope` names. Returns whether it was found.
fn place_note(
    containers: &mut [ContainerSpec],
    scope: Scope,
    chart: &StateDiagram,
    note: NodeSpec,
) -> bool {
    let Some(index) = scope.composite else {
        return false;
    };
    let Some(composite) = chart.composites.get(index) else {
        return false;
    };
    let wanted = if composite.regions == 1 {
        composite.id.clone()
    } else {
        format!("{}_region{}", composite.id, scope.region)
    };
    match find(containers, &wanted) {
        Some(container) => {
            container.nodes.push(note);
            true
        }
        None => false,
    }
}
