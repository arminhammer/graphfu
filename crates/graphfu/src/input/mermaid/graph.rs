//! A [`Flowchart`] drawn as a compound graph.
//!
//! - A subgraph is a container, nested as written; a node stands in the subgraph it is listed in.
//! - Shapes map to the engine's: `{}` is a diamond, `[()]` a cylinder, `(())` a circle, and so on.
//! - A link is an edge from its first node to its second, with an arrowhead where Mermaid has one
//!   (`<-->` is bidirectional). Dotted links are dashed, thick links wider, and invisible links
//!   transparent: they still pull the nodes together. A link may end at a subgraph.
//! - `classDef`, `class`, `:::`, `style` and `linkStyle` become fill, stroke, text color, width
//!   and dash. The `default` class styles every node without a class.

use std::collections::{BTreeMap, BTreeSet};

use graphfu_engine::{
    ContainerSpec, EdgeSpec, EdgeVisualStyle, EndpointRef, GraphDocument, NodeSpec, VisualStyle,
};

use crate::input::mermaid::flowchart::{Flowchart, Node as FlowNode, Props, Stroke};

/// The drawn graph.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Graph {
    /// The document to lay out.
    pub doc: GraphDocument,
    /// What was skipped: statements and attributes that do not draw.
    pub warnings: Vec<String>,
}

/// Dash length of dotted links.
const DOTTED: f64 = 4.0;
/// Stroke width of thick links.
const THICK: f64 = 3.0;

/// Draw `chart`.
#[must_use]
pub fn to_document(chart: &Flowchart) -> Graph {
    let drawing = Drawing::new(chart);
    let mut warnings = chart.warnings.clone();
    let edges = drawing.edges(&mut warnings);
    Graph {
        doc: GraphDocument {
            title: chart.title.clone(),
            direction: chart.direction,
            root_nodes: drawing
                .nodes
                .iter()
                .filter(|n| n.parent.is_none())
                .map(|n| drawing.leaf(n))
                .collect(),
            containers: chart
                .subgraphs
                .iter()
                .enumerate()
                .filter(|(_, s)| s.parent.is_none())
                .filter_map(|(i, _)| drawing.container(i))
                .collect(),
            edges,
        },
        warnings,
    }
}

/// What is drawn of a flowchart: the nodes that remain and the IDs everything is drawn with.
struct Drawing<'a> {
    chart: &'a Flowchart,
    nodes: Vec<&'a FlowNode>,
    /// The ID each subgraph is drawn with.
    sub_ids: Vec<String>,
    /// The ID a link to a subgraph, by the ID it was written with, uses.
    by_name: BTreeMap<&'a str, String>,
}

impl<'a> Drawing<'a> {
    fn new(chart: &'a Flowchart) -> Self {
        let nodes: Vec<_> = chart.nodes.iter().filter(|n| !n.removed).collect();
        let mut taken: BTreeSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
        let mut sub_ids = Vec::new();
        let mut by_name = BTreeMap::new();
        for subgraph in &chart.subgraphs {
            let mut id = subgraph.id.clone();
            let mut n = 1_usize;
            while !taken.insert(id.clone()) {
                n = n.saturating_add(1);
                id = format!("{}_{n}", subgraph.id);
            }
            by_name
                .entry(subgraph.id.as_str())
                .or_insert_with(|| id.clone());
            sub_ids.push(id);
        }
        Self {
            chart,
            nodes,
            sub_ids,
            by_name,
        }
    }

    /// The ID a link to `name` is drawn to: a node, or else a subgraph.
    fn resolve(&self, name: &str) -> Option<String> {
        if self.nodes.iter().any(|n| n.id == name) {
            Some(name.to_owned())
        } else {
            self.by_name.get(name).cloned()
        }
    }

    /// The style of the node or subgraph written as `id`: the default class unless it has a
    /// class (nodes only), the classes it was given, then its own `style`s.
    fn style(&self, id: &str, own: &[String], default: bool) -> VisualStyle {
        let chart = self.chart;
        let assigned = chart
            .assigned
            .iter()
            .filter(|(target, _)| target == id)
            .map(|(_, class)| class.as_str());
        let named: Vec<&str> = own.iter().map(String::as_str).chain(assigned).collect();
        let mut props: Props = Vec::new();
        if default && named.is_empty() {
            props.extend(chart.class_defs.get("default").cloned().unwrap_or_default());
        }
        for class in named {
            props.extend(chart.class_defs.get(class).cloned().unwrap_or_default());
        }
        for (target, own) in &chart.styles {
            if target == id {
                props.extend(own.clone());
            }
        }
        visual(&props)
    }

    fn leaf(&self, node: &FlowNode) -> NodeSpec {
        let mut style = self.style(&node.id, &node.classes, true);
        style.double_border |= node.double_border;
        if node.icon.is_some() {
            style.icon.clone_from(&node.icon);
        }
        NodeSpec {
            id: node.id.clone(),
            label: node.label.clone(),
            shape: node.shape,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style,
        }
    }

    /// Subgraph `index` with what is listed in it.
    fn container(&self, index: usize) -> Option<ContainerSpec> {
        let subgraph = self.chart.subgraphs.get(index)?;
        let id = self.sub_ids.get(index)?;
        Some(ContainerSpec {
            id: id.clone(),
            label: subgraph.title.clone(),
            direction: subgraph.direction,
            grid: None,
            near: None,
            pinned: None,
            style: self.style(&subgraph.id, &[], false),
            nodes: self
                .nodes
                .iter()
                .filter(|n| n.parent == Some(index))
                .map(|n| self.leaf(n))
                .collect(),
            containers: self
                .chart
                .subgraphs
                .iter()
                .enumerate()
                .filter(|(_, s)| s.parent == Some(index))
                .filter_map(|(child, _)| self.container(child))
                .collect(),
        })
    }

    fn edges(&self, warnings: &mut Vec<String>) -> Vec<EdgeSpec> {
        let mut edges = Vec::new();
        for (index, edge) in self.chart.edges.iter().enumerate() {
            let (Some(from), Some(to)) = (self.resolve(&edge.from), self.resolve(&edge.to)) else {
                warnings.push(format!(
                    "link {index} joins unknown `{}` and `{}`",
                    edge.from, edge.to
                ));
                continue;
            };
            let link = &edge.link;
            let mut style = EdgeVisualStyle::default();
            match link.stroke {
                Stroke::Normal => {}
                Stroke::Dotted => style.stroke_dash = Some(DOTTED),
                Stroke::Thick => style.stroke_width = Some(THICK),
                Stroke::Invisible => style.stroke = Some("transparent".to_owned()),
            }
            for link_style in &self.chart.link_styles {
                if link_style.which.as_ref().is_none_or(|w| w.contains(&index)) {
                    apply_edge(&mut style, &link_style.props);
                }
            }
            // `<--` points back: the arrowhead is at the source.
            let (source, target) = if link.head_start && !link.head_end {
                (to, from)
            } else {
                (from, to)
            };
            edges.push(EdgeSpec {
                id: format!("e{index}"),
                source: EndpointRef::node(source),
                target: EndpointRef::node(target),
                label: link.label.clone(),
                directed: link.head_end || link.head_start,
                bidirectional: link.head_end && link.head_start,
                style,
            });
        }
        edges
    }
}

/// The leading number of `4px`, `2`, `1.5em`.
fn number(value: &str) -> Option<f64> {
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    value.get(..end)?.parse().ok()
}

/// The style a node's or subgraph's declarations ask for.
pub(crate) fn visual(props: &Props) -> VisualStyle {
    let mut style = VisualStyle::default();
    for (key, value) in props {
        match key.as_str() {
            "fill" => style.fill = Some(value.clone()),
            "stroke" => style.stroke = Some(value.clone()),
            "color" => style.font_color = Some(value.clone()),
            "stroke-width" => style.stroke_width = number(value),
            "stroke-dasharray" => style.stroke_dash = number(value).filter(|d| *d > 0.0),
            "opacity" => style.opacity = number(value),
            "font-size" => style.font_size = number(value),
            "font-weight" => {
                style.bold = value == "bold" || number(value).is_some_and(|w| w >= 600.0);
            }
            "font-style" => style.italic = value == "italic",
            _ => {}
        }
    }
    style
}

/// What a `linkStyle` changes about an edge.
fn apply_edge(style: &mut EdgeVisualStyle, props: &Props) {
    for (key, value) in props {
        match key.as_str() {
            "stroke" => style.stroke = Some(value.clone()),
            "color" => style.font_color = Some(value.clone()),
            "stroke-width" => style.stroke_width = number(value),
            "stroke-dasharray" => style.stroke_dash = number(value).filter(|d| *d > 0.0),
            _ => {}
        }
    }
}
