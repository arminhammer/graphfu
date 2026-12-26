//! D2 graph layout: the library behind the `graphfu` CLI and the WebAssembly module.
//!
//! Every entry point takes and returns plain strings or serde types, so the same code runs from
//! the command line and from JavaScript. On `wasm32` targets the `wasm` module exports these
//! functions through `wasm-bindgen`.
//!
//! ```
//! use graphfu::{LayoutOptions, layout_svg};
//!
//! let svg = layout_svg("a -> b -> c\n", &LayoutOptions::default())?;
//! assert!(svg.starts_with("<svg") || svg.starts_with("<?xml"));
//! # Ok::<(), graphfu::ClientError>(())
//! ```
//!
//! The layout depends only on the [`LayoutProfile`], never on the view. Lay a diagram out once
//! with [`layout_scene`] and draw the resulting [`Scene`] as often as needed:
//!
//! ```
//! use graphfu::{LayoutOptions, LayoutProfile, Projection, layout_scene, render_scene};
//!
//! let options = LayoutOptions { profile: Some(LayoutProfile::Spatial), ..LayoutOptions::default() };
//! let scene = layout_scene("a -> b -> c\n", &options)?;
//! let iso = render_scene(&scene, &LayoutOptions { projection: Projection::Isometric, ..options });
//! assert!(iso.contains(r#"data-projection="isometric""#));
//! # Ok::<(), graphfu::ClientError>(())
//! ```

use std::backtrace::Backtrace;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use graphfu_engine::layout::RoutingStyle;
use graphfu_engine::svg::motion::play_diff;
pub use graphfu_engine::svg::motion::{Clock, PLAYBACK_SECS};
pub use graphfu_engine::{Change, IsoIcon, PlateSkin};
use graphfu_engine::{
    ContainerSpec, GraphDocument, IsoRenderOptions, LayoutConfig, LayoutEngine as _, LayoutError,
    LayoutResult, NodeShape, NodeSpec, PortfolioEngine, StrategyKind, SvgRenderOptions,
    render_isometric_svg, render_plan_svg, render_svg, render_view_switch_svg,
};
pub use graphfu_iso::KindSpec;
pub use graphfu_iso::Member;
use graphfu_iso::{Registry, SpecError, prepare};
use serde::{Deserialize, Serialize};

pub mod diff;
#[cfg(not(target_arch = "wasm32"))]
pub mod icons;
pub mod input;
#[cfg(target_arch = "wasm32")]
pub mod wasm;

/// A client operation failed.
#[derive(Debug)]
pub struct ClientError {
    kind: Box<ClientErrorKind>,
    captured: Backtrace,
}

/// Which stage of the client failed.
#[derive(Debug)]
enum ClientErrorKind {
    /// The source diagram is not valid syntax.
    Parse(input::d2::D2Error),
    /// Laying out the source diagram failed.
    Layout(LayoutError),
    /// An entry of `iso.kinds` does not describe a kind.
    Kind(SpecError),
    /// Kubernetes manifests could not be read.
    Manifest(input::k8s::ManifestError),
    /// `CloudFormation` templates could not be read.
    Template(input::cfn::TemplateError),
    /// A Mermaid diagram could not be read.
    Mermaid(input::mermaid::MermaidError),
}

impl ClientError {
    fn of(kind: ClientErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    /// The source diagram is not valid syntax.
    #[must_use]
    pub fn is_parse(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Parse(_))
    }

    /// Laying out the source diagram failed.
    #[must_use]
    pub fn is_layout(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Layout(_))
    }

    /// An entry of `iso.kinds` does not describe a kind.
    #[must_use]
    pub fn is_kind(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Kind(_))
    }

    /// Kubernetes manifests could not be read.
    #[must_use]
    pub fn is_manifest(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Manifest(_))
    }

    /// `CloudFormation` templates could not be read.
    #[must_use]
    pub fn is_template(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Template(_))
    }

    /// A Mermaid diagram could not be read.
    #[must_use]
    pub fn is_mermaid(&self) -> bool {
        matches!(*self.kind, ClientErrorKind::Mermaid(_))
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            ClientErrorKind::Parse(source) => source.fmt(f),
            ClientErrorKind::Layout(source) => source.fmt(f),
            ClientErrorKind::Kind(source) => source.fmt(f),
            ClientErrorKind::Manifest(source) => source.fmt(f),
            ClientErrorKind::Template(source) => source.fmt(f),
            ClientErrorKind::Mermaid(source) => source.fmt(f),
        }
    }
}

impl Error for ClientError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match &*self.kind {
            ClientErrorKind::Parse(source) => source,
            ClientErrorKind::Layout(source) => source,
            ClientErrorKind::Kind(source) => source,
            ClientErrorKind::Manifest(source) => source,
            ClientErrorKind::Template(source) => source,
            ClientErrorKind::Mermaid(source) => source,
        })
    }
}

macro_rules! client_from {
    ($($source:ty => $kind:ident),* $(,)?) => {$(
        impl From<$source> for ClientError {
            fn from(source: $source) -> Self {
                Self::of(ClientErrorKind::$kind(source))
            }
        }
    )*};
}

client_from! {
    input::d2::D2Error => Parse,
    LayoutError => Layout,
    SpecError => Kind,
    input::k8s::ManifestError => Manifest,
    input::cfn::TemplateError => Template,
    input::mermaid::MermaidError => Mermaid,
}

/// What the source text is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum InputFormat {
    /// A D2 diagram.
    #[default]
    D2,
    /// Kubernetes manifests: multi-document YAML, such as `helm template` or
    /// `kubectl kustomize` output. Every resource is drawn, with workloads as containers of
    /// their pods' containers and volumes.
    Kubernetes,
    /// `CloudFormation` templates, as JSON or YAML: plain templates and what `cdk synth` writes.
    /// Several are separated by `---` lines (the rest of the line names the stack). Every stack
    /// is a container of its network (VPCs and subnets), its constructs and what belongs
    /// together; permissions, routes and security group rules are the edges they stand for.
    #[serde(rename = "cloudformation")]
    CloudFormation,
    /// A [Mermaid](https://mermaid.js.org) flowchart (`flowchart` or `graph`),
    /// `stateDiagram-v2`, `erDiagram`, `classDiagram` or `architecture-beta` diagram, or a Markdown file whose first ` ```mermaid ` fence holds
    /// one. Subgraphs, composite states and groups are containers, links are edges, and classes, styles and
    /// icons are kept.
    Mermaid,
}

/// How resources are grouped inside their stack ([`InputFormat::CloudFormation`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum StackGrouping {
    /// Only the network and what belongs together group resources.
    Stack,
    /// Also one container per CDK construct that made several resources.
    #[default]
    Construct,
}

/// Options for [`InputFormat::CloudFormation`] sources.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct CloudFormationOptions {
    /// How resources are grouped inside their stack.
    pub grouping: StackGrouping,
}

/// How resources are grouped inside their namespace ([`InputFormat::Kubernetes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Grouping {
    /// All of a namespace's resources side by side.
    Namespace,
    /// One container per `app.kubernetes.io/component` label value; config used by several
    /// components goes into a `shared` container.
    #[default]
    Component,
}

/// Options for [`InputFormat::Kubernetes`] sources.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct KubernetesOptions {
    /// Namespace of resources that do not name one (Helm's release namespace); `default` if
    /// unset.
    pub namespace: Option<String>,
    /// How resources are grouped inside their namespace.
    pub grouping: Grouping,
}

impl From<Grouping> for input::k8s::Grouping {
    fn from(value: Grouping) -> Self {
        match value {
            Grouping::Namespace => Self::Namespace,
            Grouping::Component => Self::Component,
        }
    }
}

impl From<StackGrouping> for input::cfn::Grouping {
    fn from(value: StackGrouping) -> Self {
        match value {
            StackGrouping::Stack => Self::Stack,
            StackGrouping::Construct => Self::Construct,
        }
    }
}

/// Placement strategy selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Strategy {
    /// Race every strategy and keep the best-scoring drawing.
    #[default]
    Auto,
    /// Compound Sugiyama layered orthogonal layout.
    Layered,
    /// Orthogonal tree / hub-star layout.
    OrthoTree,
    /// Aspect-ratio-aware grid packing.
    GridPack,
    /// Stress majorization with overlap removal.
    ConstrainedStress,
    /// Tree peeling around a stress-laid-out core.
    HolaArcol,
}

impl From<Strategy> for StrategyKind {
    fn from(value: Strategy) -> Self {
        match value {
            Strategy::Auto => Self::Auto,
            Strategy::Layered => Self::Layered,
            Strategy::OrthoTree => Self::OrthoTree,
            Strategy::GridPack => Self::GridPack,
            Strategy::ConstrainedStress => Self::ConstrainedStress,
            Strategy::HolaArcol => Self::HolaArcol,
        }
    }
}

/// SVG styling overrides. Unset fields keep the engine defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct SvgOptions {
    /// Background canvas fill color.
    pub background: Option<String>,
    /// Font family for labels.
    pub font_family: Option<String>,
    /// Draw port anchor dots on node borders.
    pub render_ports: Option<bool>,
    /// Corner fillet radius in px for edge bends (`0` = sharp).
    pub edge_corner_radius: Option<f64>,
    /// Draw line hops where edges cross.
    pub edge_hops: Option<bool>,
    /// Animate edges and nodes marked `style.animated` (CSS; off draws them still).
    pub animations: Option<bool>,
}

impl SvgOptions {
    /// These overrides applied to the engine's default render options.
    #[must_use]
    pub fn to_render_options(&self) -> SvgRenderOptions {
        let defaults = SvgRenderOptions::default();
        SvgRenderOptions {
            background: self.background.clone().unwrap_or(defaults.background),
            font_family: self.font_family.clone().unwrap_or(defaults.font_family),
            render_ports: self.render_ports.unwrap_or(defaults.render_ports),
            edge_corner_radius: self
                .edge_corner_radius
                .unwrap_or(defaults.edge_corner_radius),
            edge_hops: self.edge_hops.unwrap_or(defaults.edge_hops),
            edge_hop_radius: defaults.edge_hop_radius,
            frame: None,
            animations: self.animations.unwrap_or(defaults.animations),
            clock: None,
        }
    }
}

/// Options for [`layout_svg`] and [`layout_geometry`]. Unset fields keep the engine defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct LayoutOptions {
    /// What the source text is.
    pub input: InputFormat,
    /// Options for Kubernetes sources.
    pub kubernetes: KubernetesOptions,
    /// Options for `CloudFormation` sources.
    pub cloudformation: CloudFormationOptions,
    /// Placement strategy.
    pub strategy: Strategy,
    /// Target `width / height` aspect ratio.
    pub target_aspect_ratio: Option<f64>,
    /// Allow 45-degree segments on unobstructed edge routes.
    pub octolinear: bool,
    /// SVG styling overrides (ignored by [`layout_geometry`]).
    pub svg: SvgOptions,
    /// Flat 2D drawing or isometric 3D view.
    pub projection: Projection,
    /// Isometric settings (used by the [`Projection::Isometric`] and [`Projection::Plan`] views).
    pub iso: IsoOptions,
    /// Kind of layout to compute. When unset, it follows `projection`: flat drawings get
    /// [`LayoutProfile::Diagram`] and isometric ones [`LayoutProfile::Spatial`].
    pub profile: Option<LayoutProfile>,
}

/// Which layout to compute. Views never change the layout; the profile does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum LayoutProfile {
    /// Classic diagram: nodes are sized to fit their labels.
    Diagram,
    /// Floor plan for 3D views: square footprints, with room around blocks that stand up from
    /// the floor.
    Spatial,
}

/// A laid-out diagram, independent of how it is drawn.
///
/// Compute it once with [`layout_scene`], then draw it in any view with [`render_scene`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Scene {
    /// Profile the layout was computed with.
    pub profile: LayoutProfile,
    /// Node, port and edge geometry.
    pub layout: LayoutResult,
    /// Icons generated for the kinds nodes name (`k8s/pod`, `aws/lambda`, …), by `icon:`
    /// key. They shaped the layout's footprints and take precedence over icon packs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub icons: BTreeMap<String, IsoIcon>,
    /// Style of the diagram as a whole (D2's root `style`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<graphfu_engine::VisualStyle>,
    /// Nodes combined into a host block (the pods on a node's shelves), by source ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, Member>,
    /// How host levels (nodes holding sets) are dressed, by their `icon:` key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plates: BTreeMap<String, PlateSkin>,
    /// Play the change a diff marks, from the old version to the new one, on a loop. Set by
    /// [`diff::DiffView::Animation`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub play_diff: bool,
}

/// How the laid-out diagram is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Projection {
    /// Flat 2D diagram.
    #[default]
    Flat,
    /// 30° isometric view: the layout becomes a floor plan and nodes stand up as blocks.
    Isometric,
    /// Top-down view of the same floor plan the isometric view stands on: blocks are drawn as
    /// their footprints, so switching between the two views moves nothing.
    Plan,
    /// Animated dual-view SVG containing both the isometric and plan projections of the same
    /// floor, tweening the floor matrix and cross-fading blocks into footprint tiles.
    Switch,
}

/// Default footprint side, in px, of a node in isometric mode.
pub const DEFAULT_FOOTPRINT: f64 = 80.0;

/// Isometric rendering settings. Unset fields keep the defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct IsoOptions {
    /// Side length in px of the square footprint given to nodes without an explicit size.
    pub footprint: Option<f64>,
    /// Block height as a fraction of the footprint side.
    pub block_height_ratio: Option<f64>,
    /// Paint soft floor shadows next to plain blocks.
    pub shadows: Option<bool>,
    /// Icon pack manifest; D2 `icon:` values are looked up in it.
    pub icon_pack: Option<IconPack>,
    /// Prefix joined to each icon's `file` to form the image URL (for example
    /// `"/assets/cloud-native-isometric-icons/"`).
    pub icon_base_url: Option<String>,
    /// Generate icons for nodes whose `icon:` names a kind (`k8s/pod`, `aws/lambda`,
    /// `catalog/server/server-cube`, …) and size them from it. Defaults to `true`; used by the
    /// spatial profile only.
    pub generated_icons: Option<bool>,
    /// Kinds to add or override, by `icon:` key (spatial profile only).
    pub kinds: BTreeMap<String, KindSpec>,
}

/// An isometric icon pack manifest, as written by `graphfu layout --write-icon-pack`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct IconPack {
    /// Pack name.
    pub name: String,
    /// Credit line required by the pack's license.
    pub attribution: String,
    /// Icons by key (path inside the pack's `svg/` directory, without extension).
    pub icons: BTreeMap<String, IconEntry>,
}

/// One icon in an [`IconPack`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct IconEntry {
    /// File path relative to the icon pack directory.
    pub file: String,
    /// The SVG's `viewBox` as `[x, y, width, height]`.
    pub view_box: [f64; 4],
    /// Footprint center on the floor, in `viewBox` units.
    pub anchor: [f64; 2],
    /// Distance between the footprint's left and right floor corners, in `viewBox` units.
    pub footprint_width: f64,
}

impl IconPack {
    /// Find the icon for a D2 `icon:` value: an exact key, or else the shortest key ending in
    /// `/<name>` (so `icon: pod` finds `kubernetes/resources/pod`).
    #[must_use]
    pub fn lookup(&self, name: &str) -> Option<(&str, &IconEntry)> {
        lookup_key(&self.icons, name)
    }
}

impl IconEntry {
    /// The renderer's view of this icon, drawn from `href`.
    #[must_use]
    pub fn to_iso_icon(&self, href: String) -> IsoIcon {
        IsoIcon {
            href,
            view_box: self.view_box,
            anchor: self.anchor,
            footprint_width: self.footprint_width,
            ..IsoIcon::default()
        }
    }
}

/// Icon lookup shared by manifests and icon directories: an exact key, or else the shortest key
/// ending in `/<name>`.
pub(crate) fn lookup_key<'a, V>(
    map: &'a BTreeMap<String, V>,
    name: &str,
) -> Option<(&'a str, &'a V)> {
    let name = name.trim();
    if let Some((key, value)) = map.get_key_value(name) {
        return Some((key.as_str(), value));
    }
    let suffix = format!("/{name}");
    map.iter()
        .filter(|(key, _)| key.ends_with(&suffix))
        .min_by_key(|(key, _)| (key.len(), key.as_str()))
        .map(|(key, value)| (key.as_str(), value))
}

impl LayoutOptions {
    /// The explicit `profile`, or the one implied by `projection`.
    #[must_use]
    pub fn layout_profile(&self) -> LayoutProfile {
        self.profile.unwrap_or(match self.projection {
            Projection::Flat => LayoutProfile::Diagram,
            Projection::Isometric | Projection::Plan | Projection::Switch => LayoutProfile::Spatial,
        })
    }

    /// The engine configuration for these options' flat (diagram) layout.
    #[must_use]
    pub fn to_config(&self) -> LayoutConfig {
        let defaults = LayoutConfig::default();
        LayoutConfig {
            routing_style: if self.octolinear {
                RoutingStyle::Octolinear
            } else {
                defaults.routing_style
            },
            strategy: self.strategy.into(),
            target_aspect_ratio: self.target_aspect_ratio.or(defaults.target_aspect_ratio),
            ..self.iso_spacing(defaults)
        }
    }

    /// Standing blocks hide the floor behind them, so isometric layouts need roomier spacing
    /// than flat ones, scaled to the footprint, and must not race tighter spacing variants.
    /// Container titles go on the front edge, so the top header reserve shrinks to padding and
    /// the bottom gains room for the title band and the labels of the blocks just above it.
    fn iso_spacing(&self, defaults: LayoutConfig) -> LayoutConfig {
        // Below a container's last row: 1.5 × padding (60) plus this must hold a block's label
        // (up to four 15px lines, about 65) and the 20px title band under it.
        const ISO_FOOTER: f64 = 30.0;
        if self.layout_profile() != LayoutProfile::Spatial {
            return defaults;
        }
        // Between sibling rows or layers: a standing cube rises ~0.82 × side above the floor
        // (projecting diagonally back by that distance) while the block behind it hangs up to
        // three–four 15px caption lines below its footprint.
        let side = self.iso.footprint.unwrap_or(DEFAULT_FOOTPRINT);
        LayoutConfig {
            node_spacing: defaults.node_spacing.max(side * 1.45),
            layer_spacing: defaults.layer_spacing.max(side * 1.5),
            // A block hides the floor behind it, so a wire between neighbours needs its height.
            pack_channel: defaults.pack_channel.max(side * 1.1),
            container_padding: 40.0,
            container_header_height: 0.0,
            container_footer_height: ISO_FOOTER,
            spacing_scales: vec![1.0],
            ..defaults
        }
    }
}

/// Lay out `source` (D2, or whatever `options.input` says) once, for drawing in any view.
///
/// Only the layout fields of `options` matter: `strategy`, `targetAspectRatio`, `octolinear`,
/// `profile` (or the profile `projection` implies) and `iso.footprint`. With the spatial
/// profile, nodes without an explicit size get a square footprint first.
///
/// # Errors
///
/// Returns [`ClientError::is_parse`] or [`ClientError::is_layout`] if the source cannot be parsed or laid out.
pub fn layout_scene(source: &str, options: &LayoutOptions) -> Result<Scene, ClientError> {
    let flat = options.layout_profile() != LayoutProfile::Spatial;
    let mut scene = if options.input == InputFormat::D2 && flat {
        lay_out_d2(source, options)?
    } else {
        layout_document(parse_source(source, options)?, options)?
    };
    if options.input == InputFormat::D2 {
        scene.frame = input::d2::frame(source)?;
    }
    Ok(scene)
}

/// A D2 diagram in the flat view, where its sequence diagrams are placed as D2 places them.
fn lay_out_d2(source: &str, options: &LayoutOptions) -> Result<Scene, ClientError> {
    Ok(match input::d2::plan(source)? {
        input::d2::Plan::Placed(layout) => Scene {
            play_diff: false,
            profile: options.layout_profile(),
            layout,
            icons: BTreeMap::new(),
            members: BTreeMap::new(),
            plates: BTreeMap::new(),
            frame: None,
        },
        input::d2::Plan::Lay(doc, sequences) => {
            let mut scene = layout_document(*doc, options)?;
            input::d2::splice(&mut scene.layout, sequences);
            scene
        }
    })
}

/// Lay out a parsed document.
pub(crate) fn layout_document(
    mut doc: GraphDocument,
    options: &LayoutOptions,
) -> Result<Scene, ClientError> {
    let profile = options.layout_profile();
    let mut composition = None;
    if profile == LayoutProfile::Spatial {
        let side = options.iso.footprint.unwrap_or(DEFAULT_FOOTPRINT);
        if options.iso.generated_icons.unwrap_or(true) {
            let mut registry = Registry::builtin();
            for (key, spec) in &options.iso.kinds {
                registry.define(key, spec)?;
            }
            let mut composed = prepare(&doc, &registry, side);
            doc = std::mem::take(&mut composed.doc);
            composition = Some(composed);
        }
        square_footprints(&mut doc, side);
    } else {
        clear_elevations(&mut doc);
    }
    let layout = PortfolioEngine.layout(&doc, &options.to_config())?;
    Ok(match composition {
        Some(c) => Scene {
            play_diff: false,
            profile,
            layout,
            icons: c.icons,
            members: c.members,
            plates: c.plates,
            frame: None,
        },
        None => Scene {
            play_diff: false,
            profile,
            layout,
            icons: BTreeMap::new(),
            members: BTreeMap::new(),
            plates: BTreeMap::new(),
            frame: None,
        },
    })
}

/// Parse `source` as `options.input` into the document the engine lays out.
///
/// # Errors
///
/// Returns [`ClientError`] if the source cannot be parsed.
pub fn parse_source(source: &str, options: &LayoutOptions) -> Result<GraphDocument, ClientError> {
    Ok(match options.input {
        InputFormat::D2 => input::d2::d2_to_document(source)?,
        InputFormat::Kubernetes => {
            let k8s = &options.kubernetes;
            let graph = input::k8s::manifests_to_graph(
                source,
                k8s.namespace.as_deref().unwrap_or("default"),
                &input::k8s::GraphOptions {
                    grouping: k8s.grouping.into(),
                },
            )?;
            graph.doc
        }
        InputFormat::CloudFormation => {
            input::cfn::templates_to_graph(
                source,
                &input::cfn::GraphOptions {
                    grouping: options.cloudformation.grouping.into(),
                },
            )?
            .doc
        }
        InputFormat::Mermaid => input::mermaid::mermaid_to_graph(source)?.doc,
    })
}

/// Lay out D2 `source` and return the computed geometry.
///
/// # Errors
///
/// Returns [`ClientError::is_parse`] or [`ClientError::is_layout`] if the source cannot be parsed or laid out.
pub fn layout_geometry(source: &str, options: &LayoutOptions) -> Result<LayoutResult, ClientError> {
    Ok(layout_scene(source, options)?.layout)
}

/// Lay out D2 `source` and render it as SVG text.
///
/// Isometric icons link to `iso.iconBaseUrl` + the icon's file.
///
/// # Errors
///
/// Returns [`ClientError::is_parse`] or [`ClientError::is_layout`] if the source cannot be parsed or laid out.
pub fn layout_svg(source: &str, options: &LayoutOptions) -> Result<String, ClientError> {
    Ok(render_scene(&layout_scene(source, options)?, options))
}

/// Draw a laid-out `scene` in `options.projection`.
///
/// Only the drawing fields of `options` matter: `projection`, `svg` and `iso` (except
/// `iso.footprint`, which shaped the layout). Isometric icons link to `iso.iconBaseUrl` + the
/// icon's file.
#[must_use]
pub fn render_scene(scene: &Scene, options: &LayoutOptions) -> String {
    let base = options.iso.icon_base_url.as_deref().unwrap_or_default();
    let pack = options.iso.icon_pack.as_ref();
    render_scene_with_icons(scene, options, &|name| {
        let (_, entry) = pack?.lookup(name)?;
        Some(entry.to_iso_icon(format!("{base}{}", entry.file)))
    })
}

/// Like [`render_scene`], but `resolve` supplies the icon for each distinct D2 `icon:` value
/// instead of `iso.iconPack`. Returning `None` draws a plain block instead.
#[must_use]
pub fn render_scene_with_icons(
    scene: &Scene,
    options: &LayoutOptions,
    resolve: &dyn Fn(&str) -> Option<IsoIcon>,
) -> String {
    render_scene_frames(scene, options, resolve, &[None])
        .pop()
        .unwrap_or_default()
}

/// Draw a scene at each of several times.
///
/// Like [`render_scene_with_icons`], once for each of `clocks`: `None` draws the live SVG
/// (animated with CSS), and a [`Clock`] the still frame of its moment, with every animation
/// frozen as plain attributes (for rasterizers that ignore CSS). Icons are resolved once.
#[must_use]
pub fn render_scene_frames(
    scene: &Scene,
    options: &LayoutOptions,
    resolve: &dyn Fn(&str) -> Option<IsoIcon>,
    clocks: &[Option<Clock>],
) -> Vec<String> {
    let layout = &scene.layout;
    let defaults = IsoRenderOptions::default();
    let flat = options.projection == Projection::Flat;
    let mut iso = IsoRenderOptions {
        base: options.svg.to_render_options(),
        block_height_ratio: options
            .iso
            .block_height_ratio
            .unwrap_or(defaults.block_height_ratio),
        shadows: options.iso.shadows.unwrap_or(defaults.shadows),
        icons: if flat {
            BTreeMap::new()
        } else {
            resolve_icons(scene, resolve)
        },
        plates: scene.plates.clone(),
    };
    if let Some(frame) = &scene.frame {
        if let Some(fill) = &frame.fill {
            iso.base.background.clone_from(fill);
        }
        iso.base.frame = Some(frame.clone());
    }
    let play = scene.play_diff && iso.base.animations;
    clocks
        .iter()
        .map(|clock| {
            iso.base.clock = *clock;
            let svg = match options.projection {
                Projection::Flat => render_svg(layout, &iso.base),
                Projection::Plan => render_plan_svg(layout, &iso),
                Projection::Isometric => render_isometric_svg(layout, &iso),
                Projection::Switch => render_view_switch_svg(layout, &iso),
            };
            if play { play_diff(&svg, *clock) } else { svg }
        })
        .collect()
}

/// Icons for every distinct `icon:` value used in `scene`: generated ones first, then those
/// `resolve` can place.
fn resolve_icons(
    scene: &Scene,
    resolve: &dyn Fn(&str) -> Option<IsoIcon>,
) -> BTreeMap<String, IsoIcon> {
    let used: BTreeSet<&str> = scene
        .layout
        .nodes
        .iter()
        .filter_map(|n| n.style.icon.as_deref())
        .collect();
    used.into_iter()
        .filter_map(|name| {
            let icon = scene.icons.get(name).cloned().or_else(|| resolve(name))?;
            Some((name.to_owned(), icon))
        })
        .collect()
}

/// Give every block-like leaf node without an explicit size a `side × side` footprint, so it
/// stands on the isometric grid as a square block (labels go on the floor, not inside).
fn square_footprints(doc: &mut GraphDocument, side: f64) {
    const fn fix(node: &mut NodeSpec, side: f64) {
        if matches!(
            node.shape,
            NodeShape::Text | NodeShape::SqlTable | NodeShape::Class
        ) {
            return;
        }
        match (node.width, node.height) {
            (None, None) => {
                node.width = Some(side);
                node.height = Some(side);
            }
            (Some(w), None) => node.height = Some(w),
            (None, Some(h)) => node.width = Some(h),
            (Some(_), Some(_)) => {}
        }
    }
    fn walk(container: &mut ContainerSpec, side: f64) {
        if let Some(grid) = &mut container.grid
            && !grid.flow
            && grid.columns.is_none()
            && grid.rows.is_none()
        {
            grid.gap = grid.gap.max(side * 1.1);
        }
        for node in &mut container.nodes {
            fix(node, side);
        }
        for child in &mut container.containers {
            walk(child, side);
        }
    }
    for node in &mut doc.root_nodes {
        fix(node, side);
    }
    for container in &mut doc.containers {
        walk(container, side);
    }
}

/// Strip 3D plate elevations in flat diagram mode so container bounds reflect 2D frames only.
fn clear_elevations(doc: &mut GraphDocument) {
    fn walk(container: &mut ContainerSpec) {
        container.style.elevation = None;
        for node in &mut container.nodes {
            node.style.elevation = None;
        }
        for child in &mut container.containers {
            walk(child);
        }
    }
    for node in &mut doc.root_nodes {
        node.style.elevation = None;
    }
    for container in &mut doc.containers {
        walk(container);
    }
}

/// Crate version string.
#[must_use]
pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_places_every_node_and_edge() {
        let source = "a -> b\nb -> c\na -> c\n";
        let geometry = layout_geometry(source, &LayoutOptions::default()).unwrap();
        assert_eq!(geometry.nodes.len(), 3);
        assert_eq!(geometry.edges.len(), 3);
        let svg = layout_svg(source, &LayoutOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn options_deserialize_from_camel_case_json() {
        let opts: LayoutOptions = serde_json::from_str(
            r#"{"strategy":"ortho-tree","targetAspectRatio":2.0,"svg":{"edgeHops":false}}"#,
        )
        .unwrap();
        assert_eq!(opts.strategy, Strategy::OrthoTree);
        assert_eq!(opts.target_aspect_ratio, Some(2.0));
        assert_eq!(opts.svg.edge_hops, Some(false));
    }

    fn pack() -> IconPack {
        let entry = |file: &str| IconEntry {
            file: file.to_owned(),
            view_box: [0.0, 0.0, 100.0, 110.0],
            anchor: [50.0, 80.0],
            footprint_width: 100.0,
        };
        IconPack {
            icons: [
                (
                    "kubernetes/resources/pod",
                    "svg/kubernetes/resources/pod.svg",
                ),
                (
                    "kubernetes/resources/v6/pod",
                    "svg/kubernetes/resources/v6/pod.svg",
                ),
                (
                    "kubernetes/resources/svc",
                    "svg/kubernetes/resources/svc.svg",
                ),
            ]
            .into_iter()
            .map(|(k, f)| (k.to_owned(), entry(f)))
            .collect(),
            ..IconPack::default()
        }
    }

    #[test]
    fn icon_lookup_prefers_exact_then_shortest_suffix() {
        let pack = pack();
        assert_eq!(pack.lookup("pod").unwrap().0, "kubernetes/resources/pod");
        assert_eq!(
            pack.lookup("v6/pod").unwrap().0,
            "kubernetes/resources/v6/pod"
        );
        assert_eq!(
            pack.lookup("kubernetes/resources/svc").unwrap().0,
            "kubernetes/resources/svc"
        );
        assert!(pack.lookup("od").is_none());
    }

    #[test]
    fn isometric_mode_squares_footprints_and_links_icons() {
        let options = LayoutOptions {
            projection: Projection::Isometric,
            iso: IsoOptions {
                icon_pack: Some(pack()),
                icon_base_url: Some("/icons/".to_owned()),
                ..IsoOptions::default()
            },
            ..LayoutOptions::default()
        };
        let source =
            "api: { icon: pod }\ndb: { shape: cylinder }\nnote: { shape: text }\napi -> db\n";
        let geometry = layout_geometry(source, &options).unwrap();
        let api = geometry.nodes.iter().find(|n| n.id == "api").unwrap();
        assert!((api.bbox.width - DEFAULT_FOOTPRINT).abs() < 1e-9);
        assert!((api.bbox.height - DEFAULT_FOOTPRINT).abs() < 1e-9);

        let svg = layout_svg(source, &options).unwrap();
        assert!(svg.contains(r#"data-projection="isometric""#));
        assert!(svg.contains(r#"href="/icons/svg/kubernetes/resources/pod.svg""#));
        assert!(svg.contains(r#"<g data-node-id="db">"#));
        // Text nodes are floor labels, not blocks.
        assert!(!svg.contains(r#"<g data-node-id="note">"#));
    }

    #[test]
    fn connected_blocks_keep_a_visible_wire_between_them() {
        let options = LayoutOptions {
            projection: Projection::Isometric,
            ..LayoutOptions::default()
        };
        let source = include_str!("../../../docs/gallery/k8s-cluster.d2");
        let geometry = layout_geometry(source, &options).unwrap();
        for edge in &geometry.edges {
            // A container's wire starts at its wall, with nothing standing in front.
            let ids = [&edge.source.node_id, &edge.target.node_id];
            if geometry
                .nodes
                .iter()
                .any(|n| n.is_container && ids.contains(&&n.id))
            {
                continue;
            }
            let length: f64 = edge
                .polyline
                .windows(2)
                .filter_map(|w| Some((w.first()?, w.get(1)?)))
                .map(|(a, b)| (a.x - b.x).abs() + (a.y - b.y).abs())
                .sum();
            // A shorter wire hides behind the standing block in front of it.
            assert!(length >= DEFAULT_FOOTPRINT, "{}: {length}", edge.id);
        }
    }

    fn isometric(source: &str) -> LayoutResult {
        let options = LayoutOptions {
            projection: Projection::Isometric,
            ..LayoutOptions::default()
        };
        layout_geometry(source, &options).unwrap()
    }

    #[test]
    fn a_dangling_block_is_level_with_its_edge() {
        let geometry = isometric(include_str!("../../../docs/gallery/aws.d2"));
        for target in ["table", "bucket"] {
            let edge = geometry.edges.iter().find(|e| e.target.node_id == target);
            let points = &edge.unwrap().polyline;
            assert_eq!(points.len(), 2, "{target}: {points:?}");
        }
    }

    #[test]
    fn an_edge_onto_a_plate_does_not_point_at_a_block() {
        let geometry = isometric(include_str!("../../../docs/gallery/k8s-cluster.d2"));
        let edge = geometry
            .edges
            .iter()
            .find(|e| e.source.node_id == "cluster.svc" && e.target.node_id == "cluster.node-3");
        let end = edge.unwrap().polyline.last().copied().unwrap();
        let data = geometry
            .nodes
            .iter()
            .find(|n| n.id == "cluster.node-3.data");
        let data = data.unwrap().bbox;
        assert!(
            end.x < data.x - 16.0 || end.x > data.right() + 16.0,
            "{end:?} {data:?}"
        );
    }

    #[test]
    fn manifest_json_deserializes() {
        let pack: IconPack = serde_json::from_str(
            r#"{"name":"p","icons":{"a/b":{"file":"svg/a/b.svg","viewBox":[0,0,10,12],"anchor":[5,9],"footprintWidth":10}}}"#,
        )
        .unwrap();
        assert_eq!(pack.icons["a/b"].footprint_width, 10.0);
    }

    #[test]
    fn the_profile_decides_the_layout_and_the_view_does_not() {
        let source = "a -> b\nb -> c\ngroup: { d; e }\nc -> group.d\n";
        let flat = LayoutOptions::default();
        let iso = LayoutOptions {
            projection: Projection::Isometric,
            ..LayoutOptions::default()
        };
        assert_eq!(flat.layout_profile(), LayoutProfile::Diagram);
        assert_eq!(iso.layout_profile(), LayoutProfile::Spatial);

        // An explicit profile overrides the one the projection implies.
        let spatial_flat = LayoutOptions {
            profile: Some(LayoutProfile::Spatial),
            ..flat.clone()
        };
        let a = layout_scene(source, &iso).unwrap();
        let b = layout_scene(source, &spatial_flat).unwrap();
        assert_eq!(a, b);
        assert_ne!(a.layout, layout_scene(source, &flat).unwrap().layout);

        // Rendering one scene in several views reuses its layout unchanged.
        assert_eq!(render_scene(&a, &iso), layout_svg(source, &iso).unwrap());
        assert_eq!(
            render_scene(&layout_scene(source, &flat).unwrap(), &flat),
            layout_svg(source, &flat).unwrap()
        );
        assert!(render_scene(&a, &flat).contains("<svg"));
    }

    #[test]
    fn isometric_and_plan_views_draw_one_scene() {
        let source = "a -> b\nb -> c\ngroup: { d; e }\nc -> group.d\nd2: { shape: cylinder }\n";
        let iso = LayoutOptions {
            projection: Projection::Isometric,
            ..LayoutOptions::default()
        };
        let plan = LayoutOptions {
            projection: Projection::Plan,
            ..LayoutOptions::default()
        };
        assert_eq!(plan.layout_profile(), LayoutProfile::Spatial);
        let scene = layout_scene(source, &iso).unwrap();
        assert_eq!(scene, layout_scene(source, &plan).unwrap());
        let top = render_scene(&scene, &plan);
        assert!(top.contains(r#"data-projection="plan""#));
        // Every node's footprint is drawn exactly where the layout put it.
        for node in scene.layout.nodes.iter().filter(|n| !n.is_container) {
            let b = node.bbox;
            let corner = format!("M {:.2} {:.2} L {:.2} {:.2}", b.x, b.y, b.right(), b.y);
            assert!(
                node.shape != NodeShape::Rectangle || top.contains(&corner),
                "{}",
                node.id
            );
        }
        assert_eq!(top, layout_svg(source, &plan).unwrap());
    }

    #[test]
    fn kinds_get_generated_icons_and_footprints_in_both_views() {
        let source = "web: { icon: k8s/pod }\nnode: { icon: k8s/node }\ncm: { icon: k8s/configmap }\nsvc: { icon: kubernetes/resources/svc }\nweb -> cm\nsvc -> web\n";
        let mut options = LayoutOptions {
            projection: Projection::Isometric,
            iso: IsoOptions {
                icon_pack: Some(pack()),
                icon_base_url: Some("/icons/".to_owned()),
                ..IsoOptions::default()
            },
            ..LayoutOptions::default()
        };
        let scene = layout_scene(source, &options).unwrap();
        let keys: Vec<_> = scene.icons.keys().map(String::as_str).collect();
        // A node with nothing on it is a block of its own, with its name on the chassis.
        assert_eq!(keys, ["compose:node", "k8s/configmap", "k8s/pod"]);
        let size = |scene: &Scene, id: &str| {
            let node = scene.layout.nodes.iter().find(|n| n.id == id).unwrap();
            (node.bbox.width, node.bbox.height)
        };
        // Pods stand at three quarters of a module; a host chassis spans a whole shelf.
        assert_eq!(size(&scene, "web"), (60.0, 60.0));
        assert_eq!(size(&scene, "svc"), (80.0, 80.0));
        assert!(size(&scene, "node").0 > 270.0);

        let iso = render_scene(&scene, &options);
        assert!(iso.contains(r#"<title id="gl-k1-title">pod"#));
        // Keys that name no kind still come from the icon pack.
        assert!(iso.contains(r#"href="/icons/svg/kubernetes/resources/svc.svg""#));
        options.projection = Projection::Plan;
        let top = render_scene(&scene, &options);
        assert!(top.contains(r#"<title id="gl-k1-plan-title">pod"#));

        options.iso.generated_icons = Some(false);
        let plain = layout_scene(source, &options).unwrap();
        assert!(plain.icons.is_empty());
        assert_eq!(size(&plain, "web"), (80.0, 80.0));
    }

    #[test]
    fn kinds_can_be_added_and_bad_ones_are_reported() {
        let mut options: LayoutOptions = serde_json::from_str(
            r#"{"projection":"plan","iso":{"kinds":{"my/worker":{"like":"k8s/pod","color":"grape"}}}}"#,
        )
        .unwrap();
        let scene = layout_scene("w: { icon: my/worker }", &options).unwrap();
        assert!(scene.icons.contains_key("my/worker"));
        options.iso.kinds.insert(
            "bad".to_owned(),
            KindSpec {
                role: Some("boss".to_owned()),
                ..KindSpec::default()
            },
        );
        let error = layout_scene("w", &options).unwrap_err();
        assert!(error.is_kind(), "{error}");
    }

    #[test]
    fn scenes_are_deterministic_and_round_trip_through_json() {
        let source = "a -> b\nb -> c\na -> c\nx: { y -> z }\nc -> x.y\np: { icon: k8s/pod }\na -> p\nh: { icon: k8s/node; q: { icon: k8s/pod }; r: { icon: k8s/pod } }\np -> h\n";
        for profile in [LayoutProfile::Diagram, LayoutProfile::Spatial] {
            let options = LayoutOptions {
                profile: Some(profile),
                ..LayoutOptions::default()
            };
            let scene = layout_scene(source, &options).unwrap();
            assert_eq!(scene, layout_scene(source, &options).unwrap());
            let json = serde_json::to_string(&scene).unwrap();
            let back: Scene = serde_json::from_str(&json).unwrap();
            assert_eq!(back, scene);
            if profile == LayoutProfile::Spatial {
                assert_eq!(scene.members["h.r"].slot, Some(1));
                assert!(scene.layout.edges.iter().any(|e| e.target.node_id == "h"));
            }
        }
    }

    #[test]
    fn mermaid_flowcharts_are_laid_out() {
        let options = LayoutOptions {
            input: InputFormat::Mermaid,
            ..LayoutOptions::default()
        };
        let source = "flowchart LR\n  subgraph s [Group]\n    a --> b\n  end\n  b --> c{ok?}\n";
        let result = layout_geometry(source, &options).expect("layout");
        assert_eq!(result.nodes.iter().filter(|n| !n.is_container).count(), 3);
        assert_eq!(result.edges.len(), 2);
        assert!(
            layout_geometry("sequenceDiagram\n  A->>B: hi\n", &options)
                .is_err_and(|e| e.is_mermaid())
        );
    }

    #[test]
    fn every_architecture_icon_is_a_known_kind() {
        use input::mermaid::architecture::icon;
        let registry = Registry::builtin();
        for name in [
            "server",
            "database",
            "disk",
            "cloud",
            "internet",
            "logos:aws-lambda",
            "aws:s3",
            "logos:aws-elb",
            "aws:ecs",
            "cncf:argo",
            "k8s:pod",
        ] {
            let (_, key) = icon(Some(name));
            let key = key.expect("every icon names a kind");
            assert!(
                registry.kind(&key).is_some(),
                "{name} -> {key} is not a kind"
            );
        }
    }

    #[test]
    fn architecture_diagrams_are_laid_out() {
        let options = LayoutOptions {
            input: InputFormat::Mermaid,
            ..LayoutOptions::default()
        };
        let source = "architecture-beta\n  group g(cloud)[G]\n  service a(server)[A] in g\n  service b(database)[B]\n  a:R --> L:b\n";
        let result = layout_geometry(source, &options).expect("layout");
        assert_eq!(result.nodes.iter().filter(|n| !n.is_container).count(), 2);
        assert_eq!(result.edges.len(), 1);
    }

    #[test]
    fn state_diagrams_are_laid_out() {
        let options = LayoutOptions {
            input: InputFormat::Mermaid,
            ..LayoutOptions::default()
        };
        let source =
            "stateDiagram-v2\n  [*] --> A\n  state A {\n    [*] --> b\n  }\n  A --> [*] : done\n";
        let result = layout_geometry(source, &options).expect("layout");
        assert_eq!(result.nodes.iter().filter(|n| !n.is_container).count(), 4);
        assert_eq!(result.edges.len(), 3);
    }

    #[test]
    fn er_diagrams_are_laid_out() {
        let options = LayoutOptions {
            input: InputFormat::Mermaid,
            ..LayoutOptions::default()
        };
        let source = "erDiagram\n  A ||--o{ B : has\n  A {\n    int id PK\n  }\n";
        let result = layout_geometry(source, &options).expect("layout");
        assert_eq!(result.nodes.iter().filter(|n| !n.is_container).count(), 2);
        assert_eq!(result.edges.len(), 1);
    }

    #[test]
    fn class_diagrams_are_laid_out_with_their_heads() {
        let options = LayoutOptions {
            input: InputFormat::Mermaid,
            ..LayoutOptions::default()
        };
        let source =
            "classDiagram\n  class A {\n    +x int\n    +f() void\n  }\n  A <|-- B\n  B *-- C\n";
        let svg = layout_svg(source, &options).expect("layout");
        // One marker per kind of head: the hollow triangle and the filled diamond.
        assert_eq!(svg.matches("<marker").count(), 2, "{svg}");
        let result = layout_geometry(source, &options).expect("layout");
        assert_eq!(result.nodes.iter().filter(|n| !n.is_container).count(), 3);
        assert_eq!(result.edges.len(), 2);
    }

    #[test]
    fn parse_errors_surface() {
        assert!(layout_svg("a -> {", &LayoutOptions::default()).is_err());
    }

    #[test]
    fn switch_projection_implies_spatial_and_renders() {
        let opts: LayoutOptions = serde_json::from_str(r#"{"projection":"switch"}"#).unwrap();
        assert_eq!(opts.projection, Projection::Switch);
        assert_eq!(opts.layout_profile(), LayoutProfile::Spatial);
        let svg = layout_svg("a -> b\n", &opts).unwrap();
        assert!(svg.contains(r#"data-projection="switch""#));
        assert!(svg.contains(r#"data-view="auto""#));
    }
}
