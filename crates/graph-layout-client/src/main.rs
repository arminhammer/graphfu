//! Native command-line front end for `graph-layout-client`.
//!
//! Reads D2 from a file (or stdin) and writes the laid-out SVG (or geometry JSON) to a file
//! (or stdout): `graph-layout-client diagram.d2 -o diagram.svg`.

#[cfg(not(target_arch = "wasm32"))]
mod cli {
    use std::io::{Read as _, Write as _};
    use std::path::PathBuf;

    use anyhow::{Context as _, Result};
    use clap::{Parser, ValueEnum};
    use graph_layout_client::{LayoutOptions, Strategy, SvgOptions, layout_geometry, layout_svg};

    /// Lay out a D2 diagram and write SVG (or geometry JSON).
    #[derive(Debug, Parser)]
    #[command(name = "graph-layout-client", version, about)]
    struct Cli {
        /// Input `.d2` file (`-` or omitted reads stdin).
        input: Option<PathBuf>,
        /// Output file (omitted writes stdout).
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
        /// Output format.
        #[arg(long, value_enum, default_value_t = OutputFormat::Svg)]
        format: OutputFormat,
        /// Placement strategy.
        #[arg(long, value_enum, default_value_t = Strategy::Auto)]
        strategy: Strategy,
        /// Target `width / height` aspect ratio.
        #[arg(long)]
        target_ar: Option<f64>,
        /// Allow 45-degree segments on unobstructed edge routes.
        #[arg(long)]
        octolinear: bool,
        /// Corner fillet radius in px for edge bends.
        #[arg(long)]
        corner_radius: Option<f64>,
        /// Disable line hops at edge crossings.
        #[arg(long)]
        no_hops: bool,
        /// Hide port anchor dots.
        #[arg(long)]
        no_ports: bool,
    }

    #[derive(Debug, Clone, Copy, ValueEnum)]
    enum OutputFormat {
        /// Rendered SVG.
        Svg,
        /// Laid-out geometry as JSON.
        Json,
    }

    fn read_input(input: Option<&PathBuf>) -> Result<String> {
        match input {
            Some(path) if path.as_os_str() != "-" => std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display())),
            _ => {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("failed to read stdin")?;
                Ok(buf)
            }
        }
    }

    fn write_output(output: Option<&PathBuf>, text: &str) -> Result<()> {
        if let Some(path) = output {
            std::fs::write(path, text)
                .with_context(|| format!("failed to write {}", path.display()))
        } else {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(text.as_bytes())?;
            if !text.ends_with('\n') {
                stdout.write_all(b"\n")?;
            }
            Ok(())
        }
    }

    pub fn main() -> Result<()> {
        let args = Cli::parse();
        let source = read_input(args.input.as_ref())?;
        let options = LayoutOptions {
            strategy: args.strategy,
            target_aspect_ratio: args.target_ar,
            octolinear: args.octolinear,
            svg: SvgOptions {
                edge_corner_radius: args.corner_radius,
                edge_hops: args.no_hops.then_some(false),
                render_ports: args.no_ports.then_some(false),
                ..SvgOptions::default()
            },
        };
        let text = match args.format {
            OutputFormat::Svg => layout_svg(&source, &options)?,
            OutputFormat::Json => {
                serde_json::to_string_pretty(&layout_geometry(&source, &options)?)?
            }
        };
        write_output(args.output.as_ref(), &text)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    cli::main()
}

/// The CLI is native-only; on wasm the library's JS bindings are the entry point.
#[cfg(target_arch = "wasm32")]
fn main() {}
