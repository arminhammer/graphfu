//! Pure-Rust multi-strategy orthogonal and compound graph layout engine.
//!
//! ```
//! use graphfu_engine::{
//!     LayoutConfig, LayoutEngine, PortfolioEngine, SourceFormat, SvgRenderOptions,
//!     parse_graph, render_svg,
//! };
//!
//! let doc = parse_graph(SourceFormat::D2, "a -> b -> c\n")?;
//! let layout = PortfolioEngine.layout(&doc, &LayoutConfig::default())?;
//! let svg = render_svg(&layout, &SvgRenderOptions::default());
//! assert!(svg.contains("data-layout-engine=\"graphfu-engine\""));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

/// Compiles the README's example as a doc test.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

pub mod error;
pub mod format;
pub mod hops;
pub mod ir;
pub mod layout;
pub mod num;
pub mod svg;

pub use crate::error::{LayoutError, ParseError};
pub use crate::format::{GraphParser, SourceFormat, parse_graph};
pub use crate::ir::{
    Change, ContainerSpec, EdgeMarker, EdgeSpec, EdgeVisualStyle, EndpointRef, FlowDirection,
    GraphDocument, GridSpec, NodeShape, NodeSpec, PinnedPosition, Point, PortSide, PortSpec, Rect,
    VisualStyle,
};
pub use crate::layout::stable::{PlacedNode, Placement};
pub use crate::layout::{
    EdgeLayout, LayoutConfig, LayoutEngine, LayoutResult, NodeLayout, PortLayout, PortfolioEngine,
    RoutingStyle, StrategyKind,
};
pub use crate::svg::iso::{
    IconMember, IsoIcon, IsoRenderOptions, PlateSkin, render_isometric_svg, render_plan_svg,
    render_view_switch_svg,
};
pub use crate::svg::{CLASS_DIVIDER, SvgRenderOptions, render_svg};
