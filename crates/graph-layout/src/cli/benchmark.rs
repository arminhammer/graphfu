//! Multi-engine benchmark runner comparing D2 baselines against `graph-layout-engine`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use graph_layout_engine::{
    FlowDirection as EngineFlowDirection, LayoutConfig, LayoutEngine, PortfolioEngine,
    SourceFormat, SvgRenderOptions, parse_graph, render_svg,
};
use graph_layout_eval::analyzer::{
    AnalysisMode, AnalyzeConfig, FlowDirection as AnalyzerFlowDirection, LayoutQualityReport,
    analyze_svg_file, analyze_svg_str,
};
use graph_layout_eval::corpus::{Manifest, OutputFormat, RenderStatus};
use serde::{Deserialize, Serialize};

use super::compare_html;

#[derive(Debug, Deserialize)]
struct PresetRenderManifest {
    renders: Vec<PresetRenderEntry>,
}

#[derive(Debug, Deserialize)]
struct PresetRenderEntry {
    fixture: String,
    engine: String,
    path: String,
}

#[derive(Debug, Clone, Default)]
struct Accumulator {
    count: usize,
    score_sum: f64,
    cross_sum: f64,
    colin_sum: f64,
    edg_nd_sum: f64,
    nd_ov_sum: f64,
    lbl_ov_sum: f64,
    flow_sum: f64,
    bend_sum: f64,
    elen_sum: f64,
    grid_sum: f64,
    ar_sum: f64,
    wspc_sum: f64,
    ksm_sum: f64,
    ms_sum: f64,
}

impl Accumulator {
    fn push(&mut self, report: &LayoutQualityReport, duration_ms: f64) {
        self.count += 1;
        self.score_sum += report.overall_score;
        #[expect(clippy::cast_precision_loss, reason = "defect counts fit in f64")]
        {
            self.cross_sum += report.edge_crossings as f64;
            self.colin_sum += report.collinear_edge_overlaps as f64;
            self.edg_nd_sum += report.edge_node_overlaps as f64;
            self.nd_ov_sum += report.node_overlaps as f64;
            self.lbl_ov_sum += (report.label_overlaps
                + report.label_edge_overlaps
                + report.label_node_overlaps) as f64;
        }
        self.flow_sum += report.directed_flow_consistency;
        self.bend_sum += report.bend_score;
        self.elen_sum += report.edge_length_score;
        self.grid_sum += report.grid_alignment_score;
        self.ar_sum += report.aspect_ratio_score;
        self.wspc_sum += report.whitespace_efficiency;
        self.ksm_sum += report.kruskal_stress;
        self.ms_sum += duration_ms;
    }

    fn finalize(self, engine: String) -> EngineSummaryRow {
        #[expect(clippy::cast_precision_loss, reason = "sample counts fit in f64")]
        let denom = self.count.max(1) as f64;
        EngineSummaryRow {
            engine,
            diagrams: self.count,
            mean_score: self.score_sum / denom,
            mean_crossings: self.cross_sum / denom,
            mean_collinear: self.colin_sum / denom,
            mean_edge_node_overlaps: self.edg_nd_sum / denom,
            mean_node_overlaps: self.nd_ov_sum / denom,
            mean_label_overlaps: self.lbl_ov_sum / denom,
            mean_flow_consistency: self.flow_sum / denom,
            mean_bend_score: self.bend_sum / denom,
            mean_edge_length_score: self.elen_sum / denom,
            mean_grid_alignment: self.grid_sum / denom,
            mean_aspect_ratio_score: self.ar_sum / denom,
            mean_whitespace_efficiency: self.wspc_sum / denom,
            mean_kruskal_stress: self.ksm_sum / denom,
            mean_duration_ms: self.ms_sum / denom,
        }
    }
}

/// Aggregated mean aesthetic & defect metrics per layout engine across one dataset.
#[derive(Debug, Clone, Serialize)]
pub struct EngineSummaryRow {
    pub engine: String,
    pub diagrams: usize,
    pub mean_score: f64,
    pub mean_crossings: f64,
    pub mean_collinear: f64,
    pub mean_edge_node_overlaps: f64,
    pub mean_node_overlaps: f64,
    pub mean_label_overlaps: f64,
    pub mean_flow_consistency: f64,
    pub mean_bend_score: f64,
    pub mean_edge_length_score: f64,
    pub mean_grid_alignment: f64,
    pub mean_aspect_ratio_score: f64,
    pub mean_whitespace_efficiency: f64,
    pub mean_kruskal_stress: f64,
    pub mean_duration_ms: f64,
}

/// Complete summary table for a benchmark dataset.
#[derive(Debug, Clone, Serialize)]
pub struct DatasetSummary {
    pub dataset: String,
    pub rows: Vec<EngineSummaryRow>,
}

/// Combined JSON benchmark output across corpus and TALA presets.
#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkReport {
    pub datasets: Vec<DatasetSummary>,
}

/// One rendered SVG card in the side-by-side HTML comparison gallery.
#[derive(Debug, Clone)]
pub struct EngineCard {
    pub engine: String,
    pub svg_path: PathBuf,
    pub report: LayoutQualityReport,
}

/// Side-by-side baseline vs engine comparison entry for a single diagram.
#[derive(Debug, Clone)]
pub struct DiagramComparison {
    pub suite: String,
    pub id: String,
    pub direction: String,
    pub engine_strategy: String,
    pub engine_ms: f64,
    pub engine_card: EngineCard,
    pub baselines: Vec<EngineCard>,
}

const fn map_engine_direction(dir: EngineFlowDirection) -> AnalyzerFlowDirection {
    match dir {
        EngineFlowDirection::Down => AnalyzerFlowDirection::Down,
        EngineFlowDirection::Right => AnalyzerFlowDirection::Right,
        EngineFlowDirection::Up => AnalyzerFlowDirection::Up,
        EngineFlowDirection::Left => AnalyzerFlowDirection::Left,
    }
}

/// Run the full multi-engine benchmark over corpus `manifest_path` and `presets_dir`,
/// optionally persisting engine SVGs and a side-by-side `compare.html` gallery to `save_svgs`.
pub fn run_benchmark_suite(
    manifest_path: &Path,
    presets_dir: &Path,
    save_svgs: Option<&Path>,
) -> Result<BenchmarkReport> {
    let mut datasets = Vec::new();
    let mut comparisons = Vec::new();

    if manifest_path.is_file() {
        let (summary, mut comps) = benchmark_corpus(manifest_path, save_svgs)?;
        datasets.push(summary);
        comparisons.append(&mut comps);
    }
    let real_world_manifest = presets_dir.join("render-manifest.json");
    if real_world_manifest.is_file() {
        let (summary, mut comps) = benchmark_preset_suite(
            "tala-real-world (7 diagrams)",
            "tala-real-world",
            presets_dir,
            &real_world_manifest,
            save_svgs,
        )?;
        datasets.push(summary);
        comparisons.append(&mut comps);
    }
    let pos_dir = presets_dir.join("positioning");
    let pos_manifest = pos_dir.join("render-manifest.json");
    if pos_manifest.is_file() {
        let (summary, mut comps) = benchmark_preset_suite(
            "tala-positioning (11 diagrams)",
            "tala-positioning",
            &pos_dir,
            &pos_manifest,
            save_svgs,
        )?;
        datasets.push(summary);
        comparisons.append(&mut comps);
    }
    if datasets.is_empty() {
        anyhow::bail!(
            "no benchmark inputs found at {} or {}",
            manifest_path.display(),
            presets_dir.display()
        );
    }

    let report = BenchmarkReport { datasets };
    if let Some(out_dir) = save_svgs {
        compare_html::write_compare_artifacts(out_dir, &report, &comparisons)?;
    }
    Ok(report)
}

fn write_engine_svg(
    save_dir: Option<&Path>,
    suite_slug: &str,
    id: &str,
    svg: &str,
) -> Result<PathBuf> {
    let fallback = PathBuf::from(format!("{suite_slug}/{id}_graph_layout_engine.svg"));
    let Some(root) = save_dir else {
        return Ok(fallback);
    };
    let dir = root.join(suite_slug);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{id}_graph_layout_engine.svg"));
    std::fs::write(&path, svg).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

fn benchmark_corpus(
    manifest_path: &Path,
    save_svgs: Option<&Path>,
) -> Result<(DatasetSummary, Vec<DiagramComparison>)> {
    let manifest = Manifest::load(manifest_path)
        .with_context(|| format!("failed to load corpus manifest {}", manifest_path.display()))?;
    let base_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut buckets: BTreeMap<String, Accumulator> = BTreeMap::new();
    let mut comparisons = Vec::with_capacity(manifest.diagrams.len());
    let engine = PortfolioEngine;
    let layout_cfg = LayoutConfig::default();
    let svg_opts = SvgRenderOptions::default();

    for diagram in &manifest.diagrams {
        let dir: AnalyzerFlowDirection = diagram.direction.into();
        let analyze_cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: Some(dir),
            target_aspect_ratio: None,
            ..AnalyzeConfig::default()
        };

        let mut baselines = Vec::new();
        for render in &diagram.renders {
            if render.format != OutputFormat::Svg || render.status != RenderStatus::Ok {
                continue;
            }
            let svg_path = base_dir.join(&render.output_path);
            let report = if let Some(metrics) = &render.layout_metrics {
                metrics.clone()
            } else {
                analyze_svg_file(&svg_path, &analyze_cfg)
                    .with_context(|| format!("analyzing {}", svg_path.display()))?
            };
            #[expect(clippy::cast_precision_loss, reason = "render duration fits in f64")]
            let ms = render.duration_ms.unwrap_or(0) as f64;
            let eng_name = render.variant.file_suffix().to_owned();
            buckets
                .entry(eng_name.clone())
                .or_default()
                .push(&report, ms);
            baselines.push(EngineCard {
                engine: eng_name,
                svg_path,
                report,
            });
        }

        let d2_path = base_dir.join(&diagram.d2_path);
        let d2_src = std::fs::read_to_string(&d2_path)
            .with_context(|| format!("reading {}", d2_path.display()))?;
        let started = Instant::now();
        let doc = parse_graph(SourceFormat::D2, &d2_src)
            .with_context(|| format!("parsing {}", d2_path.display()))?;
        let layout = engine
            .layout(&doc, &layout_cfg)
            .with_context(|| format!("laying out {}", d2_path.display()))?;
        let svg = render_svg(&layout, &svg_opts);
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

        let report = analyze_svg_str(&svg, &analyze_cfg)
            .with_context(|| format!("analyzing engine SVG for {}", diagram.id))?;
        let engine_svg_path = write_engine_svg(save_svgs, "corpus", &diagram.id, &svg)?;
        buckets
            .entry("graph_layout_engine".to_owned())
            .or_default()
            .push(&report, elapsed_ms);

        comparisons.push(DiagramComparison {
            suite: format!("corpus ({} diagrams)", manifest.diagrams.len()),
            id: format!("{} ({} / {})", diagram.id, diagram.tier, diagram.archetype),
            direction: diagram.direction.to_string(),
            engine_strategy: format!("{:?}", layout.winning_strategy),
            engine_ms: elapsed_ms,
            engine_card: EngineCard {
                engine: "graph_layout_engine".to_owned(),
                svg_path: engine_svg_path,
                report,
            },
            baselines,
        });
    }

    Ok((
        finalize_dataset(
            format!("corpus ({} diagrams)", manifest.diagrams.len()),
            buckets,
        ),
        comparisons,
    ))
}

fn benchmark_preset_suite(
    name: &str,
    suite_slug: &str,
    suite_dir: &Path,
    manifest_path: &Path,
    save_svgs: Option<&Path>,
) -> Result<(DatasetSummary, Vec<DiagramComparison>)> {
    let raw = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let parsed: PresetRenderManifest = serde_json::from_str(&raw)
        .with_context(|| format!("parsing {}", manifest_path.display()))?;

    let mut fixture_order = Vec::new();
    let mut seen_fixtures = BTreeSet::new();
    for entry in &parsed.renders {
        if seen_fixtures.insert(entry.fixture.clone()) {
            fixture_order.push(entry.fixture.clone());
        }
    }

    let mut directions: BTreeMap<String, AnalyzerFlowDirection> = BTreeMap::new();
    let mut engine_cards: BTreeMap<String, (String, f64, EngineCard)> = BTreeMap::new();
    let mut baseline_map: BTreeMap<String, Vec<EngineCard>> = BTreeMap::new();
    let mut buckets: BTreeMap<String, Accumulator> = BTreeMap::new();
    let engine = PortfolioEngine;
    let layout_cfg = LayoutConfig::default();
    let svg_opts = SvgRenderOptions::default();

    for fixture in &fixture_order {
        let d2_path = suite_dir.join(fixture).join("source.d2");
        let d2_src = std::fs::read_to_string(&d2_path)
            .with_context(|| format!("reading {}", d2_path.display()))?;
        let started = Instant::now();
        let doc = parse_graph(SourceFormat::D2, &d2_src)
            .with_context(|| format!("parsing {}", d2_path.display()))?;
        let expected_dir = map_engine_direction(doc.direction);
        directions.insert(fixture.clone(), expected_dir);

        let layout = engine
            .layout(&doc, &layout_cfg)
            .with_context(|| format!("laying out {}", d2_path.display()))?;
        let svg = render_svg(&layout, &svg_opts);
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

        let analyze_cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: Some(expected_dir),
            target_aspect_ratio: None,
            ..AnalyzeConfig::default()
        };
        let report = analyze_svg_str(&svg, &analyze_cfg)
            .with_context(|| format!("analyzing engine SVG for {fixture}"))?;
        let engine_svg_path = write_engine_svg(save_svgs, suite_slug, fixture, &svg)?;
        buckets
            .entry("graph_layout_engine".to_owned())
            .or_default()
            .push(&report, elapsed_ms);
        engine_cards.insert(
            fixture.clone(),
            (
                format!("{:?}", layout.winning_strategy),
                elapsed_ms,
                EngineCard {
                    engine: "graph_layout_engine".to_owned(),
                    svg_path: engine_svg_path,
                    report,
                },
            ),
        );
    }

    for entry in &parsed.renders {
        let svg_path = suite_dir.join(&entry.path);
        let analyze_cfg = AnalyzeConfig {
            mode: AnalysisMode::Auto,
            expected_direction: directions.get(&entry.fixture).copied(),
            target_aspect_ratio: None,
            ..AnalyzeConfig::default()
        };
        let report = analyze_svg_file(&svg_path, &analyze_cfg)
            .with_context(|| format!("analyzing {}", svg_path.display()))?;
        buckets
            .entry(entry.engine.clone())
            .or_default()
            .push(&report, 0.0);
        baseline_map
            .entry(entry.fixture.clone())
            .or_default()
            .push(EngineCard {
                engine: entry.engine.clone(),
                svg_path,
                report,
            });
    }

    let mut comparisons = Vec::with_capacity(fixture_order.len());
    for fixture in fixture_order {
        if let Some((strategy, ms, engine_card)) = engine_cards.remove(&fixture) {
            let dir = directions.get(&fixture).map_or_else(
                || "down".to_owned(),
                |d| format!("{d:?}").to_ascii_lowercase(),
            );
            comparisons.push(DiagramComparison {
                suite: name.to_owned(),
                id: fixture.clone(),
                direction: dir,
                engine_strategy: strategy,
                engine_ms: ms,
                engine_card,
                baselines: baseline_map.remove(&fixture).unwrap_or_default(),
            });
        }
    }

    Ok((finalize_dataset(name.to_owned(), buckets), comparisons))
}

fn finalize_dataset(name: String, buckets: BTreeMap<String, Accumulator>) -> DatasetSummary {
    let mut rows: Vec<EngineSummaryRow> = buckets
        .into_iter()
        .map(|(engine, acc)| acc.finalize(engine))
        .collect();
    rows.sort_by(|a, b| b.mean_score.total_cmp(&a.mean_score));
    DatasetSummary {
        dataset: name,
        rows,
    }
}

/// Print aligned summary tables for all datasets in `report`.
pub fn print_benchmark_tables(report: &BenchmarkReport) {
    for (idx, ds) in report.datasets.iter().enumerate() {
        if idx > 0 {
            println!();
        }
        println!("=== {} ===", ds.dataset);
        println!(
            "{:<20} {:>4} {:>6} {:>6} {:>6} {:>6} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>8}",
            "engine",
            "n",
            "score",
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
            "KSM",
            "ms"
        );
        for row in &ds.rows {
            println!(
                "{:<20} {:>4} {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>5.2} {:>5.2} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>5.3} {:>8.1}",
                row.engine,
                row.diagrams,
                row.mean_score,
                row.mean_crossings,
                row.mean_collinear,
                row.mean_edge_node_overlaps,
                row.mean_node_overlaps,
                row.mean_label_overlaps,
                row.mean_flow_consistency,
                row.mean_bend_score,
                row.mean_edge_length_score,
                row.mean_grid_alignment,
                row.mean_aspect_ratio_score,
                row.mean_whitespace_efficiency,
                row.mean_kruskal_stress,
                row.mean_duration_ms,
            );
        }
    }
}
