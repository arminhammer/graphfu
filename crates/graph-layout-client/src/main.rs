//! Native command-line front end for `graph-layout-client`.
//!
//! Reads D2 from a file (or stdin) and writes the laid-out SVG (or geometry JSON) to a file
//! (or stdout): `graph-layout-client diagram.d2 -o diagram.svg`.

#[cfg(not(target_arch = "wasm32"))]
mod cli {
    use std::io::{Read as _, Write as _};
    use std::path::{Path, PathBuf};

    use anyhow::{Context as _, Result};
    use base64::Engine as _;
    use clap::{Parser, ValueEnum};
    use graph_layout_client::icons::IconDir;
    use graph_layout_client::{
        IsoIcon, IsoOptions, LayoutOptions, LayoutProfile, Projection, Strategy, SvgOptions,
        layout_geometry, layout_svg_with_icons,
    };

    /// Lay out a D2 diagram and write SVG (or geometry JSON).
    #[derive(Debug, Parser)]
    #[command(name = "graph-layout-client", version, about)]
    #[expect(clippy::struct_excessive_bools, reason = "independent CLI flags")]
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
        /// Flat 2D drawing, isometric 3D view, or top-down plan of the isometric floor.
        #[arg(long, value_enum, default_value_t = Projection::Flat)]
        projection: Projection,
        /// Layout to compute: `diagram` (classic) or `spatial` (floor plan for 3D views).
        /// Defaults to `spatial` for the isometric and plan projections and `diagram` otherwise.
        #[arg(long, value_enum)]
        profile: Option<LayoutProfile>,
        /// Isometric icon pack directory of SVG icons (for example
        /// `assets/isometric/cloud-native-isometric-icons`). Used icons are measured and inlined
        /// into the SVG.
        #[arg(long)]
        icon_pack: Option<PathBuf>,
        /// Measure every icon of the `--icon-pack` directory, write the manifest JSON the wasm
        /// module takes as `iso.iconPack` to this file, and exit. Icon `file` paths in it are
        /// relative to the pack directory.
        #[arg(long, requires = "icon_pack")]
        write_icon_pack: Option<PathBuf>,
        /// Isometric footprint side in px for nodes without an explicit size.
        #[arg(long)]
        footprint: Option<f64>,
        /// Disable floor shadows in isometric mode.
        #[arg(long)]
        no_shadows: bool,
        /// Don't generate icons for nodes whose `icon:` names a kind (`k8s/pod`, `aws/lambda`,
        /// `catalog/server/server-cube`, …); leave them to `--icon-pack` or plain blocks.
        #[arg(long)]
        no_generated_icons: bool,
        /// JSON file of kinds to add or override, by `icon:` key, e.g.
        /// `{"my/worker": {"like": "k8s/pod", "color": "grape"}}`.
        #[arg(long)]
        kinds: Option<PathBuf>,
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

    /// The icon for a D2 `icon:` value, measured from the pack directory and inlined as a data
    /// URI so the SVG is self-contained. Unreadable icons are reported and drawn as plain blocks.
    fn resolve_icon(dir: &IconDir, name: &str) -> Option<IsoIcon> {
        let (key, path) = dir.lookup(name)?;
        let warn = |err: &dyn std::fmt::Display| eprintln!("warning: {err}");
        let entry = dir.entry(key).map_err(|err| warn(&err)).ok()?;
        let bytes = std::fs::read(path).map_err(|err| warn(&err)).ok()?;
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(entry.to_iso_icon(format!("data:image/svg+xml;base64,{data}")))
    }

    fn write_icon_pack(pack_dir: &Path, out: &Path) -> Result<()> {
        let dir = IconDir::open(pack_dir)?;
        let (pack, skipped) = dir.to_pack();
        for err in &skipped {
            eprintln!("skipped: {err}");
        }
        let json = serde_json::to_string_pretty(&pack)?;
        std::fs::write(out, json + "\n")
            .with_context(|| format!("failed to write {}", out.display()))?;
        eprintln!("wrote {} icons to {}", pack.icons.len(), out.display());
        Ok(())
    }

    pub fn main() -> Result<()> {
        let args = Cli::parse();
        if let (Some(pack), Some(out)) = (&args.icon_pack, &args.write_icon_pack) {
            return write_icon_pack(pack, out);
        }
        let source = read_input(args.input.as_ref())?;
        let icons = args.icon_pack.as_deref().map(IconDir::open).transpose()?;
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
            projection: args.projection,
            profile: args.profile,
            iso: IsoOptions {
                footprint: args.footprint,
                shadows: args.no_shadows.then_some(false),
                generated_icons: args.no_generated_icons.then_some(false),
                kinds: args
                    .kinds
                    .as_deref()
                    .map(|path| -> Result<_> {
                        let json = std::fs::read_to_string(path)
                            .with_context(|| format!("reading {}", path.display()))?;
                        serde_json::from_str(&json)
                            .with_context(|| format!("parsing {}", path.display()))
                    })
                    .transpose()?
                    .unwrap_or_default(),
                ..IsoOptions::default()
            },
        };
        let resolve = |name: &str| resolve_icon(icons.as_ref()?, name);
        let text = match args.format {
            OutputFormat::Svg => layout_svg_with_icons(&source, &options, &resolve)?,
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
