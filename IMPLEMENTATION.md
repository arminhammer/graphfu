# Graph Layout Workspace — Implementation & Handoff Tracker

> **Living Handoff Document**: Keep this file up to date after every completed step or milestone so any session can resume cleanly without losing design context, metric definitions, or progress.
>
> **Crate names**: the workspace was consolidated in December 2026. Earlier entries below use the old names: `graph-layout-analyzer` and `graph-layout-corpus` are now the `analyzer` and `corpus` modules of `graph-layout-eval`; `graph-layout-iso-icon` and `graph-layout-iso-scene` are now `graph-layout-iso` (the icon generator is its `icon` module); `graph-layout-cli`, `graph-layout-client` and the `iso-icon` binary are now the `graph-layout` crate and its single `graph-layout` binary. The `justfile` and `scripts/` were replaced by `mise.toml` tasks. Later the same month `graph-layout-k8s`, `graph-layout-cfn` and `graph-layout-mermaid` became the `input::k8s`, `input::cfn` and `input::mermaid` modules of `graph-layout` (the `helm` feature is gone: Helm rendering is native-only by target). Then the project was renamed from `graph-layout` to `graphmason`: every `graph-layout*` crate, binary and directory named above is now `graphmason*` (`graphmason`, `graphmason-engine`, `graphmason-iso`, `graphmason-eval`), and the benchmark's own engine label is `graphmason_engine`.

---

## 1. Project Goals & Non-Negotiable Constraints

1. **Multi-crate pure-Rust Cargo workspace** (`edition = "2024"`, `rust-version = "1.100"`, `resolver = "3"`):
   - `crates/graph-layout-engine` — **100% pure Rust** diagram parser, compound graph IR, multi-strategy portfolio layout engine, orthogonal edge router, and SVG renderer.
   - `crates/graph-layout-iso` — Isometric icon generator (`icon` module, with embedded AWS/CNCF artwork) and semantic isometric scenes (kinds, registry, composition).
   - `crates/graph-layout-eval` — Evaluation tooling: universal SVG layout quality analyzer (`analyzer`: GEG + defect penalties + diagram aesthetic metrics) and deterministic D2 corpus generator, manifest manager, and multi-engine `d2` runner (`corpus`).
   - `crates/graph-layout` — Public library (`layout_svg`, `layout_scene`, …), readers for the non-D2 inputs (`input::{k8s,cfn,mermaid}`), WebAssembly module, and the single `graph-layout` binary (`layout`, `icon`, `corpus`, `generate`, `render`, `analyze`, `benchmark`, `calibrate`, `preference-sheet`).
2. **Pure-Rust Engine Guarantee**: `crates/graph-layout-engine` must depend **only** on pure-Rust runtime dependencies (`serde`, `thiserror`, `kurbo` — **zero** C/FFI bindings, **zero** `usvg`/`roxmltree`/`clap`). `graph-layout-eval` may only appear under `[dev-dependencies]` of `graph-layout-engine`.
3. **Input Formats Are Modules, Not Crates**: readers for inputs other than D2 (Kubernetes/Helm, CloudFormation/CDK, Mermaid, and any new ones) live under `crates/graph-layout/src/input/`, with their BDD suites as `crates/graph-layout/tests/<format>.rs` + `tests/<format>/`. Do not add a crate per format.
4. **No `clap` in Library Crates**: `graph-layout-engine`, `graph-layout-iso` and `graph-layout-eval` have zero `clap` dependency; CLI argument wrappers live exclusively in the `graph-layout` binary (`crates/graph-layout/src/cli/`).
5. **Core Engine Capabilities**:
   - Format-agnostic compound graph IR (`GraphDocument`) supporting **nested containers** (recursive per-container direction, explicit `GridSpec`), **orthogonal edges**, **ports** (including `sql-table` columns and explicit perimeter sides/orders), and **pinned coordinates** (`top`/`left`).
   - Pluggable source-format frontends starting with a 100% pure-Rust **D2 parser** (`D2Parser`).
   - **Mixture-of-Experts / Portfolio Engine** (`PortfolioEngine`): runs 5 distinct placement strategies (`Layered`, `OrthoTree`, `GridPack`, `ConstrainedStress`, `HolaArcol`), routes orthogonally with port assignment + corridor obstacle avoidance + nudging, ranks candidates deterministically, and picks the best layout.
6. **Engineering Discipline**:
   - **Red -> Green -> Refactor** Cucumber BDD tests (`.fail_on_skipped()` enabled) + focused `#[cfg(test)]` unit tests + executable doc tests.
   - Workspace-wide Clippy `pedantic` (denied) + panic-free lints (`unwrap_used`, `expect_used`, `panic`, `indexing_slicing` denied outside tests via `clippy.toml`; `missing_docs` and `unsafe_code` denied; exceptions only as `#[expect(..., reason = "...")]`; `RUSTDOCFLAGS="-D warnings"`).
   - Data-driven benchmarking against D2 (`dagre`, `elk_layered`, `elk_force`, `elk_stress`, `tala`) across 50 synthetic diagrams in `examples/` and 18 vendored upstream presets in `tests/fixtures/tala-layouts/`.

---

## 2. Workspace Architecture & Dependency DAG

```text
graph-layout/ (virtual Cargo workspace)
├── Cargo.toml                         # workspace members, resolver="3", shared lints, deps & profiles
├── Cargo.lock
├── clippy.toml
├── mise.toml                          # developer tasks (`mise tasks`)
├── rust-toolchain.toml                # pinned toolchain (1.100.1) + wasm32 target
├── IMPLEMENTATION.md                  # <-- this living tracker
├── assets/isometric/                  # isometric icon pack submodule(s)
├── examples/                          # 50-diagram generated corpus + D2 baselines (manifest.json)
├── out/                               # generated SVGs, compare.html, benchmark.json (ignored)
├── tests/fixtures/tala-layouts/       # 18 upstream d2-docs presets (7 real-world + 11 positioning, 32 SVGs)
└── crates/
    ├── graph-layout-engine/           # deps: kurbo, serde, thiserror  (eval in dev-deps only)
    ├── graph-layout-iso/              # deps: engine, base64, roxmltree, serde, thiserror, usvg
    ├── graph-layout-eval/             # deps: base64, rand, rand_chacha, roxmltree, serde, serde_json, thiserror, usvg
    └── graph-layout/                  # lib + cdylib (wasm) + bin `graph-layout`, `src/input/{k8s,cfn,mermaid}`; deps: engine, iso, eval (native only), serde_norway, clap, resvg, …
```

Dependency arrows:
- `graph-layout` -> `graph-layout-engine`, `graph-layout-iso`, `graph-layout-eval` (native only)
- `graph-layout-iso` -> `graph-layout-engine`
- `graph-layout-engine` -> *(no internal workspace runtime deps; `graph-layout-eval` in `[dev-dependencies]` only)*
- `graph-layout-eval` -> *(leaf library crate)*

---

## 3. Exact Metric Specifications (`graph-layout-analyzer`)

All normalized sub-metrics live in `[0.0, 1.0]` where **`1.0` = best**.

### 3.1 Existing Hard Defect Penalties & GEG Metrics
- Defect metrics: `edge_crossings`, `collinear_edge_overlaps`, `collinear_overlap_length`, `min_crossing_angle_deg`, `mean_crossing_angle_deg`, `edge_node_overlaps`, `node_overlaps`, `label_overlaps`, `label_edge_overlaps`.
- GEG metrics (`[MHW*25]`): `kruskal_stress` (`KSM`), `edge_length_deviation` (`ELD`), `node_resolution` (`NR`), `node_uniformity` (`NU`), `neighborhood_preservation` (`NP`), `edge_crossings_score` (`EC`).

### 3.2 Four New Diagram Aesthetic Metric Families (`DiagramAestheticMetrics`)

1. **Directed Flow Consistency** (`dag_likeness`, `raw_flow_consistency`, `directed_flow_consistency`):
   - Collect edges with distinct endpoints (`src != dst`). Filter directed edges (`e.is_directed`).
   - If `dir_count == 0`: `dag_likeness = 0.0`, `raw_flow_consistency = 1.0`, `directed_flow_consistency = 1.0`.
   - Otherwise run deterministic **Eades–Lin–Smyth greedy Feedback Arc Set** on directed edges to get `fwd_count` acyclic forward edges:
     - `acyclic_ratio = fwd_count / dir_count`
     - `dir_share = dir_count / total_edges.max(1)`
     - `dag_likeness = (dir_share * (2.0 * acyclic_ratio - 1.0).max(0.0)).clamp(0.0, 1.0)`
   - Along target unit vector `u` (`config.expected_direction`, or best of `[Down, Right, Up, Left]` if `None`), an edge is forward if `(dst - src) · u > 1.0`:
     - `raw_flow_consistency = forward_edges / dir_count`
     - `directed_flow_consistency = (1.0 - dag_likeness * (1.0 - raw_flow_consistency)).clamp(0.0, 1.0)`

2. **Normalized Bend Count & Edge Length** (`bend_score`, `edge_length_score`):
   - `bend_score = if edges == 0 { 1.0 } else { (1.0 / (1.0 + mean_edge_bends / 2.0)).clamp(0.0, 1.0) }`
   - Characteristic leaf node size `s`: median of `sqrt(w * h)` over leaf nodes (fallback `sqrt((cw * ch) / n.max(1))`, clamped `>= 16.0`).
   - `mean_detour_excess`: mean over edges with `d2 = first.distance(last) > 1.0` of `(len / d2 - 1.0).max(0.0)`.
   - `relative_span = (mean_edge_length / (2.0 * s) - 1.0).max(0.0)`.
   - `edge_length_score = if edges == 0 { 1.0 } else { (1.0 / (1.0 + 0.5 * mean_detour_excess + 0.5 * relative_span)).clamp(0.0, 1.0) }`.

3. **Grid Alignment / Distinct Track Count** (`distinct_x_tracks`, `distinct_y_tracks`, `grid_alignment_score`):
   - Over leaf nodes (`n = leaves.len()`, if `n <= 1` return `(n, n, 1.0)`):
   - Cluster sorted center X coordinates using running-mean tolerance `tol = (0.08 * s).clamp(4.0, 12.0)` -> `tx`. Repeat for center Y -> `ty`.
   - `t_min = (1..=n).map(|r| r + n.div_ceil(r)).min().unwrap_or(2)`
   - `grid_alignment_score = ((2 * n).saturating_sub(tx + ty) as f64 / (2 * n).saturating_sub(t_min).max(1) as f64).clamp(0.0, 1.0)`

4. **Aspect-Ratio Error & Wasted Whitespace** (`aspect_ratio_error`, `aspect_ratio_score`, `wasted_whitespace_ratio`, `whitespace_efficiency`):
   - If `config.target_aspect_ratio = Some(target)` (`> 0` finite): `aspect_ratio_error = ((cw / ch.max(1.0)) / target).ln().abs()`.
   - Else: `ar = cw.max(ch) / cw.min(ch).max(1.0)`, `aspect_ratio_error = (ar / 1.8).ln().max(0.0)`.
   - `aspect_ratio_score = (1.0 / (1.0 + aspect_ratio_error)).clamp(0.0, 1.0)`.
   - `32 x 32` occupancy grid over `(0..cw, 0..ch)`:
     - Empty canvas (0 leaf nodes, 0 edges): `wasted_whitespace_ratio = 0.0`, `whitespace_efficiency = 1.0`.
     - Otherwise a cell is occupied if its rect intersects any leaf bbox expanded by `(0.25 * s).clamp(12.0, 32.0)`, any edge segment expanded by `12.0`, or any label bbox expanded by `8.0`.
     - `whitespace_efficiency = (occupied / 1024.0).clamp(0.0, 1.0)`
     - `wasted_whitespace_ratio = (1.0 - whitespace_efficiency).clamp(0.0, 1.0)`

### 3.3 Composite `overall_score` (`0.0..=100.0`)
- Hard defect penalties (dominant): `crossing_pen` (cap `35.0`), `collinear_pen` (cap `20.0`), `edge_node_pen` (cap `22.0`), `node_pen` (cap `28.0`), `label_pen` (cap `12.0`), `angle_pen`.
- Soft aesthetic penalties:
  - `flow_pen = 12.0 * (1.0 - directed_flow_consistency)`
  - `bend_pen = 6.0 * (1.0 - bend_score)`
  - `length_pen = 6.0 * (1.0 - edge_length_score)`
  - `grid_pen = 8.0 * (1.0 - grid_alignment_score)`
  - `aspect_pen = 10.0 * (1.0 - aspect_ratio_score)`
  - `whitespace_pen = 8.0 * ((wasted_whitespace_ratio - 0.25).max(0.0) / 0.75)`
- Empty canvas (`0` leaf nodes and `0` edges) always scores `100.0`.

---

## 4. Phased Implementation Roadmap & Checklists

### Phase 0: Preset Fixture Baseline (Complete)
- [x] Vendor all 18 upstream `d2-docs` `static/blog/tala-layouts` presets (7 real-world x 3 engines + 11 positioning presets + 40 icons + manifests + licenses + `UPSTREAM`) into `tests/fixtures/tala-layouts/` with SHA-256 verification.
- [x] Add `tala_preset_layouts.feature` validating manifests, `d2 validate`, SVG analysis, and local D2 compilation.
- [x] Fix D2 multi-class extraction in `decode_d2_class` (`src/svg_analyze/extract.rs`).

### Phase 1: Multi-Crate Workspace, Analyzer Upgrade, Engine v0.1 & 50-Diagram Baseline (Current)

#### Step 1 — 4-Crate Cargo Workspace Refactor (Complete)
- [x] Create root virtual workspace `Cargo.toml` (`resolver = "3"`, shared lints & dependencies).
- [x] Migrate `src/svg_analyze/*` into `crates/graph-layout-analyzer` (`AnalyzeError`, no `clap`).
- [x] Migrate `src/{config,d2_emit,error,generator,manifest,model,renderer}.rs` + corpus/D2/tala BDD features into `crates/graph-layout-corpus` (no `clap`; `expected_direction` wiring queued with Step 2).
- [x] Scaffold `crates/graph-layout-engine` (pure Rust deps only).
- [x] Move `src/main.rs` into `crates/graph-layout-cli` (`[[bin]] name = "graph-layout"` with thin `clap` wrappers).
- [x] Remove legacy root `src/` and root `tests/{features.rs,features/,steps/}` while keeping `tests/fixtures/tala-layouts/`.
- [x] Run `cargo update --workspace` and confirm `cargo clippy --workspace` and `cargo test --workspace --locked` pass cleanly (17 analyzer unit + 6 analyzer BDD + 17 corpus unit + 16 corpus BDD + 1 doc test).

#### Step 2 — Analyzer Upgrades (Red -> Green)
- [x] **Red**: Update `crates/graph-layout-analyzer/tests/features/svg_analysis.feature` + steps with 5 new `@implemented` scenarios (directed flow consistency & DAG-likeness, bend/length penalties, grid track alignment, aspect-ratio/whitespace penalties, `SvgDialect::GraphLayout`); confirm tests fail before implementation.
- [x] **Green**: Add `FlowDirection`, `SvgDialect::GraphLayout`, `AnalyzeConfig::{expected_direction, target_aspect_ratio}`, `DiagramAestheticMetrics`, `ExtractedEdge::is_directed` (D2/Graphviz/Mermaid/GraphLayout/Generic arrowheads + `<-` reversal), `aesthetic_metrics.rs` + unit tests, and updated `score.rs`.
- [x] Verify `cargo test -p graph-layout-analyzer -p graph-layout-corpus --locked` and `clippy -D warnings` pass completely (verified: `19` analyzer unit tests, `11` analyzer BDD scenarios / `58` steps, `17` corpus unit tests, `16` corpus BDD scenarios / `82` steps, `1` doc test, clippy clean).

#### Step 3 — Pure-Rust `graph-layout-engine` v0.1 (Red -> Green)
- [x] **Red**: Add `crates/graph-layout-engine/tests/features/engine_foundation.feature` + steps covering parsing all 18 vendored `.d2` presets, parsing generated corpus diagrams across all 7 archetypes, compound/port/pinned layout invariants, and end-to-end `D2 -> PortfolioEngine -> render_svg -> analyze_svg_str`.
- [x] **Green**:
  - [x] `src/error.rs` (`LayoutError`) & `src/ir.rs` (format-agnostic compound IR with nested containers, ports, pinned positions, table/class rows, styles).
  - [x] `src/format/{mod.rs, d2/}` (`SourceFormat`, `GraphParser`, full pure-Rust `D2Parser` for all corpus & preset D2 constructs).
  - [x] `src/layout/` (`sizing.rs`, `layered.rs`, `grid.rs`, `stress.rs`, `routing.rs`, `scorer.rs`, `mod.rs` recursive container orchestration + `PortfolioEngine`).
  - [x] `src/svg.rs` (standalone SVG emitter with `data-layout-engine="graph-layout-engine"` semantic tags).
- [x] Verify `cargo test -p graph-layout-engine --locked` and `clippy -D warnings` pass completely (verified: `4` unit tests, `4` BDD scenarios / `15` steps, `1` doc test, clippy clean).

#### Step 4 — CLI Extensions & 50-Diagram Baseline Corpus
- [x] Update `crates/graph-layout-cli` (`analyze` table + `--direction`/`--target-ar`, new `layout` command, new `benchmark` command comparing D2 baselines vs `graph-layout-engine` on `examples/` and `tests/fixtures/tala-layouts/`).
- [x] Update `justfile` for workspace CI, 50-diagram `corpus`, and `benchmark`.
- [x] Regenerate `examples/` cleanly with `--count 50` across all 5 tiers and 7 D2 variants (`664/700` renders ok, `332/350` SVGs, `0` `dagre`/`elk_layered`/`elk_force`/`elk_stress` failures; 3 diagrams hit upstream TALA internal resource caps).
- [x] Run `benchmark` (`50/50` corpus, `7/7` real-world, `11/11` positioning) and record the baseline metrics table in Section 6 below.

#### Step 5 — Full Verification Gate
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
- [x] `cargo test --workspace --locked`
- [x] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`
- [x] Verify `examples/manifest.json` has 50 diagrams with populated `layout_metrics` including all new aesthetic fields (`332/332` succeeded SVGs verified).

### Phase 1.5: Analyzer Defect Calibration & Engine Overlap/Label Fixes (Complete)
- [x] **`graph-layout-analyzer`**: Detect non-ancestor container edge intrusions (`is_ancestor_or_same`), deep own-endpoint interior cut-throughs (`6px` inset after `12px` entry/exit trim), unmasked edge-on-own-label hits, `label_node_overlaps` (labels colliding with non-owner nodes/non-ancestor containers, overflowing owner boxes, or off-canvas bounds), XML `paint-order="stroke"` halo/backdrop recognition, and recalibrated `compute_overall_score` (`edge_node_pen` cap `34.0`, `label_pen` cap `22.0`).
- [x] **`graph-layout-engine`**: Lower `near:` placement (`top-center`, `bottom-center`), unbox unstyled `NodeShape::Text`, clean markdown punctuation with wider display sizing, route edges around non-ancestor containers and own interior boxes (`shrink_rect`), place edge labels with node/container/segment/sibling collision penalties, render edge labels last with `<tspan>` multiline wrapping and white halo (`paint-order="stroke" stroke="#ffffff"`), and align `scorer.rs` `count_edge_node_hits`.
- [x] **CLI & `out/compare.html`**: Surface `lblOv` (`label_overlaps + label_edge_overlaps + label_node_overlaps`) in `analyze`, `benchmark`, and `compare.html`.

---

### Phase 2: SOTA Compound Layered & WueOrtho Routing Upgrade (Complete)
- [x] Port-constrained crossing reduction (`layered.rs`: Eades feedback arc set, min-span layer tightening, dual-seed barycenter/median + adjacent swap + 2-opt sweeps honoring `PortSide`/`order`, monotonic best-crossing snapshot, connected-component shelf packing).
- [x] Two-pass compound container layout (`layout/mod.rs`: Pass 1 virtual border anchors and port orders; Pass 2 top-down mirror + row/col swap refinement using fast stamped incremental straight-crossing evaluation).
- [x] Brandes–Köpf horizontal coordinate assignment with Type-1 conflict marking and 4-bias balanced alignment + strict separation enforcement in `layered.rs`.
- [x] Orthogonal Hanan-grid A\* channel router with precomputed O(1) edge/crossing lookups, dynamic `SqlTable` side attachment, angular (`atan2`) face slot sorting, staircase nested stub depths, `nudge.rs` (rip-up-and-reroute, jog collapse, parallel channel separation), and collision-free label placement.

### Phase 3: Full HOLA / ARCOL, VPSC, OrthoTree & Constrained Stress Experts (Complete)
- [x] Full HOLA tree peeling (`stress.rs`: 2-core separation), ARCOL aspect-ratio-constrained stress majorization on the core, 1D VPSC + strict 2D non-overlap + Adaptive Constrained Alignment (ACA) orthogonalization, and rooted `tree::layout_rooted_subtree` reattachment.
- [x] Flow-Constrained Stress / CoLa expert enforcing directional constraints along a topological flow backbone alongside upgraded `GridPack` (topological flow ordering, crossing cost + local swaps for `n > 28`).
- [x] Symmetric Orthogonal Tree expert (`tree.rs`: `OrthoTree`, Reingold–Tilford 2D primary-interval contour merging + compact 2–5 column hub-star wrapping for `>= 6` direct leaf fans).

### Phase 4: Empirical Scorer Calibration, Shapes & Quality Gates (Complete)
- [x] Calibrated `PortfolioEngine` scorer (`scorer.rs`: unclamped ranking to prevent large-graph tie clamping, crossing ratio + tiebreaker, collinear pair + length penalties, edge-node hits, and `count_label_overlaps_estimate` checking leaf boxes, containers, headers, segments, and sibling labels; top-3 large-graph routing).
- [x] Crisp SVG shape emitters in `svg.rs` (`Cylinder`, `Document`, `Queue` pill, `Package`, `Callout`) matching `node.bbox`, plus analyzer nested-container parent linking (`extract.rs`).
- [x] BDD quality-regression gates in `crates/graph-layout-engine/tests/features/engine_foundation.feature` covering all 5 `StrategyKind` experts and preset defect/crossing thresholds across `fulcro_rad`, `lion_reader_frontend`, `mocha_soc`, and `printing-room`.

### Phase 5: Visual Quality Alignment, Ordered PCB Bus Routing & SVG Polish (Complete)

> **Execution Order Rule**: **Phase 5A (Analyzer & Scorer Calibration)** was completed and benchmarked *before* engine placement/routing (**5B–5D**), so score deltas reliably match human visual quality against TALA instead of exploiting scoring blind spots.

#### Phase 5A — Analyzer & Portfolio Scorer Re-Calibration (`graph-layout-analyzer`, `scorer.rs`)
- [x] **Container-header label checks** (`score.rs`): Removed the container exemption in `count_label_node_overlaps` so overflowing container titles and internal header collisions are penalized while clean external container captions remain valid.
- [x] **Fair external-icon & masked-edge label evaluation**: Fixed `group.mask().is_some()` propagation in `extract.rs`, allowed centered external node captions (`User01` above `person`), and kept genuine border crowding and collisions penalized.
- [x] **Scope-aware 2D `directed_flow_consistency`** (`aesthetic_metrics.rs` & `scorer.rs`): Grouped directed edges by lowest common ancestor container so autonomous multi-edge sub-containers may adopt compact horizontal/vertical orientations without false penalties.
- [x] **Tighter aspect-ratio, whitespace & container-sparsity penalties**: Tightened `aspect_ratio_error` (`ar / 1.45`), reduced oversized node halo padding, discounted edge-only occupancy (`0.25`), and penalized sparse internal containers in `scorer.rs`.
- [x] **Near-parallel edge crowding (`< 8px` gap) & header-strip crossings**: Penalized near-parallel edge pairs (`3–8px` gap, `>= 18px` run) and edges slicing through enclosing container header strips.

#### Phase 5B — Layout Cohesion, 2D Container Orientation & Hub Placement (`graph-layout-engine`)
- [x] **Per-container 2D orientation (`solve_container` / `solve_scope_with_2d`)**: Containers without explicit `direction` evaluate compact orthogonal vs inherited orientation (`O(1)` sibling placement reuse) for balanced aspect ratios and shorter cross-container paths.
- [x] **Cohesive skyline & gap-tucking component packing (`layered.rs::pack_component_blocks`, reused in `tree.rs` & `stress.rs`)**: Replaced naive shelf packing with AR-aware strip selection, open-row tucking, and row horizontal/vertical centering.
- [x] **Centered star-hub placement (`grid.rs::center_dominant_hub`)**: Seeded high-degree hubs centrally along the upstream edge (directed) or centroid (undirected/bidirectional) rather than extreme top-left corners.

#### Phase 5C — Ordered Parallel Bus Routing & Wider Uniform Nudging (`routing.rs`, `nudge.rs`)
- [x] **Ordered edge bundling (MLCM track ordering)**: Added adjacent-swap crossing minimization (`optimize_bus_order_mlcm`) inside `apply_cluster_spacing` so concentric parallel elbows wrap cleanly without internal twists.
- [x] **Global uniform channel nudging (`8–12px` target spacing)**: Widened cluster capture (`<= 12px`) and uniform step (`5..=11px`), widened `nudge_away` corridor spacing (`9px` / `10px` step), and broadened border port stagger margins (`evenly_spaced_staggered`).
- [x] **Container-header clearance routing**: Added enclosing container header title zones (`container_header_obstacle`) into both A* obstacle sets and `compute_clearance_band` corridor bounds.

#### Phase 5D — SVG Visual & Text Fidelity Polish (`svg.rs`, `sizing.rs`)
- [x] **Optional rounded orthogonal corners**: Added `SvgRenderOptions::edge_corner_radius` emitting smooth quadratic `Q` corner fillets while preserving strict orthogonal (`1.00`) geometry by default.
- [x] **Node `stroke-dasharray` emission**: Emitted `node.style.stroke_dash` across `<circle>`, `<ellipse>`, `<polygon>`, `<path>`, and `<rect>` leaf shapes.
- [x] **Complete shape emitters**: Added single-element `<path>` renderers for `Person` (with torso-centered labels), `Cloud`, `Step`, and `StoredData`.
- [x] **Markdown/newline cleanup & marker proportions**: Normalized literal `\n` line breaks and `#{1,6} ` headings across all shapes in `clean_display_text`, added `<tspan>` multi-line `<text>` emission in `emit_container` with dynamic `header_h`, and refined notched chevron arrowheads.

### Phase 6: Line Hops & Compactness Scoring (In Progress)

- [x] **Line hops** (`graph-layout-engine/src/hops.rs`, `svg.rs`): horizontal edges bridge vertical ones with semicircular arcs when clearance rules hold (arrow/bend/end margins, no node/label/container-border/foreign-edge in the footprint, parallel bundles of up to 3 merge into one wide arch). Controlled by `SvgRenderOptions::{edge_hops, edge_hop_radius}` (default on, `5px`).
- [x] **Analyzer hop collapse** (`geometry::collapse_hops`, `ExtractedEdge::hops`): hops are collapsed to their baseline so they never count as bends, length or non-orthogonality; bridged crossings are reported as `edge_hops` and charged `BRIDGED_CROSSING_WEIGHT = 0.2` of a crossing.
- [x] **Compactness** (`score.rs`): `edge_length_ratio` (mean edge length / `sqrt(canvas area)`) and `compactness_score` (geometric mean of node-area density and edge economy) add a `14`-point penalty; `whitespace_pen` weight halved and near-parallel "metro bundle" crowding penalty capped at `5`.
- [x] **Per-colour arrowheads**: one `<marker>` per edge stroke colour (markers in `<defs>` cannot inherit the edge colour); solid `12px` triangle in user-space units.
- [x] **Hop-aware, compactness-aware portfolio ranker** (`layout/scorer.rs`): crossings the renderer will bridge cost `0.2` of a real crossing; `compactness_penalty` mirrors the analyzer.
- [x] **Spacing race** (`LayoutConfig::spacing_scales`, default `[1.0, 0.8, 0.64]`): every strategy is also laid out with tighter node/layer spacing; the ranker keeps a tighter candidate only if routing stays clean.
- [x] **Minimum arrow run** (`routing::enforce_min_arrow_runs`, `14px`): slides the last bend away from arrow ends when a preceding parallel run can absorb it.
- [x] Fixed a latent non-total-order comparator in `face_slot_order` that panicked `sort_by` on some tighter-spacing candidates.
- [x] **Race gating** (`mod.rs::beats_incumbent`, `scorer::defect_vector`): a tighter-spacing candidate must have zero leaf overlaps and zero edge-through-node hits, and no more collinear pairs or label collisions than the incumbent. A BDD gate now checks all 50 corpus diagrams (the first version of the race regressed 7 of them). The ranker's container-header strip was aligned with the analyzer (`28px`, `4px` run tolerance).
- [x] Arrow-run pass lengthens short final runs: `6.1%` of directed edge ends were `< 12px` before, `1.4%` after. Remaining cases are 4-point Z-shaped edges whose first run cannot absorb the shift and 2-point stubs.
- [ ] **Tried and rejected**: placement compaction. Per-item order-preserving compaction cuts canvas area `3-4x` on `0038`/`0040` but removes routing channels (edge-node hits `3 -> ~100`, rank `-52 -> -214`); alignment-preserving slab compaction finds no empty slabs (area unchanged). Lowering the router `CROSSING_PENALTY` (`360 -> 90`) did not shorten edges and regressed `0036`. Both reverted.
- [ ] **Open**: `0040`/`0038` total edge length is `~2x`/`1.2x` TALA's; nested layered containers hold ~5x more area than their leaves need (`~0.05` density). Likely requires tighter Brandes-Koepf alignment inside nested containers rather than a post-pass.

### Phase 7: Trustworthy Scoring, Channel-Aware Compaction & Theory-Grounded Placement (Planned)

> **Why**: Phase 6 showed the engine winning on its own analyzer while `queue_workers`, `0020`, `0038`, `0040` still look worse than TALA. Fixed spacing leaves nested containers ~5x sparser than needed, and removing gaps (Phase 6 compaction experiments) starves routing. Order: 7A before 7B so improvements are measured against something that tracks human judgment.

#### Next three implementation priorities

1. [x] **Validate endpoints and arrowheads in the emitted SVG.** Start with edge `e33` in corpus diagram `0038`. Its path ends 33 SVG units from the destination diamond’s outline. Across the saved corpus, 134 directed endpoints in 13 diagrams lay more than 4 units from their destination polygon outline, measured before stroke and marker geometry. Give the router and renderer one definition of each shape boundary. Intersect the incoming or outgoing track with that boundary for implicit attachments, and honor the specified position for named ports. Reserve straight track for the marker and rounded corner. Add rendered-SVG regressions for visible tip contact, approach direction, and clearance on off-center attachments, self-loops, bidirectional edges, and short terminal segments with hops enabled. Rerun the corpus audit and report residual errors by shape and attachment type.

   The final SVG audit covers both ends of every edge in 50 freshly rendered corpus diagrams. All 9,848 endpoints pass the 0.25-unit outline tolerance, the exterior approach check, and the applicable marker-clearance and named-port checks. The router repairs reversed terminal runs after nudging. The renderer resolves contacts against the painted contour, sizes short markers to the available run, and places used port dots at their actual attachments. Rounded corners and hops reserve terminal space. [Audit results](out/endpoint-audit/report.json) · [Rendered reproducer](out/endpoint-audit/corpus/0038.svg)

2. [x] **Blind-review portfolio winners alongside rejected candidates and TALA.** Sample visually distinct rejected layouts for the same input. Hide engine identity, selection status, and score, and randomize display order. Record the reviewer’s overall choice, then their choice among engine candidates, before revealing provenance. Include the repaired `0038` candidate at about 1.29× TALA’s area and the selected layout at 1.41×. Measure how often the portfolio had a preferred drawing available and how often it selected it. Keep all votes for a diagram together in held-out evaluation (7A).

   The blind sheet is ready for human judgments. Each of eight diagrams has four anonymous drawings. Ranking all four, with ties allowed, records both choices without revealing the engine identities. Seven diagrams also have an optional timed tracing task. Six diagrams form the development set and two are reserved for checking a future change. (The review sheet, its generator and the recorded judgments were removed in the December 2026 cleanup; `graph-layout layout --candidates DIR` still captures the candidates.)

3. [ ] **Use the review to choose the next optimization.** If rejected engine candidates regularly win, improve selection first. If readers like the arrangement but lose individual connections, try bounded local moves on the affected corridor: reassign a free port, swap adjacent tracks, or reroute a few edges. Preserve surrounding geometry and carry track order through junctions and container borders (7E–7F). If the candidates share the same awkward arrangement, invest in a structurally different placement (7C–7D): align chains and repeated branches, identify split/join patterns, or lay out tree fringes separately from the cyclic core. Evaluate changes on held-out diagrams with the endpoint and routing checks, blind preferences, and timed path-tracing tasks. Record wrong destinations as well as completion time to assess metro tracks and hops. [HOLA](https://skieffer.info/publications/kieffer2016hola.pdf) · [Cognitive measurements of graph aesthetics](https://www.cs.kent.edu/~jmaletic/cs63903/papers/Ware02.pdf)

   **Decision from the first blind review.** Prioritize candidate selection. On five of six development diagrams, the user ranked a rejected engine drawing strictly above the selected drawing. On each of those five, the rejected drawing also won or tied overall. For `queue_workers`, TALA won outright and the selected engine candidate tied for best engine drawing. Use `0038` to test retaining a compact candidate for local routing repair before rejection. Its winning GridPack drawing still has 10 edge-node hits. Evaluate a revised selector on fresh diagrams as well as the existing two reserved diagrams, where the incumbent was already among the user's favorites.

   **Frozen-candidate replay.** The review report now also tries choosing the smallest reviewed engine drawing with the same four defect counts as the incumbent. On the six development diagrams it picks a top-ranked engine drawing twice, compared with once for the incumbent. It improves the rank on `0023` and `ross_overview`. Both rules pick a top-ranked engine drawing on both reserved diagrams. The experiment uses only the options the reviewer saw. Production scoring still uses the existing weights.

   **Routed placement repair.** After automatic selection on diagrams with up to 40 leaves, the engine can try moving one free leaf toward its peer on either axis for up to three directed edges that double back. It reroutes each trial and requires shorter total wire, less backtracking, a higher portfolio rank, and passing crossing and defect checks. The pass skips diagrams with authored grids or pinned positions. On `queue_workers`, the selected drawing uses 5,810 pixels of wire and 34 bends, down from 6,227 pixels and 39 bends. Both renders have zero crossings. The new drawing awaits human judgment. [Repaired drawing](out/routing-feedback/queue_workers.svg)

   **Painted outline verification.** The SVG audit now measures the arrow triangle and checks its orientation. Extending it to all 18 presets exposed a detached source at a rounded container corner on `leios_simulator`. The renderer now uses the painted radius for container contacts. All endpoints pass on 50 corpus diagrams and 18 presets. [Audit results](out/routing-feedback/endpoint-audit.json)

   **Repeated forks and joins.** Small auto-layouts now try a shared row arrangement when at least two independent directed fans occur in eligible container scopes. The task row is centered on its hub, and frames are remeasured and routed with both the winning strategy and layered placement when those differ. Both trials compete under the existing score and defect checks. On `queue_workers`, the layered trial repeats both producer layouts and all three worker task rows. It uses 4,895 pixels of wire and two unbridged crossings. The selected drawing uses 5,810 pixels and has zero crossings. In a direct follow-up review, the user preferred the layered shared-row candidate over that selection. Record this as a preference between these two engine drawings. The original blind rankings predate this candidate. [Shared-row candidate](out/routing-feedback/queue_workers_parallel.png) · [Selected drawing](out/routing-feedback/queue_workers_revised.png)

   **Legibility follow-up.** Cylinder labels use the space below the painted lid. The router reserves space beside leaves, shifts tracks running along frame borders when the channel permits, and places captions against measured multiline headers. The branch trial can also offset the task row to leave a straight approach beside a nested frame title. On `queue_workers`, automatic selection now retains the repeated arrangement with 20 bends and two bridged crossings. The SVG analyzer reports zero caption overlaps with nodes, edges, or other captions. [Updated PNG](out/routing-feedback/queue_workers_legibility.png)

   **Cross-frame channels and centered ports.** For implicit ports on different frames, try a straight exit and entry with the turns in the gap between the two sibling blocks. Prefer the center of an available face and retain separated attachment positions on shared faces. On `queue_workers`, the RabbitMQ and NATS wires now turn between Service02 and the storage frame. User03 connects at the side of the body and the Ring Buffer receives its input at the middle of the cylinder’s left side. [Updated PNG](out/routing-feedback/queue_workers_channel.png)

#### Phase 7A — Human-Calibrated Yardstick (`graphmason-eval`, `graphmason-engine`, `tests/fixtures/preferences/`)
- [x] **Preference set**: 40 judgments across engine, TALA, ELK, and Dagre renders. Baseline agreement was 25/35 decided pairs (71.4%), with 5 human ties.
- [x] **Audit baseline disagreements**: The preferred side was larger by canvas area in 9 of 10 disagreements and had fewer detected edge-node hits in only one (`0034`). For `0001`, ELK Layered had two detected edge-node hits against zero and larger effective text (25.8 px vs 12.6 px). For `0034`, the engine had fewer crossings (125 vs 466) and edge-node hits (2 vs 109).
- [x] **Preserve ranking below the display floor**: Calibration compares unclamped analyzer scores (`analyze_svg_file_with_rank`). Shared-endpoint bus fork/merge exemptions (`ross_overview/tala.svg`: 5 false crossings / 5 false collinear overlaps -> `0`/`0`) and non-own leaf contour checks (`enters_contour`) in `score.rs` recover both contour and bus false positives without changing default score weights.
- [x] **Validate scoring changes**: Added `diagram_group` and `CalibrationReport::{group_count, groups_fully_agreed}` in `preferences.rs` and `cli/calibrate.rs`. Default calibrated weights achieve **28/35 decided pairs (80.0%) across 26 diagram groups (19 fully agreed), 5 ties** (strict 26-group LODO weight tweaks offered no improvement, so defaults are preserved). Updated both analyzer (`score.rs::compute_legibility`) and engine (`scorer.rs::legibility_penalty`) legibility scaling to fit `max(canvas_width, canvas_height)` symmetrically inside `target_view_width` (`1200px`), restored a balanced linear crossing slope (`0.35`) in `scorer.rs`, and gated portfolio race variants against unraced baseline defects (`layout/mod.rs::passes_race_gate`) alongside end-trimmed shared-bus collinear detection, enclosing-container border label hits, scale-free `bend_score` / `edge_length_score`, and canvas-AR penalties.
- [x] **Legibility at viewing size**: effective text px when the canvas fits symmetrically inside a `1200px` max-dimension viewport (`max(cw, ch)`) and a penalty below a readable floor; `0040` (8000x9000) and narrow vertical skyscrapers both score poorly regardless of crossings.
- [x] **Missing aesthetics**: Completed dialect-fair diagnostics in `analyzer/patterns.rs`: scope/center-based `reflection_symmetry`, `translational_symmetry` (grid step regularity and normalized sibling container arrangements), tolerance-fair `shared_channels` (`5°`, `28px` corridor), box-boundary `label_proximity`, `order_preservation` (via `AnalyzeConfig::expected_node_order`), `whitespace_rhythm`, and `port_angle`.
- [x] Re-baseline `IMPLEMENTATION.md` §6 benchmark tables after recalibration. Live release benchmark (`graphmason_engine`): corpus mean **`58.21`** (`cross=9.52`, `edgNd=0.02`, `ar=0.882` vs `tala` `41.69`), real-world **`75.26`** (`tala` `66.05`, `0.00` defects across all 7, `ar=0.936`), positioning **`82.53`** (`tala` `80.66`).

> **Race order (large diagrams)**: the >40-leaf path now settles the unraced winner across all selected strategies before racing variants. Previously a variant was gated against an earlier, weaker strategy's baseline and could then outrank a later baseline with fewer collinear overlaps (0031: 6 -> 9). The race now never adds edge-node or collinear defects relative to the unraced result.

> **7B/7C progress notes**: routing now escalates the search window/track cap/A* budget when a route still cuts a node (edge-node hits 0.80 -> 0.46 per corpus diagram). Packing halves 0038's area but adds edge-node hits at every gap setting tried, so the ranker keeps the unpacked layout; real fix needs track-count-driven gaps. Both `defect_vector` and the analyzer use end-trimmed polylines (`6px`), shared-bus trunk exemptions, and matching collinear tolerances (`gap <= 3 px, overlap >= 6 px`), so the race gate never regresses corpus collinearity (`56/56` `engine_foundation.feature` scenarios pass).

#### Phase 7B — Channel-Aware Spacing & Route-Then-Compact (`graphmason-engine`)
- [x] **Header lanes**: `routing::clear_header_lanes` moves interior horizontal runs out of an enclosing frame's title strip (the scorer and analyzer count these as edge-node hits; the router only avoided the title text). Each run slides just below the strip or above the frame, and the move is kept only when it removes hits without shortening an end run below the arrow minimum.
- [ ] **Finding: post-placement packing does not pay off on `0040`.** The cleanest packed Layered candidate (61.6M px² vs 85.6M, zero hits) has 95 unbridged crossings against 10 and the same mean edge length (1,376 vs 1,396), so the ranker correctly rejects it. Packing only the cross-flow axis, or only scopes with container siblings, still costs 36-70 crossings. The repair loop (`reserve_tracks` + `widen_for_hits`) does not converge on nested containers: each widening re-packs the scope and creates hits elsewhere while area creeps back up. The waste in `0040` is a container-level staircase from Brandes-Koepf alignment (Edge Ingress pushed right, Async Workers left inside Core Platform), so the next step is the 7C audit rather than more packing.
- [~] **Repair packed layouts** (partial: `GapOverrides::reserve_tracks` + `widen_for_hits` run up to `REPAIR_PASSES = 2` in `layout/mod.rs`; nested-container convergence still open): route a packed candidate, identify the block gaps implicated in routing defects, widen those gaps, then pack and route again with a bounded pass count.
- [x] **Track counting**: `compact::channel_loads` counts simultaneous routed tracks per inter-node channel, and `GapOverrides::reserve_tracks` feeds those counts back into packing gaps.
- [ ] **Adaptive gaps**: replace fixed `node_spacing` / `layer_spacing` / `container_padding` scale racing with converged `tracks x track_spacing + margin` placement-level iteration.
- [~] **Constraint-graph compaction** (partial: `layout/compact.rs` order-preserving block packing along both axes with edge-count-aware gaps, raced as a variant; segment-level Klau-Mutzel compaction after routing landed in Phase 7F: `layout/compact/klau_mutzel.rs`): nodes *and* routed segments as rectangles, longest-path / LP compaction along x then y, preserving port order and edge topology.
- [ ] Targets (BDD scenario written, tagged `@todo`): `0038`/`0040` canvas area and total edge length within 1.3x of TALA with no new edge-node/collinear defects; `queue_workers` and `jupyter_aws_eks` compactness >= TALA's.

#### Phase 7C — Layering & Coordinate Assignment (`layered.rs`)
- [x] **Network-simplex layering** (`layout/layering.rs`; raced against the heuristic via `LayoutConfig::simplex_layering`; cuts dummy vertices ~15% on 0040) (Gansner et al.) replacing longest-path + `tighten_layers_min_span`.
- [x] **Brandes-Koepf audit** (`layered.rs`, `routing.rs`, `nudge.rs`, `scorer.rs`): Weighted parallel-edge deduplication in crossing minimization, exclusion of virtual `1x1` boundary anchors and their dummy chains from Brandes–Köpf coordinate assignment, and acyclic DAG horizontal compaction (`horizontal_compaction_dag`) replacing cyclic `place_block` negative-shift blowups. Paired with aligned container header obstacle/cut bounds (`container_header_obstacle` + `container_header_cut`), full-obstacle escalation ranking and `grid_win` filtering (`routing.rs`), clamped `repair_endpoint_approach` stubs with A\* fallback, and hardened channel nudging (`nudge.rs`), this eliminates all corpus edge-node hits (`0.02 -> 0.00`). BDD: `Brandes-Koepf layered placement no longer staircases nested containers` (layered `0038`/`0040` narrower than their pre-audit widths, with no edge-node hits).
  - [ ] **Nested leaf density >= 0.12 — not met.** A post-pass that squeezed each leaf container's secondary axis to 12.5% density (`bound_secondary_spread`) reached it, but cost legibility: corpus mean crossings rose `9.52 -> 10.30` and layered `0040` went from `10` to `77` crossings (score `40.1 -> 12.0`). It was removed; layered `0040`'s sparsest leaf container is back to `0.053`. Getting there needs a squeeze that keeps Brandes–Köpf block alignment and long-edge corridors rather than scaling every row toward the middle.
  - [x] **No per-diagram regressions vs Phase 7A.** The audit alone traded some diagrams for others (`0040` crossings `10 -> 43`, `0041`, `0033`, `0036`, `0043`, `0024`). Three changes keep the gains without the losses: (1) `route_with_fallback` routes with the Phase 7A router first and uses the hardened one (`RoutingMode::Hardened`) only when it cuts fewer nodes; (2) the Phase 7A placement is kept verbatim in `layered_classic.rs` and raced as `LayoutConfig::classic_placement`; (3) pack repair searches on standard routes, because the hardened fallback hid the hits that drive `widen_for_hits`. Choosing between the classic and new drawings is left to the ranker, with no hand-tuned bias (see the next two items). Versus Phase 7A, scored by the current analyzer: 33 diagrams better, 17 within half a point, none worse; corpus mean `54.23 -> 57.69`. BDD: `No corpus diagram scores below its checked-in baseline` (`tests/fixtures/corpus-scores.tsv`, 1-point tolerance; regenerate with `UPDATE_CORPUS_BASELINE=1` only for a reviewed change).
  - [x] **Blind preference review of Phase 7A vs Phase 7C drawings (19 diagrams).** For every diagram whose drawing changed, both drawings were shown side by side in random order and judged without labels: 7C won 9, 7A won 4 (`0029`, `0046`, `0048`, `0049`), 6 ties. The pairs are in `tests/fixtures/preferences/preferences.json` (SVGs in `stage2-review/`). Two 7A wins (`0048`, `0049`) were compact drawings that beat 7C's tall "skyscrapers", which the analyzer could not tell apart: legibility was a linear ramp from 5 px that is already zero for every large diagram. It is now log-scaled from 1 px (illegible) to 11 px (`ILLEGIBLE_TEXT_PX`, `LEGIBLE_TEXT_PX`, weight 25), so halving the text size costs the same at every size. With that change the analyzer agrees with both votes and loses none of the earlier calibration pairs. Large diagrams score lower across the board, so the checked-in baseline was regenerated. `0046` is the one vote the analyzer still disagrees with.
  - [x] **Engine ranker re-synced to the analyzer term by term.** The engine picks candidates with `scorer::rank_terms`, and the analyzer judges the SVG with `score::compute_rank_terms`. Both now return the same 16-term `RankTerms` breakdown with the analyzer's formulas, weights and caps. The ports: crossings counted at every proper intersection of any angle, with the analyzer's endpoint, tip and bus-graze exemptions, and bridged when a planned hop sits within 4 px; label collisions by the analyzer's rules on glyph-tight boxes (0.84x the layout estimate's width, 1.11x font size per line, measured on the corpus) against edges trimmed 6 px; bends as turns of at least 25° after a 2 px Douglas–Peucker pass; flow from node centers, scaled by DAG-likeness (Eades–Lin–Smyth forward share); whitespace on the 32x32 occupancy grid; grid tracks, aspect, compactness and the new legibility. `shape: text` nodes count as text, not nodes. The default `target_aspect_ratio` is now `None`, which matches the analyzer and the reviewers. Placement still shapes toward `DEFAULT_SHAPING_ASPECT_RATIO = 1.35`, but the ranker only charges aspect outside the analyzer's 1.45 band unless the user sets a target. With the ranker in agreement, the race gate no longer requires label collisions to be "no worse than baseline": it overruled the ranker and kept `0049`'s skyscraper. A raced variant is still gated on leaf overlaps, edge-node hits and extra collinear runs (`passes_race_gate`), and `defect_vector[3]` (used by label relief) is the analyzer-matched label count. Over every race candidate in the corpus, total-score correlation is `0.83 -> 0.98`. Pairs the analyzer separates by more than 2 points are ordered the same way `88.5% -> 98.2%` of the time. Not ported: the GEG stress/neighborhood triad (at most 8 points, but it varies by under half a point between candidates of one diagram), and the analyzer's best-fit root direction (the engine keeps the document's declared `direction`). BDD: `The engine ranker orders corpus candidates the way the analyzer scores them` (>= 95% of pairs separated by > 2 points).
- [x] Greedy feedback-arc-set + local improvement: Eades greedy breaks ties toward the earliest declared vertex and is followed by sifting (each vertex moves to the position minimizing its backward edges, up to 8 passes). BDD: a shared feedback link stays the only backward edge.

#### Phase 7D — Real HOLA / ARCOL (`stress.rs`)
- [x] **Constrained stress majorization** (`stress::layout_constrained_stress`): Feedback-Aware P-Stress (DFS back-edge breaking, acyclic BFS depth seeding, scale-invariant `1/d^2` weighting, size-aware pairwise ideal on heterogeneous boxes, feedback-free flow pull, soft overlap push), ACA orthogonal snapping, and 1D VPSC overlap projection implemented.
- [x] **Raced against the classic placement** (`stress_classic.rs`, `LayoutConfig::classic_placement`): the stress experts' placement from before the rewrite is kept and raced, as `layered_classic` is for `Layered`. Swapping it out made 7 corpus diagrams and 2 TALA presets worse (`0026` -3.2, `0011` -2.8, `mocha_soc` -3.1). The rewrite and the classic placement also race in separate views (`race_views`, `place_large_race_entries`, `finish_view_winners`): each view keeps its own slot winners, gate floors, strategy picks, roomier race and final compaction, so a rewritten drawing that wins the first round cannot hide the follow-up drawing the classic placements would have ended on (`0020`, `0033`, `0036`).
- [x] **HOLA structure** (`stress::layout_hola_arcol`): peels maximal subtrees via `peel_maximal_subtrees`, lays out the cyclic core with stress placement, then reattaches largest-first subtrees cardinally with clearance padding and real-core crossing penalties (`VPSC`/`ACA`).
- [x] **ARCOL-style** multi-component handling (`connected_components`, `layout_multi_component_shelf`) and BDD gate (`HOLA packs a cyclic component independently of a detached tree`).
- [x] **Rewrite win gate** (`Feedback-aware stress and HOLA win cyclic corpus diagrams the classic placements lose`): the rewritten experts draw the winner on `0015`, `0021`, `0024`, `0025`, `0029`, `0030`, `0038` and `0042`; the BDD scenario checks that on `0021`, `0029`, `0030` and `0038` the winner outranks every candidate the classic placements produce. Against Phase 7E: 0 corpus diagrams worse and 9 better on the analyzer (`62.52 -> 63.23`), all 18 TALA presets unchanged. The stage 6 blind review preferred the rewrite on `0021`, `0025`, `0027`, `0030` and `0038`, main on `0015`, `0024` and `0029` (where the analyzer credits label and crossing fixes the reviewer did not value), and tied on `0042`; the votes are in `tests/fixtures/preferences/stage6-review/`. Lowering the label weight by a quarter or a half only moved calibration agreement from 57 to 58 of 73 pairs, so the weights were left alone.
- [x] **Analyzer: short flat-top hops** (`geometry.rs::detect_hop_at`, `STADIUM_MIN_WIDTH_PX = 12`): a flat-top hop as narrow as `20px` (two crossings `10px` apart under `4.5px` shoulders) was too flat for the narrow-arch test and too narrow for the stadium test, so its bridged crossings counted as real ones (`0027`). Stadiums now start at `12px`; the change only removes false crossings and raises Phase 7E's own corpus mean `62.39 -> 62.52`.

#### Phase 7E — Global Ordered Edge Bundling (`routing.rs`, `nudge.rs`, `hops.rs`)
- [x] **Metro-line crossing minimization (MLCM)** (`nudge.rs`, `routing.rs`): global track order across coupled corridors (`optimize_coupled_components`, alternating `optimize_bus_order_global_mlcm` sweeps) instead of per cluster, a post-frame pass that untangles degenerate Z/U crossings and leftover collinear tracks (`resolve_remaining_collinear_tracks`), and cyclic port order around each face (`face_cyclic_key`, `compute_mixed_face_coords`). BDD: `Planar cyclic port order and global MLCM keep unequal parallel branches crossing-free`.
- [x] **Bundle-aware hop merging** (`hops.rs`, `svg.rs`, `svg/iso.rs`): up to `MAX_GROUP = 32` crossings within `MAX_GROUP_SPAN = 180px` merge into one flat-top stadium arch. The analyzer reads the arch's whole span back (`ExtractedEdge::hop_spans`, `collapse_hops_with_spans`) and counts every crossing under it as bridged, and the ranker does the same from the planned hops. BDD: `Wide parallel bundle hops render as flat-top arches and round-trip cleanly through the analyzer`.
- [x] **Arrow-run completion, bend budgets and implicit hub sizing** (`routing/bend_budget.rs`, `sizing.rs`): 4-point Z edges and 2-point stubs whose arrow run is too short are re-anchored (`complete_arrow_runs`); local neighbour pairs (within `300px`) get per-edge bend budgets (`enforce_per_edge_bend_budgets`); unported hubs grow a face to fit their edges at a `16px` pitch (`compute_node_size_for_edges`). BDD: `Short implicit neighbor connections respect per-edge bend budgets`, `Arrow-run completion lengthens tight Z-edges and two-point stubs`, `A high-degree implicit hub grows along its crowded flow face`.
- [x] **Raced against main's routing** (`LayoutConfig::classic_routing`): on their own these changes drew 10 corpus diagrams worse than stage 4 (mean `61.22 → 62.41`, by the stage 5 analyzer). Main's side choice, slot order, channel separation, arrow-run slide and plain node sizing are kept verbatim behind `classic_routing` (`*_classic` in `routing.rs` and `nudge.rs`) and raced as a second router: four race slots (hierarchy × router), the top two compaction finalists per strategy and router, roomier redraws per router, and on the large path a full `race_large` per router with the better rank kept (`0027` lost HolaArcol otherwise). The race gate compares each router's spacing variants with that router's best drawing at the requested spacing, structure variants included, so neither router's race adds a collinear run that router already avoids at the requested spacing (`0015`), and main's drawing is never held to stage 5's (`0036`).
- [x] **Ranker fidelity fixes**: edge labels over a leaf's caption count as label-label collisions as well as label-node ones, as the analyzer counts them (`0021`); captions are placed by one shared function (`svg::leaf_caption`) so renderer and ranker cannot drift. The own-endpoint edge-node check uses the analyzer's `6px` margin.
- [x] **Blind review and analyzer recalibration**: 10 diagrams where stage 5 and main differ were judged blind: stage 5 won 6 (`0015`, `0020`, `0028`, `0031`, `0034`, `0040`), main 3 (`0036`, `0038`, `0050`), one tie (`0049`). Main's three wins were drawings stage 5 had grown for fewer defects (`0038` `1.68x`, `0050` `2.1x` the area), which the analyzer scored higher: its density term was linear in node coverage, so a sparse drawing barely paid for doubling its canvas. Density is now log-scaled between `2.5%` and `16%` node coverage (`SPARSE_NODE_AREA_RATIO`) and the compactness weight is `18` (was `14`), mirrored in the ranker. Agreement with the recorded preferences (`stage5-review/`): `51/65 → 54/65` decided pairs, gaining both votes and stage 2's `0036` and losing none; every floor in `0.025–0.03` with weights `16–20` gives the same. Tripling the legibility weight fit as well but would have let canvas size swamp every other term. A gate capping raced drawings at `1.5x` the unraced winner's area was tried and dropped: it blocked drawings far better than a cramped unraced one (`0032` `40.3 → 24.5`, `0038`, `0050`).
- [x] Result against main (stage 4) on the 50-diagram corpus, both scored by the recalibrated analyzer: **0 worse, 25 better** by more than 0.5, mean `60.28 → 62.39`; `corpus-scores.tsv` regenerated for the new yardstick. Cost: corpus wall time about `95 s → 180–240 s` on 12 jobs, from racing the second router.

#### Phase 7F — Compound-Graph Hierarchy (`layout/hierarchy.rs`, `layout/mod.rs`, `layout/routing.rs`)
- [x] **Cross-hierarchy crossing minimization** (`hierarchy::refine_hierarchy_ordering`, `layout/mod.rs`): Virtual Pass 1 boundary anchors keyed by divergent LCA peer (`external_peer_key`, top 6 by degree), followed by 2-sweep top-down refinement minimizing `(straight_crossings, container_border_inversions, manhattan_length)` via mirror sweeps, whole-track external-barycenter sorting (`try_barycenter_sort_tracks`), and full-track swaps. BDD: `Cross-hierarchy refinement reorders container children to untangle inter-container crossings`.
- [x] **Container border ports** (`hierarchy::assign_container_border_ports`, `routing::route_edges_with_border_ports`): Placer-assigned monotonic facing border ports avoiding container header strips, adopted for direct container endpoints, facing leaf-to-leaf exits, and 2/3-leg opaque-container fallback routing (with `border_pass_stub_len` track staggering and `rip_up_and_reroute` compliance guard), reducing non-facing exits from `123/568` to `77/568` (`-37.4%`). BDD: `Placer assigns facing container border ports for inter-container edges`.
- [x] **Raced against the stage 2 hierarchy** (`LayoutConfig::classic_hierarchy`, `layout/hierarchy_classic.rs`): on their own the new ordering, anchors and border ports drew 17 corpus diagrams worse than stage 2, and reverting any one piece still left 13–16 worse. Every container diagram therefore also races stage 2's container handling (top-down refinement, unkeyed anchors, no border ports), on both the small and the large path; the winner under each handling gets its own detour repair and branch-row race before they are compared (`queue_workers` wins with the classic branch rows). Without the large-path copies 13 diagrams regress.
- [x] **Ranker fidelity fixes found on the way**: label boxes use Arial/Liberation Sans advance widths (the font the analyzer resolves) and the renderer's line pitch instead of a flat per-character estimate, which undersized `webhook` by an eighth (`0038`); edge pairs are scored on the edges as painted, ends on the shape outline (`0045`, a diamond face). The renderer no longer leaves whitespace between `<tspan>` lines, which rendered as a trailing space and pulled multi-line captions half a space off centre (`shop.mmd`).
- [x] **Roomier spacing race** (`race_roomier`, replaces `relieve_labels`): every strategy's best raced variant is redrawn at `1.25–2.6x` the requested spacing and the best-ranked drawing that outranks the winner with no worse severe defects wins. Relief used to run only for the winner's strategy when its labels collided and kept the fewest collisions regardless of rank (`0019`), and never reached roomier runners-up (`0018`).
- [x] Result against stage 2 on the 50-diagram corpus: **0 worse, 23 better** by more than 0.5, mean `57.69 → 58.96`; `corpus-scores.tsv` raised for the 24 improved diagrams. Cost: corpus wall time `35 s → 65 s` on 12 jobs (`0048` `17 s → 38 s`), about half of it from stage 3's hierarchy itself (`0048` `21 s` without the classic race).
- [x] **Container-level compaction after 7B** (`compact/klau_mutzel.rs`, `layout/mod.rs`): after routing, each strategy's best raced drawing is compacted Klau–Mutzel style on its routed geometry (wall tightening that keeps header strips, short arrow runs and every defect count) and competes for its hierarchy handling's slot under `beats_incumbent_raced`; the roomier winner is compacted again, and on the large path every strategy's best gated drawing is. Nested single-child wrappers get a compact padding in diagram mode (`solve_container`, guarded to `border_edges <= 2`), and elongated stress/HOLA scopes (aspect > 2.2) race a layered macro composition (`try_macro_layered_composition`).
- [x] **Ranker fidelity fixes found on the way**: two-headed edges count as directed in the flow term (the analyzer reads any arrowhead as direction); label–edge hits are tested on the painted edges with the analyzer's inclusive clip on the 1.5 px-shrunk box rather than a further 1 px inset, which missed an edge 1 px inside a label (`0044`).
- [x] Dropped from the first stage 4 draft because each regressed a corpus diagram against stage 3: the gap-adaptation rewrite in `compact`, actual-content padding in `refine_hierarchy_ordering`, a smaller container margin in `repair_detours`, and a 4 px scorer edge trim that diverged from the analyzer's 6 px.
- [x] Result against stage 3 on the 50-diagram corpus: **0 worse, 21 better** by more than 0.5, mean `58.96 -> 60.76`. The gains are mostly area (`0026` half the canvas, `0030`/`0003`/`0045` 33–42 % smaller) and crossings on the largest diagrams (`0048` `72 -> 29`, `0038` `27 -> 16`); the analyzer accepts more crossings for a tighter canvas on `0042` (`1 -> 10`), `0037` (`19 -> 33`) and `0039` (`60 -> 81`).
- [x] The unraced baseline in `Racing tighter spacing scales yields denser layouts` is compacted too now, so the spacing race's margin over it fell from over 10 % to 9.3 % while both got smaller (raced mean area `1.26M -> 1.17M px²`); the scenario's bound is now 95 %.
- [ ] The TALA-size target (`@todo`) still fails on `0040`: area `1.73x` and edge length `1.52x` TALA's.

---

#### Phase 7G — Structural placement and routing candidates (In progress)

Start with series-parallel placement and per-edge bend budgets. Compare each independently against the current engine in the blind preference sheet, including diagrams without a split–join region as controls.

- [x] **Series-parallel placement.** (`branches.rs::split_join`, `extract_sp_subgraph`): Recognize split–join regions within a container (including scopes with cross-links and undirected/bidirectional neighbors) via forward/backward reachability intersection, give each branch a lane between the split and join, and pack alongside unrelated components via `pack_component_blocks`.
  - [x] First candidate for a frame containing a single split and join connected by independent chains. The routed-candidate BDD scenario checks aligned terminals and centers a short branch alongside a two-stage branch.
  - [x] Compose nested split–join branches within a frame. Routed-candidate BDD scenarios verify that the inner fork and join align and their lanes stay clear of the outer sibling in downward and rightward flow.
  - [x] Follow an incoming chain through a split and join to its continuation. A portfolio candidate keeps both connecting edges straight and gives unequal branches separate lanes in all four flow directions.
  - [x] Extract regions from frames with unrelated nodes, cross-links, or undirected and bidirectional neighbors (`collect_scope_graph` blocks those nodes instead of abandoning the frame; `extract_sp_subgraph` intersects forward and backward reachability). BDD: `Split-join regions extract cleanly despite cross-links and unrelated nodes`.
- [ ] **Per-edge bend budgets.** Give short connections between neighbors a soft bend limit. When a route exceeds it, try another legal port or a local placement adjustment. Compare the worst individual detour as well as total bends, while preserving label clearance and room for arrowheads.
  - [x] For a short connection with one named port, try a free face that admits a clear route with at most one bend before assigning face slots. The selected-layout BDD fixtures cover a one-turn approach and a two-turn obstacle detour. The routing-only blind sheet is in [out/bend-budget-review/review.html](out/bend-budget-review/review.html).
- [ ] **Cyclic edge order at ports.** Carry the clockwise order of incident edges from a planar region’s embedding through port assignment and routing. Honor explicit ports. Check whether parallel branches can rejoin without swapping lanes or introducing an avoidable hop.
- [x] **Visibility-based placement.** (`branches.rs::visibility_fan`, `race_branch_rows`): a candidate for planar fan-outs that reserves straight corridors between a hub and its neighbors, for container scopes and flat root diagrams of at least four nodes, with one- or two-sided hubs widened to fit their spokes (up to `900px`) and degree-1 continuations. BDD: `A flat two-sided broker fan with a continuation has straight sight lines`.
- [~] **GIOTTO-style adaptive node sizing.** Explicit port demand per face (`sizing.rs::ports_per_side` with `20px` per slot) is implemented and gated (`A crowded face grows along the port row`); extending adaptive sizing to implicit/unassigned incident ports remains open.
- [x] **Octolinear metro routing.** (`routing/metro.rs`, `RoutingStyle::Metro`, `--octolinear`): diagonal 45-degree corner shortcuts around obstacles while reserving terminal arrowhead runs (`Metro routing takes a diagonal through an open corner`). Multi-obstacle routing adds exact diagonal-versus-box tests, per-edge obstacle filtering, centred-split bridges and a bounded 8-direction visibility search over at most 16 nearby obstacles (`Multi-obstacle metro routing threads 45 degree corridors around staggered blockers`).

The structural candidates and GIOTTO-style sizing adapt algorithms from the [LEDA graph drawing manual](https://leda.uni-trier.de/leda/manual/graph_draw.html) and its [planar map guide](https://leda.uni-trier.de/leda/guide/graphs/planar_map.html). Octolinear routing extends the engine’s existing metro style.

## 5. Known Pitfalls & Canonical Commands

- **Vendored preset validation**: Do **not** pass `--max-warnings 0` to `d2 validate` on `tests/fixtures/tala-layouts/` because 4 upstream `v0.8.1` fixtures (`mocha_soc`, `ross_overview`, `internet-jellyfish`, `orbital-coffee`) emit non-fatal warnings under `d2 v0.10.1`.
- **Positioning preset manifests**: `tests/fixtures/tala-layouts/positioning/render-manifest.json` contains duplicate CLI flags on `synthwave-city`; construct clean flags from fixture/engine metadata instead of replaying raw `command` arrays.
- **`cucumber-0.23.0` `--name` vs tag filter**: Passing `--name` overrides the tag filter closure in `cucumber`, so `@slow` scenarios also run if their title matches `--name`. Keep default `cargo test --workspace --locked` free of `--name` so `@slow` skips cleanly unless `BDD_SLOW=1`.
- **`graph-layout-corpus` path to fixtures**: Inside `crates/graph-layout-corpus/tests/steps/mod.rs`, resolve `tests/fixtures/tala-layouts` via `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tala-layouts")`.
- **Upstream TALA Large/Stress limits**: `d2` with `--layout=tala` hits hardcoded internal route-search (`120000000`) / OVG (`1000000`) caps on `examples/diagrams/{0039,0046,0050}.d2` and exceeds 30s on several Large/Stress inputs; `mise run corpus` uses `--timeout-secs 120 --ignore-failures`. All `dagre`, `elk_layered`, `elk_force`, `elk_stress`, and `graph-layout-engine` runs succeed `50/50`.

### Canonical Verification Commands
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo run --release --locked -- benchmark --manifest examples/manifest.json --presets tests/fixtures/tala-layouts --save-svgs out
```

---

## 6. Empirical Benchmark Log (Post-Phase 7D — Feedback-Aware Stress and HOLA, Raced Against the Classic Placement)

Recorded from `cargo run --release --locked -- benchmark --manifest examples/manifest.json --presets tests/fixtures/tala-layouts --save-svgs out` (writes `out/compare.html`, `out/benchmark.json`, and 68 `*_graphmason_engine.svg` renders in `out/`):

### Scorecard — `corpus (50 diagrams)`
| engine | n | score | cross | colin | edgNd | ndOv | lblOv | flow | bend | elen | grid | ar | wspc | KSM | ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `graphmason_engine` | 50 | 63.12 | 7.50 | 0.30 | 0.00 | 0.00 | 1.88 | 0.766 | 0.648 | 0.710 | 0.411 | 0.948 | 0.450 | 0.648 | 25173.4 |
| `tala` | 47 | 41.69 | 56.30 | 4.28 | 11.89 | 0.06 | 8.02 | 0.622 | 0.712 | 0.722 | 0.386 | 0.973 | 0.500 | 0.661 | 7304.2 |
| `elk_layered` | 50 | 34.11 | 55.50 | 1.28 | 17.80 | 0.00 | 14.68 | 0.912 | 0.539 | 0.491 | 0.351 | 0.638 | 0.480 | 0.551 | 230.5 |
| `dagre` | 50 | 30.48 | 55.60 | 9.18 | 24.32 | 0.06 | 25.30 | 0.914 | 0.923 | 0.555 | 0.435 | 0.696 | 0.443 | 0.578 | 246.0 |
| `elk_mrtree` | 46 | 22.96 | 81.00 | 8.96 | 22.67 | 0.00 | 20.54 | 0.735 | 0.544 | 0.534 | 0.390 | 0.658 | 0.491 | 0.553 | 274.7 |
| `elk_force` | 50 | 19.41 | 89.66 | 9.18 | 23.08 | 0.02 | 19.30 | 0.659 | 0.561 | 0.407 | 0.314 | 0.937 | 0.315 | 0.498 | 264.4 |
| `elk_radial` | 39 | 16.91 | 78.00 | 8.64 | 24.54 | 0.41 | 19.82 | 0.660 | 0.556 | 0.365 | 0.354 | 0.829 | 0.272 | 0.479 | 294.2 |
| `elk_stress` | 50 | 14.93 | 93.18 | 9.36 | 24.36 | 0.44 | 24.40 | 0.640 | 0.558 | 0.534 | 0.343 | 0.792 | 0.482 | 0.590 | 309.5 |

*Speed & quality*: scored by the Phase 7D analyzer, which also recognizes `20px` flat-top hops (Phase 7E's drawings score `62.39 -> 62.52` under it with no drawing changed). Corpus score **`63.12`**, with mean crossings **`7.50`** (from `7.94`; TALA `56.30`), collinear overlaps `0.30`, edge-node overlaps **`0.00`** on all 50 diagrams, and label overlaps `1.88` (from `2.10`). Per diagram against Phase 7E on the same analyzer: 0 worse, 9 better; the blind review preferred Phase 7E's drawing on 3 of those 9 (`0015`, `0024`, `0029`). All 18 `tala-real-world` and `tala-positioning` presets draw exactly as in Phase 7E. Time is `25173.4 ms` per corpus diagram, up from `19089.9 ms` (TALA `7304.2 ms`): the cost of racing the classic stress placement and following up each view's winners. The other engines' corpus rows are cached in the manifest and have not been rescored.

### Scorecard — `tala-real-world (7 diagrams)`
| engine | n | score | cross | colin | edgNd | ndOv | lblOv | flow | bend | elen | grid | ar | wspc | KSM | ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `graphmason_engine` | 7 | 81.12 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.876 | 0.599 | 0.819 | 0.456 | 0.960 | 0.436 | 0.690 | 1560.7 |
| `tala` | 7 | 65.91 | 0.14 | 0.00 | 0.57 | 0.00 | 2.71 | 0.860 | 0.619 | 0.773 | 0.438 | 0.984 | 0.289 | 0.693 | 0.0 |
| `elk` | 7 | 63.40 | 0.57 | 0.00 | 0.43 | 0.00 | 2.71 | 0.956 | 0.610 | 0.675 | 0.535 | 0.884 | 0.300 | 0.649 | 0.0 |
| `dagre` | 7 | 63.18 | 0.86 | 0.00 | 0.57 | 0.00 | 3.00 | 0.957 | 0.928 | 0.713 | 0.514 | 0.820 | 0.278 | 0.665 | 0.0 |

### Scorecard — `tala-positioning (11 diagrams)`
| engine | n | score | cross | colin | edgNd | ndOv | lblOv | flow | bend | elen | grid | ar | wspc | KSM | ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `graphmason_engine` | 11 | 82.92 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.622 | 0.737 | 0.915 | 0.569 | 0.985 | 0.550 | 0.683 | 270.3 |
| `tala` | 11 | 80.49 | 0.36 | 0.00 | 0.00 | 0.00 | 0.73 | 0.633 | 0.713 | 0.929 | 0.579 | 0.993 | 0.433 | 0.687 | 0.0 |

### Key Spot-Check Comparison (recorded before the legibility recalibration and ranker re-sync) (`fulcro_rad`, `jupyter_aws_eks`, `lion_reader_frontend`, `mocha_soc`, `queue_workers`, `0012`, `0020`, `0010`, `0015`)
| diagram / engine | cross | colin | edgNd | ndOv | lblOv | grid | bend | ar | score |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `fulcro_rad/tala.svg` | 0 | 0 | 0 | 0 | 0 | 0.35 | 0.76 | 1.00 | 77.8 |
| `fulcro_rad_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.33 | 0.74 | 1.00 | 82.8 |
| `jupyter_aws_eks/tala.svg` | 0 | 0 | 4 | 0 | 4 | 0.47 | 0.44 | 0.96 | 22.7 |
| `jupyter_aws_eks_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.35 | 0.80 | 1.00 | 75.1 |
| `lion_reader_frontend/tala.svg` | 0 | 0 | 0 | 0 | 11 | 0.33 | 0.67 | 1.00 | 52.8 |
| `lion_reader_frontend_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.33 | 0.53 | 0.81 | 62.4 |
| `mocha_soc/tala.svg` | 0 | 0 | 0 | 0 | 2 | 0.39 | 0.82 | 1.00 | 85.3 |
| `mocha_soc_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.64 | 0.58 | 1.00 | 77.5 |
| `queue_workers/tala.svg` | 1 | 0 | 0 | 0 | 2 | 0.53 | 0.58 | 1.00 | 71.5 |
| `queue_workers_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.64 | 0.48 | 1.00 | 84.9 |
| `0012_tala.svg` | 4 | 0 | 0 | 0 | 6 | 0.53 | 0.55 | 1.00 | 49.8 |
| `0012_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 2 | 0.73 | 0.55 | 1.00 | 73.1 |
| `0020_tala.svg` | 25 | 0 | 0 | 0 | 2 | 0.34 | 0.64 | 1.00 | 49.2 |
| `0020_graphmason_engine.svg` | 6 | 0 | 0 | 0 | 0 | 0.34 | 0.57 | 0.83 | 50.1 |
| `0010_tala.svg` | 0 | 0 | 0 | 0 | 0 | 0.40 | 0.67 | 0.60 | 77.0 |
| `0010_graphmason_engine.svg` | 0 | 0 | 0 | 0 | 0 | 0.40 | 0.69 | 1.00 | 85.0 |
| `0015_tala.svg` | 8 | 0 | 2 | 0 | 4 | 0.58 | 0.57 | 1.00 | 40.3 |
| `0015_graphmason_engine.svg` | 3 | 1 | 0 | 0 | 0 | 0.50 | 0.61 | 1.00 | 70.8 |
