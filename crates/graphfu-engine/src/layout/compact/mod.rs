//! Order-preserving block compaction.
//!
//! Layered and stress placers lay sibling blocks (leaves or whole containers) out in a staircase
//! that leaves large voids: each block sits in its own layer even when nothing shares its cross
//! range. [`pack_blocks`] slides blocks toward the origin along each axis in turn as far as
//! possible, keeping the original order, non-overlap, a channel gap that grows with the number of
//! edges that must pass between neighbours, and the layer separation of connected blocks along
//! the flow axis (so edges still run with the flow).

pub(crate) mod klau_mutzel;

use std::collections::BTreeMap;

use crate::ir::FlowDirection;
use crate::ir::Point;
use crate::layout::layered::{PlaceEdge, PlaceItem};
use crate::layout::{LayoutResult, NodeLayout, scorer};

/// Extra channel gap (px) per edge incident to the two neighbouring blocks.
const GAP_PER_EDGE: f64 = 14.0;
/// Multiplier on the configured layer spacing for the minimum channel between blocks.
const BASE_GAP_FACTOR: f64 = 2.0;
/// Cap on the per-pair edge count that widens a gap.
const GAP_EDGE_CAP: usize = 40;
/// Compaction sweeps (x, y, x, y ...); the second pair picks up room freed by the first.
const SWEEPS: usize = 2;

/// Compact the blocks' `origins`.
///
/// Compact `origins` in place. `channel` scales how fast the gap between neighbours grows with
/// their edge count (`gap = base * 2 + 14 * channel * sqrt(edges)`).
/// Blocks at indices in `fixed` neither move nor constrain others.
pub fn pack_blocks(
    items: &[PlaceItem],
    origins: &mut [Point],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    base_gap: f64,
    fixed: &[bool],
    channel: f64,
) {
    pack_with_min_gaps(
        items,
        origins,
        edges,
        direction,
        base_gap,
        fixed,
        channel,
        |_, _, _| 0.0,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "the extra gap callback augments the packing inputs"
)]
pub(super) fn pack_with_min_gaps(
    items: &[PlaceItem],
    origins: &mut [Point],
    edges: &[PlaceEdge],
    direction: FlowDirection,
    base_gap: f64,
    fixed: &[bool],
    channel: f64,
    min_gap: impl Fn(usize, usize, bool) -> f64,
) {
    let n = items.len().min(origins.len());
    if n < 2 {
        return;
    }
    let mut degree = vec![0_usize; n];
    for e in edges {
        if e.src != e.dst {
            if let Some(d) = degree.get_mut(e.src) {
                *d += 1;
            }
            if let Some(d) = degree.get_mut(e.dst) {
                *d += 1;
            }
        }
    }
    let flow_horizontal = matches!(direction, FlowDirection::Right | FlowDirection::Left);
    for _ in 0..SWEEPS {
        for horizontal in [true, false] {
            compact_axis(
                items,
                origins,
                edges,
                &degree,
                base_gap,
                fixed,
                channel,
                horizontal,
                horizontal == flow_horizontal,
                &min_gap,
            );
        }
    }
}

const fn pos(p: Point, horizontal: bool) -> f64 {
    if horizontal { p.x } else { p.y }
}

const fn size(i: &PlaceItem, horizontal: bool) -> f64 {
    if horizontal { i.width } else { i.height }
}

const fn set_pos(p: &mut Point, horizontal: bool, v: f64) {
    if horizontal {
        p.x = v;
    } else {
        p.y = v;
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one compaction sweep over blocks, edges, degrees and axis flags"
)]
#[expect(
    clippy::indexing_slicing,
    reason = "every index is below n = min(items, origins) and degree has one entry per item"
)]
fn compact_axis(
    items: &[PlaceItem],
    origins: &mut [Point],
    edges: &[PlaceEdge],
    degree: &[usize],
    base_gap: f64,
    fixed: &[bool],
    channel: f64,
    horizontal: bool,
    is_flow_axis: bool,
    min_gap: &impl Fn(usize, usize, bool) -> f64,
) {
    let n = items.len().min(origins.len());
    let movable: Vec<usize> = (0..n)
        .filter(|&i| !fixed.get(i).copied().unwrap_or(false))
        .collect();
    let floor = movable
        .iter()
        .filter_map(|&i| origins.get(i).map(|p| pos(*p, horizontal)))
        .fold(f64::INFINITY, f64::min);
    if !floor.is_finite() {
        return;
    }
    let mut order = movable;
    order.sort_by(|&a, &b| {
        let (pa, pb) = (origins[a], origins[b]);
        pos(pa, horizontal)
            .total_cmp(&pos(pb, horizontal))
            .then(pos(pa, !horizontal).total_cmp(&pos(pb, !horizontal)))
    });

    let base_gap_of = |a: usize, b: usize| -> f64 {
        let d = (degree[a] + degree[b]).min(GAP_EDGE_CAP);
        #[expect(clippy::cast_precision_loss, reason = "tiny edge counts")]
        let extra = GAP_PER_EDGE * channel * (d as f64).sqrt();
        base_gap * BASE_GAP_FACTOR + extra
    };

    let mut placed: Vec<(usize, bool)> = Vec::with_capacity(order.len());
    for &idx in &order {
        let mut lower = floor;
        let mut repair_lower = floor;
        let (ci, cs) = (
            pos(origins[idx], !horizontal),
            size(&items[idx], !horizontal),
        );
        for &(j, pushed) in &placed {
            let minimum = min_gap(idx, j, horizontal);
            let gap = if minimum > 0.0 {
                minimum
            } else {
                base_gap_of(idx, j)
            };
            let (cj, cjs) = (pos(origins[j], !horizontal), size(&items[j], !horizontal));
            // Blocks whose cross ranges (widened by half a gap) overlap constrain each other.
            let overlap = ci < cj + cjs + gap * 0.5 && cj < ci + cs + gap * 0.5;
            let connected = is_flow_axis
                && edges
                    .iter()
                    .any(|e| (e.src == idx && e.dst == j) || (e.src == j && e.dst == idx));
            let end = pos(origins[j], horizontal) + size(&items[j], horizontal);
            if overlap || connected {
                lower = lower.max(end + gap);
                if pushed {
                    repair_lower = repair_lower.max(end);
                }
            }
            if minimum > 0.0 {
                repair_lower = repair_lower.max(end + minimum);
            }
        }
        let cur = pos(origins[idx], horizontal);
        let next = lower.min(cur).max(repair_lower);
        set_pos(&mut origins[idx], horizontal, next);
        placed.push((idx, next > cur));
    }
}

/// Peak number of simultaneous parallel tracks in an open gap between siblings.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChannelLoad<'a> {
    /// First block in geometric order.
    pub first: &'a str,
    /// Second block in geometric order.
    pub second: &'a str,
    /// Whether the measured separation is along the x axis.
    pub horizontal: bool,
    /// Maximum number of routes occupying the gap at one cross section.
    pub tracks: usize,
}

/// Count simultaneous routed tracks between adjacent sibling boxes.
#[must_use]
pub fn channel_loads(result: &LayoutResult) -> Vec<ChannelLoad<'_>> {
    let mut scopes = BTreeMap::new();
    for node in &result.nodes {
        scopes
            .entry(node.parent_id.as_deref())
            .or_insert_with(Vec::new)
            .push(node);
    }
    let mut loads = Vec::new();
    for horizontal in [true, false] {
        let mut tracks = Vec::new();
        for edge in &result.edges {
            for pair in edge.polyline.windows(2) {
                let [a, b] = *pair else { continue };
                let coord = pos(a, horizontal);
                if (coord - pos(b, horizontal)).abs() < 0.01 {
                    let (start, end) = (pos(a, !horizontal), pos(b, !horizontal));
                    tracks.push((coord, start.min(end), start.max(end)));
                }
            }
        }
        tracks.sort_by(|a, b| a.0.total_cmp(&b.0));
        for siblings in scopes.values() {
            let extent = |node: &NodeLayout| {
                let r = node.bbox;
                if horizontal {
                    (r.x, r.right(), r.y, r.bottom())
                } else {
                    (r.y, r.bottom(), r.x, r.right())
                }
            };
            for first in siblings {
                let (_, lo, cross_min, cross_max) = extent(first);
                for second in siblings {
                    let (hi, _, bottom, top) = extent(second);
                    let (start, end) = (bottom.max(cross_min), top.min(cross_max));
                    if hi <= lo || end <= start {
                        continue;
                    }
                    if siblings.iter().any(|other| {
                        let (a, b, c, d) = extent(other);
                        a < hi && b > lo && c < end && d > start
                    }) {
                        continue;
                    }
                    let mut events = Vec::new();
                    let index = tracks.partition_point(|t| t.0 <= lo);
                    for &(_, a, b) in tracks.iter().skip(index).take_while(|t| t.0 < hi) {
                        let (from, to) = (a.max(start), b.min(end));
                        if to > from {
                            events.extend([(from, true), (to, false)]);
                        }
                    }
                    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                    let mut peak = 0;
                    let mut active = 0usize;
                    for (_, enter) in events {
                        if enter {
                            active += 1;
                            peak = peak.max(active);
                        } else {
                            active = active.saturating_sub(1);
                        }
                    }
                    loads.push(ChannelLoad {
                        first: &first.id,
                        second: &second.id,
                        horizontal,
                        tracks: peak,
                    });
                }
            }
        }
    }
    loads
}

/// Minimum channel width by sibling pair and axis, measured in pixels.
#[derive(Default)]
pub(super) struct GapOverrides(BTreeMap<String, BTreeMap<String, [f64; 2]>>);

impl GapOverrides {
    pub(super) fn minimum(&self, a: &str, b: &str, horizontal: bool) -> f64 {
        let (a, b) = ordered_pair(a, b);
        self.0
            .get(a)
            .and_then(|row| row.get(b))
            .map_or(0.0, |&[x, y]| if horizontal { x } else { y })
    }

    fn pair(&mut self, a: &str, b: &str) -> &mut [f64; 2] {
        let (a, b) = ordered_pair(a, b);
        self.0
            .entry(a.to_owned())
            .or_default()
            .entry(b.to_owned())
            .or_default()
    }

    pub(super) fn reserve_tracks(&mut self, result: &LayoutResult) -> bool {
        let mut changed = false;
        for load in channel_loads(result) {
            let pair = self.pair(load.first, load.second);
            let [x, y] = pair;
            let axis = if load.horizontal { x } else { y };
            #[expect(clippy::cast_precision_loss, reason = "track counts fit in f64")]
            let width = 2.0 * super::routing::MIN_ARROW_RUN + 12.0 * (load.tracks as f64);
            if width > *axis {
                changed = true;
                *axis = width;
            }
        }
        changed
    }

    /// For each collision, widen the nearest gap between the obstacle's block and an
    /// endpoint's sibling block. Establish the pair at their lowest common scope.
    pub(super) fn widen_for_hits(&mut self, result: &LayoutResult, step: f64) -> bool {
        let nodes: BTreeMap<&str, &NodeLayout> = result
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        let mut affected = BTreeMap::new();
        scorer::visit_edge_node_hits(&result.nodes, &result.edges, |edge, obstacle| {
            let gap = [&edge.source, &edge.target]
                .into_iter()
                .filter_map(|endpoint| sibling_gap(obstacle, &endpoint.node_id, &nodes))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((width, a, b, horizontal)) = gap {
                let (a, b) = ordered_pair(a, b);
                affected.insert((a, b, horizontal), width);
            }
        });
        let changed = !affected.is_empty();
        for ((a, b, horizontal), width) in affected {
            let [x, y] = self.pair(a, b);
            if horizontal {
                *x = x.max(width) + step;
            } else {
                *y = y.max(width) + step;
            }
        }
        changed
    }
}

fn ordered_pair<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a <= b { (a, b) } else { (b, a) }
}

fn sibling_gap<'a>(
    obstacle: &'a NodeLayout,
    endpoint: &str,
    nodes: &BTreeMap<&str, &'a NodeLayout>,
) -> Option<(f64, &'a str, &'a str, bool)> {
    let mut obstacle_block = obstacle;
    for _ in 0..nodes.len() {
        let mut endpoint_block = *nodes.get(endpoint)?;
        for _ in 0..nodes.len() {
            if endpoint_block.parent_id == obstacle_block.parent_id {
                if endpoint_block.id == obstacle_block.id {
                    return None;
                }
                let a = obstacle_block.bbox;
                let b = endpoint_block.bbox;
                let x = (a.x - b.right()).max(b.x - a.right());
                let y = (a.y - b.bottom()).max(b.y - a.bottom());
                return [(x, true), (y, false)]
                    .into_iter()
                    .filter(|&(gap, _)| gap >= 0.0)
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(gap, horizontal)| {
                        (
                            gap,
                            obstacle_block.id.as_str(),
                            endpoint_block.id.as_str(),
                            horizontal,
                        )
                    });
            }
            let Some(parent) = endpoint_block.parent_id.as_deref() else {
                break;
            };
            endpoint_block = *nodes.get(parent)?;
        }
        obstacle_block = *nodes.get(obstacle_block.parent_id.as_deref()?)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(w: f64, h: f64) -> PlaceItem {
        PlaceItem {
            width: w,
            height: h,
        }
    }

    fn extent(items: &[PlaceItem], o: &[Point]) -> (f64, f64) {
        let w = o
            .iter()
            .zip(items)
            .map(|(p, i)| p.x + i.width)
            .fold(0.0, f64::max);
        let h = o
            .iter()
            .zip(items)
            .map(|(p, i)| p.y + i.height)
            .fold(0.0, f64::max);
        (w, h)
    }

    #[test]
    fn staircase_of_unconnected_blocks_collapses() {
        let items = vec![item(100.0, 100.0); 3];
        let mut o = vec![
            Point::new(0.0, 0.0),
            Point::new(400.0, 400.0),
            Point::new(800.0, 800.0),
        ];
        let before = extent(&items, &o);
        pack_blocks(
            &items,
            &mut o,
            &[],
            FlowDirection::Down,
            40.0,
            &[false; 3],
            4.0,
        );
        let after = extent(&items, &o);
        assert!(
            after.0 * after.1 < before.0 * before.1 * 0.5,
            "{before:?} -> {after:?}"
        );
    }

    #[test]
    fn blocks_never_overlap_and_keep_the_gap() {
        let items = vec![
            item(100.0, 80.0),
            item(120.0, 90.0),
            item(90.0, 90.0),
            item(80.0, 60.0),
        ];
        let mut o = vec![
            Point::new(0.0, 0.0),
            Point::new(300.0, 200.0),
            Point::new(150.0, 500.0),
            Point::new(600.0, 120.0),
        ];
        pack_blocks(
            &items,
            &mut o,
            &[],
            FlowDirection::Right,
            30.0,
            &[false; 4],
            4.0,
        );
        for i in 0..4 {
            for j in (i + 1)..4 {
                let sep_x = o[i].x + items[i].width <= o[j].x || o[j].x + items[j].width <= o[i].x;
                let sep_y =
                    o[i].y + items[i].height <= o[j].y || o[j].y + items[j].height <= o[i].y;
                assert!(sep_x || sep_y, "blocks {i} and {j} overlap: {o:?}");
            }
        }
    }

    #[test]
    fn connected_blocks_keep_flow_order_and_a_layer_gap() {
        let items = vec![item(100.0, 100.0); 2];
        let mut o = vec![Point::new(0.0, 0.0), Point::new(500.0, 600.0)];
        let edges = [PlaceEdge::new(0, 1, true)];
        pack_blocks(
            &items,
            &mut o,
            &edges,
            FlowDirection::Down,
            50.0,
            &[false; 2],
            4.0,
        );
        assert!(o[1].y >= o[0].y + 100.0 + 50.0, "{o:?}");
    }

    #[test]
    fn fixed_blocks_do_not_move() {
        let items = vec![item(100.0, 100.0); 2];
        let mut o = vec![Point::new(0.0, 0.0), Point::new(700.0, 700.0)];
        pack_blocks(
            &items,
            &mut o,
            &[],
            FlowDirection::Down,
            40.0,
            &[false, true],
            4.0,
        );
        assert_eq!(o[1], Point::new(700.0, 700.0));
    }
}
