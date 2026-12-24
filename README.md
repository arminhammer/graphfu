# graphfu

A pure-Rust compound graph layout engine with flat, isometric, and plan views — usable as a Rust
library, a WebAssembly module, or the `graphfu` command-line tool. It lays out graphs built
directly in Rust or read from [D2](https://d2lang.com), [Mermaid](https://mermaid.js.org),
Kubernetes manifests, Helm charts, CloudFormation templates, and CDK stacks.

![A delivery pipeline diagram](docs/gallery/pipeline.svg)

## Install

The command-line tool, from a clone of this repository (Rust 1.100 or newer):

```sh
cargo install --path crates/graphfu --locked
```

The library:

```sh
cargo add graphfu-engine
```

## Quick start

```sh
graphfu layout pipeline.d2 -o pipeline.svg
graphfu layout order.mmd -o mermaid.svg
graphfu layout app.yaml -o kubernetes.svg
graphfu layout template.json -o stack.svg
```

From Rust (using [`graphfu-engine`](crates/graphfu-engine)):

```rust
use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions, parse_graph,
    render_svg,
};

let doc = parse_graph(SourceFormat::D2, "a -> b -> c\n")?;
let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
let svg = render_svg(&layout, &SvgRenderOptions::default());
```

More in [`crates/graphfu-engine/examples`](crates/graphfu-engine/examples): building a graph in
code, inspecting geometry without SVG, and rendering isometric and plan views.

## Examples

Every source is in [`docs/gallery`](docs/gallery).

### Containers and shapes

The drawing at the top, from [pipeline.d2](docs/gallery/pipeline.d2):

```sh
graphfu layout pipeline.d2 -o pipeline.svg
```

### Tables

[schema.d2](docs/gallery/schema.d2) uses `shape: sql_table`; edges attach to columns.

![Three database tables joined on their keys](docs/gallery/schema.svg)

### Isometric and plan views

[aws.d2](docs/gallery/aws.d2) names AWS services with `icon: aws/lambda` and the like. One layout
draws both views, so they agree.

```sh
graphfu layout aws.d2 --projection isometric -o aws-isometric.svg
graphfu layout aws.d2 --projection plan -o aws-plan.svg
```

![An order service in isometric view](docs/gallery/aws-isometric.svg)

![The same layout seen from above](docs/gallery/aws-plan.svg)

### Animation and status lights

[live.d2](docs/gallery/live.d2) sets `style.animated` and `style.led`. The animation is CSS inside
the SVG, so it plays without scripts.

![An animated job queue](docs/gallery/live.svg)

### Kubernetes and Helm

```sh
graphfu layout app.yaml -o kubernetes.svg                                   # flat 2D
graphfu layout app.yaml --projection isometric -o kubernetes-isometric.svg  # isometric 3D
graphfu layout path/to/chart -f values.yaml -o chart.svg                    # Helm chart (needs `helm`)
```

![A deployment with its service, ingress, config map and secret](docs/gallery/kubernetes.svg)

The same manifest projected into 3D isometric view:

![The same Kubernetes manifest in isometric view](docs/gallery/kubernetes-isometric.svg)

A multi-node Kubernetes cluster with deployments, a `DaemonSet`, `CronJob`, `Ingress`, `Service`,
`ConfigMap`, and persistent volume ([k8s-cluster.d2](docs/gallery/k8s-cluster.d2)):

```sh
graphfu layout k8s-cluster.d2 --projection isometric -o k8s-cluster-isometric.svg
```

![A multi-node Kubernetes cluster in isometric view](docs/gallery/k8s-cluster-isometric.svg)

### Mermaid

```sh
graphfu layout order.mmd -o mermaid.svg
```

![An order state diagram](docs/gallery/mermaid.svg)

### CloudFormation, CDK and diffs

[cloudformation.json](docs/gallery/cloudformation.json) is a synthesized CDK / CloudFormation
stack (S3 bucket notifications through SNS and SQS into Lambda, with a dead-letter queue and IAM
roles):

```sh
graphfu layout cloudformation.json -o cloudformation.svg
graphfu layout cloudformation.json --projection isometric -o cloudformation-isometric.svg
graphfu layout cdk.out --projection isometric -o stacks.svg
graphfu diff old-chart new-chart -o diff.svg   # what a change adds, removes and alters
graphfu --help                                 # every command
```

![A CloudFormation S3-SNS-SQS-Lambda stack](docs/gallery/cloudformation.svg)

![The same CloudFormation stack in isometric view](docs/gallery/cloudformation-isometric.svg)

See [crates/graphfu/README.md](crates/graphfu/README.md) for the layout options, isometric views,
icon packs and the WebAssembly API.

## Using `graphfu` as a Rust library

Add [`graphfu-engine`](crates/graphfu-engine) to your crate (pure Rust, format-agnostic compound
graph IR, no third-party artwork or external binaries):

```sh
cargo add graphfu-engine
```

### Building a graph directly in Rust

Construct a `GraphDocument` directly from your own domain model, lay it out with
`PortfolioEngine`, and either inspect the resulting coordinates or render SVG:

```rust
use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection, GraphDocument,
    LayoutConfig, LayoutEngine, NodeShape, NodeSpec, PortfolioEngine, RoutingStyle, StrategyKind,
    SvgRenderOptions, VisualStyle, render_svg,
};

fn node(id: &str, label: &str) -> NodeSpec {
    NodeSpec {
        id: id.to_owned(),
        label: label.to_owned(),
        shape: NodeShape::Rectangle,
        width: None,
        height: None,
        near: None,
        pinned: None,
        ports: Vec::new(),
        detail_lines: Vec::new(),
        style: VisualStyle::default(),
    }
}

fn edge(src: &str, dst: &str) -> EdgeSpec {
    EdgeSpec {
        id: format!("{src}->{dst}"),
        source: EndpointRef::node(src),
        target: EndpointRef::node(dst),
        label: None,
        directed: true,
        bidirectional: false,
        style: EdgeVisualStyle::default(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = GraphDocument {
        direction: FlowDirection::Right,
        root_nodes: vec![node("client", "Client")],
        containers: vec![ContainerSpec {
            id: "backend".to_owned(),
            label: "Backend".to_owned(),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: vec![node("backend.api", "API"), node("backend.db", "Postgres")],
            containers: Vec::new(),
        }],
        edges: vec![edge("client", "backend.api"), edge("backend.api", "backend.db")],
        ..GraphDocument::default()
    };

    let config = LayoutConfig {
        strategy: StrategyKind::Auto, // race all 5 experts
        routing_style: RoutingStyle::Orthogonal,
        target_aspect_ratio: Some(16.0 / 9.0),
        ..LayoutConfig::default()
    };

    let layout = PortfolioEngine.layout(&doc, &config)?;

    // Inspect laid-out geometry directly if you are rendering to Canvas, egui, PDF, etc.
    for node in &layout.nodes {
        println!("{}: {:?} ({})", node.id, node.bbox, node.label);
    }
    for edge in &layout.edges {
        println!("{}: {} points", edge.id, edge.polyline.len());
    }

    // Or emit standalone SVG:
    let svg = render_svg(&layout, &SvgRenderOptions::default());
    std::fs::write("diagram.svg", svg)?;
    Ok(())
}
```

### Parsing text formats

Every input format lowers into the same `GraphDocument`. For example, `graphfu-engine` includes
the D2 parser (`parse_graph(SourceFormat::D2, source)`), while `graphfu::input` provides readers
for Mermaid, Kubernetes/Helm, and CloudFormation/CDK:

```rust
use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions, parse_graph,
    render_svg,
};

let doc = parse_graph(SourceFormat::D2, "direction: right\napi -> worker -> db\n")?;
let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
let svg = render_svg(&layout, &SvgRenderOptions::default());
```

See [`crates/graphfu-engine/examples`](crates/graphfu-engine/examples) for runnable examples
(`build_graph`, `geometry`, `views`, and `quickstart`).

## Rendering pipeline

![graphfu rendering pipeline](docs/gallery/architecture.svg)

Every layout is deterministic across platforms and targets (including `wasm32-unknown-unknown`):
all layout-affecting transcendental math goes through [`num::Portable`](crates/graphfu-engine/src/num.rs)
rather than platform `libm`, and collections use ordered `BTreeMap`/`BTreeSet` iteration.

### 1. Parse and normalize

Input sources — D2 ([`format/d2`](crates/graphfu-engine/src/format/d2)), Mermaid, Kubernetes/Helm,
or CloudFormation/CDK ([`graphfu::input`](crates/graphfu/src/input)) — are lowered into a single
compound [`GraphDocument`](crates/graphfu-engine/src/ir.rs) IR containing recursive containers,
leaf nodes, explicit ports (such as SQL table columns), edges, grid directives, and flow
direction. Node text is measured deterministically from embedded font metrics
([`sizing.rs`](crates/graphfu-engine/src/layout/sizing.rs)).

### 2. Five placement experts & compound hierarchy

In `StrategyKind::Auto`, `PortfolioEngine` races five distinct placement experts:

- **`Layered`** ([`layered.rs`](crates/graphfu-engine/src/layout/layered.rs), [`layering.rs`](crates/graphfu-engine/src/layout/layering.rs)):
  Compound Sugiyama layout — weakly connected component partitioning, Eades–Lin–Smyth greedy
  feedback-arc cycle breaking with sifting, longest-path plus Network Simplex minimum-span layer
  assignment, virtual dummy chains with dual-seed barycenter / adjacent-swap / 2-opt crossing
  minimization, and 4-bias Brandes–Köpf coordinate assignment with Type-1 conflict awareness.
- **`OrthoTree`** ([`tree.rs`](crates/graphfu-engine/src/layout/tree.rs)):
  Symmetric orthogonal tree layout using Reingold–Tilford contour packing and balanced hub-star
  wrapping.
- **`GridPack`** ([`grid.rs`](crates/graphfu-engine/src/layout/grid.rs)):
  Aspect-ratio-aware grid packing with directional seeding and crossing optimization; also honors
  explicit `grid-rows` / `grid-columns` directives.
- **`ConstrainedStress`** ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)):
  Stress majorization with a directional flow backbone, Adaptive Constrained Alignment (ACA)
  orthogonal snapping, and 1D Variable Placement with Separation Constraints (VPSC) overlap
  removal.
- **`HolaArcol`** ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)):
  HOLA / ARCOL — peels tree subtrees, lays out the remaining cyclic core with
  aspect-ratio-constrained stress majorization, and reattaches peeled subtrees along cardinal
  directions.

Compound containers are laid out bottom-up with cross-hierarchy ordering and placer-assigned
container border ports ([`hierarchy.rs`](crates/graphfu-engine/src/layout/hierarchy.rs)). For
graphs with repeated fans, planar visibility hubs, or split–join regions,
[`branches.rs`](crates/graphfu-engine/src/layout/branches.rs) synthesizes structural trial
documents that compete in the same race, and [`compact::pack_blocks`](crates/graphfu-engine/src/layout/compact/mod.rs)
slides sibling blocks together while preserving order and channel capacity.

### 3. Multithreading with `rayon`, variant racing & route caching

Candidate evaluation is parallelized across CPU cores with `rayon`
([`layout/mod.rs`](crates/graphfu-engine/src/layout/mod.rs)):

- **Small diagrams ($\le 40$ leaves, `race_small`):** Expands the full variant matrix across all 5
  strategies — spacing scales (`[1.0, 0.8, 0.64]`), classic vs. audited placement/hierarchy/routing,
  Network Simplex layering, and block packing — and executes every `(strategy, variant)` job in
  parallel via `jobs.par_iter()`.
- **Large diagrams ($> 40$ leaves, `race_large`):** First runs placement-only across all 5
  strategies in parallel, ranks placements cheaply with `scorer::score_placement_only` (leaf
  overlaps, straight-line crossings, flow consistency, aspect ratio, grid tracks), and prunes to
  the top strategies (always retaining a `Layered` candidate) before routing their variants in
  parallel via `par_iter()`.
- **Deduplicated routing cache ([`route_cache.rs`](crates/graphfu-engine/src/layout/route_cache.rs)):**
  Many race variants differ in flags that leave a strategy's placement unchanged. All `rayon`
  workers share a thread-safe `Routing` cache (`Mutex<HashMap<String, Arc<OnceLock<Routed>>>>`)
  keyed by exact placement geometry and routing configuration. If two threads request the same
  placement concurrently, `OnceLock::get_or_init` routes it once and shares the result.

### 4. Orthogonal routing, channel nudging & metro-line bundling

For each distinct placement ([`routing.rs`](crates/graphfu-engine/src/layout/routing.rs),
[`nudge.rs`](crates/graphfu-engine/src/layout/nudge.rs)):

1. **Port placement & cyclic face slots:** Explicit ports are placed on node perimeters; unported
   endpoints are grouped by `(node, side)` and sorted angularly/cyclically so fans do not twist.
2. **Obstacle-avoiding A\* visibility grid:** Routes each edge orthogonally around leaf boxes,
   unrelated containers, and container header strips, with cross-frame trunk routing
   ([`routing/channel.rs`](crates/graphfu-engine/src/layout/routing/channel.rs)) and per-edge local
   bend budgets + terminal arrow-run completion
   ([`routing/bend_budget.rs`](crates/graphfu-engine/src/layout/routing/bend_budget.rs)).
3. **WueOrtho-inspired nudging & metro-line crossing minimization:** Separates overlapping parallel
   channels, collapses jogs, runs rip-up-and-reroute on residual hits, and applies local and global
   metro-line ordering over parallel bus bundles so shared corridors untangle before labels are
   placed.

### 5. Multi-objective scoring & defect-gated selection

Every routed candidate is scored on a `0..=100` scale (`100 - sum(RankTerms)`) in
[`scorer.rs`](crates/graphfu-engine/src/layout/scorer.rs) across 16 criteria aligned with
`graphfu-eval`:

- **Hard defects:** leaf node overlaps, edge-node hits, collinear edge overlaps, label collisions.
- **Topology & legibility:** edge crossings (hop-bridged crossings discounted), crossing angles,
  near-parallel crowding, text legibility.
- **Aesthetics & geometry:** flow consistency, bends per edge, edge length/detour, grid track
  alignment, aspect ratio, whitespace, log-density compactness, and GEG stress / neighborhood
  preservation.

Every non-baseline variant must pass a strict **defect gate** (`passes_race_gate`) against the
unscaled baseline's 4-element defect vector `[overlaps, edge_node, collinear, labels]` — a tighter
or higher-scoring variant can never win by introducing a new defect.

### 6. Compaction & final polish

- **Klau–Mutzel orthogonal compaction ([`compact/klau_mutzel.rs`](crates/graphfu-engine/src/layout/compact/klau_mutzel.rs)):**
  The top gated finalists from each strategy are compacted in parallel via `finalists.par_iter()`.
  Along X and Y independently, nodes, container walls, headers, and routed edge segments are
  assembled into an acyclic visibility + containment + segment-length constraint DAG. Longest-path
  bounds minimize total span, followed by alternating Gauss–Seidel L1-median wire-shortening
  sweeps. A compacted drawing is kept only if its score strictly improves without worsening defects.
- **End centering & pendant leaves ([`centre.rs`](crates/graphfu-engine/src/layout/centre.rs)):**
  In diagram mode, re-centers lone edge ends on their faces after compaction, upgrades
  corner-squeezed straight edges to clean center-to-center L-bends, collapses sub-spacing jogs, and
  aligns degree-1 pendant leaves (such as state-diagram start/end dots) with their neighbor's
  center — gated on zero added defects or unhopped crossings.
- **Optional octolinear metro routing ([`routing/metro.rs`](crates/graphfu-engine/src/layout/routing/metro.rs)):**
  When `--octolinear` is enabled, replaces unobstructed detours with obstacle-aware 8-direction
  visibility Dijkstra shortcuts and 45° corner chamfers while keeping orthogonal terminal arrow
  runs.

### 7. Rendering & export formats

- **Line hops ([`hops.rs`](crates/graphfu-engine/src/hops.rs)):** Clean perpendicular crossings are
  bridged by semicircular arcs (or merged flat-top stadium decks across parallel bundles) without
  altering the underlying polyline geometry.
- **Outline fitting ([`svg/attachments.rs`](crates/graphfu-engine/src/svg/attachments.rs)):** Trims
  edge endpoints to non-rectangular silhouettes (cylinders, hexagons, diamonds, people, clouds).
- **Outputs:**
  - **Flat SVG** ([`svg.rs`](crates/graphfu-engine/src/svg.rs), [`svg/motion.rs`](crates/graphfu-engine/src/svg/motion.rs)): standalone vector output with CSS-only animations and diff highlighting.
  - **Isometric, Plan & View Switch** ([`svg/iso.rs`](crates/graphfu-engine/src/svg/iso.rs)): projects a single spatial floor plan into 30° isometric 3D, top-down plan, or an animated dual-view switch.
  - **PNG & APNG** (`--format png` / `--format apng`): rasterized still and animated PNGs via `resvg`.
  - **Geometry JSON** (`--format json` / `LayoutResult`): raw node boxes, ports, and edge polylines for custom renderers.
  - **WebAssembly** ([`crates/graphfu`](crates/graphfu)): the same engine and exporters callable from JavaScript and TypeScript.

### Academic references

| Stage / Module | Reference |
|---|---|
| Sugiyama layered framework ([`layered.rs`](crates/graphfu-engine/src/layout/layered.rs)) | K. Sugiyama, S. Tagawa & M. Toda, *"Methods for Visual Understanding of Hierarchical System Structures"*, IEEE Trans. SMC, 11(2):109–125, 1981. |
| Cycle breaking ([`layered.rs`](crates/graphfu-engine/src/layout/layered.rs)) | P. Eades, X. Lin & W. F. Smyth, *"A Fast and Effective Heuristic for the Feedback Arc Set Problem"*, Information Processing Letters, 47(6):319–323, 1993. |
| Network-simplex layering ([`layering.rs`](crates/graphfu-engine/src/layout/layering.rs)) | E. R. Gansner, E. Koutsofios, S. C. North & K.-P. Vo, *"A Technique for Drawing Directed Graphs"*, IEEE Trans. Software Engineering, 19(3):214–230, 1993. |
| Horizontal coordinate assignment ([`layered.rs`](crates/graphfu-engine/src/layout/layered.rs)) | U. Brandes & B. Köpf, *"Fast and Simple Horizontal Coordinate Assignment"*, Graph Drawing (GD 2001), LNCS 2265, pp. 31–44, 2002. |
| Symmetric orthogonal trees ([`tree.rs`](crates/graphfu-engine/src/layout/tree.rs)) | E. M. Reingold & J. S. Tilford, *"Tidier Drawings of Trees"*, IEEE Trans. Software Engineering, SE-7(2):223–228, 1981. |
| Stress majorization ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)) | E. R. Gansner, Y. Koren & S. North, *"Graph Drawing by Stress Majorization"*, Graph Drawing (GD 2004), LNCS 3383, pp. 239–250, 2005. |
| 1D VPSC overlap removal ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)) | T. Dwyer, K. Marriott & P. J. Stuckey, *"Fast Node Overlap Removal"*, Graph Drawing (GD 2005), LNCS 3843, pp. 153–164, 2006. |
| ACA orthogonal snapping ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)) | S. Kieffer, T. Dwyer, K. Marriott & M. Wybrow, *"Incremental Grid-Like Layout Using Soft and Hard Constraints"*, Graph Drawing (GD 2013), LNCS 8242, pp. 448–459, 2013. |
| HOLA tree peeling & reattachment ([`stress.rs`](crates/graphfu-engine/src/layout/stress.rs)) | S. Kieffer, T. Dwyer, K. Marriott & M. Wybrow, *"HOLA: Human-like Orthogonal Network Layout"*, IEEE Trans. Visualization & Computer Graphics (TVCG), 22(1):349–358, 2016. |
| Orthogonal routing & nudging ([`nudge.rs`](crates/graphfu-engine/src/layout/nudge.rs)) | J. Zink, A. Ravsky & A. Wolff, *"WueOrtho: Orthogonal Edge Routing with Channel Nudging"*, Graph Drawing (GD 2024). |
| Metro-line bus ordering ([`nudge.rs`](crates/graphfu-engine/src/layout/nudge.rs)) | M. A. Bekos, M. Kaufmann, K. Potika & A. Symvonis, *"Line Crossing Minimization on Metro Maps"*, Graph Drawing (GD 2007), LNCS 4875, pp. 231–242, 2008; S. Pupyrev, L. Nachmanson & M. Kaufmann, *"Improving Layered Graph Layouts with Edge Bundling"*, GD 2010, LNCS 6502, pp. 329–340, 2011. |
| Segment-level orthogonal compaction ([`compact/klau_mutzel.rs`](crates/graphfu-engine/src/layout/compact/klau_mutzel.rs)) | G. W. Klau & P. Mutzel, *"Optimal Compaction of Orthogonal Grid Drawings"*, Integer Programming and Combinatorial Optimization (IPCO 1999), LNCS 1610, pp. 304–319, 1999. |

## Crates

| Crate | What it is |
|---|---|
| [`graphfu-engine`](crates/graphfu-engine) | Compound graph IR (`GraphDocument`), portfolio layout engine (layered, tree, grid, stress, HOLA), orthogonal router, SVG renderer, and D2 parser. Pure Rust. |
| [`graphfu-iso`](crates/graphfu-iso) | Isometric icons (compute modules, containers, hosts, catalog shapes, embedded AWS/CNCF artwork) and semantic scenes (what each node *is*). |
| [`graphfu-eval`](crates/graphfu-eval) | Evaluation tooling: SVG layout quality analyzer and deterministic benchmark corpus generator / multi-engine renderer. |
| [`graphfu`](crates/graphfu) | The public library, the WebAssembly module, the `graphfu` binary, and input readers (`input` module). |

### Supported inputs

Every input lowers directly into the same compound `GraphDocument` IR (nothing is translated
through another diagram language):

| Input | Module | What it reads |
|---|---|---|
| Rust IR | [`graphfu_engine::ir`](crates/graphfu-engine/src/ir.rs) | Programmatic `GraphDocument` with nested containers, ports, shapes, grids, and styles. |
| D2 | [`graphfu_engine::format::d2`](crates/graphfu-engine/src/format/d2) | D2 diagrams: containers, shapes, SQL tables, classes, grids, icons, and animations. |
| Mermaid | [`graphfu::input::mermaid`](crates/graphfu/src/input/mermaid) | Mermaid `flowchart` / `graph`, `stateDiagram-v2`, `erDiagram`, `classDiagram`, and `architecture-beta` diagrams (as `.mmd` files or inside a Markdown fence). |
| Kubernetes & Helm | [`graphfu::input::k8s`](crates/graphfu/src/input/k8s) | Kubernetes manifests and Helm charts: resources, workloads as pods' containers and volumes, and what mounts, reads, selects, binds, routes to, or scales what. |
| CloudFormation & CDK | [`graphfu::input::cfn`](crates/graphfu/src/input/cfn) | CloudFormation templates and synthesized CDK stacks: VPCs and subnets as the floor, constructs, APIs, load balancers and ECS services as containers, and permissions, routes and security group rules as edges. |

## Development

Tasks are defined in [`mise.toml`](mise.toml); the toolchain is pinned in
[`rust-toolchain.toml`](rust-toolchain.toml).

```sh
mise tasks          # list tasks
mise run check        # the quality gate CI runs
mise run coverage     # BDD coverage (slow, run by hand)
mise run fixtures   # check out fixtures/argo-helm and fetch its subcharts
mise run gallery  # redraw the examples in docs/gallery
mise run test       # unit, BDD and doc tests (the Helm features need `helm`: `mise install`)
mise run helm-renders  # draw the argo-cd chart into out/helm/ for review
mise run cfn-fixtures  # re-synthesize fixtures/cloudformation from aws-cdk-examples (needs node)
mise run cfn-renders   # draw some of the CDK examples into out/cfn/ for review
mise run corpus     # generate and render the 50-diagram corpus (needs `d2`)
mise run benchmark  # compare against the d2 engines
```

Clippy runs with `pedantic` denied workspace-wide; exceptions are written as
`#[expect(lint, reason = "...")]`, never `#[allow]`.

The layout quality tests measure label text, so they need the Liberation fonts
(`fonts-liberation` on Debian and Ubuntu, `liberation-fonts` on Fedora), and one analyzer scenario
needs Graphviz (`dot`). The drawings themselves do not depend on installed fonts or on the platform: use [`num::Portable`](crates/graphfu-engine/src/num.rs),
not the `std` math functions, wherever a number can affect a layout (clippy enforces this in the
engine and the analyzer).

## Third-party artwork

The `graphfu` tool embeds AWS Architecture Icons and CNCF project logos. They remain the
trademarks of their owners and are subject to their terms; see
[crates/graphfu-iso/artwork](crates/graphfu-iso/artwork/README.md). `graphfu-engine` contains no
third-party artwork.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option.
