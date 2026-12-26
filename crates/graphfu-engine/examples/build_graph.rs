//! Build the graph in code, without D2: `cargo run -p graphfu-engine --example build_graph`

use graphfu_engine::{
    EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, LayoutConfig, LayoutEngine, NodeShape,
    NodeSpec, PortfolioEngine, SvgRenderOptions, VisualStyle, render_svg,
};

fn node(id: &str) -> NodeSpec {
    NodeSpec {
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
    let doc = GraphDocument {
        root_nodes: ["build", "test", "deploy"].map(node).into(),
        edges: vec![edge("build", "test"), edge("test", "deploy")],
        ..GraphDocument::default()
    };
    let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
    println!("{}", render_svg(&layout, &SvgRenderOptions::default()));
    Ok(())
}
