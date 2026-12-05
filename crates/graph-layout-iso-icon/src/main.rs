//! Command-line interface for the isometric icon generator.
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use graph_layout_iso_icon::{
    Artwork, Catalog, Container, Host, IconOptions, Mount, StackIcon, generate_containers,
    generate_hosts, generate_mixed_stack, tone,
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
    /// `network` (round appliance with the artwork on top), `bucket` (open bucket with the
    /// artwork on its front), `disk-stack` (platters with the artwork on top), a container
    /// shape, or a catalog ID (e.g.
    /// `cloud/aws_front` or `kubernetes/resources/svc`). Without it, artwork sits on compute
    /// modules, except load balancers (network), S3 (bucket) and EBS/EFS/`FSx` (disk stack).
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

/// Artwork read from a file or the embedded collection.
struct Art {
    svg: String,
    /// Panel color suggested by built-in artwork.
    color: Option<[u8; 3]>,
    /// Default body; always compute for files.
    mount: Mount,
    /// Single-color white glyph that may be recolored.
    glyph: bool,
}

impl Art {
    /// Place the artwork on its body, with an explicit color taking precedence.
    fn icon(self, mount: Mount, color: Option<[u8; 3]>, recess_depth: u8) -> Result<StackIcon> {
        let defaults = IconOptions::default();
        let explicit = color;
        let color = color.or(self.color).unwrap_or(defaults.panel_color);
        Ok(match mount {
            // Built-in (single-color) glyphs are inked; an explicit color picks the ink.
            Mount::Network => StackIcon::Catalog(Catalog::network(
                &self.svg,
                self.glyph.then(|| explicit.unwrap_or(Catalog::GLYPH_INK)),
            )?),
            // Built-in glyphs are inked slate; the color paints the gaps.
            Mount::DiskStack => StackIcon::Catalog(Catalog::disk_stack(
                &self.svg,
                color,
                self.glyph.then_some(Catalog::GLYPH_INK),
            )?),
            // Built-in glyphs are inked slate; the color paints the hoops.
            Mount::Bucket => StackIcon::Catalog(Catalog::bucket(
                &self.svg,
                color,
                self.glyph.then_some(Catalog::BUCKET_INK),
            )?),
            Mount::Compute => StackIcon::Compute {
                artwork: self.svg,
                options: IconOptions {
                    panel_color: color,
                    recess_depth,
                },
            },
        })
    }
}

/// Resolve an artwork argument: an extensionless built-in ID such as `aws/lambda`,
/// otherwise an SVG file. File paths are relative to `dir`.
fn read_artwork(spec: &Path, dir: &Path, output: Option<&Path>) -> Result<Art> {
    if spec.extension().is_none()
        && let Some(art) = spec.to_str().and_then(Artwork::builtin)
    {
        return Ok(Art {
            svg: art.svg,
            color: Some(art.color),
            mount: art.mount,
            glyph: art.glyph,
        });
    }
    let path = dir.join(spec);
    if path.extension().is_none() && !path.exists() {
        anyhow::bail!("unknown artwork '{}' (see --list-artwork)", path.display());
    }
    Ok(Art {
        svg: read_input(&path, output)?,
        color: None,
        mount: Mount::Compute,
        glyph: false,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// Defaults to the artwork's own body (compute; network for load balancers; bucket for S3;
    /// disk stack for EBS, EFS and `FSx`).
    shape: Option<String>,
    color: Option<String>,
    artwork: Option<PathBuf>,
    recess_depth: Option<u8>,
}

impl Entry {
    fn load(self, dir: &Path, output: Option<&Path>) -> Result<StackIcon> {
        let shape = self.shape.unwrap_or_default();
        if shape.contains('/') {
            ensure!(
                self.color.is_none() && self.artwork.is_none() && self.recess_depth.is_none(),
                "catalog shapes use their built-in geometry and color; select the desired variant by ID"
            );
            return Ok(StackIcon::Catalog(Catalog::load(&shape)?));
        }
        let color = self
            .color
            .as_deref()
            .map(parse_color)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let art = self
            .artwork
            .map(|p| read_artwork(&p, dir, output))
            .transpose()?;
        let mount = if shape.is_empty() {
            art.as_ref().map(|a| a.mount)
        } else {
            Mount::from_name(&shape)
        };
        if let Some(mount) = mount {
            let art = art.with_context(|| format!("{} requires artwork", mount.name()))?;
            ensure!(
                mount == Mount::Compute || self.recess_depth.is_none(),
                "recess_depth applies to compute icons"
            );
            let depth = self
                .recess_depth
                .unwrap_or(IconOptions::default().recess_depth);
            art.icon(mount, color, depth)
        } else {
            ensure!(!shape.is_empty(), "supply a shape or artwork");
            let artwork = art.map(|a| a.svg);
            let shape = Container::from_str(&shape, false).map_err(anyhow::Error::msg)?;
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
        Some("network" | "bucket" | "disk-stack") | None => None,
        Some(name) => Some(Container::from_str(name, false).map_err(anyhow::Error::msg)?),
    };
    let forced = args
        .shape
        .as_deref()
        .and_then(Mount::from_name)
        .filter(|m| *m != Mount::Compute);
    if let Some(path) = args.icons.as_ref() {
        let json = read_input(path, output.as_deref())?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let title = path.file_stem().unwrap_or_default().to_string_lossy();
        let svg = render_request(&json, dir, output.as_deref(), &title)
            .with_context(|| format!("rendering {}", path.display()))?;
        return fs::write(&destination, svg)
            .with_context(|| format!("writing {}", destination.display()));
    }
    let artworks = args
        .input
        .iter()
        .map(|p| read_artwork(p, Path::new(""), output.as_deref()))
        .collect::<Result<Vec<_>>>()?;
    let title = match args.input.as_slice() {
        [] => match shape {
            Some(Container::SoftwarePackage) => "Software package",
            Some(Container::CodeStorage) => "Code storage",
            Some(Container::OpenCargo) => "Open cargo container",
            Some(Container::Configuration) => "Configuration binder",
            Some(Container::LibraryBundle) => "Library bundle",
            Some(Container::Cargo) => "Cargo container",
            None if forced == Some(Mount::Network) => "Network",
            None if forced == Some(Mount::Bucket) => "Bucket",
            None if forced == Some(Mount::DiskStack) => "Disk stack",
            None => "Module",
        }
        .into(),
        [single] => single.file_stem().unwrap_or_default().to_string_lossy(),
        _ => "Isometric icon stack".into(),
    };
    let svg = if let Some(shape) = shape {
        let sources: Vec<_> = artworks.into_iter().map(|a| a.svg).collect();
        generate_containers(
            shape,
            &sources,
            &title,
            args.panel_color.unwrap_or_else(|| shape.default_color()),
        )?
    } else {
        // Built-in artwork brings its own body and panel color unless one is given.
        let icons = artworks
            .into_iter()
            .map(|art| {
                let mount = forced.unwrap_or(art.mount);
                art.icon(mount, args.panel_color, args.recess_depth)
            })
            .collect::<Result<Vec<_>>>()?;
        generate_mixed_stack(&icons, &title)?
    };
    fs::write(&destination, svg).with_context(|| format!("writing {}", destination.display()))
}
