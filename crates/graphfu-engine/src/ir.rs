//! Format-agnostic compound graph intermediate representation (IR).

use crate::num::Portable;
use serde::{Deserialize, Serialize};

/// Two-dimensional point in CSS / diagram coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

impl Point {
    /// Construct a point from `x` and `y` coordinates.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Compute Euclidean distance to another point.
    #[must_use]
    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).det_hypot(self.y - other.y)
    }

    /// Compute Manhattan ($`L_1`$) distance to another point.
    #[must_use]
    pub fn manhattan(self, other: Self) -> f64 {
        (self.x - other.x).abs() + (self.y - other.y).abs()
    }
}

/// Axis-aligned bounding box in diagram coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Rect {
    /// Top-left X coordinate.
    pub x: f64,
    /// Top-left Y coordinate.
    pub y: f64,
    /// Horizontal extent.
    pub width: f64,
    /// Vertical extent.
    pub height: f64,
}

impl Rect {
    /// Construct a rectangle with non-negative dimensions.
    #[must_use]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width: if width < 0.0 { 0.0 } else { width },
            height: if height < 0.0 { 0.0 } else { height },
        }
    }

    /// Rightmost X coordinate.
    #[must_use]
    pub const fn right(self) -> f64 {
        self.x + self.width
    }

    /// Bottommost Y coordinate.
    #[must_use]
    pub const fn bottom(self) -> f64 {
        self.y + self.height
    }

    /// Center point of the rectangle.
    #[must_use]
    pub const fn center(self) -> Point {
        Point::new(self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    /// Area of the rectangle.
    #[must_use]
    pub const fn area(self) -> f64 {
        self.width * self.height
    }

    /// Return `true` when two rectangles overlap with positive area after margin `pad`.
    #[must_use]
    pub fn overlaps_with_margin(self, other: Self, pad: f64) -> bool {
        self.x - pad < other.right()
            && other.x - pad < self.right()
            && self.y - pad < other.bottom()
            && other.y - pad < self.bottom()
    }

    /// Return a copy enlarged on all four sides by `margin`.
    #[must_use]
    pub const fn expand(self, margin: f64) -> Self {
        Self::new(
            self.x - margin,
            self.y - margin,
            self.width + 2.0 * margin,
            self.height + 2.0 * margin,
        )
    }

    /// Return the smallest axis-aligned rectangle enclosing `self` and `other`.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = self.right().max(other.right());
        let max_y = self.bottom().max(other.bottom());
        Self::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }
}

/// Primary layout flow direction within a graph or container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_enums,
    reason = "sibling crates match every variant"
)]
pub enum FlowDirection {
    /// Top to bottom flow.
    #[default]
    Down,
    /// Left to right flow.
    Right,
    /// Bottom to top flow.
    Up,
    /// Right to left flow.
    Left,
}

impl FlowDirection {
    /// Parse a D2/Graphviz direction keyword (`down`, `right`, `up`, `left`, `tb`, `lr`, `bt`, `rl`).
    #[must_use]
    pub fn from_keyword(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "down" | "tb" | "td" => Some(Self::Down),
            "right" | "lr" => Some(Self::Right),
            "up" | "bt" => Some(Self::Up),
            "left" | "rl" => Some(Self::Left),
            _ => None,
        }
    }
}

/// Geometric shape of a graph node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NodeShape {
    /// Axis-aligned sharp rectangle.
    #[default]
    Rectangle,
    /// Rectangle with rounded corners.
    Rounded,
    /// Square shape.
    Square,
    /// Circle shape.
    Circle,
    /// Ellipse / oval shape.
    Oval,
    /// Diamond decision node.
    Diamond,
    /// Regular hexagon.
    Hexagon,
    /// Database / storage cylinder.
    Cylinder,
    /// Message / job queue shape.
    Queue,
    /// UML / package box.
    Package,
    /// Process step chevron/box.
    Step,
    /// Callout box.
    Callout,
    /// Stored data / tape cylinder.
    StoredData,
    /// Actor / person silhouette.
    Person,
    /// Cloud node.
    Cloud,
    /// Document / page node.
    Document,
    /// Input/output parallelogram.
    Parallelogram,
    /// Unboxed text label / note.
    Text,
    /// Relational database table with typed columns and ports.
    SqlTable,
    /// OOP/UML class box with fields and methods.
    Class,
    /// The icon itself, with the label under it (D2 `shape: image`).
    Image,
}

impl NodeShape {
    /// Parse a D2 shape name (accepting both hyphen and underscore forms).
    #[must_use]
    pub fn from_d2_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rounded" => Self::Rounded,
            "square" => Self::Square,
            "circle" => Self::Circle,
            "oval" | "ellipse" => Self::Oval,
            "diamond" => Self::Diamond,
            "hexagon" => Self::Hexagon,
            "cylinder" | "database" => Self::Cylinder,
            "queue" => Self::Queue,
            "package" => Self::Package,
            "step" => Self::Step,
            "callout" => Self::Callout,
            "stored_data" | "stored-data" => Self::StoredData,
            "person" => Self::Person,
            "cloud" => Self::Cloud,
            "document" | "page" => Self::Document,
            "parallelogram" => Self::Parallelogram,
            "text" | "markdown" | "code" => Self::Text,
            "sql_table" | "sql-table" => Self::SqlTable,
            "image" => Self::Image,
            "class" => Self::Class,
            _ => Self::Rectangle,
        }
    }
}

/// Perimeter side of a node where an explicit port attaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum PortSide {
    /// Top horizontal border.
    Top,
    /// Bottom horizontal border.
    Bottom,
    /// Left vertical border.
    #[default]
    Left,
    /// Right vertical border.
    Right,
}

/// Explicit connection port declared on a node (for example a SQL column or interface pin).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct PortSpec {
    /// Port identifier relative to its owner node.
    pub id: String,
    /// Display label rendered next to or inside the port row.
    pub label: String,
    /// Preferred border side.
    pub side: PortSide,
    /// Declaration order used to space multiple ports along the same side or row.
    pub order: usize,
}

/// Pinned relative coordinates specified by a source diagram (`top` / `left`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct PinnedPosition {
    /// Pinned X offset relative to the parent coordinate frame.
    pub left: Option<f64>,
    /// Pinned Y offset relative to the parent coordinate frame.
    pub top: Option<f64>,
}

/// Grid container layout hints.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct GridSpec {
    /// Fixed column count if constrained.
    pub columns: Option<usize>,
    /// Fixed row count if constrained.
    pub rows: Option<usize>,
    /// Inter-cell gutter spacing in pixels.
    pub gap: f64,
    /// Cells follow the flow direction, so edges tend to point along it. When `false`, cells
    /// are placed by closeness alone and the most connected item goes in the middle.
    #[serde(default = "flows")]
    pub flow: bool,
}

const fn flows() -> bool {
    true
}

impl Default for GridSpec {
    fn default() -> Self {
        Self {
            columns: None,
            rows: None,
            gap: 24.0,
            flow: true,
        }
    }
}

/// What happened to an element between the two graphs of a diff. Layout ignores it; the
/// renderers mark it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Change {
    /// Only in the new graph.
    Added,
    /// Only in the old graph.
    Removed,
    /// In both, with different content.
    Changed,
    /// In both with the same content, in another container.
    Moved,
    /// In both, the same.
    Unchanged,
    /// Not part of the version being drawn: hidden, but its room is kept.
    Absent,
    /// Part of the version being drawn, unmarked.
    Present,
}

/// Visual styling properties for a node or container.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent D2 style flags, not a state machine"
)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct VisualStyle {
    /// Fill CSS color.
    pub fill: Option<String>,
    /// Stroke CSS color.
    pub stroke: Option<String>,
    /// Label text color.
    pub font_color: Option<String>,
    /// Border stroke width in pixels.
    pub stroke_width: Option<f64>,
    /// Dashed border pattern length.
    pub stroke_dash: Option<f64>,
    /// Corner rounding radius in pixels.
    pub border_radius: Option<f64>,
    /// Label font size in pixels.
    pub font_size: Option<f64>,
    /// Opacity in `[0.0, 1.0]`.
    pub opacity: Option<f64>,
    /// Bold label weight.
    pub bold: bool,
    /// Italic label style.
    pub italic: bool,
    /// Render double border outline.
    pub double_border: bool,
    /// Cast a drop shadow (D2 `style.shadow`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    /// Draw as a stack of the same shape (D2 `style.multiple`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiple: bool,
    /// Icon reference (D2 `icon:`): a URL, or a key into an isometric icon pack.
    #[serde(default)]
    pub icon: Option<String>,
    /// Render as a raised block in isometric projection (D2 `style.3d`).
    #[serde(default)]
    pub three_d: bool,
    /// Block height in px for isometric projection (D2 `style.elevation`); overrides the default.
    #[serde(default)]
    pub elevation: Option<f64>,
    /// The node is live (D2 `style.animated`): its status lights blink, or, when it has none,
    /// it pulses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
    /// Status light colors (D2 `style.led`). The first lights the node's status lights; an
    /// animated node with several cycles through them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub led: Vec<String>,
    /// What happened to it, in a diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
}

/// The shape of an edge's arrowhead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum EdgeMarker {
    /// A filled triangle.
    #[default]
    Arrow,
    /// Two strokes in a V: an association or dependency.
    Open,
    /// A hollow triangle: inheritance and realization.
    Triangle,
    /// A hollow diamond: aggregation.
    Diamond,
    /// A filled diamond: composition.
    DiamondFilled,
    /// A hollow circle: a lollipop, an interface provided.
    Circle,
    /// A filled circle.
    CircleFilled,
    /// A hollow square.
    Box,
    /// A filled square.
    BoxFilled,
    /// An X across the line.
    Cross,
    /// Crow's foot notation: zero or one.
    One,
    /// Crow's foot notation: exactly one.
    OneRequired,
    /// Crow's foot notation: zero or more.
    Many,
    /// Crow's foot notation: one or more.
    ManyRequired,
    /// No mark, on an end that would otherwise carry one.
    Unmarked,
}

impl EdgeMarker {
    /// Whether this is the default filled arrowhead.
    #[must_use]
    pub const fn is_arrow(&self) -> bool {
        matches!(self, Self::Arrow)
    }
}

/// Visual styling properties for an edge.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct EdgeVisualStyle {
    /// Shape of the arrowheads, where the edge has them.
    #[serde(default, skip_serializing_if = "EdgeMarker::is_arrow")]
    pub head: EdgeMarker,
    /// Shape of the source end's arrowhead, where it differs from `head`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<EdgeMarker>,
    /// Text beside the target end, such as a multiplicity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_label: Option<String>,
    /// Text beside the source end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_label: Option<String>,
    /// A guide line, such as a sequence diagram's lifeline: others cross it without a hop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lifeline: bool,
    /// Stroke CSS color.
    pub stroke: Option<String>,
    /// Edge label color.
    pub font_color: Option<String>,
    /// Color of a plate behind the edge label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_fill: Option<String>,
    /// Stroke width in pixels.
    pub stroke_width: Option<f64>,
    /// Dash length if dashed.
    pub stroke_dash: Option<f64>,
    /// Whether the source marks this edge as animated.
    pub animated: bool,
    /// What happened to it, in a diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
}

/// Leaf graph node specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct NodeSpec {
    /// Globally unique hierarchical path identifier (for example `api.gateway`).
    pub id: String,
    /// Human-readable display label.
    pub label: String,
    /// Node geometry shape.
    pub shape: NodeShape,
    /// Explicit width override in pixels.
    pub width: Option<f64>,
    /// Explicit height override in pixels.
    pub height: Option<f64>,
    /// Optional positioned placement anchor keyword (`top-center`, `bottom-center`, etc.).
    pub near: Option<String>,
    /// Optional pinned coordinates (`top` / `left`).
    pub pinned: Option<PinnedPosition>,
    /// Explicit ports owned by this node.
    pub ports: Vec<PortSpec>,
    /// Additional structured lines (SQL columns, UML class members).
    pub detail_lines: Vec<String>,
    /// Node visual styling hints.
    pub style: VisualStyle,
}

/// Hierarchical container grouping child nodes and nested sub-containers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct ContainerSpec {
    /// Globally unique hierarchical path identifier.
    pub id: String,
    /// Container title label.
    pub label: String,
    /// Optional local flow direction override.
    pub direction: Option<FlowDirection>,
    /// Optional grid layout hints (`grid-columns`, `grid-rows`, `grid-gap`).
    pub grid: Option<GridSpec>,
    /// Optional positioned placement anchor keyword (`top-center`, `bottom-center`, etc.).
    pub near: Option<String>,
    /// Optional pinned coordinates (`top` / `left`).
    pub pinned: Option<PinnedPosition>,
    /// Container visual styling hints.
    pub style: VisualStyle,
    /// Direct child leaf nodes.
    pub nodes: Vec<NodeSpec>,
    /// Nested child containers.
    pub containers: Vec<Self>,
}

/// Reference to an edge endpoint node and optional port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct EndpointRef {
    /// Hierarchical ID of the endpoint node or container.
    pub node_id: String,
    /// Optional port identifier on that node.
    pub port_id: Option<String>,
}

impl EndpointRef {
    /// Reference a node or container directly without a port.
    #[must_use]
    pub fn node(node_id: impl Into<String>) -> Self {
        Self {
            node_id: node_id.into(),
            port_id: None,
        }
    }

    /// Reference a specific port on a node.
    #[must_use]
    pub fn port(node_id: impl Into<String>, port_id: impl Into<String>) -> Self {
        Self {
            node_id: node_id.into(),
            port_id: Some(port_id.into()),
        }
    }
}

/// Edge specification connecting two hierarchical endpoints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct EdgeSpec {
    /// Unique edge identifier within the document.
    pub id: String,
    /// Logical source endpoint (normalized so directed edges point `source -> target`).
    pub source: EndpointRef,
    /// Logical target endpoint.
    pub target: EndpointRef,
    /// Optional edge label.
    pub label: Option<String>,
    /// True if the edge has directional flow semantics (`->` or `<-`).
    pub directed: bool,
    /// True if the edge carries arrowheads on both ends (`<->`).
    pub bidirectional: bool,
    /// Edge visual styling hints.
    pub style: EdgeVisualStyle,
}

/// Top-level compound graph document ready for layout.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct GraphDocument {
    /// Optional document title.
    pub title: Option<String>,
    /// Root layout flow direction.
    pub direction: FlowDirection,
    /// Top-level leaf nodes outside any container.
    pub root_nodes: Vec<NodeSpec>,
    /// Top-level containers.
    pub containers: Vec<ContainerSpec>,
    /// All edges in the document.
    pub edges: Vec<EdgeSpec>,
}

impl GraphDocument {
    /// Count all leaf nodes recursively across root and nested containers.
    #[must_use]
    pub fn leaf_node_count(&self) -> usize {
        fn count_in_container(container: &ContainerSpec) -> usize {
            container.nodes.len().saturating_add(
                container
                    .containers
                    .iter()
                    .map(count_in_container)
                    .sum::<usize>(),
            )
        }
        self.root_nodes.len().saturating_add(
            self.containers
                .iter()
                .map(count_in_container)
                .sum::<usize>(),
        )
    }

    /// Count all containers recursively.
    #[must_use]
    pub fn container_count(&self) -> usize {
        fn count_in_container(container: &ContainerSpec) -> usize {
            container
                .containers
                .iter()
                .map(count_in_container)
                .sum::<usize>()
                .saturating_add(1)
        }
        self.containers
            .iter()
            .map(count_in_container)
            .sum::<usize>()
    }

    /// Count all nodes and containers that specify at least one pinned coordinate (`left` or `top`).
    #[must_use]
    pub fn pinned_node_count(&self) -> usize {
        fn has_pin(pin: Option<PinnedPosition>) -> usize {
            usize::from(pin.is_some_and(|p| p.left.is_some() || p.top.is_some()))
        }
        fn count_in_container(container: &ContainerSpec) -> usize {
            has_pin(container.pinned)
                .saturating_add(
                    container
                        .nodes
                        .iter()
                        .map(|n| has_pin(n.pinned))
                        .sum::<usize>(),
                )
                .saturating_add(
                    container
                        .containers
                        .iter()
                        .map(count_in_container)
                        .sum::<usize>(),
                )
        }
        self.root_nodes
            .iter()
            .map(|n| has_pin(n.pinned))
            .sum::<usize>()
            .saturating_add(
                self.containers
                    .iter()
                    .map(count_in_container)
                    .sum::<usize>(),
            )
    }

    /// Collect references to all leaf nodes in deterministic traversal order.
    #[must_use]
    pub fn all_leaf_nodes(&self) -> Vec<&NodeSpec> {
        fn collect<'a>(container: &'a ContainerSpec, out: &mut Vec<&'a NodeSpec>) {
            out.extend(container.nodes.iter());
            for child in &container.containers {
                collect(child, out);
            }
        }
        let mut out: Vec<&NodeSpec> = self.root_nodes.iter().collect();
        for container in &self.containers {
            collect(container, &mut out);
        }
        out
    }
}
