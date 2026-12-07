//! [Mermaid](https://mermaid.js.org) diagrams as compound graphs.
//!
//! The text is read ([`flowchart::parse`]) and drawn as a
//! [`GraphDocument`](graph_layout_engine::GraphDocument) ([`to_document`]) for the layout engine.
//! Mermaid's own layout is not used: only what the diagram says (what is connected, what is
//! inside which subgraph, which way it flows, how it is styled).
//!
//! Flowcharts (`flowchart` and `graph`, see [`flowchart`]) and architecture diagrams
//! (`architecture-beta`, see [`architecture`]) and state diagrams (`stateDiagram-v2`, see
//! [`state`]) and entity-relationship diagrams (`erDiagram`, see [`er`]) and class diagrams (`classDiagram`, see [`class`]) are supported. The text may also be a Markdown file, in
//! which case the first ` ```mermaid ` fence is the diagram.
//!
//! ```
//! use graph_layout::input::mermaid::mermaid_to_graph;
//!
//! let graph = mermaid_to_graph("flowchart LR\n  a[Client] --> b{Cache?}\n  b -->|miss| c[(DB)]\n")?;
//! assert_eq!(graph.doc.leaf_node_count(), 3);
//! assert_eq!(graph.doc.edges.len(), 2);
//! # Ok::<(), graph_layout::input::mermaid::MermaidError>(())
//! ```

pub mod architecture;
pub mod class;
pub mod er;
pub mod flowchart;
pub mod graph;
pub mod state;
mod text;

pub use graph::{Graph, to_document};

/// Errors reading a Mermaid diagram.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MermaidError {
    /// The text holds no diagram.
    #[error("no Mermaid diagram: the text is empty")]
    Empty,
    /// The diagram type is not one this crate draws (yet).
    #[error(
        "unsupported Mermaid diagram type `{0}`; supported: flowchart, graph, architecture-beta, stateDiagram-v2, erDiagram, classDiagram"
    )]
    Unsupported(String),
    /// The diagram is not valid.
    #[error("line {line}, column {column}: {message}")]
    Syntax {
        /// Line in the text, from 1.
        line: usize,
        /// Column in the line, from 1.
        column: usize,
        /// What is wrong.
        message: String,
    },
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
        .ok_or(MermaidError::Empty)?;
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
