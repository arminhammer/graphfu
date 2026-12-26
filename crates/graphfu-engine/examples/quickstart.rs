//! D2 in, SVG out: `cargo run -p graphfu-engine --example quickstart > diagram.svg`

use graphfu_engine::{
    LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions, parse_graph,
    render_svg,
};

const SOURCE: &str = "
direction: right
client -> api: HTTPS
api: API {
  gateway -> auth
  gateway -> orders
}
api.orders -> db: SQL
db: Postgres {shape: cylinder}
";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = parse_graph(SourceFormat::D2, SOURCE)?;
    let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
    println!("{}", render_svg(&layout, &SvgRenderOptions::default()));
    Ok(())
}
