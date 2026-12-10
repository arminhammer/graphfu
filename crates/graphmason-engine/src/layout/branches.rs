//! Place repeated fans and parallel split–join paths inside their owning frames.
use super::{ContainerSpec, GraphDocument, LayoutConfig, LayoutResult, PinnedPosition, Rect};
use crate::ir::{EdgeSpec, FlowDirection};
use std::collections::{BTreeMap, BTreeSet};

/// Use local coordinates on a trial document so normal compound placement can
/// resize and pack the frames before ports and routes are recomputed.
pub(super) fn trial_document(
    doc: &GraphDocument,
    base: &LayoutResult,
    config: &LayoutConfig,
    clear_header: bool,
) -> Option<GraphDocument> {
    if !config.race_structure_variants || doc.containers.is_empty() || doc.pinned_node_count() != 0
    {
        return None;
    }
    let boxes = base.nodes.iter().map(|n| (n.id.as_str(), n.bbox)).collect();
    let mut trial = doc.clone();
    let count: usize = trial
        .containers
        .iter_mut()
        .map(|c| arrange(c, &doc.edges, &boxes, config, clear_header, doc.direction))
        .sum();
    // A single split–join already contributes two hubs.
    (count >= 2).then_some(trial)
}

fn arrange(
    frame: &mut ContainerSpec,
    edges: &[EdgeSpec],
    boxes: &BTreeMap<&str, Rect>,
    config: &LayoutConfig,
    clear_header: bool,
    inherited: FlowDirection,
) -> usize {
    if frame.grid.is_some() || frame.near.is_some() {
        return 0;
    }
    let direction = frame.direction.unwrap_or(inherited);
    let nested = frame
        .containers
        .iter_mut()
        .map(|c| arrange(c, edges, boxes, config, clear_header, direction))
        .sum();
    // A rearranged child's measured extent can change. Let the parent repack it.
    if nested != 0
        || frame.nodes.iter().any(|n| n.near.is_some())
        || frame.containers.iter().any(|c| c.near.is_some())
    {
        return nested;
    }
    let ids: Vec<_> = frame
        .nodes
        .iter()
        .map(|n| n.id.as_str())
        .chain(frame.containers.iter().map(|c| c.id.as_str()))
        .collect();
    if ids.len() < 3 {
        return 0;
    }
    let owner = |endpoint: &str| {
        ids.iter().position(|&id| {
            endpoint == id
                || endpoint
                    .strip_prefix(id)
                    .is_some_and(|tail| tail.starts_with('.'))
        })
    };
    let mut neighbors = vec![BTreeMap::new(); ids.len()];
    for edge in edges {
        let (Some(src), Some(dst)) = (owner(&edge.source.node_id), owner(&edge.target.node_id))
        else {
            continue;
        };
        if src == dst {
            continue;
        }
        if !edge.directed || edge.bidirectional {
            return 0;
        }
        for (a, b, outgoing) in [(src, dst, true), (dst, src, false)] {
            let Some(adj) = neighbors.get_mut(a) else {
                return 0;
            };
            if adj
                .insert(b, outgoing)
                .is_some_and(|prior| prior != outgoing)
            {
                return 0;
            }
        }
    }

    let size = |i: usize| ids.get(i).and_then(|id| boxes.get(id)).copied();
    let split = (!clear_header)
        .then(|| split_join(&neighbors, size, direction, config))
        .flatten();
    let visibility = if !clear_header && frame.containers.is_empty() {
        visibility_fan(&neighbors, &frame.nodes, size, direction, config)
    } else {
        None
    };
    let (pins, count) = if let Some((pins, hub, breadth)) = visibility {
        let Some(spec) = frame.nodes.get_mut(hub) else {
            return 0;
        };
        if matches!(direction, FlowDirection::Left | FlowDirection::Right) {
            spec.height.get_or_insert(breadth);
        } else {
            spec.width.get_or_insert(breadth);
        }
        (pins, 2)
    } else if let Some(result) = split
        .map(|pins| (pins, 2))
        .or_else(|| fan_rows(&neighbors, size, frame.nodes.len(), config, clear_header))
    {
        result
    } else {
        return 0;
    };
    for (i, slot) in frame
        .nodes
        .iter_mut()
        .map(|n| &mut n.pinned)
        .chain(frame.containers.iter_mut().map(|c| &mut c.pinned))
        .enumerate()
    {
        if let Some(&(x, y)) = pins.get(&i) {
            *slot = Some(PinnedPosition {
                left: Some(x),
                top: Some(y),
            });
        }
    }
    count
}

type Pins = BTreeMap<usize, (f64, f64)>;

/// A visibility drawing of a directed star uses one hub bar and one clear
/// track per neighbor. Preserve authored dimensions and keep labels upright.
fn visibility_fan(
    neighbors: &[BTreeMap<usize, bool>],
    nodes: &[crate::ir::NodeSpec],
    size: impl Fn(usize) -> Option<Rect>,
    direction: FlowDirection,
    config: &LayoutConfig,
) -> Option<(Pins, usize, f64)> {
    let (hub, adj) = neighbors
        .iter()
        .enumerate()
        .find(|(_, a)| a.len() >= 3 && a.len() + 1 == nodes.len())?;
    let outgoing = *adj.values().next()?;
    let spec = nodes.get(hub)?;
    if spec.shape != crate::ir::NodeShape::Rectangle
        || !spec.ports.is_empty()
        || adj
            .iter()
            .any(|(i, out)| *out != outgoing || neighbors.get(*i).is_none_or(|a| a.len() != 1))
    {
        return None;
    }
    let horizontal = matches!(direction, FlowDirection::Left | FlowDirection::Right);
    let dimensions = |i| {
        let r = size(i)?;
        Some(if horizontal {
            (r.height, r.width)
        } else {
            (r.width, r.height)
        })
    };
    let (hub_width, hub_depth) = dimensions(hub)?;
    let mut row = Vec::new();
    let mut breadth = 0.0;
    let mut depth = 0.0_f64;
    for &i in adj.keys() {
        let (w, h) = dimensions(i)?;
        row.push((i, breadth, w, h));
        breadth += w + config.node_spacing;
        depth = depth.max(h);
    }
    let (_, left, first_w, _) = *row.first()?;
    let (_, right, last_w, _) = *row.last()?;
    let first = left + first_w * 0.5;
    let last = right + last_w * 0.5;
    let width = hub_width.max(last - first + 24.0);
    if (if horizontal { spec.height } else { spec.width }).is_some() && width > hub_width {
        return None;
    }
    let reverse = matches!(direction, FlowDirection::Left | FlowDirection::Up);
    let hub_first = outgoing != reverse;
    let pin = |cross, along| {
        if horizontal {
            (along, cross)
        } else {
            (cross, along)
        }
    };
    let hub_left = first.midpoint(last) - width * 0.5;
    let margin = (-hub_left).max(0.0);
    let mut pins = Pins::from([(
        hub,
        pin(
            hub_left + margin,
            if hub_first {
                0.0
            } else {
                depth + config.layer_spacing
            },
        ),
    )]);
    for (i, left, _, h) in row {
        let along = if hub_first {
            hub_depth + config.layer_spacing
        } else {
            depth - h
        };
        pins.insert(i, pin(left + margin, along));
    }
    Some((pins, hub, width))
}

fn fan_rows(
    neighbors: &[BTreeMap<usize, bool>],
    size: impl Fn(usize) -> Option<Rect>,
    leaf_count: usize,
    config: &LayoutConfig,
    clear_header: bool,
) -> Option<(Pins, usize)> {
    let mut pins = BTreeMap::new();
    let mut top = 0.0;
    let mut count = 0;
    for (hub, adj) in neighbors.iter().enumerate().filter(|(_, a)| a.len() >= 2) {
        let (&first, &outgoing) = adj.first_key_value()?;
        if adj
            .iter()
            .any(|(i, dir)| *dir != outgoing || neighbors.get(*i).is_none_or(|a| a.len() != 1))
        {
            return None;
        }
        let hub_box = size(hub)?;
        let mut x = 0.0;
        let mut height = 0.0_f64;
        for &i in adj.keys() {
            let b = size(i)?;
            if i != first {
                x += config
                    .node_spacing
                    .max(2.0 * super::routing::MIN_ARROW_RUN + 16.0);
            }
            pins.insert(i, (x, b.height));
            x += b.width;
            height = height.max(b.height);
        }
        let width = x.max(hub_box.width);
        let row_y = if outgoing {
            top + hub_box.height + config.layer_spacing
        } else {
            top
        };
        for &i in adj.keys() {
            if let Some((left, y)) = pins.get_mut(&i) {
                *left += (width - x) * 0.5;
                // On a join, leave a vertical approach beside the nested frame's
                // upper-left title. Keep the hub between the two outside spokes.
                if clear_header && !outgoing && hub >= leaf_count {
                    *left += config.node_spacing;
                }
                *y = row_y + (height - *y) * 0.5;
            }
        }
        let hub_y = if outgoing {
            top
        } else {
            top + height + config.layer_spacing
        };
        pins.insert(hub, ((width - hub_box.width) * 0.5, hub_y));
        top += height + hub_box.height + 2.0 * config.layer_spacing;
        count += 1;
    }
    if pins.len() != neighbors.len() {
        return None;
    }
    Some((pins, count))
}

// Work in cross-flow and along-flow coordinates until the enclosing frame is measured.
struct Block {
    width: f64,
    depth: f64,
    pins: Pins,
}

impl Block {
    fn combine(parts: Vec<Self>, parallel: bool, gap: f64) -> Option<Self> {
        parts.first()?;
        let extent = |p: &Self| if parallel { p.depth } else { p.width };
        let widest = parts.iter().map(extent).fold(0.0, f64::max);
        let mut offset = 0.0;
        let mut pins = Pins::new();
        for part in parts {
            let centered = (widest - extent(&part)) * 0.5;
            let (x, y) = if parallel {
                (offset, centered)
            } else {
                (centered, offset)
            };
            pins.extend(part.pins.into_iter().map(|(i, (u, v))| (i, (u + x, v + y))));
            offset += gap + if parallel { part.width } else { part.depth };
        }
        let length = offset - gap;
        let (width, depth) = if parallel {
            (length, widest)
        } else {
            (widest, length)
        };
        Some(Self { width, depth, pins })
    }
}

struct ForkLayout<'a> {
    neighbors: &'a [BTreeMap<usize, bool>],
    sizes: Vec<(f64, f64)>,
    seen: BTreeSet<usize>,
    config: &'a LayoutConfig,
}

impl ForkLayout<'_> {
    /// Consume a chain until the next shared join. Each nested fork consumes
    /// its own branches first, then resumes the chain at their common join.
    fn chain(&mut self, start: usize) -> Option<(Block, Option<usize>)> {
        let mut parts = Vec::new();
        let mut node = start;
        let end = loop {
            if !self.seen.insert(node) {
                return None;
            }
            let (width, depth) = *self.sizes.get(node)?;
            parts.push(Block {
                width,
                depth,
                pins: Pins::from([(node, (0.0, 0.0))]),
            });
            let outgoing: Vec<_> = self
                .neighbors
                .get(node)?
                .iter()
                .filter_map(|(&i, &out)| out.then_some(i))
                .collect();
            match outgoing.as_slice() {
                [] => break None,
                [next] => {
                    if self.incoming(*next)? > 1 {
                        break Some(*next);
                    }
                    node = *next;
                }
                branches => {
                    let mut lanes = Vec::new();
                    let mut join = None;
                    for &branch in branches {
                        if self.incoming(branch)? != 1 {
                            return None;
                        }
                        let (lane, end) = self.chain(branch)?;
                        let end = end?;
                        if join.replace(end).is_some_and(|prev| prev != end) {
                            return None;
                        }
                        lanes.push(lane);
                    }
                    node = join?;
                    if self.incoming(node)? != lanes.len() {
                        return None;
                    }
                    parts.push(Block::combine(lanes, true, self.config.node_spacing)?);
                }
            }
        };
        Some((
            Block::combine(parts, false, self.config.layer_spacing)?,
            end,
        ))
    }

    fn incoming(&self, node: usize) -> Option<usize> {
        Some(
            self.neighbors
                .get(node)?
                .values()
                .filter(|out| !**out)
                .count(),
        )
    }
}

fn split_join(
    neighbors: &[BTreeMap<usize, bool>],
    size: impl Fn(usize) -> Option<Rect>,
    direction: FlowDirection,
    config: &LayoutConfig,
) -> Option<Pins> {
    // A pipeline can start upstream of its first fork. Pure chains already
    // have a layered candidate and gain nothing from the parallel-lane trial.
    if !neighbors
        .iter()
        .any(|adj| adj.values().filter(|out| **out).nth(1).is_some())
    {
        return None;
    }
    let horizontal = matches!(direction, FlowDirection::Left | FlowDirection::Right);
    let sizes = (0..neighbors.len())
        .map(|i| {
            let b = size(i)?;
            Some(if horizontal {
                (b.height, b.width)
            } else {
                (b.width, b.height)
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut layout = ForkLayout {
        neighbors,
        sizes,
        seen: BTreeSet::new(),
        config,
    };
    let mut used = BTreeSet::new();
    let mut groups = Vec::new();
    for (entry, adj) in neighbors.iter().enumerate() {
        if adj.is_empty() || !adj.values().all(|out| *out) {
            continue;
        }
        layout.seen.clear();
        let Some((mut block, None)) = layout.chain(entry) else {
            continue;
        };
        if !layout.seen.iter().any(|&i| {
            neighbors
                .get(i)
                .is_some_and(|a| a.values().filter(|out| **out).nth(1).is_some())
        }) {
            continue;
        }
        for (i, (cross, along)) in &mut block.pins {
            if matches!(direction, FlowDirection::Left | FlowDirection::Up) {
                *along = block.depth - *along - layout.sizes.get(*i)?.1;
            }
            if horizontal {
                std::mem::swap(cross, along);
            }
        }
        if layout.seen.len() == neighbors.len() {
            return Some(block.pins);
        }
        used.extend(layout.seen.iter().copied());
        groups.push(block.pins);
    }
    if groups.is_empty() {
        return None;
    }
    let mut unchanged = Pins::new();
    for i in (0..neighbors.len()).filter(|i| !used.contains(i)) {
        let b = size(i)?;
        unchanged.insert(i, (b.x, b.y));
    }
    if !unchanged.is_empty() {
        groups.push(unchanged);
    }
    let mut blocks = Vec::new();
    for group in groups {
        let mut ids = Vec::new();
        let mut points = Vec::new();
        let mut bounds: Option<Rect> = None;
        for (i, (x, y)) in group {
            let b = size(i)?;
            let rect = Rect::new(x, y, b.width, b.height);
            bounds = Some(bounds.map_or(rect, |r| r.union(rect)));
            ids.push(i);
            points.push(crate::ir::Point::new(x, y));
        }
        let b = bounds?;
        for p in &mut points {
            p.x -= b.x;
            p.y -= b.y;
        }
        blocks.push((ids, points, b.width, b.height));
    }
    let origins = super::layered::pack_component_blocks(
        &blocks,
        neighbors.len(),
        config.layer_spacing,
        config.shaping_aspect_ratio(),
    );
    Some(
        origins
            .into_iter()
            .enumerate()
            .map(|(i, p)| (i, (p.x, p.y)))
            .collect(),
    )
}
