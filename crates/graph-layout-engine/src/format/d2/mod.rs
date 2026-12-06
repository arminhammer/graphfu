//! Pure-Rust D2 language parser.

mod lexer;
mod lower;

use crate::error::LayoutError;
use crate::format::{GraphParser, SourceFormat};
use crate::ir::GraphDocument;

/// Parser for D2 diagram sources targeting [`GraphDocument`].
#[derive(Debug, Default, Clone, Copy)]
pub struct D2Parser;

impl GraphParser for D2Parser {
    fn format(&self) -> SourceFormat {
        SourceFormat::D2
    }

    fn parse(&self, input: &str) -> Result<GraphDocument, LayoutError> {
        let stmts = lexer::parse_statements(input)?;
        Ok(lower::lower_statements(&stmts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::NodeShape;

    #[test]
    fn parser_rejects_unclosed_brace_with_line_number() {
        let src = "direction: down\na: \"Start\" {\n  shape: rectangle\n";
        let err = D2Parser.parse(src).unwrap_err();
        assert!(matches!(err, LayoutError::Parse { line: 2, .. }));
    }

    #[test]
    fn parser_rejects_unterminated_pipe_block() {
        let src = "note: |md\n  unterminated markdown";
        let err = D2Parser.parse(src).unwrap_err();
        assert!(matches!(err, LayoutError::Parse { .. }));
    }

    #[test]
    fn parser_normalizes_reverse_edges_and_chains() {
        let src = "a <- b -> c: \"flow\"";
        let doc = D2Parser.parse(src).unwrap();
        assert_eq!(doc.edges.len(), 2);
        assert_eq!(doc.edges.first().unwrap().source.node_id, "b");
        assert_eq!(doc.edges.first().unwrap().target.node_id, "a");
        assert!(doc.edges.first().unwrap().directed);
        assert_eq!(doc.edges.get(1).unwrap().source.node_id, "b");
        assert_eq!(doc.edges.get(1).unwrap().target.node_id, "c");
        assert_eq!(doc.edges.get(1).unwrap().label.as_deref(), Some("flow"));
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
        let doc = D2Parser.parse(src).unwrap();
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
        let doc = D2Parser.parse(src).unwrap();
        let node = |id: &str| doc.root_nodes.iter().find(|n| n.id == id).unwrap();
        assert!(node("api").style.animated);
        assert_eq!(node("api").style.led, ["#22c55e"]);
        assert!(node("worker").style.animated);
        assert_eq!(node("worker").style.led, ["#22c55e", "#ef4444"]);
        assert!(!node("db").style.animated && node("db").style.led.is_empty());
        assert!(doc.edges.iter().all(|e| e.style.animated));
    }
}
