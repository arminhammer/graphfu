//! Typed errors for corpus generation, serialization, and D2 rendering.

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::analyzer::AnalyzeError;

/// Corpus configuration, generation, manifest I/O, or D2 rendering failed.
#[derive(Debug)]
pub struct CorpusError {
    kind: Box<CorpusErrorKind>,
    captured: Backtrace,
}

/// What stopped the corpus run.
#[derive(Debug)]
enum CorpusErrorKind {
    /// Invalid configuration or CLI parameter.
    InvalidConfig(String),
    /// Filesystem I/O failure with path context.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// JSON serialization or deserialization failure with path context.
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    /// Failure to spawn or execute the `d2` CLI binary itself.
    D2Invocation {
        binary: String,
        source: std::io::Error,
    },
    /// One or more D2 render jobs failed under a failing `ErrorPolicy`.
    RenderFailures { failed: usize, total: usize },
    /// Parsing or geometric analysis of an SVG diagram failed.
    SvgAnalysis(AnalyzeError),
}

impl CorpusError {
    fn of(kind: CorpusErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    /// A configuration or parameter is invalid.
    #[must_use]
    pub fn invalid_config(message: impl Into<String>) -> Self {
        Self::of(CorpusErrorKind::InvalidConfig(message.into()))
    }

    /// Reading or writing `path` failed.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::of(CorpusErrorKind::Io {
            path: path.into(),
            source,
        })
    }

    /// Serializing or deserializing the JSON at `path` failed.
    #[must_use]
    pub fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Self::of(CorpusErrorKind::Json {
            path: path.into(),
            source,
        })
    }

    /// The `d2` executable `binary` failed to run.
    #[must_use]
    pub fn d2_invocation(binary: impl Into<String>, source: std::io::Error) -> Self {
        Self::of(CorpusErrorKind::D2Invocation {
            binary: binary.into(),
            source,
        })
    }

    pub(crate) fn render_failures(failed: usize, total: usize) -> Self {
        Self::of(CorpusErrorKind::RenderFailures { failed, total })
    }

    /// The configuration or a parameter is invalid.
    #[must_use]
    pub fn is_invalid_config(&self) -> bool {
        matches!(*self.kind, CorpusErrorKind::InvalidConfig(_))
    }

    /// Reading or writing a file failed.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(*self.kind, CorpusErrorKind::Io { .. })
    }

    /// A JSON file could not be read or written.
    #[must_use]
    pub fn is_json(&self) -> bool {
        matches!(*self.kind, CorpusErrorKind::Json { .. })
    }

    /// The `d2` executable failed to run.
    #[must_use]
    pub fn is_d2_invocation(&self) -> bool {
        matches!(*self.kind, CorpusErrorKind::D2Invocation { .. })
    }

    /// Render jobs failed, as `(failed, total)`.
    #[must_use]
    pub fn render_failures_count(&self) -> Option<(usize, usize)> {
        match *self.kind {
            CorpusErrorKind::RenderFailures { failed, total } => Some((failed, total)),
            CorpusErrorKind::InvalidConfig(_)
            | CorpusErrorKind::Io { .. }
            | CorpusErrorKind::Json { .. }
            | CorpusErrorKind::D2Invocation { .. }
            | CorpusErrorKind::SvgAnalysis(_) => None,
        }
    }

    /// An SVG could not be analyzed.
    #[must_use]
    pub fn is_svg_analysis(&self) -> bool {
        matches!(*self.kind, CorpusErrorKind::SvgAnalysis(_))
    }

    /// The file involved, for I/O and JSON failures.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &*self.kind {
            CorpusErrorKind::Io { path, .. } | CorpusErrorKind::Json { path, .. } => Some(path),
            CorpusErrorKind::InvalidConfig(_)
            | CorpusErrorKind::D2Invocation { .. }
            | CorpusErrorKind::RenderFailures { .. }
            | CorpusErrorKind::SvgAnalysis(_) => None,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for CorpusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            CorpusErrorKind::InvalidConfig(message) => {
                write!(f, "invalid configuration: {message}")
            }
            CorpusErrorKind::Io { path, source } => {
                write!(f, "I/O error at {}: {source}", path.display())
            }
            CorpusErrorKind::Json { path, source } => {
                write!(f, "JSON error at {}: {source}", path.display())
            }
            CorpusErrorKind::D2Invocation { binary, source } => {
                write!(f, "failed to execute D2 binary `{binary}`: {source}")
            }
            CorpusErrorKind::RenderFailures { failed, total } => {
                write!(f, "{failed} of {total} D2 render jobs failed")
            }
            CorpusErrorKind::SvgAnalysis(source) => write!(f, "SVG analysis failed: {source}"),
        }
    }
}

impl Error for CorpusError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            CorpusErrorKind::Io { source, .. } | CorpusErrorKind::D2Invocation { source, .. } => {
                Some(source)
            }
            CorpusErrorKind::Json { source, .. } => Some(source),
            CorpusErrorKind::SvgAnalysis(source) => Some(source),
            CorpusErrorKind::InvalidConfig(_) | CorpusErrorKind::RenderFailures { .. } => None,
        }
    }
}

impl From<AnalyzeError> for CorpusError {
    fn from(source: AnalyzeError) -> Self {
        Self::of(CorpusErrorKind::SvgAnalysis(source))
    }
}
