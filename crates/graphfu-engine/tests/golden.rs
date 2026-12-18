//! Layout and rendering fingerprints: every corpus diagram and TALA preset, laid out by every
//! strategy and the main configuration variants, and drawn flat, isometric, plan and switching.
//!
//! A fingerprint changes when any coordinate, route or label does, so these tests fail fast and
//! name the first drawing that moved. Accept a deliberate change with `GRAPHFU_BLESS=1` and
//! review the diff of `tests/golden/`.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a fixture that cannot be read or laid out is a failed test"
)]

use std::path::{Path, PathBuf};

use graphfu_engine::layout::RoutingStyle;
use graphfu_engine::{
    GraphDocument, IsoRenderOptions, LayoutConfig, LayoutEngine, LayoutResult, PortfolioEngine,
    SourceFormat, StrategyKind, SvgRenderOptions, parse_graph, render_isometric_svg,
    render_plan_svg, render_svg, render_view_switch_svg,
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The quickest corpus diagrams and TALA presets, so the whole suite stays a matter of seconds.
const DIAGRAMS: [&str; 25] = [
    "examples/diagrams/0001.d2",
    "examples/diagrams/0002.d2",
    "examples/diagrams/0003.d2",
    "examples/diagrams/0004.d2",
    "examples/diagrams/0005.d2",
    "examples/diagrams/0006.d2",
    "examples/diagrams/0007.d2",
    "examples/diagrams/0008.d2",
    "examples/diagrams/0009.d2",
    "examples/diagrams/0010.d2",
    "examples/diagrams/0012.d2",
    "tests/fixtures/tala-layouts/fulcro_rad/source.d2",
    "tests/fixtures/tala-layouts/jupyter_aws_eks/source.d2",
    "tests/fixtures/tala-layouts/leios_simulator/source.d2",
    "tests/fixtures/tala-layouts/positioning/atlas-data-platform/source.d2",
    "tests/fixtures/tala-layouts/positioning/cloud-conservatory/source.d2",
    "tests/fixtures/tala-layouts/positioning/friday-deploy/source.d2",
    "tests/fixtures/tala-layouts/positioning/internet-jellyfish/source.d2",
    "tests/fixtures/tala-layouts/positioning/night-shift/source.d2",
    "tests/fixtures/tala-layouts/positioning/orbital-coffee/source.d2",
    "tests/fixtures/tala-layouts/positioning/printing-room/source.d2",
    "tests/fixtures/tala-layouts/positioning/robot-chassis/source.d2",
    "tests/fixtures/tala-layouts/positioning/signal-house/source.d2",
    "tests/fixtures/tala-layouts/positioning/synthwave-city/source.d2",
    "tests/fixtures/tala-layouts/positioning/velvet-rope/source.d2",
];

/// `(name, document)` for each of [`DIAGRAMS`].
fn diagrams() -> Vec<(String, GraphDocument)> {
    DIAGRAMS
        .into_iter()
        .map(|name| {
            let doc = parse_graph(
                SourceFormat::D2,
                &std::fs::read_to_string(root().join(name)).unwrap(),
            )
            .unwrap();
            (name.to_owned(), doc)
        })
        .collect()
}

/// FNV-1a over the bytes: a stable fingerprint that is short enough to review.
fn fingerprint(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn lay_out(doc: &GraphDocument, config: &LayoutConfig) -> LayoutResult {
    PortfolioEngine
        .layout(doc, config)
        .unwrap_or_else(|e| panic!("{e} with {config:?}"))
}

/// Compares `entries` with `tests/golden/{file}`, stopping at the first drawing that moved.
fn check(file: &str, entries: impl Iterator<Item = (String, String)>) {
    let path = format!("{}/tests/golden/{file}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("GRAPHFU_BLESS").is_some() {
        let lines: Vec<String> = entries
            .map(|(name, svg)| format!("{name} {}", fingerprint(&svg)))
            .collect();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path).unwrap_or_default();
    let mut recorded = recorded.lines();
    for (name, svg) in entries {
        let line = format!("{name} {}", fingerprint(&svg));
        assert_eq!(recorded.next(), Some(line.as_str()), "{file}: {name} moved");
    }
    assert_eq!(
        recorded.next(),
        None,
        "{file}: has entries that are no longer drawn"
    );
}

#[test]
fn every_strategy_draws_every_diagram_as_recorded() {
    let diagrams = diagrams();
    let strategies = [
        StrategyKind::Auto,
        StrategyKind::Layered,
        StrategyKind::OrthoTree,
        StrategyKind::GridPack,
        StrategyKind::ConstrainedStress,
        StrategyKind::HolaArcol,
    ];
    check(
        "strategies.txt",
        strategies.into_iter().flat_map(|strategy| {
            let config = LayoutConfig {
                strategy,
                ..LayoutConfig::default()
            };
            diagrams
                .iter()
                .map(|(name, doc)| {
                    let svg = render_svg(&lay_out(doc, &config), &SvgRenderOptions::default());
                    (format!("{strategy:?} {name}"), svg)
                })
                .collect::<Vec<_>>()
        }),
    );
}

#[test]
fn every_variant_draws_every_diagram_as_recorded() {
    let diagrams = diagrams();
    let variants: Vec<(&str, LayoutConfig)> = vec![
        (
            "octolinear",
            LayoutConfig {
                routing_style: RoutingStyle::Octolinear,
                ..LayoutConfig::default()
            },
        ),
        (
            "wide",
            LayoutConfig {
                target_aspect_ratio: Some(2.5),
                ..LayoutConfig::default()
            },
        ),
        (
            "tall",
            LayoutConfig {
                target_aspect_ratio: Some(0.5),
                ..LayoutConfig::default()
            },
        ),
        (
            "classic-placement",
            LayoutConfig {
                classic_placement: true,
                ..LayoutConfig::default()
            },
        ),
        (
            "classic-hierarchy",
            LayoutConfig {
                classic_hierarchy: true,
                ..LayoutConfig::default()
            },
        ),
        (
            "classic-routing",
            LayoutConfig {
                classic_routing: true,
                ..LayoutConfig::default()
            },
        ),
        (
            "simplex-packed",
            LayoutConfig {
                simplex_layering: true,
                pack_blocks: true,
                ..LayoutConfig::default()
            },
        ),
        (
            "no-race",
            LayoutConfig {
                spacing_scales: vec![1.0],
                race_structure_variants: false,
                ..LayoutConfig::default()
            },
        ),
        (
            "roomy",
            LayoutConfig {
                node_spacing: 80.0,
                layer_spacing: 120.0,
                container_padding: 40.0,
                container_header_height: 48.0,
                container_footer_height: 24.0,
                ..LayoutConfig::default()
            },
        ),
    ];
    check(
        "variants.txt",
        variants.into_iter().flat_map(|(label, config)| {
            diagrams
                .iter()
                // Container handling has nothing to vary in a diagram without containers.
                .filter(|(_, doc)| !(config.classic_hierarchy && doc.containers.is_empty()))
                .map(|(name, doc)| {
                    let svg = render_svg(&lay_out(doc, &config), &SvgRenderOptions::default());
                    (format!("{label} {name}"), svg)
                })
                .collect::<Vec<_>>()
        }),
    );
}

#[test]
fn every_view_draws_every_diagram_as_recorded() {
    let diagrams = diagrams();
    let plain = SvgRenderOptions::default();
    let detailed = SvgRenderOptions {
        render_ports: false,
        edge_corner_radius: 8.0,
        edge_hops: false,
        animations: false,
        ..SvgRenderOptions::default()
    };
    let iso = IsoRenderOptions::default();
    let flat_iso = IsoRenderOptions {
        shadows: false,
        block_height_ratio: 0.3,
        base: detailed.clone(),
        ..IsoRenderOptions::default()
    };
    check(
        "views.txt",
        diagrams.iter().flat_map(|(name, doc)| {
            let layout = lay_out(doc, &LayoutConfig::default());
            [
                ("flat", render_svg(&layout, &plain)),
                ("detailed", render_svg(&layout, &detailed)),
                ("isometric", render_isometric_svg(&layout, &iso)),
                ("isometric-low", render_isometric_svg(&layout, &flat_iso)),
                ("plan", render_plan_svg(&layout, &iso)),
                ("switch", render_view_switch_svg(&layout, &iso)),
            ]
            .map(|(view, svg)| (format!("{view} {name}"), svg))
        }),
    );
}
