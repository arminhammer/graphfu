//! Geometry-only comparison of drawings of one diagram, such as the D2 engines' stored boards
//! against a `graphfu` layout.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::analyzer::extract::{ExtractedEdge, ExtractedNode, ExtractedScene};
use crate::analyzer::geometry::{Point, Rect};
use crate::analyzer::score::score_scene;
use crate::analyzer::{AnalysisMode, AnalyzeConfig, AnalyzeError, SvgDialect};

/// Boxes and routed edges of one drawing, however it was produced.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Drawing {
    nodes: BTreeMap<String, Rect>,
    edges: Vec<Edge>,
}

#[derive(Debug, Clone)]
struct Edge {
    source: String,
    target: String,
    points: Vec<Point>,
    directed: bool,
}

#[derive(Deserialize)]
struct Board {
    #[serde(default)]
    shapes: Option<Vec<BoardShape>>,
    #[serde(default)]
    connections: Option<Vec<BoardConnection>>,
}

#[derive(Deserialize)]
struct BoardShape {
    id: String,
    pos: BoardPoint,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoardConnection {
    src: String,
    dst: String,
    src_arrow: String,
    dst_arrow: String,
    #[serde(default)]
    is_curve: bool,
    #[serde(default)]
    route: Option<Vec<BoardPoint>>,
}

#[derive(Deserialize, Clone, Copy)]
struct BoardPoint {
    x: f64,
    y: f64,
}

/// Segments each Bézier curve of a board route is flattened into.
const CURVE_STEPS: u32 = 16;

/// Geometric measurements of a [`Drawing`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct Metrics {
    /// Overlapping boxes that are not nested in one another.
    pub node_overlaps: usize,
    /// Edges running through a box they do not connect.
    pub edge_node_overlaps: usize,
    /// Edge-to-edge crossings.
    pub edge_crossings: usize,
    /// Edge pairs sharing a stretch of track.
    pub collinear_edge_overlaps: usize,
    /// Bends over all edges.
    pub bends: usize,
    /// Summed edge length.
    pub edge_length: f64,
    /// Area of the box around everything drawn.
    pub area: f64,
}

/// D2 keys ignore case, and quoting is not part of a name.
fn key(id: &str) -> String {
    id.replace(['"', '\''], "").to_lowercase()
}

/// `route` as a polyline: a curve is a start point followed by cubic Bézier triples.
fn polyline(route: &[BoardPoint], curve: bool) -> Vec<Point> {
    let points: Vec<Point> = route.iter().map(|p| Point::new(p.x, p.y)).collect();
    let (true, Some((&start, rest))) = (curve, points.split_first()) else {
        return points;
    };
    let mut from = start;
    let mut flat = vec![start];
    for &[c1, c2, to] in rest.as_chunks::<3>().0 {
        flat.extend((1..=CURVE_STEPS).map(|step| {
            let t = f64::from(step) / f64::from(CURVE_STEPS);
            let (a, b, c) = (from.lerp(c1, t), c1.lerp(c2, t), c2.lerp(to, t));
            a.lerp(b, t).lerp(b.lerp(c, t), t)
        }));
        from = to;
    }
    flat
}

impl Drawing {
    /// Read a D2 `board.exp.json`.
    ///
    /// # Errors
    ///
    /// Returns [`AnalyzeError::is_svg_parse`] if the text is not a board.
    pub fn from_board(json: &str) -> Result<Self, AnalyzeError> {
        let board: Board = serde_json::from_str(json)
            .map_err(|err| AnalyzeError::svg_parse(format!("board parse error: {err}")))?;
        let mut drawing = Self::default();
        for shape in board.shapes.unwrap_or_default() {
            let BoardPoint { x, y } = shape.pos;
            let bbox = Rect::new(x, y, x + shape.width, y + shape.height);
            drawing.add_node(&shape.id, bbox);
        }
        for c in board.connections.unwrap_or_default() {
            let mut points = polyline(&c.route.unwrap_or_default(), c.is_curve);
            let (mut source, mut target) = (c.src, c.dst);
            let forward = c.dst_arrow != "none";
            let backward = c.src_arrow != "none";
            if backward && !forward {
                std::mem::swap(&mut source, &mut target);
                points.reverse();
            }
            // D2 names a lifeline's far end with a hash of its own.
            if let Some(at) = target.find("-lifeline-end-") {
                target.truncate(at.saturating_add("-lifeline-end".len()));
            }
            drawing.add_edge(&source, &target, points, forward || backward);
        }
        Ok(drawing)
    }

    /// Add a box under its dot-separated D2 path.
    pub fn add_node(&mut self, id: &str, bbox: Rect) {
        self.nodes.insert(key(id), bbox);
    }

    /// Add an edge routed from `source` to `target`.
    pub fn add_edge(&mut self, source: &str, target: &str, points: Vec<Point>, directed: bool) {
        self.edges.push(Edge {
            source: key(source),
            target: key(target),
            points,
            directed,
        });
    }

    fn scene(&self) -> ExtractedScene {
        let index: BTreeMap<&str, usize> = self.nodes.keys().map(String::as_str).zip(0..).collect();
        // The nearest enclosing path that is itself a box.
        let parent = |id: &str| {
            std::iter::successors(id.rsplit_once('.'), |(path, _)| path.rsplit_once('.'))
                .find_map(|(path, _)| index.get(path).copied())
        };
        let mut nodes: Vec<ExtractedNode> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(id, (name, &bbox))| ExtractedNode {
                id,
                key: Some(name.clone()),
                bbox,
                outline: Vec::new(),
                is_container: false,
                parent: parent(name),
            })
            .collect();
        let parents: Vec<usize> = nodes.iter().filter_map(|n| n.parent).collect();
        for id in parents {
            if let Some(node) = nodes.get_mut(id) {
                node.is_container = true;
            }
        }
        let edges = self
            .edges
            .iter()
            .map(|e| ExtractedEdge {
                points: e.points.clone(),
                source_node: index.get(e.source.as_str()).copied(),
                target_node: index.get(e.target.as_str()).copied(),
                is_directed: e.directed,
                has_edge_mask: false,
                hops: Vec::new(),
                hop_spans: Vec::new(),
            })
            .collect();
        let extent = self.extent();
        ExtractedScene {
            dialect: SvgDialect::Generic,
            mode_used: AnalysisMode::Auto,
            canvas_width: extent.width(),
            canvas_height: extent.height(),
            nodes,
            edges,
            labels: Vec::new(),
        }
    }

    fn extent(&self) -> Rect {
        let corners = self
            .nodes
            .values()
            .flat_map(|r| [Point::new(r.min_x, r.min_y), Point::new(r.max_x, r.max_y)]);
        let routes = self.edges.iter().flat_map(|e| e.points.iter().copied());
        let all: Vec<Point> = corners.chain(routes).collect();
        Rect::from_points(&all).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }

    /// Measure the drawing.
    #[must_use]
    pub fn metrics(&self) -> Metrics {
        let report = score_scene(&self.scene(), &AnalyzeConfig::default());
        Metrics {
            node_overlaps: report.node_overlaps,
            edge_node_overlaps: report.edge_node_overlaps,
            edge_crossings: report.edge_crossings,
            collinear_edge_overlaps: report.collinear_edge_overlaps,
            bends: report.total_edge_bends,
            edge_length: report.total_edge_length,
            area: self.extent().area(),
        }
    }

    /// How many of `reference`'s boxes and edges this drawing lacks.
    #[must_use]
    pub fn missing(&self, reference: &Self) -> (usize, usize) {
        let nodes = reference
            .nodes
            .keys()
            .filter(|id| !self.nodes.contains_key(*id))
            .count();
        // Engines may draw an edge either way round.
        let ends = |e: &Edge| {
            let (a, b) = (e.source.clone(), e.target.clone());
            if a <= b { (a, b) } else { (b, a) }
        };
        let mut drawn: BTreeMap<(String, String), usize> = BTreeMap::new();
        for edge in &self.edges {
            let count: &mut usize = drawn.entry(ends(edge)).or_default();
            *count = count.saturating_add(1);
        }
        let edges = reference
            .edges
            .iter()
            .filter(|edge| match drawn.get_mut(&ends(edge)) {
                Some(left @ 1..) => {
                    *left = left.saturating_sub(1);
                    false
                }
                _ => true,
            })
            .count();
        (nodes, edges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(id: &str, x: u32, y: u32, width: u32) -> String {
        format!(r#"{{"id":"{id}","pos":{{"x":{x},"y":{y}}},"width":{width},"height":50}}"#)
    }

    fn board(shapes: &[String], route: &[(f64, f64)], curve: bool) -> Drawing {
        let route: Vec<String> = route
            .iter()
            .map(|(x, y)| format!(r#"{{"x":{x},"y":{y}}}"#))
            .collect();
        let json = format!(
            r#"{{"shapes":[{}],"connections":[{{"src":"a","dst":"b","srcArrow":"none","dstArrow":"triangle","isCurve":{curve},"route":[{}]}}]}}"#,
            shapes.join(","),
            route.join(",")
        );
        Drawing::from_board(&json).unwrap()
    }

    fn pair() -> [String; 2] {
        [shape("a", 0, 0, 50), shape("b", 0, 200, 50)]
    }

    #[test]
    fn a_straight_board_edge_has_its_length_and_no_bends() {
        let m = board(&pair(), &[(25.0, 50.0), (25.0, 200.0)], false).metrics();
        assert_eq!(m.bends, 0);
        assert!((m.edge_length - 150.0).abs() < 1e-6);
        assert!((m.area - 50.0 * 250.0).abs() < 1e-6);
    }

    #[test]
    fn a_curved_route_is_read_as_bezier_control_points() {
        let route = [(25.0, 50.0), (125.0, 100.0), (125.0, 150.0), (25.0, 200.0)];
        let curved = board(&pair(), &route, true).metrics().edge_length;
        let straight = board(&pair(), &route, false).metrics().edge_length;
        assert!(curved > 150.0 && curved < straight, "{curved} {straight}");
    }

    #[test]
    fn an_edge_through_a_third_box_is_counted() {
        let shapes = [
            shape("a", 0, 0, 50),
            shape("b", 0, 200, 50),
            shape("c", 0, 100, 50),
        ];
        let m = board(&shapes, &[(25.0, 50.0), (25.0, 200.0)], false).metrics();
        assert_eq!(m.edge_node_overlaps, 1);
    }

    #[test]
    fn a_child_inside_its_container_is_not_an_overlap() {
        let shapes = [
            shape("a", 0, 0, 200),
            shape("a.x", 10, 0, 50),
            shape("b", 0, 200, 50),
        ];
        assert_eq!(
            board(&shapes, &[(25.0, 50.0), (25.0, 200.0)], false)
                .metrics()
                .node_overlaps,
            0
        );
    }

    #[test]
    fn missing_boxes_and_edges_are_counted_ignoring_case_and_quotes() {
        let reference = board(&pair(), &[(25.0, 50.0), (25.0, 200.0)], false);
        let mut other = Drawing::default();
        other.add_node("\"A\"", reference_box());
        assert_eq!(other.missing(&reference), (1, 1));
        assert_eq!(reference.missing(&reference), (0, 0));
    }

    fn reference_box() -> Rect {
        use crate::analyzer::geometry::Point;
        Rect::from_points(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]).unwrap()
    }
}
