//! Typed error types for SVG parsing, flattening, and geometric layout analysis.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by SVG loading, XML/vector parsing, and layout quality analysis.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AnalyzeError {
    /// Filesystem I/O failure when reading an SVG file.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path involved in the failing read operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Parsing or geometric extraction of an SVG diagram failed.
    #[error("SVG analysis failed: {0}")]
    SvgParse(String),

    /// A preference set could not be parsed or was malformed.
    #[error("invalid preference set: {0}")]
    Preferences(String),
}

impl AnalyzeError {
    /// Construct an [`AnalyzeError::Io`] from a path and [`std::io::Error`].
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
