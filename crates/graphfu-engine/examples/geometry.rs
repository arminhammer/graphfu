//! Use the coordinates with your own renderer: `cargo run -p graphfu-engine --example geometry`

use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, StrategyKind, parse_graph,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = parse_graph(SourceFormat::D2, "a -> b -> c\na -> c\n")?;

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
