//! One layout drawn flat, isometric and from above: `cargo run -p graphfu-engine --example views`
//! writes `flat.svg`, `isometric.svg` and `plan.svg` to the current directory.

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, IsoRenderOptions,
    LayoutConfig, LayoutEngine, NodeShape, NodeSpec, PortfolioEngine, SvgRenderOptions,
    VisualStyle, render_isometric_svg, render_plan_svg, render_svg,
};

fn node(id: &str, shape: NodeShape) -> NodeSpec {
    NodeSpec {
        id: id.to_owned(),
        label: id.rsplit('.').next().unwrap_or(id).to_owned(),
        shape,
        width: None,
        height: None,
        near: None,
        pinned: None,
        ports: Vec::new(),
        detail_lines: Vec::new(),
        style: VisualStyle::default(),
    }
}

fn container(id: &str, label: &str, nodes: Vec<NodeSpec>) -> ContainerSpec {
    ContainerSpec {
        id: id.to_owned(),
        label: label.to_owned(),
        direction: None,
        grid: None,
        near: None,
        pinned: None,
        style: VisualStyle::default(),
        nodes,
        containers: Vec::new(),
    }
}

fn edge(source: &str, target: &str) -> EdgeSpec {
    EdgeSpec {
        id: format!("{source}->{target}"),
        source: EndpointRef::node(source),
        target: EndpointRef::node(target),
        label: None,
        directed: true,
        bidirectional: false,
        style: EdgeVisualStyle::default(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let web = vec![
        node("web.a", NodeShape::Rectangle),
        node("web.b", NodeShape::Rectangle),
    ];
    let data = vec![
        node("data.db", NodeShape::Cylinder),
        node("data.cache", NodeShape::Rectangle),
    ];
    let doc = GraphDocument {
        containers: vec![
            container("web", "Web", web),
            container("data", "Data", data),
        ],
        edges: vec![edge("web.a", "data.db"), edge("web.b", "data.cache")],
        ..GraphDocument::default()
    };
    let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
    let iso = IsoRenderOptions::default();

    std::fs::write(
        "flat.svg",
        render_svg(&layout, &SvgRenderOptions::default()),
    )?;
    std::fs::write("isometric.svg", render_isometric_svg(&layout, &iso))?;
    std::fs::write("plan.svg", render_plan_svg(&layout, &iso))?;
    Ok(())
}
