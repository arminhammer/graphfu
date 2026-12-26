//! Step definitions for `graphfu-engine` BDD features.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::needless_pass_by_value,
    clippy::used_underscore_binding,
    clippy::too_many_lines,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use graphfu_engine::num::Cast as _;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use cucumber::{given, then, when};
use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument, GridSpec,
    LayoutConfig, LayoutEngine, LayoutResult, NodeLayout, NodeShape, NodeSpec, PinnedPosition,
    Point, PortSide, PortSpec, PortfolioEngine, Rect, SourceFormat, StrategyKind, SvgRenderOptions,
    VisualStyle, parse_graph, render_svg,
};
use graphfu_eval::analyzer::{
    AnalysisMode, AnalyzeConfig, LayoutQualityReport, SvgDialect, analyze_svg_file,
    analyze_svg_str, analyze_svg_str_with_terms,
};
use graphfu_eval::corpus::{
    Archetype, FeatureInclusion, GenerateConfig, Tier, emit_d2, generate_diagram,
};

#[derive(Debug)]
struct ParsedPreset {
    rel_path: String,
    is_positioning: bool,
    doc: GraphDocument,
}

#[derive(Debug, Default, cucumber::World)]
pub(crate) struct TestWorld {
    parsed_presets: Vec<ParsedPreset>,
    parsed_corpus: Vec<GraphDocument>,
    synthetic_doc: Option<GraphDocument>,
    layout_result: Option<LayoutResult>,
    strategy_results: Vec<(StrategyKind, LayoutResult)>,
    rendered_svgs: Vec<(String, String)>,
    hop_layout: Option<LayoutResult>,
    hop_plan: Option<graphfu_engine::hops::HopPlan>,
    simplex_origins: Vec<Point>,
    compact_runs: Vec<(String, LayoutQualityReport, LayoutQualityReport)>,
    hop_reports: Option<(LayoutQualityReport, LayoutQualityReport, String)>,
    hop_preset_reports: Vec<(String, LayoutQualityReport, LayoutQualityReport)>,
    rank_scores: Option<(f64, f64, f64)>,
    spacing_runs: Vec<(
        String,
        LayoutResult,
        LayoutResult,
        LayoutQualityReport,
        LayoutQualityReport,
    )>,
    routed_presets: Vec<(String, LayoutResult)>,
    layered_runs: Vec<(String, LayoutResult)>,
    corpus_scores: Vec<(String, f64)>,
    /// Per corpus diagram, `(engine rank, analyzer rank score)` of every distinct race candidate.
    corpus_candidate_ranks: Vec<(String, Vec<(f64, f64)>)>,
    /// Per corpus diagram: `(id, winning strategy, whether a rewritten stress expert drew the
    /// winner, winner rank, best rank among every other candidate)`.
    cyclic_comparisons: Vec<(String, StrategyKind, bool, f64, f64)>,
    ortho_vs_metro: Option<(LayoutResult, LayoutResult)>,
}

fn tala_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tala-layouts")
}

fn collect_source_d2_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                walk(&path, out);
            } else if path.file_name().and_then(|n| n.to_str()) == Some("source.d2") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files);
    files
}

fn count_containers_recursive(container: &ContainerSpec) -> usize {
    container
        .containers
        .iter()
        .map(count_containers_recursive)
        .sum::<usize>()
        .saturating_add(1)
}

fn total_containers(doc: &GraphDocument) -> usize {
    doc.containers.iter().map(count_containers_recursive).sum()
}

fn collect_nodes_recursive<'a>(container: &'a ContainerSpec, out: &mut Vec<&'a NodeSpec>) {
    out.extend(container.nodes.iter());
    for child in &container.containers {
        collect_nodes_recursive(child, out);
    }
}

fn all_leaf_nodes(doc: &GraphDocument) -> Vec<&NodeSpec> {
    let mut out: Vec<&NodeSpec> = doc.root_nodes.iter().collect();
    for container in &doc.containers {
        collect_nodes_recursive(container, &mut out);
    }
    out
}

fn rects_overlap_strict(a: Rect, b: Rect) -> bool {
    let x_overlap = a.x < b.x + b.width - 1e-3 && b.x < a.x + a.width - 1e-3;
    let y_overlap = a.y < b.y + b.height - 1e-3 && b.y < a.y + a.height - 1e-3;
    x_overlap && y_overlap
}

fn point_on_border(pt: Point, bbox: Rect, eps: f64) -> bool {
    let on_vertical = ((pt.x - bbox.x).abs() <= eps || (pt.x - (bbox.x + bbox.width)).abs() <= eps)
        && pt.y >= bbox.y - eps
        && pt.y <= bbox.y + bbox.height + eps;
    let on_horizontal = ((pt.y - bbox.y).abs() <= eps
        || (pt.y - (bbox.y + bbox.height)).abs() <= eps)
        && pt.x >= bbox.x - eps
        && pt.x <= bbox.x + bbox.width + eps;
    on_vertical || on_horizontal
}

#[when("I parse all 18 vendored TALA preset D2 files")]
fn parse_all_presets(world: &mut TestWorld) {
    let root = tala_fixtures_dir();
    let files = collect_source_d2_files(&root);
    assert_eq!(
        files.len(),
        18,
        "expected 18 vendored TALA preset source.d2 files in {}",
        root.display()
    );

    world.parsed_presets.clear();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let is_positioning = rel.starts_with("positioning/");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let doc = parse_graph(SourceFormat::D2, &source)
            .unwrap_or_else(|e| panic!("failed to parse {rel}: {e}"));
        world.parsed_presets.push(ParsedPreset {
            rel_path: rel,
            is_positioning,
            doc,
        });
    }
}

#[then("all 18 parsed preset documents contain non-empty nodes and edges")]
fn verify_preset_non_empty(world: &mut TestWorld) {
    assert_eq!(world.parsed_presets.len(), 18);
    for entry in &world.parsed_presets {
        let leaf_count = entry.doc.leaf_node_count();
        assert!(leaf_count > 0, "{} produced 0 leaf nodes", entry.rel_path);
        assert!(
            !entry.doc.edges.is_empty(),
            "{} produced 0 edges",
            entry.rel_path
        );
    }
}

#[then(
    expr = "every positioning preset has pinned nodes with at least {int} in {string} and at least {int} in {string}"
)]
fn verify_positioning_pinned(
    world: &mut TestWorld,
    min_printing: usize,
    printing_name: String,
    min_robot: usize,
    robot_name: String,
) {
    let positioning: Vec<&ParsedPreset> = world
        .parsed_presets
        .iter()
        .filter(|p| p.is_positioning)
        .collect();
    assert_eq!(positioning.len(), 11, "expected 11 positioning presets");

    let mut saw_printing = false;
    let mut saw_robot = false;
    for entry in positioning {
        let pinned = entry.doc.pinned_node_count();
        assert!(
            pinned > 0,
            "positioning preset {} had 0 pinned nodes",
            entry.rel_path
        );
        if entry.rel_path.contains(&printing_name) {
            saw_printing = true;
            assert!(
                pinned >= min_printing,
                "{} had only {pinned} pinned nodes, expected >= {min_printing}",
                entry.rel_path
            );
        }
        if entry.rel_path.contains(&robot_name) {
            saw_robot = true;
            assert!(
                pinned >= min_robot,
                "{} had only {pinned} pinned nodes, expected >= {min_robot}",
                entry.rel_path
            );
        }
    }
    assert!(
        saw_printing,
        "missing positioning preset matching {printing_name}"
    );
    assert!(
        saw_robot,
        "missing positioning preset matching {robot_name}"
    );
}

#[when("I generate and parse 7 multi-tier corpus D2 diagrams covering all archetypes")]
fn generate_and_parse_corpus(world: &mut TestWorld) {
    let mut cfg = GenerateConfig::new(".");
    cfg.seed = 42;
    cfg.count = 7;
    cfg.structured_shapes = FeatureInclusion::Included;

    let cases = [
        (Tier::Tiny, Archetype::LayeredDag),
        (Tier::Small, Archetype::TreeHierarchy),
        (Tier::Small, Archetype::HubAndSpoke),
        (Tier::Medium, Archetype::MultiTier),
        (Tier::Medium, Archetype::CyclicWorkflow),
        (Tier::Large, Archetype::ClusteredMesh),
        (Tier::Large, Archetype::DataSchema),
    ];

    world.parsed_corpus.clear();
    for (idx, (tier, archetype)) in cases.into_iter().enumerate() {
        let spec = generate_diagram(
            &cfg,
            idx,
            format!("engine-corpus-{idx:02}"),
            tier,
            archetype,
        )
        .unwrap_or_else(|e| panic!("generate_diagram failed for {tier}/{archetype}: {e}"));
        let d2 = emit_d2(&spec);
        let doc = parse_graph(SourceFormat::D2, &d2)
            .unwrap_or_else(|e| panic!("parse_graph failed for {tier}/{archetype}: {e}"));
        world.parsed_corpus.push(doc);
    }
}

#[then(
    "the parsed corpus documents preserve nested containers, sql-table column ports, and class nodes"
)]
fn verify_parsed_corpus(world: &mut TestWorld) {
    assert_eq!(world.parsed_corpus.len(), 7);

    let mut total_sql_tables = 0_usize;
    let mut total_class_nodes = 0_usize;
    let mut total_port_refs = 0_usize;
    let mut saw_nested_container = false;

    for doc in &world.parsed_corpus {
        assert!(doc.leaf_node_count() > 0);
        assert!(
            !doc.edges.is_empty(),
            "parsed corpus document must contain edges"
        );

        if doc.containers.iter().any(|c| !c.containers.is_empty()) || total_containers(doc) >= 2 {
            saw_nested_container = true;
        }
        for node in all_leaf_nodes(doc) {
            if node.shape == NodeShape::SqlTable {
                total_sql_tables = total_sql_tables.saturating_add(1);
                assert!(
                    !node.ports.is_empty(),
                    "sql-table node {} should declare column ports",
                    node.id
                );
            } else if node.shape == NodeShape::Class {
                total_class_nodes = total_class_nodes.saturating_add(1);
            }
        }
        for edge in &doc.edges {
            if edge.source.port_id.is_some() || edge.target.port_id.is_some() {
                total_port_refs = total_port_refs.saturating_add(1);
            }
        }
    }

    assert!(
        saw_nested_container,
        "expected nested/multiple containers across corpus"
    );
    assert!(total_sql_tables > 0, "expected >= 1 sql-table node");
    assert!(
        total_port_refs > 0,
        "expected >= 1 edge referencing a column port"
    );
    assert!(
        total_class_nodes > 0,
        "expected >= 1 class node across corpus"
    );
}

#[given("a compound graph with nested containers, explicit border ports, and pinned nodes")]
fn build_compound_pinned_port_graph(world: &mut TestWorld) {
    let inner = ContainerSpec {
        id: "platform.compute".to_owned(),
        label: "Compute Cluster".to_owned(),
        direction: Some(FlowDirection::Right),
        grid: None,
        near: None,
        pinned: None,
        style: VisualStyle::default(),
        nodes: vec![
            NodeSpec {
                id: "platform.compute.worker".to_owned(),
                label: "Worker".to_owned(),
                shape: NodeShape::Rectangle,
                width: None,
                height: None,
                near: None,
                pinned: None,
                ports: vec![
                    PortSpec {
                        id: "in".to_owned(),
                        label: "in".to_owned(),
                        side: PortSide::Left,
                        order: 0,
                    },
                    PortSpec {
                        id: "out".to_owned(),
                        label: "out".to_owned(),
                        side: PortSide::Right,
                        order: 0,
                    },
                ],
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
            NodeSpec {
                id: "platform.compute.db".to_owned(),
                label: "Primary DB".to_owned(),
                shape: NodeShape::SqlTable,
                width: None,
                height: None,
                near: None,
                pinned: None,
                ports: vec![
                    PortSpec {
                        id: "id".to_owned(),
                        label: "id: uuid".to_owned(),
                        side: PortSide::Top,
                        order: 0,
                    },
                    PortSpec {
                        id: "tenant_id".to_owned(),
                        label: "tenant_id: uuid".to_owned(),
                        side: PortSide::Bottom,
                        order: 1,
                    },
                ],
                detail_lines: vec![
                    "id : uuid [PK]".to_owned(),
                    "tenant_id : uuid [FK]".to_owned(),
                ],
                style: VisualStyle::default(),
            },
        ],
        containers: Vec::new(),
    };

    let outer = ContainerSpec {
        id: "platform".to_owned(),
        label: "Platform".to_owned(),
        direction: Some(FlowDirection::Down),
        grid: Some(GridSpec::default()),
        near: None,
        pinned: None,
        style: VisualStyle::default(),
        nodes: vec![
            NodeSpec {
                id: "platform.gateway".to_owned(),
                label: "Gateway".to_owned(),
                shape: NodeShape::Rectangle,
                width: None,
                height: None,
                near: None,
                pinned: Some(PinnedPosition {
                    left: Some(20.0),
                    top: Some(20.0),
                }),
                ports: Vec::new(),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
            NodeSpec {
                id: "platform.auth".to_owned(),
                label: "Auth Service".to_owned(),
                shape: NodeShape::Rectangle,
                width: None,
                height: None,
                near: None,
                pinned: Some(PinnedPosition {
                    left: Some(240.0),
                    top: Some(20.0),
                }),
                ports: Vec::new(),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
        ],
        containers: vec![inner],
    };

    let doc = GraphDocument {
        title: Some("Compound Test".to_owned()),
        direction: FlowDirection::Down,
        root_nodes: vec![NodeSpec {
            id: "client".to_owned(),
            label: "Web Client".to_owned(),
            shape: NodeShape::Rectangle,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }],
        containers: vec![outer],
        edges: vec![
            EdgeSpec {
                id: "e0".to_owned(),
                source: EndpointRef::node("client"),
                target: EndpointRef::node("platform.gateway"),
                label: Some("HTTPS".to_owned()),
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            },
            EdgeSpec {
                id: "e1".to_owned(),
                source: EndpointRef::node("platform.gateway"),
                target: EndpointRef::node("platform.auth"),
                label: Some("verify".to_owned()),
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            },
            EdgeSpec {
                id: "e2".to_owned(),
                source: EndpointRef::node("platform.auth"),
                target: EndpointRef::port("platform.compute.worker", "in"),
                label: None,
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            },
            EdgeSpec {
                id: "e3".to_owned(),
                source: EndpointRef::port("platform.compute.worker", "out"),
                target: EndpointRef::port("platform.compute.db", "id"),
                label: Some("query".to_owned()),
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            },
        ],
    };

    world.synthetic_doc = Some(doc);
}

#[when("I run the portfolio layout engine with default configuration")]
fn run_portfolio_default(world: &mut TestWorld) {
    let doc = world
        .synthetic_doc
        .as_ref()
        .expect("synthetic document must be built first");
    let result = PortfolioEngine
        .layout(doc, &LayoutConfig::default())
        .expect("portfolio layout should succeed");
    world.layout_result = Some(result);
}

#[then("the layout has 0 non-ancestor leaf node overlaps")]
fn verify_no_leaf_overlaps(world: &mut TestWorld) {
    let result = world.layout_result.as_ref().unwrap();
    let leaves: Vec<&NodeLayout> = result.nodes.iter().filter(|n| !n.is_container).collect();
    assert!(!leaves.is_empty(), "expected non-empty laid-out leaf nodes");
    for (i, a) in leaves.iter().enumerate() {
        for b in leaves.iter().skip(i.saturating_add(1)) {
            assert!(
                !rects_overlap_strict(a.bbox, b.bbox),
                "leaf nodes {} {:?} and {} {:?} overlap",
                a.id,
                a.bbox,
                b.id,
                b.bbox
            );
        }
    }
}

#[then("every container child lies within its parent bounding box")]
fn verify_children_inside_parents(world: &mut TestWorld) {
    let result = world.layout_result.as_ref().unwrap();
    let by_id: BTreeMap<&str, &NodeLayout> =
        result.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut checked = 0_usize;
    for node in &result.nodes {
        if let Some(parent_id) = node.parent_id.as_deref() {
            checked = checked.saturating_add(1);
            let parent = by_id
                .get(parent_id)
                .unwrap_or_else(|| panic!("missing parent container {parent_id}"));
            assert!(parent.is_container, "parent {parent_id} must be container");
            assert!(
                node.bbox.x >= parent.bbox.x - 1e-3
                    && node.bbox.y >= parent.bbox.y - 1e-3
                    && node.bbox.x + node.bbox.width <= parent.bbox.x + parent.bbox.width + 1e-3
                    && node.bbox.y + node.bbox.height <= parent.bbox.y + parent.bbox.height + 1e-3,
                "child {} {:?} escapes parent {} {:?}",
                node.id,
                node.bbox,
                parent.id,
                parent.bbox
            );
        }
    }
    assert!(checked > 0, "expected at least one container child");
}

#[then("every laid-out port sits on its owner node border")]
fn verify_ports_on_border(world: &mut TestWorld) {
    let result = world.layout_result.as_ref().unwrap();
    let by_id: BTreeMap<&str, &NodeLayout> =
        result.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    assert!(!result.ports.is_empty(), "expected laid-out ports");
    for port in &result.ports {
        let owner = by_id
            .get(port.node_id.as_str())
            .unwrap_or_else(|| panic!("missing port owner {}", port.node_id));
        assert!(
            point_on_border(port.position, owner.bbox, 1e-3),
            "port {}:{} at {:?} is not on owner border {:?}",
            port.node_id,
            port.port_id,
            port.position,
            owner.bbox
        );
    }
}

#[then(expr = "pinned nodes preserve their relative {string} and {string} offsets")]
fn verify_pinned_offsets(world: &mut TestWorld, _top_kw: String, _left_kw: String) {
    let result = world.layout_result.as_ref().unwrap();
    let by_id: BTreeMap<&str, &NodeLayout> =
        result.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let gw = by_id.get("platform.gateway").expect("the gateway");
    let auth = by_id.get("platform.auth").expect("the auth service");
    let dx = auth.bbox.x - gw.bbox.x;
    let dy = auth.bbox.y - gw.bbox.y;
    assert!(
        (dx - 220.0).abs() <= 1e-3,
        "expected dx == 220.0 between pinned nodes, got {dx}"
    );
    assert!(
        dy.abs() <= 1e-3,
        "expected dy == 0.0 between pinned nodes, got {dy}"
    );
}

#[then("every routed edge is orthogonal")]
fn verify_edges_orthogonal(world: &mut TestWorld) {
    let result = world.layout_result.as_ref().unwrap();
    assert!(!result.edges.is_empty(), "expected non-empty routed edges");
    for edge in &result.edges {
        assert!(
            edge.polyline.len() >= 2,
            "edge {} must have at least 2 points",
            edge.id
        );
        for seg in edge.polyline.windows(2) {
            let a = seg[0];
            let b = seg[1];
            let is_ortho = (a.x - b.x).abs() <= 1e-3 || (a.y - b.y).abs() <= 1e-3;
            assert!(
                is_ortho,
                "edge {} has diagonal segment {:?} -> {:?}",
                edge.id, a, b
            );
        }
    }
}

#[when(expr = "I lay out and render {string} and {string} to SVG")]
fn layout_and_render_presets(world: &mut TestWorld, first_rel: String, second_rel: String) {
    let root = tala_fixtures_dir();
    world.rendered_svgs.clear();
    let engine = PortfolioEngine;
    let cfg = LayoutConfig::default();
    let render_opts = SvgRenderOptions::default();

    for rel in [first_rel, second_rel] {
        let path = root.join(&rel);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let doc = parse_graph(SourceFormat::D2, &source)
            .unwrap_or_else(|e| panic!("failed to parse {rel}: {e}"));
        let layout = engine
            .layout(&doc, &cfg)
            .unwrap_or_else(|e| panic!("failed to lay out {rel}: {e}"));
        let svg = render_svg(&layout, &render_opts);
        world.rendered_svgs.push((rel, svg));
    }
}

fn assert_report_sane(name: &str, report: &LayoutQualityReport) {
    assert!(report.detected_nodes > 0, "{name}: detected_nodes == 0");
    assert!(report.detected_edges > 0, "{name}: detected_edges == 0");
    assert!(
        report.overall_score.is_finite() && (0.0..=100.0).contains(&report.overall_score),
        "{name}: invalid overall_score {}",
        report.overall_score
    );
}

#[then(expr = "the analyzer detects dialect {string} with positive metrics in auto mode")]
fn verify_auto_mode_analyzer(world: &mut TestWorld, expected_dialect: String) {
    assert_eq!(expected_dialect, "graphfu");
    let cfg = AnalyzeConfig {
        mode: AnalysisMode::Auto,
        ..AnalyzeConfig::default()
    };
    for (name, svg) in &world.rendered_svgs {
        let report = analyze_svg_str(svg, &cfg)
            .unwrap_or_else(|e| panic!("auto analysis failed for {name}: {e}"));
        assert_eq!(report.dialect, SvgDialect::Graphfu, "{name}");
        assert!(
            report.orthogonality_ratio >= 0.99,
            "{name}: orthogonality_ratio {} < 0.99",
            report.orthogonality_ratio
        );
        assert_report_sane(name, &report);
    }
}

#[then("the analyzer scores both SVGs cleanly in generic mode")]
fn verify_generic_mode_analyzer(world: &mut TestWorld) {
    let cfg = AnalyzeConfig {
        mode: AnalysisMode::Generic,
        ..AnalyzeConfig::default()
    };
    let mut names = BTreeSet::new();
    for (name, svg) in &world.rendered_svgs {
        let report = analyze_svg_str(svg, &cfg)
            .unwrap_or_else(|e| panic!("generic analysis failed for {name}: {e}"));
        assert_eq!(report.mode_used, AnalysisMode::Generic, "{name}");
        assert_report_sane(name, &report);
        names.insert(name.as_str());
    }
    assert_eq!(names.len(), 2);
}

#[then(expr = "{string} reports {int} edge-node overlaps and {int} label overlaps")]
fn verify_zero_edge_node_and_label_overlaps(
    world: &mut TestWorld,
    target_rel: String,
    max_edge_node: usize,
    max_label_ov: usize,
) {
    let (_, svg) = world
        .rendered_svgs
        .iter()
        .find(|(name, _)| *name == target_rel)
        .unwrap_or_else(|| panic!("missing rendered SVG for {target_rel}"));
    let report = analyze_svg_str(svg, &AnalyzeConfig::default()).unwrap();
    assert_eq!(report.edge_node_overlaps, max_edge_node, "{report:?}");
    assert_eq!(report.label_edge_overlaps, max_label_ov, "{report:?}");
    assert_eq!(report.label_node_overlaps, max_label_ov, "{report:?}");
}

#[when("I run each explicit layout strategy expert on the compound graph")]
fn run_all_explicit_strategy_experts(world: &mut TestWorld) {
    let doc = world
        .synthetic_doc
        .as_ref()
        .expect("synthetic document must be built first");
    let experts = [
        StrategyKind::Layered,
        StrategyKind::OrthoTree,
        StrategyKind::GridPack,
        StrategyKind::ConstrainedStress,
        StrategyKind::HolaArcol,
    ];
    world.strategy_results.clear();
    for strategy in experts {
        let cfg = LayoutConfig {
            strategy,
            ..LayoutConfig::default()
        };
        let result = PortfolioEngine
            .layout(doc, &cfg)
            .unwrap_or_else(|e| panic!("strategy {strategy:?} failed: {e}"));
        assert_eq!(result.winning_strategy, strategy);
        world.strategy_results.push((strategy, result));
    }
}

#[then(
    "every strategy expert produces 0 non-ancestor leaf overlaps, contained children, border ports, and orthogonal edges"
)]
fn verify_all_strategy_experts_invariants(world: &mut TestWorld) {
    assert_eq!(world.strategy_results.len(), 5);
    let results = std::mem::take(&mut world.strategy_results);
    for (strategy, res) in results {
        world.layout_result = Some(res);
        verify_no_leaf_overlaps(world);
        verify_children_inside_parents(world);
        verify_ports_on_border(world);
        verify_edges_orthogonal(world);
        let _ = strategy;
    }
}

#[when(expr = "I lay out and render presets {string}, {string}, {string}, and {string}")]
fn layout_and_render_four_presets(
    world: &mut TestWorld,
    p1: String,
    p2: String,
    p3: String,
    p4: String,
) {
    let root = tala_fixtures_dir();
    world.rendered_svgs.clear();
    let engine = PortfolioEngine;
    let cfg = LayoutConfig::default();
    let render_opts = SvgRenderOptions::default();

    for rel in [p1, p2, p3, p4] {
        let path = root.join(&rel);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let doc = parse_graph(SourceFormat::D2, &source)
            .unwrap_or_else(|e| panic!("failed to parse {rel}: {e}"));
        let layout = engine
            .layout(&doc, &cfg)
            .unwrap_or_else(|e| panic!("failed to lay out {rel}: {e}"));
        let svg = render_svg(&layout, &render_opts);
        world.rendered_svgs.push((rel, svg));
    }
}

#[then(
    expr = "preset {string} achieves at most {int} crossings, at most {int} edge-node overlaps, and at most {int} label overlaps"
)]
fn verify_preset_regression_thresholds(
    world: &mut TestWorld,
    target_rel: String,
    max_cross: usize,
    max_edge_node: usize,
    max_label_ov: usize,
) {
    let (_, svg) = world
        .rendered_svgs
        .iter()
        .find(|(name, _)| *name == target_rel)
        .unwrap_or_else(|| panic!("missing rendered SVG for {target_rel}"));
    let report = analyze_svg_str(svg, &AnalyzeConfig::default())
        .unwrap_or_else(|e| panic!("analyze failed for {target_rel}: {e}"));
    assert_report_sane(&target_rel, &report);
    let total_lbl = report
        .label_overlaps
        .saturating_add(report.label_edge_overlaps)
        .saturating_add(report.label_node_overlaps);
    assert!(
        report.edge_crossings <= max_cross,
        "{target_rel}: edge_crossings {} > {max_cross} ({report:?})",
        report.edge_crossings
    );
    assert!(
        report.edge_node_overlaps <= max_edge_node,
        "{target_rel}: edge_node_overlaps {} > {max_edge_node} ({report:?})",
        report.edge_node_overlaps
    );
    assert!(
        total_lbl <= max_label_ov,
        "{target_rel}: label overlaps {total_lbl} > {max_label_ov} ({report:?})"
    );
    assert_eq!(
        report.node_overlaps, 0,
        "{target_rel}: non-zero node overlaps"
    );
}

// Line hops

fn hop_edge(id: &str, polyline: Vec<Point>) -> graphfu_engine::EdgeLayout {
    graphfu_engine::EdgeLayout {
        id: id.to_owned(),
        source: EndpointRef::node(format!("{id}-src")),
        target: EndpointRef::node(format!("{id}-dst")),
        label: None,
        label_pos: None,
        directed: true,
        bidirectional: false,
        polyline,
        style: EdgeVisualStyle::default(),
    }
}

#[given(
    expr = "a {int}x{int} canvas with a horizontal directed edge at y {float} from x {float} to x {float}"
)]
fn hop_canvas_with_horizontal_edge(
    world: &mut TestWorld,
    w: i32,
    h: i32,
    y: f64,
    x0: f64,
    x1: f64,
) {
    world.hop_layout = Some(LayoutResult {
        winning_strategy: StrategyKind::default(),
        canvas: Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
        nodes: Vec::new(),
        ports: Vec::new(),
        edges: vec![hop_edge("h", vec![Point { x: x0, y }, Point { x: x1, y }])],
        portfolio_score: 0.0,
    });
}

#[given(expr = "vertical edges crossing at x {string} from y {float} to y {float}")]
fn hop_vertical_edges(world: &mut TestWorld, xs: String, y0: f64, y1: f64) {
    let layout = world.hop_layout.as_mut().expect("canvas step first");
    for (i, x) in xs.split(',').enumerate() {
        let x: f64 = x.trim().parse().expect("numeric x");
        layout.edges.push(hop_edge(
            &format!("v{i}"),
            vec![Point { x, y: y0 }, Point { x, y: y1 }],
        ));
    }
}

#[given(expr = "a leaf node box {string}")]
fn hop_leaf_boxes(world: &mut TestWorld, boxes: String) {
    let layout = world.hop_layout.as_mut().expect("canvas step first");
    if boxes == "none" {
        return;
    }
    for (i, b) in boxes.split(';').enumerate() {
        let v: Vec<f64> = b.split(',').map(|n| n.trim().parse().unwrap()).collect();
        layout.nodes.push(NodeLayout {
            id: format!("box{i}"),
            parent_id: None,
            is_container: false,
            label: String::new(),
            shape: NodeShape::Rectangle,
            bbox: Rect::new(v[0], v[1], v[2], v[3]),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        });
    }
}

#[when(expr = "I plan line hops with radius {float}")]
fn plan_line_hops(world: &mut TestWorld, radius: f64) {
    let layout = world.hop_layout.as_ref().expect("layout built");
    world.hop_plan = Some(graphfu_engine::hops::plan_hops(layout, radius, 0.0));
}

#[then(expr = "the horizontal edge has {int} planned hops and the first hop points {string}")]
fn assert_planned_hops(world: &mut TestWorld, count: usize, dir: String) {
    let plan = world.hop_plan.as_ref().unwrap();
    let hops: Vec<_> = plan[0].iter().flatten().collect();
    assert_eq!(hops.len(), count, "planned hops: {hops:?}");
    if count > 0 {
        let expect_up = match dir.as_str() {
            "up" => true,
            "down" => false,
            other => panic!("unexpected direction `{other}`"),
        };
        assert_eq!(hops[0].up, expect_up, "{hops:?}");
    }
}

#[then("the vertical edges have no planned hops")]
fn assert_vertical_edges_never_hop(world: &mut TestWorld) {
    let plan = world.hop_plan.as_ref().unwrap();
    assert!(
        plan.iter().skip(1).flatten().all(Vec::is_empty),
        "vertical edges must never hop"
    );
}

#[when("I render the layout to SVG with and without line hops and analyze both")]
fn render_with_and_without_hops(world: &mut TestWorld) {
    let layout = world.hop_layout.as_ref().expect("layout built");
    let hop_svg = render_svg(
        layout,
        &SvgRenderOptions {
            edge_hops: true,
            ..SvgRenderOptions::default()
        },
    );
    let plain_svg = render_svg(
        layout,
        &SvgRenderOptions {
            edge_hops: false,
            ..SvgRenderOptions::default()
        },
    );
    let cfg = AnalyzeConfig::default();
    let hop = analyze_svg_str(&hop_svg, &cfg).unwrap();
    let plain = analyze_svg_str(&plain_svg, &cfg).unwrap();
    world.hop_reports = Some((hop, plain, hop_svg));
}

#[then("the hop SVG contains an arc command and reports 0 edge crossings and 1 edge hop")]
fn assert_hop_svg(world: &mut TestWorld) {
    let (hop, _, svg) = world.hop_reports.as_ref().unwrap();
    assert!(svg.contains(" A "), "expected an SVG arc command:\n{svg}");
    assert_eq!((hop.edge_crossings, hop.edge_hops), (0, 1), "{hop:?}");
}

#[then("the plain SVG reports 1 edge crossing and 0 edge hops")]
fn assert_plain_svg(world: &mut TestWorld) {
    let (_, plain, _) = world.hop_reports.as_ref().unwrap();
    assert_eq!((plain.edge_crossings, plain.edge_hops), (1, 0), "{plain:?}");
}

#[then("the hop SVG contains a flat-top bridge arch and reports 0 edge crossings and 6 edge hops")]
fn assert_wide_hop_svg(world: &mut TestWorld) {
    let (hop, _, svg) = world.hop_reports.as_ref().unwrap();
    assert!(
        svg.matches(" A 6.50 6.50 0 0 1 ").count() >= 2,
        "expected flat-top quarter-arcs in SVG:\n{svg}"
    );
    assert!(
        svg.contains(" 143.50 L "),
        "expected flat bridge deck at y=143.50 in SVG:\n{svg}"
    );
    assert_eq!((hop.edge_crossings, hop.edge_hops), (0, 6), "{hop:?}");
}

#[then("the plain SVG reports 6 edge crossings and 0 edge hops")]
fn assert_plain_wide_svg(world: &mut TestWorld) {
    let (_, plain, _) = world.hop_reports.as_ref().unwrap();
    assert_eq!((plain.edge_crossings, plain.edge_hops), (6, 0), "{plain:?}");
}

#[then("both SVGs report identical bends, orthogonality, and total edge length")]
fn assert_hops_geometry_neutral(world: &mut TestWorld) {
    let (hop, plain, _) = world.hop_reports.as_ref().unwrap();
    assert_eq!(hop.total_edge_bends, plain.total_edge_bends);
    assert!((hop.orthogonality_ratio - plain.orthogonality_ratio).abs() < 1e-6);
    assert!((hop.total_edge_length - plain.total_edge_length).abs() < 0.5);
}

#[then("the hop SVG scores higher than the plain SVG")]
fn assert_hop_scores_higher(world: &mut TestWorld) {
    let (hop, plain, _) = world.hop_reports.as_ref().unwrap();
    assert!(
        hop.overall_score > plain.overall_score,
        "{hop:?} vs {plain:?}"
    );
}

#[when(
    expr = "I lay out presets {string}, {string}, and {string} and score them with and without line hops"
)]
fn score_presets_with_and_without_hops(world: &mut TestWorld, a: String, b: String, c: String) {
    let root = tala_fixtures_dir();
    let engine = PortfolioEngine;
    let cfg = LayoutConfig::default();
    let acfg = AnalyzeConfig::default();
    world.hop_preset_reports.clear();
    for rel in [a, b, c] {
        let source = std::fs::read_to_string(root.join(&rel)).unwrap();
        let doc = parse_graph(SourceFormat::D2, &source).unwrap();
        let layout = engine.layout(&doc, &cfg).unwrap();
        let score = |edge_hops: bool| {
            let svg = render_svg(
                &layout,
                &SvgRenderOptions {
                    edge_hops,
                    ..SvgRenderOptions::default()
                },
            );
            analyze_svg_str(&svg, &acfg).unwrap()
        };
        world
            .hop_preset_reports
            .push((rel, score(true), score(false)));
    }
}

#[then(
    "every preset scores at least as high with line hops and reports identical bends and total edge length"
)]
fn assert_presets_hops_never_hurt(world: &mut TestWorld) {
    assert_eq!(world.hop_preset_reports.len(), 3);
    for (rel, hop, plain) in &world.hop_preset_reports {
        assert!(
            hop.overall_score >= plain.overall_score - 1e-9,
            "{rel}: hops {} < plain {}",
            hop.overall_score,
            plain.overall_score
        );
        assert_eq!(hop.total_edge_bends, plain.total_edge_bends, "{rel}");
        assert!(
            (hop.total_edge_length - plain.total_edge_length).abs() < 1.0,
            "{rel}: {} vs {}",
            hop.total_edge_length,
            plain.total_edge_length
        );
    }
}

#[given(expr = "the horizontal edge is stroked {string}")]
fn stroke_horizontal_edge(world: &mut TestWorld, color: String) {
    let layout = world.hop_layout.as_mut().expect("canvas step first");
    layout.edges[0].style.stroke = Some(color);
}

#[then(expr = "the edge references an arrow marker filled {string}")]
fn assert_arrow_marker_color(world: &mut TestWorld, color: String) {
    let (_, _, svg) = world.hop_reports.as_ref().unwrap();
    let marker_ref = svg
        .split("marker-end=\"url(#")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .expect("edge must reference an end marker");
    let marker_start = svg
        .find(&format!("<marker id=\"{marker_ref}\""))
        .unwrap_or_else(|| panic!("marker `{marker_ref}` must be defined"));
    let (marker_body, _) = svg
        .get(marker_start..)
        .and_then(|rest| rest.split_once("</marker>"))
        .unwrap();
    assert!(
        marker_body.contains(&format!("fill=\"{color}\"")),
        "marker `{marker_ref}` must be filled {color}: {marker_body}"
    );
}

// Ranker, spacing race, arrow runs

fn rank_layout(vertical_x: f64, y0: f64, y1: f64) -> f64 {
    let horizontal = hop_edge(
        "h",
        vec![Point { x: 20.0, y: 150.0 }, Point { x: 380.0, y: 150.0 }],
    );
    let vertical = hop_edge(
        "v",
        vec![
            Point {
                x: vertical_x,
                y: y0,
            },
            Point {
                x: vertical_x,
                y: y1,
            },
        ],
    );
    graphfu_engine::layout::scorer::rank_routed_candidate(
        &[],
        &[horizontal, vertical],
        FlowDirection::Right,
        None,
    )
}

#[when("I rank a hoppable crossing, a blocked crossing, and an uncrossed layout")]
fn rank_hop_layouts(world: &mut TestWorld) {
    let hoppable = rank_layout(200.0, 20.0, 280.0);
    let blocked = rank_layout(372.0, 20.0, 280.0);
    let uncrossed = rank_layout(200.0, 20.0, 140.0);
    world.rank_scores = Some((uncrossed, hoppable, blocked));
}

#[then("the rank order is uncrossed above hoppable above blocked")]
fn assert_rank_order(world: &mut TestWorld) {
    let (uncrossed, hoppable, blocked) = world.rank_scores.unwrap();
    assert!(
        uncrossed > hoppable && hoppable > blocked,
        "uncrossed {uncrossed}, hoppable {hoppable}, blocked {blocked}"
    );
}

fn canvas_area(layout: &LayoutResult) -> f64 {
    layout.canvas.width * layout.canvas.height
}

#[when(
    expr = "I lay out presets {string}, {string}, and {string} with and without the spacing race"
)]
fn layout_with_and_without_spacing_race(world: &mut TestWorld, a: String, b: String, c: String) {
    let root = tala_fixtures_dir();
    let acfg = AnalyzeConfig::default();
    world.spacing_runs.clear();
    for rel in [a, b, c] {
        let source = std::fs::read_to_string(root.join(&rel)).unwrap();
        let doc = parse_graph(SourceFormat::D2, &source).unwrap();
        let raced = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap();
        let unraced = PortfolioEngine
            .layout(
                &doc,
                // Only the spacing race is off: the structure and router races still run, so
                // the comparison isolates what tighter and looser spacing adds.
                &LayoutConfig {
                    spacing_scales: vec![1.0],
                    ..LayoutConfig::default()
                },
            )
            .unwrap();
        let opts = SvgRenderOptions::default();
        let raced_report = analyze_svg_str(&render_svg(&raced, &opts), &acfg).unwrap();
        let unraced_report = analyze_svg_str(&render_svg(&unraced, &opts), &acfg).unwrap();
        world
            .spacing_runs
            .push((rel, raced, unraced, raced_report, unraced_report));
    }
}

#[then(
    "the raced layouts have a mean canvas area at most 95 percent of the unraced layouts and no more edge-node, node, or label overlaps"
)]
fn assert_spacing_race_denser(world: &mut TestWorld) {
    let n = f64::from(u32::try_from(world.spacing_runs.len()).unwrap());
    let raced: f64 = world
        .spacing_runs
        .iter()
        .map(|r| canvas_area(&r.1))
        .sum::<f64>()
        / n;
    let unraced: f64 = world
        .spacing_runs
        .iter()
        .map(|r| canvas_area(&r.2))
        .sum::<f64>()
        / n;
    assert!(
        raced <= 0.95 * unraced,
        "mean raced area {raced:.0} vs unraced {unraced:.0} ({:.1}%)",
        100.0 * raced / unraced
    );
    for (rel, _, _, rr, ur) in &world.spacing_runs {
        let defects = |r: &LayoutQualityReport| {
            r.edge_node_overlaps
                .saturating_add(r.node_overlaps)
                .saturating_add(r.label_overlaps)
        };
        assert!(
            defects(rr) <= defects(ur),
            "{rel}: raced defects {} > unraced {}",
            defects(rr),
            defects(ur)
        );
    }
}

#[when(expr = "I route presets {string}, {string}, {string}, and {string}")]
fn route_presets_for_arrow_runs(world: &mut TestWorld, a: String, b: String, c: String, d: String) {
    let root = tala_fixtures_dir();
    world.routed_presets.clear();
    for rel in [a, b, c, d] {
        let source = std::fs::read_to_string(root.join(&rel)).unwrap();
        let doc = parse_graph(SourceFormat::D2, &source).unwrap();
        let layout = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap();
        world.routed_presets.push((rel, layout));
    }
}

#[then(expr = "no directed edge ends in a straight run shorter than {int} px")]
fn assert_arrow_runs(world: &mut TestWorld, min_px: i32) {
    let min_px = f64::from(min_px);
    let mut offenders = Vec::new();
    for (rel, layout) in &world.routed_presets {
        for edge in &layout.edges {
            let n = edge.polyline.len();
            if n < 2 {
                continue;
            }
            let run = |a: Point, b: Point| (a.x - b.x).abs() + (a.y - b.y).abs();
            if edge.directed
                && run(
                    edge.polyline[n.saturating_sub(2)],
                    edge.polyline[n.saturating_sub(1)],
                ) < min_px
            {
                offenders.push(format!("{rel}:{} (end)", edge.id));
            }
            if edge.bidirectional && run(edge.polyline[0], edge.polyline[1]) < min_px {
                offenders.push(format!("{rel}:{} (start)", edge.id));
            }
        }
    }
    assert!(offenders.is_empty(), "short arrow runs: {offenders:?}");
}

#[when("I lay out every examples/diagrams corpus diagram with and without the spacing race")]
fn lay_out_corpus_with_and_without_race(world: &mut TestWorld) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/diagrams");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "d2"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 50, "expected the 50-diagram corpus");
    let acfg = AnalyzeConfig::default();
    let opts = SvgRenderOptions::default();
    world.spacing_runs.clear();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let doc = parse_graph(SourceFormat::D2, &std::fs::read_to_string(&path).unwrap()).unwrap();
        let raced = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap();
        let unraced = PortfolioEngine
            .layout(
                &doc,
                // Only the spacing race is off: the structure and router races still run, so
                // the comparison isolates what tighter and looser spacing adds.
                &LayoutConfig {
                    spacing_scales: vec![1.0],
                    ..LayoutConfig::default()
                },
            )
            .unwrap();
        let rr = analyze_svg_str(&render_svg(&raced, &opts), &acfg).unwrap();
        let ur = analyze_svg_str(&render_svg(&unraced, &opts), &acfg).unwrap();
        world.spacing_runs.push((name, raced, unraced, rr, ur));
    }
}

#[when("I lay out and score every examples/diagrams corpus diagram")]
fn lay_out_and_score_corpus(world: &mut TestWorld) {
    let paths = corpus_diagram_paths();
    let acfg = AnalyzeConfig::default();
    world.corpus_scores = paths
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let doc =
                parse_graph(SourceFormat::D2, &std::fs::read_to_string(path).unwrap()).unwrap();
            let layout = PortfolioEngine
                .layout(&doc, &LayoutConfig::default())
                .unwrap();
            let report =
                analyze_svg_str(&render_svg(&layout, &SvgRenderOptions::default()), &acfg).unwrap();
            (name, report.overall_score)
        })
        .collect();
}

fn corpus_diagram_paths() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/diagrams");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "d2"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 50, "expected the 50-diagram corpus");
    paths
}

#[when(
    "I rank every race candidate of every examples/diagrams corpus diagram with the engine and the analyzer"
)]
fn rank_corpus_candidates_both_ways(world: &mut TestWorld) {
    let paths = corpus_diagram_paths();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let acfg = AnalyzeConfig::default();
                while let Some(path) =
                    paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    let doc =
                        parse_graph(SourceFormat::D2, &std::fs::read_to_string(path).unwrap())
                            .unwrap();
                    let mut ranks: Vec<(f64, f64)> = Vec::new();
                    PortfolioEngine
                        .layout_with_candidates(
                            &doc,
                            &LayoutConfig::default(),
                            |_, rank, candidate: &LayoutResult| {
                                let svg = render_svg(candidate, &SvgRenderOptions::default());
                                let (_, terms) = analyze_svg_str_with_terms(&svg, &acfg).unwrap();
                                let pair = (rank, terms.score());
                                let seen = ranks.iter().any(|&(r, a)| {
                                    (r - pair.0).abs() < 1e-9 && (a - pair.1).abs() < 1e-9
                                });
                                if !seen {
                                    ranks.push(pair);
                                }
                            },
                        )
                        .unwrap();
                    results.lock().unwrap().push((name, ranks));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.0.cmp(&b.0));
    world.corpus_candidate_ranks = results;
}

#[then(
    expr = "the engine orders at least {float}% of the candidate pairs the analyzer separates by more than {float} points the same way"
)]
fn assert_ranker_agrees_with_analyzer(world: &mut TestWorld, min_pct: f64, margin: f64) {
    let (mut agree, mut total) = (0_usize, 0_usize);
    let mut worst: Vec<(f64, String)> = Vec::new();
    for (name, ranks) in &world.corpus_candidate_ranks {
        for (i, &(ra, aa)) in ranks.iter().enumerate() {
            for &(rb, ab) in ranks.iter().skip(i.saturating_add(1)) {
                if (aa - ab).abs() <= margin {
                    continue;
                }
                total = total.saturating_add(1);
                if (aa > ab) == (ra > rb) {
                    agree = agree.saturating_add(1);
                } else {
                    worst.push((
                        (aa - ab).abs(),
                        format!("{name}: analyzer {aa:.1} vs {ab:.1}, engine {ra:.1} vs {rb:.1}"),
                    ));
                }
            }
        }
    }
    assert!(total > 1000, "too few separated candidate pairs ({total})");
    let pct = 100.0 * agree.to_f64() / total.to_f64();
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    worst.truncate(10);
    assert!(
        pct >= min_pct,
        "the engine ranker orders only {pct:.1}% of {total} candidate pairs like the analyzer; \
         largest disagreements: {worst:#?}"
    );
}

/// Per-diagram analyzer scores the corpus must keep. Regenerate with
/// `UPDATE_CORPUS_BASELINE=1 cargo test -p graphfu-engine --test features` after a deliberate,
/// reviewed change in scores.
fn corpus_baseline_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/corpus-scores.tsv")
}

#[then(expr = "no corpus diagram scores more than {float} points below its checked-in baseline")]
fn assert_corpus_scores_hold(world: &mut TestWorld, tolerance: f64) {
    let path = corpus_baseline_path();
    if std::env::var_os("UPDATE_CORPUS_BASELINE").is_some() {
        let mut out = String::from(
            "# Analyzer overall_score per corpus diagram (examples/diagrams), default config.\n\
             # Guarded by the engine_foundation corpus baseline scenario; regenerate with\n\
             # UPDATE_CORPUS_BASELINE=1 only for a reviewed change.\n",
        );
        for (name, score) in &world.corpus_scores {
            writeln!(out, "{name}\t{score:.2}").unwrap();
        }
        std::fs::write(&path, out).unwrap();
        return;
    }
    let baseline: BTreeMap<String, f64> = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let (name, score) = l.split_once('\t').unwrap();
            (name.to_owned(), score.trim().parse().unwrap())
        })
        .collect();
    assert_eq!(
        baseline.len(),
        world.corpus_scores.len(),
        "baseline and corpus differ in size"
    );
    let dropped: Vec<String> = world
        .corpus_scores
        .iter()
        .filter_map(|(name, score)| {
            let base = *baseline
                .get(name)
                .unwrap_or_else(|| panic!("{name} missing from the baseline"));
            (*score < base - tolerance).then(|| format!("{name}: {base:.2} -> {score:.2}"))
        })
        .collect();
    assert!(
        dropped.is_empty(),
        "corpus diagrams scored below their baseline: {dropped:#?}"
    );
}

#[then(
    "no corpus diagram has more edge-node overlaps or collinear edge overlaps with the race than without"
)]
fn assert_race_adds_no_corpus_defects(world: &mut TestWorld) {
    let mut worse = Vec::new();
    for (name, _, _, rr, ur) in &world.spacing_runs {
        if rr.edge_node_overlaps > ur.edge_node_overlaps
            || rr.collinear_edge_overlaps > ur.collinear_edge_overlaps
        {
            worse.push(format!(
                "{name}: edgNd {}->{} colin {}->{}",
                ur.edge_node_overlaps,
                rr.edge_node_overlaps,
                ur.collinear_edge_overlaps,
                rr.collinear_edge_overlaps
            ));
        }
    }
    assert!(
        worse.is_empty(),
        "race regressed {}: {worse:#?}",
        worse.len()
    );
}

#[when(
    expr = "I lay out corpus diagrams {string} and {string} and analyze them next to the vendored TALA renders"
)]
fn lay_out_large_corpus_vs_tala(world: &mut TestWorld, a: String, b: String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let acfg = AnalyzeConfig::default();
    world.compact_runs.clear();
    for id in [a, b] {
        let source = std::fs::read_dir(root.join("diagrams"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.extension().is_some_and(|x| x == "d2")
                    && p.file_name().unwrap().to_string_lossy().starts_with(&id)
            })
            .unwrap_or_else(|| panic!("no corpus diagram {id}"));
        let doc = parse_graph(SourceFormat::D2, &std::fs::read_to_string(source).unwrap()).unwrap();
        let layout = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap();
        let ours =
            analyze_svg_str(&render_svg(&layout, &SvgRenderOptions::default()), &acfg).unwrap();
        let tala = analyze_svg_file(root.join(format!("svgs/{id}_tala.svg")), &acfg).unwrap();
        world.compact_runs.push((id, ours, tala));
    }
}

#[then("each engine canvas area and edge length ratio is within 1.3x of TALA's")]
fn assert_compact_vs_tala(world: &mut TestWorld) {
    let mut bad = Vec::new();
    for (id, ours, tala) in &world.compact_runs {
        let area = |r: &LayoutQualityReport| r.canvas_width * r.canvas_height;
        let area_ratio = area(ours) / area(tala);
        let len_ratio = ours.edge_length_ratio / tala.edge_length_ratio;
        let mean_len_ratio = (ours.edge_length_ratio * area(ours).sqrt())
            / (tala.edge_length_ratio * area(tala).sqrt());
        let edge_ok = len_ratio <= 1.3
            || (mean_len_ratio <= 1.3 && ours.compactness_score >= tala.compactness_score);
        if area_ratio > 1.3 || !edge_ok {
            bad.push(format!(
                "{id}: area x{area_ratio:.2}, edge length x{len_ratio:.2} (mean x{mean_len_ratio:.2}, compact {:.3} vs {:.3})",
                ours.compactness_score, tala.compactness_score,
            ));
        }
    }
    assert!(bad.is_empty(), "not compact enough: {bad:?}");
}

#[when(expr = "I lay out presets {string} and {string} next to the vendored TALA renders")]
fn lay_out_presets_vs_tala(world: &mut TestWorld, a: String, b: String) {
    let root = tala_fixtures_dir();
    let acfg = AnalyzeConfig::default();
    world.compact_runs.clear();
    for name in [a, b] {
        let dir = root.join(&name);
        let doc = parse_graph(
            SourceFormat::D2,
            &std::fs::read_to_string(dir.join("source.d2")).unwrap(),
        )
        .unwrap();
        let layout = PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap();
        let ours =
            analyze_svg_str(&render_svg(&layout, &SvgRenderOptions::default()), &acfg).unwrap();
        let tala = analyze_svg_file(dir.join("tala.svg"), &acfg).unwrap();
        world.compact_runs.push((name, ours, tala));
    }
}

#[then(
    "each engine preset compactness score is at least TALA's with zero edge-node, collinear, or label overlaps"
)]
fn assert_preset_compact_vs_tala(world: &mut TestWorld) {
    assert!(!world.compact_runs.is_empty(), "no preset runs recorded");
    let mut bad = Vec::new();
    for (name, ours, tala) in &world.compact_runs {
        if ours.compactness_score + 1e-6 < tala.compactness_score
            || ours.edge_node_overlaps > 0
            || ours.collinear_edge_overlaps > 0
            || ours.label_overlaps > 0
        {
            bad.push(format!(
                "{name}: compactness {:.3} vs TALA {:.3}, edgNd={}, colin={}, lblOv={}",
                ours.compactness_score,
                tala.compactness_score,
                ours.edge_node_overlaps,
                ours.collinear_edge_overlaps,
                ours.label_overlaps,
            ));
        }
    }
    assert!(bad.is_empty(), "preset compactness/defect failure: {bad:?}");
}

#[when(expr = "I lay out corpus diagrams {string} and {string} with the layered strategy")]
fn lay_out_corpus_with_layered(world: &mut TestWorld, a: String, b: String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cfg = LayoutConfig {
        strategy: StrategyKind::Layered,
        ..LayoutConfig::default()
    };
    world.layered_runs.clear();
    for id in [a, b] {
        let source = std::fs::read_dir(root.join("diagrams"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.extension().is_some_and(|x| x == "d2")
                    && p.file_name().unwrap().to_string_lossy().starts_with(&id)
            })
            .unwrap_or_else(|| panic!("no corpus diagram {id}"));
        let doc = parse_graph(SourceFormat::D2, &std::fs::read_to_string(source).unwrap()).unwrap();
        let layout = PortfolioEngine.layout(&doc, &cfg).unwrap();
        world.layered_runs.push((id, layout));
    }
}

#[then(
    expr = "each layered layout has no edge-node overlaps and is narrower than its pre-audit width: {string} {float} px, {string} {float} px"
)]
fn assert_layered_narrower_than_baseline(
    world: &mut TestWorld,
    id_a: String,
    max_a: f64,
    id_b: String,
    max_b: f64,
) {
    assert_eq!(world.layered_runs.len(), 2, "expected two layered runs");
    let acfg = AnalyzeConfig::default();
    let mut bad = Vec::new();
    for (id, layout) in &world.layered_runs {
        let limit = if *id == id_a {
            max_a
        } else if *id == id_b {
            max_b
        } else {
            panic!("no baseline for corpus diagram {id}");
        };
        let report =
            analyze_svg_str(&render_svg(layout, &SvgRenderOptions::default()), &acfg).unwrap();
        if report.edge_node_overlaps > 0 {
            bad.push(format!(
                "{id}: {} edge-node overlaps",
                report.edge_node_overlaps
            ));
        }
        if report.canvas_width >= limit {
            bad.push(format!(
                "{id}: width {:.0} >= {limit:.0}",
                report.canvas_width
            ));
        }
    }
    assert!(bad.is_empty(), "layered placement regressed: {bad:?}");
}

#[when("I lay out a chain a-b-c-d-e plus a lone source x feeding e with network-simplex layering")]
fn lay_out_simplex_chain(world: &mut TestWorld) {
    use graphfu_engine::layout::layered::{PlaceEdge, PlaceItem, layout_layered};
    let items = vec![
        PlaceItem {
            width: 80.0,
            height: 40.0
        };
        6
    ];
    let edges = [
        PlaceEdge::new(0, 1, true),
        PlaceEdge::new(1, 2, true),
        PlaceEdge::new(2, 3, true),
        PlaceEdge::new(3, 4, true),
        PlaceEdge::new(5, 4, true),
    ];
    world.simplex_origins =
        layout_layered(&items, &edges, FlowDirection::Down, 30.0, 40.0, None, true);
}

#[then("x sits in the layer directly above e and the total vertical edge span is minimal")]
fn assert_simplex_chain(world: &mut TestWorld) {
    let o = &world.simplex_origins;
    assert_eq!(o.len(), 6);
    let (x, d, e) = (o[5].y, o[3].y, o[4].y);
    assert!((x - d).abs() < 1.0, "x should share d's layer: x={x} d={d}");
    assert!(x < e, "x must stay above e");
}

#[when("I render the arrow entering the diamond")]
fn render_diamond_attachment(world: &mut TestWorld) {
    let layout = world.hop_layout.as_mut().unwrap();
    layout.nodes[0].shape = NodeShape::Diamond;
    layout.edges[0].target = EndpointRef::node("box0");
    world.rendered_svgs.push((
        "diamond".into(),
        render_svg(
            layout,
            &SvgRenderOptions {
                edge_corner_radius: 6.0,
                edge_hops: true,
                ..SvgRenderOptions::default()
            },
        ),
    ));
}

#[then("its tip touches the sloping side at x 185")]
fn assert_diamond_contact(world: &mut TestWorld) {
    let svg = &world.rendered_svgs.last().unwrap().1;
    assert!(svg.contains("L 185.00 75.00"), "{svg}");
    assert!(svg.contains("refX=\"12\""), "{svg}");
}

#[when("I render the connection with arrows at both ends")]
fn render_short_connection(world: &mut TestWorld) {
    let layout = world.hop_layout.as_mut().unwrap();
    layout.edges[0].bidirectional = true;
    let svg = render_svg(layout, &SvgRenderOptions::default());
    world.rendered_svgs.push(("short".into(), svg));
}

#[then("each arrowhead fits in half the connection")]
fn assert_short_connection(world: &mut TestWorld) {
    let svg = &world.rendered_svgs.last().unwrap().1;
    assert!(svg.contains(r#"markerWidth="4.00" markerHeight="4.00""#));
    assert!(svg.contains(r#"marker-start="url(#gl-arrow-0)" marker-end="url(#gl-arrow-0)""#));
}

#[when("I route a self-loop between two ports on the left side")]
fn route_port_loop(world: &mut TestWorld) {
    use graphfu_engine::PortLayout;
    let layout = world.hop_layout.as_mut().unwrap();
    for (name, y) in [("a", 75.0), ("b", 125.0)] {
        layout.ports.push(PortLayout {
            node_id: "box0".into(),
            port_id: name.into(),
            side: PortSide::Left,
            position: Point::new(100.0, y),
        });
    }
    let endpoint = |key: &str| EndpointRef {
        node_id: "box0".into(),
        port_id: Some(key.into()),
    };
    let spec = EdgeSpec {
        id: "loop".into(),
        source: endpoint("a"),
        target: endpoint("b"),
        directed: true,
        bidirectional: false,
        label: None,
        style: EdgeVisualStyle::default(),
    };
    layout.edges =
        graphfu_engine::layout::routing::route_edges(&layout.nodes, &layout.ports, &[spec]);
    world.rendered_svgs.push((
        "loop".into(),
        render_svg(layout, &SvgRenderOptions::default()),
    ));
}

#[then("the rendered loop leaves and returns at those ports")]
fn assert_port_loop(world: &mut TestWorld) {
    let svg = &world.rendered_svgs.last().unwrap().1;
    assert!(svg.contains("M 100.00 75.00 L 78.00 75.00"));
    assert!(svg.contains("L 78.00 125.00 L 100.00 125.00"));
}

#[when("I lay out the queue worker diagram")]
fn layout_queue_workers(world: &mut TestWorld) {
    let source =
        std::fs::read_to_string(tala_fixtures_dir().join("queue_workers/source.d2")).unwrap();
    let doc = parse_graph(SourceFormat::D2, &source).unwrap();
    world.layout_result = Some(
        PortfolioEngine
            .layout(&doc, &LayoutConfig::default())
            .unwrap(),
    );
}

#[then(expr = "its directed routes spend less than {int} pixels doubling back and returning")]
fn verify_queue_detours(world: &mut TestWorld, limit: u32) {
    let layout = world.layout_result.as_ref().unwrap();
    let detour: f64 = layout
        .edges
        .iter()
        .filter(|e| e.directed)
        .map(|edge| {
            let path = &edge.polyline;
            path.windows(2).map(|s| s[0].manhattan(s[1])).sum::<f64>()
                - path.first().unwrap().manhattan(*path.last().unwrap())
        })
        .sum();
    assert!(detour < f64::from(limit), "total detour was {detour}");
}

#[when("I render the arrow entering a container with a 10 pixel corner radius")]
fn render_container_corner(world: &mut TestWorld) {
    let layout = world.hop_layout.as_mut().unwrap();
    layout.nodes[0].is_container = true;
    layout.nodes[0].style.border_radius = Some(10.0);
    layout.edges[0].target = EndpointRef::node("box0");
    world.rendered_svgs.push((
        "container".into(),
        render_svg(layout, &SvgRenderOptions::default()),
    ));
}

#[then("the rendered container arrow ends at x 102 and y 54")]
fn assert_container_contact(world: &mut TestWorld) {
    assert!(
        world
            .rendered_svgs
            .last()
            .unwrap()
            .1
            .contains("L 102.00 54.00")
    );
}

#[when("I collect the queue worker portfolio candidates")]
fn collect_queue_branches(world: &mut TestWorld) {
    let source =
        std::fs::read_to_string(tala_fixtures_dir().join("queue_workers/source.d2")).unwrap();
    let doc = parse_graph(SourceFormat::D2, &source).unwrap();
    PortfolioEngine
        .layout_with_candidates(&doc, &LayoutConfig::default(), |_, _, drawing| {
            world
                .strategy_results
                .push((drawing.winning_strategy, drawing.clone()));
        })
        .unwrap();
}

#[then("one drawing aligns each pair of parallel tasks and repeats the service layout")]
fn verify_queue_branches(world: &mut TestWorld) {
    assert!(world.strategy_results.iter().any(|(_, layout)| {
        let center = |id: &str| {
            layout
                .nodes
                .iter()
                .find(|n| n.id == id)
                .unwrap()
                .bbox
                .center()
        };
        let mut service_vectors = Vec::new();
        for (group, left, right, hub) in [
            (
                "container_producer_01",
                "task01",
                "task02",
                "queue.producer",
            ),
            (
                "container_producer_02",
                "task01",
                "task02",
                "queue.producer",
            ),
            (
                "container_consumer_01",
                "task01",
                "task02",
                "queue.consumer",
            ),
            (
                "container_consumer_02",
                "task01",
                "task02",
                "queue01.consumer",
            ),
            (
                "container_consumer_02",
                "task03",
                "task04",
                "queue02.consumer",
            ),
        ] {
            let a = center(&format!("{group}.{left}"));
            let b = center(&format!("{group}.{right}"));
            let h = center(&format!("{group}.{hub}"));
            if (a.y - b.y).abs() > 0.01 || a.x >= b.x || h.x < a.x || h.x > b.x {
                return false;
            }
            if group.contains("producer") {
                service_vectors.push(Point::new(a.x - h.x, a.y - h.y));
            }
        }
        service_vectors[0].manhattan(service_vectors[1]) < 0.01
    }));
}

#[when("I render a cylinder labeled Ring Buffer on two lines at 32 pixels")]
fn render_large_cylinder(world: &mut TestWorld) {
    let doc = parse_graph(
        SourceFormat::D2,
        "store: Ring\\nBuffer {\nshape: cylinder\nstyle.font-size: 32\n}",
    )
    .unwrap();
    let layout = PortfolioEngine
        .layout(&doc, &LayoutConfig::default())
        .unwrap();
    world.rendered_svgs.push((
        "store".into(),
        render_svg(&layout, &SvgRenderOptions::default()),
    ));
    world.layout_result = Some(layout);
}

#[then("the first line has room for its ascent below the lid")]
fn check_large_cylinder(world: &mut TestWorld) {
    let rect = world.layout_result.as_ref().unwrap().nodes[0].bbox;
    let svg = &world.rendered_svgs.last().unwrap().1;
    let baseline: f64 = svg
        .split("<text x=\"")
        .nth(1)
        .unwrap()
        .split(" y=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        baseline - 32.0 * 0.8 >= rect.y + 24.0 + 4.0,
        "baseline {baseline}, top {}",
        rect.y
    );
}

#[then("every queue worker edge caption clears its neighboring boxes and frame borders")]
fn check_queue_caption_clearance(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    for edge in &layout.edges {
        let Some(text) = edge.label.as_deref().filter(|text| !text.is_empty()) else {
            continue;
        };
        let pos = edge.label_pos.unwrap();
        let (width, height) = graphfu_engine::layout::sizing::estimate_text_box(text, 11.5);
        let caption = Rect::new(pos.x - width * 0.5, pos.y - height * 0.5, width, height);
        for node in &layout.nodes {
            let bbox = node.bbox;
            let inside_frame = node.is_container
                && caption.x > bbox.x
                && caption.right() < bbox.right()
                && caption.y > bbox.y
                && caption.bottom() < bbox.bottom();
            assert!(
                inside_frame || !caption.overlaps_with_margin(bbox, 0.0),
                "caption {text} on {} intersects {}",
                edge.id,
                node.id
            );
        }
    }
}

#[then("the RabbitMQ and NATS turns lie between Service02 and the store frame")]
fn check_store_channel(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let bounds = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap().bbox;
    let left = bounds("container_producer_02").right();
    let right = bounds("other_store").x;
    for dst in ["other_store.rabbitmq", "other_store.nats"] {
        let edge = layout
            .edges
            .iter()
            .find(|e| e.target.node_id == dst)
            .unwrap();
        assert!(
            edge.polyline.len() >= 4
                && edge.polyline[1..edge.polyline.len().saturating_sub(1)]
                    .iter()
                    .all(|p| p.x > left && p.x < right),
            "{dst}: {:?}",
            edge.polyline
        );
    }
}

#[then("User03 and the Ring Buffer use the middle of their facing sides")]
fn check_center_ports(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    for (id, source) in [("user03", true), ("database", false)] {
        let center = layout
            .nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap()
            .bbox
            .center();
        let end = layout
            .edges
            .iter()
            .find_map(|e| {
                if source && e.source.node_id == id {
                    e.polyline.first()
                } else if !source && e.target.node_id == id {
                    e.polyline.last()
                } else {
                    None
                }
            })
            .unwrap();
        assert!(
            (end.y - center.y).abs() < 1.0,
            "{id}: {end:?}, center {center:?}"
        );
    }
}

#[given("a processing frame with one short path and one two-stage path")]
fn unequal_paths(world: &mut TestWorld) {
    world.synthetic_doc = Some(
        parse_graph(
            SourceFormat::D2,
            "flow: {\ns -> a\na -> j\ns -> b\nb -> c\nc -> j\n}",
        )
        .unwrap(),
    );
}

#[when("I collect its routed layout candidates")]
fn collect_split_candidates(world: &mut TestWorld) {
    PortfolioEngine
        .layout_with_candidates(
            world.synthetic_doc.as_ref().unwrap(),
            &LayoutConfig::default(),
            |_, _, layout| {
                world
                    .strategy_results
                    .push((layout.winning_strategy, layout.clone()));
            },
        )
        .unwrap();
}

#[then(
    "a drawing centers the short path beside the two-stage lane between aligned split and join nodes"
)]
fn check_split_lanes(world: &mut TestWorld) {
    assert!(
        world.strategy_results.iter().any(|(_, layout)| {
            let center = |id: &str| {
                layout
                    .nodes
                    .iter()
                    .find(|n| n.id == id)
                    .unwrap()
                    .bbox
                    .center()
            };
            let [split, short, first, second, join] =
                ["flow.s", "flow.a", "flow.b", "flow.c", "flow.j"].map(center);
            (split.x - join.x).abs() < 0.01
                && (first.x - second.x).abs() < 0.01
                && (short.x - split.x) * (first.x - split.x) < 0.0
                && split.y < first.y
                && first.y < short.y
                && short.y < second.y
                && second.y < join.y
                && (short.y - first.y.midpoint(second.y)).abs() < 0.01
        }),
        "no routed candidate preserved both lanes and centered the shorter branch"
    );
}

#[given(expr = "the {string} bend-budget diagram")]
fn bend_budget_diagram(world: &mut TestWorld, gap: String) {
    let input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/bend-budget")
        .join(format!("{gap}.d2"));
    world.synthetic_doc =
        Some(parse_graph(SourceFormat::D2, &std::fs::read_to_string(input).unwrap()).unwrap());
}

#[when("I select the portfolio layout")]
fn select_portfolio_layout(world: &mut TestWorld) {
    world.layout_result = Some(
        PortfolioEngine
            .layout(
                world.synthetic_doc.as_ref().unwrap(),
                &LayoutConfig::default(),
            )
            .unwrap(),
    );
}

#[then(expr = "the orders row connects to the worker with {int} bends and a clear arrow approach")]
fn selected_bend_budget(world: &mut TestWorld, bends: usize) {
    let layout = world.layout_result.as_ref().unwrap();
    let edge = &layout.edges[0];
    let node = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap().bbox;
    let orders = node("orders");
    let worker = node("worker");
    let points = &edge.polyline;
    let port = layout
        .ports
        .iter()
        .find(|p| p.node_id == "orders" && p.port_id == "id")
        .unwrap();
    assert_eq!(points[0], Point::new(orders.right(), port.position.y));
    assert_eq!(points.len().saturating_sub(2), bends, "route {points:?}");
    let &[before, end] = points.last_chunk().unwrap();
    assert!(before.manhattan(end) >= 14.0);
    if bends == 1 {
        assert_eq!(end, Point::new(worker.center().x, worker.y));
        assert_eq!(before, Point::new(end.x, port.position.y));
    } else {
        let cache = node("cache").expand(5.0);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(
                a.x.max(b.x) <= cache.x
                    || a.x.min(b.x) >= cache.right()
                    || a.y.max(b.y) <= cache.y
                    || a.y.min(b.y) >= cache.bottom()
            );
        }
        assert_eq!(end, Point::new(worker.x, worker.center().y));
    }
}

#[given(expr = "a frame flowing {string} with a fork inside one of two branches")]
fn nested_fork(world: &mut TestWorld, direction: String) {
    let source = format!(
        "direction: {direction}\nflow: {{\ns -> solo -> j\ns -> fork\nfork -> a -> merge\nfork -> b -> merge\nmerge -> j\n}}"
    );
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, &source).unwrap());
}

#[then("a drawing aligns both fork-join pairs and keeps the inner lanes beside the outer sibling")]
fn nested_lanes(world: &mut TestWorld) {
    let right = world.synthetic_doc.as_ref().unwrap().direction == FlowDirection::Right;
    assert!(
        world.strategy_results.iter().any(|(_, layout)| {
            let [split, solo, fork, first, second, merge, join] =
                ["s", "solo", "fork", "a", "b", "merge", "j"].map(|id| {
                    let r = layout
                        .nodes
                        .iter()
                        .find(|n| n.id == format!("flow.{id}"))
                        .unwrap()
                        .bbox;
                    let p = r.center();
                    if right {
                        (p.y, p.x, r.height * 0.5)
                    } else {
                        (p.x, p.y, r.width * 0.5)
                    }
                });
            (split.0 - join.0).abs() < 0.01
                && (fork.0 - merge.0).abs() < 0.01
                && (first.1 - second.1).abs() < 0.01
                && (solo.1 - fork.1.midpoint(merge.1)).abs() < 0.01
                && split.1 < fork.1
                && fork.1 < first.1
                && first.1 < merge.1
                && merge.1 < join.1
                && (first.0 - fork.0) * (second.0 - fork.0) < 0.0
                && ((solo.0 + solo.2 < (first.0 - first.2).min(second.0 - second.2))
                    || (solo.0 - solo.2 > (first.0 + first.2).max(second.0 + second.2)))
        }),
        "no candidate kept the nested branches in their own lane"
    );
}

#[given(
    expr = "a {string} pipeline with an incoming request, unequal parallel branches, and a continuation"
)]
fn pipeline_fork(world: &mut TestWorld, direction: String) {
    let source = format!(
        "direction: {direction}\nflow: {{\nrequest -> split\nsplit -> short -> join\nsplit -> first -> second -> join\njoin -> next\n}}"
    );
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, &source).unwrap());
}

#[then("a drawing keeps the leads straight and centers the shorter branch beside the longer one")]
fn verify_pipeline_fork(world: &mut TestWorld) {
    let direction = world.synthetic_doc.as_ref().unwrap().direction;
    assert!(
        world.strategy_results.iter().any(|(_, layout)| {
            let [request, split, short, first, second, join, next] = [
                "request", "split", "short", "first", "second", "join", "next",
            ]
            .map(|id| {
                let center = layout
                    .nodes
                    .iter()
                    .find(|node| node.id == format!("flow.{id}"))
                    .unwrap()
                    .bbox
                    .center();
                match direction {
                    FlowDirection::Down => (center.x, center.y),
                    FlowDirection::Up => (center.x, -center.y),
                    FlowDirection::Right => (center.y, center.x),
                    FlowDirection::Left => (center.y, -center.x),
                }
            });
            let straight = |src, dst| {
                layout.edges.iter().any(|e| {
                    e.source.node_id == src && e.target.node_id == dst && e.polyline.len() == 2
                })
            };
            [request, join, next]
                .iter()
                .all(|p| (p.0 - split.0).abs() < 0.01)
                && [request, split, first, short, second, join, next]
                    .windows(2)
                    .all(|pair| pair[0].1 < pair[1].1)
                && (first.0 - second.0).abs() < 0.01
                && (short.0 - split.0) * (first.0 - split.0) < 0.0
                && (short.1 - first.1.midpoint(second.1)).abs() < 0.01
                && straight("flow.request", "flow.split")
                && straight("flow.join", "flow.next")
        }),
        "no routed candidate kept the split–join region aligned with its pipeline"
    );
}

#[given(expr = "three parallel workers in {string} with {string} collector ports")]
fn worker_port_order(world: &mut TestWorld, scope: String, port: String) {
    let mut source = String::from(
        "prod: {left: 0; top: 0; width: 100; height: 320}\ncollect: {left: 700; top: 0; width: 100; height: 320}\n",
    );
    if scope == "staggered" {
        source = source.replace("320", "580").replace("700", "850");
    }
    let prefix = if scope == "flat" {
        ""
    } else {
        source.push_str("workers: {left: 140; top: 0\n");
        "workers."
    };
    for (worker, y) in [("lower", 215), ("upper", 55), ("middle", 135)] {
        let (x, y) = if scope == "staggered" {
            match worker {
                "upper" => (534, 133),
                "middle" => (195, 193),
                _ => (218, 285),
            }
        } else {
            (if prefix.is_empty() { 300 } else { 35 }, y)
        };
        writeln!(
            source,
            "{worker}: {{left: {x}; top: {y}; width: 90; height: 44}}"
        )
        .unwrap();
    }
    if !prefix.is_empty() {
        source.push_str("}\n");
    }
    for worker in ["middle", "lower", "upper"] {
        writeln!(source, "prod -> {prefix}{worker}").unwrap();
    }
    for worker in ["lower", "upper", "middle"] {
        writeln!(source, "{prefix}{worker} -> collect").unwrap();
    }
    let mut doc = parse_graph(SourceFormat::D2, &source).unwrap();
    if port == "named" {
        let collect = doc
            .root_nodes
            .iter_mut()
            .find(|n| n.id == "collect")
            .unwrap();
        collect.ports.push(PortSpec {
            id: "input".into(),
            label: "input".into(),
            order: 0,
            side: PortSide::Left,
        });
        doc.edges
            .iter_mut()
            .find(|e| e.source.node_id.ends_with("middle"))
            .unwrap()
            .target
            .port_id = Some("input".into());
    }
    world.synthetic_doc = Some(doc);
}

#[then(
    "the six wires follow the physical worker order without crossings and respect the collector port"
)]
fn physical_port_order(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let values = ["upper", "middle", "lower"].map(|id| {
        let outgoing = layout
            .edges
            .iter()
            .find(|e| e.source.node_id == "prod" && e.target.node_id.ends_with(id))
            .unwrap();
        let incoming = layout
            .edges
            .iter()
            .find(|e| e.target.node_id == "collect" && e.source.node_id.ends_with(id))
            .unwrap();
        let end = *incoming.polyline.last().unwrap();
        if incoming.target.port_id.is_some() {
            assert_eq!(
                end,
                layout
                    .ports
                    .iter()
                    .find(|p| p.port_id == "input")
                    .unwrap()
                    .position
            );
        }
        (outgoing.polyline[0].y, end.y)
    });
    assert!(
        values
            .windows(2)
            .all(|v| v[0].0 < v[1].0 && v[0].1 < v[1].1),
        "{values:?}"
    );
    let svg = render_svg(layout, &SvgRenderOptions::default());
    let report = analyze_svg_str(&svg, &AnalyzeConfig::default()).unwrap();
    assert_eq!((report.edge_crossings, report.edge_hops), (0, 0));
}

#[given(expr = "an automatic rectangular hub with eight ports on its {string} face")]
fn crowded_hub(world: &mut TestWorld, face: String) {
    let mut doc = parse_graph(SourceFormat::D2, "hub: Hub\nplain: Hub").unwrap();
    let hub = doc.root_nodes.iter_mut().find(|n| n.id == "hub").unwrap();
    let side = if face == "top" {
        PortSide::Top
    } else {
        PortSide::Left
    };
    hub.ports = (0..8)
        .map(|order| PortSpec {
            id: format!("p{order}"),
            label: String::new(),
            side,
            order,
        })
        .collect();
    world.synthetic_doc = Some(doc);
}
#[then("its port row has 20 pixel spacing and the perpendicular dimension matches a plain node")]
fn check_crowded_hub(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let bbox = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap().bbox;
    let hub = bbox("hub");
    let plain = bbox("plain");
    assert!(
        layout
            .ports
            .windows(2)
            .all(|p| p[0].position.manhattan(p[1].position) >= 19.99)
    );
    if layout.ports[0].side == PortSide::Top {
        assert_eq!(hub.height, plain.height);
    } else {
        assert_eq!(hub.width, plain.width);
    }
}

#[given("a broker with three workers of unequal label widths in one frame")]
fn broker_fan(world: &mut TestWorld) {
    world.synthetic_doc=Some(parse_graph(SourceFormat::D2,"tasks: {\nbroker -> index\nbroker -> audit\nbroker -> reporter\nreporter: Long running reporting worker\n}").unwrap());
}
#[then("one candidate gives every worker a separate straight vertical connection to the broker")]
fn broker_visibility(world: &mut TestWorld) {
    assert!(world.strategy_results.iter().any(|(_, layout)| {
        let mut tracks = Vec::new();
        for edge in &layout.edges {
            let [a, b] = edge.polyline.as_slice() else {
                return false;
            };
            if (a.x - b.x).abs() > 0.01 || b.y <= a.y {
                return false;
            }
            tracks.push(a.x);
        }
        tracks.sort_by(f64::total_cmp);
        tracks.len() == 3 && tracks.windows(2).all(|w| w[1] - w[0] >= 12.0)
    }));
}

#[given("a cycle with a two-step fringe and a separate three-node tree")]
fn disconnected_hola(world: &mut TestWorld) {
    let cycle = "a -> b -> c -> a\nc -> d -> e";
    world.synthetic_doc =
        Some(parse_graph(SourceFormat::D2, &format!("{cycle}\nx -> y\nx -> z")).unwrap());
    world
        .parsed_corpus
        .push(parse_graph(SourceFormat::D2, cycle).unwrap());
}
#[when("I lay out both components with HOLA")]
fn disconnected_hola_layout(world: &mut TestWorld) {
    let config = LayoutConfig {
        strategy: StrategyKind::HolaArcol,
        ..LayoutConfig::default()
    };
    for doc in [
        world.synthetic_doc.as_ref().unwrap(),
        &world.parsed_corpus[0],
    ] {
        let layout = PortfolioEngine.layout(doc, &config).unwrap();
        world
            .strategy_results
            .push((StrategyKind::HolaArcol, layout));
    }
}
#[then("the cyclic component retains its standalone geometry and clears the tree")]
fn check_hola_components(world: &mut TestWorld) {
    let both = &world.strategy_results[0].1;
    let alone = &world.strategy_results[1].1;
    let node = |l: &LayoutResult, id: &str| l.nodes.iter().find(|n| n.id == id).unwrap().bbox;
    let anchor = node(both, "a").center();
    let origin = node(alone, "a").center();
    let mut cycle = node(both, "a");
    for id in ["a", "b", "c", "d", "e"] {
        let integrated = node(both, id);
        cycle = cycle.union(integrated);
        let p = integrated.center();
        let q = node(alone, id).center();
        assert!(
            (p.x - anchor.x - q.x + origin.x).abs() < 0.01
                && (p.y - anchor.y - q.y + origin.y).abs() < 0.01,
            "changed relative position for {id}"
        );
    }
    let tree = node(both, "x")
        .union(node(both, "y"))
        .union(node(both, "z"));
    assert!(!tree.overlaps_with_margin(cycle, 1.0));
}

#[given("a frame with unequal split-join branches and an independent monitor cycle")]
fn mixed_pipeline(world: &mut TestWorld) {
    world.synthetic_doc = Some(
        parse_graph(
            SourceFormat::D2,
            "flow: {\ns -> a -> j\ns -> b -> c -> j\nobserve -> record -> ack -> observe\n}",
        )
        .unwrap(),
    );
}
#[then(
    "a drawing keeps the unequal branches centered with the whole monitor cycle outside their bounds"
)]
fn mixed_pipeline_geometry(world: &mut TestWorld) {
    assert!(world.strategy_results.iter().any(|(_, layout)| {
        let rect = |id: &str| {
            layout
                .nodes
                .iter()
                .find(|n| n.id == format!("flow.{id}"))
                .unwrap()
                .bbox
        };
        let [split, short, first, second, join] = ["s", "a", "b", "c", "j"].map(rect);
        let pipeline = split.union(short).union(first).union(second).union(join);
        let monitor = rect("observe").union(rect("record")).union(rect("ack"));
        (split.center().x - join.center().x).abs() < 0.01
            && (first.center().x - second.center().x).abs() < 0.01
            && (short.center().y - first.center().y.midpoint(second.center().y)).abs() < 0.01
            && first.center().y < short.center().y
            && short.center().y < second.center().y
            && !pipeline.overlaps_with_margin(monitor, 1.0)
    }));
}

#[when("I select the portfolio layout with metro routing")]
fn metro_layout(world: &mut TestWorld) {
    let cfg = LayoutConfig {
        routing_style: graphfu_engine::layout::RoutingStyle::Octolinear,
        ..LayoutConfig::default()
    };
    world.layout_result = Some(
        PortfolioEngine
            .layout(world.synthetic_doc.as_ref().unwrap(), &cfg)
            .unwrap(),
    );
}
#[then("a 45 degree segment shortens the connection and both terminal runs clear the arrowhead")]
fn metro_corner(world: &mut TestWorld) {
    let points = &world.layout_result.as_ref().unwrap().edges[0].polyline;
    let terminal = |a: Point, b: Point| {
        ((a.x - b.x).abs() < 0.01 || (a.y - b.y).abs() < 0.01) && a.manhattan(b) >= 14.0
    };
    assert!(points.windows(2).any(|p| {
        let dx = (p[0].x - p[1].x).abs();
        dx >= 8.0 && (dx - (p[0].y - p[1].y).abs()).abs() < 0.01
    }));
    assert!(
        terminal(points[0], points[1])
            && terminal(
                points[points.len().saturating_sub(1)],
                points[points.len().saturating_sub(2)]
            )
    );
}

#[then("the measured horizontal channel between the boxes requires three simultaneous tracks")]
fn check_track_demand(world: &mut TestWorld) {
    let layout = world.hop_layout.as_ref().unwrap();
    let channels = graphfu_engine::layout::compact::channel_loads(layout);
    assert!(channels.iter().any(|gap| gap.horizontal
        && gap.tracks == 3
        && gap.first == layout.nodes[0].id
        && gap.second == layout.nodes[1].id));
}

#[given("a six-stage pipeline with several cycles closed by the same feedback link")]
fn cycle_pipeline(world: &mut TestWorld) {
    let source = "a\nb\nc\nd\ne\nf\na -> b\na -> c\na -> e\na -> f\nb -> f\nc -> b\nc -> d\nc -> e\nc -> f\nd -> f\nf -> a\nf -> e";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, source).unwrap());
}
#[when("I run the layered strategy on the pipeline")]
fn cycle_layered(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    let layout = PortfolioEngine
        .layout(
            doc,
            &LayoutConfig {
                strategy: StrategyKind::Layered,
                ..LayoutConfig::default()
            },
        )
        .unwrap();
    world.layout_result = Some(layout);
}
#[then("all directed connections except the feedback link advance to a later layer")]
fn cycle_feedback(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let coord = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap()
            .bbox
            .center()
            .y
    };
    let back: Vec<_> = layout
        .edges
        .iter()
        .filter(|e| coord(&e.source.node_id) >= coord(&e.target.node_id))
        .map(|e| (e.source.node_id.as_str(), e.target.node_id.as_str()))
        .collect();
    assert_eq!(back, vec![("f", "a")]);
}

fn parse_rect(s: &str) -> Rect {
    let v: Vec<f64> = s.split(',').map(|n| n.trim().parse().unwrap()).collect();
    Rect::new(v[0], v[1], v[2], v[3])
}

#[given(
    expr = "a titled frame {string} holding leaves {string} at {string} and {string} at {string}"
)]
fn titled_frame(
    world: &mut TestWorld,
    frame: String,
    a: String,
    ra: String,
    b: String,
    rb: String,
) {
    let node = |id: &str, parent: Option<&str>, container: bool, label: &str, r: Rect| NodeLayout {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        is_container: container,
        label: label.to_owned(),
        shape: NodeShape::Rectangle,
        bbox: r,
        detail_lines: Vec::new(),
        style: VisualStyle::default(),
    };
    let f = parse_rect(&frame);
    world.hop_layout = Some(LayoutResult {
        winning_strategy: StrategyKind::default(),
        canvas: Rect::new(0.0, 0.0, f.right() + 40.0, f.bottom() + 40.0),
        nodes: vec![
            node("frame", None, true, "Frame", f),
            node(
                &format!("frame.{a}"),
                Some("frame"),
                false,
                &a,
                parse_rect(&ra),
            ),
            node(
                &format!("frame.{b}"),
                Some("frame"),
                false,
                &b,
                parse_rect(&rb),
            ),
        ],
        ports: Vec::new(),
        edges: Vec::new(),
        portfolio_score: 0.0,
    });
}

#[given(expr = "an edge from {word} to {word} routed through {string}")]
fn routed_edge(world: &mut TestWorld, a: String, b: String, pts: String) {
    let layout = world.hop_layout.as_mut().unwrap();
    let polyline = pts
        .split(';')
        .map(|p| {
            let v: Vec<f64> = p.split(',').map(|n| n.trim().parse().unwrap()).collect();
            Point::new(v[0], v[1])
        })
        .collect();
    let mut edge = hop_edge("e", polyline);
    edge.source.node_id = format!("frame.{a}");
    edge.target.node_id = format!("frame.{b}");
    layout.edges.push(edge);
}

#[when("I clear header lanes")]
fn clear_lanes(world: &mut TestWorld) {
    let layout = world.hop_layout.as_mut().unwrap();
    graphfu_engine::layout::routing::clear_header_lanes(&mut layout.edges, &layout.nodes);
}

#[then("the frame header has no edge-node hit and the edge still joins both leaves orthogonally")]
fn header_lane_clear(world: &mut TestWorld) {
    let layout = world.hop_layout.as_ref().unwrap();
    let defects = graphfu_engine::layout::scorer::defect_vector(&layout.nodes, &layout.edges);
    assert_eq!(
        defects[1], 0,
        "edge-node hits remain: {:?}",
        layout.edges[0].polyline
    );
    let pts = &layout.edges[0].polyline;
    assert_eq!(pts.first(), Some(&Point::new(70.0, 100.0)));
    assert_eq!(pts.last(), Some(&Point::new(330.0, 100.0)));
    assert!(
        pts.windows(2)
            .all(|w| (w[0].x - w[1].x).abs() < 1e-6 || (w[0].y - w[1].y).abs() < 1e-6),
        "{pts:?}"
    );
}

/// Whether a candidate drawn with `strategy` under `config` is a rewritten (feedback-aware)
/// stress expert rather than its classic placement.
const fn is_rewritten_stress(strategy: StrategyKind, config: &LayoutConfig) -> bool {
    matches!(
        strategy,
        StrategyKind::ConstrainedStress | StrategyKind::HolaArcol
    ) && !config.classic_placement
}

#[when(expr = "I race the portfolio on cyclic corpus diagrams {string}")]
fn race_cyclic_corpus(world: &mut TestWorld, ids_csv: String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/diagrams");
    world.cyclic_comparisons.clear();
    for raw_id in ids_csv.split(',') {
        let id = raw_id.trim().to_owned();
        let source = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.extension().is_some_and(|x| x == "d2")
                    && p.file_name().unwrap().to_string_lossy().starts_with(&id)
            })
            .unwrap_or_else(|| panic!("no corpus diagram {id}"));
        let doc = parse_graph(SourceFormat::D2, &std::fs::read_to_string(source).unwrap()).unwrap();
        let mut seen: Vec<(f64, StrategyKind, bool)> = Vec::new();
        let port = PortfolioEngine
            .layout_with_candidates(
                &doc,
                &LayoutConfig::default(),
                |cfg: &LayoutConfig, rank: f64, res: &LayoutResult| {
                    seen.push((
                        rank.clamp(0.0, 100.0),
                        res.winning_strategy,
                        is_rewritten_stress(res.winning_strategy, cfg),
                    ));
                },
            )
            .unwrap();
        let winner_rank = port.portfolio_score;
        let is_winner = |&(rank, strat, _): &(f64, StrategyKind, bool)| {
            (rank - winner_rank).abs() < 1e-9 && strat == port.winning_strategy
        };
        let rewritten = seen.iter().any(|c| is_winner(c) && c.2);
        let best_other = seen
            .iter()
            .filter(|c| !c.2)
            .map(|c| c.0)
            .fold(f64::NEG_INFINITY, f64::max);
        world.cyclic_comparisons.push((
            id,
            port.winning_strategy,
            rewritten,
            winner_rank,
            best_other,
        ));
    }
}

#[then(
    "every winner is drawn by a rewritten stress expert and outranks every classic-placement candidate"
)]
fn assert_rewritten_stress_wins(world: &mut TestWorld) {
    assert_ne!(world.cyclic_comparisons.len(), 0, "no diagrams were raced");
    for (id, strat, rewritten, rank, best_other) in &world.cyclic_comparisons {
        assert!(
            *rewritten,
            "{id}: winner {strat:?} ({rank:.2}) was not drawn by a rewritten stress expert"
        );
        assert!(
            rank > best_other,
            "{id}: rewritten {strat:?} rank {rank:.2} does not beat the best other candidate {best_other:.2}"
        );
    }
}

#[given("a frame holding a split-join pipeline with cross-links and an unrelated node")]
fn cross_linked_sp_frame(world: &mut TestWorld) {
    let src = "\
direction: down
pipe: {
  split -> step1 -> step2 -> join
  split -> fast -> join
  step1 -> audit
  config -> fast
  notes
}
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, src).unwrap());
}

#[then(
    "a drawing keeps the split-join lanes aligned with cross-links and unrelated nodes outside the region bounds"
)]
fn assert_cross_linked_sp_aligned(world: &mut TestWorld) {
    assert!(
        world.strategy_results.iter().any(|(_, layout)| {
            let rect = |id: &str| {
                layout
                    .nodes
                    .iter()
                    .find(|n| n.id == format!("pipe.{id}"))
                    .unwrap()
                    .bbox
            };
            let [split, step1, step2, fast, join] =
                ["split", "step1", "step2", "fast", "join"].map(rect);
            let sp_bounds = split.union(step1).union(step2).union(fast).union(join);
            (split.center().x - join.center().x).abs() < 0.01
                && (step1.center().x - step2.center().x).abs() < 0.01
                && (fast.center().x - split.center().x) * (step1.center().x - split.center().x)
                    < 0.0
                && fast.center().y > step1.center().y
                && fast.center().y < step2.center().y
                && ["audit", "config", "notes"]
                    .into_iter()
                    .map(rect)
                    .all(|ext| !sp_bounds.overlaps_with_margin(ext, 1.0))
        }),
        "no candidate preserved cross-linked SP alignment cleanly"
    );
}

#[given("a flat two-sided broker fan feeding three workers with a storage continuation")]
fn flat_two_sided_broker_fan(world: &mut TestWorld) {
    let src = "\
direction: down
w1: \"Short\"
w2: \"Medium Worker Node\"
w3: \"Another Worker\"
producer -> broker
broker -> w1
broker -> w2
broker -> w3
w2 -> store
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, src).unwrap());
}

#[then(
    "one candidate widens the broker and routes every connection as a straight zero-bend segment"
)]
fn assert_flat_visibility_straight(world: &mut TestWorld) {
    assert!(
        world.strategy_results.iter().any(|(_, layout)| {
            let Some(broker) = layout.nodes.iter().find(|n| n.id == "broker") else {
                return false;
            };
            let defects =
                graphfu_engine::layout::scorer::defect_vector(&layout.nodes, &layout.edges);
            let all_vertical = layout
                .edges
                .iter()
                .all(|e| e.polyline.len() == 2 && (e.polyline[0].x - e.polyline[1].x).abs() < 0.5);
            if !(broker.bbox.width > 200.0 && defects == [0, 0, 0, 0] && all_vertical) {
                return false;
            }
            let svg = render_svg(layout, &SvgRenderOptions::default());
            let report = analyze_svg_str(&svg, &AnalyzeConfig::default()).unwrap();
            report.edge_crossings == 0 && report.edge_hops == 0
        }),
        "no flat visibility candidate routed all connections as straight zero-bend tracks"
    );
}

#[given("staggered obstacles blocking the L-corner paths between source and destination")]
fn staggered_obstacles_corridor(world: &mut TestWorld) {
    let src = "\
src: {left: 20; top: 0; width: 60; height: 40}
dst: {left: 310; top: 180; width: 60; height: 40}
obs1: {left: 290; top: 0; width: 90; height: 70}
obs2: {left: 20; top: 150; width: 180; height: 60}
src -> dst
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, src).unwrap());
}

#[when("I select both orthogonal and metro portfolio layouts")]
fn run_ortho_and_metro(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    let ortho = PortfolioEngine
        .layout(doc, &LayoutConfig::default())
        .unwrap();
    let metro = PortfolioEngine
        .layout(
            doc,
            &LayoutConfig {
                routing_style: graphfu_engine::layout::RoutingStyle::Octolinear,
                ..LayoutConfig::default()
            },
        )
        .unwrap();
    world.ortho_vs_metro = Some((ortho, metro));
}

#[then(
    "the metro route clears both obstacles with a 45 degree corridor, valid arrowheads, and shorter wire"
)]
fn assert_multi_obstacle_metro_route(world: &mut TestWorld) {
    let (ortho, metro) = world.ortho_vs_metro.as_ref().unwrap();
    let defects = graphfu_engine::layout::scorer::defect_vector(&metro.nodes, &metro.edges);
    assert_eq!(
        defects[1], 0,
        "metro route hit obstacle: {defects:?} {:?}",
        metro.edges[0].polyline
    );
    let len = |pts: &[Point]| -> f64 { pts.windows(2).map(|w| w[0].distance(w[1])).sum() };
    let pts = &metro.edges[0].polyline;
    let ortho_pts = &ortho.edges[0].polyline;
    assert!(
        pts.windows(2).any(|w| {
            let dx = (w[0].x - w[1].x).abs();
            let dy = (w[0].y - w[1].y).abs();
            dx >= 8.0 && (dx - dy).abs() < 0.01
        }),
        "expected 45 degree segment in metro route: {pts:?}"
    );
    let valid_terminal = |a: Point, b: Point| {
        ((a.x - b.x).abs() < 0.01 || (a.y - b.y).abs() < 0.01) && a.manhattan(b) >= 14.0
    };
    assert!(
        valid_terminal(pts[0], pts[1])
            && valid_terminal(
                pts[pts.len().saturating_sub(2)],
                pts[pts.len().saturating_sub(1)]
            ),
        "invalid terminal runs in metro route: {pts:?}"
    );
    assert!(
        len(pts) + 2.0 < len(ortho_pts),
        "metro len {:.1} not shorter than ortho len {:.1}: {pts:?} vs {ortho_pts:?}",
        len(pts),
        len(ortho_pts)
    );
}

#[given("two side-by-side containers with three inverted cross-container edges")]
fn two_containers_inverted(world: &mut TestWorld) {
    let source = "direction: right
left: {
  grid-columns: 1
  a1
  a2
  a3
}
right: {
  grid-columns: 1
  b1
  b2
  b3
}
left.a1 -> right.b3
left.a2 -> right.b2
left.a3 -> right.b1
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, source).unwrap());
}

#[given("two side-by-side containers with vertically offset children and a direct container edge")]
fn two_containers_offset(world: &mut TestWorld) {
    let source = "direction: right
left: {
  direction: down
  top_a -> mid_a -> low_a
}
right: {
  direction: down
  top_b -> mid_b -> bot_b
}
left.top_a -> right.bot_b
left -> right
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, source).unwrap());
}

#[when("I run the layered strategy on the compound diagram")]
fn run_layered_on_compound(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    world.layout_result = Some(
        PortfolioEngine
            .layout(
                doc,
                &LayoutConfig {
                    strategy: StrategyKind::Layered,
                    ..LayoutConfig::default()
                },
            )
            .unwrap(),
    );
}

fn exited_side(poly: &[Point], box_r: Rect, outgoing: bool) -> Option<PortSide> {
    let n = poly.len();
    if n < 2 {
        return None;
    }
    let in_box = |p: Point| {
        p.x >= box_r.x - 0.5
            && p.x <= box_r.right() + 0.5
            && p.y >= box_r.y - 0.5
            && p.y <= box_r.bottom() + 0.5
    };
    for step in 0..n.saturating_sub(1) {
        let (from, to) = if outgoing {
            (poly[step], poly[step.saturating_add(1)])
        } else {
            (
                poly[n.saturating_sub(1).saturating_sub(step)],
                poly[n.saturating_sub(2).saturating_sub(step)],
            )
        };
        if !in_box(from) || in_box(to) {
            continue;
        }
        if (from.y - to.y).abs() <= 1e-3 {
            if to.x > box_r.right() + 0.5 {
                return Some(PortSide::Right);
            }
            if to.x < box_r.x - 0.5 {
                return Some(PortSide::Left);
            }
        } else if (from.x - to.x).abs() <= 1e-3 {
            if to.y > box_r.bottom() + 0.5 {
                return Some(PortSide::Bottom);
            }
            if to.y < box_r.y - 0.5 {
                return Some(PortSide::Top);
            }
        }
    }
    None
}

#[then(
    "the inter-container edges have zero crossings and cross through the facing container borders"
)]
fn assert_untangled_facing_borders(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    let layout = world.layout_result.as_ref().unwrap();
    let svg = render_svg(layout, &SvgRenderOptions::default());
    let report = analyze_svg_str(&svg, &AnalyzeConfig::default()).unwrap();
    assert_eq!(
        report.edge_crossings, 0,
        "expected zero crossings after hierarchy refinement: {report:?}"
    );
    let plans =
        graphfu_engine::layout::hierarchy::assign_container_border_ports(&layout.nodes, &doc.edges);
    assert_eq!(plans.len(), layout.edges.len());
    for (edge, plan) in layout.edges.iter().zip(plans.iter()) {
        if let Some(sb) = &plan.src_border {
            assert_eq!(
                exited_side(&edge.polyline, sb.container_bbox, true),
                Some(sb.side),
                "{}: polyline {:?}",
                edge.id,
                edge.polyline
            );
        }
        if let Some(db) = &plan.dst_border {
            assert_eq!(
                exited_side(&edge.polyline, db.container_bbox, false),
                Some(db.side),
                "{}: polyline {:?}",
                edge.id,
                edge.polyline
            );
        }
    }
}

#[then(
    "the placer assigns facing border ports on both containers and every inter-container edge exits through the facing border"
)]
fn assert_placer_facing_border_ports(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    let layout = world.layout_result.as_ref().unwrap();
    let plans =
        graphfu_engine::layout::hierarchy::assign_container_border_ports(&layout.nodes, &doc.edges);
    let mut inter_count = 0_usize;
    for (spec, (edge, plan)) in doc.edges.iter().zip(layout.edges.iter().zip(plans.iter())) {
        let crosses =
            spec.source.node_id.split('.').next() != spec.target.node_id.split('.').next();
        if !crosses {
            continue;
        }
        inter_count = inter_count.saturating_add(1);
        let sb = plan
            .src_border
            .as_ref()
            .expect("inter-container edge must have placer src_border");
        let db = plan
            .dst_border
            .as_ref()
            .expect("inter-container edge must have placer dst_border");
        assert_eq!(
            exited_side(&edge.polyline, sb.container_bbox, true),
            Some(sb.side),
            "{}: expected exit on {:?}, got {:?}",
            edge.id,
            sb.side,
            edge.polyline
        );
        assert_eq!(
            exited_side(&edge.polyline, db.container_bbox, false),
            Some(db.side),
            "{}: expected entry on {:?}, got {:?}",
            edge.id,
            db.side,
            edge.polyline
        );
    }
    assert!(inter_count >= 2, "expected >= 2 inter-container edges");
}

#[given(expr = "a {string} diagram with an implicit hub connected to {int} workers")]
fn implicit_hub_diagram(world: &mut TestWorld, direction: String, targets: usize) {
    let mut source = format!("direction: {direction}\nhub: Hub\nplain: Hub\n");
    for i in 0..targets {
        writeln!(source, "hub -> w{i}").unwrap();
    }
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, &source).unwrap());
}

#[then(
    "the implicit hub crowded face allows at least 14 pixel spacing per wire while its perpendicular dimension matches a plain node"
)]
fn assert_implicit_hub_growth(world: &mut TestWorld) {
    let doc = world.synthetic_doc.as_ref().unwrap();
    let layout = world.layout_result.as_ref().unwrap();
    let hub = layout.nodes.iter().find(|n| n.id == "hub").unwrap().bbox;
    let plain = layout.nodes.iter().find(|n| n.id == "plain").unwrap().bbox;
    let count = doc.edges.len().to_f64();
    match doc.direction {
        FlowDirection::Down | FlowDirection::Up => {
            assert!(
                hub.width / count >= 14.0,
                "expected crowded width / {count} >= 14, got {hub:?}",
            );
            assert!(
                (hub.height - plain.height).abs() < 1e-6,
                "perpendicular height changed: hub={hub:?} plain={plain:?}"
            );
        }
        FlowDirection::Right | FlowDirection::Left => {
            assert!(
                hub.height / count >= 14.0,
                "expected crowded height / {count} >= 14, got {hub:?}",
            );
            assert!(
                (hub.width - plain.width).abs() < 1e-6,
                "perpendicular width changed: hub={hub:?} plain={plain:?}"
            );
        }
    }
}

#[given("three unequal-length parallel branches feeding a reordered tall collector")]
fn unequal_parallel_branches_collector(world: &mut TestWorld) {
    let source = "\
direction: right
prod: {left: 0; top: 0; width: 100; height: 420}
collect: {left: 850; top: 0; width: 100; height: 420}
upper: {left: 195; top: 111; width: 90; height: 44}
middle: {left: 534; top: 171; width: 90; height: 44}
lower: {left: 218; top: 263; width: 90; height: 44}
prod -> middle
prod -> lower
prod -> upper
lower -> collect
upper -> collect
middle -> collect
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, source).unwrap());
}

#[then("the collector wires arrive in monotonic physical order with 0 crossings")]
fn assert_monotonic_collector_wires(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let ys = ["upper", "middle", "lower"].map(|src| {
        layout
            .edges
            .iter()
            .find(|e| e.source.node_id == src && e.target.node_id == "collect")
            .and_then(|e| e.polyline.last().map(|p| p.y))
            .unwrap()
    });
    assert!(
        ys[0] < ys[1] && ys[1] < ys[2],
        "non-monotonic arrival: {ys:?}"
    );
    let svg = render_svg(layout, &SvgRenderOptions::default());
    let report = analyze_svg_str(&svg, &AnalyzeConfig::default()).unwrap();
    assert_eq!(
        (report.edge_crossings, report.edge_hops),
        (0, 0),
        "{report:?}"
    );
}

#[given("two adjacent implicit leaves with an obstacle blocking the center L-corner")]
fn adjacent_implicit_blocked_center(world: &mut TestWorld) {
    let source = "\
a: {left: 20; top: 20; width: 90; height: 50}
b: {left: 220; top: 120; width: 90; height: 50}
blk_top: {left: 245; top: 10; width: 45; height: 42}
blk_bot: {left: 45; top: 115; width: 45; height: 50}
a -> b
";
    world.synthetic_doc = Some(parse_graph(SourceFormat::D2, source).unwrap());
}

#[then(
    "the connecting edge uses at most 2 bends with at least 14 px arrow run and 0 obstacle hits"
)]
fn assert_local_bend_budget_ok(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().unwrap();
    let edge = layout
        .edges
        .iter()
        .find(|e| e.source.node_id == "a")
        .unwrap();
    let bends = edge.polyline.len().saturating_sub(2);
    assert!(bends <= 2, "expected <= 2 bends, got {:?}", edge.polyline);
    let &[p2, p1] = edge.polyline.last_chunk().unwrap();
    assert!(
        p2.manhattan(p1) >= 14.0,
        "short arrow run {:?}: {:?}",
        p2.manhattan(p1),
        edge.polyline
    );
    let defects = graphfu_engine::layout::scorer::defect_vector(&layout.nodes, &layout.edges);
    assert_eq!(defects[1], 0, "obstacle hits remained: {defects:?}");
}

#[given("tightly spaced leaves joined by a four-point Z edge and a two-point stub")]
fn tight_z_and_stub_diagram(world: &mut TestWorld) {
    let mut layout = LayoutResult {
        winning_strategy: StrategyKind::Layered,
        canvas: Rect::new(0.0, 0.0, 500.0, 500.0),
        nodes: vec![
            NodeLayout {
                id: "a".to_owned(),
                parent_id: None,
                is_container: false,
                label: "a".to_owned(),
                shape: NodeShape::Rectangle,
                bbox: Rect::new(100.0, 100.0, 100.0, 50.0),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
            NodeLayout {
                id: "b".to_owned(),
                parent_id: None,
                is_container: false,
                label: "b".to_owned(),
                shape: NodeShape::Rectangle,
                bbox: Rect::new(212.0, 200.0, 100.0, 50.0),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
            NodeLayout {
                id: "c".to_owned(),
                parent_id: None,
                is_container: false,
                label: "c".to_owned(),
                shape: NodeShape::Rectangle,
                bbox: Rect::new(100.0, 350.0, 100.0, 50.0),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
            NodeLayout {
                id: "d".to_owned(),
                parent_id: None,
                is_container: false,
                label: "d".to_owned(),
                shape: NodeShape::Rectangle,
                bbox: Rect::new(209.0, 350.0, 100.0, 50.0),
                detail_lines: Vec::new(),
                style: VisualStyle::default(),
            },
        ],
        ports: Vec::new(),
        edges: Vec::new(),
        portfolio_score: 0.0,
    };
    let mut z = hop_edge(
        "z",
        vec![
            Point::new(200.0, 125.0),
            Point::new(208.0, 125.0),
            Point::new(208.0, 225.0),
            Point::new(212.0, 225.0),
        ],
    );
    "a".clone_into(&mut z.source.node_id);
    "b".clone_into(&mut z.target.node_id);
    let mut stub = hop_edge(
        "stub",
        vec![Point::new(200.0, 375.0), Point::new(209.0, 375.0)],
    );
    "c".clone_into(&mut stub.source.node_id);
    "d".clone_into(&mut stub.target.node_id);
    layout.edges.push(z);
    layout.edges.push(stub);
    world.hop_layout = Some(layout);
}

#[when(expr = "I complete terminal arrow runs with minimum {float}")]
fn complete_arrow_runs_step(world: &mut TestWorld, min_run: f64) {
    let layout = world.hop_layout.as_mut().unwrap();
    graphfu_engine::layout::routing::enforce_min_arrow_runs(
        &mut layout.edges,
        &layout.nodes,
        min_run,
    );
}

#[then(expr = "every directed edge has terminal runs at least {float} px with 0 obstacle hits")]
fn assert_completed_arrow_runs(world: &mut TestWorld, min_run: f64) {
    let layout = world.hop_layout.as_ref().unwrap();
    for edge in &layout.edges {
        if edge.directed {
            let &[p2, p1] = edge.polyline.last_chunk().unwrap();
            assert!(
                p2.manhattan(p1) >= min_run - 0.01,
                "{} last run too short: {:?}",
                edge.id,
                edge.polyline
            );
        }
    }
    let defects = graphfu_engine::layout::scorer::defect_vector(&layout.nodes, &layout.edges);
    assert_eq!(defects[1], 0, "obstacle hits remained: {defects:?}");
}

#[when(expr = "I lay out the gallery diagram {string}")]
fn lay_out_gallery_diagram(world: &mut TestWorld, name: String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/gallery")
        .join(name);
    let source = std::fs::read_to_string(&path).expect("gallery diagram reads");
    let doc = parse_graph(SourceFormat::D2, &source).expect("gallery diagram parses");
    let layout = PortfolioEngine
        .layout(&doc, &LayoutConfig::default())
        .expect("gallery diagram lays out");
    world.layout_result = Some(layout);
}

#[then(expr = "the edge from {string} to {string} is a center-to-center L-bend")]
fn assert_center_to_center_l_bend(world: &mut TestWorld, src_id: String, dst_id: String) {
    let layout = world.layout_result.as_ref().expect("layout");
    let edge = layout
        .edges
        .iter()
        .find(|e| e.source.node_id == src_id && e.target.node_id == dst_id)
        .expect("edge present");
    let [start, corner, end] = edge.polyline.as_slice() else {
        panic!("expected 3-point L-bend, got {:?}", edge.polyline);
    };
    let src = layout.nodes.iter().find(|n| n.id == src_id).expect("src");
    let dst = layout.nodes.iter().find(|n| n.id == dst_id).expect("dst");
    let sc = src.bbox.center();
    let dc = dst.bbox.center();
    assert!(
        (start.x - sc.x).abs() < 0.5 || (start.y - sc.y).abs() < 0.5,
        "start {start:?} is not centered on {src_id} ({:?})",
        src.bbox
    );
    assert!(
        (end.x - dc.x).abs() < 0.5 || (end.y - dc.y).abs() < 0.5,
        "end {end:?} is not centered on {dst_id} ({:?})",
        dst.bbox
    );
    let ortho_first = (start.x - corner.x).abs() < 0.5 || (start.y - corner.y).abs() < 0.5;
    let ortho_second = (corner.x - end.x).abs() < 0.5 || (corner.y - end.y).abs() < 0.5;
    assert!(
        ortho_first && ortho_second,
        "non-orthogonal L-bend: {:?}",
        edge.polyline
    );
}

#[when(expr = "I lay out the pipeline {string}")]
fn lay_out_pipeline(world: &mut TestWorld, source: String) {
    let doc = parse_graph(SourceFormat::D2, &source).expect("pipeline parses");
    let layout = PortfolioEngine
        .layout(&doc, &LayoutConfig::default())
        .expect("pipeline lays out");
    world.layout_result = Some(layout);
}

#[then("every edge is one segment joining the middles of the faces it attaches to")]
fn assert_edges_join_middles(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().expect("layout");
    for edge in &layout.edges {
        let [start, end] = edge.polyline.as_slice() else {
            panic!("{} bends: {:?}", edge.id, edge.polyline);
        };
        for (id, p) in [(&edge.source.node_id, start), (&edge.target.node_id, end)] {
            let node = layout.nodes.iter().find(|n| &n.id == id).expect("endpoint");
            let c = node.bbox.center();
            assert!(
                (p.x - c.x).abs() < 0.5 || (p.y - c.y).abs() < 0.5,
                "{} leaves {id} at {p:?}, not the middle of a face of {:?}",
                edge.id,
                node.bbox
            );
        }
    }
}

#[then("every edge touching a container is one straight segment inside it")]
fn assert_nested_edges_stay_inside(world: &mut TestWorld) {
    let layout = world.layout_result.as_ref().expect("layout");
    let find = |id: &str| layout.nodes.iter().find(|n| n.id == id).expect("endpoint");
    let mut checked = 0;
    for edge in &layout.edges {
        let (src, dst) = (find(&edge.source.node_id), find(&edge.target.node_id));
        let Some(outer) = <[_; 2]>::from((src, dst))
            .into_iter()
            .find(|n| n.is_container)
        else {
            continue;
        };
        checked = u32::saturating_add(checked, 1);
        assert_eq!(
            edge.polyline.len(),
            2,
            "{} bends: {:?}",
            edge.id,
            edge.polyline
        );
        let b = outer.bbox;
        for p in &edge.polyline {
            assert!(
                p.x >= b.x - 0.5
                    && p.x <= b.right() + 0.5
                    && p.y >= b.y - 0.5
                    && p.y <= b.bottom() + 0.5,
                "{} leaves {} at {p:?}: {b:?}",
                edge.id,
                outer.id
            );
        }
    }
    assert_eq!(checked, 3);
}
