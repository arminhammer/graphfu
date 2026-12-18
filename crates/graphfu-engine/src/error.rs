//! Error types returned by [`crate::format`] and [`crate::layout`].

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

/// The source text is not valid syntax.
#[derive(Debug)]
pub struct ParseError {
    line: usize,
    message: String,
    captured: Backtrace,
}

impl ParseError {
    /// An error at 1-based source `line`.
    pub(crate) fn new(line: usize, message: impl Into<String>) -> Self {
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

/// Layout could not produce valid geometry.
#[derive(Debug)]
pub struct LayoutError {
    kind: LayoutErrorKind,
    captured: Backtrace,
}

/// What stopped the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutErrorKind {
    /// Every candidate drawing was rejected.
    NoCandidate,
}

impl LayoutError {
    pub(crate) fn no_candidate() -> Self {
        Self {
            kind: LayoutErrorKind::NoCandidate,
            captured: Backtrace::capture(),
        }
    }

    /// Whether every candidate drawing was rejected.
    #[must_use]
    pub const fn is_no_candidate(&self) -> bool {
        matches!(self.kind, LayoutErrorKind::NoCandidate)
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "parse error at line {}: {}", self.line, self.message)
    }
}

impl Error for ParseError {}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            LayoutErrorKind::NoCandidate => {
                f.write_str("layout failed: portfolio failed to produce any candidate")
            }
        }
    }
}

impl Error for LayoutError {}
