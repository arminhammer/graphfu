//! D2 CLI runner abstraction, SVG `viewBox` parsing, and parallel manifest rendering.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::analyzer::{AnalyzeConfig, LayoutQualityReport, analyze_svg_file};
use crate::corpus::config::{ErrorPolicy, GenerateConfig, OutputFormat, RenderConfig};
use crate::corpus::error::CorpusError;
use crate::corpus::manifest::{Manifest, RenderStatus, generate_corpus};

const MAX_ERROR_BYTES: usize = 2048;

/// Outcome of executing a single D2 render command.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RenderOutcome {
    /// D2 completed with exit code 0 and produced an output file.
    Succeeded {
        /// Render wall-clock time in milliseconds.
        duration_ms: u64,
        /// Rendered output file size in bytes.
        output_bytes: u64,
        /// Parsed SVG `viewBox` `[x, y, width, height]`, if SVG.
        viewbox: Option<[f64; 4]>,
        /// Parsed PNG `[width, height]`, if PNG.
        png_dimensions: Option<[u32; 2]>,
    },
    /// D2 exited with non-zero status, timed out, or failed validation.
    Failed {
        /// Render wall-clock time in milliseconds.
        duration_ms: u64,
        /// Diagnostic stderr or error string.
        error: String,
    },
}

/// Abstract runner for executing `d2` commands (mockable in tests).
pub trait D2Runner: Send + Sync {
    /// Query the `d2` binary version string (for example `"v0.10.1"`).
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::D2Invocation`] if invoking `d2 --version` fails.
    fn version(&self) -> Result<String, CorpusError>;

    /// Render `input_d2` to `output_path` in `format` using `args` and `timeout_secs`.
    ///
    /// # Errors
    ///
    /// Returns [`CorpusError::D2Invocation`] or [`CorpusError::Io`] on process/file errors.
    fn render(
        &self,
        input_d2: &Path,
        output_path: &Path,
        format: OutputFormat,
        args: &[String],
        timeout_secs: u64,
    ) -> Result<RenderOutcome, CorpusError>;
}

/// Real `std::process::Command` runner invoking the `d2` CLI executable with a watchdog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessD2Runner {
    d2_bin: PathBuf,
}

impl ProcessD2Runner {
    /// Create a runner targeting `d2_bin` (such as `"d2"` or `/path/to/d2`).
    #[must_use]
    pub fn new(d2_bin: impl Into<PathBuf>) -> Self {
        Self {
            d2_bin: d2_bin.into(),
        }
    }
}

/// Trim and UTF-8-safely cap captured error text to `max_bytes`.
#[must_use]
pub fn truncate_error(raw: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_owned();
    }
    let mut end = max_bytes;
    while !trimmed.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    let prefix = trimmed.get(..end).unwrap_or("");
    format!("{prefix}... (truncated)")
}

fn spawn_pipe_reader(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut reader) = pipe {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "partial output is still worth reporting"
            )]
            let _ = reader.read_to_end(&mut buf);
        }
        buf
    })
}

impl D2Runner for ProcessD2Runner {
    fn version(&self) -> Result<String, CorpusError> {
        let output = Command::new(&self.d2_bin)
            .arg("--version")
            .output()
            .map_err(|source| CorpusError::D2Invocation {
                binary: self.d2_bin.display().to_string(),
                source,
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(CorpusError::D2Invocation {
                binary: self.d2_bin.display().to_string(),
                source: std::io::Error::other(if stderr.is_empty() {
                    format!("exited with {}", output.status)
                } else {
                    stderr
                }),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn render(
        &self,
        input_d2: &Path,
        output_path: &Path,
        format: OutputFormat,
        args: &[String],
        timeout_secs: u64,
    ) -> Result<RenderOutcome, CorpusError> {
        let effective_timeout = timeout_secs.max(1);
        let started = Instant::now();
        let mut child = Command::new(&self.d2_bin)
            .arg(format!("--timeout={effective_timeout}"))
            .args(args)
            .arg(input_d2)
            .arg(output_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| CorpusError::D2Invocation {
                binary: self.d2_bin.display().to_string(),
                source,
            })?;

        let stdout_handle = spawn_pipe_reader(child.stdout.take());
        let stderr_handle = spawn_pipe_reader(child.stderr.take());

        let deadline = Duration::from_secs(effective_timeout);
        let exit_status = loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|source| CorpusError::D2Invocation {
                    binary: self.d2_bin.display().to_string(),
                    source,
                })?
            {
                break Some(status);
            }
            if started.elapsed() >= deadline {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the process may already have exited"
                )]
                let _ = child.kill();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the process may already have exited"
                )]
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(25));
        };

        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        let Some(status) = exit_status else {
            return Ok(RenderOutcome::Failed {
                duration_ms,
                error: format!("render timed out after {effective_timeout}s (process killed)"),
            });
        };

        let stdout_bytes = stdout_handle.join().unwrap_or_default();
        let stderr_bytes = stderr_handle.join().unwrap_or_default();

        if status.success() {
            match format {
                OutputFormat::Svg => {
                    let svg_text = std::fs::read_to_string(output_path)
                        .map_err(|source| CorpusError::io(output_path, source))?;
                    let output_bytes = u64::try_from(svg_text.len()).unwrap_or(u64::MAX);
                    let viewbox = parse_svg_viewbox(&svg_text);
                    Ok(RenderOutcome::Succeeded {
                        duration_ms,
                        output_bytes,
                        viewbox,
                        png_dimensions: None,
                    })
                }
                OutputFormat::Png => {
                    let bytes = std::fs::read(output_path)
                        .map_err(|source| CorpusError::io(output_path, source))?;
                    let output_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                    let png_dimensions = parse_png_dimensions(&bytes);
                    Ok(RenderOutcome::Succeeded {
                        duration_ms,
                        output_bytes,
                        viewbox: None,
                        png_dimensions,
                    })
                }
            }
        } else {
            let stderr = String::from_utf8_lossy(&stderr_bytes);
            let raw = if stderr.trim().is_empty() {
                let stdout = String::from_utf8_lossy(&stdout_bytes);
                if stdout.trim().is_empty() {
                    format!("d2 exited with status {status}")
                } else {
                    stdout.into_owned()
                }
            } else {
                stderr.into_owned()
            };
            Ok(RenderOutcome::Failed {
                duration_ms,
                error: truncate_error(&raw, MAX_ERROR_BYTES),
            })
        }
    }
}

/// Parse the top-level SVG `viewBox="x y w h"` attribute into four floats.
#[must_use]
pub fn parse_svg_viewbox(svg: &str) -> Option<[f64; 4]> {
    let svg_start = svg.find("<svg")?;
    let from_svg = svg.get(svg_start..)?;
    let svg_tag_end = from_svg.find('>')?;
    let opening_tag = from_svg.get(..svg_tag_end)?;
    let attr_pos = opening_tag
        .find("viewBox")
        .or_else(|| opening_tag.find("viewbox"))?;
    let after_name = opening_tag.get(attr_pos.saturating_add("viewBox".len())..)?;
    let eq_pos = after_name.find('=')?;
    let after_eq = after_name.get(eq_pos.saturating_add(1)..)?.trim_start();
    let quote = after_eq
        .chars()
        .next()
        .filter(|c| *c == '"' || *c == '\'')?;
    let rest = after_eq.get(quote.len_utf8()..)?;
    let end_quote = rest.find(quote)?;
    let raw_value = rest.get(..end_quote)?;

    let nums: Vec<f64> = raw_value
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
        .map(str::parse::<f64>)
        .collect::<Result<Vec<f64>, _>>()
        .ok()?;

    if nums.len() == 4 && nums.iter().all(|v| v.is_finite()) {
        Some([*nums.first()?, *nums.get(1)?, *nums.get(2)?, *nums.get(3)?])
    } else {
        None
    }
}

/// Parse width and height from a PNG `IHDR` header.
#[must_use]
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.get(..8)? != PNG_MAGIC {
        return None;
    }
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let w_bytes: [u8; 4] = bytes.get(16..20)?.try_into().ok()?;
    let h_bytes: [u8; 4] = bytes.get(20..24)?.try_into().ok()?;
    let width = u32::from_be_bytes(w_bytes);
    let height = u32::from_be_bytes(h_bytes);
    if width == 0 || height == 0 {
        return None;
    }
    Some([width, height])
}

/// Extract `(actual_dim, limit)` from a `d2raster: frame ... exceeds limit ...` error.
#[must_use]
pub fn parse_d2raster_exceeded_dimension(error: &str) -> Option<(u32, u32)> {
    let idx = error.find("d2raster: frame ")?;
    let rest = error.get(idx.saturating_add("d2raster: frame ".len())..)?;
    let mut tokens = rest.split_whitespace();
    let axis = tokens.next()?;
    if axis != "width" && axis != "height" {
        return None;
    }
    let dim_raw = tokens.next()?;
    let exceeds = tokens.next()?;
    let limit_kw = tokens.next()?;
    let limit_raw = tokens.next()?;
    if exceeds != "exceeds" || limit_kw != "limit" {
        return None;
    }
    let dim = dim_raw
        .trim_end_matches(|c: char| !c.is_ascii_digit())
        .parse::<u32>()
        .ok()?;
    let limit = limit_raw
        .trim_end_matches(|c: char| !c.is_ascii_digit())
        .parse::<u32>()
        .ok()?;
    Some((dim, limit))
}

/// Compute a safe `--scale` factor so the larger raster dimension stays within `max_dim`.
#[must_use]
pub fn compute_png_scale(raw_max_px: f64, max_dim: u32) -> Option<f64> {
    if raw_max_px.is_finite() && raw_max_px > f64::from(max_dim) {
        Some((0.95 * f64::from(max_dim) / raw_max_px).clamp(0.02, 1.0))
    } else {
        None
    }
}

fn has_scale_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "--scale" || arg.starts_with("--scale="))
}

struct PlannedJob {
    diagram_idx: usize,
    render_idx: usize,
    expected_direction: crate::analyzer::FlowDirection,
    input_d2: PathBuf,
    output_path: PathBuf,
    format: OutputFormat,
    args: Vec<String>,
}

struct JobResult {
    final_args: Vec<String>,
    layout_metrics: Option<LayoutQualityReport>,
    outcome: Result<RenderOutcome, CorpusError>,
}

fn execute_jobs(
    jobs: &[PlannedJob],
    runner: &dyn D2Runner,
    manifest: &mut Manifest,
    config: &RenderConfig,
) -> Result<(usize, usize, usize), CorpusError> {
    let total_jobs = jobs.len();
    if total_jobs == 0 {
        return Ok((0, 0, 0));
    }

    let results: Mutex<Vec<Option<JobResult>>> =
        Mutex::new((0..total_jobs).map(|_| None).collect());
    let next_job = AtomicUsize::new(0);
    let worker_count = config.jobs.max(1).min(total_jobs);

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                loop {
                    let job_idx = next_job.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(job_idx) else {
                        break;
                    };
                    let mut final_args = job.args.clone();
                    let mut outcome = runner.render(
                        &job.input_d2,
                        &job.output_path,
                        job.format,
                        &final_args,
                        config.timeout_secs,
                    );
                    if job.format == OutputFormat::Png
                        && !has_scale_arg(&final_args)
                        && let Ok(RenderOutcome::Failed { ref error, .. }) = outcome
                        && let Some((dim, limit)) = parse_d2raster_exceeded_dimension(error)
                        && let Some(scale) =
                            compute_png_scale(f64::from(dim), config.png_max_dim.min(limit))
                    {
                        final_args.push(format!("--scale={scale:.4}"));
                        outcome = runner.render(
                            &job.input_d2,
                            &job.output_path,
                            job.format,
                            &final_args,
                            config.timeout_secs,
                        );
                    }
                    let mut layout_metrics = None;
                    if job.format == OutputFormat::Svg
                        && config.analyze_svgs
                        && matches!(outcome, Ok(RenderOutcome::Succeeded { .. }))
                    {
                        let analyze_cfg = AnalyzeConfig {
                            expected_direction: Some(job.expected_direction),
                            ..AnalyzeConfig::default()
                        };
                        match analyze_svg_file(&job.output_path, &analyze_cfg) {
                            Ok(mut report) => {
                                report.source = None;
                                layout_metrics = Some(report);
                            }
                            Err(err) => {
                                outcome = Err(CorpusError::from(err));
                            }
                        }
                    }
                    if let Ok(mut guard) = results.lock()
                        && let Some(slot) = guard.get_mut(job_idx)
                    {
                        *slot = Some(JobResult {
                            final_args,
                            layout_metrics,
                            outcome,
                        });
                    }
                }
            });
        }
    });

    let outcomes = results
        .into_inner()
        .map_err(|e| CorpusError::InvalidConfig(format!("render worker lock: {e}")))?;

    let mut total_failed = 0_usize;
    let mut core_failed = 0_usize;
    for (job, maybe_res) in jobs.iter().zip(outcomes) {
        let Some(job_res) = maybe_res else {
            continue;
        };
        let Some(diagram) = manifest.diagrams.get_mut(job.diagram_idx) else {
            continue;
        };
        let Some(entry) = diagram.renders.get_mut(job.render_idx) else {
            continue;
        };
        entry.args = job_res.final_args;
        match job_res.outcome {
            Ok(RenderOutcome::Succeeded {
                duration_ms,
                output_bytes,
                viewbox,
                png_dimensions,
            }) => {
                entry.status = RenderStatus::Ok;
                entry.duration_ms = Some(duration_ms);
                entry.output_bytes = Some(output_bytes);
                entry.viewbox = viewbox;
                entry.png_dimensions = png_dimensions;
                entry.layout_metrics = job_res.layout_metrics;
                entry.error = None;
            }
            Ok(RenderOutcome::Failed { duration_ms, error }) => {
                total_failed = total_failed.saturating_add(1);
                if !entry.variant.is_tree_only() {
                    core_failed = core_failed.saturating_add(1);
                }
                entry.status = RenderStatus::Failed;
                entry.duration_ms = Some(duration_ms);
                entry.output_bytes = None;
                entry.viewbox = None;
                entry.png_dimensions = None;
                entry.layout_metrics = None;
                entry.error = Some(error);
            }
            Err(err) => {
                total_failed = total_failed.saturating_add(1);
                if !entry.variant.is_tree_only() {
                    core_failed = core_failed.saturating_add(1);
                }
                entry.status = RenderStatus::Failed;
                entry.duration_ms = None;
                entry.output_bytes = None;
                entry.viewbox = None;
                entry.png_dimensions = None;
                entry.layout_metrics = None;
                entry.error = Some(truncate_error(&err.to_string(), MAX_ERROR_BYTES));
            }
        }
    }

    Ok((total_jobs, total_failed, core_failed))
}

/// Execute all matching render entries in `config.manifest_path` and persist results.
///
/// # Errors
///
/// Returns [`CorpusError`] if validation or loading/saving the manifest fails, invoking `d2` fails,
/// or renders fail under the configured [`ErrorPolicy`].
pub fn render_manifest(
    config: &RenderConfig,
    runner: &dyn D2Runner,
) -> Result<Manifest, CorpusError> {
    config.validate()?;
    let mut manifest = Manifest::load(&config.manifest_path)?;
    let base_dir = config
        .manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut svg_jobs = Vec::new();
    let mut png_selectors = Vec::new();
    for (d_idx, diagram) in manifest.diagrams.iter().enumerate() {
        if !config.only_ids.is_empty() && !config.only_ids.iter().any(|id| id == &diagram.id) {
            continue;
        }
        let input_d2 = base_dir.join(&diagram.d2_path);
        for (r_idx, render) in diagram.renders.iter().enumerate() {
            if !config.only_variants.is_empty() && !config.only_variants.contains(&render.variant) {
                continue;
            }
            if !config.only_formats.is_empty() && !config.only_formats.contains(&render.format) {
                continue;
            }
            match render.format {
                OutputFormat::Svg => {
                    svg_jobs.push(PlannedJob {
                        diagram_idx: d_idx,
                        render_idx: r_idx,
                        expected_direction: diagram.direction.into(),
                        input_d2: input_d2.clone(),
                        output_path: base_dir.join(&render.output_path),
                        format: OutputFormat::Svg,
                        args: render.args.clone(),
                    });
                }
                OutputFormat::Png => {
                    png_selectors.push((d_idx, r_idx));
                }
            }
        }
    }

    if !svg_jobs.is_empty() {
        let svgs_dir = base_dir.join(OutputFormat::Svg.directory());
        std::fs::create_dir_all(&svgs_dir).map_err(|err| CorpusError::io(&svgs_dir, err))?;
    }
    if !png_selectors.is_empty() {
        let pngs_dir = base_dir.join(OutputFormat::Png.directory());
        std::fs::create_dir_all(&pngs_dir).map_err(|err| CorpusError::io(&pngs_dir, err))?;
    }

    manifest.d2_version = Some(runner.version()?);

    let (svg_total, svg_failed, svg_core_failed) =
        execute_jobs(&svg_jobs, runner, &mut manifest, config)?;

    let mut png_jobs = Vec::with_capacity(png_selectors.len());
    for (d_idx, r_idx) in png_selectors {
        let Some(diagram) = manifest.diagrams.get(d_idx) else {
            continue;
        };
        let Some(render) = diagram.renders.get(r_idx) else {
            continue;
        };
        let mut args = render.args.clone();
        if !has_scale_arg(&args)
            && let Some(vb) = diagram
                .renders
                .iter()
                .find(|r| r.variant == render.variant && r.format == OutputFormat::Svg)
                .and_then(|r| r.viewbox)
            && let Some(scale) = compute_png_scale(2.0 * vb[2].max(vb[3]), config.png_max_dim)
        {
            args.push(format!("--scale={scale:.4}"));
        }
        png_jobs.push(PlannedJob {
            diagram_idx: d_idx,
            render_idx: r_idx,
            expected_direction: diagram.direction.into(),
            input_d2: base_dir.join(&diagram.d2_path),
            output_path: base_dir.join(&render.output_path),
            format: OutputFormat::Png,
            args,
        });
    }

    let (png_total, png_failed, png_core_failed) =
        execute_jobs(&png_jobs, runner, &mut manifest, config)?;

    manifest.save(&config.manifest_path)?;

    let total_jobs = svg_total.saturating_add(png_total);
    let total_failed = svg_failed.saturating_add(png_failed);
    let core_failed = svg_core_failed.saturating_add(png_core_failed);

    match config.error_policy {
        ErrorPolicy::FailAny if total_failed > 0 => Err(CorpusError::RenderFailures {
            failed: total_failed,
            total: total_jobs,
        }),
        ErrorPolicy::FailOnCore if core_failed > 0 => Err(CorpusError::RenderFailures {
            failed: core_failed,
            total: total_jobs,
        }),
        ErrorPolicy::FailAny | ErrorPolicy::FailOnCore | ErrorPolicy::IgnoreFailures => {
            Ok(manifest)
        }
    }
}

/// Run the full two-stage corpus pipeline: generate `.d2` + `manifest.json`, then render SVGs and PNGs.
///
/// # Errors
///
/// Returns [`CorpusError`] if generation or rendering fails.
pub fn run_corpus(
    gen_cfg: &GenerateConfig,
    render_cfg: &RenderConfig,
    runner: &dyn D2Runner,
) -> Result<Manifest, CorpusError> {
    let _ = generate_corpus(gen_cfg)?;
    render_manifest(render_cfg, runner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::Cast as _;

    #[test]
    fn parse_svg_viewbox_handles_xml_prolog_and_formats() {
        let svg = r#"<?xml version="1.0" encoding="utf-8"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="-10.5 0, 266.25 400"><rect/></svg>"#;
        assert_eq!(parse_svg_viewbox(svg), Some([-10.5, 0.0, 266.25, 400.0]));

        let single_quoted = r"<svg viewBox='1 2 3 4'></svg>";
        assert_eq!(parse_svg_viewbox(single_quoted), Some([1.0, 2.0, 3.0, 4.0]));

        assert_eq!(parse_svg_viewbox(r#"<svg width="10"></svg>"#), None);
        assert_eq!(parse_svg_viewbox(r#"<svg viewBox="1 2 3"></svg>"#), None);
    }

    #[test]
    fn truncate_error_preserves_utf8_boundaries() {
        assert_eq!(truncate_error("  short error  ", 50), "short error");
        let unicode = "éééé";
        let truncated = truncate_error(unicode, 3);
        assert_eq!(truncated, "é... (truncated)");
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_watchdog_kills_hanging_subprocess() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::TempDir::new().unwrap();
        let script = dir.path().join("hang_d2.sh");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 10\n").unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let input = dir.path().join("in.d2");
        let output = dir.path().join("out.svg");
        std::fs::write(&input, "a -> b\n").unwrap();

        let runner = ProcessD2Runner::new(&script);
        let started = Instant::now();
        let outcome = runner
            .render(&input, &output, OutputFormat::Svg, &[], 1)
            .unwrap();
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(4),
            "watchdog took too long: {elapsed:?}"
        );
        match outcome {
            RenderOutcome::Failed { error, .. } => {
                assert!(
                    error.contains("timed out"),
                    "expected timeout diagnostic, got: {error}"
                );
            }
            RenderOutcome::Succeeded { .. } => panic!("expected timeout failure"),
        }
    }

    fn make_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(28);
        bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes.extend_from_slice(&13_u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    #[test]
    fn parse_png_dimensions_extracts_ihdr_and_rejects_invalid_headers() {
        assert_eq!(
            parse_png_dimensions(&make_png_bytes(320, 240)),
            Some([320, 240])
        );
        assert_eq!(
            parse_png_dimensions(&make_png_bytes(8036, 326)),
            Some([8036, 326])
        );

        assert_eq!(parse_png_dimensions(&[0_u8; 10]), None);

        let mut bad_sig = make_png_bytes(10, 10);
        bad_sig[0] = 0;
        assert_eq!(parse_png_dimensions(&bad_sig), None);

        let mut bad_chunk = make_png_bytes(10, 10);
        bad_chunk[12..16].copy_from_slice(b"IDAT");
        assert_eq!(parse_png_dimensions(&bad_chunk), None);

        assert_eq!(parse_png_dimensions(&make_png_bytes(0, 100)), None);
        assert_eq!(parse_png_dimensions(&make_png_bytes(100, 0)), None);
    }

    #[test]
    fn parse_d2raster_exceeded_dimension_extracts_width_and_height() {
        assert_eq!(
            parse_d2raster_exceeded_dimension(
                "err: failed to compile 0009.d2: d2raster: frame width 101256 exceeds limit 32768"
            ),
            Some((101_256, 32_768))
        );
        assert_eq!(
            parse_d2raster_exceeded_dimension("d2raster: frame height 40000 exceeds limit 32768."),
            Some((40_000, 32_768))
        );
        assert_eq!(parse_d2raster_exceeded_dimension("some other error"), None);
    }

    #[test]
    fn compute_png_scale_returns_none_within_limit_and_scales_oversized() {
        assert_eq!(compute_png_scale(8192.0, 8192), None);
        assert_eq!(compute_png_scale(4000.0, 8192), None);
        assert_eq!(compute_png_scale(f64::NAN, 8192), None);

        let scale = compute_png_scale(101_256.0, 8192).unwrap();
        assert!(scale > 0.02 && scale < 1.0);
        assert!(101_256.0 * scale < 8192.0);
    }

    #[test]
    fn render_manifest_auto_retries_oversized_png_and_persists_scale_arg() {
        use crate::corpus::config::LayoutVariant;
        use std::sync::atomic::AtomicUsize;

        struct RetryingMockRunner {
            calls: AtomicUsize,
        }

        impl D2Runner for RetryingMockRunner {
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
                if format != OutputFormat::Png {
                    return Err(CorpusError::InvalidConfig(format!("not a PNG: {format:?}")));
                }
                self.calls.fetch_add(1, Ordering::Relaxed);
                if !args.iter().any(|a| a.starts_with("--scale=")) {
                    return Ok(RenderOutcome::Failed {
                        duration_ms: 12,
                        error: "d2raster: frame width 101256 exceeds limit 32768".to_owned(),
                    });
                }
                let png = make_png_bytes(7782, 1200);
                std::fs::write(output_path, &png).map_err(|e| CorpusError::io(output_path, e))?;
                Ok(RenderOutcome::Succeeded {
                    duration_ms: 34,
                    output_bytes: png.len().to_u64(),
                    viewbox: None,
                    png_dimensions: Some([7782, 1200]),
                })
            }
        }

        let dir = tempfile::TempDir::new().unwrap();
        let gen_cfg = GenerateConfig {
            count: 1,
            variants: vec![LayoutVariant::Dagre],
            formats: vec![OutputFormat::Png],
            ..GenerateConfig::new(dir.path())
        };
        let _ = generate_corpus(&gen_cfg).unwrap();

        let render_cfg = RenderConfig::new(dir.path().join("manifest.json"));
        let runner = RetryingMockRunner {
            calls: AtomicUsize::new(0),
        };
        let manifest = render_manifest(&render_cfg, &runner).unwrap();

        assert_eq!(runner.calls.load(Ordering::Relaxed), 2);
        let entry = &manifest.diagrams[0].renders[0];
        assert_eq!(entry.status, RenderStatus::Ok);
        assert_eq!(entry.png_dimensions, Some([7782, 1200]));
        assert!(entry.args.iter().any(|a| a.starts_with("--scale=")));

        let reloaded = Manifest::load(dir.path().join("manifest.json")).unwrap();
        assert!(
            reloaded.diagrams[0].renders[0]
                .args
                .iter()
                .any(|a| a.starts_with("--scale="))
        );
    }
}
