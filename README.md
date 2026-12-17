# graphfu

A pure-Rust layout engine for [D2](https://d2lang.com) diagrams, with flat, isometric and plan
views, usable as a library, a WebAssembly module, or the `graphfu` command-line tool.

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

## CLI

```sh
cargo run --release -- layout diagram.d2 -o diagram.svg
cargo run --release -- layout diagram.d2 --projection isometric -o diagram-iso.svg
cargo run --release -- layout path/to/chart -f my-values.yaml -n argocd -o chart.svg
cargo run --release -- diff old-chart new-chart -o diff.svg   # what a PR adds, removes and changes
cargo run --release -- layout manifests.yaml -o manifests.svg
cargo run --release -- layout flow.mmd -o flow.svg   # also a README.md with a mermaid fence
cargo run --release -- layout template.json -o stack.svg
cargo run --release -- layout cdk.out --projection isometric -o stacks.svg
cargo run --release -- icon aws/lambda cncf/argo -o stack.svg
cargo run --release -- analyze out/*.svg
cargo run --release -- --help
```

See [crates/graphfu/README.md](crates/graphfu/README.md) for the layout options,
isometric views, icon packs and the WebAssembly API.

## Development

Tasks are defined in [`mise.toml`](mise.toml); the toolchain is pinned in
[`rust-toolchain.toml`](rust-toolchain.toml).

```sh
mise tasks          # list tasks
mise run check        # the quality gate CI runs
mise run coverage     # BDD coverage (slow, run by hand)
mise run mutants      # mutation testing (very slow, run by hand)
mise run fixtures   # check out fixtures/argo-helm and fetch its subcharts
mise run test       # unit, BDD and doc tests (the Helm features need `helm`: `mise install`)
mise run helm-renders  # draw the argo-cd chart into out/helm/ for review
mise run cfn-fixtures  # re-synthesize fixtures/cloudformation from aws-cdk-examples (needs node)
mise run cfn-renders   # draw some of the CDK examples into out/cfn/ for review
mise run corpus     # generate and render the 50-diagram corpus (needs `d2`)
mise run benchmark  # compare against the d2 engines
```

Clippy runs with `pedantic` denied workspace-wide; exceptions are written as
`#[expect(lint, reason = "...")]`, never `#[allow]`.
