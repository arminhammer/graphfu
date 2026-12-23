# graphfu

A pure-Rust layout engine for [D2](https://d2lang.com) diagrams, with flat, isometric and plan
views, usable as a library, a WebAssembly module, or the `graphfu` command-line tool. It also
draws Kubernetes manifests, Helm charts, CloudFormation templates, CDK stacks and Mermaid
diagrams.

![A delivery pipeline drawn from D2](docs/gallery/pipeline.svg)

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
printf 'a -> b -> c\n' | graphfu layout > diagram.svg
graphfu layout diagram.d2 -o diagram.svg
```

From Rust:

```rust
use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions, parse_graph,
    render_svg,
};

let doc = parse_graph(SourceFormat::D2, "a -> b -> c\n")?;
let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
let svg = render_svg(&layout, &SvgRenderOptions::default());
```

More in [`crates/graphfu-engine/examples`](crates/graphfu-engine/examples): the geometry without
SVG, the isometric and plan views, and building a graph in code.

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
graphfu layout app.yaml -o kubernetes.svg          # manifests: app.yaml
graphfu layout path/to/chart -f values.yaml -o chart.svg   # needs `helm`
```

![A deployment with its service, ingress, config map and secret](docs/gallery/kubernetes.svg)

### Mermaid

```sh
graphfu layout order.mmd -o mermaid.svg
```

![An order state diagram](docs/gallery/mermaid.svg)

### CloudFormation, CDK and diffs

```sh
graphfu layout template.json -o stack.svg
graphfu layout cdk.out --projection isometric -o stacks.svg
graphfu diff old-chart new-chart -o diff.svg   # what a change adds, removes and alters
graphfu --help                                 # every command
```

See [crates/graphfu/README.md](crates/graphfu/README.md) for the layout options, isometric views,
icon packs and the WebAssembly API.

## Crates

| Crate | What it is |
|---|---|
| [`graphfu-engine`](crates/graphfu-engine) | D2 parser, compound graph IR, portfolio layout engine (layered, tree, grid, stress, HOLA), orthogonal router and SVG renderer. Pure Rust. |
| [`graphfu-iso`](crates/graphfu-iso) | Isometric icons (compute modules, containers, hosts, catalog shapes, embedded AWS/CNCF artwork) and semantic scenes (what each node *is*). |
| [`graphfu-eval`](crates/graphfu-eval) | Evaluation tooling: SVG layout quality analyzer and deterministic D2 corpus generator / multi-engine renderer. |
| [`graphfu`](crates/graphfu) | The public library, the WebAssembly module, and the `graphfu` binary, with readers for the non-D2 inputs (`input` module). |

The `graphfu` crate reads these inputs besides D2, each as a module of `input` (new input
formats go there too, not in crates of their own):

| Module | What it reads |
|---|---|
| [`input::k8s`](crates/graphfu/src/input/k8s) | Kubernetes manifests and Helm charts as compound graphs: every resource, workloads as their pods' containers and volumes, and what mounts, reads, selects, binds, routes to or scales what. |
| [`input::cfn`](crates/graphfu/src/input/cfn) | CloudFormation templates (and the CDK stacks synthesized to them) as compound graphs: VPCs and subnets as the floor, constructs, APIs, load balancers and ECS services as containers, and permissions, routes and security group rules as edges. |
| [`input::mermaid`](crates/graphfu/src/input/mermaid) | Mermaid flowcharts (`flowchart` / `graph`), `stateDiagram-v2`, `erDiagram`, `classDiagram` and `architecture-beta` diagrams, as `.mmd` files or in a Markdown fence, as compound graphs: subgraphs, composite states and groups as containers, entities and classes as tables and boxes, links as edges (with their sides as ports), shapes, classes, styles and icons kept. |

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
