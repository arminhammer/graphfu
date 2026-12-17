//! Intermediate diagram AST representing valid cross-engine D2 diagrams.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::corpus::config::Tier;

/// Flow direction supported by D2 diagrams and containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Direction {
    /// Top-to-bottom flow (D2 default).
    Down,
    /// Left-to-right flow.
    Right,
    /// Bottom-to-top flow.
    Up,
    /// Right-to-left flow.
    Left,
}

impl Direction {
    /// D2 keyword for this direction.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Right => "right",
            Self::Up => "up",
            Self::Left => "left",
        }
    }
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Direction> for crate::analyzer::FlowDirection {
    fn from(dir: Direction) -> Self {
        match dir {
            Direction::Down => Self::Down,
            Direction::Right => Self::Right,
            Direction::Up => Self::Up,
            Direction::Left => Self::Left,
        }
    }
}

/// Structural topology archetype represented by a generated diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Archetype {
    /// Acyclic forward pipeline with optional long-span skip edges.
    LayeredDag,
    /// Hierarchical fan-out tree with sparse sibling links.
    TreeHierarchy,
    /// Central hub/broker nodes communicating with peripheral spokes.
    HubAndSpoke,
    /// Multi-tier service architecture (edge → app → data).
    MultiTier,
    /// Workflow graph with explicit backward retry/feedback loops and self-loops.
    CyclicWorkflow,
    /// Modular clusters with dense intra-container and sparse cross-container edges.
    ClusteredMesh,
    /// Entity-relationship and object schema dominated by `sql-table` and `class` nodes.
    DataSchema,
}

impl Archetype {
    /// Lowercase `snake_case` name of this archetype.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LayeredDag => "layered_dag",
            Self::TreeHierarchy => "tree_hierarchy",
            Self::HubAndSpoke => "hub_and_spoke",
            Self::MultiTier => "multi_tier",
            Self::CyclicWorkflow => "cyclic_workflow",
            Self::ClusteredMesh => "clustered_mesh",
            Self::DataSchema => "data_schema",
        }
    }
}

impl fmt::Display for Archetype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Standard D2 node shapes compatible with `dagre`, `elk`, and `tala`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StandardShape {
    /// Rectangular box.
    Rectangle,
    /// Equal-sided square.
    Square,
    /// Oval / pill-like ellipse.
    Oval,
    /// Circle.
    Circle,
    /// Decision diamond.
    Diamond,
    /// Hexagon.
    Hexagon,
    /// Database cylinder.
    Cylinder,
    /// Message queue.
    Queue,
    /// Cloud shape.
    Cloud,
    /// Person icon shape.
    Person,
    /// C4 person shape.
    C4Person,
    /// Document shape.
    Document,
    /// Page shape.
    Page,
    /// Package shape.
    Package,
    /// Parallelogram I/O shape.
    Parallelogram,
    /// Step chevron shape.
    Step,
    /// Callout bubble.
    Callout,
    /// Stored-data shape.
    StoredData,
}

impl StandardShape {
    /// Exact D2 `shape:` keyword for `d2 v0.10.1`.
    #[must_use]
    pub const fn d2_name(self) -> &'static str {
        match self {
            Self::Rectangle => "rectangle",
            Self::Square => "square",
            Self::Oval => "oval",
            Self::Circle => "circle",
            Self::Diamond => "diamond",
            Self::Hexagon => "hexagon",
            Self::Cylinder => "cylinder",
            Self::Queue => "queue",
            Self::Cloud => "cloud",
            Self::Person => "person",
            Self::C4Person => "c4-person",
            Self::Document => "document",
            Self::Page => "page",
            Self::Package => "package",
            Self::Parallelogram => "parallelogram",
            Self::Step => "step",
            Self::Callout => "callout",
            Self::StoredData => "stored-data",
        }
    }

    /// Whether `style.3d: true` is valid for this shape in D2.
    #[must_use]
    pub const fn supports_3d(self) -> bool {
        matches!(self, Self::Rectangle | Self::Square | Self::Hexagon)
    }

    /// Whether `style.double-border: true` is valid for this shape in D2.
    #[must_use]
    pub const fn supports_double_border(self) -> bool {
        matches!(
            self,
            Self::Rectangle | Self::Square | Self::Circle | Self::Oval
        )
    }
}

/// Column constraint inside a D2 `sql-table` node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SqlConstraint {
    /// `primary-key` constraint.
    PrimaryKey,
    /// `foreign-key` constraint.
    ForeignKey,
    /// `unique` constraint.
    Unique,
}

impl SqlConstraint {
    /// Exact D2 `constraint:` keyword.
    #[must_use]
    pub const fn d2_name(self) -> &'static str {
        match self {
            Self::PrimaryKey => "primary-key",
            Self::ForeignKey => "foreign-key",
            Self::Unique => "unique",
        }
    }
}

/// Column definition inside a D2 `sql-table` node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SqlColumn {
    /// Column identifier.
    pub name: String,
    /// Column type description.
    pub data_type: String,
    /// Optional SQL key constraint.
    pub constraint: Option<SqlConstraint>,
}

/// Visibility prefix for a D2 `class` member (`+` public or `-` private).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClassVisibility {
    /// Public (`+`) visibility.
    Public,
    /// Private (`-`) visibility.
    Private,
}

impl ClassVisibility {
    /// D2 class member prefix character.
    #[must_use]
    pub const fn prefix(self) -> char {
        match self {
            Self::Public => '+',
            Self::Private => '-',
        }
    }
}

/// Field or method signature inside a D2 `class` node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClassMember {
    /// Member visibility (`+` or `-`).
    pub visibility: ClassVisibility,
    /// Signature key before `:` (for example `create(id)` or `repo`).
    pub name: String,
    /// Type annotation value after `:`.
    pub member_type: String,
}

/// Kind of node emitted in D2.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NodeKind {
    /// Standard shape node.
    Standard(StandardShape),
    /// Structured `sql-table` node with typed columns.
    SqlTable(Vec<SqlColumn>),
    /// Structured `class` node with fields/methods.
    Class(Vec<ClassMember>),
}

/// Fill texture pattern supported by D2 shapes and containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FillPattern {
    /// Dotted background pattern.
    Dots,
    /// Diagonal line background pattern.
    Lines,
    /// Grain background pattern.
    Grain,
}

impl FillPattern {
    /// Exact D2 `style.fill-pattern` keyword.
    #[must_use]
    pub const fn d2_name(self) -> &'static str {
        match self {
            Self::Dots => "dots",
            Self::Lines => "lines",
            Self::Grain => "grain",
        }
    }
}

/// Mutually consistent shape chrome effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShapeEffect {
    /// Drop shadow (`style.shadow: true`).
    Shadow,
    /// Extruded 3D look (`style.3d: true`, rectangle/square/hexagon only).
    ThreeD,
    /// Stacked multiple cards (`style.multiple: true`).
    Multiple,
    /// Double border (`style.double-border: true`, rectangle/square/circle/oval only).
    DoubleBorder,
}

/// Typographic style preset for a node label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextWeight {
    /// Default font style.
    Normal,
    /// Bold label (`style.bold: true`).
    Bold,
    /// Italic label (`style.italic: true`).
    Italic,
    /// Monospace font (`style.font: mono`).
    Mono,
}

/// Visual styling properties applied to a node.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct NodeStyle {
    /// Optional hex fill color.
    pub fill: Option<String>,
    /// Optional hex stroke color.
    pub stroke: Option<String>,
    /// Optional hex font color.
    pub font_color: Option<String>,
    /// Optional fill pattern.
    pub fill_pattern: Option<FillPattern>,
    /// Optional stroke width in pixels.
    pub stroke_width: Option<u8>,
    /// Optional dash gap in pixels.
    pub stroke_dash: Option<u8>,
    /// Optional corner border radius.
    pub border_radius: Option<u8>,
    /// Optional font size.
    pub font_size: Option<u8>,
    /// Optional opacity (`0.1..=1.0`).
    pub opacity: Option<f32>,
    /// Optional chrome effect.
    pub effect: Option<ShapeEffect>,
    /// Label font/weight treatment.
    pub text_weight: Option<TextWeight>,
}

/// Grid layout configuration for a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContainerGrid {
    /// Fixed number of columns (`grid-columns`), if set.
    pub columns: Option<u32>,
    /// Fixed number of rows (`grid-rows`), if set.
    pub rows: Option<u32>,
    /// Spacing between grid cells (`grid-gap`).
    pub gap: u32,
}

/// Visual styling properties applied to a container.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ContainerStyle {
    /// Optional hex fill color.
    pub fill: Option<String>,
    /// Optional hex stroke color.
    pub stroke: Option<String>,
    /// Optional hex font color.
    pub font_color: Option<String>,
    /// Optional fill pattern.
    pub fill_pattern: Option<FillPattern>,
    /// Optional dash gap.
    pub stroke_dash: Option<u8>,
    /// Optional border radius.
    pub border_radius: Option<u8>,
    /// Whether to apply `style.double-border: true`.
    pub double_border: bool,
}

/// A leaf node inside a container or at the diagram root.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Node {
    /// Local D2 identifier within its enclosing scope.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Shape or structured node definition.
    pub kind: NodeKind,
    /// Optional explicit width in pixels.
    pub width: Option<u32>,
    /// Optional explicit height in pixels.
    pub height: Option<u32>,
    /// Visual styling properties.
    pub style: NodeStyle,
}

/// A hierarchical container holding nodes and optional nested containers.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Container {
    /// Local D2 identifier within its parent scope.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Optional per-container flow direction override.
    pub direction: Option<Direction>,
    /// Optional grid layout configuration.
    pub grid: Option<ContainerGrid>,
    /// Container visual styling.
    pub style: ContainerStyle,
    /// Child nodes directly inside this container.
    pub nodes: Vec<Node>,
    /// Nested sub-containers.
    pub children: Vec<Self>,
}

/// Connection operator connecting source and target endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EdgeOperator {
    /// Directed edge `->`.
    Forward,
    /// Reverse directed edge `<-`.
    Backward,
    /// Bidirectional edge `<->`.
    Bidirectional,
    /// Undirected edge `--`.
    Undirected,
}

impl EdgeOperator {
    /// D2 operator syntax token.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Forward => "->",
            Self::Backward => "<-",
            Self::Bidirectional => "<->",
            Self::Undirected => "--",
        }
    }

    /// Whether the source end of this edge has an active arrow in D2.
    #[must_use]
    pub const fn has_source_arrow(self) -> bool {
        matches!(self, Self::Backward | Self::Bidirectional)
    }

    /// Whether the target end of this edge has an active arrow in D2.
    #[must_use]
    pub const fn has_target_arrow(self) -> bool {
        matches!(self, Self::Forward | Self::Bidirectional)
    }

    /// Whether the edge is directed in at least one direction.
    #[must_use]
    pub const fn is_directed(self) -> bool {
        !matches!(self, Self::Undirected)
    }
}

/// Arrowhead shape supported by D2 edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArrowheadShape {
    /// Standard triangle arrowhead.
    Triangle,
    /// Open V arrow.
    Arrow,
    /// Diamond shape.
    Diamond,
    /// Circle shape.
    Circle,
    /// Box / square shape.
    Box,
    /// Cross shape.
    Cross,
    /// Crow's-foot one (`cf-one`).
    CfOne,
    /// Crow's-foot one required (`cf-one-required`).
    CfOneRequired,
    /// Crow's-foot many (`cf-many`).
    CfMany,
    /// Crow's-foot many required (`cf-many-required`).
    CfManyRequired,
    /// Explicitly hidden arrowhead (`none`).
    None,
}

impl ArrowheadShape {
    /// Exact D2 arrowhead shape name.
    #[must_use]
    pub const fn d2_name(self) -> &'static str {
        match self {
            Self::Triangle => "triangle",
            Self::Arrow => "arrow",
            Self::Diamond => "diamond",
            Self::Circle => "circle",
            Self::Box => "box",
            Self::Cross => "cross",
            Self::CfOne => "cf-one",
            Self::CfOneRequired => "cf-one-required",
            Self::CfMany => "cf-many",
            Self::CfManyRequired => "cf-many-required",
            Self::None => "none",
        }
    }

    /// Whether `style.filled: true` is valid for this arrowhead shape.
    #[must_use]
    pub const fn supports_filled(self) -> bool {
        matches!(
            self,
            Self::Triangle | Self::Diamond | Self::Circle | Self::Box
        )
    }
}

/// Optional arrowhead customization on one end of an edge.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ArrowheadSpec {
    /// Optional arrowhead shape (only valid on marked arrow ends).
    pub shape: Option<ArrowheadShape>,
    /// Whether `style.filled: true` should be emitted when `shape` supports it.
    pub filled: bool,
    /// Optional endpoint multiplicity or role label (e.g. `"1"`, `"0..*"`).
    pub label: Option<String>,
}

/// Visual styling properties applied to an edge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct EdgeStyle {
    /// Optional hex stroke color.
    pub stroke: Option<String>,
    /// Optional stroke width.
    pub stroke_width: Option<u8>,
    /// Optional dash length.
    pub stroke_dash: Option<u8>,
    /// Whether `style.animated: true` should be emitted (requires dash + directed edge).
    pub animated: bool,
}

/// Connection between two qualified D2 endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edge {
    /// Fully-qualified source path (node, container, or `table.column`).
    pub source: String,
    /// Fully-qualified target path (node, container, or `table.column`).
    pub target: String,
    /// Connection operator.
    pub operator: EdgeOperator,
    /// Optional edge label.
    pub label: Option<String>,
    /// Optional source-end arrowhead customization.
    pub source_arrowhead: Option<ArrowheadSpec>,
    /// Optional target-end arrowhead customization.
    pub target_arrowhead: Option<ArrowheadSpec>,
    /// Visual styling properties.
    pub style: EdgeStyle,
}

/// Floating annotation placed with a constant `near:` anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FloatingNote {
    /// Root-level identifier.
    pub id: String,
    /// Text content.
    pub label: String,
    /// Constant `near` anchor (e.g. `"top-center"`, `"bottom-right"`).
    pub near: &'static str,
    /// Font size in points.
    pub font_size: u8,
}

/// Complete intermediate representation for one generated D2 diagram.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DiagramSpec {
    /// Zero-padded corpus identifier (e.g. `"0001"`).
    pub id: String,
    /// Deterministic per-diagram seed derived from the master seed.
    pub diagram_seed: u64,
    /// Assigned complexity tier.
    pub tier: Tier,
    /// Structural topology archetype.
    pub archetype: Archetype,
    /// Root layout flow direction.
    pub direction: Direction,
    /// D2 `--theme` ID.
    pub theme_id: u16,
    /// Whether `--sketch` should be enabled when rendering.
    pub sketch: bool,
    /// `--pad` margin in pixels.
    pub pad: u16,
    /// Name of the semantic color palette (or `"theme_only"`).
    pub palette_name: String,
    /// Floating title/legend notes positioned with constant `near` anchors.
    pub notes: Vec<FloatingNote>,
    /// Nodes placed directly at the diagram root.
    pub root_nodes: Vec<Node>,
    /// Top-level containers (which may hold nested containers).
    pub containers: Vec<Container>,
    /// Edges connecting qualified paths across the diagram.
    pub edges: Vec<Edge>,
}
