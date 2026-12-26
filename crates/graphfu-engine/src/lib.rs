//! Pure-Rust multi-strategy orthogonal and compound graph layout engine.
//!
//! ```
//! use graphfu_engine::{
//!     EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, LayoutConfig, LayoutEngine, NodeShape,
//!     NodeSpec, PortfolioEngine, SvgRenderOptions, VisualStyle, render_svg,
//! };
//!
//! let node = |id: &str| NodeSpec {
//!     id: id.to_owned(),
//!     label: id.to_owned(),
//!     shape: NodeShape::Rectangle,
//!     width: None,
//!     height: None,
//!     near: None,
//!     pinned: None,
//!     ports: Vec::new(),
//!     detail_lines: Vec::new(),
//!     style: VisualStyle::default(),
//! };
//! let edge = |source: &str, target: &str| EdgeSpec {
//!     id: format!("{source}->{target}"),
//!     source: EndpointRef::node(source),
//!     target: EndpointRef::node(target),
//!     label: None,
//!     directed: true,
//!     bidirectional: false,
//!     style: EdgeVisualStyle::default(),
//! };
//! let doc = GraphDocument {
//!     root_nodes: vec![node("a"), node("b"), node("c")],
//!     edges: vec![edge("a", "b"), edge("b", "c")],
//!     ..GraphDocument::default()
//! };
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
pub mod hops;
pub mod ir;
pub mod layout;
pub mod num;
pub mod svg;

pub use crate::error::LayoutError;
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
