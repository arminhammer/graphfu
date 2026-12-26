# graphfu-engine

A pure-Rust orthogonal and compound graph layout engine: nested containers, ports, obstacle-avoiding
orthogonal routing, and SVG output in flat, isometric and plan views. No C dependencies and no
external layout service.

```toml
[dependencies]
graphfu-engine = "0.3"
```

```rust
use graphfu_engine::{
    EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, LayoutConfig, LayoutEngine, NodeShape,
    NodeSpec, PortfolioEngine, SvgRenderOptions, VisualStyle, render_svg,
};

let node = |id: &str| NodeSpec {
    id: id.to_owned(),
    label: id.to_owned(),
    shape: NodeShape::Rectangle,
    width: None,
    height: None,
    near: None,
    pinned: None,
    ports: Vec::new(),
    detail_lines: Vec::new(),
    style: VisualStyle::default(),
};
let edge = |source: &str, target: &str| EdgeSpec {
    id: format!("{source}->{target}"),
    source: EndpointRef::node(source),
    target: EndpointRef::node(target),
    label: None,
    directed: true,
    bidirectional: false,
    style: EdgeVisualStyle::default(),
};
let doc = GraphDocument {
    root_nodes: vec![node("a"), node("b"), node("c")],
    edges: vec![edge("a", "b"), edge("b", "c")],
    ..GraphDocument::default()
};
let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
let svg = render_svg(&layout, &SvgRenderOptions::default());
# assert!(svg.starts_with("<svg"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What you get

- **Input:** build a `GraphDocument` in Rust. The `graphfu` crate reads D2, Mermaid,
  Kubernetes/Helm and CloudFormation/CDK into one.
- **Layout:** `PortfolioEngine` draws the graph with several strategies (layered, tree, grid,
  stress, HOLA) in parallel, scores each drawing and returns the best. Pick one with
  `LayoutConfig::strategy`.
- **Output:** node boxes, ports and edge polylines in `LayoutResult`, or an SVG from
  `render_svg`, `render_isometric_svg`, `render_plan_svg` and `render_view_switch_svg`.
- **Determinism:** the same input and configuration give the same drawing on every platform.

## Examples

```sh
cargo run -p graphfu-engine --example geometry
cargo run -p graphfu-engine --example views
cargo run -p graphfu-engine --example build_graph > pipeline.svg
```

## Versioning

The crate is pre-1.0: minor releases may change the API and may change how a diagram is drawn.
It needs Rust 1.100 or newer.

## License

Licensed under the Apache License 2.0.
