//! Command-line interface for the isometric icon generator.
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use graph_layout_iso_icon::{
    Artwork, Catalog, Container, Host, IconOptions, StackIcon, generate_containers, generate_hosts,
    generate_mixed_stack, tone,
};
use serde::Deserialize;

/// Draw isometric compute modules, software packages or code storage boxes.
#[derive(Parser)]
struct Args {
    /// Self-contained SVGs or built-in artwork IDs (e.g. `aws/lambda`, `cncf/argo`) in bottom-up
    /// order, grouped by 27 from left to right.
    #[arg(required_unless_present_any = ["shape", "icons", "list_assets", "list_artwork"], num_args = 1..)]
    input: Vec<PathBuf>,
    /// JSON icon array or object with an ordered hosts list. Artwork paths are relative to the JSON file.
    #[arg(long, conflicts_with_all = ["input", "shape", "panel_color", "recess_depth"])]
    icons: Option<PathBuf>,
    /// Container shape or catalog ID (e.g. `cloud/aws_front` or `kubernetes/resources/svc`).
    #[arg(long)]
    shape: Option<String>,
    /// Print the available built-in shape IDs.
    #[arg(long, conflicts_with_all = ["icons","shape","input","output","recess_depth","panel_color"])]
    list_assets: bool,
    /// Print the embedded artwork IDs (AWS service icons and CNCF project logos).
    #[arg(long, conflicts_with_all = ["icons","shape","input","output","recess_depth","panel_color","list_assets"])]
    list_artwork: bool,
    /// Destination SVG.
    #[arg(short, long, required_unless_present_any = ["list_assets", "list_artwork"])]
    output: Option<PathBuf>,
    /// Base color as a palette name (e.g. banana, sapphire, grape) or #RRGGBB.
    #[arg(long, value_parser = parse_color)]
    panel_color: Option<[u8; 3]>,
    /// Bevel width in face-local units (0..16 inclusive).
    #[arg(long, conflicts_with = "shape", default_value_t = 8, value_parser = clap::value_parser!(u8).range(0..=16))]
    recess_depth: u8,
}

fn parse_color(value: &str) -> Result<[u8; 3], String> {
    if let Some(rgb) = tone(value) {
        return Ok(rgb);
    }
    let hex = value
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("expected a palette name or #RRGGBB")?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16)
        .map_err(|e| e.to_string())?
        .to_be_bytes();
    Ok([r, g, b])
}

fn read_input(path: &Path, output: Option<&Path>) -> Result<String> {
    let input = path
        .canonicalize()
        .with_context(|| format!("opening {}", path.display()))?;
    ensure!(
        Some(input.as_path()) != output,
        "choose an output path different from the input"
    );
    fs::read_to_string(input).with_context(|| format!("reading {}", path.display()))
}

/// Resolve an artwork argument: an extensionless built-in ID such as `aws/lambda`,
/// otherwise an SVG file. Built-in artwork also suggests a panel color.
/// File paths are relative to `dir`.
fn read_artwork(
    spec: &Path,
    dir: &Path,
    output: Option<&Path>,
) -> Result<(String, Option<[u8; 3]>)> {
    if spec.extension().is_none()
        && let Some(art) = spec.to_str().and_then(Artwork::builtin)
    {
        return Ok((art.svg, Some(art.color)));
    }
    let path = dir.join(spec);
    if path.extension().is_none() && !path.exists() {
        anyhow::bail!("unknown artwork '{}' (see --list-artwork)", path.display());
    }
    Ok((read_input(&path, output)?, None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    shape: String,
    color: Option<String>,
    artwork: Option<PathBuf>,
    recess_depth: Option<u8>,
}

impl Entry {
    fn load(self, dir: &Path, output: Option<&Path>) -> Result<StackIcon> {
        if self.shape.contains('/') {
            ensure!(
                self.color.is_none() && self.artwork.is_none() && self.recess_depth.is_none(),
                "catalog shapes use their built-in geometry and color; select the desired variant by ID"
            );
            return Ok(StackIcon::Catalog(Catalog::load(&self.shape)?));
        }
        let color = self
            .color
            .as_deref()
            .map(parse_color)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let (artwork, suggested) = match self.artwork {
            Some(p) => {
                let (svg, color) = read_artwork(&p, dir, output)?;
                (Some(svg), color)
            }
            None => (None, None),
        };
        if self.shape == "compute" {
            let defaults = IconOptions::default();
            Ok(StackIcon::Compute {
                artwork: artwork.context("compute requires artwork")?,
                options: IconOptions {
                    panel_color: color.or(suggested).unwrap_or(defaults.panel_color),
                    recess_depth: self.recess_depth.unwrap_or(defaults.recess_depth),
                },
            })
        } else {
            let shape = Container::from_str(&self.shape, false).map_err(anyhow::Error::msg)?;
            ensure!(
                self.recess_depth.is_none(),
                "recess_depth applies to compute icons"
            );
            Ok(StackIcon::Container {
                shape,
                color: color.unwrap_or_else(|| shape.default_color()),
                artwork,
            })
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostList {
    hosts: Vec<HostEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostEntry {
    kind: String,
    name: String,
    icons: Vec<Entry>,
}

fn load_icons(entries: Vec<Entry>, dir: &Path, output: Option<&Path>) -> Result<Vec<StackIcon>> {
    entries
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            entry
                .load(dir, output)
                .with_context(|| format!("icon {}", i + 1))
        })
        .collect()
}

fn render_request(json: &str, dir: &Path, output: Option<&Path>, title: &str) -> Result<String> {
    if json.trim_start().starts_with('[') {
        let icons = load_icons(serde_json::from_str(json)?, dir, output)?;
        return Ok(generate_mixed_stack(&icons, title)?);
    }
    let request: HostList = serde_json::from_str(json)?;
    ensure!(!request.hosts.is_empty(), "supply at least one host");
    let hosts = request
        .hosts
        .into_iter()
        .map(|host| {
            ensure!(
                !host.kind.trim().is_empty() && !host.name.trim().is_empty(),
                "host kind and name must have text"
            );
            let icons = load_icons(host.icons, dir, output)
                .with_context(|| format!("host {}", host.name))?;
            Ok(Host {
                kind: host.kind,
                name: host.name,
                icons,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(generate_hosts(&hosts, title)?)
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.list_assets {
        for name in Catalog::names() {
            println!("{name}");
        }
        return Ok(());
    }
    if args.list_artwork {
        for name in Artwork::names() {
            println!("{name}");
        }
        return Ok(());
    }
    let destination = args.output.context("missing output")?;
    let output = destination.canonicalize().ok();
    let shape = match args.shape.as_deref() {
        Some(name) if name.contains('/') => {
            ensure!(
                args.input.is_empty() && args.panel_color.is_none(),
                "catalog shapes take their artwork and color from the built-in variant"
            );
            let svg = Catalog::load(name)?.render(name);
            return fs::write(&destination, svg)
                .with_context(|| format!("writing {}", destination.display()));
        }
        Some(name) => Some(Container::from_str(name, false).map_err(anyhow::Error::msg)?),
        None => None,
    };
    if let Some(path) = args.icons.as_ref() {
        let json = read_input(path, output.as_deref())?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let title = path.file_stem().unwrap_or_default().to_string_lossy();
        let svg = render_request(&json, dir, output.as_deref(), &title)
            .with_context(|| format!("rendering {}", path.display()))?;
        return fs::write(&destination, svg)
            .with_context(|| format!("writing {}", destination.display()));
    }
    let (sources, suggested): (Vec<_>, Vec<_>) = args
        .input
        .iter()
        .map(|p| read_artwork(p, Path::new(""), output.as_deref()))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();
    let title = match args.input.as_slice() {
        [] => match shape {
            Some(Container::SoftwarePackage) => "Software package",
            Some(Container::CodeStorage) => "Code storage",
            Some(Container::OpenCargo) => "Open cargo container",
            Some(Container::Configuration) => "Configuration binder",
            Some(Container::LibraryBundle) => "Library bundle",
            Some(Container::Cargo) => "Cargo container",
            None => "Module",
        }
        .into(),
        [single] => single.file_stem().unwrap_or_default().to_string_lossy(),
        _ => "Isometric icon stack".into(),
    };
    let svg = if let Some(shape) = shape {
        generate_containers(
            shape,
            &sources,
            &title,
            args.panel_color.unwrap_or_else(|| shape.default_color()),
        )?
    } else {
        // Built-in artwork brings its own panel color unless one is given.
        let icons: Vec<_> = sources
            .into_iter()
            .zip(suggested)
            .map(|(artwork, suggested)| StackIcon::Compute {
                artwork,
                options: IconOptions {
                    panel_color: args
                        .panel_color
                        .or(suggested)
                        .unwrap_or_else(|| IconOptions::default().panel_color),
                    recess_depth: args.recess_depth,
                },
            })
            .collect();
        generate_mixed_stack(&icons, &title)?
    };
    fs::write(&destination, svg).with_context(|| format!("writing {}", destination.display()))
}
