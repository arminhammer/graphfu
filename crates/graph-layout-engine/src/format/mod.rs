//! Input format parsers converting source text into [`GraphDocument`].

pub mod d2;

use crate::error::LayoutError;
use crate::ir::GraphDocument;

/// Supported textual graph diagram formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SourceFormat {
    /// D2 diagram language (`.d2`).
    D2,
}

/// Trait implemented by format-specific parsers targeting [`GraphDocument`].
pub trait GraphParser {
    /// Source format handled by this parser.
    fn format(&self) -> SourceFormat;

    /// Parse `input` into a normalized [`GraphDocument`].
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::Parse`] on syntax errors or [`LayoutError::InvalidGraph`]
    /// when references cannot be resolved.
    fn parse(&self, input: &str) -> Result<GraphDocument, LayoutError>;
}

/// Parse source text in `format` into a format-agnostic [`GraphDocument`].
///
/// # Errors
///
/// Propagates parser errors from the underlying [`GraphParser`].
pub fn parse_graph(format: SourceFormat, input: &str) -> Result<GraphDocument, LayoutError> {
    match format {
        SourceFormat::D2 => d2::D2Parser.parse(input),
    }
}
