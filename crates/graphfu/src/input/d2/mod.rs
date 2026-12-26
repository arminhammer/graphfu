//! D2 reader: turns a [D2](https://d2lang.com) diagram into a [`GraphDocument`].
//!
//! It covers a subset of D2, not the whole language.
//!
//! ```
//! use graphfu::input::d2::d2_to_document;
//!
//! let doc = d2_to_document("a -> b -> c\n")?;
//! assert_eq!(doc.edges.len(), 2);
//! # Ok::<(), graphfu::input::d2::D2Error>(())
//! ```

mod lexer;
mod lower;

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

use graphfu_engine::GraphDocument;

/// The D2 text is not valid syntax.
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
        write!(f, "parse error at line {}: {}", self.line, self.message)
    }
}

impl Error for D2Error {}

/// Parse D2 `source` into the document the engine lays out.
///
/// # Errors
///
/// Returns [`D2Error`] on syntax errors.
pub fn d2_to_document(source: &str) -> Result<GraphDocument, D2Error> {
    let stmts = lexer::parse_statements(source)?;
    Ok(lower::lower_statements(&stmts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphfu_engine::NodeShape;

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
        assert!(err.message().contains("pipe"));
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
        assert_eq!(desc.shape, NodeShape::Text);
        assert!(desc.label.contains("line one"));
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
}
