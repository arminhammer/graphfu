#![warn(missing_docs)]
//! Graph layout client shared by the native `graph-layout-client` CLI and the WebAssembly module.
//!
//! Every entry point takes and returns plain strings or serde types, so the same code runs from
//! the command line and from JavaScript. On `wasm32` targets the [`wasm`] module exports these
//! functions through `wasm-bindgen`.
//!
//! ```
//! use graph_layout_client::{LayoutOptions, layout_svg};
//!
//! let svg = layout_svg("a -> b -> c\n", &LayoutOptions::default())?;
//! assert!(svg.starts_with("<svg") || svg.starts_with("<?xml"));
//! # Ok::<(), graph_layout_client::ClientError>(())
//! ```

use graph_layout_engine::layout::RoutingStyle;
use graph_layout_engine::{
    LayoutConfig, LayoutEngine as _, LayoutError, LayoutResult, PortfolioEngine, SourceFormat,
    StrategyKind, SvgRenderOptions, parse_graph, render_svg,
};
use serde::{Deserialize, Serialize};

#[cfg(target_arch = "wasm32")]
pub mod wasm;

/// Errors returned by client operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    /// Parsing or laying out the source diagram failed.
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

/// Placement strategy selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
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
}

impl SvgOptions {
    fn to_render_options(&self) -> SvgRenderOptions {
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
        }
    }
}

/// Options for [`layout_svg`] and [`layout_geometry`]. Unset fields keep the engine defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayoutOptions {
    /// Placement strategy.
    pub strategy: Strategy,
    /// Target `width / height` aspect ratio.
    pub target_aspect_ratio: Option<f64>,
    /// Allow 45-degree segments on unobstructed edge routes.
    pub octolinear: bool,
    /// SVG styling overrides (ignored by [`layout_geometry`]).
    pub svg: SvgOptions,
}

impl LayoutOptions {
    fn to_config(&self) -> LayoutConfig {
        let defaults = LayoutConfig::default();
        LayoutConfig {
            routing_style: if self.octolinear {
                RoutingStyle::Octolinear
            } else {
                defaults.routing_style
            },
            strategy: self.strategy.into(),
            target_aspect_ratio: self.target_aspect_ratio.or(defaults.target_aspect_ratio),
            ..defaults
        }
    }
}

/// Lay out D2 `source` and return the computed geometry.
///
/// # Errors
///
/// Returns [`ClientError::Layout`] if the source cannot be parsed or laid out.
pub fn layout_geometry(source: &str, options: &LayoutOptions) -> Result<LayoutResult, ClientError> {
    let doc = parse_graph(SourceFormat::D2, source)?;
    Ok(PortfolioEngine.layout(&doc, &options.to_config())?)
}

/// Lay out D2 `source` and render it as SVG text.
///
/// # Errors
///
/// Returns [`ClientError::Layout`] if the source cannot be parsed or laid out.
pub fn layout_svg(source: &str, options: &LayoutOptions) -> Result<String, ClientError> {
    let layout = layout_geometry(source, options)?;
    Ok(render_svg(&layout, &options.svg.to_render_options()))
}

/// Crate version string.
#[must_use]
pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions")]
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

    #[test]
    fn parse_errors_surface() {
        assert!(layout_svg("a -> {", &LayoutOptions::default()).is_err());
    }
}
