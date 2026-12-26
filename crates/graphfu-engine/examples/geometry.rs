//! Use the coordinates with your own renderer: `cargo run -p graphfu-engine --example geometry`

use graphfu_engine::{
    EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, LayoutConfig, LayoutEngine, NodeShape,
    NodeSpec, PortfolioEngine, StrategyKind, VisualStyle,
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
        root_nodes: ["a", "b", "c"].map(node).into(),
        edges: vec![edge("a", "b"), edge("b", "c"), edge("a", "c")],
        ..GraphDocument::default()
    };

    // The default, `Auto`, races every strategy and keeps the best drawing.
    let config = LayoutConfig {
        strategy: StrategyKind::Layered,
        node_spacing: 32.0,
        ..LayoutConfig::default()
    };

    let layout = PortfolioEngine.layout(&doc, &config)?;
    println!("canvas {} x {}", layout.canvas.width, layout.canvas.height);
    for node in &layout.nodes {
        let r = node.bbox;
        println!(
            "node {} at ({}, {}), {} x {}",
            node.id, r.x, r.y, r.width, r.height
        );
    }
    for edge in &layout.edges {
        let route: Vec<_> = edge.polyline.iter().map(|p| (p.x, p.y)).collect();
        println!(
            "edge {} -> {}: {route:?}",
            edge.source.node_id, edge.target.node_id
        );
    }
    Ok(())
}
