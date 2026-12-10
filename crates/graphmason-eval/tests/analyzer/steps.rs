//! Step definitions for `graphmason_eval::analyzer` BDD features.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::needless_pass_by_value,
    clippy::used_underscore_binding,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use cucumber::{given, then, when};
use graphmason_eval::analyzer::{
    AnalysisMode, AnalyzeConfig, FlowDirection, LayoutQualityReport, SvgDialect, analyze_svg_file,
    analyze_svg_str,
};
use tempfile::TempDir;

#[derive(Debug, Default, cucumber::World)]
pub struct TestWorld {
    dir: Option<TempDir>,
    last_svg: Option<String>,
    analysis_report: Option<LayoutQualityReport>,
    comparison_report: Option<LayoutQualityReport>,
    third_report: Option<LayoutQualityReport>,
    calibration: Option<graphmason_eval::analyzer::CalibrationReport>,
}

impl TestWorld {
    fn root(&self) -> &Path {
        self.dir
            .as_ref()
            .expect("temporary workspace must be initialized")
            .path()
    }
}

fn tala_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tala-layouts")
}

fn parse_dialect(raw: &str) -> SvgDialect {
    match raw.trim().to_ascii_lowercase().as_str() {
        "d2" => SvgDialect::D2,
        "graphviz" => SvgDialect::Graphviz,
        "mermaid" => SvgDialect::Mermaid,
        "graphmason" => SvgDialect::Graphmason,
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

#[given("an empty temporary workspace")]
fn empty_workspace(world: &mut TestWorld) {
    world.dir = Some(TempDir::new().unwrap());
    world.last_svg = None;
    world.analysis_report = None;
    world.comparison_report = None;
}

#[when("I analyze an external generic SVG with 4 transformed boxes and 1 edge crossing")]
fn analyze_external_crossing_svg(world: &mut TestWorld) {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300">
  <rect x="0" y="0" width="400" height="300" fill="#ffffff"/>
  <g transform="translate(40, 30)">
    <rect x="0" y="0" width="80" height="40" rx="4" fill="#eef" stroke="#336"/>
    <text x="40" y="24" text-anchor="middle">Node A</text>
  </g>
  <g transform="translate(280, 30)">
    <rect x="0" y="0" width="80" height="40" rx="4" fill="#eef" stroke="#336"/>
    <text x="40" y="24" text-anchor="middle">Node B</text>
  </g>
  <g transform="translate(40, 210)">
    <rect x="0" y="0" width="80" height="40" rx="4" fill="#eef" stroke="#336"/>
    <text x="40" y="24" text-anchor="middle">Node C</text>
  </g>
  <g transform="translate(280, 210)">
    <rect x="0" y="0" width="80" height="40" rx="4" fill="#eef" stroke="#336"/>
    <text x="40" y="24" text-anchor="middle">Node D</text>
  </g>
  <line x1="120" y1="50" x2="280" y2="50" stroke="#222" stroke-width="2"/>
  <path d="M 120 70 L 280 210" fill="none" stroke="#222" stroke-width="2"/>
  <path d="M 280 70 L 120 210" fill="none" stroke="#222" stroke-width="2"/>
  <line x1="120" y1="230" x2="280" y2="230" stroke="#222" stroke-width="2"/>
</svg>"##;
    let report = analyze_svg_str(svg, &AnalyzeConfig::default())
        .expect("external generic SVG analysis should succeed");
    world.analysis_report = Some(report);
}

#[when(
    "I compare a clean external SVG against a flawed external SVG with collinear, edge-node, and node overlaps"
)]
fn compare_clean_vs_flawed_external_svg(world: &mut TestWorld) {
    let clean_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 300">
  <rect x="0" y="0" width="500" height="300" fill="#ffffff"/>
  <rect x="30" y="40" width="80" height="40" fill="#eef" stroke="#336"/>
  <rect x="200" y="40" width="80" height="40" fill="#eef" stroke="#336"/>
  <rect x="370" y="40" width="80" height="40" fill="#eef" stroke="#336"/>
  <rect x="200" y="160" width="80" height="50" fill="#eef" stroke="#336"/>
  <line x1="110" y1="60" x2="200" y2="60" stroke="#111" stroke-width="2"/>
  <line x1="280" y1="60" x2="370" y2="60" stroke="#111" stroke-width="2"/>
  <line x1="240" y1="80" x2="240" y2="160" stroke="#111" stroke-width="2"/>
</svg>"##;

    let flawed_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 300">
  <rect x="0" y="0" width="500" height="300" fill="#ffffff"/>
  <rect x="40" y="30" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="90" y="45" width="80" height="50" fill="#efe" stroke="#363"/>
  <rect x="200" y="120" width="80" height="60" fill="#fee" stroke="#633"/>
  <rect x="360" y="120" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="40" y="210" width="70" height="40" fill="#eef" stroke="#336"/>
  <rect x="360" y="210" width="70" height="40" fill="#eef" stroke="#336"/>
  <line x1="80" y1="80" x2="360" y2="150" stroke="#111" stroke-width="2"/>
  <line x1="110" y1="230" x2="360" y2="230" stroke="#111" stroke-width="2"/>
  <line x1="150" y1="230" x2="310" y2="230" stroke="#800" stroke-width="2"/>
</svg>"##;

    let clean = analyze_svg_str(clean_svg, &AnalyzeConfig::default())
        .expect("clean external SVG analysis should succeed");
    let flawed = analyze_svg_str(flawed_svg, &AnalyzeConfig::default())
        .expect("flawed external SVG analysis should succeed");
    world.comparison_report = Some(clean);
    world.analysis_report = Some(flawed);
}

#[when("I render a crossing K3,3 digraph via Graphviz dot and analyze it in auto mode")]
fn render_and_analyze_graphviz(world: &mut TestWorld) {
    let dot_src = r"digraph G {
  a1 -> b1; a1 -> b2; a1 -> b3;
  a2 -> b1; a2 -> b2; a2 -> b3;
  a3 -> b1; a3 -> b2; a3 -> b3;
}";
    let dot_path = world.root().join("k33.dot");
    let svg_path = world.root().join("k33.svg");
    std::fs::write(&dot_path, dot_src).unwrap();
    let out = Command::new("dot")
        .args(["-Tsvg"])
        .arg(&dot_path)
        .arg("-o")
        .arg(&svg_path)
        .output()
        .expect("dot CLI should run");
    assert!(
        out.status.success(),
        "dot failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = std::fs::read_to_string(&svg_path).unwrap();
    let report = analyze_svg_file(&svg_path, &AnalyzeConfig::default())
        .expect("Graphviz auto analysis should succeed");
    world.last_svg = Some(svg);
    world.analysis_report = Some(report);
}

#[when("I analyze the same Graphviz SVG in forced generic mode")]
fn analyze_saved_graphviz_generic(world: &mut TestWorld) {
    let svg = world.last_svg.as_deref().expect("Graphviz SVG must exist");
    let report = analyze_svg_str(
        svg,
        &AnalyzeConfig {
            mode: AnalysisMode::Generic,
            ..AnalyzeConfig::default()
        },
    )
    .expect("Graphviz generic analysis should succeed");
    world.analysis_report = Some(report);
}

#[when("I analyze a Mermaid-style SVG with 4 nodes and 1 crossing")]
fn analyze_mermaid_svg(world: &mut TestWorld) {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" class="flowchart" viewBox="0 0 420 280">
  <rect x="0" y="0" width="420" height="280" fill="#ffffff"/>
  <g class="root">
    <g class="edgePaths">
      <g class="edgePath"><path class="flowchart-link" d="M 110 55 L 310 55" fill="none" stroke="#333" stroke-width="2"/></g>
      <g class="edgePath"><path class="flowchart-link" d="M 110 75 L 310 205" fill="none" stroke="#333" stroke-width="2"/></g>
      <g class="edgePath"><path class="flowchart-link" d="M 310 75 L 110 205" fill="none" stroke="#333" stroke-width="2"/></g>
      <g class="edgePath"><path class="flowchart-link" d="M 110 225 L 310 225" fill="none" stroke="#333" stroke-width="2"/></g>
    </g>
    <g class="edgeLabels"></g>
    <g class="nodes">
      <g class="node" transform="translate(70, 55)"><rect x="-40" y="-20" width="80" height="40" fill="#ececff" stroke="#9370db"/><g class="label"><text>A</text></g></g>
      <g class="node" transform="translate(350, 55)"><rect x="-40" y="-20" width="80" height="40" fill="#ececff" stroke="#9370db"/><g class="label"><text>B</text></g></g>
      <g class="node" transform="translate(70, 225)"><rect x="-40" y="-20" width="80" height="40" fill="#ececff" stroke="#9370db"/><g class="label"><text>C</text></g></g>
      <g class="node" transform="translate(350, 225)"><rect x="-40" y="-20" width="80" height="40" fill="#ececff" stroke="#9370db"/><g class="label"><text>D</text></g></g>
    </g>
  </g>
</svg>"##;
    let report = analyze_svg_str(svg, &AnalyzeConfig::default())
        .expect("Mermaid SVG analysis should succeed");
    world.analysis_report = Some(report);
}

#[when(expr = "I analyze the vendored D2 preset SVG {string} in auto mode")]
fn analyze_vendored_d2_auto(world: &mut TestWorld, rel_path: String) {
    let svg_path = tala_fixtures_dir().join(rel_path);
    let svg = std::fs::read_to_string(&svg_path).unwrap();
    let report = analyze_svg_file(&svg_path, &AnalyzeConfig::default())
        .expect("D2 auto SVG analysis should succeed");
    world.last_svg = Some(svg);
    world.analysis_report = Some(report);
}

#[when("I analyze the same D2 SVG in forced generic mode")]
fn analyze_saved_d2_generic(world: &mut TestWorld) {
    let svg = world.last_svg.as_deref().expect("D2 SVG must exist");
    let report = analyze_svg_str(
        svg,
        &AnalyzeConfig {
            mode: AnalysisMode::Generic,
            ..AnalyzeConfig::default()
        },
    )
    .expect("D2 generic SVG analysis should succeed");
    world.analysis_report = Some(report);
}

#[when("I compare a regular 4-node planar square SVG against a distorted crossing 4-node SVG")]
fn compare_planar_square_vs_distorted_crossing(world: &mut TestWorld) {
    let planar_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 400">
  <rect x="0" y="0" width="400" height="400" fill="#ffffff"/>
  <rect x="80" y="80" width="40" height="40" fill="#eef" stroke="#336"/>
  <rect x="280" y="80" width="40" height="40" fill="#eef" stroke="#336"/>
  <rect x="280" y="280" width="40" height="40" fill="#eef" stroke="#336"/>
  <rect x="80" y="280" width="40" height="40" fill="#eef" stroke="#336"/>
  <line x1="120" y1="100" x2="280" y2="100" stroke="#111" stroke-width="2"/>
  <line x1="300" y1="120" x2="300" y2="280" stroke="#111" stroke-width="2"/>
  <line x1="280" y1="300" x2="120" y2="300" stroke="#111" stroke-width="2"/>
  <line x1="100" y1="280" x2="100" y2="120" stroke="#111" stroke-width="2"/>
</svg>"##;

    let distorted_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 400">
  <rect x="0" y="0" width="400" height="400" fill="#ffffff"/>
  <rect x="30" y="30" width="24" height="24" fill="#eef" stroke="#336"/>
  <rect x="90" y="30" width="24" height="24" fill="#eef" stroke="#336"/>
  <rect x="30" y="90" width="24" height="24" fill="#eef" stroke="#336"/>
  <rect x="310" y="310" width="40" height="40" fill="#eef" stroke="#336"/>
  <line x1="54" y1="54" x2="310" y2="310" stroke="#111" stroke-width="2"/>
  <line x1="90" y1="54" x2="54" y2="90" stroke="#111" stroke-width="2"/>
  <line x1="310" y1="330" x2="54" y2="102" stroke="#111" stroke-width="2"/>
  <line x1="90" y1="42" x2="54" y2="42" stroke="#111" stroke-width="2"/>
</svg>"##;

    let planar = analyze_svg_str(planar_svg, &AnalyzeConfig::default())
        .expect("planar square SVG analysis should succeed");
    let distorted = analyze_svg_str(distorted_svg, &AnalyzeConfig::default())
        .expect("distorted crossing SVG analysis should succeed");
    world.comparison_report = Some(planar);
    world.analysis_report = Some(distorted);
}

#[then(expr = "the report dialect is {string}")]
fn assert_report_dialect(world: &mut TestWorld, expected: String) {
    let report = world.analysis_report.as_ref().expect("report must exist");
    assert_eq!(report.dialect, parse_dialect(&expected));
}

#[then(expr = "the report dialect is {string} and mode is {string}")]
fn assert_report_dialect_and_mode(world: &mut TestWorld, dialect: String, mode: String) {
    let report = world.analysis_report.as_ref().expect("report must exist");
    assert_eq!(report.dialect, parse_dialect(&dialect));
    assert_eq!(report.mode_used, mode.parse::<AnalysisMode>().unwrap());
}

#[then(expr = "the report detects {int} nodes, {int} edges, and {int} edge crossing")]
fn assert_exact_counts(world: &mut TestWorld, nodes: usize, edges: usize, crossings: usize) {
    let report = world.analysis_report.as_ref().expect("report must exist");
    assert_eq!(report.detected_nodes, nodes, "{report:?}");
    assert_eq!(report.detected_edges, edges, "{report:?}");
    assert_eq!(report.edge_crossings, crossings, "{report:?}");
}

#[then(expr = "the report detects {int} node overlaps and {int} edge-node overlaps")]
fn assert_zero_overlaps(world: &mut TestWorld, node_ov: usize, edge_node_ov: usize) {
    let report = world.analysis_report.as_ref().expect("report must exist");
    assert_eq!(report.node_overlaps, node_ov, "{report:?}");
    assert_eq!(report.edge_node_overlaps, edge_node_ov, "{report:?}");
}

#[then(
    expr = "the flawed report detects at least {int} collinear edge overlap, {int} edge-node overlap, and {int} node overlap"
)]
fn assert_flawed_overlaps(
    world: &mut TestWorld,
    min_collinear: usize,
    min_edge_node: usize,
    min_node: usize,
) {
    let report = world
        .analysis_report
        .as_ref()
        .expect("flawed report must exist");
    assert!(
        report.collinear_edge_overlaps >= min_collinear,
        "{report:?}"
    );
    assert!(report.edge_node_overlaps >= min_edge_node, "{report:?}");
    assert!(report.node_overlaps >= min_node, "{report:?}");
}

#[then("the flawed overall score is strictly lower than the clean overall score")]
fn assert_flawed_score_lower(world: &mut TestWorld) {
    let flawed = world.analysis_report.as_ref().unwrap();
    let clean = world.comparison_report.as_ref().unwrap();
    assert!(
        flawed.overall_score < clean.overall_score,
        "expected flawed score {} < clean score {}",
        flawed.overall_score,
        clean.overall_score
    );
}

#[then(expr = "the report detects {int} nodes, {int} edges, and at least {int} edge crossing")]
fn assert_exact_graph_min_crossings(
    world: &mut TestWorld,
    nodes: usize,
    edges: usize,
    min_crossings: usize,
) {
    let report = world.analysis_report.as_ref().unwrap();
    assert_eq!(report.detected_nodes, nodes, "{report:?}");
    assert_eq!(report.detected_edges, edges, "{report:?}");
    assert!(report.edge_crossings >= min_crossings, "{report:?}");
}

#[then(expr = "the report detects at least {int} nodes, {int} edges, and {int} edge crossing")]
fn assert_min_graph_counts(
    world: &mut TestWorld,
    min_nodes: usize,
    min_edges: usize,
    min_crossings: usize,
) {
    let report = world.analysis_report.as_ref().unwrap();
    assert!(report.detected_nodes >= min_nodes, "{report:?}");
    assert!(report.detected_edges >= min_edges, "{report:?}");
    assert!(report.edge_crossings >= min_crossings, "{report:?}");
}

#[then(expr = "the report detects nodes and edges with an overall score between {int} and {int}")]
fn assert_valid_score_and_elements(world: &mut TestWorld, lo: u32, hi: u32) {
    let report = world.analysis_report.as_ref().unwrap();
    assert!(report.detected_nodes >= 1, "{report:?}");
    assert!(report.detected_edges >= 1, "{report:?}");
    assert!(
        report.overall_score >= f64::from(lo) && report.overall_score <= f64::from(hi),
        "score {} out of [{lo}, {hi}]",
        report.overall_score
    );
}

#[then("the report includes normalized GEG metrics between 0 and 1")]
fn assert_geg_metrics_in_unit_interval(world: &mut TestWorld) {
    let report = world.analysis_report.as_ref().unwrap();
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

#[then(
    "the report includes normalized GEG metrics between 0 and 1 with edge_crossings_score below 1.0"
)]
fn assert_geg_metrics_and_crossings_penalty(world: &mut TestWorld) {
    assert_geg_metrics_in_unit_interval(world);
    let report = world.analysis_report.as_ref().unwrap();
    assert!(
        report.edge_crossings_score < 1.0,
        "expected edge_crossings_score < 1.0, got {}",
        report.edge_crossings_score
    );
}

#[then("the planar square achieves near-1.0 KSM, ELD, NU, NP, EC and NR around 0.707")]
fn assert_planar_square_geg(world: &mut TestWorld) {
    let planar = world.comparison_report.as_ref().unwrap();
    assert_eq!(planar.detected_nodes, 4, "{planar:?}");
    assert_eq!(planar.detected_edges, 4, "{planar:?}");
    assert!(planar.kruskal_stress >= 0.999, "{planar:?}");
    assert!(planar.edge_length_deviation >= 0.999, "{planar:?}");
    assert!(
        (planar.node_resolution - std::f64::consts::FRAC_1_SQRT_2).abs() < 0.01,
        "{planar:?}"
    );
    assert!(planar.node_uniformity >= 0.999, "{planar:?}");
    assert!(planar.neighborhood_preservation >= 0.999, "{planar:?}");
    assert!(planar.edge_crossings_score >= 0.999, "{planar:?}");
}

#[then(
    "all 6 GEG metrics on the distorted crossing SVG are strictly lower than on the planar square"
)]
fn assert_distorted_lower_on_all_geg(world: &mut TestWorld) {
    let planar = world.comparison_report.as_ref().unwrap();
    let distorted = world.analysis_report.as_ref().unwrap();
    assert!(distorted.kruskal_stress < planar.kruskal_stress);
    assert!(distorted.edge_length_deviation < planar.edge_length_deviation);
    assert!(distorted.node_resolution < planar.node_resolution);
    assert!(distorted.node_uniformity < planar.node_uniformity);
    assert!(distorted.neighborhood_preservation < planar.neighborhood_preservation);
    assert!(distorted.edge_crossings_score < planar.edge_crossings_score);
}

#[when(
    expr = "I compare a forward left-to-right DAG against a reversed DAG and a symmetric cycle under expected direction {string}"
)]
fn compare_flow_consistency_svgs(world: &mut TestWorld, dir_str: String) {
    let dir: FlowDirection = dir_str.parse().unwrap();
    let cfg = AnalyzeConfig {
        mode: AnalysisMode::Auto,
        expected_direction: Some(dir),
        target_aspect_ratio: None,
        ..AnalyzeConfig::default()
    };

    // Forward DAG: A -> B -> C -> D left-to-right with right-pointing triangle arrowheads.
    let forward_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 220">
  <rect x="0" y="0" width="600" height="220" fill="#ffffff"/>
  <rect x="20" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="170" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="320" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="470" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <line x1="100" y1="110" x2="162" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="162,105 170,110 162,115" fill="#111"/>
  <line x1="250" y1="110" x2="312" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="312,105 320,110 312,115" fill="#111"/>
  <line x1="400" y1="110" x2="462" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="462,105 470,110 462,115" fill="#111"/>
</svg>"##;

    // Exact same node geometry, reversed directed edges D -> C -> B -> A (arrowheads at left ends).
    let reversed_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 220">
  <rect x="0" y="0" width="600" height="220" fill="#ffffff"/>
  <rect x="20" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="170" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="320" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="470" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <line x1="170" y1="110" x2="108" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="108,105 100,110 108,115" fill="#111"/>
  <line x1="320" y1="110" x2="258" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="258,105 250,110 258,115" fill="#111"/>
  <line x1="470" y1="110" x2="408" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="408,105 400,110 408,115" fill="#111"/>
</svg>"##;

    // Symmetric 2-cycle A <-> B (undirected / cyclic -> dag_likeness ~ 0).
    let cycle_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 360 220">
  <rect x="0" y="0" width="360" height="220" fill="#ffffff"/>
  <rect x="40" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="240" y="80" width="80" height="60" fill="#eef" stroke="#336"/>
  <line x1="120" y1="95" x2="232" y2="95" stroke="#111" stroke-width="2"/>
  <polygon points="232,90 240,95 232,100" fill="#111"/>
  <line x1="240" y1="125" x2="128" y2="125" stroke="#111" stroke-width="2"/>
  <polygon points="128,120 120,125 128,130" fill="#111"/>
</svg>"##;

    world.comparison_report = Some(analyze_svg_str(forward_svg, &cfg).unwrap());
    world.analysis_report = Some(analyze_svg_str(reversed_svg, &cfg).unwrap());
    world.third_report = Some(analyze_svg_str(cycle_svg, &cfg).unwrap());
}

#[then(
    "the forward DAG achieves dag_likeness >= 0.99, raw_flow_consistency >= 0.99, and directed_flow_consistency >= 0.99"
)]
fn assert_forward_dag_metrics(world: &mut TestWorld) {
    let fwd = world.comparison_report.as_ref().unwrap();
    assert!(fwd.dag_likeness >= 0.99, "{fwd:?}");
    assert!(fwd.raw_flow_consistency >= 0.99, "{fwd:?}");
    assert!(fwd.directed_flow_consistency >= 0.99, "{fwd:?}");
}

#[then(
    "the reversed DAG has raw_flow_consistency <= 0.01 and lower overall_score than the forward DAG"
)]
fn assert_reversed_dag_penalized(world: &mut TestWorld) {
    let fwd = world.comparison_report.as_ref().unwrap();
    let rev = world.analysis_report.as_ref().unwrap();
    assert!(rev.raw_flow_consistency <= 0.01, "{rev:?}");
    assert!(
        rev.overall_score < fwd.overall_score,
        "expected rev {} < fwd {}",
        rev.overall_score,
        fwd.overall_score
    );
}

#[then("the symmetric cycle has dag_likeness <= 0.01 and directed_flow_consistency >= 0.99")]
fn assert_symmetric_cycle_not_penalized(world: &mut TestWorld) {
    let cyc = world.third_report.as_ref().unwrap();
    assert!(cyc.dag_likeness <= 0.01, "{cyc:?}");
    assert!(cyc.directed_flow_consistency >= 0.99, "{cyc:?}");
}

#[when("I compare a straight compact 3-node SVG against a multi-bend detouring 3-node SVG")]
fn compare_straight_vs_detouring(world: &mut TestWorld) {
    let straight_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 460 200">
  <rect x="0" y="0" width="460" height="200" fill="#ffffff"/>
  <rect x="30" y="70" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="190" y="70" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="350" y="70" width="80" height="60" fill="#eef" stroke="#336"/>
  <line x1="110" y1="100" x2="190" y2="100" stroke="#111" stroke-width="2"/>
  <line x1="270" y1="100" x2="350" y2="100" stroke="#111" stroke-width="2"/>
</svg>"##;

    let detour_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 460 320">
  <rect x="0" y="0" width="460" height="320" fill="#ffffff"/>
  <rect x="30" y="130" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="190" y="130" width="80" height="60" fill="#eef" stroke="#336"/>
  <rect x="350" y="130" width="80" height="60" fill="#eef" stroke="#336"/>
  <path d="M 110 160 L 140 160 L 140 30 L 165 30 L 165 280 L 180 280 L 180 160 L 190 160" fill="none" stroke="#111" stroke-width="2"/>
  <path d="M 270 160 L 300 160 L 300 30 L 325 30 L 325 280 L 340 280 L 340 160 L 350 160" fill="none" stroke="#111" stroke-width="2"/>
</svg>"##;

    world.comparison_report =
        Some(analyze_svg_str(straight_svg, &AnalyzeConfig::default()).unwrap());
    world.analysis_report = Some(analyze_svg_str(detour_svg, &AnalyzeConfig::default()).unwrap());
}

#[then(
    "the straight layout achieves strictly higher bend_score, edge_length_score, and overall_score"
)]
fn assert_straight_beats_detour(world: &mut TestWorld) {
    let straight = world.comparison_report.as_ref().unwrap();
    let detour = world.analysis_report.as_ref().unwrap();
    assert!(
        straight.bend_score > detour.bend_score,
        "{straight:?} vs {detour:?}"
    );
    assert!(
        straight.edge_length_score > detour.edge_length_score,
        "{straight:?} vs {detour:?}"
    );
    assert!(straight.overall_score > detour.overall_score);
}

#[when("I compare a 2x2 aligned grid SVG against a 4-node diagonally scattered SVG")]
fn compare_grid_vs_scattered(world: &mut TestWorld) {
    let grid_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 360 280">
  <rect x="0" y="0" width="360" height="280" fill="#ffffff"/>
  <rect x="40" y="40" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="240" y="40" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="40" y="190" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="240" y="190" width="80" height="50" fill="#eef" stroke="#336"/>
  <line x1="120" y1="65" x2="240" y2="65" stroke="#111" stroke-width="2"/>
  <line x1="80" y1="90" x2="80" y2="190" stroke="#111" stroke-width="2"/>
  <line x1="120" y1="215" x2="240" y2="215" stroke="#111" stroke-width="2"/>
</svg>"##;

    let scattered_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 380">
  <rect x="0" y="0" width="480" height="380" fill="#ffffff"/>
  <rect x="20" y="20" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="130" y="95" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="245" y="185" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="370" y="295" width="80" height="50" fill="#eef" stroke="#336"/>
  <line x1="100" y1="45" x2="130" y2="120" stroke="#111" stroke-width="2"/>
  <line x1="210" y1="120" x2="245" y2="210" stroke="#111" stroke-width="2"/>
  <line x1="325" y1="210" x2="370" y2="320" stroke="#111" stroke-width="2"/>
</svg>"##;

    world.comparison_report = Some(analyze_svg_str(grid_svg, &AnalyzeConfig::default()).unwrap());
    world.analysis_report =
        Some(analyze_svg_str(scattered_svg, &AnalyzeConfig::default()).unwrap());
}

#[then(
    "the aligned grid has 2 distinct X tracks, 2 distinct Y tracks, and grid_alignment_score >= 0.99"
)]
fn assert_aligned_grid_tracks(world: &mut TestWorld) {
    let grid = world.comparison_report.as_ref().unwrap();
    assert_eq!(grid.distinct_x_tracks, 2, "{grid:?}");
    assert_eq!(grid.distinct_y_tracks, 2, "{grid:?}");
    assert!(grid.grid_alignment_score >= 0.99, "{grid:?}");
}

#[then(
    "the scattered layout has 4 distinct X tracks, 4 distinct Y tracks, grid_alignment_score <= 0.01, and lower overall_score"
)]
fn assert_scattered_grid_penalized(world: &mut TestWorld) {
    let grid = world.comparison_report.as_ref().unwrap();
    let scattered = world.analysis_report.as_ref().unwrap();
    assert_eq!(scattered.distinct_x_tracks, 4, "{scattered:?}");
    assert_eq!(scattered.distinct_y_tracks, 4, "{scattered:?}");
    assert!(scattered.grid_alignment_score <= 0.01, "{scattered:?}");
    assert!(scattered.overall_score < grid.overall_score);
}

#[when(
    expr = "I compare a compact 4:3 layout against a 6:1 skinny strip and a sparse L-shaped layout with target aspect ratio {float}"
)]
fn compare_aspect_and_whitespace(world: &mut TestWorld, target_ar: f64) {
    let cfg = AnalyzeConfig {
        mode: AnalysisMode::Auto,
        expected_direction: None,
        target_aspect_ratio: Some(target_ar),
        ..AnalyzeConfig::default()
    };

    let compact_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300">
  <rect x="0" y="0" width="400" height="300" fill="#ffffff"/>
  <rect x="30" y="30" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="250" y="30" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="30" y="190" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="250" y="190" width="120" height="80" fill="#eef" stroke="#336"/>
  <line x1="150" y1="70" x2="250" y2="70" stroke="#111" stroke-width="2"/>
  <line x1="90" y1="110" x2="90" y2="190" stroke="#111" stroke-width="2"/>
  <line x1="150" y1="230" x2="250" y2="230" stroke="#111" stroke-width="2"/>
</svg>"##;

    let skinny_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 200">
  <rect x="0" y="0" width="1200" height="200" fill="#ffffff"/>
  <rect x="30" y="60" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="370" y="60" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="710" y="60" width="120" height="80" fill="#eef" stroke="#336"/>
  <rect x="1050" y="60" width="120" height="80" fill="#eef" stroke="#336"/>
  <line x1="150" y1="100" x2="370" y2="100" stroke="#111" stroke-width="2"/>
  <line x1="490" y1="100" x2="710" y2="100" stroke="#111" stroke-width="2"/>
  <line x1="830" y1="100" x2="1050" y2="100" stroke="#111" stroke-width="2"/>
</svg>"##;

    let sparse_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 900">
  <rect x="0" y="0" width="1200" height="900" fill="#ffffff"/>
  <rect x="20" y="20" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="140" y="20" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="20" y="830" width="80" height="50" fill="#eef" stroke="#336"/>
  <rect x="1100" y="830" width="80" height="50" fill="#eef" stroke="#336"/>
  <line x1="100" y1="45" x2="140" y2="45" stroke="#111" stroke-width="2"/>
  <line x1="60" y1="70" x2="60" y2="830" stroke="#111" stroke-width="2"/>
  <line x1="100" y1="855" x2="1100" y2="855" stroke="#111" stroke-width="2"/>
</svg>"##;

    world.comparison_report = Some(analyze_svg_str(compact_svg, &cfg).unwrap());
    world.analysis_report = Some(analyze_svg_str(skinny_svg, &cfg).unwrap());
    world.third_report = Some(analyze_svg_str(sparse_svg, &cfg).unwrap());
}

#[then(
    "the compact layout has strictly lower aspect_ratio_error, higher aspect_ratio_score, and higher overall_score than the skinny strip"
)]
fn assert_compact_beats_skinny(world: &mut TestWorld) {
    let compact = world.comparison_report.as_ref().unwrap();
    let skinny = world.analysis_report.as_ref().unwrap();
    assert!(
        compact.aspect_ratio_error < skinny.aspect_ratio_error,
        "{compact:?} vs {skinny:?}"
    );
    assert!(compact.aspect_ratio_score > skinny.aspect_ratio_score);
    assert!(compact.overall_score > skinny.overall_score);
}

#[then(
    "the compact layout has strictly lower wasted_whitespace_ratio, higher whitespace_efficiency, and higher overall_score than the sparse layout"
)]
fn assert_compact_beats_sparse(world: &mut TestWorld) {
    let compact = world.comparison_report.as_ref().unwrap();
    let sparse = world.third_report.as_ref().unwrap();
    assert!(
        compact.wasted_whitespace_ratio < sparse.wasted_whitespace_ratio,
        "{compact:?} vs {sparse:?}"
    );
    assert!(compact.whitespace_efficiency > sparse.whitespace_efficiency);
    assert!(compact.overall_score > sparse.overall_score);
}

#[when(
    "I analyze a native Graphmason SVG with 1 container, 2 nodes, and 1 directed orthogonal edge in auto mode"
)]
fn analyze_native_graphmason_auto(world: &mut TestWorld) {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 460 220">
  <rect x="0" y="0" width="460" height="220" fill="#ffffff"/>
  <g data-container-id="vpc">
    <rect x="20" y="20" width="420" height="180" rx="8" fill="#f8fafc" stroke="#64748b" stroke-width="2"/>
    <text x="36" y="42">VPC</text>
  </g>
  <g data-node-id="vpc.api">
    <rect x="50" y="80" width="110" height="60" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="105" y="114">API</text>
  </g>
  <g data-node-id="vpc.db">
    <rect x="290" y="80" width="110" height="60" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="345" y="114">DB</text>
  </g>
  <g data-edge-id="e0" data-edge-src="vpc.api" data-edge-dst="vpc.db" data-edge-directed="true">
    <path d="M 160 110 L 290 110" fill="none" stroke="#334155" stroke-width="2"/>
    <polygon points="282,105 290,110 282,115" fill="#334155"/>
  </g>
</svg>"##;
    world.last_svg = Some(svg.to_owned());
    world.analysis_report = Some(analyze_svg_str(svg, &AnalyzeConfig::default()).unwrap());
}

#[when("I analyze the same native Graphmason SVG in forced generic mode")]
fn analyze_native_graphmason_generic(world: &mut TestWorld) {
    let svg = world.last_svg.as_deref().unwrap();
    world.analysis_report = Some(
        analyze_svg_str(
            svg,
            &AnalyzeConfig {
                mode: AnalysisMode::Generic,
                expected_direction: None,
                target_aspect_ratio: None,
                ..AnalyzeConfig::default()
            },
        )
        .unwrap(),
    );
}

#[then(
    expr = "the report detects {int} leaf nodes, {int} container, and {int} edge with overall_score >= {float}"
)]
fn assert_leaf_container_edge_and_min_score(
    world: &mut TestWorld,
    leaves: usize,
    containers: usize,
    edges: usize,
    min_score: f64,
) {
    let report = world.analysis_report.as_ref().unwrap();
    assert_eq!(report.detected_nodes, leaves, "{report:?}");
    assert_eq!(report.detected_containers, containers, "{report:?}");
    assert_eq!(report.detected_edges, edges, "{report:?}");
    assert!(report.overall_score >= min_score, "{report:?}");
}

#[then(expr = "the report detects {int} leaf nodes, {int} container, and {int} edge")]
fn assert_leaf_container_edge(
    world: &mut TestWorld,
    leaves: usize,
    containers: usize,
    edges: usize,
) {
    let report = world.analysis_report.as_ref().unwrap();
    assert_eq!(report.detected_nodes, leaves, "{report:?}");
    assert_eq!(report.detected_containers, containers, "{report:?}");
    assert_eq!(report.detected_edges, edges, "{report:?}");
}

#[when(
    "I analyze a valid parent-exit SVG alongside an unrelated-container-intrusion SVG and an own-endpoint-cut-through SVG"
)]
fn analyze_container_and_endpoint_intrusions(world: &mut TestWorld) {
    let valid_exit = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 520 260">
  <rect x="0" y="0" width="520" height="260" fill="#ffffff"/>
  <g data-container-id="c_outer">
    <rect x="20" y="20" width="220" height="220" rx="8" fill="#f8fafc" stroke="#64748b" stroke-width="2"/>
    <text x="34" y="42">Outer</text>
  </g>
  <g data-node-id="c_outer.a">
    <rect x="70" y="95" width="110" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="125" y="124" text-anchor="middle">Source A</text>
  </g>
  <g data-node-id="b">
    <rect x="340" y="95" width="110" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="395" y="124" text-anchor="middle">Target B</text>
  </g>
  <g data-edge-id="e0" data-edge-src="c_outer.a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 180 120 L 340 120" fill="none" stroke="#334155" stroke-width="2"/>
  </g>
</svg>"##;

    let container_intrusion = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 640 260">
  <rect x="0" y="0" width="640" height="260" fill="#ffffff"/>
  <g data-container-id="middle">
    <rect x="210" y="30" width="200" height="200" rx="8" fill="#f8fafc" stroke="#64748b" stroke-width="2"/>
    <text x="224" y="52">Middle</text>
  </g>
  <g data-node-id="middle.inner">
    <rect x="255" y="160" width="110" height="44" rx="6" fill="#e2e8f0" stroke="#475569" stroke-width="2"/>
    <text x="310" y="186" text-anchor="middle">Inner</text>
  </g>
  <g data-node-id="left">
    <rect x="30" y="95" width="110" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="85" y="124" text-anchor="middle">Left</text>
  </g>
  <g data-node-id="right">
    <rect x="490" y="95" width="110" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="545" y="124" text-anchor="middle">Right</text>
  </g>
  <g data-edge-id="e0" data-edge-src="left" data-edge-dst="right" data-edge-directed="true">
    <path d="M 140 120 L 490 120" fill="none" stroke="#334155" stroke-width="2"/>
  </g>
</svg>"##;

    let own_cut_through = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 420 260">
  <rect x="0" y="0" width="420" height="260" fill="#ffffff"/>
  <g data-node-id="a">
    <rect x="40" y="70" width="120" height="80" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="100" y="114" text-anchor="middle">Node A</text>
  </g>
  <g data-node-id="b">
    <rect x="270" y="130" width="110" height="60" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="325" y="164" text-anchor="middle">Node B</text>
  </g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 100 70 L 100 160 L 270 160" fill="none" stroke="#334155" stroke-width="2"/>
  </g>
</svg>"##;

    world.comparison_report = Some(analyze_svg_str(valid_exit, &AnalyzeConfig::default()).unwrap());
    world.analysis_report =
        Some(analyze_svg_str(container_intrusion, &AnalyzeConfig::default()).unwrap());
    world.third_report = Some(analyze_svg_str(own_cut_through, &AnalyzeConfig::default()).unwrap());
}

#[then(
    "the valid parent-exit SVG reports 0 edge-node overlaps and scores higher than both flawed SVGs"
)]
fn assert_valid_parent_exit(world: &mut TestWorld) {
    let valid = world.comparison_report.as_ref().unwrap();
    let intrude = world.analysis_report.as_ref().unwrap();
    let cut = world.third_report.as_ref().unwrap();
    assert_eq!(valid.edge_node_overlaps, 0, "{valid:?}");
    assert!(
        valid.overall_score > intrude.overall_score,
        "{valid:?} vs {intrude:?}"
    );
    assert!(
        valid.overall_score > cut.overall_score,
        "{valid:?} vs {cut:?}"
    );
}

#[then(
    "both the container-intrusion SVG and the own-endpoint-cut-through SVG report at least 1 edge-node overlap"
)]
fn assert_both_intrusions_caught(world: &mut TestWorld) {
    let intrude = world.analysis_report.as_ref().unwrap();
    let cut = world.third_report.as_ref().unwrap();
    assert!(intrude.edge_node_overlaps >= 1, "{intrude:?}");
    assert!(cut.edge_node_overlaps >= 1, "{cut:?}");
}

#[when(
    "I compare a clean offset-label SVG against a label-defect SVG with unmasked edge, node-colliding, and overflowing labels"
)]
fn compare_label_defects(world: &mut TestWorld) {
    let clean_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 460 220">
  <rect x="0" y="0" width="460" height="220" fill="#ffffff"/>
  <g data-node-id="a">
    <rect x="40" y="80" width="120" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="100" y="109" text-anchor="middle" font-size="13">Alpha</text>
  </g>
  <g data-node-id="b">
    <rect x="300" y="80" width="120" height="50" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="360" y="109" text-anchor="middle" font-size="13">Beta</text>
  </g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 160 105 L 300 105" fill="none" stroke="#334155" stroke-width="2"/>
    <g data-label-owner-edge="e0">
      <text x="230" y="92" text-anchor="middle" font-size="12" paint-order="stroke" stroke="#ffffff" stroke-width="4">clean call</text>
    </g>
  </g>
</svg>"##;

    let flawed_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 460 220">
  <rect x="0" y="0" width="460" height="220" fill="#ffffff"/>
  <g data-node-id="a">
    <rect x="40" y="80" width="80" height="44" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="80" y="106" text-anchor="middle" font-size="14">Extremely Long Truncated Label</text>
  </g>
  <g data-node-id="b">
    <rect x="300" y="80" width="110" height="44" rx="6" fill="#dbeafe" stroke="#1d4ed8" stroke-width="2"/>
    <text x="355" y="106" text-anchor="middle" font-size="13">Beta</text>
  </g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 120 102 L 300 102" fill="none" stroke="#334155" stroke-width="2"/>
    <g data-label-owner-edge="e0">
      <text x="295" y="106" text-anchor="middle" font-size="12">colliding label</text>
    </g>
  </g>
</svg>"##;

    world.comparison_report = Some(analyze_svg_str(clean_svg, &AnalyzeConfig::default()).unwrap());
    world.analysis_report = Some(analyze_svg_str(flawed_svg, &AnalyzeConfig::default()).unwrap());
}

#[then("the clean offset-label SVG reports 0 label-edge overlaps and 0 label-node overlaps")]
fn assert_clean_labels(world: &mut TestWorld) {
    let clean = world.comparison_report.as_ref().unwrap();
    assert_eq!(clean.label_edge_overlaps, 0, "{clean:?}");
    assert_eq!(clean.label_node_overlaps, 0, "{clean:?}");
}

#[then(
    "the label-defect SVG reports positive label-edge and label-node overlaps with lower overall_score"
)]
fn assert_flawed_labels(world: &mut TestWorld) {
    let clean = world.comparison_report.as_ref().unwrap();
    let flawed = world.analysis_report.as_ref().unwrap();
    assert!(flawed.label_edge_overlaps > 0, "{flawed:?}");
    assert!(flawed.label_node_overlaps > 0, "{flawed:?}");
    assert!(
        flawed.overall_score < clean.overall_score,
        "{flawed:?} vs {clean:?}"
    );
}

#[when(
    expr = "I compare vendored {string} against a flawed fulcro-style layout with container intrusions and label overlaps"
)]
fn compare_fulcro_vs_flawed_fulcro(world: &mut TestWorld, rel_svg: String) {
    let path = tala_fixtures_dir().join(rel_svg);
    world.comparison_report = Some(analyze_svg_file(&path, &AnalyzeConfig::default()).unwrap());

    let flawed_fulcro = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 900 540">
  <rect x="0" y="0" width="900" height="540" fill="#ffffff"/>
  <g data-container-id="attributes">
    <rect x="24" y="24" width="260" height="220" rx="12" fill="#e8f4f8" stroke="#2980b9" stroke-width="1.5"/>
    <text x="36" y="44" font-size="13">Attributes</text>
  </g>
  <g data-container-id="resolvers">
    <rect x="340" y="24" width="220" height="220" rx="12" fill="#e8f8f5" stroke="#1abc9c" stroke-width="1.5"/>
    <text x="352" y="44" font-size="13">Resolvers</text>
  </g>
  <g data-container-id="reports">
    <rect x="640" y="280" width="220" height="180" rx="12" fill="#eaf2f8" stroke="#2471a3" stroke-width="1.5"/>
    <text x="652" y="300" font-size="13">Reports</text>
  </g>
  <g data-node-id="attributes.core">
    <rect x="44" y="80" width="120" height="44" rx="6" fill="#d4edda" stroke="#334155" stroke-width="1.5"/>
    <text x="104" y="106" text-anchor="middle" font-size="13">Core</text>
  </g>
  <g data-node-id="resolvers.pathom">
    <rect x="390" y="110" width="120" height="44" rx="6" fill="#abebc6" stroke="#334155" stroke-width="1.5"/>
    <text x="450" y="136" text-anchor="middle" font-size="13">Pathom EQL Graph</text>
  </g>
  <g data-node-id="reports.ui">
    <rect x="690" y="340" width="120" height="44" rx="6" fill="#d6eaf8" stroke="#334155" stroke-width="1.5"/>
    <text x="750" y="366" text-anchor="middle" font-size="13">UI</text>
  </g>
  <g data-edge-id="e0" data-edge-src="attributes" data-edge-dst="reports" data-edge-directed="true">
    <path d="M 284 132 L 450 132 L 450 362 L 640 362" fill="none" stroke="#2471a3" stroke-width="2"/>
    <g data-label-owner-edge="e0">
      <text x="450" y="136" text-anchor="middle" font-size="12">ro/ keys</text>
    </g>
  </g>
  <g data-edge-id="e1" data-edge-src="attributes" data-edge-dst="resolvers" data-edge-directed="true">
    <path d="M 284 190 L 340 190" fill="none" stroke="#1abc9c" stroke-width="2"/>
    <g data-label-owner-edge="e1">
      <text x="312" y="194" text-anchor="middle" font-size="12">schema metadata</text>
    </g>
  </g>
</svg>"##;

    world.analysis_report =
        Some(analyze_svg_str(flawed_fulcro, &AnalyzeConfig::default()).unwrap());
}

#[then(
    expr = "the flawed fulcro-style SVG reports positive edge-node and label overlaps and scores strictly below vendored {string}"
)]
fn assert_flawed_fulcro_penalized(world: &mut TestWorld, _rel: String) {
    let baseline = world.comparison_report.as_ref().unwrap();
    let flawed = world.analysis_report.as_ref().unwrap();
    assert!(flawed.edge_node_overlaps > 0, "{flawed:?}");
    assert!(
        flawed.label_edge_overlaps > 0 && flawed.label_node_overlaps > 0,
        "{flawed:?}"
    );
    assert!(
        flawed.overall_score < baseline.overall_score,
        "{flawed:?} vs {baseline:?}"
    );
}

// ---------------------------------------------------------------------------
// Line hops & compactness
// ---------------------------------------------------------------------------

fn node_rect(id: &str, x: f64, y: f64, w: f64, h: f64) -> String {
    format!(
        r##"<g data-node-id="{id}"><rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#fff" stroke="#333"/></g>"##
    )
}

fn edge_path(id: &str, src: &str, dst: &str, d: &str) -> String {
    format!(
        r##"<g data-edge-id="{id}" data-edge-src="{src}" data-edge-dst="{dst}" data-edge-directed="true"><path d="{d}" fill="none" stroke="#333" stroke-width="1.6"/></g>"##
    )
}

/// Horizontal `a -> b` crossed by vertical `c -> d`; `horizontal_d` lets callers add a hop.
fn crossing_svg(horizontal_d: &str, vertical_d: &str, vertical_end_y: f64) -> String {
    let nodes = [
        node_rect("a", 0.0, 90.0, 20.0, 20.0),
        node_rect("b", 180.0, 90.0, 20.0, 20.0),
        node_rect("c", 90.0, 0.0, 20.0, 20.0),
        node_rect("d", 90.0, vertical_end_y, 20.0, 20.0),
    ]
    .concat();
    let edges = [
        edge_path("ab", "a", "b", horizontal_d),
        edge_path("cd", "c", "d", vertical_d),
    ]
    .concat();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200" width="200" height="200"><rect width="200" height="200" fill="#fff"/>{nodes}{edges}</svg>"##
    )
}

#[when(
    "I compare a plain two-edge crossing SVG against the same crossing drawn with a line hop and an uncrossed SVG"
)]
fn compare_hop_crossing(world: &mut TestWorld) {
    let cfg = AnalyzeConfig::default();
    let plain = crossing_svg("M 20 100 L 180 100", "M 100 20 L 100 180", 180.0);
    let hop = crossing_svg(
        "M 20 100 L 95 100 A 5 5 0 0 1 105 100 L 180 100",
        "M 100 20 L 100 180",
        180.0,
    );
    let uncrossed = crossing_svg("M 20 100 L 180 100", "M 100 20 L 100 80", 80.0);
    world.analysis_report = Some(analyze_svg_str(&plain, &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_str(&hop, &cfg).unwrap());
    world.third_report = Some(analyze_svg_str(&uncrossed, &cfg).unwrap());
}

#[then(
    "the hop SVG reports 0 edge crossings and 1 edge hop while the plain SVG reports 1 edge crossing and 0 edge hops"
)]
fn assert_hop_counts(world: &mut TestWorld) {
    let plain = world.analysis_report.as_ref().unwrap();
    let hop = world.comparison_report.as_ref().unwrap();
    assert_eq!((hop.edge_crossings, hop.edge_hops), (0, 1), "{hop:?}");
    assert_eq!((plain.edge_crossings, plain.edge_hops), (1, 0), "{plain:?}");
}

#[then(
    "the hop SVG has the same bend count, orthogonality, and total edge length as the plain SVG"
)]
fn assert_hop_geometry_neutral(world: &mut TestWorld) {
    let plain = world.analysis_report.as_ref().unwrap();
    let hop = world.comparison_report.as_ref().unwrap();
    assert_eq!(hop.total_edge_bends, plain.total_edge_bends);
    assert!((hop.orthogonality_ratio - plain.orthogonality_ratio).abs() < 1e-6);
    assert!(
        (hop.total_edge_length - plain.total_edge_length).abs() < 0.5,
        "hop length {} vs plain {}",
        hop.total_edge_length,
        plain.total_edge_length
    );
}

#[then("the overall_score ordering is uncrossed >= hop > plain")]
fn assert_hop_score_ordering(world: &mut TestWorld) {
    let plain = world.analysis_report.as_ref().unwrap().overall_score;
    let hop = world.comparison_report.as_ref().unwrap().overall_score;
    let uncrossed = world.third_report.as_ref().unwrap().overall_score;
    assert!(hop > plain, "hop {hop} must beat plain crossing {plain}");
    assert!(
        uncrossed >= hop,
        "uncrossed {uncrossed} must be at least hop {hop}"
    );
}

fn square_topology_svg(w: f64, h: f64, margin: f64) -> String {
    let (nw, nh) = (60.0, 40.0);
    let (x1, y1) = (margin, margin);
    let (x2, y2) = (w - margin - nw, h - margin - nh);
    let nodes = [
        node_rect("a", x1, y1, nw, nh),
        node_rect("b", x2, y1, nw, nh),
        node_rect("c", x1, y2, nw, nh),
        node_rect("d", x2, y2, nw, nh),
    ]
    .concat();
    let (ay, ax) = (y1 + nh * 0.5, x1 + nw * 0.5);
    let (bx, cy) = (x2 + nw * 0.5, y2 + nh * 0.5);
    let edges = [
        edge_path("ab", "a", "b", &format!("M {} {ay} L {x2} {ay}", x1 + nw)),
        edge_path("ac", "a", "c", &format!("M {ax} {} L {ax} {y2}", y1 + nh)),
        edge_path("bd", "b", "d", &format!("M {bx} {} L {bx} {y2}", y1 + nh)),
        edge_path("cd", "c", "d", &format!("M {} {cy} L {x2} {cy}", x1 + nw)),
    ]
    .concat();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="#fff"/>{nodes}{edges}</svg>"##
    )
}

#[when(
    "I compare a dense 4-node layout against the same topology spread across a canvas with long edges"
)]
fn compare_dense_vs_sprawling(world: &mut TestWorld) {
    let cfg = AnalyzeConfig::default();
    world.analysis_report =
        Some(analyze_svg_str(&square_topology_svg(260.0, 200.0, 20.0), &cfg).unwrap());
    world.comparison_report =
        Some(analyze_svg_str(&square_topology_svg(2400.0, 1800.0, 20.0), &cfg).unwrap());
}

#[then(
    "the dense layout has strictly higher compactness_score and overall_score than the sprawling layout"
)]
fn assert_dense_beats_sprawling(world: &mut TestWorld) {
    let dense = world.analysis_report.as_ref().unwrap();
    let sprawl = world.comparison_report.as_ref().unwrap();
    assert!(
        dense.compactness_score > sprawl.compactness_score,
        "dense {} vs sprawl {}",
        dense.compactness_score,
        sprawl.compactness_score
    );
    assert!(
        dense.overall_score > sprawl.overall_score,
        "dense {} vs sprawl {}",
        dense.overall_score,
        sprawl.overall_score
    );
}

fn labelled_pair_svg(scale: f64) -> String {
    // Same labels and node sizes; only the distance between the nodes (and canvas) is scaled.
    let w = 460.0 * scale;
    let bx = 300.0 * scale;
    let h = 220.0;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="0" y="0" width="{w}" height="{h}" fill="#ffffff"/>
  <g data-node-id="a"><rect x="40" y="80" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="100" y="109" text-anchor="middle" font-size="13">Alpha</text></g>
  <g data-node-id="b"><rect x="{bx}" y="80" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="{bxc}" y="109" text-anchor="middle" font-size="13">Beta</text></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 160 105 L {bx} 105" fill="none" stroke="#334155" stroke-width="2"/>
    <g data-label-owner-edge="e0"><text x="{mid}" y="92" text-anchor="middle" font-size="12">calls</text></g>
  </g>
</svg>"##,
        bxc = bx + 60.0,
        mid = f64::midpoint(160.0, bx)
    )
}

#[when(
    "I compare a labelled 2-node diagram on a 460px canvas against the same diagram spread over a 9200px canvas"
)]
fn compare_legibility(world: &mut TestWorld) {
    let cfg = AnalyzeConfig::default();
    world.analysis_report = Some(analyze_svg_str(&labelled_pair_svg(1.0), &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_str(&labelled_pair_svg(20.0), &cfg).unwrap());
}

fn vertical_labelled_pair_svg() -> String {
    let w = 220.0_f64;
    let h = 9200.0_f64;
    let by = h - 140.0;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="0" y="0" width="{w}" height="{h}" fill="#ffffff"/>
  <g data-node-id="a"><rect x="50" y="40" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="110" y="69" text-anchor="middle" font-size="13">Alpha</text></g>
  <g data-node-id="b"><rect x="50" y="{by}" width="120" height="50" fill="#dbeafe" stroke="#1d4ed8"/><text x="110" y="{byc}" text-anchor="middle" font-size="13">Beta</text></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 110 90 L 110 {by}" fill="none" stroke="#334155" stroke-width="2"/>
    <g data-label-owner-edge="e0"><text x="122" y="{mid}" text-anchor="start" font-size="12">calls</text></g>
  </g>
</svg>"##,
        byc = by + 29.0,
        mid = f64::midpoint(90.0, by)
    )
}

#[when(
    "I compare a labelled 2-node diagram on a 460x220 canvas against the same diagram stretched vertically to 220x9200"
)]
fn compare_vertical_legibility(world: &mut TestWorld) {
    let cfg = AnalyzeConfig::default();
    world.analysis_report = Some(analyze_svg_str(&labelled_pair_svg(1.0), &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_str(&vertical_labelled_pair_svg(), &cfg).unwrap());
}

#[then("the small canvas has effective_text_px >= 11 and legibility_score >= 0.99")]
fn assert_small_canvas_legible(world: &mut TestWorld) {
    let r = world.analysis_report.as_ref().unwrap();
    assert!(r.effective_text_px >= 11.0, "{}", r.effective_text_px);
    assert!(r.legibility_score >= 0.99, "{}", r.legibility_score);
}

#[then(
    "the huge canvas has effective_text_px <= 2 and legibility_score <= 0.3 and a strictly lower overall_score"
)]
fn assert_huge_canvas_illegible(world: &mut TestWorld) {
    let small = world.analysis_report.as_ref().unwrap();
    let huge = world.comparison_report.as_ref().unwrap();
    assert!(huge.effective_text_px <= 2.0, "{}", huge.effective_text_px);
    // Log-scaled from 1 px: 2 px text keeps ln 2 / ln 11 ~ 0.29 of full legibility.
    assert!(huge.legibility_score <= 0.3, "{}", huge.legibility_score);
    assert!(huge.overall_score < small.overall_score);
}

#[when(
    "I calibrate the scorer against preferences where a human preferred the uncrossed SVG once and the plain crossing SVG once"
)]
fn calibrate_against_preferences(world: &mut TestWorld) {
    let root = world.root().to_path_buf();
    std::fs::write(
        root.join("uncrossed.svg"),
        crossing_svg("M 20 100 L 180 100", "M 100 20 L 100 80", 80.0),
    )
    .unwrap();
    std::fs::write(
        root.join("plain_crossing.svg"),
        crossing_svg("M 20 100 L 180 100", "M 100 20 L 100 180", 180.0),
    )
    .unwrap();
    let json = r#"{"preferences": [
        {"a": "uncrossed.svg", "b": "plain_crossing.svg", "winner": "a", "note": "agrees"},
        {"a": "uncrossed.svg", "b": "plain_crossing.svg", "winner": "b", "note": "human liked the crossing"},
        {"a": "uncrossed.svg", "b": "plain_crossing.svg", "winner": "tie"}
    ]}"#;
    std::fs::write(root.join("preferences.json"), json).unwrap();
    let set =
        graphmason_eval::analyzer::PreferenceSet::from_json_file(root.join("preferences.json"))
            .unwrap();
    world.calibration = Some(
        graphmason_eval::analyzer::evaluate_preferences(&set, &root, &AnalyzeConfig::default())
            .unwrap(),
    );
}

#[then("the calibration reports 2 decided pairs, 1 agreement, and an agreement of 0.5")]
fn assert_calibration_counts(world: &mut TestWorld) {
    let c = world.calibration.as_ref().unwrap();
    assert_eq!((c.decided, c.agreements, c.ties), (2, 1, 1), "{c:?}");
    assert!((c.agreement - 0.5).abs() < 1e-9, "{c:?}");
}

#[then(
    "the one disagreement names the plain crossing SVG as the human winner the scorer ranked lower"
)]
fn assert_calibration_disagreement(world: &mut TestWorld) {
    let c = world.calibration.as_ref().unwrap();
    let bad: Vec<_> = c
        .outcomes
        .iter()
        .filter(|o| o.agrees == Some(false))
        .collect();
    assert_eq!(bad.len(), 1, "{c:?}");
    assert_eq!(bad[0].winner_path(), "plain_crossing.svg");
    assert!(bad[0].winner_score() < bad[0].loser_score());
}

#[when("I calibrate a preference for corpus 0034 TALA over Dagre")]
fn calibrate_floor_scores(world: &mut TestWorld) {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/svgs");
    let config = AnalyzeConfig::default();
    let set = graphmason_eval::analyzer::PreferenceSet::from_json(
        r#"{"preferences":[{"a":"0034_tala.svg","b":"0034_dagre.svg","winner":"a"}]}"#,
    )
    .unwrap();
    world.analysis_report = Some(analyze_svg_file(base.join("0034_tala.svg"), &config).unwrap());
    world.comparison_report = Some(analyze_svg_file(base.join("0034_dagre.svg"), &config).unwrap());
    world.calibration =
        Some(graphmason_eval::analyzer::evaluate_preferences(&set, &base, &config).unwrap());
}

#[then("both layouts have zero displayed scores and calibration agrees with the preference")]
fn assert_calibration_floor_scores(world: &mut TestWorld) {
    for report in [&world.analysis_report, &world.comparison_report] {
        assert!(report.as_ref().unwrap().overall_score.abs() < f64::EPSILON);
    }
    assert_eq!(world.calibration.as_ref().unwrap().agreements, 1);
}

#[when("I analyze a regular row and the same nodes with the middle one shifted")]
fn row_metrics(world: &mut TestWorld) {
    let measure = |middle| {
        let nodes = [
            node_rect("a", 10.0, 40.0, 30.0, 20.0),
            node_rect("b", middle, 40.0, 30.0, 20.0),
            node_rect("c", 150.0, 40.0, 30.0, 20.0),
        ]
        .concat();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" data-engine="graphmason-engine">{nodes}</svg>"#
        );
        analyze_svg_str(&svg, &AnalyzeConfig::default()).unwrap()
    };
    world.analysis_report = Some(measure(80.0));
    world.comparison_report = Some(measure(55.0));
}
#[then("the regular row has stronger symmetry and whitespace rhythm")]
fn assert_row_metrics(world: &mut TestWorld) {
    let regular = serde_json::to_value(world.analysis_report.as_ref().unwrap()).unwrap();
    let uneven = serde_json::to_value(world.comparison_report.as_ref().unwrap()).unwrap();
    for metric in ["reflection_symmetry", "whitespace_rhythm"] {
        let a = regular["patterns"][metric].as_f64().unwrap();
        let b = uneven["patterns"][metric].as_f64().unwrap();
        assert!(a > 0.99 && b < a - 0.1, "{metric}: {a}, {b}");
    }
}

#[when(
    expr = "I analyze a shared-bus fork-merge SVG, vendored {string}, and a true collinear overlap SVG"
)]
fn analyze_shared_bus_and_collinear(world: &mut TestWorld, rel_svg: String) {
    let cfg = AnalyzeConfig::default();
    let shared_bus_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 460 320" width="460" height="320">
  <rect x="0" y="0" width="460" height="320" fill="#ffffff"/>
  <g data-node-id="root"><rect x="190" y="20" width="80" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="left"><rect x="40" y="130" width="80" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="right"><rect x="140" y="130" width="80" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="far"><rect x="340" y="130" width="80" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="sink"><rect x="280" y="250" width="80" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-edge-id="e0" data-edge-src="root" data-edge-dst="left" data-edge-directed="true">
    <path d="M 230 60 L 230 90 S 230 100 220 100 L 80 100 L 80 130" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
  <g data-edge-id="e1" data-edge-src="root" data-edge-dst="far" data-edge-directed="true">
    <path d="M 230 60 L 230 90 S 230 100 240 100 L 380 100 L 380 130" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
  <g data-edge-id="e2" data-edge-src="left" data-edge-dst="sink" data-edge-directed="true">
    <path d="M 80 170 L 80 260 S 80 270 90 270 L 280 270" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
  <g data-edge-id="e3" data-edge-src="right" data-edge-dst="sink" data-edge-directed="true">
    <path d="M 180 170 L 180 260 S 180 270 190 270 L 280 270" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
</svg>"##;

    let true_collinear_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 420 200" width="420" height="200">
  <rect x="0" y="0" width="420" height="200" fill="#ffffff"/>
  <g data-node-id="a"><rect x="20" y="40" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="b"><rect x="340" y="40" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="c"><rect x="20" y="120" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="d"><rect x="340" y="120" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="M 80 60 L 140 60 L 140 100 L 280 100 L 280 60 L 340 60" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
  <g data-edge-id="e1" data-edge-src="c" data-edge-dst="d" data-edge-directed="true">
    <path d="M 80 140 L 140 140 L 140 100 L 280 100 L 280 140 L 340 140" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
</svg>"##;

    let ross_path = tala_fixtures_dir().join(rel_svg);
    world.analysis_report = Some(analyze_svg_str(shared_bus_svg, &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_file(&ross_path, &cfg).unwrap());
    world.third_report = Some(analyze_svg_str(true_collinear_svg, &cfg).unwrap());
}

#[then(
    expr = "the shared-bus SVG and vendored {string} report 0 edge crossings and 0 collinear edge overlaps"
)]
fn assert_shared_bus_clean(world: &mut TestWorld, _rel_svg: String) {
    let bus = world.analysis_report.as_ref().unwrap();
    let ross = world.comparison_report.as_ref().unwrap();
    assert_eq!(
        (bus.edge_crossings, bus.collinear_edge_overlaps),
        (0, 0),
        "shared-bus SVG: {bus:?}"
    );
    assert_eq!(
        (ross.edge_crossings, ross.collinear_edge_overlaps),
        (0, 0),
        "ross_overview/tala.svg: {ross:?}"
    );
}

#[then("the true collinear overlap SVG reports at least 1 collinear edge overlap")]
fn assert_true_collinear_flagged(world: &mut TestWorld) {
    let col = world.third_report.as_ref().unwrap();
    assert!(col.collinear_edge_overlaps >= 1, "{col:?}");
}

#[when(
    "I compare an edge skirting the empty AABB corner of a non-endpoint diamond against an edge cutting its fill"
)]
fn compare_non_own_diamond_contour(world: &mut TestWorld) {
    let cfg = AnalyzeConfig::default();
    let mk_svg = |edge_d: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 360 220" width="360" height="220">
  <rect x="0" y="0" width="360" height="220" fill="#ffffff"/>
  <g data-node-id="a"><rect x="20" y="45" width="60" height="30" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="b"><rect x="135" y="10" width="50" height="25" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="d"><polygon points="180,50 230,100 180,150 130,100" fill="#eef" stroke="#334155"/></g>
  <g data-edge-id="e0" data-edge-src="a" data-edge-dst="b" data-edge-directed="true">
    <path d="{edge_d}" fill="none" stroke="#334155" stroke-width="1.5"/>
  </g>
</svg>"##
        )
    };
    let clean = mk_svg("M 80 60 L 145 60 L 145 35");
    let cut = mk_svg("M 80 100 L 180 100 L 180 35");
    world.analysis_report = Some(analyze_svg_str(&clean, &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_str(&cut, &cfg).unwrap());
}

#[then(
    "the corner-skirting SVG reports 0 edge-node overlaps and the fill-cutting SVG reports at least 1 edge-node overlap"
)]
fn assert_non_own_diamond_contour(world: &mut TestWorld) {
    let clean = world.analysis_report.as_ref().unwrap();
    let cut = world.comparison_report.as_ref().unwrap();
    assert_eq!(clean.edge_node_overlaps, 0, "clean: {clean:?}");
    assert!(cut.edge_node_overlaps >= 1, "cut: {cut:?}");
}

#[when(
    "I analyze an ordered symmetric diagram with tucked edge labels against a scrambled offset diagram"
)]
fn compare_extended_patterns(world: &mut TestWorld) {
    let cfg = AnalyzeConfig {
        expected_direction: Some(FlowDirection::Right),
        expected_node_order: Some(vec![
            "a".to_owned(),
            "b".to_owned(),
            "c".to_owned(),
            "d".to_owned(),
        ]),
        ..AnalyzeConfig::default()
    };
    let mk_svg = |bx: f64, cx: f64, order_ids: [&str; 4], lbl_y: f64| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" data-layout-engine="graphmason-engine" viewBox="0 0 600 180" width="600" height="180">
  <rect x="0" y="0" width="600" height="180" fill="#ffffff"/>
  <g data-node-id="{id0}"><rect x="20" y="70" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="{id1}"><rect x="{bx}" y="70" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="{id2}"><rect x="{cx}" y="70" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-node-id="{id3}"><rect x="470" y="70" width="60" height="40" fill="#fff" stroke="#334155"/></g>
  <g data-edge-id="e0" data-edge-src="{id0}" data-edge-dst="{id1}" data-edge-directed="true">
    <path d="M 80 90 L {bx} 90" fill="none" stroke="#334155" stroke-width="1.5"/>
    <g data-label-owner-edge="e0"><text x="{lx}" y="{lbl_y}" text-anchor="middle" font-size="12" paint-order="stroke" stroke="#fff" stroke-width="4">call</text></g>
  </g>
</svg>"##,
            id0 = order_ids[0],
            id1 = order_ids[1],
            id2 = order_ids[2],
            id3 = order_ids[3],
            lx = f64::midpoint(80.0, bx),
        )
    };
    let good = mk_svg(170.0, 320.0, ["a", "b", "c", "d"], 82.0);
    let poor = mk_svg(100.0, 300.0, ["a", "c", "b", "d"], 28.0);
    world.analysis_report = Some(analyze_svg_str(&good, &cfg).unwrap());
    world.comparison_report = Some(analyze_svg_str(&poor, &cfg).unwrap());
}

#[then(
    "the ordered symmetric diagram scores higher on reflection_symmetry, translational_symmetry, label_proximity, and order_preservation"
)]
fn assert_extended_patterns(world: &mut TestWorld) {
    let good = &world.analysis_report.as_ref().unwrap().patterns;
    let poor = &world.comparison_report.as_ref().unwrap().patterns;
    assert!(good.reflection_symmetry.unwrap() > poor.reflection_symmetry.unwrap());
    assert!(good.translational_symmetry.unwrap() > poor.translational_symmetry.unwrap());
    assert!(good.label_proximity.unwrap() > poor.label_proximity.unwrap() + 0.3);
    assert!((good.order_preservation.unwrap() - 1.0).abs() < 1e-9);
    assert!(poor.order_preservation.unwrap() < good.order_preservation.unwrap());
}
