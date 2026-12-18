//! Typed error types for SVG parsing, flattening, and geometric layout analysis.

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

/// An SVG could not be loaded, parsed, or analyzed.
#[derive(Debug)]
pub struct AnalyzeError {
    kind: Box<AnalyzeErrorKind>,
    captured: Backtrace,
}

/// What stopped the analysis.
#[derive(Debug)]
enum AnalyzeErrorKind {
    /// Filesystem I/O failure when reading an SVG file.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Parsing or geometric extraction of an SVG diagram failed.
    SvgParse(String),
    /// A preference set could not be parsed or was malformed.
    Preferences(String),
}

impl AnalyzeError {
    fn of(kind: AnalyzeErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    /// Reading `path` failed.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::of(AnalyzeErrorKind::Io {
            path: path.into(),
            source,
        })
    }

    pub(crate) fn svg_parse(message: impl Into<String>) -> Self {
        Self::of(AnalyzeErrorKind::SvgParse(message.into()))
    }

    pub(crate) fn preferences(message: impl Into<String>) -> Self {
        Self::of(AnalyzeErrorKind::Preferences(message.into()))
    }

    /// Reading a file failed.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(*self.kind, AnalyzeErrorKind::Io { .. })
    }

    /// The SVG could not be parsed or measured.
    #[must_use]
    pub fn is_svg_parse(&self) -> bool {
        matches!(*self.kind, AnalyzeErrorKind::SvgParse(_))
    }

    /// The preference set is malformed.
    #[must_use]
    pub fn is_preferences(&self) -> bool {
        matches!(*self.kind, AnalyzeErrorKind::Preferences(_))
    }

    /// The file that could not be read, if that is the failure.
    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        match &*self.kind {
            AnalyzeErrorKind::Io { path, .. } => Some(path),
            AnalyzeErrorKind::SvgParse(_) | AnalyzeErrorKind::Preferences(_) => None,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for AnalyzeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            AnalyzeErrorKind::Io { path, source } => {
                write!(f, "I/O error at {}: {source}", path.display())
            }
            AnalyzeErrorKind::SvgParse(message) => write!(f, "SVG analysis failed: {message}"),
            AnalyzeErrorKind::Preferences(message) => {
                write!(f, "invalid preference set: {message}")
            }
        }
    }
}

impl Error for AnalyzeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            AnalyzeErrorKind::Io { source, .. } => Some(source),
            AnalyzeErrorKind::SvgParse(_) | AnalyzeErrorKind::Preferences(_) => None,
        }
    }
}
