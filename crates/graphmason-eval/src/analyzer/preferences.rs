//! Human pairwise preferences and scorer calibration.
//!
//! A [`PreferenceSet`] records "which of these two renders is better?" judgments. Evaluating it
//! against the analyzer compares human judgments with the scores before the display clamp.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::analyzer::{AnalyzeConfig, AnalyzeError, analyze_svg_file_with_rank};

/// Which side a human preferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Winner {
    /// The first SVG (`a`) is better.
    A,
    /// The second SVG (`b`) is better.
    B,
    /// No clear preference.
    Tie,
}

/// One human judgment between two SVG renders of the same graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preference {
    /// First SVG path, relative to the preference file's directory.
    pub a: String,
    /// Second SVG path, relative to the preference file's directory.
    pub b: String,
    /// The preferred side.
    pub winner: Winner,
    /// Free-form note (why, or what was wrong).
    #[serde(default)]
    pub note: String,
}

/// A set of pairwise preferences (`preferences.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PreferenceSet {
    /// All recorded judgments.
    pub preferences: Vec<Preference>,
}

impl PreferenceSet {
    /// Parse a preference set from JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`AnalyzeError::Preferences`] on malformed JSON.
    pub fn from_json(json: &str) -> Result<Self, AnalyzeError> {
        serde_json::from_str(json).map_err(|e| AnalyzeError::Preferences(e.to_string()))
    }

    /// Load a preference set from a JSON file.
    ///
    /// # Errors
    ///
    /// Returns [`AnalyzeError::Io`] on read failure or [`AnalyzeError::Preferences`] on bad JSON.
    pub fn from_json_file(path: impl AsRef<Path>) -> Result<Self, AnalyzeError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| AnalyzeError::io(path, e))?;
        Self::from_json(&text)
    }
}

/// Scorer verdict for one preference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairOutcome {
    /// First SVG path (as recorded).
    pub a: String,
    /// Second SVG path (as recorded).
    pub b: String,
    /// Human verdict.
    pub winner: Winner,
    /// Analyzer score before clamping for `a`.
    pub score_a: f64,
    /// Analyzer score before clamping for `b`.
    pub score_b: f64,
    /// `Some(true)` when the scorer ranks the human winner strictly higher, `Some(false)` when it
    /// does not, `None` for human ties.
    pub agrees: Option<bool>,
    /// The human's note.
    pub note: String,
}

impl PairOutcome {
    /// Path of the SVG the human preferred (empty for ties).
    #[must_use]
    pub fn winner_path(&self) -> &str {
        match self.winner {
            Winner::A => &self.a,
            Winner::B => &self.b,
            Winner::Tie => "",
        }
    }

    /// Scorer score of the human-preferred SVG (`NaN` for ties).
    #[must_use]
    pub fn winner_score(&self) -> f64 {
        match self.winner {
            Winner::A => self.score_a,
            Winner::B => self.score_b,
            Winner::Tie => f64::NAN,
        }
    }

    /// Scorer score of the SVG the human did not prefer (`NaN` for ties).
    #[must_use]
    pub fn loser_score(&self) -> f64 {
        match self.winner {
            Winner::A => self.score_b,
            Winner::B => self.score_a,
            Winner::Tie => f64::NAN,
        }
    }
}

/// Agreement between the scorer and human preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationReport {
    /// Pairs with a human winner (ties excluded).
    pub decided: usize,
    /// Decided pairs where the scorer ranks the human winner strictly higher.
    pub agreements: usize,
    /// Human ties (not scored).
    pub ties: usize,
    /// `agreements / decided` (`1.0` when nothing is decided).
    pub agreement: f64,
    /// Per-pair verdicts in input order.
    pub outcomes: Vec<PairOutcome>,
}

/// Score every pair in `set` (paths relative to `base_dir`) and measure agreement.
///
/// # Errors
///
/// Returns any [`AnalyzeError`] from loading or analyzing an SVG.
#[expect(
    clippy::cast_precision_loss,
    reason = "pair counts are tiny and exactly representable"
)]
pub fn evaluate_preferences(
    set: &PreferenceSet,
    base_dir: &Path,
    config: &AnalyzeConfig,
) -> Result<CalibrationReport, AnalyzeError> {
    let score = |rel: &str| -> Result<f64, AnalyzeError> {
        Ok(analyze_svg_file_with_rank(&base_dir.join(rel), config)?.1)
    };
    let mut outcomes = Vec::with_capacity(set.preferences.len());
    let (mut decided, mut agreements, mut ties) = (0_usize, 0_usize, 0_usize);
    for p in &set.preferences {
        let (score_a, score_b) = (score(&p.a)?, score(&p.b)?);
        let agrees = match p.winner {
            Winner::A => Some(score_a > score_b),
            Winner::B => Some(score_b > score_a),
            Winner::Tie => None,
        };
        match agrees {
            Some(true) => {
                decided += 1;
                agreements += 1;
            }
            Some(false) => decided += 1,
            None => ties += 1,
        }
        outcomes.push(PairOutcome {
            a: p.a.clone(),
            b: p.b.clone(),
            winner: p.winner,
            score_a,
            score_b,
            agrees,
            note: p.note.clone(),
        });
    }
    let agreement = if decided == 0 {
        1.0
    } else {
        agreements as f64 / decided as f64
    };
    Ok(CalibrationReport {
        decided,
        agreements,
        ties,
        agreement,
        outcomes,
    })
}
