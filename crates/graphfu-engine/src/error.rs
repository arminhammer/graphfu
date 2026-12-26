//! Error types returned by [`crate::layout`].

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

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
