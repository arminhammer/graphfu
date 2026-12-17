//! Placement without routing, optionally held stable against an earlier placement.
//!
//! [`PortfolioEngine::place`] runs one placement strategy and returns rectangles only.
//! [`PortfolioEngine::place_stable`] does the same for a changed graph while keeping what was
//! already placed where it was, for views that follow a live system:
//!
//! 1. A node that was placed keeps its offset inside its container.
//! 2. A new node takes free room in its container, which grows right or down if there is none.
//! 3. A removed node leaves a gap that later nodes can use.
//! 4. A node that grew into a neighbor moves to free room, its contents with it.
//! 5. Containers never shrink; place from scratch to repack.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    LayoutConfig, PortfolioEngine, StrategyKind, collect_node_spec_map, compact, container_box,
    place_document, shift_into_outer_margin,
};
use crate::error::LayoutError;
use crate::ir::{ContainerSpec, GraphDocument, Rect};

/// Margin around the root nodes of a placement.
const MARGIN: f64 = 24.0;
/// Tolerance when comparing sizes across placements.
const EPSILON: f64 = 1e-6;

/// Where one node or container is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PlacedNode {
    /// Hierarchical node/container identifier.
    pub id: String,
    /// Parent container ID if nested.
    pub parent_id: Option<String>,
    /// True if this is a grouping container.
    pub is_container: bool,
    /// Bounding box in global coordinates.
    pub bbox: Rect,
}

/// Rectangles for every node and container of a graph, without edge routes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Placement {
    /// Total bounding box (`x = 0, y = 0`).
    pub canvas: Rect,
    /// Placed containers and leaf nodes.
    pub nodes: Vec<PlacedNode>,
}

impl PortfolioEngine {
    /// Place `doc` without routing its edges.
    ///
    /// Nothing is raced: [`StrategyKind::Auto`] means [`StrategyKind::Layered`].
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if `doc` cannot be placed.
    pub fn place(doc: &GraphDocument, config: &LayoutConfig) -> Result<Placement, LayoutError> {
        let strategy = if config.strategy == StrategyKind::Auto {
            StrategyKind::Layered
        } else {
            config.strategy
        };
        let specs = collect_node_spec_map(doc);
        let gaps = compact::GapOverrides::default();
        let mut nodes = place_document(doc, &specs, strategy, config, &gaps);
        shift_into_outer_margin(&mut nodes, MARGIN);
        let nodes = nodes
            .into_iter()
            .map(|n| PlacedNode {
                id: n.id,
                parent_id: n.parent_id,
                is_container: n.is_container,
                bbox: n.bbox,
            })
            .collect::<Vec<_>>();
        Ok(Placement {
            canvas: canvas(&nodes),
            nodes,
        })
    }

    /// Place `doc`, keeping the nodes `previous` also has where they were.
    ///
    /// `slack` is the extra fraction of its size a container reserves when it is created or has
    /// to grow, so later nodes fit without moving it (`0.0` reserves nothing). With an empty
    /// `previous` the arrangement is that of [`PortfolioEngine::place`], spread out to fit the
    /// reserved room.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if `doc` cannot be placed.
    pub fn place_stable(
        doc: &GraphDocument,
        config: &LayoutConfig,
        previous: &Placement,
        slack: f64,
    ) -> Result<Placement, LayoutError> {
        let fresh = Self::place(doc, config)?;
        let mut containers = BTreeMap::new();
        index_containers(&doc.containers, &mut containers);
        let solver = Solver {
            doc,
            config,
            containers,
            fresh: fresh.nodes.iter().map(|n| (n.id.as_str(), n)).collect(),
            previous: previous.nodes.iter().map(|n| (n.id.as_str(), n)).collect(),
            children: children(&fresh.nodes),
            growth: 1.0 + slack.max(0.0),
        };
        let mut offsets = BTreeMap::new();
        solver.solve(None, &mut offsets);

        // Parents precede their children in the fresh placement.
        let mut origins: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
        let mut nodes = Vec::with_capacity(fresh.nodes.len());
        for node in &fresh.nodes {
            let Some(local) = offsets.get(node.id.as_str()) else {
                continue;
            };
            let (x, y) = node
                .parent_id
                .as_deref()
                .and_then(|p| origins.get(p))
                .copied()
                .unwrap_or_default();
            let bbox = Rect::new(x + local.x, y + local.y, local.width, local.height);
            origins.insert(node.id.as_str(), (bbox.x, bbox.y));
            nodes.push(PlacedNode {
                bbox,
                ..node.clone()
            });
        }
        Ok(Placement {
            canvas: canvas(&nodes),
            nodes,
        })
    }
}

fn canvas(nodes: &[PlacedNode]) -> Rect {
    let right = nodes.iter().map(|n| n.bbox.right()).fold(0.0, f64::max);
    let bottom = nodes.iter().map(|n| n.bbox.bottom()).fold(0.0, f64::max);
    Rect::new(0.0, 0.0, right + MARGIN, bottom + MARGIN)
}

fn index_containers<'a>(
    specs: &'a [ContainerSpec],
    out: &mut BTreeMap<&'a str, &'a ContainerSpec>,
) {
    for spec in specs {
        out.insert(spec.id.as_str(), spec);
        index_containers(&spec.containers, out);
    }
}

fn children(nodes: &[PlacedNode]) -> BTreeMap<Option<&str>, Vec<&PlacedNode>> {
    let mut out: BTreeMap<Option<&str>, Vec<&PlacedNode>> = BTreeMap::new();
    for node in nodes {
        out.entry(node.parent_id.as_deref()).or_default().push(node);
    }
    out
}

/// One child of the scope being solved. Rectangles are relative to the parent.
struct Item<'a> {
    id: &'a str,
    fresh: Rect,
    previous: Option<Rect>,
    width: f64,
    height: f64,
}

struct Solver<'a> {
    doc: &'a GraphDocument,
    config: &'a LayoutConfig,
    containers: BTreeMap<&'a str, &'a ContainerSpec>,
    fresh: BTreeMap<&'a str, &'a PlacedNode>,
    previous: BTreeMap<&'a str, &'a PlacedNode>,
    children: BTreeMap<Option<&'a str>, Vec<&'a PlacedNode>>,
    growth: f64,
}

impl<'a> Solver<'a> {
    /// `node`'s rectangle relative to its parent in `placed`.
    fn local(placed: &BTreeMap<&str, &PlacedNode>, node: &PlacedNode) -> Rect {
        let (x, y) = node
            .parent_id
            .as_deref()
            .and_then(|p| placed.get(p))
            .map_or((0.0, 0.0), |p| (p.bbox.x, p.bbox.y));
        Rect::new(
            node.bbox.x - x,
            node.bbox.y - y,
            node.bbox.width,
            node.bbox.height,
        )
    }

    /// Place the children of `parent` into `out` and return the parent's size.
    fn solve(&self, parent: Option<&'a str>, out: &mut BTreeMap<&'a str, Rect>) -> (f64, f64) {
        let mut items = Vec::new();
        for &node in self.children.get(&parent).into_iter().flatten() {
            let fresh = Self::local(&self.fresh, node);
            let previous = self
                .previous
                .get(node.id.as_str())
                .filter(|p| p.parent_id == node.parent_id && p.is_container == node.is_container)
                .map(|p| Self::local(&self.previous, p));
            let (width, height) = if node.is_container {
                self.solve(Some(node.id.as_str()), out)
            } else {
                previous.map_or((fresh.width, fresh.height), |p| {
                    (fresh.width.max(p.width), fresh.height.max(p.height))
                })
            };
            items.push(Item {
                id: node.id.as_str(),
                fresh,
                previous,
                width,
                height,
            });
        }

        let spec = parent.and_then(|p| self.containers.get(p));
        let pad = spec.map(|s| container_box(s, self.config, &self.doc.edges));
        let (left, top) = pad.map_or((MARGIN, MARGIN), |p| (p.left(), p.top()));
        let rects = if items.iter().any(|i| i.previous.is_some()) {
            self.hold(&items, (left, top))
        } else {
            spread(&items)
        };

        let width = rects.iter().map(|r| r.right()).fold(0.0, f64::max);
        let height = rects.iter().map(|r| r.bottom()).fold(0.0, f64::max);
        for (item, rect) in items.iter().zip(rects) {
            out.insert(item.id, rect);
        }

        let (Some(id), Some(pad)) = (parent, pad) else {
            return (width, height);
        };
        let empty = items.is_empty();
        let fresh = self.fresh.get(id).map_or((0.0, 0.0), |n| {
            if empty {
                (n.bbox.width, n.bbox.height)
            } else {
                (0.0, 0.0)
            }
        });
        let needed = (
            (width + pad.right()).max(pad.min_width).max(fresh.0),
            (height + pad.bottom()).max(pad.min_height).max(fresh.1),
        );
        let held = self
            .previous
            .get(id)
            .filter(|p| p.is_container)
            .map(|p| (p.bbox.width, p.bbox.height));
        let size = |needed: f64, held: Option<f64>| match held {
            Some(held) if needed <= held + EPSILON => held,
            _ => needed * self.growth,
        };
        (
            size(needed.0, held.map(|h| h.0)),
            size(needed.1, held.map(|h| h.1)),
        )
    }

    /// Keep what was placed, then find room for what grew into a neighbor and what is new.
    fn hold(&self, items: &[Item<'_>], origin: (f64, f64)) -> Vec<Rect> {
        let gap = self.config.node_spacing;
        let at = |item: &Item<'_>, p: Rect| Rect::new(p.x, p.y, item.width, item.height);
        let grew = |item: &Item<'_>, p: Rect| {
            item.width > p.width + EPSILON || item.height > p.height + EPSILON
        };

        let mut rects: Vec<Option<Rect>> = items
            .iter()
            .map(|i| i.previous.filter(|&p| !grew(i, p)).map(|p| at(i, p)))
            .collect();
        let mut taken: Vec<Rect> = rects.iter().flatten().copied().collect();

        // Grown items first, in reading order of where they were, then the new ones.
        let mut pending: Vec<usize> = (0..items.len())
            .filter(|&i| rects.get(i).is_some_and(Option::is_none))
            .collect();
        pending.sort_by(|&a, &b| {
            let key = |i: usize| {
                items.get(i).map(|item| {
                    let r = item.previous.unwrap_or(item.fresh);
                    (item.previous.is_none(), r.y, r.x)
                })
            };
            match (key(a), key(b)) {
                (Some(a), Some(b)) => {
                    a.0.cmp(&b.0)
                        .then(a.1.total_cmp(&b.1))
                        .then(a.2.total_cmp(&b.2))
                }
                _ => std::cmp::Ordering::Equal,
            }
        });
        for i in pending {
            let Some(item) = items.get(i) else {
                continue;
            };
            let kept = item
                .previous
                .map(|p| at(item, p))
                .filter(|r| !taken.iter().any(|t| r.overlaps_with_margin(*t, gap * 0.25)));
            let rect = kept.unwrap_or_else(|| {
                free_slot(
                    (item.width, item.height),
                    &taken,
                    origin,
                    gap,
                    self.config.shaping_aspect_ratio().unwrap_or(1.0),
                )
            });
            taken.push(rect);
            if let Some(slot) = rects.get_mut(i) {
                *slot = Some(rect);
            }
        }
        rects.into_iter().flatten().collect()
    }
}

/// The fresh arrangement of a scope, pushed apart to fit sizes larger than the fresh ones.
/// Items side by side stay side by side, and items above one another stay so.
fn spread(items: &[Item<'_>]) -> Vec<Rect> {
    let mut rects: Vec<Rect> = items
        .iter()
        .map(|i| Rect::new(i.fresh.x, i.fresh.y, i.width, i.height))
        .collect();
    let beside = |a: Rect, b: Rect| a.right() <= b.x + EPSILON;

    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        let x = |i: usize| items.get(i).map_or(0.0, |item| item.fresh.x);
        x(a).total_cmp(&x(b))
    });
    for &b in &order {
        let Some(to) = items.get(b).map(|i| i.fresh) else {
            continue;
        };
        let x = items
            .iter()
            .zip(&rects)
            .filter(|(a, _)| beside(a.fresh, to))
            .map(|(a, r)| r.right() + (to.x - a.fresh.right()))
            .fold(to.x, f64::max);
        if let Some(rect) = rects.get_mut(b) {
            rect.x = x;
        }
    }

    order.sort_by(|&a, &b| {
        let y = |i: usize| items.get(i).map_or(0.0, |item| item.fresh.y);
        y(a).total_cmp(&y(b))
    });
    for &b in &order {
        let Some(to) = items.get(b).map(|i| i.fresh) else {
            continue;
        };
        let y = items
            .iter()
            .zip(&rects)
            .filter(|(a, _)| {
                a.fresh.bottom() <= to.y + EPSILON && !beside(a.fresh, to) && !beside(to, a.fresh)
            })
            .map(|(a, r)| r.bottom() + (to.y - a.fresh.bottom()))
            .fold(to.y, f64::max);
        if let Some(rect) = rects.get_mut(b) {
            rect.y = y;
        }
    }
    rects
}

/// The free position for a `size` box that grows the scope least, then comes first in reading
/// order. Positions beside and below what is taken are tried.
fn free_slot(size: (f64, f64), taken: &[Rect], origin: (f64, f64), gap: f64, aspect: f64) -> Rect {
    let right = taken.iter().map(|r| r.right()).fold(origin.0, f64::max);
    let bottom = taken.iter().map(|r| r.bottom()).fold(origin.1, f64::max);
    let cost = |r: &Rect| ((r.right().max(right)) / aspect).max(r.bottom().max(bottom));

    let mut candidates: Vec<Rect> = std::iter::once(origin)
        .chain(taken.iter().flat_map(|t| {
            [
                (t.right() + gap, t.y),
                (t.x, t.bottom() + gap),
                (t.right() + gap, origin.1),
                (origin.0, t.bottom() + gap),
            ]
        }))
        .map(|(x, y)| Rect::new(x, y, size.0, size.1))
        .collect();
    candidates.sort_by(|a, b| {
        cost(a)
            .total_cmp(&cost(b))
            .then(a.y.total_cmp(&b.y))
            .then(a.x.total_cmp(&b.x))
    });
    candidates
        .into_iter()
        .find(|c| !taken.iter().any(|t| c.overlaps_with_margin(*t, gap * 0.5)))
        // Below everything is always free.
        .unwrap_or_else(|| Rect::new(origin.0, bottom + gap, size.0, size.1))
}

#[cfg(test)]
mod tests;
