//! Corpus manifest schema, persistence, and two-stage generation entrypoint.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::analyzer::{AnalyzeConfig, LayoutQualityReport, analyze_svg_file};
use crate::corpus::config::{GenerateConfig, LayoutVariant, OutputFormat, Tier};
use crate::corpus::d2_emit::emit_d2;
use crate::corpus::error::CorpusError;
use crate::corpus::generator::{
    archetype_for_slot, compute_metrics, generate_diagram, tier_for_slot,
};
use crate::corpus::model::{Archetype, DiagramSpec, Direction};

/// Execution status of a single planned SVG render job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RenderStatus {
    /// Planned during `generate`, not yet executed by `render`.
    Pending,
    /// Rendered successfully by `d2`.
    Ok,
    /// Render invocation exited with an error or produced invalid output.
    Failed,
}

const fn default_output_format() -> OutputFormat {
    OutputFormat::Svg
}

/// Single engine/algorithm render specification and recorded outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RenderEntry {
    /// Layout engine and algorithm variant.
    pub variant: LayoutVariant,
    /// Target output format (`svg` or `png`).
    #[serde(default = "default_output_format")]
    pub format: OutputFormat,
    /// Relative path from the corpus root to the target output file.
    #[serde(alias = "svg_path")]
    pub output_path: String,
    /// Exact CLI arguments passed to `d2` (excluding input and output paths).
    pub args: Vec<String>,
    /// Current status of this render job.
    pub status: RenderStatus,
    /// Wall-clock render duration in milliseconds when completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Rendered output file size in bytes when `status == Ok`.
    #[serde(default, alias = "svg_bytes", skip_serializing_if = "Option::is_none")]
    pub output_bytes: Option<u64>,
    /// Parsed SVG `viewBox` `[x, y, width, height]` when `format == Svg`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewbox: Option<[f64; 4]>,
    /// Parsed PNG pixel `[width, height]` when `format == Png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png_dimensions: Option<[u32; 2]>,
    /// Geometric and GEG layout quality metrics when `format == Svg` and `status == Ok`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_metrics: Option<LayoutQualityReport>,
    /// Error summary / stderr when `status == Failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Ground-truth structural metrics computed directly from a generated diagram.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DiagramMetrics {
    /// Total node count (standard + `sql-table` + `class`).
    pub nodes: usize,
    /// Count of standard-shape nodes.
    pub standard_nodes: usize,
    /// Count of `sql-table` nodes.
    pub sql_tables: usize,
    /// Count of `class` nodes.
    pub classes: usize,
    /// Total container count across all depths.
    pub containers: usize,
    /// Count of grid-layout containers.
    pub grid_containers: usize,
    /// Maximum container nesting depth (`0` means flat root-only diagram).
    pub max_depth: usize,
    /// Total edge count.
    pub edges: usize,
    /// Count of edges carrying a label.
    pub labeled_edges: usize,
    /// Count of edges whose source and target belong to different containers.
    pub cross_container_edges: usize,
    /// Count of edges connecting a container itself (not a leaf node).
    pub container_edges: usize,
    /// Count of self-loop edges (`source == target`).
    pub self_loops: usize,
    /// Count of edges sharing an endpoint pair with another edge.
    pub multi_edges: usize,
    /// Count of column-to-column edges between `sql-table` nodes.
    pub column_edges: usize,
    /// Number of distinct shapes used in the diagram.
    pub distinct_shapes: usize,
    /// Name of the semantic palette or `"theme_only"`.
    pub palette: String,
}

/// Metadata and render plan for one generated `.d2` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DiagramEntry {
    /// Zero-padded diagram ID (e.g. `"0001"`).
    pub id: String,
    /// Deterministic PRNG seed used to build this diagram.
    pub diagram_seed: u64,
    /// Relative path from corpus root to the `.d2` source file.
    pub d2_path: String,
    /// Complexity tier assigned to this diagram.
    pub tier: Tier,
    /// Structural topology archetype.
    pub archetype: Archetype,
    /// Root layout direction.
    pub direction: Direction,
    /// D2 `--theme` numeric ID.
    pub theme_id: u16,
    /// Whether `--sketch` mode is enabled for this diagram.
    pub sketch: bool,
    /// Ground-truth graph and feature metrics.
    pub metrics: DiagramMetrics,
    /// Planned and executed SVG renders for this diagram.
    pub renders: Vec<RenderEntry>,
}

/// Top-level `manifest.json` index linking `.d2` sources, metrics, CLI args, and SVGs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Manifest {
    /// Schema revision (`1`).
    pub schema_version: u32,
    /// Master corpus PRNG seed.
    pub master_seed: u64,
    /// Version reported by `d2 --version` during rendering, if rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d2_version: Option<String>,
    /// Ordered list of generated diagrams.
    pub diagrams: Vec<DiagramEntry>,
}

impl Manifest {
    /// Load and parse a `manifest.json` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::is_io`] or [`CorpusError::is_json`] if reading or parsing fails.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, CorpusError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|err| CorpusError::io(path, err))?;
        serde_json::from_slice(&bytes).map_err(|err| CorpusError::json(path, err))
    }

    /// Persist this manifest as pretty-printed JSON with a trailing newline.
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::is_json`] or [`CorpusError::is_io`] if serialization or writing fails.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), CorpusError> {
        let path = path.as_ref();
        let mut json =
            serde_json::to_string_pretty(self).map_err(|err| CorpusError::json(path, err))?;
        json.push('\n');
        std::fs::write(path, json).map_err(|err| CorpusError::io(path, err))
    }
}

fn build_render_entries(
    spec: &DiagramSpec,
    variants: &[LayoutVariant],
    formats: &[OutputFormat],
) -> Vec<RenderEntry> {
    let mut ordered_formats = Vec::with_capacity(OutputFormat::all().len());
    for &fmt in OutputFormat::all() {
        if formats.contains(&fmt) {
            ordered_formats.push(fmt);
        }
    }

    let mut entries = Vec::with_capacity(ordered_formats.len().saturating_mul(variants.len()));
    for format in ordered_formats {
        for &variant in variants {
            let mut args = variant.d2_args();
            args.push(format!("--theme={}", spec.theme_id));
            if spec.sketch {
                args.push("--sketch".to_owned());
            }
            args.push(format!("--pad={}", spec.pad));

            entries.push(RenderEntry {
                variant,
                format,
                output_path: format!(
                    "{}/{}_{}.{}",
                    format.directory(),
                    spec.id,
                    variant.file_suffix(),
                    format.extension()
                ),
                args,
                status: RenderStatus::Pending,
                duration_ms: None,
                output_bytes: None,
                viewbox: None,
                png_dimensions: None,
                layout_metrics: None,
                error: None,
            });
        }
    }
    entries
}

/// Deterministically generate `diagrams/*.d2` and `manifest.json` without running `d2`.
///
/// # Errors
///
/// Returns [`CorpusError::is_invalid_config`] or [`CorpusError::is_io`] on validation or write errors.
pub fn generate_corpus(config: &GenerateConfig) -> Result<Manifest, CorpusError> {
    config.validate()?;

    let diagrams_dir = config.output_dir.join("diagrams");
    std::fs::create_dir_all(&diagrams_dir).map_err(|err| CorpusError::io(&diagrams_dir, err))?;

    let id_width = config.count.to_string().len().max(4);
    let mut diagrams = Vec::with_capacity(config.count);

    for index in 0..config.count {
        let id = format!("{:0>width$}", index.saturating_add(1), width = id_width);
        let tier = tier_for_slot(index, config.count, &config.tiers);
        let archetype = archetype_for_slot(config.seed, index, config.structured_shapes);
        let spec = generate_diagram(config, index, id.clone(), tier, archetype)?;

        let d2_source = emit_d2(&spec);
        let d2_rel = format!("diagrams/{id}.d2");
        let d2_abs = config.output_dir.join(&d2_rel);
        std::fs::write(&d2_abs, d2_source).map_err(|err| CorpusError::io(&d2_abs, err))?;

        let metrics = compute_metrics(&spec);
        let renders = build_render_entries(&spec, &config.variants, &config.formats);

        diagrams.push(DiagramEntry {
            id,
            diagram_seed: spec.diagram_seed,
            d2_path: d2_rel,
            tier: spec.tier,
            archetype: spec.archetype,
            direction: spec.direction,
            theme_id: spec.theme_id,
            sketch: spec.sketch,
            metrics,
            renders,
        });
    }

    let manifest = Manifest {
        schema_version: 1,
        master_seed: config.seed,
        d2_version: None,
        diagrams,
    };
    manifest.save(config.output_dir.join("manifest.json"))?;
    Ok(manifest)
}

/// Analyze all completed SVG renders referenced by `manifest_path` and persist `layout_metrics`.
///
/// Clears `layout_metrics` on any non-SVG or non-`Ok` render entry, preserves all
/// other fields, sets `source: None` inside stored reports, and saves the updated
/// manifest back to `manifest_path`.
///
/// # Errors
///
/// Returns [`CorpusError`] if loading the manifest, analyzing an SVG, or saving fails.
pub fn analyze_manifest(
    manifest_path: impl AsRef<Path>,
    config: &AnalyzeConfig,
) -> Result<Manifest, CorpusError> {
    let manifest_path = manifest_path.as_ref();
    let mut manifest = Manifest::load(manifest_path)?;
    let base_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut jobs = Vec::new();
    for (d_idx, diagram) in manifest.diagrams.iter_mut().enumerate() {
        let dir = diagram.direction;
        for (r_idx, render) in diagram.renders.iter_mut().enumerate() {
            if render.format == OutputFormat::Svg && render.status == RenderStatus::Ok {
                jobs.push((d_idx, r_idx, dir, base_dir.join(&render.output_path)));
            } else {
                render.layout_metrics = None;
            }
        }
    }

    if !jobs.is_empty() {
        let total = jobs.len();
        let worker_count = std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .max(1)
            .min(total);
        let results: Mutex<Vec<Option<Result<LayoutQualityReport, CorpusError>>>> =
            Mutex::new((0..total).map(|_| None).collect());
        let next_job = AtomicUsize::new(0);

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    loop {
                        let job_idx = next_job.fetch_add(1, Ordering::Relaxed);
                        let Some((_, _, dir, svg_path)) = jobs.get(job_idx) else {
                            break;
                        };
                        let mut job_cfg = config.clone();
                        if job_cfg.expected_direction.is_none() {
                            job_cfg.expected_direction = Some((*dir).into());
                        }
                        let outcome = analyze_svg_file(svg_path, &job_cfg)
                            .map(|mut report| {
                                report.source = None;
                                report
                            })
                            .map_err(CorpusError::from);
                        if let Ok(mut guard) = results.lock()
                            && let Some(slot) = guard.get_mut(job_idx)
                        {
                            *slot = Some(outcome);
                        }
                    }
                });
            }
        });

        let outcomes = results
            .into_inner()
            .map_err(|e| CorpusError::invalid_config(format!("analyze worker lock: {e}")))?;
        for ((d_idx, r_idx, _, _), maybe_res) in jobs.into_iter().zip(outcomes) {
            let Some(res) = maybe_res else {
                continue;
            };
            let report = res?;
            if let Some(entry) = manifest
                .diagrams
                .get_mut(d_idx)
                .and_then(|d| d.renders.get_mut(r_idx))
            {
                entry.layout_metrics = Some(report);
            }
        }
    }

    manifest.save(manifest_path)?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_render_entry_deserializes_with_none_layout_metrics_and_backfill_skips_non_ok_svgs() {
        let legacy_json = r#"{
  "schema_version": 1,
  "master_seed": 42,
  "d2_version": "v0.10.1",
  "diagrams": [
    {
      "id": "0001",
      "diagram_seed": 123,
      "d2_path": "diagrams/0001.d2",
      "tier": "tiny",
      "archetype": "layered_dag",
      "direction": "right",
      "theme_id": 0,
      "sketch": false,
      "metrics": {
        "nodes": 2,
        "standard_nodes": 2,
        "sql_tables": 0,
        "classes": 0,
        "containers": 0,
        "grid_containers": 0,
        "max_depth": 0,
        "edges": 1,
        "labeled_edges": 0,
        "cross_container_edges": 0,
        "container_edges": 0,
        "self_loops": 0,
        "multi_edges": 0,
        "column_edges": 0,
        "distinct_shapes": 1,
        "palette": "ocean"
      },
      "renders": [
        {
          "variant": "dagre",
          "format": "svg",
          "output_path": "svgs/0001_dagre.svg",
          "args": ["--layout=dagre"],
          "status": "ok"
        },
        {
          "variant": "dagre",
          "format": "png",
          "output_path": "pngs/0001_dagre.png",
          "args": ["--layout=dagre"],
          "status": "ok"
        },
        {
          "variant": "elk_radial",
          "format": "svg",
          "output_path": "svgs/0001_elk_radial.svg",
          "args": ["--layout=elk"],
          "status": "failed",
          "error": "tree only"
        },
        {
          "variant": "tala",
          "format": "svg",
          "output_path": "svgs/0001_tala.svg",
          "args": ["--layout=tala"],
          "status": "pending"
        }
      ]
    }
  ]
}"#;

        let parsed: Manifest = serde_json::from_str(legacy_json).unwrap();
        assert!(
            parsed.diagrams[0]
                .renders
                .iter()
                .all(|r| r.layout_metrics.is_none())
        );

        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("svgs")).unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
  <rect x="0" y="0" width="200" height="100" fill="#ffffff"/>
  <rect x="10" y="30" width="40" height="40" fill="#eef" stroke="#336"/>
  <rect x="150" y="30" width="40" height="40" fill="#eef" stroke="#336"/>
  <line x1="50" y1="50" x2="150" y2="50" stroke="#111" stroke-width="2"/>
</svg>"##;
        std::fs::write(dir.path().join("svgs/0001_dagre.svg"), svg).unwrap();
        let manifest_path = dir.path().join("manifest.json");
        std::fs::write(&manifest_path, legacy_json).unwrap();

        let updated = analyze_manifest(&manifest_path, &AnalyzeConfig::default()).unwrap();
        let renders = &updated.diagrams[0].renders;
        let ok_report = renders[0].layout_metrics.as_ref().unwrap();
        assert_eq!(ok_report.source, None);
        assert_eq!(ok_report.detected_nodes, 2);
        assert_eq!(ok_report.detected_edges, 1);
        assert!(renders[1].layout_metrics.is_none());
        assert!(renders[2].layout_metrics.is_none());
        assert!(renders[3].layout_metrics.is_none());

        let reloaded = Manifest::load(&manifest_path).unwrap();
        assert_eq!(reloaded.d2_version, updated.d2_version);
        assert_eq!(reloaded.diagrams[0].metrics, updated.diagrams[0].metrics);
        let reloaded_ok = reloaded.diagrams[0].renders[0]
            .layout_metrics
            .as_ref()
            .unwrap();
        assert!((reloaded_ok.overall_score - ok_report.overall_score).abs() < 1e-12);
        assert!((reloaded_ok.aspect_ratio_error - ok_report.aspect_ratio_error).abs() < 1e-12);
        assert!(reloaded.diagrams[0].renders[1].layout_metrics.is_none());
        assert!(reloaded.diagrams[0].renders[2].layout_metrics.is_none());
        assert!(reloaded.diagrams[0].renders[3].layout_metrics.is_none());
    }
}
