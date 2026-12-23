//! Step definitions for `graphfu` BDD features.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::needless_pass_by_value,
    clippy::used_underscore_binding,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]
use graphfu_eval::num::Cast as _;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use cucumber::{given, then, when};
use graphfu_eval::analyzer::{AnalyzeConfig, LayoutQualityReport, SvgDialect, analyze_svg_file};
use graphfu_eval::corpus::{
    CorpusError, D2Runner, ErrorPolicy, FeatureInclusion, GenerateConfig, LayoutVariant, Manifest,
    OutputFormat, ProcessD2Runner, RenderConfig, RenderOutcome, RenderStatus, Tier,
    analyze_manifest, generate_corpus, parse_svg_viewbox, render_manifest, run_corpus,
};
use serde::Deserialize;
use tempfile::TempDir;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Deserialize)]
struct UpstreamManifest {
    renders: Vec<UpstreamRenderEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct UpstreamRenderEntry {
    fixture: String,
    engine: String,
    path: String,
    bytes: u64,
    view_box: String,
    #[serde(default)]
    assets: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct PresetFixtureEntry {
    is_positioning: bool,
    fixture: String,
    engine: String,
    svg_rel_path: String,
    bytes: u64,
    view_box: String,
    assets: Vec<String>,
}

#[derive(Debug, Default, cucumber::World)]
pub(crate) struct TestWorld {
    dir_a: Option<TempDir>,
    dir_b: Option<TempDir>,
    manifest: Option<Manifest>,
    last_error: Option<String>,
    preset_root: Option<PathBuf>,
    preset_entries: Vec<PresetFixtureEntry>,
    preset_reports: Vec<(String, LayoutQualityReport)>,
    compiled_preset_svgs: Vec<PathBuf>,
}

impl TestWorld {
    fn root_a(&self) -> &Path {
        self.dir_a
            .as_ref()
            .expect("workspace A must be initialized")
            .path()
    }

    fn root_b(&self) -> &Path {
        self.dir_b
            .as_ref()
            .expect("workspace B must be initialized")
            .path()
    }

    const fn manifest(&self) -> &Manifest {
        self.manifest
            .as_ref()
            .expect("manifest must have been generated or loaded")
    }
}

fn minimal_mock_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(33);
    bytes.extend_from_slice(PNG_MAGIC);
    bytes.extend_from_slice(&13_u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0]); // placeholder CRC for mock test
    bytes
}

struct MockD2Runner {
    fail_variant: Option<LayoutVariant>,
}

impl D2Runner for MockD2Runner {
    fn version(&self) -> Result<String, CorpusError> {
        Ok("v0.10.1-mock".to_owned())
    }

    fn render(
        &self,
        _input_d2: &Path,
        output_path: &Path,
        format: OutputFormat,
        args: &[String],
        _timeout_secs: u64,
    ) -> Result<RenderOutcome, CorpusError> {
        if let Some(fail_var) = self.fail_variant {
            let matches_variant = fail_var.d2_args().iter().all(|flag| args.contains(flag));
            if matches_variant {
                return Ok(RenderOutcome::Failed {
                    duration_ms: 5,
                    error: format!("simulated failure for {fail_var}"),
                });
            }
        }
        match format {
            OutputFormat::Svg => {
                let svg = r#"<?xml version="1.0" encoding="utf-8"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 240"><rect width="10" height="10"/></svg>"#;
                std::fs::write(output_path, svg).map_err(|e| CorpusError::io(output_path, e))?;
                Ok(RenderOutcome::Succeeded {
                    duration_ms: 4,
                    output_bytes: svg.len().to_u64(),
                    viewbox: Some([0.0, 0.0, 320.0, 240.0]),
                    png_dimensions: None,
                })
            }
            OutputFormat::Png => {
                let png = minimal_mock_png(320, 240);
                std::fs::write(output_path, &png).map_err(|e| CorpusError::io(output_path, e))?;
                Ok(RenderOutcome::Succeeded {
                    duration_ms: 6,
                    output_bytes: png.len().to_u64(),
                    viewbox: None,
                    png_dimensions: Some([320, 240]),
                })
            }
            other => Err(CorpusError::invalid_config(format!(
                "unsupported format in mock runner: {other:?}"
            ))),
        }
    }
}

fn parse_tiers(csv: &str) -> Vec<Tier> {
    csv.split(',')
        .map(|s| s.trim().parse::<Tier>().unwrap())
        .collect()
}

fn parse_variants(csv: &str) -> Vec<LayoutVariant> {
    csv.split(',')
        .map(|s| s.trim().parse::<LayoutVariant>().unwrap())
        .collect()
}

fn parse_formats(csv: &str) -> Vec<OutputFormat> {
    csv.split(',')
        .map(|s| s.trim().parse::<OutputFormat>().unwrap())
        .collect()
}

fn parse_ids(csv: &str) -> Vec<String> {
    csv.split(',').map(|s| s.trim().to_owned()).collect()
}

fn collect_d2_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let dir = root.join("diagrams");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|res| res.unwrap().path())
        .collect();
    entries.sort();
    entries
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = std::fs::read(&p).unwrap();
            (name, bytes)
        })
        .collect()
}

#[given("an empty temporary workspace")]
fn empty_workspace(world: &mut TestWorld) {
    world.dir_a = Some(TempDir::new().unwrap());
    world.manifest = None;
    world.last_error = None;
}

#[given("two empty temporary workspaces A and B")]
fn two_empty_workspaces(world: &mut TestWorld) {
    world.dir_a = Some(TempDir::new().unwrap());
    world.dir_b = Some(TempDir::new().unwrap());
    world.manifest = None;
    world.last_error = None;
}

#[when(expr = "I generate a corpus with default settings and seed {int}")]
fn generate_default(world: &mut TestWorld, seed: u64) {
    let mut cfg = GenerateConfig::new(world.root_a());
    cfg.seed = seed;
    let manifest = generate_corpus(&cfg).expect("generate_corpus should succeed");
    world.manifest = Some(manifest);
}

#[when(expr = "I generate a corpus with seed {int} and count {int}")]
fn generate_seed_count(world: &mut TestWorld, seed: u64, count: usize) {
    let mut cfg = GenerateConfig::new(world.root_a());
    cfg.seed = seed;
    cfg.count = count;
    let manifest = generate_corpus(&cfg).expect("generate_corpus should succeed");
    world.manifest = Some(manifest);
}

#[when(expr = "I generate a corpus in A with seed {int} and count {int}")]
fn generate_in_a(world: &mut TestWorld, seed: u64, count: usize) {
    let mut cfg = GenerateConfig::new(world.root_a());
    cfg.seed = seed;
    cfg.count = count;
    let manifest = generate_corpus(&cfg).expect("generate_corpus in A should succeed");
    world.manifest = Some(manifest);
}

#[when(expr = "I generate a corpus in B with seed {int} and count {int}")]
fn generate_in_b(world: &mut TestWorld, seed: u64, count: usize) {
    let mut cfg = GenerateConfig::new(world.root_b());
    cfg.seed = seed;
    cfg.count = count;
    generate_corpus(&cfg).expect("generate_corpus in B should succeed");
}

#[when(
    expr = "I generate a corpus with seed {int}, count {int}, tiers {string}, variants {string}, formats {string}, and structured shapes excluded"
)]
fn generate_custom(
    world: &mut TestWorld,
    seed: u64,
    count: usize,
    tiers: String,
    variants: String,
    formats: String,
) {
    let mut cfg = GenerateConfig::new(world.root_a());
    cfg.seed = seed;
    cfg.count = count;
    cfg.tiers = parse_tiers(&tiers);
    cfg.variants = parse_variants(&variants);
    cfg.formats = parse_formats(&formats);
    cfg.structured_shapes = FeatureInclusion::Excluded;
    let manifest = generate_corpus(&cfg).expect("custom generate_corpus should succeed");
    world.manifest = Some(manifest);
}

#[when("I render the manifest using a mock D2 runner")]
fn render_mock(world: &mut TestWorld) {
    let cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    let runner = MockD2Runner { fail_variant: None };
    let manifest = render_manifest(&cfg, &runner).expect("mock render should succeed");
    world.manifest = Some(manifest);
}

#[when(
    expr = "I render the manifest with mock runner filtered to ids {string}, variants {string}, and formats {string}"
)]
fn render_mock_filtered(world: &mut TestWorld, ids: String, variants: String, formats: String) {
    let mut cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    cfg.only_ids = parse_ids(&ids);
    cfg.only_variants = parse_variants(&variants);
    cfg.only_formats = parse_formats(&formats);
    let runner = MockD2Runner { fail_variant: None };
    let manifest = render_manifest(&cfg, &runner).expect("filtered mock render should succeed");
    world.manifest = Some(manifest);
}

#[when(
    expr = "I render the manifest with a mock runner failing on variant {string} under ignore-failures"
)]
fn render_mock_failing(world: &mut TestWorld, variant: String) {
    let mut cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    cfg.error_policy = ErrorPolicy::IgnoreFailures;
    let runner = MockD2Runner {
        fail_variant: Some(variant.parse().unwrap()),
    };
    let manifest = render_manifest(&cfg, &runner).expect("ignore-failures render should return Ok");
    world.manifest = Some(manifest);
}

#[when(
    expr = "I render the manifest with a mock runner failing on variant {string} under default policy"
)]
fn render_mock_default_policy(world: &mut TestWorld, variant: String) {
    let cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    let runner = MockD2Runner {
        fail_variant: Some(variant.parse().unwrap()),
    };
    match render_manifest(&cfg, &runner) {
        Ok(manifest) => {
            world.manifest = Some(manifest);
            world.last_error = None;
        }
        Err(err) => {
            world.last_error = Some(err.to_string());
        }
    }
}

/// Render settings for steps that run the real `d2`: TALA needs about 25 s for the largest
/// diagrams on its own, and several times that beside other renders on a small CI runner.
fn real_render_config(world: &TestWorld) -> RenderConfig {
    let mut cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    cfg.timeout_secs = 300;
    cfg
}

#[when(
    expr = "I run the all-in-one corpus pipeline with real D2 for seed {int}, count {int}, and tiers {string}"
)]
fn run_real_subset(world: &mut TestWorld, seed: u64, count: usize, tiers: String) {
    let mut gen_cfg = GenerateConfig::new(world.root_a());
    gen_cfg.seed = seed;
    gen_cfg.count = count;
    gen_cfg.tiers = parse_tiers(&tiers);
    let render_cfg = real_render_config(world);
    let runner = ProcessD2Runner::new(&render_cfg.d2_bin);
    let manifest = run_corpus(&gen_cfg, &render_cfg, &runner).expect("run_corpus should succeed");
    world.manifest = Some(manifest);
}

#[when(
    expr = "I run the all-in-one corpus pipeline with real D2 for seed {int}, count {int}, tiers {string}, variants {string}, and formats {string}"
)]
fn run_real_custom(
    world: &mut TestWorld,
    seed: u64,
    count: usize,
    tiers: String,
    variants: String,
    formats: String,
) {
    let mut gen_cfg = GenerateConfig::new(world.root_a());
    gen_cfg.seed = seed;
    gen_cfg.count = count;
    gen_cfg.tiers = parse_tiers(&tiers);
    gen_cfg.variants = parse_variants(&variants);
    gen_cfg.formats = parse_formats(&formats);
    let render_cfg = real_render_config(world);
    let runner = ProcessD2Runner::new(&render_cfg.d2_bin);
    let manifest = run_corpus(&gen_cfg, &render_cfg, &runner).expect("run_corpus should succeed");
    world.manifest = Some(manifest);
}

#[when(
    expr = "I run the all-in-one corpus pipeline with real D2 for default settings and seed {int}"
)]
fn run_real_default(world: &mut TestWorld, seed: u64) {
    let mut gen_cfg = GenerateConfig::new(world.root_a());
    gen_cfg.seed = seed;
    let render_cfg = real_render_config(world);
    let runner = ProcessD2Runner::new(&render_cfg.d2_bin);
    let manifest =
        run_corpus(&gen_cfg, &render_cfg, &runner).expect("default run_corpus should succeed");
    world.manifest = Some(manifest);
}

#[then(expr = "the manifest contains {int} diagrams")]
fn assert_diagram_count(world: &mut TestWorld, expected: usize) {
    assert_eq!(world.manifest().diagrams.len(), expected);
}

#[then("the diagrams span tiers from tiny to stress in non-decreasing complexity order")]
fn assert_tier_progression(world: &mut TestWorld) {
    let diagrams = &world.manifest().diagrams;
    let seen_tiers: BTreeSet<Tier> = diagrams.iter().map(|d| d.tier).collect();
    for tier in Tier::all() {
        assert!(seen_tiers.contains(tier), "missing tier {tier}");
    }
    for pair in diagrams.windows(2) {
        assert!(
            pair[0].tier <= pair[1].tier,
            "tier regressed from {} to {}",
            pair[0].tier,
            pair[1].tier
        );
        assert!(
            pair[0].metrics.nodes <= pair[1].metrics.nodes,
            "node count regressed from {} ({}) to {} ({})",
            pair[0].id,
            pair[0].metrics.nodes,
            pair[1].id,
            pair[1].metrics.nodes
        );
    }
}

#[then(expr = "every diagram file exists under {string}")]
fn assert_diagrams_exist(world: &mut TestWorld, subdir: String) {
    let root = world.root_a();
    let expected_prefix = subdir.trim_end_matches('/');
    for d in &world.manifest().diagrams {
        assert!(
            d.d2_path.starts_with(expected_prefix),
            "unexpected d2_path {}",
            d.d2_path
        );
        let full = root.join(&d.d2_path);
        assert!(full.is_file(), "missing d2 file {}", full.display());
    }
}

#[then(expr = "neither {string} nor {string} directory exists yet")]
fn assert_no_output_dirs(world: &mut TestWorld, dir1: String, dir2: String) {
    assert!(!world.root_a().join(dir1).exists());
    assert!(!world.root_a().join(dir2).exists());
}

#[then(expr = "no {string} directory exists yet")]
fn assert_no_single_dir(world: &mut TestWorld, dir: String) {
    assert!(!world.root_a().join(dir).exists());
}

#[then(expr = "every diagram has {int} pending render entries")]
fn assert_pending_renders_per_diagram(world: &mut TestWorld, count: usize) {
    for d in &world.manifest().diagrams {
        assert_eq!(d.renders.len(), count);
        assert!(d.renders.iter().all(|r| r.status == RenderStatus::Pending));
    }
}

#[then("the corpus includes nested containers, edge labels, colors, and structured shapes")]
fn assert_rich_features(world: &mut TestWorld) {
    let diagrams = &world.manifest().diagrams;
    assert!(diagrams.iter().any(|d| d.metrics.max_depth >= 2));
    assert!(diagrams.iter().any(|d| d.metrics.containers >= 1));
    assert!(diagrams.iter().any(|d| d.metrics.labeled_edges >= 1));
    assert!(diagrams.iter().any(|d| d.metrics.sql_tables >= 1));
    assert!(diagrams.iter().any(|d| d.metrics.classes >= 1));
    assert!(diagrams.iter().any(|d| d.metrics.palette != "theme_only"));
}

#[then(expr = "the generated {string} files and {string} in A and B are byte-identical")]
fn assert_identical_a_b(world: &mut TestWorld, _ext: String, manifest_name: String) {
    let files_a = collect_d2_files(world.root_a());
    let files_b = collect_d2_files(world.root_b());
    assert_eq!(files_a, files_b, "d2 files must be identical across runs");
    let man_a = std::fs::read(world.root_a().join(&manifest_name)).unwrap();
    let man_b = std::fs::read(world.root_b().join(&manifest_name)).unwrap();
    assert_eq!(man_a, man_b, "manifest.json must be identical across runs");
}

#[then(expr = "the generated {string} files in A and B differ")]
fn assert_different_a_b(world: &mut TestWorld, _ext: String) {
    let files_a = collect_d2_files(world.root_a());
    let files_b = collect_d2_files(world.root_b());
    assert_ne!(
        files_a, files_b,
        "different seeds must produce different d2 files"
    );
}

#[then(expr = "all diagrams belong to tiers {string}")]
fn assert_tiers_subset(world: &mut TestWorld, csv: String) {
    let allowed: BTreeSet<Tier> = parse_tiers(&csv).into_iter().collect();
    for d in &world.manifest().diagrams {
        assert!(allowed.contains(&d.tier), "unexpected tier {}", d.tier);
    }
}

#[then(
    expr = "every diagram has exactly {int} planned render entries for {string} in format {string}"
)]
fn assert_planned_variants_and_format(
    world: &mut TestWorld,
    count: usize,
    variants_csv: String,
    format_str: String,
) {
    let expected_variants = parse_variants(&variants_csv);
    let expected_format = format_str.parse::<OutputFormat>().unwrap();
    for d in &world.manifest().diagrams {
        assert_eq!(d.renders.len(), count);
        let got_variants: Vec<LayoutVariant> = d.renders.iter().map(|r| r.variant).collect();
        assert_eq!(got_variants, expected_variants);
        for r in &d.renders {
            assert_eq!(r.format, expected_format);
            assert!(r.output_path.starts_with(expected_format.directory()));
        }
    }
}

#[then("no diagram uses structured shapes")]
fn assert_no_structured_shapes(world: &mut TestWorld) {
    for d in &world.manifest().diagrams {
        assert_eq!(d.metrics.sql_tables, 0);
        assert_eq!(d.metrics.classes, 0);
    }
}

#[then(expr = "the manifest records d2_version {string}")]
fn assert_d2_version(world: &mut TestWorld, expected: String) {
    assert_eq!(
        world.manifest().d2_version.as_deref(),
        Some(expected.as_str())
    );
}

#[then(expr = "all {int} render entries have status {string} with format metadata")]
fn assert_all_ok_format_metadata(world: &mut TestWorld, expected: usize, _status: String) {
    let renders: Vec<_> = world
        .manifest()
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .collect();
    assert_eq!(renders.len(), expected);
    for r in renders {
        assert_eq!(r.status, RenderStatus::Ok, "render failed: {:?}", r.error);
        assert!(r.output_bytes.is_some_and(|b| b > 0));
        match r.format {
            OutputFormat::Svg => {
                assert!(r.viewbox.is_some(), "missing viewBox for {}", r.output_path);
            }
            OutputFormat::Png => {
                assert!(
                    r.png_dimensions.is_some(),
                    "missing png_dimensions for {}",
                    r.output_path
                );
            }
            _ => panic!("unsupported OutputFormat"),
        }
    }
}

#[then("every referenced output file exists under its format directory")]
fn assert_outputs_exist_under_format_dir(world: &mut TestWorld) {
    for d in &world.manifest().diagrams {
        for r in &d.renders {
            assert!(
                r.output_path.starts_with(r.format.directory()),
                "unexpected output_path {} for format {}",
                r.output_path,
                r.format
            );
            let p = world.root_a().join(&r.output_path);
            assert!(p.is_file(), "missing output file {}", p.display());
        }
    }
}

#[then(expr = "only {int} render entries have status {string} in format {string}")]
fn assert_exact_ok_count_in_format(
    world: &mut TestWorld,
    expected: usize,
    _status: String,
    format_str: String,
) {
    let fmt = format_str.parse::<OutputFormat>().unwrap();
    let all_ok: Vec<_> = world
        .manifest()
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Ok)
        .collect();
    assert_eq!(all_ok.len(), expected);
    assert!(all_ok.iter().all(|r| r.format == fmt));
}

#[then(expr = "the remaining {int} render entries keep status {string}")]
fn assert_exact_pending_count(world: &mut TestWorld, expected: usize, _status: String) {
    let pending_count = world
        .manifest()
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Pending)
        .count();
    assert_eq!(pending_count, expected);
}

#[then(expr = "all {string} render entries have status {string} with error details")]
fn assert_variant_failed(world: &mut TestWorld, variant: String, _status: String) {
    let target = variant.parse::<LayoutVariant>().unwrap();
    let matching: Vec<_> = world
        .manifest()
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.variant == target)
        .collect();
    assert_ne!(matching.len(), 0);
    for r in matching {
        assert_eq!(r.status, RenderStatus::Failed);
        assert!(r.error.as_ref().is_some_and(|e| !e.is_empty()));
    }
}

#[then(expr = "all other {int} render entries have status {string}")]
fn assert_other_ok_count(world: &mut TestWorld, expected: usize, _status: String) {
    let ok_count = world
        .manifest()
        .diagrams
        .iter()
        .flat_map(|d| &d.renders)
        .filter(|r| r.status == RenderStatus::Ok)
        .count();
    assert_eq!(ok_count, expected);
}

#[then("the render fails with a core failure error")]
fn assert_core_failure_error(world: &mut TestWorld) {
    assert!(
        world
            .last_error
            .as_deref()
            .is_some_and(|msg| msg.contains("render jobs failed")),
        "expected RenderFailures error, got {:?}",
        world.last_error
    );
}

#[then(expr = "every generated {string} file passes {string}")]
fn assert_d2_validate_passes(world: &mut TestWorld, _ext: String, _cmd: String) {
    let root = world.root_a();
    assert_ne!(world.manifest().diagrams.len(), 0);
    for d in &world.manifest().diagrams {
        let path = root.join(&d.d2_path);
        let out = Command::new("d2")
            .args(["validate", "--max-warnings", "0"])
            .arg(&path)
            .output()
            .expect("d2 validate must execute");
        assert!(
            out.status.success(),
            "d2 validate failed for {}: {}\n{}",
            path.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[then(
    expr = "all core layout variants succeed across all {int} diagrams in both svg and png formats"
)]
fn assert_core_variants_both_formats_ok(world: &mut TestWorld, diagram_count: usize) {
    let reloaded = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    assert_eq!(reloaded.diagrams.len(), diagram_count);
    for d in &reloaded.diagrams {
        let core: Vec<_> = d
            .renders
            .iter()
            .filter(|r| !r.variant.is_tree_only())
            .collect();
        assert_eq!(
            core.len(),
            10,
            "expected 10 core renders (5x2) for {}",
            d.id
        );
        for r in core {
            assert_eq!(
                r.status,
                RenderStatus::Ok,
                "core variant {} ({}) failed on {} ({}, {}): {:?}",
                r.variant,
                r.format,
                d.id,
                d.tier,
                d.archetype,
                r.error
            );
            assert!(r.output_bytes.is_some_and(|b| b > 0));
        }
    }
}

#[then(expr = "all {int} render entries have status {string} with PNG dimensions within {int}")]
fn assert_all_png_renders_ok(
    world: &mut TestWorld,
    expected: usize,
    _status: String,
    max_dim: u32,
) {
    let reloaded = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    let renders: Vec<_> = reloaded.diagrams.iter().flat_map(|d| &d.renders).collect();
    assert_eq!(renders.len(), expected);
    for r in renders {
        assert_eq!(r.format, OutputFormat::Png);
        assert_eq!(
            r.status,
            RenderStatus::Ok,
            "failed {}: {:?}",
            r.output_path,
            r.error
        );
        let dims = r
            .png_dimensions
            .expect("PNG render must record png_dimensions");
        assert!(dims[0] > 0 && dims[0] <= max_dim, "invalid width {dims:?}");
        assert!(dims[1] > 0 && dims[1] <= max_dim, "invalid height {dims:?}");
    }
}

#[then(
    expr = "every completed SVG exists under {string} and contains an {string} root element with viewBox"
)]
fn assert_completed_svgs_valid(world: &mut TestWorld, subdir: String, needle: String) {
    let prefix = subdir.trim_end_matches('/');
    let root = world.root_a();
    for d in &world.manifest().diagrams {
        for r in d
            .renders
            .iter()
            .filter(|r| r.format == OutputFormat::Svg && r.status == RenderStatus::Ok)
        {
            assert!(r.output_path.starts_with(prefix));
            assert!(r.output_bytes.is_some_and(|b| b > 0));
            assert!(r.viewbox.is_some(), "missing viewBox for {}", r.output_path);
            let content = std::fs::read_to_string(root.join(&r.output_path)).unwrap();
            assert!(
                content.contains(&needle),
                "SVG {} missing {}",
                r.output_path,
                needle
            );
        }
    }
}

#[then(
    expr = "every completed PNG exists under {string} with valid PNG signature and dimensions within {int}"
)]
fn assert_completed_pngs_valid(world: &mut TestWorld, subdir: String, max_dim: u32) {
    let prefix = subdir.trim_end_matches('/');
    let root = world.root_a();
    for d in &world.manifest().diagrams {
        for r in d
            .renders
            .iter()
            .filter(|r| r.format == OutputFormat::Png && r.status == RenderStatus::Ok)
        {
            assert!(r.output_path.starts_with(prefix));
            assert!(r.output_bytes.is_some_and(|b| b > 0));
            let dims = r
                .png_dimensions
                .unwrap_or_else(|| panic!("missing png_dimensions for {}", r.output_path));
            assert!(
                dims[0] > 0 && dims[0] <= max_dim && dims[1] > 0 && dims[1] <= max_dim,
                "PNG {} dimensions {:?} out of range 1..={max_dim}",
                r.output_path,
                dims
            );
            let bytes = std::fs::read(root.join(&r.output_path)).unwrap();
            assert!(
                bytes.starts_with(PNG_MAGIC),
                "PNG {} missing magic signature",
                r.output_path
            );
        }
    }
}

#[then("any failed renders are restricted to tree-only ELK variants with diagnostics")]
fn assert_failures_tree_only(world: &mut TestWorld) {
    let reloaded = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    for d in &reloaded.diagrams {
        for r in d
            .renders
            .iter()
            .filter(|r| r.status == RenderStatus::Failed)
        {
            assert!(
                r.variant.is_tree_only(),
                "non-tree-only variant {} ({}) failed on {}",
                r.variant,
                r.format,
                d.id
            );
            assert!(
                r.error.as_ref().is_some_and(|e| !e.is_empty()),
                "failed render {} missing error diagnostic",
                r.output_path
            );
        }
    }
}

#[then(expr = "tree-only ELK variants each succeed on at least {int} diagram")]
fn assert_tree_variants_succeed_some(world: &mut TestWorld, min_ok: usize) {
    let reloaded = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    for variant in [LayoutVariant::ElkMrtree, LayoutVariant::ElkRadial] {
        let ok_count = reloaded
            .diagrams
            .iter()
            .flat_map(|d| &d.renders)
            .filter(|r| r.variant == variant && r.status == RenderStatus::Ok)
            .count();
        assert!(
            ok_count >= min_ok,
            "expected at least {min_ok} ok renders for {variant}, got {ok_count}"
        );
    }
}

fn parse_dialect(raw: &str) -> SvgDialect {
    match raw.trim().to_ascii_lowercase().as_str() {
        "d2" => SvgDialect::D2,
        "graphviz" => SvgDialect::Graphviz,
        "mermaid" => SvgDialect::Mermaid,
        "generic" => SvgDialect::Generic,
        other => panic!("unexpected dialect `{other}`"),
    }
}

fn assert_unit_interval(name: &str, val: f64) {
    assert!(
        val.is_finite() && (0.0..=1.0).contains(&val),
        "expected {name} in [0.0, 1.0], got {val}"
    );
}

fn assert_report_has_valid_geg(report: &LayoutQualityReport) {
    assert_unit_interval("kruskal_stress", report.kruskal_stress);
    assert_unit_interval("edge_length_deviation", report.edge_length_deviation);
    assert_unit_interval("node_resolution", report.node_resolution);
    assert_unit_interval("node_uniformity", report.node_uniformity);
    assert_unit_interval(
        "neighborhood_preservation",
        report.neighborhood_preservation,
    );
    assert_unit_interval("edge_crossings_score", report.edge_crossings_score);
}

#[when(
    expr = "I run the corpus pipeline on {int} small diagram for {string} in {string} with automatic SVG analysis"
)]
fn run_corpus_with_auto_analysis(
    world: &mut TestWorld,
    count: usize,
    variants: String,
    formats: String,
) {
    let mut gen_cfg = GenerateConfig::new(world.root_a());
    gen_cfg.count = count;
    gen_cfg.tiers = vec![Tier::Small];
    gen_cfg.variants = parse_variants(&variants);
    gen_cfg.formats = parse_formats(&formats);
    let render_cfg = real_render_config(world);
    let runner = ProcessD2Runner::new("d2");
    let manifest = run_corpus(&gen_cfg, &render_cfg, &runner).expect("run_corpus should succeed");
    world.manifest = Some(manifest);
}

#[then(
    "manifest.json has layout_metrics populated on the \"ok\" SVG render and omitted on the PNG render"
)]
fn assert_manifest_auto_layout_metrics(world: &mut TestWorld) {
    let manifest = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    let renders = &manifest.diagrams[0].renders;
    let svg = renders
        .iter()
        .find(|r| r.format == OutputFormat::Svg)
        .expect("SVG render must exist");
    let png = renders
        .iter()
        .find(|r| r.format == OutputFormat::Png)
        .expect("PNG render must exist");

    assert_eq!(svg.status, RenderStatus::Ok);
    let lm = svg
        .layout_metrics
        .as_ref()
        .expect("Ok SVG render should persist layout_metrics");
    assert_eq!(lm.source, None);
    assert_eq!(lm.dialect, SvgDialect::D2);
    assert!(lm.detected_nodes >= 1);
    assert!(lm.detected_edges >= 1);
    assert_report_has_valid_geg(lm);

    assert_eq!(png.status, RenderStatus::Ok);
    assert!(png.layout_metrics.is_none());
}

#[when("I render 1 diagram with a failing tree-only variant and automatic SVG analysis disabled")]
fn render_with_no_analyze(world: &mut TestWorld) {
    let mut gen_cfg = GenerateConfig::new(world.root_a());
    gen_cfg.count = 1;
    gen_cfg.tiers = vec![Tier::Small];
    gen_cfg.variants = vec![LayoutVariant::Dagre, LayoutVariant::ElkRadial];
    gen_cfg.formats = vec![OutputFormat::Svg, OutputFormat::Png];
    let _ = generate_corpus(&gen_cfg).expect("generate_corpus should succeed");

    let mut render_cfg = RenderConfig::new(world.root_a().join("manifest.json"));
    render_cfg.analyze_svgs = false;
    let runner = MockD2Runner {
        fail_variant: Some(LayoutVariant::ElkRadial),
    };
    let manifest = render_manifest(&render_cfg, &runner).expect("mock render should succeed");
    world.manifest = Some(manifest);
}

#[then("manifest.json has no layout_metrics on any render entry")]
fn assert_manifest_no_layout_metrics(world: &mut TestWorld) {
    let manifest = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    assert!(
        manifest
            .diagrams
            .iter()
            .flat_map(|d| &d.renders)
            .all(|r| r.layout_metrics.is_none())
    );
}

#[when("I backfill layout_metrics via analyze_manifest on manifest.json")]
fn backfill_manifest_layout_metrics(world: &mut TestWorld) {
    let manifest = analyze_manifest(
        world.root_a().join("manifest.json"),
        &AnalyzeConfig::default(),
    )
    .expect("analyze_manifest should succeed");
    world.manifest = Some(manifest);
}

#[then(
    "manifest.json has layout_metrics on every \"ok\" SVG render and none on PNG or failed renders"
)]
fn assert_manifest_backfilled_layout_metrics(world: &mut TestWorld) {
    let manifest = Manifest::load(world.root_a().join("manifest.json")).unwrap();
    let renders = &manifest.diagrams[0].renders;
    let ok_svgs: Vec<_> = renders
        .iter()
        .filter(|r| r.format == OutputFormat::Svg && r.status == RenderStatus::Ok)
        .collect();
    assert_eq!(ok_svgs.len(), 1);
    let lm = ok_svgs[0]
        .layout_metrics
        .as_ref()
        .expect("backfilled Ok SVG must have layout_metrics");
    assert_eq!(lm.source, None);
    assert_report_has_valid_geg(lm);

    for r in renders
        .iter()
        .filter(|r| r.format != OutputFormat::Svg || r.status != RenderStatus::Ok)
    {
        assert!(
            r.layout_metrics.is_none(),
            "unexpected layout_metrics on {r:?}"
        );
    }
}

fn tala_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tala-layouts")
}

fn load_all_preset_entries(root: &Path) -> Vec<PresetFixtureEntry> {
    let rw_path = root.join("render-manifest.json");
    let rw_json = std::fs::read_to_string(&rw_path).unwrap();
    let rw_manifest: UpstreamManifest = serde_json::from_str(&rw_json).unwrap();

    let pos_path = root.join("positioning/render-manifest.json");
    let pos_json = std::fs::read_to_string(&pos_path).unwrap();
    let pos_manifest: UpstreamManifest = serde_json::from_str(&pos_json).unwrap();

    let mut entries = Vec::with_capacity(
        rw_manifest
            .renders
            .len()
            .saturating_add(pos_manifest.renders.len()),
    );
    for item in rw_manifest.renders {
        entries.push(PresetFixtureEntry {
            is_positioning: false,
            fixture: item.fixture,
            engine: item.engine,
            svg_rel_path: item.path,
            bytes: item.bytes,
            view_box: item.view_box,
            assets: item.assets.into_keys().collect(),
        });
    }
    for item in pos_manifest.renders {
        entries.push(PresetFixtureEntry {
            is_positioning: true,
            fixture: item.fixture,
            engine: item.engine,
            svg_rel_path: format!("positioning/{}", item.path),
            bytes: item.bytes,
            view_box: item.view_box,
            assets: item.assets.into_keys().collect(),
        });
    }
    entries
}

fn preset_fixture_dir(root: &Path, is_positioning: bool, fixture: &str) -> PathBuf {
    if is_positioning {
        root.join("positioning").join(fixture)
    } else {
        root.join(fixture)
    }
}

fn parse_manifest_viewbox(raw: &str) -> [f64; 4] {
    let nums: Vec<f64> = raw
        .split_whitespace()
        .map(|tok| tok.parse::<f64>().unwrap())
        .collect();
    assert_eq!(nums.len(), 4, "invalid manifest view_box `{raw}`");
    [nums[0], nums[1], nums[2], nums[3]]
}

fn compile_preset_fixture(
    fixture_dir: &Path,
    out_svg: &Path,
    engine: &str,
    theme: &str,
    pad: &str,
) {
    let mut args = vec![
        format!("--layout={engine}"),
        format!("--theme={theme}"),
        format!("--pad={pad}"),
        "--scale=1".to_owned(),
        "--timeout=300".to_owned(),
    ];
    if engine == "tala" {
        args.push("--tala-seeds=1,2,3".to_owned());
    }
    let out = Command::new("d2")
        .args(&args)
        .arg("source.d2")
        .arg(out_svg)
        .current_dir(fixture_dir)
        .output()
        .expect("d2 render command should execute");
    assert!(
        out.status.success(),
        "d2 failed on {} ({engine}): {}\n{}",
        fixture_dir.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[given("the vendored tala-layouts fixture corpus")]
fn given_vendored_tala_corpus(world: &mut TestWorld) {
    let root = tala_fixtures_dir();
    assert!(
        root.join("render-manifest.json").is_file(),
        "missing real-world render-manifest.json at {}",
        root.display()
    );
    assert!(
        root.join("positioning/render-manifest.json").is_file(),
        "missing positioning/render-manifest.json at {}",
        root.display()
    );
    world.preset_root = Some(root);
    world.preset_entries.clear();
    world.preset_reports.clear();
    world.compiled_preset_svgs.clear();
}

#[when("I load the real-world and positioning preset manifests")]
fn when_load_preset_manifests(world: &mut TestWorld) {
    let root = world
        .preset_root
        .as_ref()
        .expect("preset_root must be initialized");
    world.preset_entries = load_all_preset_entries(root);
}

#[then(
    expr = "the manifests contain {int} unique real-world fixtures with {int} renders and {int} positioning fixtures with {int} renders"
)]
fn assert_preset_manifest_counts(
    world: &mut TestWorld,
    rw_fixtures_expected: usize,
    rw_renders_expected: usize,
    pos_fixtures_expected: usize,
    pos_renders_expected: usize,
) {
    let rw_entries: Vec<_> = world
        .preset_entries
        .iter()
        .filter(|e| !e.is_positioning)
        .collect();
    let pos_entries: Vec<_> = world
        .preset_entries
        .iter()
        .filter(|e| e.is_positioning)
        .collect();

    assert_eq!(rw_entries.len(), rw_renders_expected);
    assert_eq!(pos_entries.len(), pos_renders_expected);

    let mut rw_engines: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for entry in &rw_entries {
        rw_engines
            .entry(entry.fixture.as_str())
            .or_default()
            .insert(entry.engine.as_str());
    }
    assert_eq!(rw_engines.len(), rw_fixtures_expected);
    let expected_engines: BTreeSet<&str> = ["dagre", "elk", "tala"].into_iter().collect();
    for (fixture, engines) in rw_engines {
        assert_eq!(
            engines, expected_engines,
            "fixture {fixture} missing engines"
        );
    }

    let mut pos_fixtures = BTreeSet::new();
    for entry in &pos_entries {
        assert_eq!(entry.engine, "tala");
        pos_fixtures.insert(entry.fixture.as_str());
    }
    assert_eq!(pos_fixtures.len(), pos_fixtures_expected);
}

#[then("every preset source, icon asset, and SVG matches its manifest byte count and viewBox")]
fn assert_preset_files_match_manifest(world: &mut TestWorld) {
    let root = world
        .preset_root
        .as_ref()
        .expect("preset_root must be initialized");
    for entry in &world.preset_entries {
        let fixture_dir = preset_fixture_dir(root, entry.is_positioning, &entry.fixture);
        let source_path = fixture_dir.join("source.d2");
        assert!(
            source_path.is_file(),
            "missing source {}",
            source_path.display()
        );

        for asset in &entry.assets {
            let asset_path = fixture_dir.join(asset);
            assert!(
                asset_path.is_file(),
                "missing icon asset {}",
                asset_path.display()
            );
        }

        let svg_path = root.join(&entry.svg_rel_path);
        assert!(svg_path.is_file(), "missing SVG {}", svg_path.display());
        let meta = std::fs::metadata(&svg_path).unwrap();
        assert_eq!(
            meta.len(),
            entry.bytes,
            "byte count mismatch for {}",
            svg_path.display()
        );

        let svg_text = std::fs::read_to_string(&svg_path).unwrap();
        let actual_vb = parse_svg_viewbox(&svg_text)
            .unwrap_or_else(|| panic!("missing viewBox in {}", svg_path.display()));
        let expected_vb = parse_manifest_viewbox(&entry.view_box);
        for (idx, (got, exp)) in actual_vb.iter().zip(expected_vb).enumerate() {
            assert!(
                (got - exp).abs() < 1e-6,
                "viewBox[{idx}] mismatch in {}: got {got}, expected {exp}",
                svg_path.display()
            );
        }
    }
}

#[then(expr = "every vendored preset {string} source passes {string}")]
fn assert_vendored_d2_validate_passes(world: &mut TestWorld, _ext: String, _cmd: String) {
    let root = world
        .preset_root
        .as_ref()
        .expect("preset_root must be initialized");
    let mut seen = BTreeSet::new();
    for entry in &world.preset_entries {
        let key = (entry.is_positioning, entry.fixture.clone());
        if !seen.insert(key) {
            continue;
        }
        let fixture_dir = preset_fixture_dir(root, entry.is_positioning, &entry.fixture);
        let out = Command::new("d2")
            .args(["validate", "source.d2"])
            .current_dir(&fixture_dir)
            .output()
            .expect("d2 validate must execute");
        assert!(
            out.status.success(),
            "d2 validate failed for {}: {}\n{}",
            fixture_dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(seen.len(), 18, "expected 18 unique vendored preset sources");
}

#[when("I analyze all 32 vendored preset SVGs in auto mode")]
fn when_analyze_all_preset_svgs(world: &mut TestWorld) {
    let root = world
        .preset_root
        .as_ref()
        .expect("preset_root must be initialized");
    world.preset_reports.clear();
    for entry in &world.preset_entries {
        let svg_path = root.join(&entry.svg_rel_path);
        let report = analyze_svg_file(&svg_path, &AnalyzeConfig::default())
            .unwrap_or_else(|e| panic!("analyze_svg_file failed on {}: {e}", svg_path.display()));
        world
            .preset_reports
            .push((format!("{}:{}", entry.fixture, entry.engine), report));
    }
}

#[then(
    expr = "every preset SVG report has dialect {string}, positive nodes and edges, bounded score, and valid GEG metrics"
)]
fn assert_all_preset_reports_valid(world: &mut TestWorld, dialect: String) {
    let expected_dialect = parse_dialect(&dialect);
    assert_eq!(world.preset_reports.len(), 32);
    for (label, report) in &world.preset_reports {
        assert_eq!(report.dialect, expected_dialect, "dialect for {label}");
        assert!(
            report.detected_nodes >= 1,
            "expected detected_nodes >= 1 for {label}, got {}",
            report.detected_nodes
        );
        assert!(
            report.detected_edges >= 1,
            "expected detected_edges >= 1 for {label}, got {}",
            report.detected_edges
        );
        assert!(
            report.overall_score.is_finite() && (0.0..=100.0).contains(&report.overall_score),
            "invalid overall_score for {label}: {}",
            report.overall_score
        );
        assert_report_has_valid_geg(report);
    }
}

#[then(
    expr = "classed preset fixtures {string}, {string}, and {string} detect at least {int} nodes and {int} edges"
)]
fn assert_classed_presets_detected(
    world: &mut TestWorld,
    fix_a: String,
    fix_b: String,
    fix_c: String,
    min_nodes: usize,
    min_edges: usize,
) {
    let mut matched_a = 0_usize;
    let mut matched_b = 0_usize;
    let mut matched_c = 0_usize;

    for (label, report) in &world.preset_reports {
        let fixture_name = label.split(':').next().unwrap_or(label);
        if fixture_name == fix_a {
            matched_a = matched_a.saturating_add(1);
        } else if fixture_name == fix_b {
            matched_b = matched_b.saturating_add(1);
        } else if fixture_name == fix_c {
            matched_c = matched_c.saturating_add(1);
        } else {
            continue;
        }
        assert!(
            report.detected_nodes >= min_nodes && report.detected_edges >= min_edges,
            "classed preset {label} expected >= ({min_nodes} nodes, {min_edges} edges), got ({} nodes, {} edges)",
            report.detected_nodes,
            report.detected_edges
        );
    }

    assert_eq!(matched_a, 3, "expected 3 engine reports for {fix_a}");
    assert_eq!(matched_b, 1, "expected 1 report for {fix_b}");
    assert_eq!(matched_c, 1, "expected 1 report for {fix_c}");
}

#[when("I compile representative vendored preset fixtures with local D2")]
fn when_compile_representative_presets(world: &mut TestWorld) {
    let root = world
        .preset_root
        .clone()
        .expect("preset_root must be initialized");
    let out_dir = world.root_a().to_path_buf();
    world.compiled_preset_svgs.clear();

    let fulcro_dir = preset_fixture_dir(&root, false, "fulcro_rad");
    for engine in ["dagre", "elk", "tala"] {
        let out_svg = out_dir.join(format!("fulcro_rad_{engine}.svg"));
        compile_preset_fixture(&fulcro_dir, &out_svg, engine, "0", "50");
        world.compiled_preset_svgs.push(out_svg);
    }

    let printing_dir = preset_fixture_dir(&root, true, "printing-room");
    let printing_svg = out_dir.join("printing_room_tala.svg");
    compile_preset_fixture(&printing_dir, &printing_svg, "tala", "0", "40");
    world.compiled_preset_svgs.push(printing_svg);
}

#[when("I compile all 32 vendored preset manifest entries with local D2")]
fn when_compile_all_presets(world: &mut TestWorld) {
    let root = world
        .preset_root
        .clone()
        .expect("preset_root must be initialized");
    let out_dir = world.root_a().to_path_buf();
    let entries = load_all_preset_entries(&root);
    assert_eq!(entries.len(), 32);
    world.compiled_preset_svgs.clear();

    for entry in &entries {
        let fixture_dir = preset_fixture_dir(&root, entry.is_positioning, &entry.fixture);
        let theme = if entry.fixture == "mocha_soc" {
            "7"
        } else {
            "0"
        };
        let pad = if entry.is_positioning { "40" } else { "50" };
        let kind = if entry.is_positioning { "pos" } else { "rw" };
        let out_svg = out_dir.join(format!("{kind}_{}_{}.svg", entry.fixture, entry.engine));
        compile_preset_fixture(&fixture_dir, &out_svg, &entry.engine, theme, pad);
        world.compiled_preset_svgs.push(out_svg);
    }
}

#[then(
    expr = "all compiled preset SVGs have valid viewBoxes and analyze cleanly as {string} with positive nodes, edges, and valid GEG metrics"
)]
fn assert_compiled_preset_svgs(world: &mut TestWorld, dialect: String) {
    let expected_dialect = parse_dialect(&dialect);
    assert_ne!(world.compiled_preset_svgs.len(), 0);
    for svg_path in &world.compiled_preset_svgs {
        let svg_text = std::fs::read_to_string(svg_path).unwrap();
        assert!(
            parse_svg_viewbox(&svg_text).is_some(),
            "missing viewBox in compiled {}",
            svg_path.display()
        );
        let report = analyze_svg_file(svg_path, &AnalyzeConfig::default())
            .unwrap_or_else(|e| panic!("analyze failed on {}: {e}", svg_path.display()));
        assert_eq!(
            report.dialect,
            expected_dialect,
            "dialect for {}",
            svg_path.display()
        );
        assert!(
            report.detected_nodes >= 1,
            "expected nodes >= 1 in {}, got {}",
            svg_path.display(),
            report.detected_nodes
        );
        assert!(
            report.detected_edges >= 1,
            "expected edges >= 1 in {}, got {}",
            svg_path.display(),
            report.detected_edges
        );
        assert!(
            report.overall_score.is_finite() && (0.0..=100.0).contains(&report.overall_score),
            "invalid overall_score in {}: {}",
            svg_path.display(),
            report.overall_score
        );
        assert_report_has_valid_geg(&report);
    }
}
