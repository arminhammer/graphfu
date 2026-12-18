//! Mermaid `erDiagram`: entities with attributes, and the relationships between them.
//!
//! ```text
//! erDiagram
//!     CUSTOMER ||--o{ ORDER : places
//!     CUSTOMER {
//!         string name PK
//!         string email UK "work address"
//!     }
//!     ORDER ||--|{ LINE_ITEM : contains
//!     ORDER }o..o| PRODUCT : "may include"
//! ```
//!
//! An entity with attributes is a table: its rows are `name: type [PK, FK]`. One without is a
//! plain box. An entity may be written with an alias (`p["Person"]`) or quoted name. A
//! relationship is an undirected edge, dashed when non-identifying (`..`), labeled with its text
//! and both cardinalities (`1 : 0..*`). `direction` sets the flow.

use graphfu_engine::{
    EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, NodeShape, NodeSpec,
    VisualStyle,
};

use crate::input::mermaid::MermaidError;
use crate::input::mermaid::graph::Graph;
use crate::input::mermaid::text::{Cursor, Fail, Statement, clean_label, locate, read_statements};

/// How many of an entity take part in a relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cardinality {
    /// `|o` / `o|`: zero or one.
    ZeroOrOne,
    /// `||`: exactly one.
    ExactlyOne,
    /// `}o` / `o{`: zero or more.
    ZeroOrMore,
    /// `}|` / `|{`: one or more.
    OneOrMore,
}

impl Cardinality {
    /// How the diagram writes it, as in `0..*`.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::ZeroOrOne => "0..1",
            Self::ExactlyOne => "1",
            Self::ZeroOrMore => "0..*",
            Self::OneOrMore => "1..*",
        }
    }

    /// Read the crow's foot of one side: `||`, `|o`, `o|`, `}o`, `o{`, `}|`, `|{`.
    fn from_token(token: &str) -> Option<Self> {
        if token.chars().count() != 2 || !token.chars().all(|c| matches!(c, '|' | 'o' | '{' | '}'))
        {
            return None;
        }
        let many = token.contains(['{', '}']);
        let zero = token.contains('o');
        let valid = matches!(token, "||" | "|o" | "o|" | "}o" | "o{" | "}|" | "|{");
        valid.then_some(match (many, zero) {
            (true, true) => Self::ZeroOrMore,
            (true, false) => Self::OneOrMore,
            (false, true) => Self::ZeroOrOne,
            (false, false) => Self::ExactlyOne,
        })
    }
}

/// Cardinalities in words, longest first so `one` does not cut `one or more` short.
const CARDINALITY_WORDS: [(&str, Cardinality); 14] = [
    ("zero or more", Cardinality::ZeroOrMore),
    ("zero or many", Cardinality::ZeroOrMore),
    ("one or more", Cardinality::OneOrMore),
    ("one or many", Cardinality::OneOrMore),
    ("zero or one", Cardinality::ZeroOrOne),
    ("one or zero", Cardinality::ZeroOrOne),
    ("exactly one", Cardinality::ExactlyOne),
    ("only one", Cardinality::ExactlyOne),
    ("many(0)", Cardinality::ZeroOrMore),
    ("many(1)", Cardinality::OneOrMore),
    ("one", Cardinality::ExactlyOne),
    ("0+", Cardinality::ZeroOrMore),
    ("1+", Cardinality::OneOrMore),
    ("1", Cardinality::ExactlyOne),
];

/// One attribute of an entity.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attribute {
    /// Its type, as written (`string`, `varchar(255)`).
    pub ty: String,
    /// Its name.
    pub name: String,
    /// `PK`, `FK`, `UK`.
    pub keys: Vec<String>,
    /// The comment in quotes.
    pub comment: Option<String>,
}

impl Attribute {
    /// The row of the table: `name: type [PK, FK]`.
    #[must_use]
    pub fn row(&self) -> String {
        if self.keys.is_empty() {
            format!("{}: {}", self.name, self.ty)
        } else {
            format!("{}: {} [{}]", self.name, self.ty, self.keys.join(", "))
        }
    }
}

/// An entity.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Entity {
    /// The name relationships use.
    pub name: String,
    /// What is drawn instead of the name (`p["Person"]`).
    pub alias: Option<String>,
    /// Its attributes, in order.
    pub attributes: Vec<Attribute>,
}

/// A relationship.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Relationship {
    /// The entity on the left.
    pub left: String,
    /// The entity on the right.
    pub right: String,
    /// How many of the left take part.
    pub left_cardinality: Cardinality,
    /// How many of the right take part.
    pub right_cardinality: Cardinality,
    /// `--` (identifying) rather than `..`.
    pub identifying: bool,
    /// What it says (`places`).
    pub label: Option<String>,
}

/// An entity-relationship diagram as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ErDiagram {
    /// `title` of the front matter.
    pub title: Option<String>,
    /// Flow direction.
    pub direction: FlowDirection,
    /// Entities in order of appearance.
    pub entities: Vec<Entity>,
    /// Relationships in order of appearance.
    pub relationships: Vec<Relationship>,
    /// Statements that were skipped.
    pub warnings: Vec<String>,
}

/// Read `text` as an entity-relationship diagram.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is empty, another kind of diagram, or not valid.
pub fn parse(text: &str) -> Result<ErDiagram, MermaidError> {
    let (title, statements) = read_statements(text);
    let mut parser = Parser {
        chart: ErDiagram {
            title,
            ..ErDiagram::default()
        },
        open: None,
    };
    let mut statements = statements.into_iter();
    let Some(header) = statements.next() else {
        return Err(MermaidError::empty());
    };
    parser.run(&header, |_, cur| Parser::header(cur))?;
    for statement in statements {
        parser.run(&statement, Parser::statement)?;
    }
    if parser.open.is_some() {
        parser
            .chart
            .warnings
            .push("an entity is not closed with `}`".to_owned());
    }
    Ok(parser.chart)
}

struct Parser {
    chart: ErDiagram,
    /// The entity whose attributes are being read.
    open: Option<usize>,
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
        let word = cur.take_while(char::is_alphanumeric);
        if word != "erDiagram" {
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
        if let Some(entity) = self.open {
            return self.attribute(entity, cur);
        }
        let start = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        if cur.peek().is_none_or(char::is_whitespace) {
            match word.as_str() {
                "direction" => return self.direction(cur),
                "style" | "classDef" | "class" | "title" | "accTitle" | "accDescr" | "click" => {
                    self.chart
                        .warnings
                        .push(format!("`{word}` is not drawn: {}", cur.rest().trim()));
                    cur.advance(usize::MAX);
                    return Ok(());
                }
                _ => {}
            }
        }
        cur.set_pos(start);
        self.entity_or_relationship(cur)
    }

    fn direction(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        cur.skip_ws();
        let at = cur.pos();
        let word = cur.take_while(char::is_alphanumeric);
        self.chart.direction = FlowDirection::from_keyword(&word)
            .ok_or_else(|| (at, format!("unknown direction `{word}`")))?;
        Ok(())
    }

    /// An entity name: quoted, or letters, digits and `_` (and `-` between them).
    fn name(cur: &mut Cursor) -> Result<String, Fail> {
        if cur.peek() == Some('"') {
            cur.advance(1);
            let name = cur.take_while(|c| c != '"');
            if cur.peek() != Some('"') {
                return cur.fail("the name is not closed with `\"`");
            }
            cur.advance(1);
            return Ok(clean_label(&name));
        }
        let mut name = String::new();
        loop {
            name.push_str(&cur.take_while(|c| c.is_alphanumeric() || c == '_'));
            if cur.peek() == Some('-') && cur.at(1).is_some_and(char::is_alphanumeric) {
                cur.advance(1);
                name.push('-');
            } else {
                break;
            }
        }
        if name.is_empty() {
            return cur.fail("expected an entity name");
        }
        Ok(name)
    }

    /// The index of entity `name`, created if it is new.
    fn entity(&mut self, name: &str) -> usize {
        if let Some(i) = self.chart.entities.iter().position(|e| e.name == name) {
            return i;
        }
        self.chart.entities.push(Entity {
            name: name.to_owned(),
            alias: None,
            attributes: Vec::new(),
        });
        self.chart.entities.len().saturating_sub(1)
    }

    /// `NAME`, `NAME["Alias"]`, `NAME {`, `A ||--o{ B : label`.
    fn entity_or_relationship(&mut self, cur: &mut Cursor) -> Result<(), Fail> {
        let left = Self::name(cur)?;
        let alias = if cur.peek() == Some('[') {
            cur.advance(1);
            let text = cur.take_while(|c| c != ']');
            if cur.peek() != Some(']') {
                return cur.fail("the alias is not closed with `]`");
            }
            cur.advance(1);
            Some(clean_label(&text)).filter(|a| !a.is_empty())
        } else {
            None
        };
        let index = self.entity(&left);
        if let Some(alias) = alias
            && let Some(entity) = self.chart.entities.get_mut(index)
        {
            entity.alias = Some(alias);
        }
        cur.skip_ws();
        if cur.at_end() {
            return Ok(());
        }
        if cur.peek() == Some('{') {
            cur.advance(1);
            cur.skip_ws();
            if cur.peek() == Some('}') {
                cur.advance(1);
                cur.skip_ws();
                return if cur.at_end() {
                    Ok(())
                } else {
                    cur.fail("expected the end of the line after `}`")
                };
            }
            if !cur.at_end() {
                return cur.fail("attributes go on their own lines");
            }
            self.open = Some(index);
            return Ok(());
        }
        self.relationship(left, cur)
    }

    /// The rest of `left ||--o{ right : label`, after the first name.
    fn relationship(&mut self, left: String, cur: &mut Cursor) -> Result<(), Fail> {
        let at = cur.pos();
        let Some(left_cardinality) = Self::cardinality(cur) else {
            return Err((
                at,
                "expected a relationship such as `||--o{` or `one to many` after the entity"
                    .to_owned(),
            ));
        };
        let line_at = cur.pos();
        let Some(identifying) = Self::line(cur) else {
            return Err((
                line_at,
                "expected `--`, `..`, `to` or `optionally to` between the cardinalities".to_owned(),
            ));
        };
        let right_at = cur.pos();
        let Some(right_cardinality) = Self::cardinality(cur) else {
            return Err((
                right_at,
                "expected a cardinality such as `o{` or `zero or more` after the line".to_owned(),
            ));
        };
        cur.skip_ws();
        let right = Self::name(cur)?;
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
        self.entity(&left);
        self.entity(&right);
        self.chart.relationships.push(Relationship {
            left,
            right,
            left_cardinality,
            right_cardinality,
            identifying,
            label,
        });
        Ok(())
    }

    /// A crow's foot (`|o`, `}|`), or a cardinality in words (`zero or more`, `only one`,
    /// `1+`), with the spaces before and after it.
    fn cardinality(cur: &mut Cursor) -> Option<Cardinality> {
        cur.skip_ws();
        let start = cur.pos();
        let token = cur.take_while(|c| matches!(c, '|' | 'o' | '{' | '}'));
        if let Some(cardinality) = Cardinality::from_token(&token) {
            return Some(cardinality);
        }
        cur.set_pos(start);
        let found = CARDINALITY_WORDS.iter().find(|(words, _)| {
            cur.starts_with(words)
                && cur
                    .at(words.chars().count())
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '-' | '.'))
        })?;
        cur.advance(found.0.chars().count());
        cur.skip_ws();
        Some(found.1)
    }

    /// The line between two cardinalities: whether it is identifying (`--`, `to`) or not
    /// (`..`, `optionally to`).
    fn line(cur: &mut Cursor) -> Option<bool> {
        let start = cur.pos();
        let line = cur.take_while(|c| c == '-' || c == '.');
        match line.as_str() {
            "--" => return Some(true),
            ".." => return Some(false),
            "" => {}
            _ => return None,
        }
        cur.set_pos(start);
        let identifying = if cur.starts_with("optionally ") {
            cur.advance("optionally".len());
            cur.skip_ws();
            false
        } else {
            true
        };
        if !cur.starts_with("to") || cur.at(2).is_some_and(|c| !c.is_whitespace()) {
            return None;
        }
        cur.advance(2);
        Some(identifying)
    }

    /// `type name [PK, FK] ["comment"]`, or the `}` that ends the entity.
    fn attribute(&mut self, entity: usize, cur: &mut Cursor) -> Result<(), Fail> {
        if cur.peek() == Some('}') {
            cur.advance(1);
            cur.skip_ws();
            if !cur.at_end() {
                return cur.fail("expected the end of the line after `}`");
            }
            self.open = None;
            return Ok(());
        }
        let ty = cur.take_while(|c| !c.is_whitespace());
        cur.skip_ws();
        let name = cur.take_while(|c| !c.is_whitespace());
        if ty.is_empty() || name.is_empty() {
            return cur.fail("an attribute is a type and a name");
        }
        let mut keys = Vec::new();
        let mut comment = None;
        loop {
            cur.skip_ws();
            match cur.peek() {
                None => break,
                Some('"') => {
                    cur.advance(1);
                    let text = cur.take_while(|c| c != '"');
                    if cur.peek() != Some('"') {
                        return cur.fail("the comment is not closed with `\"`");
                    }
                    cur.advance(1);
                    comment = Some(clean_label(&text));
                }
                Some(_) => {
                    let at = cur.pos();
                    let words = cur.take_while(|c| !c.is_whitespace() && c != '"');
                    for key in words.split(',').filter(|k| !k.is_empty()) {
                        if !matches!(key, "PK" | "FK" | "UK") {
                            return Err((
                                at,
                                format!("unknown key `{key}`: use `PK`, `FK` or `UK`"),
                            ));
                        }
                        keys.push(key.to_owned());
                    }
                }
            }
        }
        if let Some(entity) = self.chart.entities.get_mut(entity) {
            entity.attributes.push(Attribute {
                ty,
                name,
                keys,
                comment,
            });
        }
        Ok(())
    }
}

/// An ID for an entity name that is safe in the engine: anything but letters, digits, `-` and
/// `_` becomes `_`.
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

/// Draw `chart`.
#[must_use]
pub fn to_document(chart: &ErDiagram) -> Graph {
    let id = |name: &str| slug(name);
    let root_nodes = chart
        .entities
        .iter()
        .map(|entity| {
            let rows: Vec<String> = entity.attributes.iter().map(Attribute::row).collect();
            NodeSpec {
                id: id(&entity.name),
                label: entity.alias.clone().unwrap_or_else(|| entity.name.clone()),
                shape: if rows.is_empty() {
                    NodeShape::Rectangle
                } else {
                    NodeShape::SqlTable
                },
                width: None,
                height: None,
                near: None,
                pinned: None,
                ports: Vec::new(),
                detail_lines: rows,
                style: VisualStyle::default(),
            }
        })
        .collect();
    let edges = chart
        .relationships
        .iter()
        .enumerate()
        .map(|(index, r)| {
            let counts = format!(
                "{} : {}",
                r.left_cardinality.symbol(),
                r.right_cardinality.symbol()
            );
            EdgeSpec {
                id: format!("e{index}"),
                source: EndpointRef::node(id(&r.left)),
                target: EndpointRef::node(id(&r.right)),
                label: Some(match &r.label {
                    Some(label) => format!("{label}\n{counts}"),
                    None => counts,
                }),
                directed: false,
                bidirectional: false,
                style: EdgeVisualStyle {
                    stroke_dash: (!r.identifying).then_some(DASH),
                    ..EdgeVisualStyle::default()
                },
            }
        })
        .collect();
    Graph {
        doc: GraphDocument {
            title: chart.title.clone(),
            direction: chart.direction,
            root_nodes,
            containers: Vec::new(),
            edges,
        },
        warnings: chart.warnings.clone(),
    }
}

/// Dash length of non-identifying relationships.
const DASH: f64 = 5.0;
