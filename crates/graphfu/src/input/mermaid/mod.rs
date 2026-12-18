//! [Mermaid](https://mermaid.js.org) diagrams as compound graphs.
//!
//! The text is read ([`flowchart::parse`]) and drawn as a
//! [`GraphDocument`](graphfu_engine::GraphDocument) ([`to_document`]) for the layout engine.
//! Mermaid's own layout is not used: only what the diagram says (what is connected, what is
//! inside which subgraph, which way it flows, how it is styled).
//!
//! Flowcharts (`flowchart` and `graph`, see [`flowchart`]) and architecture diagrams
//! (`architecture-beta`, see [`architecture`]) and state diagrams (`stateDiagram-v2`, see
//! [`state`]) and entity-relationship diagrams (`erDiagram`, see [`er`]) and class diagrams (`classDiagram`, see [`class`]) are supported. The text may also be a Markdown file, in
//! which case the first ` ```mermaid ` fence is the diagram.
//!
//! ```
//! use graphfu::input::mermaid::mermaid_to_graph;
//!
//! let graph = mermaid_to_graph("flowchart LR\n  a[Client] --> b{Cache?}\n  b -->|miss| c[(DB)]\n")?;
//! assert_eq!(graph.doc.leaf_node_count(), 3);
//! assert_eq!(graph.doc.edges.len(), 2);
//! # Ok::<(), graphfu::input::mermaid::MermaidError>(())
//! ```

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

pub mod architecture;
pub mod class;
pub mod er;
pub mod flowchart;
pub mod graph;
pub mod state;
mod text;

pub use graph::{Graph, to_document};

/// The Mermaid text could not be read.
#[derive(Debug)]
pub struct MermaidError {
    kind: Box<MermaidErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum MermaidErrorKind {
    Empty,
    Unsupported {
        kind: String,
    },
    Syntax {
        line: usize,
        column: usize,
        message: String,
    },
}

impl MermaidError {
    fn of(kind: MermaidErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn empty() -> Self {
        Self::of(MermaidErrorKind::Empty)
    }

    pub(crate) fn unsupported(kind: String) -> Self {
        Self::of(MermaidErrorKind::Unsupported { kind })
    }

    pub(crate) fn syntax(line: usize, column: usize, message: String) -> Self {
        Self::of(MermaidErrorKind::Syntax {
            line,
            column,
            message,
        })
    }

    /// The text holds no diagram.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(*self.kind, MermaidErrorKind::Empty)
    }

    /// The diagram type is not one this crate draws (yet).
    #[must_use]
    pub fn is_unsupported(&self) -> bool {
        matches!(*self.kind, MermaidErrorKind::Unsupported { .. })
    }

    /// The diagram is not valid.
    #[must_use]
    pub fn is_syntax(&self) -> bool {
        matches!(*self.kind, MermaidErrorKind::Syntax { .. })
    }

    /// The 1-based line and column of a syntax error.
    #[must_use]
    pub fn position(&self) -> Option<(usize, usize)> {
        match &*self.kind {
            MermaidErrorKind::Syntax { line, column, .. } => Some((*line, *column)),
            MermaidErrorKind::Empty | MermaidErrorKind::Unsupported { .. } => None,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for MermaidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            MermaidErrorKind::Empty => f.write_str("no Mermaid diagram: the text is empty"),
            MermaidErrorKind::Unsupported { kind } => write!(
                f,
                "unsupported Mermaid diagram type `{kind}`; supported: flowchart, graph, architecture-beta, stateDiagram-v2, erDiagram, classDiagram"
            ),
            MermaidErrorKind::Syntax {
                line,
                column,
                message,
            } => write!(f, "line {line}, column {column}: {message}"),
        }
    }
}

impl Error for MermaidError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            MermaidErrorKind::Empty
            | MermaidErrorKind::Unsupported { .. }
            | MermaidErrorKind::Syntax { .. } => None,
        }
    }
}

/// The diagram in `text`: the text itself, or the first ` ```mermaid ` fence of a Markdown file.
/// Lines outside the fence are blanked, so line numbers in errors stay those of the file.
#[must_use]
pub fn diagram_text(text: &str) -> String {
    let is_fence = |line: &str| line.trim_start().starts_with("```mermaid");
    if !text.lines().any(is_fence) {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut inside = false;
    let mut done = false;
    for line in text.lines() {
        if inside && line.trim_start().starts_with("```") {
            inside = false;
            done = true;
        } else if inside {
            out.push_str(line);
        } else if !done && is_fence(line) {
            inside = true;
        }
        out.push('\n');
    }
    out
}

/// Read `text` (a diagram, or a Markdown file with one) and draw it.
///
/// # Errors
///
/// Returns [`MermaidError`] when the text is not a supported, valid diagram.
pub fn mermaid_to_graph(text: &str) -> Result<Graph, MermaidError> {
    let text = diagram_text(text);
    let (_, statements) = text::read_statements(&text);
    let kind = statements
        .first()
        .and_then(|s| s.text.split_whitespace().next())
        .ok_or_else(MermaidError::empty)?;
    match kind {
        "architecture-beta" | "architecture" => {
            Ok(architecture::to_document(&architecture::parse(&text)?))
        }
        "classDiagram" | "classDiagram-v2" => Ok(class::to_document(&class::parse(&text)?)),
        "erDiagram" => Ok(er::to_document(&er::parse(&text)?)),
        "stateDiagram-v2" | "stateDiagram" => Ok(state::to_document(&state::parse(&text)?)),
        _ => Ok(to_document(&flowchart::parse(&text)?)),
    }
}
