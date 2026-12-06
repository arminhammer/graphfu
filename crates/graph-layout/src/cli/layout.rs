//! `graph-layout layout`: read a D2 diagram, Kubernetes manifests, a Helm chart or `CloudFormation`
//! templates from a file (or stdin) and write the laid-out SVG (or geometry JSON) to a file (or
//! stdout).

use std::collections::HashSet;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use clap::{Args, ValueEnum};
use graph_layout::icons::IconDir;
use graph_layout::{
    CloudFormationOptions, Grouping, InputFormat, IsoIcon, IsoOptions, KubernetesOptions,
    LayoutOptions, LayoutProfile, Projection, StackGrouping, Strategy, SvgOptions, layout_geometry,
    layout_svg_with_icons, parse_source,
};
use graph_layout_cfn::assembly;
use graph_layout_engine::layout::scorer::defect_vector;
use graph_layout_engine::{PortfolioEngine, render_svg};
use graph_layout_k8s::helm::{Chart, is_chart};

/// Lay out a D2 diagram, Kubernetes manifests, a Helm chart or `CloudFormation` templates and write
/// SVG (or geometry JSON).
#[derive(Debug, Args)]
#[expect(clippy::struct_excessive_bools, reason = "independent CLI flags")]
pub(crate) struct LayoutArgs {
    /// Input: a `.d2` file, a `.yaml` file of Kubernetes manifests, a Helm chart (a directory
    /// with a `Chart.yaml`, or a packaged `.tgz`), a `CloudFormation` template (`.json` or
    /// `.yaml`), or a CDK `cdk.out` directory (or any directory of `*.template.json` files).
    /// `-` or omitted reads stdin.
    input: Option<PathBuf>,
    /// What the input is. `auto` reads a chart directory or `.tgz` as `helm`, a template or a
    /// directory of them as `cloudformation`, other `.yaml` and `.yml` files as `kubernetes`,
    /// and anything else as `d2`.
    #[arg(long, value_enum, default_value_t = InputKind::Auto)]
    input_format: InputKind,
    /// Helm values file (repeatable; later files win). Without any, the chart's defaults.
    #[arg(long = "values", short = 'f')]
    values: Vec<PathBuf>,
    /// Helm `--set key=value` override (repeatable), applied after values files.
    #[arg(long)]
    set: Vec<String>,
    /// Helm release name.
    #[arg(long, default_value = "release")]
    release: String,
    /// Namespace of resources that do not name one (the Helm release namespace).
    #[arg(long, short = 'n', default_value = "default")]
    namespace: String,
    /// Fetch a chart's missing dependencies (subcharts) before rendering it.
    #[arg(long)]
    dependency_update: bool,
    /// How Kubernetes resources are grouped inside their namespace.
    #[arg(long, value_enum, default_value_t = Grouping::Component)]
    group_by: Grouping,
    /// How `CloudFormation` resources are grouped inside their stack, beyond the network and what
    /// belongs together: by CDK construct, or not at all.
    #[arg(long, value_enum, default_value_t = StackGrouping::Construct)]
    stack_group_by: StackGrouping,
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
    /// Also save every distinct drawing the portfolio considered (`candidate-N.svg`) and their
    /// provenance (`candidates.json`) to this directory. Flat diagram layouts only.
    #[arg(long, conflicts_with_all = ["projection", "profile"])]
    candidates: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum InputKind {
    /// Decide from the input path.
    Auto,
    /// A D2 diagram.
    D2,
    /// Kubernetes manifests (multi-document YAML).
    Kubernetes,
    /// A Helm chart, rendered with `helm template`.
    Helm,
    /// `CloudFormation` templates (a file, or a directory of them such as `cdk.out`).
    #[value(name = "cloudformation")]
    CloudFormation,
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
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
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

/// Whether `path` is a `CloudFormation` template: a `.json`, `.yaml` or `.yml` file with a
/// `Resources` section of `AWS::` or `Custom::` types.
fn is_template_file(path: &Path) -> bool {
    let named = path
        .extension()
        .is_some_and(|e| e == "json" || e == "yaml" || e == "yml" || e == "template");
    if !named || !path.is_file() {
        return false;
    }
    std::fs::read_to_string(path).is_ok_and(|text| {
        text.contains("Resources") && (text.contains("AWS::") || text.contains("Custom::"))
    })
}

impl LayoutArgs {
    /// The input kind, with `auto` decided from the input path.
    fn input_kind(&self) -> InputKind {
        if self.input_format != InputKind::Auto {
            return self.input_format;
        }
        match self.input.as_deref() {
            Some(path) if is_chart(path) => InputKind::Helm,
            Some(path) if assembly::is_assembly(path) || is_template_file(path) => {
                InputKind::CloudFormation
            }
            Some(path) if path.extension().is_some_and(|e| e == "yaml" || e == "yml") => {
                InputKind::Kubernetes
            }
            _ => InputKind::D2,
        }
    }

    fn options(&self) -> Result<LayoutOptions> {
        let kinds = self
            .kinds
            .as_deref()
            .map(|path| -> Result<_> {
                let json = std::fs::read_to_string(path)
                    .with_context(|| format!("reading {}", path.display()))?;
                serde_json::from_str(&json).with_context(|| format!("parsing {}", path.display()))
            })
            .transpose()?
            .unwrap_or_default();
        Ok(LayoutOptions {
            input: InputFormat::D2,
            kubernetes: KubernetesOptions {
                namespace: Some(self.namespace.clone()),
                grouping: self.group_by,
            },
            cloudformation: CloudFormationOptions {
                grouping: self.stack_group_by,
            },
            strategy: self.strategy,
            target_aspect_ratio: self.target_ar,
            octolinear: self.octolinear,
            svg: SvgOptions {
                edge_corner_radius: self.corner_radius,
                edge_hops: self.no_hops.then_some(false),
                render_ports: self.no_ports.then_some(false),
                ..SvgOptions::default()
            },
            projection: self.projection,
            profile: self.profile,
            iso: IsoOptions {
                footprint: self.footprint,
                shadows: self.no_shadows.then_some(false),
                generated_icons: self.no_generated_icons.then_some(false),
                kinds,
                ..IsoOptions::default()
            },
        })
    }
}

/// Lay `source` out with every portfolio candidate saved to `dir`, and return the winner in
/// the requested output format.
fn layout_with_candidates(
    source: &str,
    options: &LayoutOptions,
    format: OutputFormat,
    dir: &Path,
) -> Result<String> {
    let doc = parse_source(source, options)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let render = options.svg.to_render_options();
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut write_result = Ok(());
    let winner = PortfolioEngine.layout_with_candidates(
        &doc,
        &options.to_config(),
        |variant, rank, drawing| {
            if write_result.is_err() {
                return;
            }
            let svg = render_svg(drawing, &render);
            if seen.contains(&svg) {
                return;
            }
            let file = format!("candidate-{}.svg", records.len());
            write_result = std::fs::write(dir.join(&file), &svg);
            seen.insert(svg);
            records.push(serde_json::json!({
                "file": file,
                "strategy": drawing.winning_strategy,
                "config": variant,
                "rank": rank,
                "area": drawing.canvas.width * drawing.canvas.height,
                "defects": defect_vector(&drawing.nodes, &drawing.edges),
            }));
        },
    )?;
    write_result.context("writing a candidate drawing")?;
    std::fs::write(
        dir.join("candidates.json"),
        serde_json::to_vec_pretty(&records)?,
    )?;
    eprintln!("saved {} candidates to {}", records.len(), dir.display());
    Ok(match format {
        OutputFormat::Svg => render_svg(&winner, &render),
        OutputFormat::Json => serde_json::to_string_pretty(&winner)?,
    })
}

/// Run `graph-layout layout`.
pub(crate) fn run(args: &LayoutArgs) -> Result<()> {
    if let (Some(pack), Some(out)) = (&args.icon_pack, &args.write_icon_pack) {
        return write_icon_pack(pack, out);
    }
    let mut options = args.options()?;
    let source = match args.input_kind() {
        InputKind::Helm => {
            let path = args.input.clone().context("a Helm chart needs a path")?;
            options.input = InputFormat::Kubernetes;
            Chart {
                values: args.values.clone(),
                set: args.set.clone(),
                dependency_update: args.dependency_update,
                ..Chart::new(path, &args.release, &args.namespace)
            }
            .render()?
        }
        InputKind::Kubernetes => {
            options.input = InputFormat::Kubernetes;
            read_input(args.input.as_ref())?
        }
        InputKind::CloudFormation => {
            options.input = InputFormat::CloudFormation;
            match args.input.as_deref() {
                Some(dir) if dir.is_dir() => assembly::read_dir(dir)?,
                _ => read_input(args.input.as_ref())?,
            }
        }
        InputKind::D2 | InputKind::Auto => read_input(args.input.as_ref())?,
    };
    if let Some(dir) = &args.candidates {
        ensure!(
            options.layout_profile() == LayoutProfile::Diagram,
            "--candidates needs the flat diagram layout"
        );
        let text = layout_with_candidates(&source, &options, args.format, dir)?;
        return write_output(args.output.as_ref(), &text);
    }
    let icons = args.icon_pack.as_deref().map(IconDir::open).transpose()?;
    let resolve = |name: &str| resolve_icon(icons.as_ref()?, name);
    let text = match args.format {
        OutputFormat::Svg => layout_svg_with_icons(&source, &options, &resolve)?,
        OutputFormat::Json => serde_json::to_string_pretty(&layout_geometry(&source, &options)?)?,
    };
    write_output(args.output.as_ref(), &text)
}
