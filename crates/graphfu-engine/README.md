# graphfu-engine

A pure-Rust orthogonal and compound graph layout engine: nested containers, ports, obstacle-avoiding
orthogonal routing, and SVG output in flat, isometric and plan views. No C dependencies and no
external layout service.

```toml
[dependencies]
graphfu-engine = "0.2"
```

```rust
use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions, parse_graph,
    render_svg,
};

let doc = parse_graph(SourceFormat::D2, "a -> b -> c\n")?;
let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
let svg = render_svg(&layout, &SvgRenderOptions::default());
# assert!(svg.starts_with("<svg"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What you get

- **Input:** build a `GraphDocument` directly in Rust, or use a built-in parser (such as
  `SourceFormat::D2`; see the `graphfu` crate for Mermaid, Kubernetes/Helm, and CloudFormation/CDK
  readers).
- **Layout:** `PortfolioEngine` draws the graph with several strategies (layered, tree, grid,
  stress, HOLA) in parallel, scores each drawing and returns the best. Pick one with
  `LayoutConfig::strategy`.
- **Output:** node boxes, ports and edge polylines in `LayoutResult`, or an SVG from
  `render_svg`, `render_isometric_svg`, `render_plan_svg` and `render_view_switch_svg`.
- **Determinism:** the same input and configuration give the same drawing on every platform.

The parser covers a subset of D2, not the whole language.

## Examples

```sh
cargo run -p graphfu-engine --example quickstart > diagram.svg
cargo run -p graphfu-engine --example geometry
cargo run -p graphfu-engine --example views
cargo run -p graphfu-engine --example build_graph > pipeline.svg
```

## Versioning

The crate is pre-1.0: minor releases may change the API and may change how a diagram is drawn.
It needs Rust 1.100 or newer.

## License

Licensed under either of Apache License 2.0 or MIT, at your option.
