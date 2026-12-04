//! Typed errors for corpus generation, serialization, and D2 rendering.

use std::path::PathBuf;

use graph_layout_analyzer::AnalyzeError;
use thiserror::Error;

/// Errors returned by corpus configuration, generation, manifest I/O, and rendering.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CorpusError {
    /// Invalid configuration or CLI parameter.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// Filesystem I/O failure with path context.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path involved in the failing I/O operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// JSON serialization or deserialization failure with path context.
    #[error("JSON error at {path}: {source}")]
    Json {
        /// Path of the JSON file being read or written.
        path: PathBuf,
        /// Underlying `serde_json` error.
        #[source]
        source: serde_json::Error,
    },

    /// Failure to spawn or execute the `d2` CLI binary itself.
    #[error("failed to execute D2 binary `{binary}`: {source}")]
    D2Invocation {
        /// Executable name or path that failed to run.
        binary: String,
        /// Underlying process spawn error.
        #[source]
        source: std::io::Error,
    },

    /// One or more D2 render jobs failed when running under `ErrorPolicy::FailAtEnd`.
    #[error("{failed} of {total} D2 render jobs failed")]
    RenderFailures {
        /// Number of failed render jobs.
        failed: usize,
        /// Total number of render jobs attempted.
        total: usize,
    },

    /// Parsing or geometric analysis of an SVG diagram failed.
    #[error("SVG analysis failed: {0}")]
    SvgAnalysis(#[from] AnalyzeError),
}

impl CorpusError {
    /// Construct an [`CorpusError::Io`] from a path and [`std::io::Error`].
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Construct a [`CorpusError::Json`] from a path and [`serde_json::Error`].
    #[must_use]
    pub fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.into(),
            source,
        }
    }
}
