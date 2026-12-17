//! Static side-by-side SVG comparison gallery and JSON artifact writer.

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};

use super::benchmark::{BenchmarkReport, DiagramComparison, EngineCard};

/// Persist `benchmark.json` and `compare.html` inside `save_dir`.
pub(super) fn write_compare_artifacts(
    save_dir: &Path,
    report: &BenchmarkReport,
    comparisons: &[DiagramComparison],
) -> Result<()> {
    std::fs::create_dir_all(save_dir)
        .with_context(|| format!("creating {}", save_dir.display()))?;

    let json_path = save_dir.join("benchmark.json");
    let mut json = serde_json::to_string_pretty(report)?;
    json.push('\n');
    std::fs::write(&json_path, json).with_context(|| format!("writing {}", json_path.display()))?;

    let html = render_compare_html(save_dir, report, comparisons);
    let html_path = save_dir.join("compare.html");
    std::fs::write(&html_path, html).with_context(|| format!("writing {}", html_path.display()))?;

    Ok(())
}

fn render_compare_html(
    save_dir: &Path,
    report: &BenchmarkReport,
    comparisons: &[DiagramComparison],
) -> String {
    let mut out = String::with_capacity(65_536);
    emit_html_head(&mut out);
    emit_summary_section(&mut out, report);
    emit_comparison_sections(&mut out, save_dir, comparisons);
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn emit_html_head(out: &mut String) {
    out.push_str(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>graphfu Engine vs D2 Baseline Comparison</title>
<style>
  :root {
    --bg: #0f172a; --card: #1e293b; --border: #334155;
    --fg: #f1f5f9; --muted: #94a3b8; --accent: #38bdf8;
    --good: #34d399; --warn: #fbbf24; --bad: #f87171;
  }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: Inter, ui-sans-serif, system-ui, sans-serif; background: var(--bg); color: var(--fg); line-height: 1.45; }
  main { max-width: 1480px; margin: 0 auto; padding: 24px 20px 64px; }
  h1 { margin: 0 0 6px; font-size: 22px; }
  h2 { margin: 28px 0 12px; font-size: 17px; border-bottom: 1px solid var(--border); padding-bottom: 6px; }
  h3 { margin: 0; font-size: 15px; }
  .subtitle { color: var(--muted); font-size: 13px; margin-bottom: 18px; }
  .table-wrap { overflow-x: auto; background: var(--card); border: 1px solid var(--border); border-radius: 8px; margin-bottom: 16px; }
  table { width: 100%; border-collapse: collapse; font-size: 12.5px; font-variant-numeric: tabular-nums; }
  th, td { padding: 7px 10px; border-bottom: 1px solid var(--border); text-align: right; white-space: nowrap; }
  th:first-child, td:first-child { text-align: left; font-weight: 600; }
  tr.engine-row td:first-child { color: var(--accent); }
  .diagram-block { background: var(--card); border: 1px solid var(--border); border-radius: 10px; padding: 14px; margin-bottom: 18px; }
  .diagram-hdr { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; gap: 10px; margin-bottom: 10px; }
  .meta { color: var(--muted); font-size: 12px; font-family: ui-monospace, monospace; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(310px, 1fr)); gap: 12px; }
  .card { background: #0b1120; border: 1px solid var(--border); border-radius: 8px; padding: 10px; display: flex; flex-direction: column; gap: 8px; }
  .card.is-engine { border-color: var(--accent); }
  .card-top { display: flex; justify-content: space-between; align-items: center; gap: 8px; font-size: 13px; }
  .score { font-weight: 700; font-variant-numeric: tabular-nums; }
  .stats { color: var(--muted); font-size: 11.5px; font-family: ui-monospace, monospace; }
  .frame { background: #ffffff; border-radius: 6px; padding: 6px; display: flex; align-items: center; justify-content: center; height: 260px; overflow: hidden; }
  .frame img { max-width: 100%; max-height: 100%; width: auto; height: auto; object-fit: contain; display: block; }
  a { color: var(--accent); text-decoration: none; font-size: 12px; }
  a:hover { text-decoration: underline; }
</style>
</head>
<body>
<main>
  <h1>graphfu-engine vs D2 Baselines</h1>
  <div class="subtitle">Side-by-side SVG comparison and analyzer scorecards (higher score/flow/bend/grid/ar/wspc/KSM is better; lower cross/colin/edgNd/ndOv/ms is better).</div>
"#,
    );
}

fn emit_summary_section(out: &mut String, report: &BenchmarkReport) {
    for ds in &report.datasets {
        writeln!(out, "  <h2>{}</h2>", escape_html(&ds.dataset)).unwrap_or_default();
        out.push_str(
            "  <div class=\"table-wrap\"><table><thead><tr>\
            <th>engine</th><th>n</th><th>score</th><th>cross</th><th>colin</th>\
            <th>edgNd</th><th>ndOv</th><th>lblOv</th><th>flow</th><th>bend</th><th>elen</th>\
            <th>grid</th><th>ar</th><th>wspc</th><th>KSM</th><th>ms</th>\
            </tr></thead><tbody>\n",
        );
        for row in &ds.rows {
            let row_cls = if row.engine == "graphfu_engine" {
                " class=\"engine-row\""
            } else {
                ""
            };
            writeln!(
                out,
                "    <tr{row_cls}><td>{}</td><td>{}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.3}</td><td>{:.3}</td><td>{:.3}</td><td>{:.3}</td><td>{:.3}</td><td>{:.3}</td><td>{:.3}</td><td>{:.1}</td></tr>",
                escape_html(&row.engine),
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
            ).unwrap_or_default();
        }
        out.push_str("  </tbody></table></div>\n");
    }
}

fn emit_comparison_sections(out: &mut String, save_dir: &Path, comparisons: &[DiagramComparison]) {
    let mut current_suite = String::new();
    for item in comparisons {
        if item.suite != current_suite {
            current_suite.clone_from(&item.suite);
            writeln!(
                out,
                "  <h2>Side-by-Side SVGs — {}</h2>",
                escape_html(&item.suite)
            )
            .unwrap_or_default();
        }
        emit_diagram_block(out, save_dir, item);
    }
}

fn emit_diagram_block(out: &mut String, save_dir: &Path, item: &DiagramComparison) {
    writeln!(
        out,
        "  <section class=\"diagram-block\">\n    <div class=\"diagram-hdr\"><h3>{}</h3><span class=\"meta\">dir={} | {} | {:.1} ms</span></div>\n    <div class=\"grid\">",
        escape_html(&item.id),
        escape_html(&item.direction),
        escape_html(&item.engine_strategy),
        item.engine_ms,
    ).unwrap_or_default();

    emit_card(out, save_dir, &item.engine_card, true);
    for card in &item.baselines {
        if is_featured_baseline(&card.engine) {
            emit_card(out, save_dir, card, false);
        }
    }
    out.push_str("    </div>\n  </section>\n");
}

fn is_featured_baseline(engine: &str) -> bool {
    matches!(engine, "tala" | "elk_layered" | "elk" | "dagre")
}

/// Link to `file` from `save_dir`, copying it under `save_dir/baselines/<parent>/` when it lies
/// outside `save_dir`. Viewers that serve only the gallery folder (or sandbox `file://` pages)
/// refuse `../` links, so the gallery must be self-contained.
fn local_link(save_dir: &Path, file: &Path) -> String {
    let rel = relative_link_path(save_dir, file);
    if !rel.starts_with("../") {
        return rel;
    }
    let parent = file
        .parent()
        .and_then(Path::file_name)
        .map_or_else(|| "misc".into(), |n| n.to_string_lossy().into_owned());
    let Some(name) = file.file_name() else {
        return rel;
    };
    let local = Path::new("baselines").join(parent).join(name);
    let dest = save_dir.join(&local);
    let copied = dest
        .parent()
        .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        && std::fs::copy(file, &dest).is_ok();
    if copied {
        local.to_string_lossy().replace('\\', "/")
    } else {
        rel
    }
}

fn emit_card(out: &mut String, save_dir: &Path, card: &EngineCard, is_engine: bool) {
    let rel = local_link(save_dir, &card.svg_path);
    let cls = if is_engine { "card is-engine" } else { "card" };
    let r = &card.report;
    let lbl_ov = r
        .label_overlaps
        .saturating_add(r.label_edge_overlaps)
        .saturating_add(r.label_node_overlaps);
    writeln!(
        out,
        "      <div class=\"{cls}\">\n        <div class=\"card-top\"><strong>{}</strong><span class=\"score\">{:.1}</span></div>\n        <div class=\"stats\">cross={} colin={} edgNd={} ndOv={} lblOv={} | grid={:.2} bend={:.2} ar={:.2}</div>\n        <div class=\"frame\"><img src=\"{}\" alt=\"{}\" loading=\"lazy\" /></div>\n        <a href=\"{}\">{}</a>\n      </div>",
        escape_html(&card.engine),
        r.overall_score,
        r.edge_crossings,
        r.collinear_edge_overlaps,
        r.edge_node_overlaps,
        r.node_overlaps,
        lbl_ov,
        r.grid_alignment_score,
        r.bend_score,
        r.aspect_ratio_score,
        escape_html(&rel),
        escape_html(&card.engine),
        escape_html(&rel),
        escape_html(&rel),
    ).unwrap_or_default();
}

fn normalize_abs(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut stack = Vec::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(stack.last(), Some(Component::Normal(_))) {
                    let _ = stack.pop();
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                stack.push(comp);
            }
        }
    }
    stack.into_iter().collect()
}

fn relative_link_path(from_dir: &Path, to_file: &Path) -> String {
    let from = std::fs::canonicalize(from_dir).unwrap_or_else(|_| normalize_abs(from_dir));
    let to = std::fs::canonicalize(to_file).unwrap_or_else(|_| normalize_abs(to_file));
    let from_parts: Vec<Component<'_>> = from.components().collect();
    let to_parts: Vec<Component<'_>> = to.components().collect();

    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let mut rel = PathBuf::new();
    for _ in common..from_parts.len() {
        rel.push("..");
    }
    for comp in to_parts.get(common..).unwrap_or(&[]) {
        rel.push(comp.as_os_str());
    }
    rel.to_string_lossy().replace('\\', "/")
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len().saturating_add(8));
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_outside_the_gallery_are_copied_in() {
        let root = std::env::temp_dir().join(format!("gl-compare-{}", std::process::id()));
        let gallery = root.join("out");
        let svgs = root.join("examples/svgs");
        std::fs::create_dir_all(gallery.join("corpus")).unwrap();
        std::fs::create_dir_all(&svgs).unwrap();
        std::fs::write(svgs.join("0001_tala.svg"), "<svg/>").unwrap();
        std::fs::write(gallery.join("corpus/0001.svg"), "<svg/>").unwrap();

        assert_eq!(
            local_link(&gallery, &gallery.join("corpus/0001.svg")),
            "corpus/0001.svg"
        );
        let link = local_link(&gallery, &svgs.join("0001_tala.svg"));
        assert_eq!(link, "baselines/svgs/0001_tala.svg");
        assert!(gallery.join(&link).is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
