//! Place repeated fans, planar visibility hubs, and parallel split–join regions.
use super::{ContainerSpec, GraphDocument, LayoutConfig, LayoutResult, PinnedPosition, Rect};
use crate::ir::{EdgeSpec, FlowDirection, NodeSpec};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Pins = BTreeMap<usize, (f64, f64)>;

/// Use local coordinates on a trial document so normal compound placement can
/// resize and pack the frames before ports and routes are recomputed.
pub(super) fn trial_document(
    doc: &GraphDocument,
    base: &LayoutResult,
    config: &LayoutConfig,
    clear_header: bool,
) -> Option<GraphDocument> {
    if !config.race_structure_variants
        || (doc.containers.is_empty() && doc.root_nodes.len() < 4)
        || doc.pinned_node_count() != 0
    {
        return None;
    }
    let boxes: BTreeMap<&str, Rect> = base
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), super::elevated_bbox(n)))
        .collect();
    let mut trial = doc.clone();
    let count: usize = if trial.containers.is_empty() {
        if clear_header || trial.root_nodes.iter().any(|n| n.near.is_some()) {
            0
        } else {
            arrange_scope(
                &mut trial.root_nodes,
                &mut [],
                &doc.edges,
                &boxes,
                config,
                false,
                doc.direction,
            )
        }
    } else {
        trial
            .containers
            .iter_mut()
            .map(|c| arrange(c, &doc.edges, &boxes, config, clear_header, doc.direction))
            .sum()
    };
    // A single split–join or visibility hub already contributes two structural anchors.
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
    let nested: usize = frame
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
    arrange_scope(
        &mut frame.nodes,
        &mut frame.containers,
        edges,
        boxes,
        config,
        clear_header,
        direction,
    )
}

fn collect_scope_graph(
    ids: &[String],
    edges: &[EdgeSpec],
) -> (Vec<BTreeMap<usize, bool>>, BTreeSet<usize>) {
    let owner = |endpoint: &str| {
        ids.iter().position(|id| {
            endpoint == id
                || endpoint
                    .strip_prefix(id.as_str())
                    .is_some_and(|tail| tail.starts_with('.'))
        })
    };
    let mut neighbors: Vec<BTreeMap<usize, bool>> = vec![BTreeMap::new(); ids.len()];
    let mut blocked = BTreeSet::new();
    for edge in edges {
        let (Some(src), Some(dst)) = (owner(&edge.source.node_id), owner(&edge.target.node_id))
        else {
            continue;
        };
        if src == dst {
            continue;
        }
        if !edge.directed || edge.bidirectional {
            blocked.insert(src);
            blocked.insert(dst);
            continue;
        }
        let conflict = neighbors
            .get(src)
            .and_then(|adj| adj.get(&dst))
            .is_some_and(|&prior| !prior)
            || neighbors
                .get(dst)
                .and_then(|adj| adj.get(&src))
                .is_some_and(|&prior| prior);
        if conflict {
            blocked.insert(src);
            blocked.insert(dst);
            continue;
        }
        if let Some(a) = neighbors.get_mut(src) {
            a.insert(dst, true);
        }
        if let Some(b) = neighbors.get_mut(dst) {
            b.insert(src, false);
        }
    }
    for &b in &blocked {
        let peers: Vec<usize> = neighbors
            .get(b)
            .map_or_default(|m| m.keys().copied().collect());
        if let Some(m) = neighbors.get_mut(b) {
            m.clear();
        }
        for p in peers {
            if let Some(pm) = neighbors.get_mut(p) {
                pm.remove(&b);
            }
        }
    }
    (neighbors, blocked)
}

fn arrange_scope(
    nodes: &mut [NodeSpec],
    containers: &mut [ContainerSpec],
    edges: &[EdgeSpec],
    boxes: &BTreeMap<&str, Rect>,
    config: &LayoutConfig,
    clear_header: bool,
    direction: FlowDirection,
) -> usize {
    let ids: Vec<String> = nodes
        .iter()
        .map(|n| n.id.clone())
        .chain(containers.iter().map(|c| c.id.clone()))
        .collect();
    if ids.len() < 3 {
        return 0;
    }
    let (neighbors, blocked) = collect_scope_graph(&ids, edges);
    let size = |i: usize| ids.get(i).and_then(|id| boxes.get(id.as_str())).copied();
    let split = (!clear_header)
        .then(|| split_join(&neighbors, &blocked, &size, direction, config))
        .flatten();
    let visibility = if !clear_header && containers.is_empty() {
        visibility_fan(&neighbors, nodes, &blocked, &size, direction, config)
    } else {
        None
    };
    let (pins, count) = if let Some((pins, hub, breadth)) = visibility {
        let Some(spec) = nodes.get_mut(hub) else {
            return 0;
        };
        if matches!(direction, FlowDirection::Left | FlowDirection::Right) {
            spec.height.get_or_insert(breadth);
        } else {
            spec.width.get_or_insert(breadth);
        }
        (pins, 2)
    } else if let Some(result) = split.map(|pins| (pins, 2)).or_else(|| {
        blocked
            .is_empty()
            .then(|| fan_rows(&neighbors, &size, nodes.len(), config, clear_header))
            .flatten()
    }) {
        result
    } else {
        return 0;
    };
    for (i, slot) in nodes
        .iter_mut()
        .map(|n| &mut n.pinned)
        .chain(containers.iter_mut().map(|c| &mut c.pinned))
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

struct SpokeItem {
    spoke: usize,
    ext: Option<usize>,
    center: f64,
    spoke_w: f64,
    spoke_h: f64,
    ext_w: f64,
    ext_h: f64,
}

struct SpokeRow {
    items: Vec<SpokeItem>,
    first_c: f64,
    last_c: f64,
    max_spoke_h: f64,
    max_ext_h: f64,
}

struct VisibilityCandidate {
    hub: usize,
    in_pairs: Vec<(usize, Option<usize>)>,
    out_pairs: Vec<(usize, Option<usize>)>,
    covered: BTreeSet<usize>,
}

fn validate_spoke_side(
    neighbors: &[BTreeMap<usize, bool>],
    blocked: &BTreeSet<usize>,
    hub: usize,
    spokes: &[usize],
    is_incoming: bool,
    disallowed: &BTreeSet<usize>,
    claimed: &mut BTreeSet<usize>,
) -> Option<Vec<(usize, Option<usize>)>> {
    let mut out = Vec::with_capacity(spokes.len());
    for &s in spokes {
        let adj = neighbors.get(s)?;
        if adj
            .get(&hub)
            .is_none_or(|&out_flag| out_flag != is_incoming)
        {
            return None;
        }
        let mut ext = None;
        for (&other, &out_flag) in adj {
            if other == hub {
                continue;
            }
            if ext.is_some()
                || out_flag == is_incoming
                || blocked.contains(&other)
                || disallowed.contains(&other)
                || !claimed.insert(other)
            {
                return None;
            }
            let ext_adj = neighbors.get(other)?;
            if ext_adj.len() != 1 || ext_adj.get(&s) != Some(&is_incoming) {
                return None;
            }
            ext = Some(other);
        }
        out.push((s, ext));
    }
    Some(out)
}

fn build_spoke_row(
    spokes: &[(usize, Option<usize>)],
    dim: &dyn Fn(usize) -> Option<(f64, f64)>,
    node_spacing: f64,
) -> Option<SpokeRow> {
    if spokes.is_empty() {
        return None;
    }
    let mut items = Vec::with_capacity(spokes.len());
    let mut cursor = 0.0_f64;
    let mut max_spoke_h = 0.0_f64;
    let mut max_ext_h = 0.0_f64;
    for &(spoke, ext) in spokes {
        let (spoke_w, spoke_h) = dim(spoke)?;
        let (ext_w, ext_h) = match ext {
            Some(e) => dim(e)?,
            None => (0.0, 0.0),
        };
        let lane_w = spoke_w.max(ext_w);
        let center = cursor + lane_w * 0.5;
        items.push(SpokeItem {
            spoke,
            ext,
            center,
            spoke_w,
            spoke_h,
            ext_w,
            ext_h,
        });
        cursor += lane_w + node_spacing;
        max_spoke_h = max_spoke_h.max(spoke_h);
        max_ext_h = max_ext_h.max(ext_h);
    }
    let first_c = items.first()?.center;
    let last_c = items.last()?.center;
    Some(SpokeRow {
        items,
        first_c,
        last_c,
        max_spoke_h,
        max_ext_h,
    })
}

fn find_visibility_candidate(
    neighbors: &[BTreeMap<usize, bool>],
    nodes: &[NodeSpec],
    blocked: &BTreeSet<usize>,
) -> Option<VisibilityCandidate> {
    for (hub, adj) in neighbors.iter().enumerate() {
        if blocked.contains(&hub) {
            continue;
        }
        let Some(spec) = nodes.get(hub) else {
            continue;
        };
        if spec.shape != crate::ir::NodeShape::Rectangle || !spec.ports.is_empty() {
            continue;
        }
        let in_spokes: Vec<usize> = adj
            .iter()
            .filter_map(|(&i, &out)| (!out).then_some(i))
            .collect();
        let out_spokes: Vec<usize> = adj
            .iter()
            .filter_map(|(&i, &out)| out.then_some(i))
            .collect();
        if in_spokes.len().max(out_spokes.len()) < 3 {
            continue;
        }
        let mut disallowed: BTreeSet<usize> = BTreeSet::from([hub]);
        disallowed.extend(in_spokes.iter().copied());
        disallowed.extend(out_spokes.iter().copied());
        let mut claimed = BTreeSet::new();
        let Some(in_pairs) = validate_spoke_side(
            neighbors,
            blocked,
            hub,
            &in_spokes,
            true,
            &disallowed,
            &mut claimed,
        ) else {
            continue;
        };
        let Some(out_pairs) = validate_spoke_side(
            neighbors,
            blocked,
            hub,
            &out_spokes,
            false,
            &disallowed,
            &mut claimed,
        ) else {
            continue;
        };
        let mut covered = disallowed;
        covered.extend(claimed);
        return Some(VisibilityCandidate {
            hub,
            in_pairs,
            out_pairs,
            covered,
        });
    }
    None
}

fn place_visibility_band(
    row: &SpokeRow,
    is_ext: bool,
    flush_far: bool,
    band_h: f64,
    y0: f64,
    along_coords: &mut BTreeMap<usize, f64>,
) {
    for item in &row.items {
        let (node, h) = match (is_ext, item.ext) {
            (false, _) => (item.spoke, item.spoke_h),
            (true, Some(e)) => (e, item.ext_h),
            (true, None) => continue,
        };
        along_coords.insert(node, if flush_far { y0 + (band_h - h) } else { y0 });
    }
}

/// A visibility drawing of a planar hub fan uses one hub bar and one clear
/// track per neighbor (including opposing spokes and 1-hop straight continuations).
fn visibility_fan(
    neighbors: &[BTreeMap<usize, bool>],
    nodes: &[NodeSpec],
    blocked: &BTreeSet<usize>,
    size: &dyn Fn(usize) -> Option<Rect>,
    direction: FlowDirection,
    config: &LayoutConfig,
) -> Option<(Pins, usize, f64)> {
    let cand = find_visibility_candidate(neighbors, nodes, blocked)?;
    let hub = cand.hub;
    let spec = nodes.get(hub)?;
    let horizontal = matches!(direction, FlowDirection::Left | FlowDirection::Right);
    let reverse = matches!(direction, FlowDirection::Left | FlowDirection::Up);
    let dim = |i: usize| {
        let r = size(i)?;
        Some(if horizontal {
            (r.height, r.width)
        } else {
            (r.width, r.height)
        })
    };
    let (hub_w, hub_h) = dim(hub)?;
    let in_row = build_spoke_row(&cand.in_pairs, &dim, config.node_spacing);
    let out_row = build_spoke_row(&cand.out_pairs, &dim, config.node_spacing);
    let in_span = in_row.as_ref().map_or(0.0, |r| r.last_c - r.first_c);
    let out_span = out_row.as_ref().map_or(0.0, |r| r.last_c - r.first_c);
    let bar_width = hub_w.max(in_span.max(out_span) + 24.0);
    if bar_width > 900.0 {
        return None;
    }
    if (if horizontal { spec.height } else { spec.width }).is_some() && bar_width > hub_w {
        return None;
    }

    let in_mid = in_row
        .as_ref()
        .map_or(0.0, |r| r.first_c.midpoint(r.last_c));
    let out_mid = out_row
        .as_ref()
        .map_or(0.0, |r| r.first_c.midpoint(r.last_c));
    let bar_center = if out_row.is_some() && in_span <= out_span {
        out_mid
    } else {
        in_mid
    };
    let hub_left = bar_center - bar_width * 0.5;
    let mut cross_coords: BTreeMap<usize, f64> = BTreeMap::from([(hub, hub_left)]);
    let mut min_cross = hub_left;
    for (row_opt, mid) in [(&in_row, in_mid), (&out_row, out_mid)] {
        let Some(row) = row_opt else { continue };
        let shift = bar_center - mid;
        for item in &row.items {
            let sx = item.center + shift - item.spoke_w * 0.5;
            min_cross = min_cross.min(sx);
            cross_coords.insert(item.spoke, sx);
            if let Some(e) = item.ext {
                let ex = item.center + shift - item.ext_w * 0.5;
                min_cross = min_cross.min(ex);
                cross_coords.insert(e, ex);
            }
        }
    }
    let margin = (-min_cross).max(0.0);

    let (first_row, second_row) = if reverse {
        (out_row.as_ref(), in_row.as_ref())
    } else {
        (in_row.as_ref(), out_row.as_ref())
    };
    let ls = config.layer_spacing;
    let mut along_y = 0.0_f64;
    let mut along_coords: BTreeMap<usize, f64> = BTreeMap::new();
    if let Some(r) = first_row {
        if r.items.iter().any(|x| x.ext.is_some()) {
            place_visibility_band(r, true, true, r.max_ext_h, along_y, &mut along_coords);
            along_y += r.max_ext_h + ls;
        }
        place_visibility_band(r, false, true, r.max_spoke_h, along_y, &mut along_coords);
        along_y += r.max_spoke_h + ls;
    }
    along_coords.insert(hub, along_y);
    along_y += hub_h;
    if let Some(r) = second_row {
        along_y += ls;
        place_visibility_band(r, false, false, r.max_spoke_h, along_y, &mut along_coords);
        if r.items.iter().any(|x| x.ext.is_some()) {
            along_y += r.max_spoke_h + ls;
            place_visibility_band(r, true, false, r.max_ext_h, along_y, &mut along_coords);
        }
    }

    let mut pins = Pins::new();
    for (&i, &cross) in &cross_coords {
        let along = *along_coords.get(&i)?;
        pins.insert(
            i,
            if horizontal {
                (along, cross + margin)
            } else {
                (cross + margin, along)
            },
        );
    }
    if cand.covered.len() == neighbors.len() {
        return Some((pins, hub, bar_width));
    }
    let mut unchanged = Pins::new();
    for i in (0..neighbors.len()).filter(|i| !cand.covered.contains(i)) {
        let b = size(i)?;
        unchanged.insert(i, (b.x, b.y));
    }
    let expanded_size = |i: usize| {
        let mut b = size(i)?;
        if i == hub {
            if horizontal {
                b.height = bar_width;
            } else {
                b.width = bar_width;
            }
        }
        Some(b)
    };
    let packed = pack_groups(
        vec![pins, unchanged],
        neighbors.len(),
        &expanded_size,
        config,
    )?;
    Some((packed, hub, bar_width))
}

fn fan_rows(
    neighbors: &[BTreeMap<usize, bool>],
    size: &dyn Fn(usize) -> Option<Rect>,
    leaf_count: usize,
    config: &LayoutConfig,
    clear_header: bool,
) -> Option<(Pins, usize)> {
    let mut pins = BTreeMap::new();
    let mut top = 0.0;
    let mut count = 0_usize;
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
        count = count.saturating_add(1);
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

fn orient_block_pins(
    pins: &mut Pins,
    depth: f64,
    sizes: &[(f64, f64)],
    direction: FlowDirection,
) -> Option<()> {
    let horizontal = matches!(direction, FlowDirection::Left | FlowDirection::Right);
    for (i, (cross, along)) in pins {
        if matches!(direction, FlowDirection::Left | FlowDirection::Up) {
            *along = depth - *along - sizes.get(*i)?.1;
        }
        if horizontal {
            std::mem::swap(cross, along);
        }
    }
    Some(())
}

fn bfs_reachable(
    neighbors: &[BTreeMap<usize, bool>],
    start: usize,
    stop: Option<usize>,
    forward: bool,
    used: &BTreeSet<usize>,
    blocked: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    let mut visited = BTreeSet::new();
    if used.contains(&start) || blocked.contains(&start) {
        return visited;
    }
    visited.insert(start);
    let mut queue = VecDeque::from([start]);
    while let Some(u) = queue.pop_front() {
        if stop.is_some_and(|s| s == u) {
            continue;
        }
        let Some(adj) = neighbors.get(u) else {
            continue;
        };
        for (&v, &out) in adj {
            if out == forward && !used.contains(&v) && !blocked.contains(&v) && visited.insert(v) {
                queue.push_back(v);
            }
        }
    }
    visited
}

fn extend_sp_leads(
    neighbors: &[BTreeMap<usize, bool>],
    used: &BTreeSet<usize>,
    blocked: &BTreeSet<usize>,
    split: usize,
    join: usize,
    region: &mut BTreeSet<usize>,
) -> usize {
    let in_count = |u: usize| {
        neighbors
            .get(u)
            .map_or(0, |a| a.values().filter(|out| !**out).count())
    };
    let out_count = |u: usize| {
        neighbors
            .get(u)
            .map_or(0, |a| a.values().filter(|out| **out).count())
    };
    let mut entry = split;
    for _ in 0..neighbors.len() {
        if in_count(entry) != 1 {
            break;
        }
        let Some(prev) = neighbors
            .get(entry)
            .and_then(|a| a.iter().find_map(|(&p, &out)| (!out).then_some(p)))
        else {
            break;
        };
        if used.contains(&prev)
            || blocked.contains(&prev)
            || region.contains(&prev)
            || out_count(prev) != 1
            || in_count(prev) > 1
        {
            break;
        }
        region.insert(prev);
        entry = prev;
    }
    let mut tail = join;
    for _ in 0..neighbors.len() {
        if out_count(tail) != 1 {
            break;
        }
        let Some(next) = neighbors
            .get(tail)
            .and_then(|a| a.iter().find_map(|(&q, &out)| out.then_some(q)))
        else {
            break;
        };
        if used.contains(&next)
            || blocked.contains(&next)
            || region.contains(&next)
            || in_count(next) != 1
            || out_count(next) > 1
        {
            break;
        }
        region.insert(next);
        tail = next;
    }
    entry
}

fn extract_sp_subgraph(
    neighbors: &[BTreeMap<usize, bool>],
    used: &mut BTreeSet<usize>,
    blocked: &BTreeSet<usize>,
    split: usize,
    sizes: &[(f64, f64)],
    direction: FlowDirection,
    config: &LayoutConfig,
) -> Option<Pins> {
    let fwd_all = bfs_reachable(neighbors, split, None, true, used, blocked);
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    for &j in &fwd_all {
        if j == split {
            continue;
        }
        let in_from_fwd = neighbors.get(j).map_or(0, |adj| {
            adj.iter()
                .filter(|&(u, out)| !*out && fwd_all.contains(u))
                .count()
        });
        if in_from_fwd < 2 {
            continue;
        }
        let fwd_stop = bfs_reachable(neighbors, split, Some(j), true, used, blocked);
        let rev_stop = bfs_reachable(neighbors, j, Some(split), false, used, blocked);
        let count = fwd_stop.intersection(&rev_stop).count();
        if count >= 4 {
            candidates.push((count, j));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, join) in candidates {
        let fwd_stop = bfs_reachable(neighbors, split, Some(join), true, used, blocked);
        let rev_stop = bfs_reachable(neighbors, join, Some(split), false, used, blocked);
        let mut region: BTreeSet<usize> = fwd_stop.intersection(&rev_stop).copied().collect();
        if region.len() < 4 {
            continue;
        }
        let entry = extend_sp_leads(neighbors, used, blocked, split, join, &mut region);
        let mut sub_neighbors: Vec<BTreeMap<usize, bool>> = vec![BTreeMap::new(); neighbors.len()];
        for &u in &region {
            let Some(adj) = neighbors.get(u) else {
                continue;
            };
            let filtered: BTreeMap<usize, bool> = adj
                .iter()
                .filter(|(v, _)| region.contains(v))
                .map(|(&v, &out)| (v, out))
                .collect();
            if let Some(slot) = sub_neighbors.get_mut(u) {
                *slot = filtered;
            }
        }
        let has_fork = sub_neighbors
            .iter()
            .any(|a| a.values().filter(|out| **out).nth(1).is_some());
        if !has_fork {
            continue;
        }
        let mut layout = ForkLayout {
            neighbors: &sub_neighbors,
            sizes: sizes.to_vec(),
            seen: BTreeSet::new(),
            config,
        };
        let Some((mut block, None)) = layout.chain(entry) else {
            continue;
        };
        if layout.seen != region {
            continue;
        }
        orient_block_pins(&mut block.pins, block.depth, sizes, direction)?;
        used.extend(region);
        return Some(block.pins);
    }
    None
}

fn pack_groups(
    groups: Vec<Pins>,
    total_items: usize,
    size: &dyn Fn(usize) -> Option<Rect>,
    config: &LayoutConfig,
) -> Option<Pins> {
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
        total_items,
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

fn split_join(
    neighbors: &[BTreeMap<usize, bool>],
    blocked: &BTreeSet<usize>,
    size: &dyn Fn(usize) -> Option<Rect>,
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
        sizes: sizes.clone(),
        seen: BTreeSet::new(),
        config,
    };
    let mut used = BTreeSet::new();
    let mut groups = Vec::new();
    for (entry, adj) in neighbors.iter().enumerate() {
        if blocked.contains(&entry) || adj.is_empty() || !adj.values().all(|out| *out) {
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
        orient_block_pins(&mut block.pins, block.depth, &sizes, direction)?;
        if layout.seen.len() == neighbors.len() {
            return Some(block.pins);
        }
        used.extend(layout.seen.iter().copied());
        groups.push(block.pins);
    }
    for (split, adj) in neighbors.iter().enumerate() {
        if used.contains(&split)
            || blocked.contains(&split)
            || adj.values().filter(|out| **out).nth(1).is_none()
        {
            continue;
        }
        if let Some(pins) = extract_sp_subgraph(
            neighbors, &mut used, blocked, split, &sizes, direction, config,
        ) {
            groups.push(pins);
        }
    }
    if groups.is_empty() {
        return None;
    }
    if groups.len() == 1 && used.len() == neighbors.len() {
        return groups.into_iter().next();
    }
    let mut unchanged = Pins::new();
    for i in (0..neighbors.len()).filter(|i| !used.contains(i)) {
        let b = size(i)?;
        unchanged.insert(i, (b.x, b.y));
    }
    if !unchanged.is_empty() {
        groups.push(unchanged);
    }
    pack_groups(groups, neighbors.len(), size, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        ContainerSpec, EdgeVisualStyle, EndpointRef, FlowDirection, NodeShape, VisualStyle,
    };
    use crate::layout::{LayoutEngine, PortfolioEngine};

    fn node(id: &str, label: &str) -> NodeSpec {
        NodeSpec {
            id: id.to_owned(),
            label: label.to_owned(),
            shape: NodeShape::Rectangle,
            width: None,
            height: None,
            near: None,
            pinned: None,
            ports: Vec::new(),
            detail_lines: Vec::new(),
            style: VisualStyle::default(),
        }
    }

    fn edges(pairs: &[(&str, &str)]) -> Vec<EdgeSpec> {
        pairs
            .iter()
            .enumerate()
            .map(|(index, &(source, target))| EdgeSpec {
                id: format!("e{index}"),
                source: EndpointRef::node(source),
                target: EndpointRef::node(target),
                label: None,
                directed: true,
                bidirectional: false,
                style: EdgeVisualStyle::default(),
            })
            .collect()
    }

    #[test]
    fn split_join_extracts_region_with_cross_links_and_unrelated_nodes() {
        let names = [
            "split", "step1", "step2", "join", "fast", "audit", "config", "mon1", "mon2",
        ];
        let mut links = edges(&[
            ("pipe.split", "pipe.step1"),
            ("pipe.step1", "pipe.step2"),
            ("pipe.step2", "pipe.join"),
            ("pipe.split", "pipe.fast"),
            ("pipe.fast", "pipe.join"),
            ("pipe.step1", "pipe.audit"),
            ("pipe.config", "pipe.fast"),
            ("pipe.mon1", "pipe.mon2"),
        ]);
        links.last_mut().unwrap().bidirectional = true;
        let doc = GraphDocument {
            direction: FlowDirection::Down,
            containers: vec![ContainerSpec {
                id: "pipe".to_owned(),
                label: "pipe".to_owned(),
                direction: None,
                grid: None,
                near: None,
                pinned: None,
                style: VisualStyle::default(),
                nodes: names.map(|id| node(&format!("pipe.{id}"), id)).into(),
                containers: Vec::new(),
            }],
            edges: links,
            ..GraphDocument::default()
        };
        let base = PortfolioEngine
            .layout(
                &doc,
                &LayoutConfig {
                    race_structure_variants: false,
                    ..LayoutConfig::default()
                },
            )
            .unwrap();
        let trial = trial_document(&doc, &base, &LayoutConfig::default(), false)
            .expect("should extract SP region despite cross-links and bidirectional monitor");
        let pipe = &trial.containers[0];
        let pin = |id: &str| {
            pipe.nodes
                .iter()
                .find(|n| n.id == format!("pipe.{id}"))
                .unwrap()
                .pinned
                .unwrap()
        };
        let rect = |id: &str| {
            let p = pin(id);
            let orig = base
                .nodes
                .iter()
                .find(|n| n.id == format!("pipe.{id}"))
                .unwrap()
                .bbox;
            Rect::new(p.left.unwrap(), p.top.unwrap(), orig.width, orig.height)
        };
        let r_split = rect("split");
        let r_step1 = rect("step1");
        let r_step2 = rect("step2");
        let r_fast = rect("fast");
        let r_join = rect("join");
        assert!(
            (r_split.center().x - r_join.center().x).abs() < 1e-6,
            "split and join centers must align: split={r_split:?} join={r_join:?}"
        );
        assert!(
            r_fast.center().y > r_step1.center().y && r_fast.center().y < r_step2.center().y,
            "fast lane should center beside step1..step2: fast={r_fast:?} s1={r_step1:?} s2={r_step2:?}"
        );
        let sp_bounds = r_split
            .union(r_step1)
            .union(r_step2)
            .union(r_fast)
            .union(r_join);
        for extra in ["audit", "config", "mon1", "mon2"] {
            let r_ext = rect(extra);
            assert!(
                !sp_bounds.overlaps_with_margin(r_ext, 1.0),
                "{extra} ({r_ext:?}) overlapped SP bounds ({sp_bounds:?})"
            );
        }
    }

    #[test]
    fn visibility_fan_handles_flat_two_sided_broker_with_continuation() {
        let mut doc = GraphDocument {
            direction: FlowDirection::Down,
            root_nodes: ["producer", "broker", "w1", "w2", "w3", "store"]
                .map(|id| node(id, id))
                .into(),
            edges: edges(&[
                ("producer", "broker"),
                ("broker", "w1"),
                ("broker", "w2"),
                ("broker", "w3"),
                ("w2", "store"),
            ]),
            ..GraphDocument::default()
        };
        let labels = ["Short", "Medium Worker Node", "Another Worker"];
        for (link, label) in doc.edges.iter_mut().skip(1).zip(labels) {
            link.label = Some(label.to_owned());
        }
        let base = PortfolioEngine
            .layout(
                &doc,
                &LayoutConfig {
                    race_structure_variants: false,
                    ..LayoutConfig::default()
                },
            )
            .unwrap();
        let trial = trial_document(&doc, &base, &LayoutConfig::default(), false)
            .expect("should build flat visibility fan trial");
        let laid = PortfolioEngine
            .layout(&trial, &LayoutConfig::default())
            .unwrap();
        let broker = laid.nodes.iter().find(|n| n.id == "broker").unwrap().bbox;
        let producer = laid.nodes.iter().find(|n| n.id == "producer").unwrap().bbox;
        let store = laid.nodes.iter().find(|n| n.id == "store").unwrap().bbox;
        let w2 = laid.nodes.iter().find(|n| n.id == "w2").unwrap().bbox;
        assert!(
            broker.width > 200.0,
            "broker should expand into hub bar: {broker:?}"
        );
        assert!(
            producer.center().x >= broker.x + 8.0 && producer.center().x <= broker.right() - 8.0,
            "producer must align above broker: {producer:?} vs {broker:?}"
        );
        assert!(
            (store.center().x - w2.center().x).abs() < 2.0,
            "store must align directly beneath w2: {store:?} vs {w2:?}"
        );
        for i in 0..laid.nodes.len() {
            for j in (i + 1)..laid.nodes.len() {
                assert!(
                    !laid.nodes[i]
                        .bbox
                        .overlaps_with_margin(laid.nodes[j].bbox, 1.0),
                    "node overlap: {:?} vs {:?}",
                    laid.nodes[i].id,
                    laid.nodes[j].id
                );
            }
        }
    }
}
