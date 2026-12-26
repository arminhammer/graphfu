# graphfu Workspace — Open Work

> **Living Handoff Document**: Keep this file up to date after every completed step or milestone so any session can resume cleanly. Remove an item once it is implemented.

---

## 1. Non-Negotiable Constraints

1. **Pure-Rust engine**: `crates/graphfu-engine` depends only on pure-Rust runtime dependencies (zero C/FFI bindings, no `usvg`/`roxmltree`/`clap`). `graphfu-eval` may only appear under its `[dev-dependencies]`.
2. **Input formats are modules, not crates**: readers for inputs other than D2 live under `crates/graphfu/src/input/`, with their BDD suites as `crates/graphfu/tests/<format>.rs` + `tests/<format>/`.
3. **No `clap` in library crates**: CLI argument wrappers live only in the `graphfu` binary (`crates/graphfu/src/cli/`).
4. **Engineering discipline**:
   - Red -> Green -> Refactor Cucumber BDD tests (`.fail_on_skipped()` enabled) + focused unit tests + executable doc tests.
   - Keep doc comments and their code examples; other comments are two lines at most.
   - Workspace Clippy `pedantic` and panic-free lints are denied; exceptions only as `#[expect(..., reason = "...")]`; `RUSTDOCFLAGS="-D warnings"`.

---

## 2. Open Work

No change may lower any corpus diagram's score (`tests/fixtures/corpus-scores.tsv`), and no diagram gets a hand-tuned bias. A change that helps some drawings and hurts others is raced against the current behavior and the ranker picks.

### 2.1 Compactness of large nested diagrams

- [ ] **TALA-size target** (`@todo` scenario in `engine_foundation.feature`): `0038`/`0040` canvas area and edge length ratio within `1.3x` of TALA's with no new edge-node or collinear defects. `0038` passes; `0040` fails with area `1.50x` and edge length `1.68x` (measured 2026-12-25).
- [ ] **Nested leaf density >= 0.12.** The sparsest leaf container in layered `0040` is at `0.053`. A squeeze has to keep Brandes–Köpf block alignment and long-edge corridors.
- [ ] **Adaptive gaps**: replace the fixed `node_spacing` / `layer_spacing` / `container_padding` scale racing with placement-level iteration that converges on `tracks x track_spacing + margin`.
- [ ] **Repair packed layouts**: `GapOverrides::reserve_tracks` + `widen_for_hits` run up to `REPAIR_PASSES = 2`, but do not converge on nested containers.

The waste in `0040` is a container-level staircase from Brandes–Köpf alignment (Edge Ingress pushed right, Async Workers left inside Core Platform).

Already tried and rejected:
- Per-item order-preserving compaction: area `3-4x` smaller on `0038`/`0040`, but edge-node hits `3 -> ~100`.
- Alignment-preserving slab compaction: no empty slabs, area unchanged.
- Lowering the router `CROSSING_PENALTY` (`360 -> 90`): edges no shorter, `0036` regressed.
- Packing the cleanest Layered candidate of `0040`: 95 unbridged crossings against 10.
- Squeezing each leaf container's secondary axis to 12.5% density: corpus mean crossings `9.52 -> 10.30`, layered `0040` crossings `10 -> 77`.

### 2.2 Routing

- [ ] **Bend budgets, remainder**: `repair_detours` already moves unconstrained leaves to shorten total length and detour. Still open: try a placement move when an edge stays over its bend budget after rerouting (`routing/bend_budget.rs`), and compare the worst individual detour as well as the totals.
- [ ] **Cyclic edge order at ports**: carry the clockwise order of incident edges from a planar region's embedding through port assignment and routing. Honor explicit ports. Check that parallel branches can rejoin without swapping lanes or adding an avoidable hop.

### 2.3 Choosing by human judgment

- [ ] **Use blind reviews to choose the next optimization.** The first review favored improving candidate selection: on five of six development diagrams a rejected engine drawing was ranked above the selected one. If readers like an arrangement but lose individual connections, try bounded local moves (reassign a port, swap adjacent tracks, reroute a few edges). If all candidates share the same awkward arrangement, try a structurally different placement. The review sheet and its generator were removed in the December 2026 cleanup; `graphfu layout --candidates DIR` still captures the candidates.

---

## 3. Known Pitfalls & Canonical Commands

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
