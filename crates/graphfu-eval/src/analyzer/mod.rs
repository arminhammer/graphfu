//! Universal SVG graph layout quality analyzer.
//!
//! Supports dialect-aware extraction for D2, Graphviz, and Mermaid SVGs as well
//! as heuristic geometric extraction for arbitrary external SVGs.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub mod aesthetic_metrics;
pub mod error;
pub mod extract;
pub mod geg_metrics;
pub mod geometry;
pub mod patterns;
pub mod preferences;
pub mod score;

#[doc(inline)]
pub use aesthetic_metrics::DiagramAestheticMetrics;
#[doc(inline)]
pub use error::AnalyzeError;
#[doc(inline)]
pub use geg_metrics::GegMetrics;
pub use preferences::{
    CalibrationReport, PairOutcome, Preference, PreferenceSet, Winner, diagram_group,
    evaluate_preferences,
};

/// Expected primary flow axis for directed graph layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[expect(
    clippy::exhaustive_enums,
    reason = "sibling crates match every variant"
)]
pub enum FlowDirection {
    /// Top-to-bottom (`+y`).
    Down,
    /// Left-to-right (`+x`).
    Right,
    /// Bottom-to-top (`-y`).
    Up,
    /// Right-to-left (`-x`).
    Left,
}

impl FlowDirection {
    /// Lowercase identifier string for this flow direction.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Right => "right",
            Self::Up => "up",
            Self::Left => "left",
        }
    }

    /// Unit screen-space direction vector `(dx, dy)` where `+y` points downward.
    #[must_use]
    pub const fn unit_vector(self) -> (f64, f64) {
        match self {
            Self::Down => (0.0, 1.0),
            Self::Right => (1.0, 0.0),
            Self::Up => (0.0, -1.0),
            Self::Left => (-1.0, 0.0),
        }
    }
}

impl fmt::Display for FlowDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FlowDirection {
    type Err = AnalyzeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "down" => Ok(Self::Down),
            "right" => Ok(Self::Right),
            "up" => Ok(Self::Up),
            "left" => Ok(Self::Left),
            other => Err(AnalyzeError::svg_parse(format!(
                "unknown flow direction `{other}` (expected down, right, up, left)"
            ))),
        }
    }
}

/// Detected origin dialect of an analyzed SVG diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SvgDialect {
    /// SVG emitted by D2.
    D2,
    /// SVG emitted by Graphviz (`dot`, `neato`, etc.).
    Graphviz,
    /// SVG emitted by Mermaid.
    Mermaid,
    /// SVG emitted by `graphfu-engine`.
    Graphfu,
    /// Arbitrary or unrecognized external SVG diagram.
    Generic,
}

impl SvgDialect {
    /// Lowercase identifier string for this dialect.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::D2 => "d2",
            Self::Graphviz => "graphviz",
            Self::Mermaid => "mermaid",
            Self::Graphfu => "graphfu",
            Self::Generic => "generic",
        }
    }
}

impl fmt::Display for SvgDialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Strategy used to extract nodes, containers, edges, and labels from an SVG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AnalysisMode {
    /// Detect known generator dialects (`D2`, `Graphviz`, `Mermaid`) and fall back to generic heuristics.
    Auto,
    /// Always use generator-agnostic geometric heuristics regardless of SVG dialect.
    Generic,
}

impl AnalysisMode {
    /// Lowercase identifier string for this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Generic => "generic",
        }
    }
}

impl fmt::Display for AnalysisMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnalysisMode {
    type Err = AnalyzeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "generic" => Ok(Self::Generic),
            other => Err(AnalyzeError::svg_parse(format!(
                "unknown analysis mode `{other}` (expected auto, generic)"
            ))),
        }
    }
}

/// Configuration options for SVG layout analysis.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct AnalyzeConfig {
    /// Extraction mode (`Auto` detects known dialects; `Generic` forces heuristics).
    pub mode: AnalysisMode,
    /// Optional declared primary flow direction for directed flow consistency scoring.
    pub expected_direction: Option<FlowDirection>,
    /// Optional target canvas aspect ratio (`width / height`).
    pub target_aspect_ratio: Option<f64>,
    /// Viewport extent in px (applied symmetrically to both width and height, scaled down to fit,
    /// never up) used when judging text legibility.
    pub target_view_width: f64,
    /// Optional ordered node keys from source declaration order, used to score mental-map
    /// (`order_preservation`) alignment.
    pub expected_node_order: Option<Vec<String>>,
}

impl Default for AnalyzeConfig {
    fn default() -> Self {
        Self {
            mode: AnalysisMode::Auto,
            expected_direction: None,
            target_aspect_ratio: None,
            target_view_width: 1200.0,
            expected_node_order: None,
        }
    }
}

/// Quantitative graph layout quality metrics extracted purely from an SVG.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LayoutQualityReport {
    /// Geometric observations for preference calibration.
    #[serde(default)]
    pub patterns: patterns::LayoutPatterns,
    /// Source file path when loaded via [`analyze_svg_file`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Detected generator dialect of the SVG.
    pub dialect: SvgDialect,
    /// Extraction mode applied (`Auto` or `Generic`).
    pub mode_used: AnalysisMode,
    /// Canvas width in SVG user units.
    pub canvas_width: f64,
    /// Canvas height in SVG user units.
    pub canvas_height: f64,
    /// `max(w, h) / min(w, h)` canvas aspect ratio.
    pub aspect_ratio: f64,
    /// Number of leaf graph nodes detected.
    pub detected_nodes: usize,
    /// Number of enclosing container boxes detected.
    pub detected_containers: usize,
    /// Number of routed edges detected.
    pub detected_edges: usize,
    /// Number of deduplicated text labels detected.
    pub detected_labels: usize,
    /// Transverse edge-to-edge crossing count (excluding shared endpoint contacts).
    pub edge_crossings: usize,
    /// Number of edge crossings drawn as a "line hop" bump (bridged); these are *not* counted in
    /// [`Self::edge_crossings`] and only cost [`BRIDGED_CROSSING_WEIGHT`] of a real crossing.
    #[serde(default)]
    pub edge_hops: usize,
    /// Number of edge pairs sharing a collinear overlapping track segment.
    pub collinear_edge_overlaps: usize,
    /// Total overlapping track length in SVG user units across collinear overlaps.
    pub collinear_overlap_length: f64,
    /// Minimum crossing angle in degrees (`0..=90`), if any crossings exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_crossing_angle_deg: Option<f64>,
    /// Mean crossing angle in degrees (`0..=90`), if any crossings exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean_crossing_angle_deg: Option<f64>,
    /// Count of edges intruding through non-endpoint leaf nodes.
    pub edge_node_overlaps: usize,
    /// Count of overlapping non-ancestor node/container pairs.
    pub node_overlaps: usize,
    /// Count of overlapping deduplicated text label pairs.
    pub label_overlaps: usize,
    /// Count of non-owning (or unmasked owning) edges crossing text label bounding boxes.
    pub label_edge_overlaps: usize,
    /// Count of labels colliding with nodes/unrelated containers or overflowing their box/canvas.
    #[serde(default)]
    pub label_node_overlaps: usize,
    /// Sum of detected edge polyline lengths.
    pub total_edge_length: f64,
    /// Mean length per detected edge.
    pub mean_edge_length: f64,
    /// Sum of significant directional bends across all edges.
    pub total_edge_bends: usize,
    /// Mean bends per detected edge.
    pub mean_edge_bends: f64,
    /// Fraction (`0.0..=1.0`) of total edge length aligned within 5° of horizontal/vertical.
    pub orthogonality_ratio: f64,
    /// Ratio of unioned leaf node area to canvas area (`0.0..=1.0`).
    pub node_area_ratio: f64,
    /// Kruskal Stress Metric (KSM, GEG `kruskal_stress`) in `0.0..=1.0` (higher = better).
    pub kruskal_stress: f64,
    /// Edge-Length Deviation (ELD, GEG §3.2 eq. 4) in `0.0..=1.0` (higher = more uniform).
    pub edge_length_deviation: f64,
    /// Node Resolution (NR, GEG §3.2 eq. 9) in `0.0..=1.0` (higher = better separation).
    pub node_resolution: f64,
    /// Node Uniformity (NU, GEG §3.2 eq. 10) in `0.0..=1.0` (higher = more even grid occupancy).
    pub node_uniformity: f64,
    /// Neighborhood Preservation (NP, GEG §3.2 eq. 8) in `0.0..=1.0` (higher = stronger local preservation).
    pub neighborhood_preservation: f64,
    /// Normalized Edge Crossings (EC, GEG §3.2 eq. 3) in `0.0..=1.0` (higher = fewer crossings).
    pub edge_crossings_score: f64,
    /// Degree (`0.0..=1.0`) to which the extracted graph is a directed acyclic graph.
    #[serde(default)]
    pub dag_likeness: f64,
    /// Raw fraction (`0.0..=1.0`) of directed edges flowing along the target direction.
    #[serde(default)]
    pub raw_flow_consistency: f64,
    /// DAG-likeness-weighted directed flow consistency (`0.0..=1.0`, higher = better).
    #[serde(default)]
    pub directed_flow_consistency: f64,
    /// Normalized edge-bend score (`0.0..=1.0`, higher = fewer bends).
    #[serde(default)]
    pub bend_score: f64,
    /// Normalized edge-length compactness/detour score (`0.0..=1.0`, higher = better).
    #[serde(default)]
    pub edge_length_score: f64,
    /// Count of distinct clustered X center tracks across leaf nodes.
    #[serde(default)]
    pub distinct_x_tracks: usize,
    /// Count of distinct clustered Y center tracks across leaf nodes.
    #[serde(default)]
    pub distinct_y_tracks: usize,
    /// Normalized grid track alignment score (`0.0..=1.0`, higher = better).
    #[serde(default)]
    pub grid_alignment_score: f64,
    /// Logarithmic aspect-ratio error (`>= 0.0`, lower = closer to target/tolerance).
    #[serde(default)]
    pub aspect_ratio_error: f64,
    /// Normalized aspect-ratio score (`0.0..=1.0`, higher = better).
    #[serde(default)]
    pub aspect_ratio_score: f64,
    /// Fraction (`0.0..=1.0`) of the `32x32` occupancy grid left empty.
    #[serde(default)]
    pub wasted_whitespace_ratio: f64,
    /// Complement of wasted whitespace (`1.0 - wasted_whitespace_ratio`) in `0.0..=1.0`.
    #[serde(default)]
    pub whitespace_efficiency: f64,
    /// Mean routed edge length divided by `sqrt(canvas area)` (scale-free edge economy; lower is
    /// denser and more compact).
    #[serde(default)]
    pub edge_length_ratio: f64,
    /// Combined compactness in `0.0..=1.0` (higher = denser): the geometric mean of node-area
    /// density and edge economy. Dense "metro line" layouts score high; sprawling sparse
    /// layouts with long detours score low.
    #[serde(default)]
    pub compactness_score: f64,
    /// Median label text height at viewing size, in px: the diagram is scaled to fit both width
    /// and height inside [`AnalyzeConfig::target_view_width`] (down only). `0.0` when there are no
    /// labels.
    #[serde(default)]
    pub effective_text_px: f64,
    /// Legibility in `0.0..=1.0`: `0` at or below `5px` effective text, `1` at `11px` or more
    /// (`1.0` when the diagram has no labels).
    #[serde(default)]
    pub legibility_score: f64,
    /// Composite readability score in `0.0..=100.0` (higher is cleaner).
    pub overall_score: f64,
}

/// Fraction of a real crossing charged for a crossing that is bridged by a line hop.
pub const BRIDGED_CROSSING_WEIGHT: f64 = 0.2;

/// Analyze an in-memory SVG document and compute graph layout quality metrics.
///
/// # Errors
///
/// Returns [`AnalyzeError::is_svg_parse`] if the XML/SVG cannot be parsed.
pub fn analyze_svg_str(
    svg: &str,
    config: &AnalyzeConfig,
) -> Result<LayoutQualityReport, AnalyzeError> {
    let scene = extract::extract_scene(svg, config.mode)?;
    Ok(score::score_scene(&scene, config))
}

/// Analyze an in-memory SVG document and also return the per-criterion rank penalties behind its
/// score (see [`score::RankTerms`]).
///
/// # Errors
///
/// Returns [`AnalyzeError::is_svg_parse`] if the XML/SVG cannot be parsed.
pub fn analyze_svg_str_with_terms(
    svg: &str,
    config: &AnalyzeConfig,
) -> Result<(LayoutQualityReport, score::RankTerms), AnalyzeError> {
    let scene = extract::extract_scene(svg, config.mode)?;
    Ok(score::score_scene_with_terms(&scene, config))
}

/// Load an SVG file from `path` and compute graph layout quality metrics.
///
/// # Errors
///
/// Returns [`AnalyzeError::is_io`] on read failure or [`AnalyzeError::is_svg_parse`] on parse error.
pub fn analyze_svg_file(
    path: impl AsRef<Path>,
    config: &AnalyzeConfig,
) -> Result<LayoutQualityReport, AnalyzeError> {
    Ok(analyze_svg_file_with_rank(path.as_ref(), config)?.0)
}

fn analyze_svg_file_with_rank(
    path: &Path,
    config: &AnalyzeConfig,
) -> Result<(LayoutQualityReport, f64), AnalyzeError> {
    let svg = std::fs::read_to_string(path).map_err(|err| AnalyzeError::io(path, err))?;
    let scene = extract::extract_scene(&svg, config.mode)?;
    let (mut report, rank_score) = score::score_scene_with_rank(&scene, config);
    report.source = Some(path.display().to_string());
    Ok((report, rank_score))
}
