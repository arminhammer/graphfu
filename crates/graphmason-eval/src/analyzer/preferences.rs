//! Human pairwise preferences and scorer calibration.
//!
//! A [`PreferenceSet`] records "which of these two renders is better?" judgments. Evaluating it
//! against the analyzer compares human judgments with the scores before the display clamp.

use std::collections::BTreeMap;
use std::path::{Component, Path};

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

impl Preference {
    /// Canonical diagram group identifier shared by both SVG paths.
    #[must_use]
    pub fn diagram_group(&self) -> String {
        diagram_group(&self.a, &self.b)
    }
}

const ENGINE_SUFFIXES: &[&str] = &[
    "_graphmason_engine",
    "_graph_layout_engine",
    "_elk_layered",
    "_elk_radial",
    "_elk_mrtree",
    "_tala",
    "_dagre",
    "_elk",
];

fn strip_engine_suffix(stem: &str) -> &str {
    for suffix in ENGINE_SUFFIXES {
        if let Some(prefix) = stem.strip_suffix(suffix)
            && !prefix.is_empty()
        {
            return prefix;
        }
    }
    stem
}

fn infer_path_group(path: &str) -> Option<String> {
    let p = Path::new(path);
    let parts: Vec<&str> = p
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect();
    if let Some(pos) = parts.iter().position(|&seg| seg == "tala-layouts")
        && let Some(&name) = parts.get(pos + 1)
    {
        return Some(format!("preset/{name}"));
    }
    if let Some(pos) = parts.iter().position(|&seg| seg == "tala-real-world")
        && let Some(&file) = parts.get(pos + 1)
    {
        let stem = Path::new(file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file);
        return Some(format!("preset/{}", strip_engine_suffix(stem)));
    }
    let stem = p.file_stem()?.to_str()?;
    let prefix = strip_engine_suffix(stem);
    if let Some((head, _)) = stem.split_once('_')
        && !head.is_empty()
        && head.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(format!("corpus/{head}"));
    }
    (prefix != stem).then(|| prefix.to_owned())
}

fn non_generic_parent(path: &str) -> Option<&str> {
    let parent = Path::new(path)
        .parent()?
        .file_name()
        .and_then(|s| s.to_str())?;
    let is_generic = matches!(
        parent,
        "" | "." | ".." | "out" | "corpus" | "svgs" | "preferences" | "examples" | "fixtures"
    );
    (!is_generic).then_some(parent)
}

/// Extract a canonical diagram group identifier from a pairwise comparison's SVG paths.
#[must_use]
pub fn diagram_group(path_a: &str, path_b: &str) -> String {
    let cand_a = infer_path_group(path_a);
    let cand_b = infer_path_group(path_b);
    if let (Some(ga), Some(gb)) = (&cand_a, &cand_b)
        && ga == gb
    {
        return ga.clone();
    }
    if let Some(ga) = cand_a {
        let tail = ga.rsplit('/').next().unwrap_or(&ga);
        if path_b.contains(tail) {
            return ga;
        }
    }
    if let Some(gb) = cand_b {
        let tail = gb.rsplit('/').next().unwrap_or(&gb);
        if path_a.contains(tail) {
            return gb;
        }
    }
    if let (Some(pa), Some(pb)) = (non_generic_parent(path_a), non_generic_parent(path_b))
        && pa == pb
    {
        return pa.to_owned();
    }
    let stem_a = Path::new(path_a)
        .file_stem()
        .and_then(|s| s.to_str())
        .map_or(path_a, strip_engine_suffix);
    let stem_b = Path::new(path_b)
        .file_stem()
        .and_then(|s| s.to_str())
        .map_or(path_b, strip_engine_suffix);
    if stem_a <= stem_b {
        format!("{stem_a}::{stem_b}")
    } else {
        format!("{stem_b}::{stem_a}")
    }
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
    /// Canonical diagram group shared by both paths.
    #[serde(default)]
    pub group: String,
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
    /// Distinct diagram groups with at least one decided pair.
    #[serde(default)]
    pub group_count: usize,
    /// Decided diagram groups where every decided pair agreed with the scorer.
    #[serde(default)]
    pub groups_fully_agreed: usize,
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
    let mut group_stats: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for p in &set.preferences {
        let (score_a, score_b) = (score(&p.a)?, score(&p.b)?);
        let group = p.diagram_group();
        let agrees = match p.winner {
            Winner::A => Some(score_a > score_b),
            Winner::B => Some(score_b > score_a),
            Winner::Tie => None,
        };
        match agrees {
            Some(true) => {
                decided += 1;
                agreements += 1;
                let entry = group_stats.entry(group.clone()).or_default();
                entry.0 += 1;
                entry.1 += 1;
            }
            Some(false) => {
                decided += 1;
                let entry = group_stats.entry(group.clone()).or_default();
                entry.0 += 1;
            }
            None => ties += 1,
        }
        outcomes.push(PairOutcome {
            a: p.a.clone(),
            b: p.b.clone(),
            group,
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
    let group_count = group_stats.len();
    let groups_fully_agreed = group_stats
        .values()
        .filter(|&&(grp_decided, grp_agreed)| grp_decided > 0 && grp_decided == grp_agreed)
        .count();
    Ok(CalibrationReport {
        decided,
        agreements,
        ties,
        agreement,
        group_count,
        groups_fully_agreed,
        outcomes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_svg(dir: &Path, name: &str, crossings: bool) {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let body = if crossings {
            r#"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 240 200" width="240" height="200">
  <g data-node-id="a"><rect x="20" y="20" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="b"><rect x="180" y="20" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="c"><rect x="20" y="140" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="d"><rect x="180" y="140" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="d"><path d="M 60 35 L 180 155" fill="none" stroke="black"/></g>
  <g data-edge-id="e1" data-edge-src="b" data-edge-dst="c"><path d="M 180 35 L 60 155" fill="none" stroke="black"/></g>
</svg>"#
        } else {
            r#"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 240 200" width="240" height="200">
  <g data-node-id="a"><rect x="20" y="20" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="b"><rect x="180" y="20" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="c"><rect x="20" y="140" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-node-id="d"><rect x="180" y="140" width="40" height="30" fill="none" stroke="black"/></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="c"><path d="M 40 50 L 40 140" fill="none" stroke="black"/></g>
  <g data-edge-id="e1" data-edge-src="b" data-edge-dst="d"><path d="M 200 50 L 200 140" fill="none" stroke="black"/></g>
</svg>"#
        };
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn diagram_group_extracts_corpus_presets_and_fallbacks() {
        assert_eq!(
            diagram_group(
                "../../../out/corpus/0049_graphmason_engine.svg",
                "../../../examples/svgs/0049_dagre.svg"
            ),
            "corpus/0049"
        );
        assert_eq!(
            diagram_group(
                "../../../out/corpus/0049_graph_layout_engine.svg",
                "../../../examples/svgs/0049_tala.svg"
            ),
            "corpus/0049"
        );
        assert_eq!(
            diagram_group(
                "../../../out/tala-real-world/ross_overview_graphmason_engine.svg",
                "../tala-layouts/ross_overview/tala.svg"
            ),
            "preset/ross_overview"
        );
        assert_eq!(
            diagram_group(
                "../../../out/tala-real-world/ross_overview_graph_layout_engine.svg",
                "../tala-layouts/ross_overview/elk.svg"
            ),
            "preset/ross_overview"
        );
        assert_eq!(
            diagram_group("uncrossed.svg", "crossing.svg"),
            "crossing::uncrossed"
        );
    }

    #[test]
    fn evaluate_preferences_reports_group_counts_and_full_agreements() {
        let dir = std::env::temp_dir().join(format!("gl-prefs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        write_test_svg(&dir, "out/corpus/0001_graphmason_engine.svg", false);
        write_test_svg(&dir, "examples/svgs/0001_dagre.svg", true);
        write_test_svg(&dir, "examples/svgs/0001_tala.svg", false);
        write_test_svg(&dir, "out/corpus/0002_graphmason_engine.svg", true);
        write_test_svg(&dir, "examples/svgs/0002_dagre.svg", false);
        write_test_svg(
            &dir,
            "out/tala-real-world/demo_graphmason_engine.svg",
            false,
        );
        write_test_svg(&dir, "tests/fixtures/tala-layouts/demo/tala.svg", true);

        let set = PreferenceSet {
            preferences: vec![
                // Group corpus/0001: 1st agrees, 2nd disagrees -> not fully agreed
                Preference {
                    a: "out/corpus/0001_graphmason_engine.svg".to_owned(),
                    b: "examples/svgs/0001_dagre.svg".to_owned(),
                    winner: Winner::A,
                    note: String::new(),
                },
                Preference {
                    a: "examples/svgs/0001_tala.svg".to_owned(),
                    b: "examples/svgs/0001_dagre.svg".to_owned(),
                    winner: Winner::B,
                    note: String::new(),
                },
                // Group corpus/0002: tie only -> excluded from decided group_count
                Preference {
                    a: "out/corpus/0002_graphmason_engine.svg".to_owned(),
                    b: "examples/svgs/0002_dagre.svg".to_owned(),
                    winner: Winner::Tie,
                    note: String::new(),
                },
                // Group preset/demo: 1/1 agrees -> fully agreed
                Preference {
                    a: "out/tala-real-world/demo_graphmason_engine.svg".to_owned(),
                    b: "tests/fixtures/tala-layouts/demo/tala.svg".to_owned(),
                    winner: Winner::A,
                    note: String::new(),
                },
            ],
        };

        let report = evaluate_preferences(&set, &dir, &AnalyzeConfig::default()).unwrap();
        assert_eq!(report.decided, 3);
        assert_eq!(report.agreements, 2);
        assert_eq!(report.ties, 1);
        assert_eq!(report.group_count, 2);
        assert_eq!(report.groups_fully_agreed, 1);
        assert_eq!(report.outcomes[0].group, "corpus/0001");
        assert_eq!(report.outcomes[3].group, "preset/demo");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
