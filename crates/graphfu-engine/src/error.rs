//! Error types returned by [`crate::format`] and [`crate::layout`].

use thiserror::Error;

/// Errors returned while parsing, validating, or laying out a graph document.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LayoutError {
    /// Input source failed lexical or syntactic parsing.
    #[error("parse error at line {line}: {message}")]
    Parse {
        /// 1-based source line number where parsing failed.
        line: usize,
        /// Human-readable description of the syntax error.
        message: String,
    },

    /// The graph document contains invalid structure or dangling references.
    #[error("invalid graph structure: {message}")]
    InvalidGraph {
        /// Human-readable structural validation failure.
        message: String,
    },

    /// Layout optimization could not produce valid geometry.
    #[error("layout computation failed: {message}")]
    LayoutFailed {
        /// Human-readable layout engine failure.
        message: String,
    },
}
