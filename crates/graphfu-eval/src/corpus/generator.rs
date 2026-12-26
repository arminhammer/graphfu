//! Deterministic diagram specification generator.

use crate::num::Cast as _;
use std::collections::{BTreeMap, BTreeSet};

use rand::RngExt as _;
use rand::SeedableRng as _;
use rand::seq::{IndexedRandom as _, SliceRandom as _};
use rand_chacha::ChaCha8Rng;

use crate::corpus::config::{FeatureInclusion, GenerateConfig, ThemeMode, Tier, TierBounds};
use crate::corpus::error::CorpusError;
use crate::corpus::manifest::DiagramMetrics;
use crate::corpus::model::{
    Archetype, ArrowheadShape, ArrowheadSpec, ClassMember, ClassVisibility, Container,
    ContainerGrid, ContainerStyle, DiagramSpec, Direction, Edge, EdgeOperator, EdgeStyle,
    FillPattern, FloatingNote, Node, NodeKind, NodeStyle, ShapeEffect, SqlColumn, SqlConstraint,
    StandardShape, TextWeight,
};

const LIGHT_THEMES: &[u16] = &[
    0, 1, 3, 4, 5, 6, 7, 8, 100, 101, 102, 103, 104, 105, 300, 301, 302, 303,
];
const DARK_THEMES: &[u16] = &[200, 201];

const CONTAINER_PREFIXES: &[&str] = &[
    "Core Platform",
    "Edge Ingress",
    "Data Plane",
    "Async Workers",
    "Billing Domain",
    "Identity Mesh",
    "Analytics Hub",
    "Storage Tier",
    "Control Plane",
    "Event Bus",
    "Gateway Zone",
    "Audit Enclave",
];

const NODE_ROLES: &[&str] = &[
    "API Gateway",
    "Auth Service",
    "Order Engine",
    "Ledger DB",
    "Event Queue",
    "Cache Store",
    "Batch Worker",
    "Search Index",
    "Webhook Relay",
    "Policy Guard",
    "Metrics Sink",
    "Blob Archive",
    "Scheduler",
    "Billing API",
    "Stream Router",
    "Client Portal",
];

const EDGE_LABELS: &[&str] = &[
    "HTTPS",
    "gRPC",
    "SQL query",
    "publish",
    "consume",
    "replicate",
    "verify token",
    "emit event",
    "cache lookup",
    "retry",
    "webhook",
    "batch sync\n(async)",
    "read replica",
    "dispatch",
];

const TABLE_NAMES: &[&str] = &[
    "users",
    "accounts",
    "orders",
    "invoices",
    "payments",
    "sessions",
    "audit_logs",
    "products",
    "shipments",
    "webhooks",
    "api_keys",
    "events",
];

const CLASS_NAMES: &[&str] = &[
    "OrderService",
    "AuthManager",
    "EventDispatcher",
    "LedgerRepo",
    "RetryPolicy",
    "TokenValidator",
    "CacheClient",
    "MetricsCollector",
];

#[derive(Clone, Copy)]
struct ColorRole {
    fill: &'static str,
    stroke: &'static str,
    font_color: &'static str,
}

#[derive(Clone, Copy)]
struct Palette {
    name: &'static str,
    container_fills: [&'static str; 4],
    container_stroke: &'static str,
    container_font: &'static str,
    node_roles: [ColorRole; 4],
    edge_strokes: [&'static str; 3],
}

const THEME_ONLY_PALETTE: Palette = Palette {
    name: "theme_only",
    container_fills: ["", "", "", ""],
    container_stroke: "",
    container_font: "",
    node_roles: [ColorRole {
        fill: "",
        stroke: "",
        font_color: "",
    }; 4],
    edge_strokes: ["", "", ""],
};

const PALETTES: &[Palette] = &[
    Palette {
        name: "ocean",
        container_fills: ["#eff6ff", "#dbeafe", "#e0f2fe", "#f0f9ff"],
        container_stroke: "#2563eb",
        container_font: "#1e3a8a",
        node_roles: [
            ColorRole {
                fill: "#dbeafe",
                stroke: "#1d4ed8",
                font_color: "#1e293b",
            },
            ColorRole {
                fill: "#e0f2fe",
                stroke: "#0284c7",
                font_color: "#0f172a",
            },
            ColorRole {
                fill: "#ccfbf1",
                stroke: "#0d9488",
                font_color: "#134e4a",
            },
            ColorRole {
                fill: "#f1f5f9",
                stroke: "#475569",
                font_color: "#0f172a",
            },
        ],
        edge_strokes: ["#1d4ed8", "#0284c7", "#0d9488"],
    },
    Palette {
        name: "forest",
        container_fills: ["#f0fdf4", "#dcfce7", "#ecfdf5", "#f7fee7"],
        container_stroke: "#15803d",
        container_font: "#14532d",
        node_roles: [
            ColorRole {
                fill: "#dcfce7",
                stroke: "#15803d",
                font_color: "#14532d",
            },
            ColorRole {
                fill: "#d1fae5",
                stroke: "#059669",
                font_color: "#064e3b",
            },
            ColorRole {
                fill: "#fef3c7",
                stroke: "#d97706",
                font_color: "#78350f",
            },
            ColorRole {
                fill: "#ecfccb",
                stroke: "#65a30d",
                font_color: "#365314",
            },
        ],
        edge_strokes: ["#15803d", "#059669", "#b45309"],
    },
    Palette {
        name: "sunset",
        container_fills: ["#fff7ed", "#ffedd5", "#fef2f2", "#fffbeb"],
        container_stroke: "#ea580c",
        container_font: "#7c2d12",
        node_roles: [
            ColorRole {
                fill: "#ffedd5",
                stroke: "#c2410c",
                font_color: "#431407",
            },
            ColorRole {
                fill: "#fee2e2",
                stroke: "#dc2626",
                font_color: "#7f1d1d",
            },
            ColorRole {
                fill: "#fef3c7",
                stroke: "#d97706",
                font_color: "#78350f",
            },
            ColorRole {
                fill: "#fce7f3",
                stroke: "#db2777",
                font_color: "#831843",
            },
        ],
        edge_strokes: ["#c2410c", "#dc2626", "#be185d"],
    },
    Palette {
        name: "plum",
        container_fills: ["#faf5ff", "#f3e8ff", "#eef2ff", "#fdf4ff"],
        container_stroke: "#7e22ce",
        container_font: "#4c1d95",
        node_roles: [
            ColorRole {
                fill: "#f3e8ff",
                stroke: "#7e22ce",
                font_color: "#3b0764",
            },
            ColorRole {
                fill: "#e0e7ff",
                stroke: "#4338ca",
                font_color: "#1e1b4b",
            },
            ColorRole {
                fill: "#fae8ff",
                stroke: "#a21caf",
                font_color: "#4a044e",
            },
            ColorRole {
                fill: "#e0f2fe",
                stroke: "#0369a1",
                font_color: "#0c4a6e",
            },
        ],
        edge_strokes: ["#7e22ce", "#4338ca", "#a21caf"],
    },
    Palette {
        name: "slate",
        container_fills: ["#f8fafc", "#f1f5f9", "#e2e8f0", "#f4f4f5"],
        container_stroke: "#475569",
        container_font: "#0f172a",
        node_roles: [
            ColorRole {
                fill: "#e2e8f0",
                stroke: "#334155",
                font_color: "#0f172a",
            },
            ColorRole {
                fill: "#dbeafe",
                stroke: "#2563eb",
                font_color: "#1e3a8a",
            },
            ColorRole {
                fill: "#fef9c3",
                stroke: "#ca8a04",
                font_color: "#713f12",
            },
            ColorRole {
                fill: "#dcfce7",
                stroke: "#16a34a",
                font_color: "#14532d",
            },
        ],
        edge_strokes: ["#334155", "#2563eb", "#0f766e"],
    },
];

/// Derive an independent 64-bit deterministic seed for diagram `index`.
#[must_use]
pub fn derive_seed(master_seed: u64, index: usize) -> u64 {
    let idx = index.to_u64();
    let mut z = master_seed ^ idx.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Assign tier index for corpus slot `index` out of `count`.
#[must_use]
pub fn tier_for_slot(index: usize, count: usize, tiers: &[Tier]) -> Tier {
    if tiers.is_empty() {
        return Tier::Tiny;
    }
    let tier_idx = tier_index_for_slot(index, count, tiers.len());
    tiers.get(tier_idx).copied().unwrap_or(Tier::Tiny)
}

fn tier_index_for_slot(index: usize, count: usize, num_tiers: usize) -> usize {
    if count <= 1 || num_tiers <= 1 {
        return 0;
    }
    if count <= num_tiers {
        index
            .saturating_mul(num_tiers.saturating_sub(1))
            .checked_div(count.saturating_sub(1))
            .unwrap_or(0)
    } else {
        index
            .saturating_mul(num_tiers)
            .checked_div(count)
            .unwrap_or(0)
    }
}

/// Select a deterministic archetype schedule for corpus slot `index`.
#[must_use]
pub fn archetype_for_slot(
    master_seed: u64,
    index: usize,
    structured_shapes: FeatureInclusion,
) -> Archetype {
    let mut pool = vec![
        Archetype::LayeredDag,
        Archetype::TreeHierarchy,
        Archetype::HubAndSpoke,
        Archetype::MultiTier,
        Archetype::CyclicWorkflow,
        Archetype::ClusteredMesh,
    ];
    if structured_shapes == FeatureInclusion::Included {
        pool.push(Archetype::DataSchema);
    }
    let mut rng = ChaCha8Rng::seed_from_u64(master_seed ^ 0xA5A5_5A5A_1234_5678);
    pool.shuffle(&mut rng);
    let slot = index.checked_rem(pool.len()).unwrap_or(0);
    pool.get(slot).copied().unwrap_or(Archetype::LayeredDag)
}

fn node_budget_for_slot(
    rng: &mut ChaCha8Rng,
    config: &GenerateConfig,
    index: usize,
    tier: Tier,
) -> usize {
    let bounds = tier.bounds();
    if config.tiers.is_empty() || config.count == 0 {
        return rng.random_range(bounds.min_nodes..=bounds.max_nodes);
    }
    let clamped_index = index.min(config.count.saturating_sub(1));
    let scheduled_idx = tier_index_for_slot(clamped_index, config.count, config.tiers.len());
    let scheduled_tier = config.tiers.get(scheduled_idx).copied().unwrap_or(tier);
    if scheduled_tier != tier {
        return rng.random_range(bounds.min_nodes..=bounds.max_nodes);
    }

    let mut tier_pos = 0_usize;
    let mut tier_total = 0_usize;
    for i in 0..config.count {
        if tier_index_for_slot(i, config.count, config.tiers.len()) == scheduled_idx {
            if i < clamped_index {
                tier_pos = tier_pos.saturating_add(1);
            }
            tier_total = tier_total.saturating_add(1);
        }
    }
    if tier_total <= 1 {
        return rng.random_range(bounds.min_nodes..=bounds.max_nodes);
    }

    let span = bounds
        .max_nodes
        .saturating_sub(bounds.min_nodes)
        .saturating_add(1);
    let band_lo = bounds.min_nodes.saturating_add(
        tier_pos
            .saturating_mul(span)
            .checked_div(tier_total)
            .unwrap_or(0),
    );
    let raw_hi = bounds.min_nodes.saturating_add(
        tier_pos
            .saturating_add(1)
            .saturating_mul(span)
            .checked_div(tier_total)
            .unwrap_or(0),
    );
    let band_hi = raw_hi.saturating_sub(1).max(band_lo).min(bounds.max_nodes);
    rng.random_range(band_lo..=band_hi)
}

fn pick_theme_and_palette(
    rng: &mut ChaCha8Rng,
    index: usize,
    mode: ThemeMode,
) -> (u16, &'static Palette) {
    let theme_id = match mode {
        ThemeMode::DefaultOnly => 0,
        ThemeMode::Mixed => {
            let roll = rng.random_range(0_u8..100_u8);
            if roll < 30 {
                0
            } else if roll < 85 {
                *LIGHT_THEMES.choose(rng).unwrap_or(&0)
            } else {
                *DARK_THEMES.choose(rng).unwrap_or(&200)
            }
        }
        ThemeMode::Random => {
            if rng.random_bool(0.15) {
                *DARK_THEMES.choose(rng).unwrap_or(&200)
            } else {
                *LIGHT_THEMES.choose(rng).unwrap_or(&0)
            }
        }
    };

    let is_dark = DARK_THEMES.contains(&theme_id);
    let palette = if is_dark {
        &THEME_ONLY_PALETTE
    } else if index == 1 || rng.random_bool(0.75) {
        PALETTES.choose(rng).unwrap_or(&THEME_ONLY_PALETTE)
    } else {
        &THEME_ONLY_PALETTE
    };
    (theme_id, palette)
}

struct ContainerSlot {
    id: String,
    parent: Option<usize>,
    depth: usize,
    full_path: String,
    label: String,
    direction: Option<Direction>,
    grid: Option<ContainerGrid>,
    style: ContainerStyle,
    children: Vec<usize>,
    nodes: Vec<Node>,
}

#[derive(Clone)]
struct NodeRef {
    full_path: String,
    container_path: String,
    layer_hint: usize,
    is_sql: bool,
    fk_columns: Vec<String>,
    pk_column: Option<String>,
    is_standard: bool,
}

/// Generate a single [`DiagramSpec`] for corpus slot `index`.
///
/// # Errors
///
/// Returns [`CorpusError::is_invalid_config`] if `config` fails validation.
pub fn generate_diagram(
    config: &GenerateConfig,
    index: usize,
    id: String,
    tier: Tier,
    archetype: Archetype,
) -> Result<DiagramSpec, CorpusError> {
    config.validate()?;
    let diagram_seed = derive_seed(config.seed, index);
    let mut rng = ChaCha8Rng::seed_from_u64(diagram_seed);

    let bounds = tier.bounds();
    let target_nodes = node_budget_for_slot(&mut rng, config, index, tier);
    let edge_pct = rng.random_range(bounds.min_edge_ratio_pct..=bounds.max_edge_ratio_pct);
    let target_edges =
        (target_nodes.saturating_mul(edge_pct) / 100).max(target_nodes.saturating_sub(1));

    let direction = pick_direction(&mut rng, archetype);
    let (theme_id, palette) = pick_theme_and_palette(&mut rng, index, config.theme_mode);
    let sketch = rng.random_bool(config.sketch_rate);
    let pad = *[60_u16, 80_u16, 100_u16].choose(&mut rng).unwrap_or(&100);

    let mut slots = build_container_skeleton(&mut rng, bounds, target_nodes, palette);
    let (root_nodes, node_refs) = populate_nodes(
        &mut rng,
        &mut slots,
        target_nodes,
        tier,
        archetype,
        config.structured_shapes,
        palette,
    );

    if config.grid_containers == FeatureInclusion::Included {
        apply_grid_containers(&mut rng, &mut slots, tier);
    }

    let edges = build_edges(
        &mut rng,
        archetype,
        tier,
        target_edges,
        &slots,
        &node_refs,
        palette,
    );

    let containers = assemble_containers(&mut slots);
    let notes = build_notes(&mut rng, &id, tier, archetype);

    Ok(DiagramSpec {
        id,
        diagram_seed,
        tier,
        archetype,
        direction,
        theme_id,
        sketch,
        pad,
        palette_name: palette.name.to_owned(),
        notes,
        root_nodes,
        containers,
        edges,
    })
}

fn pick_direction(rng: &mut ChaCha8Rng, archetype: Archetype) -> Direction {
    match archetype {
        Archetype::LayeredDag | Archetype::MultiTier => {
            if rng.random_bool(0.65) {
                Direction::Right
            } else {
                Direction::Down
            }
        }
        Archetype::TreeHierarchy | Archetype::DataSchema => {
            if rng.random_bool(0.75) {
                Direction::Down
            } else {
                Direction::Right
            }
        }
        Archetype::HubAndSpoke | Archetype::CyclicWorkflow | Archetype::ClusteredMesh => *[
            Direction::Down,
            Direction::Right,
            Direction::Left,
            Direction::Up,
        ]
        .choose(rng)
        .unwrap_or(&Direction::Down),
    }
}

fn build_notes(
    rng: &mut ChaCha8Rng,
    id: &str,
    tier: Tier,
    archetype: Archetype,
) -> Vec<FloatingNote> {
    if tier == Tier::Tiny && rng.random_bool(0.6) {
        return Vec::new();
    }
    let mut notes = vec![FloatingNote {
        id: "title_note".to_owned(),
        label: format!("Diagram {id} ({tier} / {archetype})"),
        near: "top-center",
        font_size: 18,
    }];
    if tier >= Tier::Medium && rng.random_bool(0.5) {
        notes.push(FloatingNote {
            id: "legend_note".to_owned(),
            label: "Auto-generated representative layout".to_owned(),
            near: "bottom-right",
            font_size: 13,
        });
    }
    notes
}

fn build_container_skeleton(
    rng: &mut ChaCha8Rng,
    bounds: TierBounds,
    target_nodes: usize,
    palette: &Palette,
) -> Vec<ContainerSlot> {
    if bounds.max_containers == 0 || bounds.max_depth == 0 || target_nodes < 3 {
        return Vec::new();
    }
    let max_allowed = bounds.max_containers.min(target_nodes / 2);
    let min_allowed = bounds.min_containers.min(max_allowed);
    let container_count = rng.random_range(min_allowed..=max_allowed);
    if container_count == 0 {
        return Vec::new();
    }

    let max_depth = bounds.max_depth.min(container_count).max(1);
    let min_depth = bounds.min_depth.min(max_depth).max(1);
    let target_depth = rng.random_range(min_depth..=max_depth);

    let mut slots = Vec::with_capacity(container_count);
    for idx in 0..container_count {
        let parent = if idx == 0 {
            None
        } else if idx < target_depth {
            Some(idx.saturating_sub(1))
        } else {
            let candidates: Vec<usize> = slots
                .iter()
                .enumerate()
                .filter(|(_, s): &(usize, &ContainerSlot)| s.depth < target_depth)
                .map(|(p_idx, _)| p_idx)
                .collect();
            if candidates.is_empty() || rng.random_bool(0.45) {
                None
            } else {
                candidates.choose(rng).copied()
            }
        };

        let depth = parent.map_or(1, |p| slots.get(p).map_or(1, |s| s.depth.saturating_add(1)));
        let id = format!("c{idx}");
        let full_path = parent
            .and_then(|p| slots.get(p))
            .map_or_else(|| id.clone(), |p_slot| format!("{}.{id}", p_slot.full_path));
        let prefix = CONTAINER_PREFIXES
            .get(idx.checked_rem(CONTAINER_PREFIXES.len()).unwrap_or(0))
            .copied()
            .unwrap_or("Cluster");
        let label = if rng.random_bool(0.25) {
            format!("{prefix} {idx}\n(zone)")
        } else {
            format!("{prefix} {idx}")
        };
        let style = make_container_style(rng, palette, depth);
        let direction = if depth >= 1 && rng.random_bool(0.18) {
            Some(if rng.random_bool(0.5) {
                Direction::Right
            } else {
                Direction::Down
            })
        } else {
            None
        };

        if let Some(p_idx) = parent
            && let Some(p_slot) = slots.get_mut(p_idx)
        {
            p_slot.children.push(idx);
        }

        slots.push(ContainerSlot {
            id,
            parent,
            depth,
            full_path,
            label,
            direction,
            grid: None,
            style,
            children: Vec::new(),
            nodes: Vec::new(),
        });
    }

    slots
}

fn make_container_style(rng: &mut ChaCha8Rng, palette: &Palette, depth: usize) -> ContainerStyle {
    let mut style = ContainerStyle {
        border_radius: Some(*[4_u8, 8_u8, 12_u8].choose(rng).unwrap_or(&8)),
        ..ContainerStyle::default()
    };
    if palette.name != "theme_only" {
        let fill_idx = depth
            .saturating_sub(1)
            .checked_rem(palette.container_fills.len())
            .unwrap_or(0);
        if let Some(fill) = palette.container_fills.get(fill_idx) {
            style.fill = Some((*fill).to_owned());
        }
        style.stroke = Some(palette.container_stroke.to_owned());
        style.font_color = Some(palette.container_font.to_owned());
    }
    if rng.random_bool(0.20) {
        style.stroke_dash = Some(*[3_u8, 5_u8].choose(rng).unwrap_or(&3));
    }
    if rng.random_bool(0.12) {
        style.fill_pattern = Some(
            *[FillPattern::Dots, FillPattern::Grain]
                .choose(rng)
                .unwrap_or(&FillPattern::Dots),
        );
    }
    if rng.random_bool(0.10) {
        style.double_border = true;
    }
    style
}

fn populate_nodes(
    rng: &mut ChaCha8Rng,
    slots: &mut [ContainerSlot],
    target_nodes: usize,
    tier: Tier,
    archetype: Archetype,
    structured_shapes: FeatureInclusion,
    palette: &Palette,
) -> (Vec<Node>, Vec<NodeRef>) {
    let shape_pool = pick_shape_pool(rng, archetype);
    let leaf_indices: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.children.is_empty())
        .map(|(i, _)| i)
        .collect();

    let mut assignments: Vec<Option<usize>> = Vec::with_capacity(target_nodes);
    // Guarantee every leaf container gets at least 1 node.
    for &leaf in &leaf_indices {
        if assignments.len() < target_nodes {
            assignments.push(Some(leaf));
        }
    }
    // Keep 0..=3 external root nodes when containers exist so cross-boundary edges appear.
    let root_quota = if slots.is_empty() {
        target_nodes
    } else {
        let max_root = match tier {
            Tier::Tiny => 1,
            Tier::Small => 2,
            Tier::Medium | Tier::Large | Tier::Stress => 3,
        };
        let remaining = target_nodes.saturating_sub(assignments.len());
        rng.random_range(0..=max_root).min(remaining)
    };
    for _ in 0..root_quota {
        assignments.push(None);
    }
    // Distribute remaining nodes across leaf containers (and occasionally parent containers).
    while assignments.len() < target_nodes {
        if leaf_indices.is_empty() {
            assignments.push(None);
        } else if !slots.is_empty() && rng.random_bool(0.08) {
            let any_idx = rng.random_range(0..slots.len());
            assignments.push(Some(any_idx));
        } else {
            assignments.push(leaf_indices.choose(rng).copied());
        }
    }
    assignments.sort_unstable();

    let mut root_nodes = Vec::new();
    let mut node_refs = Vec::with_capacity(target_nodes);
    let mut table_paths: Vec<String> = Vec::new();
    let total_layers = (target_nodes / 3).clamp(2, 10);

    for (idx, maybe_slot) in assignments.into_iter().enumerate() {
        let is_structured = should_make_structured(rng, idx, tier, archetype, structured_shapes);
        let id = format!("n{idx}");
        let container_path = maybe_slot
            .and_then(|s_idx| slots.get(s_idx))
            .map_or_else(String::new, |s| s.full_path.clone());
        let full_path = if container_path.is_empty() {
            id.clone()
        } else {
            format!("{container_path}.{id}")
        };

        let (node, pk_col, fk_cols, is_sql, is_standard) = match is_structured {
            StructuredChoice::SqlTable => {
                let (tbl_node, pk, fks) =
                    build_sql_table_node(rng, idx, &id, &table_paths, palette);
                table_paths.push(full_path.clone());
                (tbl_node, Some(pk), fks, true, false)
            }
            StructuredChoice::Class => (
                build_class_node(rng, idx, &id, palette),
                None,
                Vec::new(),
                false,
                false,
            ),
            StructuredChoice::Standard => {
                let shape = *shape_pool.choose(rng).unwrap_or(&StandardShape::Rectangle);
                (
                    build_standard_node(rng, idx, &id, shape, tier, palette),
                    None,
                    Vec::new(),
                    false,
                    true,
                )
            }
        };

        let layer_hint = idx
            .saturating_mul(total_layers)
            .checked_div(target_nodes.max(1))
            .unwrap_or(0);
        node_refs.push(NodeRef {
            full_path,
            container_path,
            layer_hint,
            is_sql,
            fk_columns: fk_cols,
            pk_column: pk_col,
            is_standard,
        });

        if let Some(slot_idx) = maybe_slot
            && let Some(slot) = slots.get_mut(slot_idx)
        {
            slot.nodes.push(node);
        } else {
            root_nodes.push(node);
        }
    }

    (root_nodes, node_refs)
}

#[derive(Clone, Copy)]
enum StructuredChoice {
    Standard,
    SqlTable,
    Class,
}

fn should_make_structured(
    rng: &mut ChaCha8Rng,
    idx: usize,
    tier: Tier,
    archetype: Archetype,
    inclusion: FeatureInclusion,
) -> StructuredChoice {
    if inclusion == FeatureInclusion::Excluded {
        return StructuredChoice::Standard;
    }
    if archetype == Archetype::DataSchema {
        if idx < 2 {
            return StructuredChoice::SqlTable;
        }
        if idx == 2 {
            return StructuredChoice::Class;
        }
        if rng.random_bool(0.70) {
            return StructuredChoice::SqlTable;
        }
        return if rng.random_bool(0.65) {
            StructuredChoice::Class
        } else {
            StructuredChoice::Standard
        };
    }
    let structured_prob = match tier {
        Tier::Tiny | Tier::Small => 0.0,
        Tier::Medium | Tier::Large => 0.09,
        Tier::Stress => 0.03,
    };
    if structured_prob > 0.0 && rng.random_bool(structured_prob) {
        return if rng.random_bool(0.55) {
            StructuredChoice::SqlTable
        } else {
            StructuredChoice::Class
        };
    }
    StructuredChoice::Standard
}

fn pick_shape_pool(rng: &mut ChaCha8Rng, archetype: Archetype) -> Vec<StandardShape> {
    let mut pool = match archetype {
        Archetype::LayeredDag => vec![
            StandardShape::Rectangle,
            StandardShape::Step,
            StandardShape::Queue,
            StandardShape::StoredData,
        ],
        Archetype::TreeHierarchy => vec![
            StandardShape::Rectangle,
            StandardShape::Oval,
            StandardShape::Package,
            StandardShape::Page,
        ],
        Archetype::HubAndSpoke => vec![
            StandardShape::Hexagon,
            StandardShape::Rectangle,
            StandardShape::Circle,
            StandardShape::Cloud,
            StandardShape::C4Person,
        ],
        Archetype::MultiTier => vec![
            StandardShape::Person,
            StandardShape::Hexagon,
            StandardShape::Rectangle,
            StandardShape::Cylinder,
            StandardShape::Queue,
        ],
        Archetype::CyclicWorkflow => vec![
            StandardShape::Rectangle,
            StandardShape::Diamond,
            StandardShape::Oval,
            StandardShape::Parallelogram,
            StandardShape::Callout,
        ],
        Archetype::ClusteredMesh => vec![
            StandardShape::Rectangle,
            StandardShape::Square,
            StandardShape::Cylinder,
            StandardShape::Document,
            StandardShape::Cloud,
        ],
        Archetype::DataSchema => vec![
            StandardShape::Cylinder,
            StandardShape::StoredData,
            StandardShape::Document,
        ],
    };
    let extras = [
        StandardShape::Rectangle,
        StandardShape::Diamond,
        StandardShape::Cylinder,
        StandardShape::Cloud,
        StandardShape::Hexagon,
    ];
    if let Some(extra) = extras.choose(rng)
        && !pool.contains(extra)
    {
        pool.push(*extra);
    }
    let keep = rng.random_range(2..=pool.len().min(5));
    pool.truncate(keep);
    pool
}

fn build_standard_node(
    rng: &mut ChaCha8Rng,
    idx: usize,
    id: &str,
    shape: StandardShape,
    tier: Tier,
    palette: &Palette,
) -> Node {
    let role = NODE_ROLES
        .get(idx.checked_rem(NODE_ROLES.len()).unwrap_or(0))
        .copied()
        .unwrap_or("Node");
    let label = match rng.random_range(0_u8..10_u8) {
        0 => format!("{role} {idx}\n(v2)"),
        1 => format!("{id}: {role}"),
        _ => format!("{role} {idx}"),
    };

    let (width, height) = if matches!(
        shape,
        StandardShape::Rectangle | StandardShape::Parallelogram | StandardShape::Document
    ) && tier <= Tier::Large
        && rng.random_bool(0.18)
    {
        (
            Some(*[140_u32, 170_u32, 200_u32].choose(rng).unwrap_or(&160)),
            Some(*[60_u32, 76_u32].choose(rng).unwrap_or(&64)),
        )
    } else {
        (None, None)
    };

    let style = make_node_style(rng, idx, Some(shape), palette);
    Node {
        id: id.to_owned(),
        label,
        kind: NodeKind::Standard(shape),
        width,
        height,
        style,
    }
}

fn build_sql_table_node(
    rng: &mut ChaCha8Rng,
    idx: usize,
    id: &str,
    existing_tables: &[String],
    palette: &Palette,
) -> (Node, String, Vec<String>) {
    let base = TABLE_NAMES
        .get(idx.checked_rem(TABLE_NAMES.len()).unwrap_or(0))
        .copied()
        .unwrap_or("records");
    let label = format!("{base}_{idx}");

    let mut cols = vec![SqlColumn {
        name: "id".to_owned(),
        data_type: "uuid".to_owned(),
        constraint: Some(SqlConstraint::PrimaryKey),
    }];
    let mut fk_cols = Vec::new();
    if !existing_tables.is_empty() && rng.random_bool(0.75) {
        let fk_name = "parent_id".to_owned();
        cols.push(SqlColumn {
            name: fk_name.clone(),
            data_type: "uuid".to_owned(),
            constraint: Some(SqlConstraint::ForeignKey),
        });
        fk_cols.push(fk_name);
    }
    let extra_cols = [
        ("code", "text", Some(SqlConstraint::Unique)),
        ("status", "text", None),
        ("amount", "numeric", None),
        ("created_at", "timestamptz", None),
        ("payload", "jsonb", None),
    ];
    let take_n = rng.random_range(1..=3);
    for (col_name, col_type, constraint) in extra_cols.iter().take(take_n) {
        cols.push(SqlColumn {
            name: (*col_name).to_owned(),
            data_type: (*col_type).to_owned(),
            constraint: *constraint,
        });
    }

    let style = make_node_style(rng, idx, None, palette);
    let node = Node {
        id: id.to_owned(),
        label,
        kind: NodeKind::SqlTable(cols),
        width: None,
        height: None,
        style,
    };
    (node, "id".to_owned(), fk_cols)
}

fn build_class_node(rng: &mut ChaCha8Rng, idx: usize, id: &str, palette: &Palette) -> Node {
    let base = CLASS_NAMES
        .get(idx.checked_rem(CLASS_NAMES.len()).unwrap_or(0))
        .copied()
        .unwrap_or("Component");
    let label = format!("{base}{idx}");
    let members = vec![
        ClassMember {
            visibility: ClassVisibility::Private,
            name: "repo".to_owned(),
            member_type: "Store".to_owned(),
        },
        ClassMember {
            visibility: ClassVisibility::Public,
            name: "execute(ctx)".to_owned(),
            member_type: "Result".to_owned(),
        },
        ClassMember {
            visibility: ClassVisibility::Public,
            name: "health()".to_owned(),
            member_type: "bool".to_owned(),
        },
    ];
    let style = make_node_style(rng, idx, None, palette);
    Node {
        id: id.to_owned(),
        label,
        kind: NodeKind::Class(members),
        width: None,
        height: None,
        style,
    }
}

fn make_node_style(
    rng: &mut ChaCha8Rng,
    idx: usize,
    shape: Option<StandardShape>,
    palette: &Palette,
) -> NodeStyle {
    let mut style = NodeStyle::default();
    if palette.name != "theme_only" {
        let role_idx = idx.checked_rem(palette.node_roles.len()).unwrap_or(0);
        if let Some(role) = palette.node_roles.get(role_idx) {
            style.fill = Some(role.fill.to_owned());
            style.stroke = Some(role.stroke.to_owned());
            style.font_color = Some(role.font_color.to_owned());
        }
    }
    if rng.random_bool(0.22) {
        style.stroke_width = Some(*[1_u8, 2_u8, 3_u8].choose(rng).unwrap_or(&2));
    }
    if rng.random_bool(0.12) {
        style.stroke_dash = Some(*[3_u8, 5_u8].choose(rng).unwrap_or(&3));
    }
    if rng.random_bool(0.25) {
        style.border_radius = Some(*[4_u8, 8_u8, 12_u8].choose(rng).unwrap_or(&6));
    }
    if rng.random_bool(0.15) {
        style.font_size = Some(*[13_u8, 15_u8, 17_u8].choose(rng).unwrap_or(&14));
    }
    if rng.random_bool(0.10) {
        style.fill_pattern = Some(
            *[FillPattern::Dots, FillPattern::Lines, FillPattern::Grain]
                .choose(rng)
                .unwrap_or(&FillPattern::Dots),
        );
    }
    if let Some(std_shape) = shape
        && rng.random_bool(0.20)
    {
        let mut effects = vec![ShapeEffect::Shadow, ShapeEffect::Multiple];
        if std_shape.supports_3d() {
            effects.push(ShapeEffect::ThreeD);
        }
        if std_shape.supports_double_border() {
            effects.push(ShapeEffect::DoubleBorder);
        }
        style.effect = effects.choose(rng).copied();
    }
    if rng.random_bool(0.20) {
        style.text_weight = Some(
            *[TextWeight::Bold, TextWeight::Italic, TextWeight::Mono]
                .choose(rng)
                .unwrap_or(&TextWeight::Bold),
        );
    }
    if rng.random_bool(0.10) {
        style.opacity = Some(*[0.80_f32, 0.90_f32].choose(rng).unwrap_or(&0.90));
    }
    style
}

fn apply_grid_containers(rng: &mut ChaCha8Rng, slots: &mut [ContainerSlot], tier: Tier) {
    if tier < Tier::Small {
        return;
    }
    let eligible: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.children.is_empty()
                && s.direction.is_none()
                && (3..=8).contains(&s.nodes.len())
                && s.nodes
                    .iter()
                    .all(|n| matches!(n.kind, NodeKind::Standard(_)))
        })
        .map(|(i, _)| i)
        .collect();

    let max_grids = match tier {
        Tier::Tiny => 0,
        Tier::Small | Tier::Medium => 1,
        Tier::Large | Tier::Stress => 2,
    };
    let mut converted = 0_usize;
    for idx in eligible {
        if converted >= max_grids {
            break;
        }
        if (converted == 0 || rng.random_bool(0.5))
            && let Some(slot) = slots.get_mut(idx)
        {
            let cols = if slot.nodes.len() >= 5 { 3 } else { 2 };
            slot.grid = Some(ContainerGrid {
                columns: Some(cols),
                rows: None,
                gap: if rng.random_bool(0.5) { 12 } else { 16 },
            });
            converted = converted.saturating_add(1);
        }
    }
}

fn is_ancestor_or_same(path_a: &str, path_b: &str) -> bool {
    let segs_a: Vec<&str> = path_a.split('.').collect();
    let segs_b: Vec<&str> = path_b.split('.').collect();
    segs_a.starts_with(&segs_b) || segs_b.starts_with(&segs_a)
}

fn build_edges(
    rng: &mut ChaCha8Rng,
    archetype: Archetype,
    tier: Tier,
    target_edges: usize,
    slots: &[ContainerSlot],
    nodes: &[NodeRef],
    palette: &Palette,
) -> Vec<Edge> {
    if nodes.len() < 2 {
        return Vec::new();
    }

    let mut edges = Vec::with_capacity(target_edges);
    let mut seen_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();

    // 1. Add FK column-to-column edges first for SQL tables.
    add_sql_column_edges(rng, nodes, &mut edges, &mut seen_pairs, palette);

    // 2. Build a connected backbone tailored to the archetype.
    add_archetype_backbone(rng, archetype, nodes, &mut edges, &mut seen_pairs, palette);

    // 3. Fill up to target_edges with archetype-biased modular connections.
    let mut attempts = 0_usize;
    let max_attempts = target_edges.saturating_mul(8).max(32);
    while edges.len() < target_edges && attempts < max_attempts {
        attempts = attempts.saturating_add(1);
        let Some((src_idx, dst_idx)) = pick_edge_pair(rng, archetype, tier, nodes) else {
            continue;
        };
        if src_idx == dst_idx {
            continue;
        }
        let Some(src_node) = nodes.get(src_idx) else {
            continue;
        };
        let Some(dst_node) = nodes.get(dst_idx) else {
            continue;
        };
        if is_ancestor_or_same(&src_node.full_path, &dst_node.full_path) {
            continue;
        }

        let ordered = (src_idx.min(dst_idx), src_idx.max(dst_idx));
        let already_exists = seen_pairs.contains(&ordered);
        let allow_multi = already_exists && rng.random_bool(0.08);
        if already_exists && !allow_multi {
            continue;
        }
        seen_pairs.insert(ordered);

        let op = pick_operator(rng, archetype, allow_multi);
        edges.push(make_styled_edge(
            rng,
            &src_node.full_path,
            &dst_node.full_path,
            op,
            allow_multi,
            palette,
        ));
    }

    // 4. Add a small number of self-loops on leaf standard nodes.
    let self_loop_count = if archetype == Archetype::CyclicWorkflow {
        if tier >= Tier::Medium { 2 } else { 1 }
    } else {
        usize::from(tier >= Tier::Large && rng.random_bool(0.6))
    };
    for _ in 0..self_loop_count {
        let candidates: Vec<&NodeRef> = nodes.iter().filter(|n| n.is_standard).collect();
        if let Some(node) = candidates.choose(rng) {
            edges.push(Edge {
                source: node.full_path.clone(),
                target: node.full_path.clone(),
                operator: EdgeOperator::Forward,
                label: Some("retry".to_owned()),
                source_arrowhead: None,
                target_arrowhead: None,
                style: EdgeStyle {
                    stroke_dash: Some(3),
                    animated: true,
                    ..EdgeStyle::default()
                },
            });
        }
    }

    // 5. Add 1–2 disjoint container-to-container edges on Medium+ hierarchical diagrams.
    if tier >= Tier::Medium && slots.len() >= 2 && rng.random_bool(0.6) {
        add_container_edges(rng, slots, &mut edges, palette);
    }

    edges
}

fn add_sql_column_edges(
    rng: &mut ChaCha8Rng,
    nodes: &[NodeRef],
    edges: &mut Vec<Edge>,
    seen_pairs: &mut BTreeSet<(usize, usize)>,
    palette: &Palette,
) {
    let sql_indices: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.is_sql)
        .map(|(i, _)| i)
        .collect();
    if sql_indices.len() < 2 {
        return;
    }

    for pos in 1..sql_indices.len() {
        let Some(&src_idx) = sql_indices.get(pos) else {
            continue;
        };
        let Some(src) = nodes.get(src_idx) else {
            continue;
        };
        let same_container_prior: Vec<usize> = sql_indices
            .iter()
            .take(pos)
            .copied()
            .filter(|&cand| {
                nodes
                    .get(cand)
                    .is_some_and(|d| d.container_path == src.container_path)
            })
            .collect();
        let chosen_dst = if !same_container_prior.is_empty() && rng.random_bool(0.75) {
            same_container_prior.choose(rng).copied()
        } else {
            sql_indices.get(rng.random_range(0..pos)).copied()
        };
        let Some(dst_idx) = chosen_dst else {
            continue;
        };
        let Some(dst) = nodes.get(dst_idx) else {
            continue;
        };
        if is_ancestor_or_same(&src.full_path, &dst.full_path) {
            continue;
        }
        if let (Some(fk), Some(pk)) = (src.fk_columns.first(), dst.pk_column.as_ref()) {
            let src_path = format!("{}.{fk}", src.full_path);
            let dst_path = format!("{}.{pk}", dst.full_path);
            seen_pairs.insert((src_idx.min(dst_idx), src_idx.max(dst_idx)));
            edges.push(Edge {
                source: src_path,
                target: dst_path,
                operator: EdgeOperator::Forward,
                label: Some("references".to_owned()),
                source_arrowhead: Some(ArrowheadSpec {
                    shape: None,
                    filled: false,
                    label: Some("0..*".to_owned()),
                }),
                target_arrowhead: Some(ArrowheadSpec {
                    shape: Some(ArrowheadShape::CfOneRequired),
                    filled: false,
                    label: Some("1".to_owned()),
                }),
                style: pick_edge_style(rng, EdgeOperator::Forward, palette),
            });
        }
    }
}

fn add_backbone_edge(
    rng: &mut ChaCha8Rng,
    archetype: Archetype,
    pair: (usize, usize),
    nodes: &[NodeRef],
    edges: &mut Vec<Edge>,
    seen_pairs: &mut BTreeSet<(usize, usize)>,
    palette: &Palette,
) {
    let (src_idx, dst_idx) = pair;
    let Some(src) = nodes.get(src_idx) else {
        return;
    };
    let Some(dst) = nodes.get(dst_idx) else {
        return;
    };
    if src_idx == dst_idx || is_ancestor_or_same(&src.full_path, &dst.full_path) {
        return;
    }
    let ordered = (src_idx.min(dst_idx), src_idx.max(dst_idx));
    if !seen_pairs.insert(ordered) {
        return;
    }
    let op = if archetype == Archetype::HubAndSpoke && rng.random_bool(0.25) {
        EdgeOperator::Bidirectional
    } else {
        EdgeOperator::Forward
    };
    edges.push(make_styled_edge(
        rng,
        &src.full_path,
        &dst.full_path,
        op,
        false,
        palette,
    ));
}

fn add_archetype_backbone(
    rng: &mut ChaCha8Rng,
    archetype: Archetype,
    nodes: &[NodeRef],
    edges: &mut Vec<Edge>,
    seen_pairs: &mut BTreeSet<(usize, usize)>,
    palette: &Palette,
) {
    let mut by_container: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        by_container
            .entry(node.container_path.as_str())
            .or_default()
            .push(idx);
    }

    let groups: Vec<Vec<usize>> = by_container.into_values().collect();
    for group in &groups {
        for pos in 1..group.len() {
            let parent_pos = match archetype {
                Archetype::TreeHierarchy => pos.saturating_sub(1) / 2,
                Archetype::HubAndSpoke => {
                    if pos <= 2 || rng.random_bool(0.75) {
                        0
                    } else {
                        rng.random_range(0..pos.min(3))
                    }
                }
                Archetype::LayeredDag
                | Archetype::MultiTier
                | Archetype::CyclicWorkflow
                | Archetype::ClusteredMesh
                | Archetype::DataSchema => pos.saturating_sub(1),
            };
            if let (Some(&src_idx), Some(&dst_idx)) = (group.get(parent_pos), group.get(pos)) {
                add_backbone_edge(
                    rng,
                    archetype,
                    (src_idx, dst_idx),
                    nodes,
                    edges,
                    seen_pairs,
                    palette,
                );
            }
        }
    }

    // Bridge adjacent container groups via sparse gateway edges.
    for g_idx in 1..groups.len() {
        let Some(prev_group) = groups.get(g_idx.saturating_sub(1)) else {
            continue;
        };
        let Some(curr_group) = groups.get(g_idx) else {
            continue;
        };
        let gateway_src = if archetype == Archetype::HubAndSpoke {
            groups.first().and_then(|g| g.first()).copied()
        } else {
            prev_group.last().copied()
        };
        if let (Some(src_idx), Some(&dst_idx)) = (gateway_src, curr_group.first()) {
            add_backbone_edge(
                rng,
                archetype,
                (src_idx, dst_idx),
                nodes,
                edges,
                seen_pairs,
                palette,
            );
        }
    }
}

fn pick_edge_pair(
    rng: &mut ChaCha8Rng,
    archetype: Archetype,
    tier: Tier,
    nodes: &[NodeRef],
) -> Option<(usize, usize)> {
    let n = nodes.len();
    if n < 2 {
        return None;
    }

    let intra_prob = match (archetype, tier) {
        (Archetype::HubAndSpoke, Tier::Large | Tier::Stress) => 0.65,
        (Archetype::HubAndSpoke, _) => 0.60,
        (_, Tier::Large | Tier::Stress) => 0.82,
        (_, Tier::Small | Tier::Medium) => 0.72,
        (_, Tier::Tiny) => 0.55,
    };

    if rng.random_bool(intra_prob) {
        let mut by_container: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            by_container
                .entry(node.container_path.as_str())
                .or_default()
                .push(idx);
        }
        let multi_groups: Vec<Vec<usize>> = by_container
            .into_values()
            .filter(|g| g.len() >= 2)
            .collect();
        if let Some(group) = multi_groups.choose(rng) {
            let pos_a = rng.random_range(0..group.len());
            let mut pos_b = rng.random_range(0..group.len());
            if pos_a == pos_b {
                pos_b = pos_a
                    .saturating_add(1)
                    .checked_rem(group.len())
                    .unwrap_or(0);
            }
            if let (Some(&a), Some(&b)) = (group.get(pos_a), group.get(pos_b)) {
                return Some(orient_pair(archetype, nodes, a, b));
            }
        }
    }

    let a = if archetype == Archetype::HubAndSpoke && rng.random_bool(0.70) {
        rng.random_range(0..n.min(3))
    } else {
        rng.random_range(0..n)
    };
    let b = rng.random_range(0..n);
    Some(orient_pair(archetype, nodes, a, b))
}

fn orient_pair(archetype: Archetype, nodes: &[NodeRef], a: usize, b: usize) -> (usize, usize) {
    if matches!(archetype, Archetype::LayeredDag | Archetype::MultiTier) {
        let layer_a = nodes.get(a).map_or(0, |x| x.layer_hint);
        let layer_b = nodes.get(b).map_or(0, |x| x.layer_hint);
        if (layer_a, a) <= (layer_b, b) {
            (a, b)
        } else {
            (b, a)
        }
    } else {
        (a, b)
    }
}

fn pick_operator(rng: &mut ChaCha8Rng, archetype: Archetype, is_multi: bool) -> EdgeOperator {
    if is_multi {
        return if rng.random_bool(0.5) {
            EdgeOperator::Forward
        } else {
            EdgeOperator::Backward
        };
    }
    match archetype {
        Archetype::LayeredDag | Archetype::TreeHierarchy => EdgeOperator::Forward,
        Archetype::CyclicWorkflow => match rng.random_range(0_u8..10_u8) {
            0..=6 => EdgeOperator::Forward,
            7..=8 => EdgeOperator::Backward,
            _ => EdgeOperator::Bidirectional,
        },
        Archetype::HubAndSpoke
        | Archetype::MultiTier
        | Archetype::ClusteredMesh
        | Archetype::DataSchema => match rng.random_range(0_u8..12_u8) {
            0..=7 => EdgeOperator::Forward,
            8..=9 => EdgeOperator::Bidirectional,
            10 => EdgeOperator::Backward,
            _ => EdgeOperator::Undirected,
        },
    }
}

fn make_styled_edge(
    rng: &mut ChaCha8Rng,
    source: &str,
    target: &str,
    operator: EdgeOperator,
    force_label: bool,
    palette: &Palette,
) -> Edge {
    let has_label = force_label || rng.random_bool(0.48);
    let label = has_label
        .then(|| *EDGE_LABELS.choose(rng).unwrap_or(&"call"))
        .map(str::to_owned);

    let source_arrowhead = build_arrowhead(rng, operator.has_source_arrow());
    let target_arrowhead = build_arrowhead(rng, operator.has_target_arrow());
    let style = pick_edge_style(rng, operator, palette);

    Edge {
        source: source.to_owned(),
        target: target.to_owned(),
        operator,
        label,
        source_arrowhead,
        target_arrowhead,
        style,
    }
}

fn build_arrowhead(rng: &mut ChaCha8Rng, has_arrow_end: bool) -> Option<ArrowheadSpec> {
    if !has_arrow_end {
        if rng.random_bool(0.08) {
            return Some(ArrowheadSpec {
                shape: None,
                filled: false,
                label: Some("1".to_owned()),
            });
        }
        return None;
    }
    if !rng.random_bool(0.22) {
        return None;
    }
    let shape = *[
        ArrowheadShape::Triangle,
        ArrowheadShape::Arrow,
        ArrowheadShape::Diamond,
        ArrowheadShape::Circle,
        ArrowheadShape::Box,
        ArrowheadShape::CfMany,
    ]
    .choose(rng)
    .unwrap_or(&ArrowheadShape::Triangle);
    let filled = shape.supports_filled() && rng.random_bool(0.5);
    let label = rng
        .random_bool(0.35)
        .then(|| *["1", "0..*", "N"].choose(rng).unwrap_or(&"1"))
        .map(str::to_owned);
    Some(ArrowheadSpec {
        shape: Some(shape),
        filled,
        label,
    })
}

fn pick_edge_style(rng: &mut ChaCha8Rng, operator: EdgeOperator, palette: &Palette) -> EdgeStyle {
    let mut style = EdgeStyle::default();
    if palette.name != "theme_only" && rng.random_bool(0.35) {
        style.stroke = palette.edge_strokes.choose(rng).copied().map(str::to_owned);
    }
    if rng.random_bool(0.18) {
        style.stroke_width = Some(*[2_u8, 3_u8].choose(rng).unwrap_or(&2));
    }
    if rng.random_bool(0.18) {
        style.stroke_dash = Some(*[3_u8, 5_u8].choose(rng).unwrap_or(&3));
        if operator.is_directed() && rng.random_bool(0.45) {
            style.animated = true;
        }
    }
    style
}

fn add_container_edges(
    rng: &mut ChaCha8Rng,
    slots: &[ContainerSlot],
    edges: &mut Vec<Edge>,
    palette: &Palette,
) {
    let mut pairs: Vec<(&ContainerSlot, &ContainerSlot)> = Vec::new();
    for (i, a) in slots.iter().enumerate() {
        for b in slots.iter().skip(i.saturating_add(1)) {
            if !is_ancestor_or_same(&a.full_path, &b.full_path) {
                pairs.push((a, b));
            }
        }
    }
    if let Some(&(a, b)) = pairs.choose(rng) {
        edges.push(make_styled_edge(
            rng,
            &a.full_path,
            &b.full_path,
            EdgeOperator::Forward,
            true,
            palette,
        ));
    }
}

fn assemble_containers(slots: &mut [ContainerSlot]) -> Vec<Container> {
    fn build_one(idx: usize, slots: &mut [ContainerSlot]) -> Option<Container> {
        let child_ids = slots.get(idx)?.children.clone();
        let mut children = Vec::with_capacity(child_ids.len());
        for c_idx in child_ids {
            if let Some(child) = build_one(c_idx, slots) {
                children.push(child);
            }
        }
        let slot = slots.get_mut(idx)?;
        Some(Container {
            id: slot.id.clone(),
            label: slot.label.clone(),
            direction: slot.direction,
            grid: slot.grid,
            style: slot.style.clone(),
            nodes: std::mem::take(&mut slot.nodes),
            children,
        })
    }

    let root_indices: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.parent.is_none())
        .map(|(i, _)| i)
        .collect();
    let mut out = Vec::with_capacity(root_indices.len());
    for idx in root_indices {
        if let Some(c) = build_one(idx, slots) {
            out.push(c);
        }
    }
    out
}

/// `id` qualified by its enclosing `scope`.
fn join_path(scope: &str, id: &str) -> String {
    if scope.is_empty() {
        id.to_owned()
    } else {
        format!("{scope}.{id}")
    }
}

/// Compute structural graph metrics for a generated [`DiagramSpec`].
#[must_use]
pub fn compute_metrics(spec: &DiagramSpec) -> DiagramMetrics {
    struct WalkState {
        nodes: usize,
        standard_nodes: usize,
        sql_tables: usize,
        classes: usize,
        containers: usize,
        grid_containers: usize,
        max_depth: usize,
        parent_scope: BTreeMap<String, String>,
        container_paths: BTreeSet<String>,
        column_paths: BTreeSet<String>,
        shapes: BTreeSet<&'static str>,
    }

    fn record_node(node: &Node, scope: &str, state: &mut WalkState) {
        let full_path = join_path(scope, &node.id);
        state.nodes = state.nodes.saturating_add(1);
        state
            .parent_scope
            .insert(full_path.clone(), scope.to_owned());
        match &node.kind {
            NodeKind::Standard(shape) => {
                state.standard_nodes = state.standard_nodes.saturating_add(1);
                state.shapes.insert(shape.d2_name());
            }
            NodeKind::SqlTable(cols) => {
                state.sql_tables = state.sql_tables.saturating_add(1);
                state.shapes.insert("sql-table");
                for col in cols {
                    state
                        .column_paths
                        .insert(format!("{full_path}.{}", col.name));
                }
            }
            NodeKind::Class(_) => {
                state.classes = state.classes.saturating_add(1);
                state.shapes.insert("class");
            }
        }
    }

    fn walk_container(c: &Container, parent_scope: &str, depth: usize, state: &mut WalkState) {
        let full_path = join_path(parent_scope, &c.id);
        state.containers = state.containers.saturating_add(1);
        if c.grid.is_some() {
            state.grid_containers = state.grid_containers.saturating_add(1);
        }
        state.max_depth = state.max_depth.max(depth);
        state.container_paths.insert(full_path.clone());
        state
            .parent_scope
            .insert(full_path.clone(), full_path.clone());

        for node in &c.nodes {
            record_node(node, &full_path, state);
        }
        for child in &c.children {
            walk_container(child, &full_path, depth.saturating_add(1), state);
        }
    }

    let mut state = WalkState {
        nodes: 0,
        standard_nodes: 0,
        sql_tables: 0,
        classes: 0,
        containers: 0,
        grid_containers: 0,
        max_depth: 0,
        parent_scope: BTreeMap::new(),
        container_paths: BTreeSet::new(),
        column_paths: BTreeSet::new(),
        shapes: BTreeSet::new(),
    };

    for node in &spec.root_nodes {
        record_node(node, "", &mut state);
    }
    for container in &spec.containers {
        walk_container(container, "", 1, &mut state);
    }

    let scope_of = |endpoint: &str| -> String {
        if let Some(scope) = state.parent_scope.get(endpoint) {
            return scope.clone();
        }
        if state.column_paths.contains(endpoint)
            && let Some((table_path, _)) = endpoint.rsplit_once('.')
            && let Some(scope) = state.parent_scope.get(table_path)
        {
            return scope.clone();
        }
        String::new()
    };

    let mut labeled_edges = 0_usize;
    let mut cross_container_edges = 0_usize;
    let mut container_edges = 0_usize;
    let mut self_loops = 0_usize;
    let mut column_edges = 0_usize;
    let mut pair_counts: BTreeMap<(String, String), usize> = BTreeMap::new();

    for edge in &spec.edges {
        if edge.label.is_some() {
            labeled_edges = labeled_edges.saturating_add(1);
        }
        if edge.source == edge.target {
            self_loops = self_loops.saturating_add(1);
        }
        if state.column_paths.contains(&edge.source) || state.column_paths.contains(&edge.target) {
            column_edges = column_edges.saturating_add(1);
        }
        if state.container_paths.contains(&edge.source)
            || state.container_paths.contains(&edge.target)
        {
            container_edges = container_edges.saturating_add(1);
        }
        if scope_of(&edge.source) != scope_of(&edge.target) {
            cross_container_edges = cross_container_edges.saturating_add(1);
        }
        let pair = if edge.source <= edge.target {
            (edge.source.clone(), edge.target.clone())
        } else {
            (edge.target.clone(), edge.source.clone())
        };
        {
            let slot = &mut *pair_counts.entry(pair).or_insert(0);
            *slot = slot.saturating_add(1);
        };
    }

    let multi_edges: usize = pair_counts
        .into_values()
        .map(|cnt| cnt.saturating_sub(1))
        .sum();

    DiagramMetrics {
        nodes: state.nodes,
        standard_nodes: state.standard_nodes,
        sql_tables: state.sql_tables,
        classes: state.classes,
        containers: state.containers,
        grid_containers: state.grid_containers,
        max_depth: state.max_depth,
        edges: spec.edges.len(),
        labeled_edges,
        cross_container_edges,
        container_edges,
        self_loops,
        multi_edges,
        column_edges,
        distinct_shapes: state.shapes.len(),
        palette: spec.palette_name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_seed_is_deterministic_and_unique_across_slots() {
        assert_eq!(derive_seed(42, 0), derive_seed(42, 0));
        assert_ne!(derive_seed(42, 0), derive_seed(42, 1));
        assert_ne!(derive_seed(42, 0), derive_seed(99, 0));
    }

    #[test]
    fn tier_for_slot_progresses_monotonically() {
        let tiers = Tier::all();
        for count in [1_usize, 3, 5, 10, 25] {
            let assigned: Vec<Tier> = (0..count)
                .map(|idx| tier_for_slot(idx, count, tiers))
                .collect();
            for pair in assigned.windows(2) {
                assert!(pair[0] <= pair[1], "count={count} regressed");
            }
            if count >= tiers.len() {
                let unique: BTreeSet<Tier> = assigned.into_iter().collect();
                assert_eq!(unique.len(), tiers.len());
            }
        }
    }

    #[test]
    fn generated_diagrams_never_emit_ancestor_descendant_edges_and_stay_modular() {
        let cfg = GenerateConfig::default();
        let archetypes = [
            Archetype::LayeredDag,
            Archetype::TreeHierarchy,
            Archetype::HubAndSpoke,
            Archetype::MultiTier,
            Archetype::CyclicWorkflow,
            Archetype::ClusteredMesh,
            Archetype::DataSchema,
        ];
        let mut idx = 0_usize;
        for &tier in Tier::all() {
            for &arch in &archetypes {
                let spec = generate_diagram(&cfg, idx, format!("t{idx:03}"), tier, arch).unwrap();
                for edge in &spec.edges {
                    let src_obj = edge
                        .source
                        .rsplit_once('.')
                        .filter(|_| is_sql_column(&spec, &edge.source))
                        .map_or(edge.source.as_str(), |(t, _)| t);
                    let dst_obj = edge
                        .target
                        .rsplit_once('.')
                        .filter(|_| is_sql_column(&spec, &edge.target))
                        .map_or(edge.target.as_str(), |(t, _)| t);
                    if src_obj != dst_obj {
                        assert!(
                            !is_ancestor_or_same(src_obj, dst_obj),
                            "ancestor-descendant edge {} -> {} in {tier}/{arch}",
                            edge.source,
                            edge.target
                        );
                    }
                }
                if tier >= Tier::Large && arch != Archetype::HubAndSpoke {
                    let metrics = compute_metrics(&spec);
                    let ratio = (metrics.cross_container_edges * 100) / metrics.edges.max(1);
                    assert!(
                        ratio < 55,
                        "cross-container ratio {ratio}% too high on {tier}/{arch}"
                    );
                }
                idx += 1;
            }
        }
    }

    fn is_sql_column(spec: &DiagramSpec, path: &str) -> bool {
        fn check_node(node: &Node, prefix: &str, path: &str) -> bool {
            let full = if prefix.is_empty() {
                node.id.clone()
            } else {
                format!("{prefix}.{}", node.id)
            };
            if let NodeKind::SqlTable(cols) = &node.kind {
                return cols.iter().any(|c| format!("{full}.{}", c.name) == path);
            }
            false
        }
        fn check_container(c: &Container, prefix: &str, path: &str) -> bool {
            let full = if prefix.is_empty() {
                c.id.clone()
            } else {
                format!("{prefix}.{}", c.id)
            };
            c.nodes.iter().any(|n| check_node(n, &full, path))
                || c.children.iter().any(|ch| check_container(ch, &full, path))
        }
        spec.root_nodes.iter().any(|n| check_node(n, "", path))
            || spec.containers.iter().any(|c| check_container(c, "", path))
    }
}
