//! Evaluation commands: generate and render D2 corpora, analyze SVGs, benchmark and calibrate.

use super::{benchmark, calibrate};

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};

use graphfu_eval::analyzer::{
    AnalysisMode, AnalyzeConfig, FlowDirection as AnalyzerFlowDirection, LayoutQualityReport,
    analyze_svg_file,
};
use graphfu_eval::corpus::{
    ErrorPolicy, FeatureInclusion, GenerateConfig, LayoutVariant, Manifest, OutputFormat,
    ProcessD2Runner, RenderConfig, RenderStatus, ThemeMode, Tier, analyze_manifest,
    generate_corpus, render_manifest, run_corpus,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliAnalysisMode {
    Auto,
    Generic,
}

impl From<CliAnalysisMode> for AnalysisMode {
    fn from(value: CliAnalysisMode) -> Self {
        match value {
            CliAnalysisMode::Auto => Self::Auto,
            CliAnalysisMode::Generic => Self::Generic,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTier {
    Tiny,
    Small,
    Medium,
    Large,
    Stress,
}

impl From<CliTier> for Tier {
    fn from(value: CliTier) -> Self {
        match value {
            CliTier::Tiny => Self::Tiny,
            CliTier::Small => Self::Small,
            CliTier::Medium => Self::Medium,
            CliTier::Large => Self::Large,
            CliTier::Stress => Self::Stress,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliLayoutVariant {
    #[value(name = "dagre")]
    Dagre,
    #[value(name = "elk_layered", alias = "elk-layered")]
    ElkLayered,
    #[value(name = "elk_force", alias = "elk-force")]
    ElkForce,
    #[value(name = "elk_stress", alias = "elk-stress")]
    ElkStress,
    #[value(name = "elk_mrtree", alias = "elk-mrtree")]
    ElkMrtree,
    #[value(name = "elk_radial", alias = "elk-radial")]
    ElkRadial,
    #[value(name = "tala")]
    Tala,
}

impl From<CliLayoutVariant> for LayoutVariant {
    fn from(value: CliLayoutVariant) -> Self {
        match value {
            CliLayoutVariant::Dagre => Self::Dagre,
            CliLayoutVariant::ElkLayered => Self::ElkLayered,
            CliLayoutVariant::ElkForce => Self::ElkForce,
            CliLayoutVariant::ElkStress => Self::ElkStress,
            CliLayoutVariant::ElkMrtree => Self::ElkMrtree,
            CliLayoutVariant::ElkRadial => Self::ElkRadial,
            CliLayoutVariant::Tala => Self::Tala,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliOutputFormat {
    Svg,
    Png,
}

impl From<CliOutputFormat> for OutputFormat {
    fn from(value: CliOutputFormat) -> Self {
        match value {
            CliOutputFormat::Svg => Self::Svg,
            CliOutputFormat::Png => Self::Png,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliThemeMode {
    Mixed,
    DefaultOnly,
    Random,
}

impl From<CliThemeMode> for ThemeMode {
    fn from(value: CliThemeMode) -> Self {
        match value {
            CliThemeMode::Mixed => Self::Mixed,
            CliThemeMode::DefaultOnly => Self::DefaultOnly,
            CliThemeMode::Random => Self::Random,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliFlowDirection {
    Down,
    Right,
    Up,
    Left,
}

impl From<CliFlowDirection> for AnalyzerFlowDirection {
    fn from(value: CliFlowDirection) -> Self {
        match value {
            CliFlowDirection::Down => Self::Down,
            CliFlowDirection::Right => Self::Right,
            CliFlowDirection::Up => Self::Up,
            CliFlowDirection::Left => Self::Left,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Generate a D2 corpus + manifest.json, then render it with every d2 layout engine.
    Corpus(RunArgs),
    /// Generate diagrams/ and manifest.json without invoking d2.
    Generate(GenerateArgs),
    /// Render SVGs and PNGs from an existing manifest.json.
    Render(RenderArgs),
    /// Analyze layout quality metrics (crossings, overlaps, bends, aesthetics) from SVG files.
    Analyze(AnalyzeArgs),
    /// Compare D2 baseline engines and the pure-Rust engine across corpus & TALA presets.
    Benchmark(BenchmarkArgs),
    /// Report how well the analyzer score agrees with recorded human layout preferences.
    Calibrate(CalibrateArgs),
    /// Write an interactive HTML page for labelling A/B layout preferences.
    PreferenceSheet(PreferenceSheetArgs),
}

#[derive(Debug, Clone, Args)]
pub(crate) struct CalibrateArgs {
    /// Path to a `preferences.json` (image paths inside are relative to its directory).
    #[arg(default_value = "tests/fixtures/preferences/preferences.json")]
    preferences: PathBuf,
    /// Emit the full report as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct PreferenceSheetArgs {
    /// Repository root holding `out/` and `examples/svgs/`.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Output HTML file.
    #[arg(long, default_value = "out/preference-sheet.html")]
    out: PathBuf,
    /// Directory where the exported `preferences.json` will be stored.
    #[arg(long, default_value = "tests/fixtures/preferences")]
    prefs_dir: PathBuf,
    /// Number of pairs to label.
    #[arg(long, default_value_t = 40)]
    count: usize,
    /// Maximum pairs per diagram.
    #[arg(long, default_value_t = 2)]
    per_group: usize,
    /// Seed for deterministic pair selection and A/B shuffling.
    #[arg(long, default_value = "layout-prefs")]
    seed: String,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct BenchmarkArgs {
    /// Path to generated corpus `manifest.json`.
    #[arg(long, short = 'm', default_value = "examples/manifest.json")]
    manifest: PathBuf,

    /// Directory containing vendored TALA presets (`render-manifest.json` + `positioning/`).
    #[arg(long, short = 'p', default_value = "tests/fixtures/tala-layouts")]
    presets: PathBuf,

    /// Print full benchmark report as JSON instead of summary tables.
    #[arg(long)]
    json: bool,

    /// Optional file path to write the JSON benchmark report.
    #[arg(long, short = 'o')]
    out: Option<PathBuf>,

    /// Directory to save all `graphfu-engine` SVGs alongside `compare.html` and `benchmark.json`.
    #[arg(long, default_value = "out")]
    save_svgs: PathBuf,

    /// Skip writing SVG files, `compare.html`, and `benchmark.json` to disk.
    #[arg(long)]
    no_save: bool,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct AnalyzeArgs {
    /// One or more SVG files or directories containing SVG files.
    #[arg(required_unless_present = "manifest", conflicts_with = "manifest", num_args = 1..)]
    paths: Vec<PathBuf>,

    /// Backfill `layout_metrics` onto completed SVG renders inside an existing `manifest.json`.
    #[arg(long, short = 'm')]
    manifest: Option<PathBuf>,

    /// Extraction mode (`auto` detects D2/Graphviz/Mermaid/Graphfu; `generic` forces heuristics).
    #[arg(long, value_enum, default_value_t = CliAnalysisMode::Auto)]
    mode: CliAnalysisMode,

    /// Expected flow direction for directed-flow consistency scoring.
    #[arg(long, value_enum)]
    direction: Option<CliFlowDirection>,

    /// Target `width / height` aspect ratio override.
    #[arg(long)]
    target_ar: Option<f64>,

    /// Print JSON reports instead of a human-readable summary table.
    #[arg(long)]
    json: bool,

    /// Optional file path to write JSON analysis reports.
    #[arg(long, short = 'o')]
    out: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct GenerateArgs {
    /// Output directory where diagrams/, svgs/, pngs/, and manifest.json live.
    #[arg(long, short = 'o', default_value = "examples")]
    out: PathBuf,

    /// Number of diagrams to generate.
    #[arg(long, short = 'n', default_value_t = 10)]
    count: usize,

    /// Deterministic PRNG seed.
    #[arg(long, short = 's', default_value_t = 42)]
    seed: u64,

    /// Comma-separated subset of complexity tiers to include.
    #[arg(long, value_delimiter = ',')]
    tiers: Vec<CliTier>,

    /// Comma-separated subset of layout variants to plan.
    #[arg(long, value_delimiter = ',')]
    variants: Vec<CliLayoutVariant>,

    /// Comma-separated output formats to plan (default: svg,png).
    #[arg(long, value_delimiter = ',')]
    formats: Vec<CliOutputFormat>,

    /// Exclude structured sql-table and class nodes.
    #[arg(long)]
    no_structured_shapes: bool,

    /// Exclude grid-columns containers.
    #[arg(long)]
    no_grid_containers: bool,

    /// Strategy for selecting D2 --theme values.
    #[arg(long, value_enum, default_value_t = CliThemeMode::Mixed)]
    theme_mode: CliThemeMode,

    /// Probability (0.0..=1.0) of enabling --sketch per diagram.
    #[arg(long, default_value_t = 0.15)]
    sketch_rate: f64,
}

impl GenerateArgs {
    fn into_config(self) -> GenerateConfig {
        let mut cfg = GenerateConfig::new(self.out);
        cfg.count = self.count;
        cfg.seed = self.seed;
        if !self.tiers.is_empty() {
            cfg.tiers = self.tiers.into_iter().map(Into::into).collect();
        }
        if !self.variants.is_empty() {
            cfg.variants = self.variants.into_iter().map(Into::into).collect();
        }
        if !self.formats.is_empty() {
            cfg.formats = self.formats.into_iter().map(Into::into).collect();
        }
        if self.no_structured_shapes {
            cfg.structured_shapes = FeatureInclusion::Excluded;
        }
        if self.no_grid_containers {
            cfg.grid_containers = FeatureInclusion::Excluded;
        }
        cfg.theme_mode = self.theme_mode.into();
        cfg.sketch_rate = self.sketch_rate;
        cfg
    }
}

#[derive(Debug, Clone, Args)]
pub(crate) struct RenderArgs {
    /// Path to manifest.json.
    #[arg(long, short = 'm', default_value = "examples/manifest.json")]
    manifest: PathBuf,

    /// Path or executable name of the d2 CLI binary.
    #[arg(long, default_value = "d2")]
    d2_bin: PathBuf,

    /// Parallel render worker count.
    #[arg(long, short = 'j')]
    jobs: Option<usize>,

    /// Per-render timeout in seconds enforced by watchdog and d2 --timeout.
    #[arg(long, default_value_t = 30)]
    timeout_secs: u64,

    /// Comma-separated diagram IDs to render (default: all).
    #[arg(long, value_delimiter = ',')]
    only_ids: Vec<String>,

    /// Comma-separated layout variants to render (default: all in manifest).
    #[arg(long, value_delimiter = ',')]
    only_variants: Vec<CliLayoutVariant>,

    /// Comma-separated output formats to render (default: all in manifest).
    #[arg(long, value_delimiter = ',')]
    only_formats: Vec<CliOutputFormat>,

    /// Maximum PNG width/height in pixels before auto-scaling down (1..=32768).
    #[arg(long, default_value_t = 8192)]
    png_max_dim: u32,

    /// Fail if any render job fails, including tree-only ELK variants.
    #[arg(long, conflicts_with = "ignore_failures")]
    strict: bool,

    /// Exit zero even if core render jobs fail (still recorded in manifest.json).
    #[arg(long)]
    ignore_failures: bool,

    /// Skip automatic SVG layout quality analysis after rendering.
    #[arg(long)]
    no_analyze: bool,
}

impl RenderArgs {
    fn into_config(self) -> RenderConfig {
        let mut cfg = RenderConfig::new(self.manifest);
        cfg.d2_bin = self.d2_bin;
        if let Some(j) = self.jobs {
            cfg.jobs = j.max(1);
        }
        cfg.timeout_secs = self.timeout_secs;
        cfg.only_ids = self.only_ids;
        cfg.only_variants = self.only_variants.into_iter().map(Into::into).collect();
        cfg.only_formats = self.only_formats.into_iter().map(Into::into).collect();
        cfg.png_max_dim = self.png_max_dim;
        cfg.error_policy = if self.ignore_failures {
            ErrorPolicy::IgnoreFailures
        } else if self.strict {
            ErrorPolicy::FailAny
        } else {
            ErrorPolicy::FailOnCore
        };
        cfg.analyze_svgs = !self.no_analyze;
        cfg
    }
}

#[derive(Debug, Clone, Args)]
pub(crate) struct RunArgs {
    #[command(flatten)]
    generate: GenerateArgs,

    /// Path or executable name of the d2 CLI binary.
    #[arg(long, default_value = "d2")]
    d2_bin: PathBuf,

    /// Parallel render worker count.
    #[arg(long, short = 'j')]
    jobs: Option<usize>,

    /// Per-render timeout in seconds enforced by watchdog and d2 --timeout.
    #[arg(long, default_value_t = 30)]
    timeout_secs: u64,

    /// Maximum PNG width/height in pixels before auto-scaling down (1..=32768).
    #[arg(long, default_value_t = 8192)]
    png_max_dim: u32,

    /// Fail if any render job fails, including tree-only ELK variants.
    #[arg(long, conflicts_with = "ignore_failures")]
    strict: bool,

    /// Exit zero even if core render jobs fail (still recorded in manifest.json).
    #[arg(long)]
    ignore_failures: bool,

    /// Skip automatic SVG layout quality analysis after rendering.
    #[arg(long)]
    no_analyze: bool,
}

fn print_summary(manifest: &Manifest, out_dir: &std::path::Path) {
    let total_renders: usize = manifest.diagrams.iter().map(|d| d.renders.len()).sum();
    let ok_renders: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Ok)
        .count();
    let svg_total: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.format == OutputFormat::Svg)
        .count();
    let svg_ok: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.format == OutputFormat::Svg && r.status == RenderStatus::Ok)
        .count();
    let png_total: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.format == OutputFormat::Png)
        .count();
    let png_ok: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.format == OutputFormat::Png && r.status == RenderStatus::Ok)
        .count();
    let failed_renders: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Failed)
        .count();
    let core_failed: usize = manifest
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Failed && !r.variant.is_tree_only())
        .count();
    println!(
        "corpus: {} diagrams, renders ok={ok_renders}/{total_renders} (svg={svg_ok}/{svg_total} png={png_ok}/{png_total}) failed={failed_renders} (core_failed={core_failed}), out={}",
        manifest.diagrams.len(),
        out_dir.display()
    );
}

fn run_all(args: RunArgs) -> Result<()> {
    let out_dir = args.generate.out.clone();
    let gen_cfg = args.generate.into_config();
    let mut render_cfg = RenderConfig::new(out_dir.join("manifest.json"));
    render_cfg.d2_bin = args.d2_bin;
    if let Some(j) = args.jobs {
        render_cfg.jobs = j.max(1);
    }
    render_cfg.timeout_secs = args.timeout_secs;
    render_cfg.png_max_dim = args.png_max_dim;
    render_cfg.error_policy = if args.ignore_failures {
        ErrorPolicy::IgnoreFailures
    } else if args.strict {
        ErrorPolicy::FailAny
    } else {
        ErrorPolicy::FailOnCore
    };
    render_cfg.analyze_svgs = !args.no_analyze;

    let runner = ProcessD2Runner::new(&render_cfg.d2_bin);
    let manifest = run_corpus(&gen_cfg, &render_cfg, &runner)?;
    print_summary(&manifest, &out_dir);
    Ok(())
}

/// Run one evaluation command.
pub(crate) fn run(command: Command) -> Result<()> {
    match command {
        Command::Corpus(args) => run_all(args),
        Command::Generate(args) => {
            let out_dir = args.out.clone();
            let cfg = args.into_config();
            let manifest = generate_corpus(&cfg)?;
            print_summary(&manifest, &out_dir);
            Ok(())
        }
        Command::Render(args) => {
            let out_dir = args
                .manifest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."))
                .to_path_buf();
            let cfg = args.into_config();
            let runner = ProcessD2Runner::new(&cfg.d2_bin);
            let manifest = render_manifest(&cfg, &runner)?;
            print_summary(&manifest, &out_dir);
            Ok(())
        }
        Command::Analyze(args) => run_analyze(&args),
        Command::Benchmark(args) => run_benchmark(&args),
        Command::Calibrate(args) => calibrate::run_calibrate(&args.preferences, args.json),
        Command::PreferenceSheet(args) => {
            let n = calibrate::run_preference_sheet(
                &args.root,
                &args.out,
                &args.prefs_dir,
                args.count,
                args.per_group,
                &args.seed,
            )?;
            println!("wrote {} with {n} pairs", args.out.display());
            Ok(())
        }
    }
}

fn collect_svg_paths(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in inputs {
        if path.is_dir() {
            let mut dir_svgs: Vec<PathBuf> = std::fs::read_dir(path)?
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"))
                })
                .collect();
            dir_svgs.sort();
            files.extend(dir_svgs);
        } else if path.is_file() {
            files.push(path.clone());
        } else {
            anyhow::bail!("path not found: {}", path.display());
        }
    }
    if files.is_empty() {
        anyhow::bail!("no .svg files found in specified inputs");
    }
    Ok(files)
}

fn print_analysis_table(reports: &[LayoutQualityReport]) {
    println!(
        "{:<24} {:<11} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5}",
        "source",
        "dialect",
        "nodes",
        "edges",
        "cross",
        "colin",
        "edgNd",
        "ndOv",
        "lblOv",
        "flow",
        "bend",
        "elen",
        "grid",
        "ar",
        "wspc",
        "score"
    );
    for r in reports {
        let name = r
            .source
            .as_deref()
            .and_then(|s| std::path::Path::new(s).file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("<memory>");
        let lbl_ov = r
            .label_overlaps
            .saturating_add(r.label_edge_overlaps)
            .saturating_add(r.label_node_overlaps);
        println!(
            "{:<24} {:<11} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.1}",
            name,
            r.dialect.as_str(),
            r.detected_nodes,
            r.detected_edges,
            r.edge_crossings,
            r.collinear_edge_overlaps,
            r.edge_node_overlaps,
            r.node_overlaps,
            lbl_ov,
            r.directed_flow_consistency,
            r.bend_score,
            r.edge_length_score,
            r.grid_alignment_score,
            r.aspect_ratio_score,
            r.whitespace_efficiency,
            r.overall_score
        );
    }
}

fn run_analyze(args: &AnalyzeArgs) -> Result<()> {
    let config = AnalyzeConfig {
        mode: args.mode.into(),
        expected_direction: args.direction.map(Into::into),
        target_aspect_ratio: args.target_ar,
        ..AnalyzeConfig::default()
    };
    let reports = if let Some(manifest_path) = &args.manifest {
        let manifest = analyze_manifest(manifest_path, &config)?;
        manifest
            .diagrams
            .into_iter()
            .flat_map(|d| d.renders)
            .filter_map(|r| {
                r.layout_metrics.map(|mut report| {
                    report.source = Some(r.output_path);
                    report
                })
            })
            .collect()
    } else {
        let files = collect_svg_paths(&args.paths)?;
        let mut out = Vec::with_capacity(files.len());
        for file in &files {
            out.push(analyze_svg_file(file, &config)?);
        }
        out
    };

    if let Some(out_path) = &args.out {
        let mut json = serde_json::to_string_pretty(&reports)?;
        json.push('\n');
        std::fs::write(out_path, json)?;
    }

    if args.json {
        if reports.len() == 1
            && let Some(single) = reports.first()
        {
            println!("{}", serde_json::to_string_pretty(single)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&reports)?);
        }
    } else {
        print_analysis_table(&reports);
    }
    Ok(())
}

fn run_benchmark(args: &BenchmarkArgs) -> Result<()> {
    let save_dir = (!args.no_save).then_some(args.save_svgs.as_path());
    let report = benchmark::run_benchmark_suite(&args.manifest, &args.presets, save_dir)?;
    if let Some(dir) = save_dir {
        println!(
            "saved engine SVGs + comparison gallery to {}",
            dir.join("compare.html").display()
        );
    }
    if let Some(out_path) = &args.out {
        let mut json = serde_json::to_string_pretty(&report)?;
        json.push('\n');
        std::fs::write(out_path, json)?;
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        benchmark::print_benchmark_tables(&report);
    }
    Ok(())
}
