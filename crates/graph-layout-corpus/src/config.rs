//! Configuration types for corpus generation and multi-engine rendering.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::CorpusError;

/// Complexity tier controlling target node counts, edge density, and container nesting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Tier {
    /// 3–8 nodes, 0–1 nesting depth.
    Tiny,
    /// 9–24 nodes, 0–2 nesting depth.
    Small,
    /// 25–58 nodes, 1–3 nesting depth.
    Medium,
    /// 60–140 nodes, 2–4 nesting depth.
    Large,
    /// 150–195 nodes, 2–4 nesting depth.
    Stress,
}

/// Numeric bounds governing diagram generation for a [`Tier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierBounds {
    /// Minimum number of nodes in the diagram.
    pub min_nodes: usize,
    /// Maximum number of nodes in the diagram.
    pub max_nodes: usize,
    /// Minimum edge count as a percentage of node count (e.g., `120` = `1.2 * nodes`).
    pub min_edge_ratio_pct: usize,
    /// Maximum edge count as a percentage of node count.
    pub max_edge_ratio_pct: usize,
    /// Minimum container nesting depth.
    pub min_depth: usize,
    /// Maximum container nesting depth.
    pub max_depth: usize,
    /// Minimum number of containers.
    pub min_containers: usize,
    /// Maximum number of containers.
    pub max_containers: usize,
}

impl Tier {
    /// Ordered slice of all complexity tiers from smallest to largest.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Tiny,
            Self::Small,
            Self::Medium,
            Self::Large,
            Self::Stress,
        ]
    }

    /// Lowercase identifier string for this tier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::Stress => "stress",
        }
    }

    /// Generation size and nesting bounds for this tier.
    #[must_use]
    pub const fn bounds(self) -> TierBounds {
        match self {
            Self::Tiny => TierBounds {
                min_nodes: 3,
                max_nodes: 8,
                min_edge_ratio_pct: 100,
                max_edge_ratio_pct: 150,
                min_depth: 0,
                max_depth: 1,
                min_containers: 0,
                max_containers: 1,
            },
            Self::Small => TierBounds {
                min_nodes: 9,
                max_nodes: 24,
                min_edge_ratio_pct: 110,
                max_edge_ratio_pct: 180,
                min_depth: 0,
                max_depth: 2,
                min_containers: 1,
                max_containers: 3,
            },
            Self::Medium => TierBounds {
                min_nodes: 25,
                max_nodes: 58,
                min_edge_ratio_pct: 120,
                max_edge_ratio_pct: 200,
                min_depth: 1,
                max_depth: 3,
                min_containers: 3,
                max_containers: 7,
            },
            Self::Large => TierBounds {
                min_nodes: 60,
                max_nodes: 140,
                min_edge_ratio_pct: 130,
                max_edge_ratio_pct: 210,
                min_depth: 2,
                max_depth: 4,
                min_containers: 6,
                max_containers: 14,
            },
            Self::Stress => TierBounds {
                min_nodes: 150,
                max_nodes: 195,
                min_edge_ratio_pct: 115,
                max_edge_ratio_pct: 140,
                min_depth: 2,
                max_depth: 4,
                min_containers: 10,
                max_containers: 18,
            },
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Tier {
    type Err = CorpusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tiny" => Ok(Self::Tiny),
            "small" => Ok(Self::Small),
            "medium" => Ok(Self::Medium),
            "large" => Ok(Self::Large),
            "stress" => Ok(Self::Stress),
            other => Err(CorpusError::InvalidConfig(format!(
                "unknown tier `{other}` (expected tiny, small, medium, large, stress)"
            ))),
        }
    }
}

/// Built-in D2 layout engine and algorithm variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LayoutVariant {
    /// Dagre directed-graph layout engine.
    Dagre,
    /// ELK layered layout algorithm (ELK default).
    ElkLayered,
    /// ELK force-directed layout algorithm.
    ElkForce,
    /// ELK stress-minimization layout algorithm.
    ElkStress,
    /// ELK `MrTree` spanning-tree layout algorithm.
    ElkMrtree,
    /// ELK radial tree layout algorithm.
    ElkRadial,
    /// Terrastruct TALA architecture layout engine.
    Tala,
}

impl LayoutVariant {
    /// All 7 built-in layout variants (`dagre`, 5 `elk` algorithms, `tala`).
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Dagre,
            Self::ElkLayered,
            Self::ElkForce,
            Self::ElkStress,
            Self::ElkMrtree,
            Self::ElkRadial,
            Self::Tala,
        ]
    }

    /// Canonical variant identifier and filename suffix.
    #[must_use]
    pub const fn file_suffix(self) -> &'static str {
        match self {
            Self::Dagre => "dagre",
            Self::ElkLayered => "elk_layered",
            Self::ElkForce => "elk_force",
            Self::ElkStress => "elk_stress",
            Self::ElkMrtree => "elk_mrtree",
            Self::ElkRadial => "elk_radial",
            Self::Tala => "tala",
        }
    }

    /// Whether this ELK algorithm is restricted to tree-like topologies in `d2 v0.10.1`.
    #[must_use]
    pub const fn is_tree_only(self) -> bool {
        matches!(self, Self::ElkMrtree | Self::ElkRadial)
    }

    /// Exact `d2` CLI layout flags for this variant.
    #[must_use]
    pub fn d2_args(self) -> Vec<String> {
        match self {
            Self::Dagre => vec!["--layout=dagre".to_owned()],
            Self::ElkLayered => vec![
                "--layout=elk".to_owned(),
                "--elk-algorithm=layered".to_owned(),
            ],
            Self::ElkForce => vec![
                "--layout=elk".to_owned(),
                "--elk-algorithm=force".to_owned(),
            ],
            Self::ElkStress => vec![
                "--layout=elk".to_owned(),
                "--elk-algorithm=stress".to_owned(),
            ],
            Self::ElkMrtree => vec![
                "--layout=elk".to_owned(),
                "--elk-algorithm=mrtree".to_owned(),
            ],
            Self::ElkRadial => vec![
                "--layout=elk".to_owned(),
                "--elk-algorithm=radial".to_owned(),
            ],
            Self::Tala => vec!["--layout=tala".to_owned(), "--tala-seeds=1,2,3".to_owned()],
        }
    }
}

impl fmt::Display for LayoutVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.file_suffix())
    }
}

impl FromStr for LayoutVariant {
    type Err = CorpusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dagre" => Ok(Self::Dagre),
            "elk_layered" | "elk-layered" => Ok(Self::ElkLayered),
            "elk_force" | "elk-force" => Ok(Self::ElkForce),
            "elk_stress" | "elk-stress" => Ok(Self::ElkStress),
            "elk_mrtree" | "elk-mrtree" => Ok(Self::ElkMrtree),
            "elk_radial" | "elk-radial" => Ok(Self::ElkRadial),
            "tala" => Ok(Self::Tala),
            other => Err(CorpusError::InvalidConfig(format!(
                "unknown layout variant `{other}`"
            ))),
        }
    }
}

/// Output file format rendered by `d2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OutputFormat {
    /// Scalable Vector Graphics (`.svg`) output under `svgs/`.
    Svg,
    /// Portable Network Graphics (`.png`) raster output under `pngs/`.
    Png,
}

impl OutputFormat {
    /// Ordered slice of all supported output formats (`svg`, `png`).
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Svg, Self::Png]
    }

    /// Lowercase identifier string for this format.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
        }
    }

    /// File extension without leading dot (`"svg"` or `"png"`).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        self.as_str()
    }

    /// Subdirectory under the corpus root where outputs of this format live.
    #[must_use]
    pub const fn directory(self) -> &'static str {
        match self {
            Self::Svg => "svgs",
            Self::Png => "pngs",
        }
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OutputFormat {
    type Err = CorpusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "svg" => Ok(Self::Svg),
            "png" => Ok(Self::Png),
            other => Err(CorpusError::InvalidConfig(format!(
                "unknown output format `{other}` (expected svg, png)"
            ))),
        }
    }
}

/// Strategy for selecting D2 `--theme` values across the corpus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ThemeMode {
    /// Weighted mix of default theme `0`, curated light themes, and dark themes.
    Mixed,
    /// Always use D2 default theme `0`.
    DefaultOnly,
    /// Uniformly sample from all built-in light and dark D2 themes.
    Random,
}

impl ThemeMode {
    /// Lowercase identifier string for this theme mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::DefaultOnly => "default_only",
            Self::Random => "random",
        }
    }
}

impl fmt::Display for ThemeMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ThemeMode {
    type Err = CorpusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mixed" => Ok(Self::Mixed),
            "default_only" | "default-only" => Ok(Self::DefaultOnly),
            "random" => Ok(Self::Random),
            other => Err(CorpusError::InvalidConfig(format!(
                "unknown theme mode `{other}` (expected mixed, default_only, random)"
            ))),
        }
    }
}

/// Explicit toggle for optional diagram feature families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FeatureInclusion {
    /// Include the feature family during generation.
    Included,
    /// Omit the feature family during generation.
    Excluded,
}

/// Behavior when one or more D2 render invocations fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorPolicy {
    /// Persist `manifest.json` with diagnostics, and return `CorpusError::RenderFailures`
    /// only when a non-tree-only (general-purpose) variant fails.
    FailOnCore,
    /// Persist `manifest.json` with diagnostics, then return `CorpusError::RenderFailures`
    /// if any render job fails.
    FailAny,
    /// Persist `manifest.json` with diagnostics and return `Ok(manifest)`.
    IgnoreFailures,
}

/// Configuration for generating a deterministic corpus of `.d2` files and `manifest.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateConfig {
    /// Root output directory where `diagrams/` and `manifest.json` are written.
    pub output_dir: PathBuf,
    /// Number of diagrams to generate (default `10`).
    pub count: usize,
    /// Master deterministic PRNG seed (default `42`).
    pub seed: u64,
    /// Complexity tiers included in ascending order across the corpus.
    pub tiers: Vec<Tier>,
    /// D2 layout variants planned for every diagram in `manifest.json`.
    pub variants: Vec<LayoutVariant>,
    /// Output formats planned for every `(diagram, variant)` pair.
    pub formats: Vec<OutputFormat>,
    /// Whether to include `sql-table` and `class` structured nodes.
    pub structured_shapes: FeatureInclusion,
    /// Whether to include `grid-columns`/`grid-rows` containers.
    pub grid_containers: FeatureInclusion,
    /// Theme selection strategy.
    pub theme_mode: ThemeMode,
    /// Fraction of diagrams rendered with `--sketch` (`0.0..=1.0`).
    pub sketch_rate: f64,
}

impl Default for GenerateConfig {
    fn default() -> Self {
        Self::new(PathBuf::from("examples"))
    }
}

impl GenerateConfig {
    /// Create a default [`GenerateConfig`] targeting `output_dir`.
    #[must_use]
    pub fn new(output_dir: impl Into<PathBuf>) -> Self {
        Self {
            output_dir: output_dir.into(),
            count: 10,
            seed: 42,
            tiers: Tier::all().to_vec(),
            variants: LayoutVariant::all().to_vec(),
            formats: OutputFormat::all().to_vec(),
            structured_shapes: FeatureInclusion::Included,
            grid_containers: FeatureInclusion::Included,
            theme_mode: ThemeMode::Mixed,
            sketch_rate: 0.15,
        }
    }

    /// Validate configuration invariants before running generation.
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::InvalidConfig`] when `count == 0`, `tiers` is empty,
    /// `variants` is empty, or `sketch_rate` is outside `0.0..=1.0`.
    pub fn validate(&self) -> Result<(), CorpusError> {
        if self.count == 0 {
            return Err(CorpusError::InvalidConfig(
                "count must be at least 1".to_owned(),
            ));
        }
        if self.tiers.is_empty() {
            return Err(CorpusError::InvalidConfig(
                "at least one tier must be selected".to_owned(),
            ));
        }
        if self.variants.is_empty() {
            return Err(CorpusError::InvalidConfig(
                "at least one layout variant must be selected".to_owned(),
            ));
        }
        if self.formats.is_empty() {
            return Err(CorpusError::InvalidConfig(
                "at least one output format must be selected".to_owned(),
            ));
        }
        if !(0.0..=1.0).contains(&self.sketch_rate) || self.sketch_rate.is_nan() {
            return Err(CorpusError::InvalidConfig(format!(
                "sketch_rate must be within 0.0..=1.0, got {}",
                self.sketch_rate
            )));
        }
        Ok(())
    }
}

/// Configuration for rendering SVGs and PNGs from an existing `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderConfig {
    /// Path to `manifest.json` describing diagrams and planned renders.
    pub manifest_path: PathBuf,
    /// Path or name of the `d2` executable (default `"d2"`).
    pub d2_bin: PathBuf,
    /// Number of parallel worker threads (`0` is normalized to `1`).
    pub jobs: usize,
    /// Per-render D2 timeout in seconds passed via `--timeout`.
    pub timeout_secs: u64,
    /// Optional allowlist of diagram IDs (empty renders all diagrams).
    pub only_ids: Vec<String>,
    /// Optional allowlist of layout variants (empty renders all planned variants).
    pub only_variants: Vec<LayoutVariant>,
    /// Optional allowlist of output formats (empty renders all planned formats).
    pub only_formats: Vec<OutputFormat>,
    /// Target maximum PNG pixel width/height used when auto-scaling oversized layouts.
    pub png_max_dim: u32,
    /// Failure handling policy when one or more jobs fail.
    pub error_policy: ErrorPolicy,
    /// Automatically analyze completed SVG outputs and persist `layout_metrics` in `manifest.json`.
    pub analyze_svgs: bool,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self::new(PathBuf::from("examples/manifest.json"))
    }
}

impl RenderConfig {
    /// Create a default [`RenderConfig`] reading `manifest_path`.
    #[must_use]
    pub fn new(manifest_path: impl Into<PathBuf>) -> Self {
        let jobs = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
        Self {
            manifest_path: manifest_path.into(),
            d2_bin: PathBuf::from("d2"),
            jobs: jobs.max(1),
            timeout_secs: 30,
            only_ids: Vec::new(),
            only_variants: Vec::new(),
            only_formats: Vec::new(),
            png_max_dim: 8192,
            error_policy: ErrorPolicy::FailOnCore,
            analyze_svgs: true,
        }
    }

    /// Validate render configuration invariants before running D2.
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::InvalidConfig`] when `png_max_dim` is `0` or exceeds
    /// D2's 32,768px per-dimension raster limit.
    pub fn validate(&self) -> Result<(), CorpusError> {
        if self.png_max_dim == 0 || self.png_max_dim > 32_768 {
            return Err(CorpusError::InvalidConfig(format!(
                "png_max_dim must be within 1..=32768, got {}",
                self.png_max_dim
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn default_paths_target_examples_directory() {
        assert_eq!(
            GenerateConfig::default().output_dir,
            PathBuf::from("examples")
        );
        assert_eq!(
            RenderConfig::default().manifest_path,
            PathBuf::from("examples/manifest.json")
        );
    }

    #[test]
    fn validate_rejects_invalid_generate_configs() {
        let cfg = GenerateConfig {
            count: 0,
            ..GenerateConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(CorpusError::InvalidConfig(_))));

        let mut cfg = GenerateConfig::default();
        cfg.tiers.clear();
        assert!(matches!(cfg.validate(), Err(CorpusError::InvalidConfig(_))));

        let mut cfg = GenerateConfig::default();
        cfg.variants.clear();
        assert!(matches!(cfg.validate(), Err(CorpusError::InvalidConfig(_))));

        let mut cfg = GenerateConfig::default();
        cfg.formats.clear();
        assert!(matches!(cfg.validate(), Err(CorpusError::InvalidConfig(_))));

        for bad_rate in [-0.01, 1.01, f64::NAN] {
            let cfg = GenerateConfig {
                sketch_rate: bad_rate,
                ..GenerateConfig::default()
            };
            assert!(matches!(cfg.validate(), Err(CorpusError::InvalidConfig(_))));
        }

        for bad_dim in [0_u32, 32_769_u32, 40_000_u32] {
            let rcfg = RenderConfig {
                png_max_dim: bad_dim,
                ..RenderConfig::default()
            };
            assert!(matches!(
                rcfg.validate(),
                Err(CorpusError::InvalidConfig(_))
            ));
        }
        assert!(RenderConfig::default().validate().is_ok());
    }

    #[test]
    fn layout_variant_tree_only_classification_matches_plan() {
        assert!(LayoutVariant::ElkMrtree.is_tree_only());
        assert!(LayoutVariant::ElkRadial.is_tree_only());
        assert!(!LayoutVariant::Dagre.is_tree_only());
        assert!(!LayoutVariant::ElkLayered.is_tree_only());
        assert!(!LayoutVariant::ElkForce.is_tree_only());
        assert!(!LayoutVariant::ElkStress.is_tree_only());
        assert!(!LayoutVariant::Tala.is_tree_only());
    }

    #[test]
    fn tier_and_variant_from_str_round_trip() {
        for &tier in Tier::all() {
            assert_eq!(tier.to_string().parse::<Tier>().unwrap(), tier);
        }
        for &variant in LayoutVariant::all() {
            assert_eq!(
                variant.to_string().parse::<LayoutVariant>().unwrap(),
                variant
            );
        }
        assert_eq!(
            "elk-layered".parse::<LayoutVariant>().unwrap(),
            LayoutVariant::ElkLayered
        );
        assert_eq!(
            "elk-radial".parse::<LayoutVariant>().unwrap(),
            LayoutVariant::ElkRadial
        );
        for &fmt in OutputFormat::all() {
            assert_eq!(fmt.to_string().parse::<OutputFormat>().unwrap(), fmt);
        }
        assert_eq!(" PNG ".parse::<OutputFormat>().unwrap(), OutputFormat::Png);
        assert!("pdf".parse::<OutputFormat>().is_err());
    }
}
