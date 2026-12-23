//! One layout drawn flat, isometric and from above: `cargo run -p graphfu-engine --example views`
//! writes `flat.svg`, `isometric.svg` and `plan.svg` to the current directory.

use graphfu_engine::{
    IsoRenderOptions, LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions,
    parse_graph, render_isometric_svg, render_plan_svg, render_svg,
};

const SOURCE: &str = "
web: Web {a; b}
data: Data {db: {shape: cylinder}; cache}
web.a -> data.db
web.b -> data.cache
";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = parse_graph(SourceFormat::D2, SOURCE)?;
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
