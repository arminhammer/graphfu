//! `graphmason layout`: read a D2 diagram, Kubernetes manifests, a Helm chart or `CloudFormation`
//! templates from a file (or stdin) and write the laid-out SVG, PNG or animated PNG (or geometry
//! JSON) to a file (or stdout).

use std::collections::HashSet;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use clap::{Args, ValueEnum};
use graphmason::diff::{DiffView, layout_diff};
use graphmason::icons::IconDir;
use graphmason::input::cfn::assembly;
use graphmason::input::k8s::helm::{Chart, is_chart};
use graphmason::{
    Clock, CloudFormationOptions, Grouping, InputFormat, IsoIcon, IsoOptions, KubernetesOptions,
    LayoutOptions, LayoutProfile, PLAYBACK_SECS, Projection, Scene, StackGrouping, Strategy,
    SvgOptions, layout_geometry, layout_scene, parse_source, render_scene_frames,
    render_scene_with_icons,
};
use graphmason_engine::layout::scorer::defect_vector;
use graphmason_engine::{PortfolioEngine, render_svg};

use super::raster::Rasterizer;

/// Length of an animated PNG's loop, in tenths of a second: animations are fitted to repeat
/// in it.
const LOOP_TENTHS: u32 = 24;

/// Lay out a D2 or Mermaid diagram, Kubernetes manifests, a Helm chart or `CloudFormation`
/// templates and write SVG, PNG or animated PNG (or geometry JSON).
#[derive(Debug, Args)]
#[expect(clippy::struct_excessive_bools, reason = "independent CLI flags")]
pub(crate) struct LayoutArgs {
    /// Input: a `.d2` file, a `.yaml` file of Kubernetes manifests, a Helm chart (a directory
    /// with a `Chart.yaml`, or a packaged `.tgz`), a `CloudFormation` template (`.json` or
    /// `.yaml`), or a CDK `cdk.out` directory (or any directory of `*.template.json` files).
    /// A Mermaid flowchart is a `.mmd` or `.mermaid` file, or a `.md` file with a mermaid fence.
    /// `-` or omitted reads stdin.
    input: Option<PathBuf>,
    /// What the input is. `auto` reads a chart directory or `.tgz` as `helm`, a template or a
    /// directory of them as `cloudformation`, other `.yaml` and `.yml` files as `kubernetes`,
    /// `.mmd`, `.mermaid` and Markdown files with a mermaid fence as `mermaid`, and anything else
    /// as `d2`.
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
    /// Pixels per SVG unit for `png` and `apng` output.
    #[arg(long, default_value_t = 2.0)]
    scale: f32,
    /// Frames per second for `apng` output.
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=60))]
    fps: u16,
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
    /// Draw animated edges and nodes still.
    #[arg(long)]
    no_animations: bool,
    /// Hide port anchor dots.
    #[arg(long)]
    no_ports: bool,
    /// Flat 2D drawing, isometric 3D view, top-down plan of the isometric floor, or an animated
    /// switch between isometric and plan views.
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
    /// A Mermaid flowchart, or a Markdown file with one in a mermaid fence.
    Mermaid,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    /// Rendered SVG; animated edges and nodes move with CSS.
    Svg,
    /// Laid-out geometry as JSON.
    Json,
    /// The drawing as a still PNG.
    Png,
    /// An animated PNG (APNG): a looping animation of the animated edges and nodes, which
    /// viewers without APNG support show as its first frame. A still PNG when nothing moves.
    Apng,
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
    if output.is_none() && !text.ends_with('\n') {
        return write_bytes(None, format!("{text}\n").as_bytes());
    }
    write_bytes(output, text.as_bytes())
}

fn write_bytes(output: Option<&PathBuf>, bytes: &[u8]) -> Result<()> {
    if let Some(path) = output {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(path, bytes).with_context(|| format!("failed to write {}", path.display()))
    } else {
        std::io::stdout().lock().write_all(bytes)?;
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

/// Whether `path` is a Mermaid diagram: a `.mmd` or `.mermaid` file, or a Markdown file with a
/// mermaid fence.
fn is_mermaid_file(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some("mmd" | "mermaid") => true,
        Some("md" | "markdown") => {
            std::fs::read_to_string(path).is_ok_and(|text| text.contains("```mermaid"))
        }
        _ => false,
    }
}

impl LayoutArgs {
    /// The kind of `input`, with `auto` decided from its path.
    fn input_kind(&self, input: Option<&Path>) -> InputKind {
        if self.input_format != InputKind::Auto {
            return self.input_format;
        }
        match input {
            Some(path) if is_chart(path) => InputKind::Helm,
            Some(path) if is_mermaid_file(path) => InputKind::Mermaid,
            Some(path) if assembly::is_assembly(path) || is_template_file(path) => {
                InputKind::CloudFormation
            }
            Some(path) if path.extension().is_some_and(|e| e == "yaml" || e == "yml") => {
                InputKind::Kubernetes
            }
            _ => InputKind::D2,
        }
    }

    /// Read `input` (a path, or stdin) as the text the library takes, setting `options.input`
    /// to what it is.
    fn source(&self, input: Option<&PathBuf>, options: &mut LayoutOptions) -> Result<String> {
        Ok(match self.input_kind(input.map(PathBuf::as_path)) {
            InputKind::Helm => {
                let path = input.cloned().context("a Helm chart needs a path")?;
                options.input = InputFormat::Kubernetes;
                Chart {
                    values: self.values.clone(),
                    set: self.set.clone(),
                    dependency_update: self.dependency_update,
                    ..Chart::new(path, &self.release, &self.namespace)
                }
                .render()?
            }
            InputKind::Kubernetes => {
                options.input = InputFormat::Kubernetes;
                read_input(input)?
            }
            InputKind::CloudFormation => {
                options.input = InputFormat::CloudFormation;
                match input {
                    Some(dir) if dir.is_dir() => assembly::read_dir(dir)?,
                    _ => read_input(input)?,
                }
            }
            InputKind::Mermaid => {
                options.input = InputFormat::Mermaid;
                read_input(input)?
            }
            InputKind::D2 | InputKind::Auto => {
                options.input = InputFormat::D2;
                read_input(input)?
            }
        })
    }

    /// Draw `scene` as SVG, PNG or animated PNG and write it out.
    fn write_scene(&self, scene: &Scene, mut options: LayoutOptions) -> Result<()> {
        let icons = self.icon_pack.as_deref().map(IconDir::open).transpose()?;
        let resolve = |name: &str| resolve_icon(icons.as_ref()?, name);
        match self.format {
            OutputFormat::Svg => write_output(
                self.output.as_ref(),
                &render_scene_with_icons(scene, &options, &resolve),
            ),
            OutputFormat::Png => {
                // The still drawing, without the extras that only show while moving.
                options.svg.animations = Some(false);
                let svg = render_scene_frames(scene, &options, &resolve, &[None]);
                let png = Rasterizer::new(self.scale)?.png(&svg.concat())?;
                write_bytes(self.output.as_ref(), &png)
            }
            OutputFormat::Apng => {
                // A whole number of frames, and the loop exactly that long.
                let fps = u32::from(self.fps);
                let loop_tenths = if scene.play_diff && options.svg.animations != Some(false) {
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a few seconds"
                    )]
                    let tenths = (PLAYBACK_SECS * 10.0).round() as u32;
                    tenths
                } else if options.projection == Projection::Switch {
                    48
                } else {
                    LOOP_TENTHS
                };
                let frames = ((fps * loop_tenths + 5) / 10).max(1);
                let loop_secs = f64::from(frames) / f64::from(fps);
                let clocks: Vec<_> = (0..frames)
                    .map(|i| {
                        Some(Clock {
                            at: f64::from(i) / f64::from(fps),
                            loop_secs,
                        })
                    })
                    .collect();
                let svgs = render_scene_frames(scene, &options, &resolve, &clocks);
                let png = Rasterizer::new(self.scale)?.apng(&svgs, self.fps)?;
                write_bytes(self.output.as_ref(), &png)
            }
            OutputFormat::Json => write_output(
                self.output.as_ref(),
                &serde_json::to_string_pretty(&scene.layout)?,
            ),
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
                animations: self.no_animations.then_some(false),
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
        OutputFormat::Json => serde_json::to_string_pretty(&winner)?,
        OutputFormat::Svg | OutputFormat::Png | OutputFormat::Apng => render_svg(&winner, &render),
    })
}

/// Lay out the difference between two versions of a diagram, of Kubernetes manifests, of a Helm
/// chart or of `CloudFormation` templates: what was added (green), removed (red), changed
/// (amber) and moved (purple), in one layout. A summary goes to stderr.
#[derive(Debug, Args)]
pub(crate) struct DiffArgs {
    /// The old version: anything `layout` reads. For a chart in git, check the base branch out
    /// with `git worktree add`.
    old: PathBuf,
    /// The new version, and the options both versions are read and drawn with.
    #[command(flatten)]
    layout: LayoutArgs,
    /// Which drawing to write. All share one layout, so nothing moves between them.
    /// `animation` plays the change on a loop, as SVG or with `--format apng`.
    #[arg(long, value_enum, default_value_t = DiffView::Diff)]
    show: DiffView,
}

/// Run `graphmason diff`.
pub(crate) fn run_diff(args: &DiffArgs) -> Result<()> {
    let layout = &args.layout;
    ensure!(
        layout.input.is_some(),
        "diff needs two inputs: the old version and the new one"
    );
    ensure!(
        layout.candidates.is_none() && layout.write_icon_pack.is_none(),
        "--candidates and --write-icon-pack are for `layout`"
    );
    let mut options = layout.options()?;
    let new = layout.source(layout.input.as_ref(), &mut options)?;
    let input = options.input;
    // The old version is detected on its own path, so read it the same way as the new one.
    let old = layout.source(Some(&args.old), &mut options)?;
    ensure!(
        options.input == input,
        "the two versions are different kinds of input; name one with --input-format"
    );
    let diff = layout_diff(&old, &new, &options)?;
    eprint!("{}", diff.summary());
    let scene = diff.view(args.show);
    if matches!(layout.format, OutputFormat::Json) {
        let json = serde_json::json!({ "layout": scene.layout, "changes": diff.entries });
        return write_output(
            layout.output.as_ref(),
            &serde_json::to_string_pretty(&json)?,
        );
    }
    layout.write_scene(&scene, options)
}

/// Run `graphmason layout`.
pub(crate) fn run(args: &LayoutArgs) -> Result<()> {
    if let (Some(pack), Some(out)) = (&args.icon_pack, &args.write_icon_pack) {
        return write_icon_pack(pack, out);
    }
    let mut options = args.options()?;
    let source = args.source(args.input.as_ref(), &mut options)?;
    if let Some(dir) = &args.candidates {
        ensure!(
            options.layout_profile() == LayoutProfile::Diagram,
            "--candidates needs the flat diagram layout"
        );
        ensure!(
            matches!(args.format, OutputFormat::Svg | OutputFormat::Json),
            "--candidates writes SVG or JSON"
        );
        let text = layout_with_candidates(&source, &options, args.format, dir)?;
        return write_output(args.output.as_ref(), &text);
    }
    if matches!(args.format, OutputFormat::Json) {
        let geometry = layout_geometry(&source, &options)?;
        return write_output(
            args.output.as_ref(),
            &serde_json::to_string_pretty(&geometry)?,
        );
    }
    let scene = layout_scene(&source, &options)?;
    args.write_scene(&scene, options)
}
