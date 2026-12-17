# graphfu Workspace — Implementation & Handoff Tracker

> **Living Handoff Document**: Keep this file up to date after every completed step or milestone so any session can resume cleanly without losing design context, metric definitions, or progress.

---

## 1. Project Goals & Non-Negotiable Constraints

1. **Multi-crate pure-Rust Cargo workspace** (`edition = "2024"`, `rust-version = "1.100"`, `resolver = "3"`):
   - `crates/graphfu-engine` — **100% pure Rust** diagram parser, compound graph IR, multi-strategy portfolio layout engine, orthogonal edge router, and SVG renderer.
   - `crates/graphfu-iso` — Isometric icon generator (`icon` module, with embedded AWS/CNCF artwork) and semantic isometric scenes (kinds, registry, composition).
   - `crates/graphfu-eval` — Evaluation tooling: universal SVG layout quality analyzer (`analyzer`: GEG + defect penalties + diagram aesthetic metrics) and deterministic D2 corpus generator, manifest manager, and multi-engine `d2` runner (`corpus`).
   - `crates/graphfu` — Public library (`layout_svg`, `layout_scene`, …), readers for the non-D2 inputs (`input::{k8s,cfn,mermaid}`), WebAssembly module, and the single `graphfu` binary (`layout`, `icon`, `corpus`, `generate`, `render`, `analyze`, `benchmark`, `calibrate`).
2. **Pure-Rust Engine Guarantee**: `crates/graphfu-engine` must depend **only** on pure-Rust runtime dependencies (`serde`, `thiserror`, `kurbo` — **zero** C/FFI bindings, **zero** `usvg`/`roxmltree`/`clap`). `graphfu-eval` may only appear under `[dev-dependencies]` of `graphfu-engine`.
3. **Input Formats Are Modules, Not Crates**: readers for inputs other than D2 (Kubernetes/Helm, CloudFormation/CDK, Mermaid, and any new ones) live under `crates/graphfu/src/input/`, with their BDD suites as `crates/graphfu/tests/<format>.rs` + `tests/<format>/`. Do not add a crate per format.
4. **No `clap` in Library Crates**: `graphfu-engine`, `graphfu-iso` and `graphfu-eval` have zero `clap` dependency; CLI argument wrappers live exclusively in the `graphfu` binary (`crates/graphfu/src/cli/`).
5. **Core Engine Capabilities**:
   - Format-agnostic compound graph IR (`GraphDocument`) supporting **nested containers** (recursive per-container direction, explicit `GridSpec`), **orthogonal edges**, **ports** (including `sql-table` columns and explicit perimeter sides/orders), and **pinned coordinates** (`top`/`left`).
   - Pluggable source-format frontends starting with a 100% pure-Rust **D2 parser** (`D2Parser`).
   - **Mixture-of-Experts / Portfolio Engine** (`PortfolioEngine`): runs 5 distinct placement strategies (`Layered`, `OrthoTree`, `GridPack`, `ConstrainedStress`, `HolaArcol`), routes orthogonally with port assignment + corridor obstacle avoidance + nudging, ranks candidates deterministically, and picks the best layout.
6. **Engineering Discipline**:
   - **Red -> Green -> Refactor** Cucumber BDD tests (`.fail_on_skipped()` enabled) + focused `#[cfg(test)]` unit tests + executable doc tests.
   - Keep doc comments and their code examples; other comments are one line at most, and only when they link an external issue.
   - Workspace-wide Clippy `pedantic` (denied) + panic-free lints (`unwrap_used`, `expect_used`, `panic`, `indexing_slicing` denied outside tests via `clippy.toml`; `missing_docs` and `unsafe_code` denied; exceptions only as `#[expect(..., reason = "...")]`; `RUSTDOCFLAGS="-D warnings"`).
   - Data-driven benchmarking against D2 (`dagre`, `elk_layered`, `elk_force`, `elk_stress`, `tala`) across 50 synthetic diagrams in `examples/` and 18 vendored upstream presets in `tests/fixtures/tala-layouts/`.

---

## 2. Workspace Architecture & Dependency DAG

```text
graphfu/ (virtual Cargo workspace)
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
    ├── graphfu-engine/           # deps: kurbo, serde, thiserror  (eval in dev-deps only)
    ├── graphfu-iso/              # deps: engine, base64, roxmltree, serde, thiserror, usvg
    ├── graphfu-eval/             # deps: base64, rand, rand_chacha, roxmltree, serde, serde_json, thiserror, usvg
    └── graphfu/                  # lib + cdylib (wasm) + bin `graphfu`, `src/input/{k8s,cfn,mermaid}`; deps: engine, iso, eval (native only), serde_norway, clap, resvg, …
```

Dependency arrows:
- `graphfu` -> `graphfu-engine`, `graphfu-iso`, `graphfu-eval` (native only)
- `graphfu-iso` -> `graphfu-engine`
- `graphfu-engine` -> *(no internal workspace runtime deps; `graphfu-eval` in `[dev-dependencies]` only)*
- `graphfu-eval` -> *(leaf library crate)*

---

## 3. Exact Metric Specifications (`graphfu-eval`, `analyzer`)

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

## 4. Open Work

No change may lower any corpus diagram's score (`tests/fixtures/corpus-scores.tsv`), and no diagram gets a hand-tuned bias. A change that helps some drawings and hurts others is raced against the current behavior and the ranker picks.

### 4.1 Compactness of large nested diagrams

- [ ] **TALA-size target** (`@todo` scenario in `engine_foundation.feature`): `0038`/`0040` canvas area and edge length ratio within `1.3x` of TALA's with no new edge-node or collinear defects. Last measured on `0040`: area `1.73x`, edge length `1.52x`.
- [ ] **Nested leaf density >= 0.12.** The sparsest leaf container in layered `0040` is at `0.053`. A squeeze has to keep Brandes–Köpf block alignment and long-edge corridors.
- [ ] **Adaptive gaps**: replace the fixed `node_spacing` / `layer_spacing` / `container_padding` scale racing with placement-level iteration that converges on `tracks x track_spacing + margin`.
- [ ] **Repair packed layouts**: `GapOverrides::reserve_tracks` + `widen_for_hits` run up to `REPAIR_PASSES = 2`, but do not converge on nested containers.
- [ ] **Constraint-graph compaction**: compact nodes *and* routed segments together (longest-path or LP, x then y), preserving port order and edge topology. `layout/compact.rs` packs blocks and `compact/klau_mutzel.rs` compacts after routing.

The waste in `0040` is a container-level staircase from Brandes–Köpf alignment (Edge Ingress pushed right, Async Workers left inside Core Platform).

Already tried and rejected:
- Per-item order-preserving compaction: area `3-4x` smaller on `0038`/`0040`, but edge-node hits `3 -> ~100`.
- Alignment-preserving slab compaction: no empty slabs, area unchanged.
- Lowering the router `CROSSING_PENALTY` (`360 -> 90`): edges no shorter, `0036` regressed.
- Packing the cleanest Layered candidate of `0040`: 95 unbridged crossings against 10.
- Squeezing each leaf container's secondary axis to 12.5% density: corpus mean crossings `9.52 -> 10.30`, layered `0040` crossings `10 -> 77`.

### 4.2 Routing

- [ ] **Bend budgets, remainder** (`routing/bend_budget.rs` reroutes short neighbor edges onto another legal port): try a local placement adjustment when rerouting is not enough, and compare the worst individual detour as well as total bends.
- [ ] **Cyclic edge order at ports**: carry the clockwise order of incident edges from a planar region's embedding through port assignment and routing. Honor explicit ports. Check that parallel branches can rejoin without swapping lanes or adding an avoidable hop.

### 4.3 Choosing by human judgment

- [ ] **Use blind reviews to choose the next optimization.** The first review favored improving candidate selection: on five of six development diagrams a rejected engine drawing was ranked above the selected one. If readers like an arrangement but lose individual connections, try bounded local moves (reassign a port, swap adjacent tracks, reroute a few edges). If all candidates share the same awkward arrangement, try a structurally different placement. The review sheet and its generator were removed in the December 2026 cleanup; `graphfu layout --candidates DIR` still captures the candidates.

---

## 5. Known Pitfalls & Canonical Commands

- **Vendored preset validation**: Do **not** pass `--max-warnings 0` to `d2 validate` on `tests/fixtures/tala-layouts/` because 4 upstream `v0.8.1` fixtures (`mocha_soc`, `ross_overview`, `internet-jellyfish`, `orbital-coffee`) emit non-fatal warnings under `d2 v0.10.1`.
- **Positioning preset manifests**: `tests/fixtures/tala-layouts/positioning/render-manifest.json` contains duplicate CLI flags on `synthwave-city`; construct clean flags from fixture/engine metadata instead of replaying raw `command` arrays.
- **`cucumber-0.23.0` `--name` vs tag filter**: Passing `--name` overrides the tag filter closure in `cucumber`, so `@slow` scenarios also run if their title matches `--name`. Keep default `cargo test --workspace --locked` free of `--name` so `@slow` skips cleanly unless `BDD_SLOW=1`.
- **`corpus` path to fixtures**: Inside `crates/graphfu-eval/tests/corpus/steps.rs`, resolve `tests/fixtures/tala-layouts` via `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tala-layouts")`.
- **Upstream TALA Large/Stress limits**: `d2` with `--layout=tala` hits hardcoded internal route-search (`120000000`) / OVG (`1000000`) caps on `examples/diagrams/{0039,0046,0050}.d2` and exceeds 30s on several Large/Stress inputs; `mise run corpus` uses `--timeout-secs 120 --ignore-failures`. All `dagre`, `elk_layered`, `elk_force`, `elk_stress`, and `graphfu-engine` runs succeed `50/50`.

### Canonical Verification Commands
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo run --release --locked -- benchmark --manifest examples/manifest.json --presets tests/fixtures/tala-layouts --save-svgs out
```
