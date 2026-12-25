//! Port border placement, obstacle-avoiding orthogonal corridor routing, and label placement.

use crate::num::Cast as _;
use crate::num::Portable;
mod bend_budget;
mod channel;
pub(super) mod metro;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use crate::ir::{EdgeSpec, NodeShape, NodeSpec, Point, PortSide, Rect};
use crate::layout::hierarchy::{EdgeBorderPlan, crosses_border_on_side};
use crate::layout::nudge::measure_route_defects;
use crate::layout::sizing::estimate_text_box;
use crate::layout::{EdgeLayout, NodeLayout, PortLayout};

const MAX_STUB_LEN: f64 = 16.0;
const BEND_PENALTY: f64 = 32.0;
/// Obstacle penalty in [`RoutingMode::Hardened`]: high enough that a long detour beats a cut.
const OBSTACLE_PENALTY_HARDENED: f64 = 40_000.0;
/// Obstacle penalty in [`RoutingMode::Standard`].
const OBSTACLE_PENALTY_STANDARD: f64 = 1800.0;
const CROSSING_PENALTY: f64 = 360.0;
const COLLINEAR_PENALTY_PER_PX: f64 = 14.0;

/// How hard the router works to keep edges out of nodes.
///
/// [`RoutingMode::Standard`] draws the shortest clean-looking routes but can leave an edge cutting
/// a node in tight layouts. [`RoutingMode::Hardened`] adds the defect-elimination passes (a much
/// higher obstacle penalty, wider escalation, perimeter tracks, clamped endpoint repair and
/// hit-guarded nudging); it removes those cuts but reroutes edges that were already clean, often
/// into longer, more tangled paths. Callers route in `Standard` first and fall back to `Hardened`
/// only when an edge still cuts a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoutingMode {
    Standard,
    Hardened,
}

thread_local! {
    static ROUTING_MODE: std::cell::Cell<RoutingMode> =
        const { std::cell::Cell::new(RoutingMode::Hardened) };
}

/// Run `f` with the router in `mode`, restoring the previous mode afterwards.
pub(crate) fn with_routing_mode<T>(mode: RoutingMode, f: impl FnOnce() -> T) -> T {
    let prev = ROUTING_MODE.with(|m| m.replace(mode));
    let out = f();
    ROUTING_MODE.with(|m| m.set(prev));
    out
}

thread_local! {
    static CLASSIC_ROUTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with the stage 4 router ([`crate::layout::LayoutConfig::classic_routing`]): per-cluster
/// bus ordering, angle-sorted face slots, the stage 4 side choice and arrow-run sliding, and no
/// bend budgets or late collinear cleanup. Restores the previous setting afterwards.
pub(crate) fn with_classic_routing<T>(classic: bool, f: impl FnOnce() -> T) -> T {
    let prev = CLASSIC_ROUTING.with(|m| m.replace(classic));
    let out = f();
    CLASSIC_ROUTING.with(|m| m.set(prev));
    out
}

/// Whether the router is currently drawing with the stage 4 passes (see [`with_classic_routing`]).
pub(crate) fn classic_routing() -> bool {
    CLASSIC_ROUTING.with(std::cell::Cell::get)
}

/// Whether the router is currently in [`RoutingMode::Hardened`].
pub(crate) fn hardened() -> bool {
    ROUTING_MODE.with(std::cell::Cell::get) == RoutingMode::Hardened
}

fn obstacle_penalty() -> f64 {
    if hardened() {
        OBSTACLE_PENALTY_HARDENED
    } else {
        OBSTACLE_PENALTY_STANDARD
    }
}

/// Place every explicit port strictly on its owner node perimeter.
#[must_use]
pub fn place_ports(
    node_specs: &BTreeMap<String, &NodeSpec>,
    nodes: &[NodeLayout],
) -> Vec<PortLayout> {
    let mut ports = Vec::new();
    for node in nodes {
        if node.is_container {
            continue;
        }
        let Some(spec) = node_specs.get(node.id.as_str()) else {
            continue;
        };
        if spec.ports.is_empty() {
            continue;
        }

        let mut by_side: [Vec<&crate::ir::PortSpec>; 4] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for port in &spec.ports {
            let bucket = side_index(port.side);
            if let Some(list) = by_side.get_mut(bucket) {
                list.push(port);
            }
        }
        for list in &mut by_side {
            list.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        }

        for list in by_side {
            let count = list.len();
            for (rank, port_spec) in list.into_iter().enumerate() {
                let pos = if spec.shape == NodeShape::SqlTable {
                    sql_table_port_position(
                        node.bbox,
                        port_spec.side,
                        port_spec.order,
                        spec.ports.len(),
                    )
                } else {
                    evenly_spaced_border_point(node.bbox, port_spec.side, rank, count)
                };
                ports.push(PortLayout {
                    node_id: node.id.clone(),
                    port_id: port_spec.id.clone(),
                    side: port_spec.side,
                    position: pos,
                });
            }
        }
    }
    ports
}

const fn side_index(side: PortSide) -> usize {
    match side {
        PortSide::Top => 0,
        PortSide::Bottom => 1,
        PortSide::Left => 2,
        PortSide::Right => 3,
    }
}

fn evenly_spaced_border_point(bbox: Rect, side: PortSide, rank: usize, count: usize) -> Point {
    let frac = (rank.saturating_add(1).to_f64()) / (count.saturating_add(1).to_f64());
    match side {
        PortSide::Top => Point::new(bbox.x + bbox.width * frac, bbox.y),
        PortSide::Bottom => Point::new(bbox.x + bbox.width * frac, bbox.bottom()),
        PortSide::Left => Point::new(bbox.x, bbox.y + bbox.height * frac),
        PortSide::Right => Point::new(bbox.right(), bbox.y + bbox.height * frac),
    }
}

fn sql_table_port_position(bbox: Rect, side: PortSide, row_idx: usize, total_rows: usize) -> Point {
    let frac = (row_idx.saturating_add(1).to_f64()) / (total_rows.saturating_add(1).to_f64());
    let header = 32.0_f64.min(bbox.height * 0.45);
    let body_h = (bbox.height - header).max(8.0);
    let y = (bbox.y + header + body_h * frac).clamp(bbox.y + 4.0, bbox.bottom() - 4.0);
    match side {
        PortSide::Left => Point::new(bbox.x, y),
        PortSide::Right => Point::new(bbox.right(), y),
        PortSide::Top => Point::new(bbox.x + bbox.width * frac, bbox.y),
        PortSide::Bottom => Point::new(bbox.x + bbox.width * frac, bbox.bottom()),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Segment {
    pub(crate) a: Point,
    pub(crate) b: Point,
}

impl Segment {
    pub(crate) fn is_horizontal(self) -> bool {
        (self.a.y - self.b.y).abs() <= 1e-4
    }
}

pub(crate) struct EdgeEndpointPlan<'a> {
    pub(crate) edge: &'a EdgeSpec,
    pub(crate) src_port: Option<&'a PortLayout>,
    pub(crate) dst_port: Option<&'a PortLayout>,
    pub(crate) src_pt_override: Option<Point>,
    pub(crate) dst_pt_override: Option<Point>,
    pub(crate) src_side: PortSide,
    pub(crate) dst_side: PortSide,
    pub(crate) src_slot: usize,
    pub(crate) dst_slot: usize,
    pub(crate) direct_coord: Option<f64>,
    pub(crate) border_plan: Option<&'a EdgeBorderPlan>,
    clear_fan_lane: bool,
}

/// Check whether `candidate_ancestor` is equal to or encloses `descendant`.
#[must_use]
pub fn is_ancestor_or_same(
    parent_of: &BTreeMap<&str, Option<&str>>,
    descendant: &str,
    candidate_ancestor: &str,
) -> bool {
    let mut cur = Some(descendant);
    for _ in 0..=parent_of.len() {
        let Some(id) = cur else {
            return false;
        };
        if id == candidate_ancestor {
            return true;
        }
        cur = parent_of.get(id).copied().flatten();
    }
    false
}

fn shrink_rect(r: Rect, inset: f64) -> Option<Rect> {
    let w = r.width - 2.0 * inset;
    let h = r.height - 2.0 * inset;
    if w > 1.0 && h > 1.0 {
        Some(Rect::new(r.x + inset, r.y + inset, w, h))
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct FaceSlotEntry {
    angle_key: f64,
    span: f64,
    plan_idx: usize,
    is_src: bool,
    cyclic_band: i8,
    cyclic_coord: f64,
    target_axis_coord: f64,
}

/// Order face-slot entries by angle, then span, then plan index.
///
/// Angles are compared at `1e-3` resolution. Quantising first keeps this a strict weak ordering
/// (an epsilon comparison on raw floats is non-transitive and makes `sort_by` panic).
fn face_slot_order(a: &FaceSlotEntry, b: &FaceSlotEntry) -> Ordering {
    let (qa, qb) = ((a.angle_key * 1e3).round(), (b.angle_key * 1e3).round());
    if qa.total_cmp(&qb) != Ordering::Equal {
        return qa.total_cmp(&qb);
    }
    let span_cmp = if qa < 0.0 {
        b.span.total_cmp(&a.span)
    } else {
        a.span.total_cmp(&b.span)
    };
    span_cmp.then_with(|| a.plan_idx.cmp(&b.plan_idx))
}

/// Planar cyclic ordering along one face of a node (Jordan-curve non-crossing order).
///
/// Peers strictly in front of the face (`band == 0`) sort directly by their perpendicular axis
/// coordinate (`x` for Top/Bottom, `y` for Left/Right) so unequal-length parallel branches do not
/// suffer `atan2` distance-ratio inversions. Peers wrapping behind a low/high corner (`band = -1/+1`)
/// nest concentrically around that corner (`slot 0` and `slot last` wrap tightest).
fn face_cyclic_key(bbox: Rect, other_pt: Point, side: PortSide) -> (i8, f64, f64) {
    let c = bbox.center();
    match side {
        PortSide::Left => {
            if other_pt.x < bbox.x {
                (0, other_pt.y, other_pt.y)
            } else if other_pt.y < c.y {
                (-1, other_pt.x - bbox.x, other_pt.y)
            } else {
                (1, -(other_pt.x - bbox.x), other_pt.y)
            }
        }
        PortSide::Right => {
            if other_pt.x > bbox.right() {
                (0, other_pt.y, other_pt.y)
            } else if other_pt.y < c.y {
                (-1, bbox.right() - other_pt.x, other_pt.y)
            } else {
                (1, -(bbox.right() - other_pt.x), other_pt.y)
            }
        }
        PortSide::Top => {
            if other_pt.y < bbox.y {
                (0, other_pt.x, other_pt.x)
            } else if other_pt.x < c.x {
                (-1, other_pt.y - bbox.y, other_pt.x)
            } else {
                (1, -(other_pt.y - bbox.y), other_pt.x)
            }
        }
        PortSide::Bottom => {
            if other_pt.y > bbox.bottom() {
                (0, other_pt.x, other_pt.x)
            } else if other_pt.x < c.x {
                (-1, bbox.bottom() - other_pt.y, other_pt.x)
            } else {
                (1, -(bbox.bottom() - other_pt.y), other_pt.x)
            }
        }
    }
}

fn face_cyclic_order(a: &FaceSlotEntry, b: &FaceSlotEntry) -> Ordering {
    a.cyclic_band
        .cmp(&b.cyclic_band)
        .then_with(|| {
            let qa = (a.cyclic_coord * 1e2).round();
            let qb = (b.cyclic_coord * 1e2).round();
            qa.total_cmp(&qb)
        })
        .then_with(|| match a.cyclic_band.cmp(&0) {
            Ordering::Less => a.span.total_cmp(&b.span),
            Ordering::Greater => b.span.total_cmp(&a.span),
            Ordering::Equal => {
                let (qa, qb) = ((a.angle_key * 1e3).round(), (b.angle_key * 1e3).round());
                qa.total_cmp(&qb).then_with(|| a.span.total_cmp(&b.span))
            }
        })
        .then_with(|| a.plan_idx.cmp(&b.plan_idx))
}

fn dynamic_sql_port_attachment(
    owner: &NodeLayout,
    port: Option<&PortLayout>,
    other_center: Point,
) -> (Option<PortSide>, Option<Point>) {
    let Some(p) = port else {
        return (None, None);
    };
    if owner.shape != NodeShape::SqlTable {
        return (Some(p.side), None);
    }
    let owner_cx = owner.bbox.center().x;
    let eff_side = if other_center.x < owner_cx - 8.0 {
        PortSide::Left
    } else if other_center.x > owner_cx + 8.0 {
        PortSide::Right
    } else {
        p.side
    };
    let x = match eff_side {
        PortSide::Left => owner.bbox.x,
        PortSide::Right => owner.bbox.right(),
        PortSide::Top | PortSide::Bottom => p.position.x,
    };
    (Some(eff_side), Some(Point::new(x, p.position.y)))
}

fn face_angle_key(node_center: Point, other_pt: Point, side: PortSide) -> f64 {
    match side {
        PortSide::Bottom => (other_pt.x - node_center.x).det_atan2(other_pt.y - node_center.y),
        PortSide::Top => (other_pt.x - node_center.x).det_atan2(node_center.y - other_pt.y),
        PortSide::Right => (other_pt.y - node_center.y).det_atan2(other_pt.x - node_center.x),
        PortSide::Left => (other_pt.y - node_center.y).det_atan2(node_center.x - other_pt.x),
    }
}

const fn face_center(bbox: Rect, side: PortSide) -> Point {
    match side {
        PortSide::Left => Point::new(bbox.x, bbox.center().y),
        PortSide::Right => Point::new(bbox.right(), bbox.center().y),
        PortSide::Top => Point::new(bbox.center().x, bbox.y),
        PortSide::Bottom => Point::new(bbox.center().x, bbox.bottom()),
    }
}

fn build_edge_endpoint_plan<'a>(
    edge: &'a EdgeSpec,
    border_plan: Option<&'a EdgeBorderPlan>,
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    port_map: &BTreeMap<(&'a str, &'a str), &'a PortLayout>,
) -> Option<EdgeEndpointPlan<'a>> {
    let src_n = node_map
        .get(edge.source.node_id.as_str())
        .and_then(|&i| nodes.get(i))?;
    let dst_n = node_map
        .get(edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))?;

    let src_port = edge
        .source
        .port_id
        .as_deref()
        .and_then(|pid| port_map.get(&(edge.source.node_id.as_str(), pid)).copied());
    let dst_port = edge
        .target
        .port_id
        .as_deref()
        .and_then(|pid| port_map.get(&(edge.target.node_id.as_str(), pid)).copied());

    let (mut fixed_src_side, mut src_pt_override) =
        dynamic_sql_port_attachment(src_n, src_port, dst_n.bbox.center());
    let (mut fixed_dst_side, mut dst_pt_override) =
        dynamic_sql_port_attachment(dst_n, dst_port, src_n.bbox.center());

    if src_n.is_container
        && src_port.is_none()
        && let Some(sb) = border_plan
            .and_then(|bp| bp.src_border.as_ref())
            .filter(|b| b.container_id == src_n.id)
    {
        fixed_src_side = Some(sb.side);
        src_pt_override = Some(sb.position);
    }
    if dst_n.is_container
        && dst_port.is_none()
        && let Some(db) = border_plan
            .and_then(|bp| bp.dst_border.as_ref())
            .filter(|b| b.container_id == dst_n.id)
    {
        fixed_dst_side = Some(db.side);
        dst_pt_override = Some(db.position);
    }

    let (mut src_side, mut dst_side, direct_coord) = if let (Some(ss), Some(ds)) =
        (fixed_src_side, fixed_dst_side)
    {
        (ss, ds, None)
    } else {
        let obstacles = collect_edge_obstacles(
            nodes,
            parent_of,
            src_n.id.as_str(),
            dst_n.id.as_str(),
            src_n.bbox,
            dst_n.bbox,
        );
        let (mut s_side, mut d_side, dc, clean_l_corner) = choose_best_sides(
            src_n.bbox,
            dst_n.bbox,
            fixed_src_side.zip(src_pt_override.or_else(|| src_port.map(|p| p.position))),
            fixed_dst_side.zip(dst_pt_override.or_else(|| dst_port.map(|p| p.position))),
            &obstacles,
        );
        if dc.is_none()
            && !src_n.is_container
            && !dst_n.is_container
            && fixed_src_side.is_none()
            && fixed_dst_side.is_none()
            && let Some(bp) = border_plan
            && (!clean_l_corner || bp.strictly_facing)
        {
            if let Some(sb) = &bp.src_border
                && sb.side != s_side
                && nearest_ahead_clearance(face_center(src_n.bbox, sb.side), sb.side, &obstacles)
                    >= 12.0
            {
                s_side = sb.side;
            }
            if let Some(db) = &bp.dst_border
                && db.side != d_side
                && nearest_ahead_clearance(face_center(dst_n.bbox, db.side), db.side, &obstacles)
                    >= 12.0
            {
                d_side = db.side;
            }
        }
        (s_side, d_side, dc)
    };
    if let Some(ss) = fixed_src_side {
        src_side = ss;
    }
    if let Some(ds) = fixed_dst_side {
        dst_side = ds;
    }

    Some(EdgeEndpointPlan {
        edge,
        src_port,
        dst_port,
        src_pt_override,
        dst_pt_override,
        src_side,
        dst_side,
        src_slot: 0,
        dst_slot: 0,
        direct_coord,
        border_plan,
        clear_fan_lane: true,
    })
}

fn prepare_endpoint_plans<'a>(
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    port_map: &BTreeMap<(&'a str, &'a str), &'a PortLayout>,
    edges: &'a [EdgeSpec],
    border_plans: &'a [EdgeBorderPlan],
) -> (Vec<EdgeEndpointPlan<'a>>, BTreeMap<(&'a str, usize), usize>) {
    let mut plans: Vec<EdgeEndpointPlan<'a>> = edges
        .iter()
        .enumerate()
        .filter_map(|(edge_idx, edge)| {
            build_edge_endpoint_plan(
                edge,
                border_plans.get(edge_idx),
                nodes,
                node_map,
                parent_of,
                port_map,
            )
        })
        .collect();

    // Group unported attachments by `(node_id, side)` and sort angularly to prevent fan-out crossings.
    let mut groups: BTreeMap<(&'a str, usize), Vec<FaceSlotEntry>> = BTreeMap::new();
    for (p_idx, plan) in plans.iter().enumerate() {
        let src_bbox = node_map
            .get(plan.edge.source.node_id.as_str())
            .and_then(|&i| nodes.get(i))
            .map_or_else(Rect::default, |n| n.bbox);
        let dst_bbox = node_map
            .get(plan.edge.target.node_id.as_str())
            .and_then(|&i| nodes.get(i))
            .map_or_else(Rect::default, |n| n.bbox);
        let sc = src_bbox.center();
        let dc = dst_bbox.center();
        let src_target_pt = plan
            .dst_pt_override
            .or_else(|| plan.dst_port.map(|p| p.position))
            .unwrap_or(dc);
        let dst_target_pt = plan
            .src_pt_override
            .or_else(|| plan.src_port.map(|p| p.position))
            .unwrap_or(sc);
        let span = src_target_pt.manhattan(dst_target_pt);
        if plan.src_port.is_none() {
            let (cyclic_band, cyclic_coord, target_axis_coord) =
                face_cyclic_key(src_bbox, src_target_pt, plan.src_side);
            groups
                .entry((plan.edge.source.node_id.as_str(), side_index(plan.src_side)))
                .or_default()
                .push(FaceSlotEntry {
                    angle_key: face_angle_key(sc, src_target_pt, plan.src_side),
                    span,
                    plan_idx: p_idx,
                    is_src: true,
                    cyclic_band,
                    cyclic_coord,
                    target_axis_coord,
                });
        }
        if plan.dst_port.is_none() {
            let (cyclic_band, cyclic_coord, target_axis_coord) =
                face_cyclic_key(dst_bbox, dst_target_pt, plan.dst_side);
            groups
                .entry((plan.edge.target.node_id.as_str(), side_index(plan.dst_side)))
                .or_default()
                .push(FaceSlotEntry {
                    angle_key: face_angle_key(dc, dst_target_pt, plan.dst_side),
                    span,
                    plan_idx: p_idx,
                    is_src: false,
                    cyclic_band,
                    cyclic_coord,
                    target_axis_coord,
                });
        }
    }

    let mut face_totals: BTreeMap<(&'a str, usize), usize> = BTreeMap::new();
    for ((node_id, s_idx), mut list) in groups {
        // A fan can keep straight parallel sight lines when every occupied track
        // on this face has its own coordinate. Named ports retain their slots.
        let clear_fan_lane = list.len() == 1
            || (list.len() >= 3 && {
                let mut coords: Vec<_> = list
                    .iter()
                    .filter_map(|entry| plans.get(entry.plan_idx)?.direct_coord)
                    .collect();
                coords.sort_by(f64::total_cmp);
                coords.len() == list.len()
                    && coords
                        .windows(2)
                        .all(|pair| matches!(pair, [a,b] if b-a >= 12.0))
                    && !port_map
                        .values()
                        .any(|p| p.node_id == node_id && side_index(p.side) == s_idx)
            });
        if classic_routing() {
            list.sort_by(face_slot_order);
        } else {
            list.sort_by(face_cyclic_order);
        }
        face_totals.insert((node_id, s_idx), list.len());
        let mixed_coords = if classic_routing() {
            None
        } else {
            compute_mixed_face_coords(node_id, s_idx, &list, nodes, node_map, port_map)
        };
        for (slot, entry) in list.into_iter().enumerate() {
            if let Some(plan) = plans.get_mut(entry.plan_idx) {
                plan.clear_fan_lane &= clear_fan_lane;
                let override_pt = mixed_coords.as_ref().and_then(|pts| pts.get(slot).copied());
                if entry.is_src {
                    plan.src_slot = slot;
                    if plan.src_pt_override.is_none() {
                        plan.src_pt_override = override_pt;
                    }
                } else {
                    plan.dst_slot = slot;
                    if plan.dst_pt_override.is_none() {
                        plan.dst_pt_override = override_pt;
                    }
                }
            }
        }
    }

    (plans, face_totals)
}

fn compute_mixed_face_coords(
    node_id: &str,
    s_idx: usize,
    list: &[FaceSlotEntry],
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    port_map: &BTreeMap<(&str, &str), &PortLayout>,
) -> Option<Vec<Point>> {
    let owner = node_map.get(node_id).and_then(|&i| nodes.get(i))?;
    if owner.is_container || owner.shape == NodeShape::SqlTable || list.is_empty() {
        return None;
    }
    let side = match s_idx {
        0 => PortSide::Top,
        1 => PortSide::Bottom,
        2 => PortSide::Left,
        _ => PortSide::Right,
    };
    let horiz_face = matches!(side, PortSide::Top | PortSide::Bottom);
    let mut fixed: Vec<f64> = port_map
        .values()
        .filter(|p| p.node_id == node_id && side_index(p.side) == s_idx)
        .map(|p| {
            if horiz_face {
                p.position.x
            } else {
                p.position.y
            }
        })
        .collect();
    if fixed.is_empty() {
        return None;
    }
    fixed.sort_by(f64::total_cmp);

    let (face_lo, face_hi, const_axis) = match side {
        PortSide::Top => (owner.bbox.x, owner.bbox.right(), owner.bbox.y),
        PortSide::Bottom => (owner.bbox.x, owner.bbox.right(), owner.bbox.bottom()),
        PortSide::Left => (owner.bbox.y, owner.bbox.bottom(), owner.bbox.x),
        PortSide::Right => (owner.bbox.y, owner.bbox.bottom(), owner.bbox.right()),
    };
    let side_len = (face_hi - face_lo).max(16.0);
    let margin = (8.0 / side_len).clamp(0.08, 0.22) * side_len;
    let inner_lo = face_lo + margin;
    let inner_hi = (face_hi - margin).max(inner_lo);

    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); fixed.len().saturating_add(1)];
    for (idx, entry) in list.iter().enumerate() {
        let bucket = match entry.cyclic_band {
            b if b < 0 => 0,
            b if b > 0 => fixed.len(),
            _ => fixed.partition_point(|&fc| fc < entry.target_axis_coord),
        };
        if let Some(slot_vec) = buckets.get_mut(bucket) {
            slot_vec.push(idx);
        }
    }

    let mut coords = vec![Point::default(); list.len()];
    for (b, indices) in buckets.into_iter().enumerate() {
        if indices.is_empty() {
            continue;
        }
        let lo = if b == 0 {
            inner_lo
        } else {
            fixed
                .get(b.saturating_sub(1))
                .map_or(inner_lo, |&fc| (fc + 8.0).min(inner_hi))
        };
        let hi = if b == fixed.len() {
            inner_hi
        } else {
            fixed.get(b).map_or(inner_hi, |&fc| (fc - 8.0).max(lo))
        };
        let count = indices.len();
        for (rank, slot_idx) in indices.into_iter().enumerate() {
            let frac = (rank.saturating_add(1).to_f64()) / (count.saturating_add(1).to_f64());
            let pos = lo + (hi - lo).max(0.0) * frac;
            if let Some(slot) = coords.get_mut(slot_idx) {
                *slot = if horiz_face {
                    Point::new(pos, const_axis)
                } else {
                    Point::new(const_axis, pos)
                };
            }
        }
    }
    Some(coords)
}

/// Try a one-bend budget before committing the free endpoint to a face.
/// A blocked approach falls back to the usual unrestricted obstacle router.
fn short_connection_face(
    anchor: Point,
    side: PortSide,
    free: Rect,
    preferred: PortSide,
    obstacles: &[Rect],
) -> PortSide {
    // Limit the preference to local wires. Long links share routing corridors.
    const LOCAL_SPAN: f64 = 240.0;
    if anchor.manhattan(free.center()) > LOCAL_SPAN {
        return preferred;
    }
    let horizontal = matches!(side, PortSide::Left | PortSide::Right);
    for face in [
        preferred,
        PortSide::Left,
        PortSide::Right,
        PortSide::Top,
        PortSide::Bottom,
    ] {
        let end = evenly_spaced_border_point(free, face, 0, 1);
        let same_axis = horizontal == matches!(face, PortSide::Left | PortSide::Right);
        let corner = if horizontal {
            Point::new(end.x, anchor.y)
        } else {
            Point::new(anchor.x, end.y)
        };
        let (first, last) = if same_axis {
            if corner != end {
                continue;
            }
            (end, anchor)
        } else {
            (corner, corner)
        };
        if points_outward(anchor, first, side)
            && points_outward(end, last, face)
            && anchor.manhattan(first) >= MIN_ARROW_RUN
            && end.manhattan(last) >= MIN_ARROW_RUN
            && is_completely_clean(&[anchor, first, end], obstacles, &[])
        {
            return face;
        }
    }
    preferred
}

fn choose_best_sides(
    src: Rect,
    dst: Rect,
    fixed_src: Option<(PortSide, Point)>,
    fixed_dst: Option<(PortSide, Point)>,
    obstacles: &[Rect],
) -> (PortSide, PortSide, Option<f64>, bool) {
    if classic_routing() {
        return choose_best_sides_classic(src, dst, fixed_src, fixed_dst, obstacles);
    }
    if fixed_src.is_some() || fixed_dst.is_some() {
        let (ds, dd) = choose_preferred_sides(src, dst);
        return match (fixed_src, fixed_dst) {
            (Some((side, anchor)), None) => (
                side,
                short_connection_face(anchor, side, dst, dd, obstacles),
                None,
                false,
            ),
            (None, Some((side, anchor))) => (
                short_connection_face(anchor, side, src, ds, obstacles),
                side,
                None,
                false,
            ),
            _ => (ds, dd, None, false),
        };
    }
    // Facing anchors on touching boxes can coincide, erasing the entire edge.
    let touches_y = (src.y - dst.bottom())
        .abs()
        .min((dst.y - src.bottom()).abs())
        < 0.01;
    let touches_x = (src.x - dst.right()).abs().min((dst.x - src.right()).abs()) < 0.01;
    if touches_y && src.x.max(dst.x) < src.right().min(dst.right()) {
        return (PortSide::Right, PortSide::Right, None, false);
    }
    if touches_x && src.y.max(dst.y) < src.bottom().min(dst.bottom()) {
        return (PortSide::Top, PortSide::Top, None, false);
    }

    let sc = src.center();
    let dc = dst.center();

    // 1) Try obstacle-free 0-bend vertical or horizontal alignment.
    let x_lo = src.x.max(dst.x) + 6.0;
    let x_hi = src.right().min(dst.right()) - 6.0;
    if x_hi > x_lo + 4.0 && (src.bottom() <= dst.y || dst.bottom() <= src.y) {
        let (s_side, d_side, sy, dy) = if dc.y >= sc.y {
            (PortSide::Bottom, PortSide::Top, src.bottom(), dst.y)
        } else {
            (PortSide::Top, PortSide::Bottom, src.y, dst.bottom())
        };
        for cand_x in [f64::midpoint(x_lo, x_hi), x_lo + 2.0, x_hi - 2.0] {
            let seg = Segment {
                a: Point::new(cand_x, sy),
                b: Point::new(cand_x, dy),
            };
            if segment_obstacle_penalty(seg, obstacles) == 0.0 {
                return (s_side, d_side, Some(cand_x), false);
            }
        }
    }

    let y_lo = src.y.max(dst.y) + 6.0;
    let y_hi = src.bottom().min(dst.bottom()) - 6.0;
    if y_hi > y_lo + 4.0 && (src.right() <= dst.x || dst.right() <= src.x) {
        let (s_side, d_side, sx, dx) = if dc.x >= sc.x {
            (PortSide::Right, PortSide::Left, src.right(), dst.x)
        } else {
            (PortSide::Left, PortSide::Right, src.x, dst.right())
        };
        for cand_y in [f64::midpoint(y_lo, y_hi), y_lo + 2.0, y_hi - 2.0] {
            let seg = Segment {
                a: Point::new(sx, cand_y),
                b: Point::new(dx, cand_y),
            };
            if segment_obstacle_penalty(seg, obstacles) == 0.0 {
                return (s_side, d_side, Some(cand_y), false);
            }
        }
    }

    // 2) Try clean obstacle-free 1-bend L-corner paths when boxes separate cleanly on both axes.
    if let Some(res) = choose_l_corner_sides(src, dst, obstacles) {
        return res;
    }

    let (ds, dd) = choose_preferred_sides(src, dst);
    (ds, dd, None, false)
}

fn choose_best_sides_classic(
    src: Rect,
    dst: Rect,
    fixed_src: Option<(PortSide, Point)>,
    fixed_dst: Option<(PortSide, Point)>,
    obstacles: &[Rect],
) -> (PortSide, PortSide, Option<f64>, bool) {
    if fixed_src.is_some() || fixed_dst.is_some() {
        let (ds, dd) = choose_preferred_sides(src, dst);
        return match (fixed_src, fixed_dst) {
            (Some((side, anchor)), None) => (
                side,
                short_connection_face(anchor, side, dst, dd, obstacles),
                None,
                false,
            ),
            (None, Some((side, anchor))) => (
                short_connection_face(anchor, side, src, ds, obstacles),
                side,
                None,
                false,
            ),
            _ => (ds, dd, None, false),
        };
    }
    // Facing anchors on touching boxes can coincide, erasing the entire edge.
    let touches_y = (src.y - dst.bottom())
        .abs()
        .min((dst.y - src.bottom()).abs())
        < 0.01;
    let touches_x = (src.x - dst.right()).abs().min((dst.x - src.right()).abs()) < 0.01;
    if touches_y && src.x.max(dst.x) < src.right().min(dst.right()) {
        return (PortSide::Right, PortSide::Right, None, false);
    }
    if touches_x && src.y.max(dst.y) < src.bottom().min(dst.bottom()) {
        return (PortSide::Top, PortSide::Top, None, false);
    }

    let sc = src.center();
    let dc = dst.center();

    // 1) Try obstacle-free 0-bend vertical or horizontal alignment.
    let x_lo = src.x.max(dst.x) + 6.0;
    let x_hi = src.right().min(dst.right()) - 6.0;
    if x_hi > x_lo + 4.0 && (src.bottom() <= dst.y || dst.bottom() <= src.y) {
        let (s_side, d_side, sy, dy) = if dc.y >= sc.y {
            (PortSide::Bottom, PortSide::Top, src.bottom(), dst.y)
        } else {
            (PortSide::Top, PortSide::Bottom, src.y, dst.bottom())
        };
        for cand_x in [f64::midpoint(x_lo, x_hi), x_lo + 2.0, x_hi - 2.0] {
            let seg = Segment {
                a: Point::new(cand_x, sy),
                b: Point::new(cand_x, dy),
            };
            if segment_obstacle_penalty(seg, obstacles) == 0.0 {
                return (s_side, d_side, Some(cand_x), false);
            }
        }
    }

    let y_lo = src.y.max(dst.y) + 6.0;
    let y_hi = src.bottom().min(dst.bottom()) - 6.0;
    if y_hi > y_lo + 4.0 && (src.right() <= dst.x || dst.right() <= src.x) {
        let (s_side, d_side, sx, dx) = if dc.x >= sc.x {
            (PortSide::Right, PortSide::Left, src.right(), dst.x)
        } else {
            (PortSide::Left, PortSide::Right, src.x, dst.right())
        };
        for cand_y in [f64::midpoint(y_lo, y_hi), y_lo + 2.0, y_hi - 2.0] {
            let seg = Segment {
                a: Point::new(sx, cand_y),
                b: Point::new(dx, cand_y),
            };
            if segment_obstacle_penalty(seg, obstacles) == 0.0 {
                return (s_side, d_side, Some(cand_y), false);
            }
        }
    }

    // 2) Try clean obstacle-free 1-bend L-corner paths when boxes separate cleanly on both axes.
    let sep_x = dst.x > src.right() || src.x > dst.right();
    let sep_y = dst.y > src.bottom() || src.y > dst.bottom();
    if sep_x && sep_y {
        let horiz_s = if dc.x >= sc.x {
            PortSide::Right
        } else {
            PortSide::Left
        };
        let vert_d = if dc.y >= sc.y {
            PortSide::Top
        } else {
            PortSide::Bottom
        };
        let vert_s = if dc.y >= sc.y {
            PortSide::Bottom
        } else {
            PortSide::Top
        };
        let horiz_d = if dc.x >= sc.x {
            PortSide::Left
        } else {
            PortSide::Right
        };

        let sx = if horiz_s == PortSide::Right {
            src.right()
        } else {
            src.x
        };
        let dx = if horiz_d == PortSide::Left {
            dst.x
        } else {
            dst.right()
        };
        let sy = if vert_s == PortSide::Bottom {
            src.bottom()
        } else {
            src.y
        };
        let dy = if vert_d == PortSide::Top {
            dst.y
        } else {
            dst.bottom()
        };

        // H-then-V corner `(dc.x, sc.y)`.
        let corner_hv = Point::new(dc.x, sc.y);
        if segment_obstacle_penalty(
            Segment {
                a: Point::new(sx, sc.y),
                b: corner_hv,
            },
            obstacles,
        ) == 0.0
            && segment_obstacle_penalty(
                Segment {
                    a: corner_hv,
                    b: Point::new(dc.x, dy),
                },
                obstacles,
            ) == 0.0
        {
            return (horiz_s, vert_d, None, true);
        }

        // V-then-H corner `(sc.x, dc.y)`.
        let corner_vh = Point::new(sc.x, dc.y);
        if segment_obstacle_penalty(
            Segment {
                a: Point::new(sc.x, sy),
                b: corner_vh,
            },
            obstacles,
        ) == 0.0
            && segment_obstacle_penalty(
                Segment {
                    a: corner_vh,
                    b: Point::new(dx, dc.y),
                },
                obstacles,
            ) == 0.0
        {
            return (vert_s, horiz_d, None, true);
        }
    }

    let (ds, dd) = choose_preferred_sides(src, dst);
    (ds, dd, None, false)
}

fn choose_l_corner_sides(
    src: Rect,
    dst: Rect,
    obstacles: &[Rect],
) -> Option<(PortSide, PortSide, Option<f64>, bool)> {
    let sc = src.center();
    let dc = dst.center();
    let sep_x = dst.x > src.right() || src.x > dst.right();
    let sep_y = dst.y > src.bottom() || src.y > dst.bottom();
    if !(sep_x && sep_y) {
        return None;
    }
    let horiz_s = if dc.x >= sc.x {
        PortSide::Right
    } else {
        PortSide::Left
    };
    let vert_d = if dc.y >= sc.y {
        PortSide::Top
    } else {
        PortSide::Bottom
    };
    let vert_s = if dc.y >= sc.y {
        PortSide::Bottom
    } else {
        PortSide::Top
    };
    let horiz_d = if dc.x >= sc.x {
        PortSide::Left
    } else {
        PortSide::Right
    };

    let sx = if horiz_s == PortSide::Right {
        src.right()
    } else {
        src.x
    };
    let dx = if horiz_d == PortSide::Left {
        dst.x
    } else {
        dst.right()
    };
    let sy = if vert_s == PortSide::Bottom {
        src.bottom()
    } else {
        src.y
    };
    let dy = if vert_d == PortSide::Top {
        dst.y
    } else {
        dst.bottom()
    };

    // H-then-V corner `(dc.x, sc.y)`.
    let corner_hv = Point::new(dc.x, sc.y);
    if segment_obstacle_penalty(
        Segment {
            a: Point::new(sx, sc.y),
            b: corner_hv,
        },
        obstacles,
    ) == 0.0
        && segment_obstacle_penalty(
            Segment {
                a: corner_hv,
                b: Point::new(dc.x, dy),
            },
            obstacles,
        ) == 0.0
    {
        return Some((horiz_s, vert_d, None, true));
    }

    // V-then-H corner `(sc.x, dc.y)`.
    let corner_vh = Point::new(sc.x, dc.y);
    if segment_obstacle_penalty(
        Segment {
            a: Point::new(sc.x, sy),
            b: corner_vh,
        },
        obstacles,
    ) == 0.0
        && segment_obstacle_penalty(
            Segment {
                a: corner_vh,
                b: Point::new(dx, dc.y),
            },
            obstacles,
        ) == 0.0
    {
        return Some((vert_s, horiz_d, None, true));
    }

    // Probe offset L-corners on local implicit neighbor pairs when center-to-center L hits.
    if sc.manhattan(dc) <= 300.0
        && let Some((ls, ld)) = probe_offset_l_corner(
            src,
            dst,
            (horiz_s, vert_d, vert_s, horiz_d),
            (sx, dx, sy, dy),
            obstacles,
        )
    {
        return Some((ls, ld, None, true));
    }
    None
}

fn probe_offset_l_corner(
    src: Rect,
    dst: Rect,
    sides: (PortSide, PortSide, PortSide, PortSide),
    bounds: (f64, f64, f64, f64),
    obstacles: &[Rect],
) -> Option<(PortSide, PortSide)> {
    let (horiz_s, vert_d, vert_s, horiz_d) = sides;
    let (sx, dx, sy, dy) = bounds;
    for frac_s in [0.28_f64, 0.72] {
        for frac_d in [0.28_f64, 0.72] {
            let horiz_y = src.y + src.height * frac_s;
            let turn_x = dst.x + dst.width * frac_d;
            let hv = Point::new(turn_x, horiz_y);
            if (hv.x - sx).abs() >= MIN_ARROW_RUN
                && (dy - hv.y).abs() >= MIN_ARROW_RUN
                && segment_obstacle_penalty(
                    Segment {
                        a: Point::new(sx, horiz_y),
                        b: hv,
                    },
                    obstacles,
                ) == 0.0
                && segment_obstacle_penalty(
                    Segment {
                        a: hv,
                        b: Point::new(turn_x, dy),
                    },
                    obstacles,
                ) == 0.0
            {
                return Some((horiz_s, vert_d));
            }
            let turn_vh_x = src.x + src.width * frac_s;
            let target_y = dst.y + dst.height * frac_d;
            let vh = Point::new(turn_vh_x, target_y);
            if (vh.y - sy).abs() >= MIN_ARROW_RUN
                && (dx - vh.x).abs() >= MIN_ARROW_RUN
                && segment_obstacle_penalty(
                    Segment {
                        a: Point::new(turn_vh_x, sy),
                        b: vh,
                    },
                    obstacles,
                ) == 0.0
                && segment_obstacle_penalty(
                    Segment {
                        a: vh,
                        b: Point::new(dx, target_y),
                    },
                    obstacles,
                ) == 0.0
            {
                return Some((vert_s, horiz_d));
            }
        }
    }
    None
}

/// Route all edges orthogonally around unrelated containers, leaf nodes, and own interiors,
/// separate shared corridors, collapse short jogs, rip-up defective outliers, and place edge labels.
#[must_use]
pub fn route_edges(
    nodes: &[NodeLayout],
    ports: &[PortLayout],
    edges: &[EdgeSpec],
) -> Vec<EdgeLayout> {
    route_edges_with_border_ports(nodes, ports, edges, &[])
}

/// Route all edges orthogonally while honoring placer-assigned container border ports when present.
#[must_use]
pub fn route_edges_with_border_ports(
    nodes: &[NodeLayout],
    ports: &[PortLayout],
    edges: &[EdgeSpec],
    border_plans: &[EdgeBorderPlan],
) -> Vec<EdgeLayout> {
    let node_map: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let port_map: BTreeMap<(&str, &str), &PortLayout> = ports
        .iter()
        .map(|p| ((p.node_id.as_str(), p.port_id.as_str()), p))
        .collect();

    let (plans, face_totals) =
        prepare_endpoint_plans(nodes, &node_map, &parent_of, &port_map, edges, border_plans);

    let mut order: Vec<usize> = (0..plans.len()).collect();
    order.sort_by(|&a, &b| {
        let da = approx_span(plans.get(a), &node_map, nodes);
        let db = approx_span(plans.get(b), &node_map, nodes);
        da.total_cmp(&db).then_with(|| a.cmp(&b))
    });

    let mut routed_slots: Vec<Option<EdgeLayout>> = vec![None; plans.len()];
    let mut prior_segments: Vec<Segment> = Vec::new();
    let mut col_lanes: Vec<f64> = Vec::new();
    let mut row_lanes: Vec<f64> = Vec::new();

    for idx in order {
        let Some(plan) = plans.get(idx) else {
            continue;
        };
        let layout = route_plan_entry(
            plan,
            nodes,
            &node_map,
            &parent_of,
            &face_totals,
            &prior_segments,
            &col_lanes,
            &row_lanes,
        );
        for win in layout.polyline.windows(2) {
            if let (Some(&a), Some(&b)) = (win.first(), win.get(1)) {
                let seg = Segment { a, b };
                if seg.is_horizontal() {
                    row_lanes.push(a.y);
                } else {
                    col_lanes.push(a.x);
                }
                prior_segments.push(seg);
            }
        }
        if let Some(slot) = routed_slots.get_mut(idx) {
            *slot = Some(layout);
        }
    }

    let mut routed: Vec<EdgeLayout> = routed_slots.into_iter().flatten().collect();
    crate::layout::nudge::rip_up_and_reroute(&plans, nodes, &node_map, &parent_of, &mut routed);
    crate::layout::nudge::collapse_redundant_jogs(nodes, &parent_of, &mut routed);
    if !classic_routing() {
        bend_budget::enforce_per_edge_bend_budgets(
            &plans,
            nodes,
            &node_map,
            &parent_of,
            &mut routed,
        );
    }
    crate::layout::nudge::separate_parallel_channels(nodes, &parent_of, &mut routed);
    for edge in &mut routed {
        let endpoint = |id: &str| node_map.get(id).and_then(|&i| nodes.get(i));
        if let (Some(src), Some(dst)) = (
            endpoint(&edge.source.node_id),
            endpoint(&edge.target.node_id),
        ) {
            repair_endpoint_approach(edge, src, dst, nodes, &parent_of);
        }
    }
    clear_frame_tracks(nodes, &node_map, &parent_of, &mut routed);
    channel::route_across_frames(nodes, &node_map, &parent_of, &mut routed);
    if !classic_routing() {
        crate::layout::nudge::resolve_remaining_collinear_tracks(nodes, &parent_of, &mut routed);
    }
    place_edge_labels(nodes, &parent_of, &mut routed);
    routed
}

// A frame must be permeable for edges entering it. Move an interior track
// running along its border without moving the two ports or turning a corner back on itself.
fn clear_frame_tracks(
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parents: &BTreeMap<&str, Option<&str>>,
    edges: &mut [EdgeLayout],
) {
    for idx in 0..edges.len() {
        let (before, remaining) = edges.split_at_mut(idx);
        let Some((edge, after)) = remaining.split_first_mut() else {
            continue;
        };
        if edge.polyline.len() < 4 {
            continue;
        }
        let endpoint = |id: &str| node_map.get(id).and_then(|i| nodes.get(*i));
        let (Some(src), Some(dst)) = (
            endpoint(&edge.source.node_id),
            endpoint(&edge.target.node_id),
        ) else {
            continue;
        };
        let mut context = None;
        for i in 0..edge.polyline.len().saturating_sub(3) {
            let Some(window) = edge.polyline.get_mut(i..i.saturating_add(4)) else {
                continue;
            };
            let [start, first_bend, second_bend, end] = window else {
                continue;
            };
            let horizontal = (first_bend.y - second_bend.y).abs() < 0.01;
            let clearance = |shifted_start: Point, shifted_end: Point| {
                let (fixed, lo, hi) = if horizontal {
                    (
                        shifted_start.y,
                        shifted_start.x.min(shifted_end.x),
                        shifted_start.x.max(shifted_end.x),
                    )
                } else {
                    (
                        shifted_start.x,
                        shifted_start.y.min(shifted_end.y),
                        shifted_start.y.max(shifted_end.y),
                    )
                };
                nodes
                    .iter()
                    .filter(|n| n.is_container)
                    .flat_map(|n| {
                        let bounds = n.bbox;
                        let elev = n.style.elevation.unwrap_or(0.0).max(0.0);
                        let (start, end, sides) = if horizontal {
                            let header_end = if n.label.is_empty() {
                                bounds.y
                            } else {
                                (bounds.y + 28.0).min(bounds.bottom())
                            };
                            (
                                bounds.x,
                                bounds.right() + elev,
                                [
                                    fixed.clamp(bounds.y, header_end),
                                    fixed.clamp(bounds.bottom(), bounds.bottom() + elev),
                                ],
                            )
                        } else {
                            (
                                bounds.y,
                                bounds.bottom() + elev,
                                [bounds.x, fixed.clamp(bounds.right(), bounds.right() + elev)],
                            )
                        };
                        sides
                            .into_iter()
                            .filter(move |_| hi.min(end) - lo.max(start) > 8.0)
                    })
                    .map(|side| (side - fixed).abs())
                    .fold(f64::INFINITY, f64::min)
            };
            if clearance(*first_bend, *second_bend) >= 8.0 {
                continue;
            }
            let max_elev = nodes
                .iter()
                .filter(|n| n.is_container)
                .filter_map(|n| n.style.elevation)
                .fold(0.0_f64, f64::max);
            let (obstacles, prior) = context.get_or_insert_with(|| {
                let obstacles =
                    collect_edge_obstacles(nodes, parents, &src.id, &dst.id, src.bbox, dst.bbox);
                let prior: Vec<_> = before
                    .iter()
                    .chain(after.iter())
                    .flat_map(|e| e.polyline.windows(2))
                    .filter_map(|w| {
                        w.first().zip(w.last()).map(|(start, first_bend)| Segment {
                            a: *start,
                            b: *first_bend,
                        })
                    })
                    .collect();
                (obstacles, prior)
            });
            let cost =
                eval_polyline_cost(&[*start, *first_bend, *second_bend, *end], obstacles, prior);
            let mut deltas = vec![-12.0, 12.0, -20.0, 20.0];
            if max_elev > 0.5 {
                for extra in [12.0, 20.0] {
                    let step = max_elev + extra;
                    deltas.push(-step);
                    deltas.push(step);
                }
            }
            let mut best = None;
            for delta in deltas {
                let (mut shifted_start, mut shifted_end) = (*first_bend, *second_bend);
                let (lead, trail) = if horizontal {
                    shifted_start.y += delta;
                    shifted_end.y += delta;
                    (first_bend.y - start.y, end.y - second_bend.y)
                } else {
                    shifted_start.x += delta;
                    shifted_end.x += delta;
                    (first_bend.x - start.x, end.x - second_bend.x)
                };
                if (lead + delta) * lead <= 0.0
                    || (trail - delta) * trail <= 0.0
                    || (lead + delta).abs() < lead.abs().min(MIN_ARROW_RUN)
                    || (trail - delta).abs() < trail.abs().min(MIN_ARROW_RUN)
                    || clearance(shifted_start, shifted_end) < 8.0
                {
                    continue;
                }
                let next = eval_polyline_cost(
                    &[*start, shifted_start, shifted_end, *end],
                    obstacles,
                    prior,
                );
                if next <= cost + 2.0 * delta.abs() + 0.01 && best.is_none_or(|(v, _, _)| next < v)
                {
                    best = Some((next, shifted_start, shifted_end));
                }
            }
            if let Some((_, shifted_start, shifted_end)) = best {
                *first_bend = shifted_start;
                *second_bend = shifted_end;
            }
        }
    }
}

pub(super) fn anchor_side(anchor: Point, b: Rect) -> PortSide {
    [
        (anchor.x - b.x, PortSide::Left),
        (anchor.x - b.right(), PortSide::Right),
        (anchor.y - b.y, PortSide::Top),
        (anchor.y - b.bottom(), PortSide::Bottom),
    ]
    .into_iter()
    .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
    .map_or(PortSide::Left, |(_, s)| s)
}

pub(super) fn points_outward(anchor: Point, next: Point, side: PortSide) -> bool {
    let normal = step_outward(anchor, side, 1.0);
    (normal.x - anchor.x) * (next.x - anchor.x) + (normal.y - anchor.y) * (next.y - anchor.y) > 1e-4
}

/// Nudging or simplifying a tight Z can reverse a terminal run. Reconnect the
/// original ports through outward stubs, choosing a clear orthogonal channel.
fn repair_endpoint_approach(
    edge: &mut EdgeLayout,
    src: &NodeLayout,
    dst: &NodeLayout,
    nodes: &[NodeLayout],
    parents: &BTreeMap<&str, Option<&str>>,
) {
    let (Some(&[a, next]), Some(&[prev, b])) =
        (edge.polyline.first_chunk(), edge.polyline.last_chunk())
    else {
        return;
    };
    let sa = anchor_side(a, src.bbox);
    let sb = anchor_side(b, dst.bbox);
    if (src.is_container || points_outward(a, next, sa))
        && (dst.is_container || points_outward(b, prev, sb))
    {
        return;
    }
    let obstacles = collect_edge_obstacles(nodes, parents, &src.id, &dst.id, src.bbox, dst.bbox);
    let hard = hardened();
    let (start_len, end_len) = if hard {
        (
            clamp_stub_len(a, sa, &obstacles),
            clamp_stub_len(b, sb, &obstacles),
        )
    } else {
        (MIN_ARROW_RUN, MIN_ARROW_RUN)
    };
    let start = step_outward(a, sa, start_len);
    let end = step_outward(b, sb, end_len);
    let bounds = src.bbox.union(dst.bbox).expand(MIN_ARROW_RUN * 2.0);
    let mut best: Option<(f64, Vec<Point>)> = None;
    let mut consider = |p, q| {
        let route = simplify_orthogonal_polyline(&[a, start, p, q, end, b]);
        if let (Some(&[_, s]), Some(&[d, _])) = (route.first_chunk(), route.last_chunk())
            && points_outward(a, s, sa)
            && points_outward(b, d, sb)
        {
            let cost = eval_polyline_cost(&route, &obstacles, &[]);
            if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                best = Some((cost, route));
            }
        }
    };
    for x in [
        start.x,
        end.x,
        f64::midpoint(start.x, end.x),
        bounds.x,
        bounds.right(),
    ] {
        consider(Point::new(x, start.y), Point::new(x, end.y));
    }
    for y in [
        start.y,
        end.y,
        f64::midpoint(start.y, end.y),
        bounds.y,
        bounds.bottom(),
    ] {
        consider(Point::new(start.x, y), Point::new(end.x, y));
    }
    let best_has_hit = hard
        && best.as_ref().is_none_or(|(_, route)| {
            route.windows(2).any(|w| match (w.first(), w.get(1)) {
                (Some(&p), Some(&q)) => {
                    segment_obstacle_penalty(Segment { a: p, b: q }, &obstacles) > 0.0
                }
                _ => false,
            })
        });
    if best_has_hit {
        let routed = route_single_edge_with_stubs(
            a,
            sa,
            start_len,
            b,
            sb,
            end_len,
            &obstacles,
            &[],
            &[],
            &[],
        );
        let route = simplify_orthogonal_polyline(&routed);
        if let (Some(&[_, s]), Some(&[d, _])) = (route.first_chunk(), route.last_chunk())
            && points_outward(a, s, sa)
            && points_outward(b, d, sb)
        {
            let cost = eval_polyline_cost(&route, &obstacles, &[]);
            if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                best = Some((cost, route));
            }
        }
    }
    if let Some((_, route)) = best {
        edge.polyline = route;
    }
}

/// The container title strip edges should route around, sized for the current [`RoutingMode`].
pub(crate) fn container_header_obstacle(n: &NodeLayout) -> Option<Rect> {
    if hardened() {
        container_header_zone(n)
    } else {
        container_header_obstacle_standard(n)
    }
}

fn container_header_obstacle_standard(n: &NodeLayout) -> Option<Rect> {
    if !n.is_container || n.label.is_empty() || n.bbox.width <= 18.0 || n.bbox.height <= 20.0 {
        return None;
    }
    let text = super::sizing::clean_display_text(NodeShape::Text, &n.label);
    let (tw, text_height) = estimate_text_box(&text, 13.0);
    let w = (tw + 6.0).min((n.bbox.width - 14.0).max(1.0));
    let h = (text_height + 7.0)
        .max(25.0)
        .min((n.bbox.height - 4.0).max(1.0));
    Some(Rect::new(n.bbox.x + 10.0, n.bbox.y + 2.0, w, h))
}

/// The container title strip as the analyzer measures it (zero inset). The scorer always uses
/// this; the router uses it in [`RoutingMode::Hardened`].
pub(crate) fn container_header_zone(n: &NodeLayout) -> Option<Rect> {
    if !n.is_container || n.label.is_empty() || n.bbox.width <= 18.0 || n.bbox.height <= 20.0 {
        return None;
    }
    let text = super::sizing::clean_display_text(NodeShape::Text, &n.label);
    let (tw, text_height) = estimate_text_box(&text, 13.0);
    let x = n.bbox.x + 8.0;
    let w = (tw + 10.0).min((n.bbox.width - 10.0).max(1.0));
    let h = (text_height + 9.0)
        .max(29.0)
        .min((n.bbox.height - 2.0).max(1.0));
    Some(Rect::new(x, n.bbox.y, w, h))
}

pub(crate) fn collect_edge_obstacles(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    src_id: &str,
    dst_id: &str,
    src_bbox: Rect,
    dst_bbox: Rect,
) -> Vec<Rect> {
    let related = is_ancestor_or_same(parent_of, src_id, dst_id)
        || is_ancestor_or_same(parent_of, dst_id, src_id);
    let mut obstacles = Vec::with_capacity(nodes.len());

    for n in nodes {
        if n.id == src_id || n.id == dst_id {
            continue;
        }
        if n.is_container {
            let encloses_either = is_ancestor_or_same(parent_of, src_id, n.id.as_str())
                || is_ancestor_or_same(parent_of, dst_id, n.id.as_str());
            if !encloses_either {
                obstacles.push(super::elevated_bbox(n));
            } else if let Some(hdr) = container_header_obstacle(n)
                && !hdr.overlaps_with_margin(src_bbox, -1.0)
                && !hdr.overlaps_with_margin(dst_bbox, -1.0)
            {
                obstacles.push(hdr);
            }
        } else {
            let clear = n.bbox.expand(6.0);
            obstacles.push(
                if clear.overlaps_with_margin(src_bbox, 0.0)
                    || clear.overlaps_with_margin(dst_bbox, 0.0)
                {
                    n.bbox
                } else {
                    clear
                },
            );
        }
    }

    if !related {
        if let Some(inner_s) = shrink_rect(src_bbox, 3.0) {
            obstacles.push(inner_s);
        }
        if let Some(inner_d) = shrink_rect(dst_bbox, 3.0) {
            obstacles.push(inner_d);
        }
    }
    obstacles
}

fn effective_stub_sides(
    plan: &EdgeEndpointPlan<'_>,
    parent_of: &BTreeMap<&str, Option<&str>>,
) -> (PortSide, PortSide) {
    let src_id = plan.edge.source.node_id.as_str();
    let dst_id = plan.edge.target.node_id.as_str();
    let s = if plan.src_port.is_none() && is_ancestor_or_same(parent_of, dst_id, src_id) {
        opposite_side(plan.src_side)
    } else {
        plan.src_side
    };
    let d = if plan.dst_port.is_none() && is_ancestor_or_same(parent_of, src_id, dst_id) {
        opposite_side(plan.dst_side)
    } else {
        plan.dst_side
    };
    (s, d)
}

#[expect(clippy::too_many_arguments, reason = "routing context slices")]
fn route_plan_entry(
    plan: &EdgeEndpointPlan<'_>,
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    parent_of: &BTreeMap<&str, Option<&str>>,
    face_totals: &BTreeMap<(&str, usize), usize>,
    prior_segments: &[Segment],
    col_lanes: &[f64],
    row_lanes: &[f64],
) -> EdgeLayout {
    let edge = plan.edge;
    let src_bbox = node_map
        .get(edge.source.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or_else(Rect::default, |n| n.bbox);
    let dst_bbox = node_map
        .get(edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or_else(Rect::default, |n| n.bbox);

    let src_total = face_totals
        .get(&(edge.source.node_id.as_str(), side_index(plan.src_side)))
        .copied()
        .unwrap_or(1);
    let dst_total = face_totals
        .get(&(edge.target.node_id.as_str(), side_index(plan.dst_side)))
        .copied()
        .unwrap_or(1);

    let mut src_pt = plan
        .src_pt_override
        .or_else(|| plan.src_port.map(|p| p.position))
        .unwrap_or_else(|| {
            evenly_spaced_staggered(src_bbox, plan.src_side, plan.src_slot, src_total)
        });
    let mut dst_pt = plan
        .dst_pt_override
        .or_else(|| plan.dst_port.map(|p| p.position))
        .unwrap_or_else(|| {
            evenly_spaced_staggered(dst_bbox, plan.dst_side, plan.dst_slot, dst_total)
        });

    if let Some(c) = plan.direct_coord
        && plan.src_port.is_none()
        && plan.dst_port.is_none()
        && ((src_total <= 2 && dst_total <= 2) || plan.clear_fan_lane)
    {
        match plan.src_side {
            PortSide::Top | PortSide::Bottom
                if c >= src_bbox.x + 4.0
                    && c <= src_bbox.right() - 4.0
                    && c >= dst_bbox.x + 4.0
                    && c <= dst_bbox.right() - 4.0 =>
            {
                let offset = if src_total == 2 {
                    if plan.src_slot == 0 { -5.5 } else { 5.5 }
                } else {
                    0.0
                };
                src_pt.x = (c + offset).clamp(src_bbox.x + 4.0, src_bbox.right() - 4.0);
                dst_pt.x = (c + offset).clamp(dst_bbox.x + 4.0, dst_bbox.right() - 4.0);
            }
            PortSide::Left | PortSide::Right
                if c >= src_bbox.y + 4.0
                    && c <= src_bbox.bottom() - 4.0
                    && c >= dst_bbox.y + 4.0
                    && c <= dst_bbox.bottom() - 4.0 =>
            {
                let offset = if src_total == 2 {
                    if plan.src_slot == 0 { -5.5 } else { 5.5 }
                } else {
                    0.0
                };
                src_pt.y = (c + offset).clamp(src_bbox.y + 4.0, src_bbox.bottom() - 4.0);
                dst_pt.y = (c + offset).clamp(dst_bbox.y + 4.0, dst_bbox.bottom() - 4.0);
            }
            PortSide::Top | PortSide::Bottom | PortSide::Left | PortSide::Right => {}
        }
    }

    let polyline = if edge.source.node_id == edge.target.node_id {
        if plan.src_port.is_some() || plan.dst_port.is_some() {
            port_loop(src_bbox, src_pt, plan.src_side, dst_pt, plan.dst_side)
        } else {
            build_self_loop_polyline(src_bbox)
        }
    } else {
        let obstacles = collect_edge_obstacles(
            nodes,
            parent_of,
            edge.source.node_id.as_str(),
            edge.target.node_id.as_str(),
            src_bbox,
            dst_bbox,
        );
        let (eff_src_side, eff_dst_side) = effective_stub_sides(plan, parent_of);
        let src_stub_len = compute_staircase_stub_len(
            src_pt,
            eff_src_side,
            plan.src_slot,
            src_total,
            plan.src_port.is_some(),
            &obstacles,
        );
        let dst_stub_len = compute_staircase_stub_len(
            dst_pt,
            eff_dst_side,
            plan.dst_slot,
            dst_total,
            plan.dst_port.is_some(),
            &obstacles,
        );
        let polyline_initial = route_single_edge_with_stubs(
            src_pt,
            eff_src_side,
            src_stub_len,
            dst_pt,
            eff_dst_side,
            dst_stub_len,
            &obstacles,
            prior_segments,
            col_lanes,
            row_lanes,
        );
        try_border_port_route(
            plan,
            nodes,
            node_map,
            src_pt,
            src_stub_len,
            dst_pt,
            dst_stub_len,
            &obstacles,
            prior_segments,
            col_lanes,
            row_lanes,
            polyline_initial,
        )
    };

    EdgeLayout {
        id: edge.id.clone(),
        source: edge.source.clone(),
        target: edge.target.clone(),
        label: edge.label.clone(),
        label_pos: None,
        directed: edge.directed,
        bidirectional: edge.bidirectional,
        polyline,
        style: edge.style.clone(),
    }
}

const fn opposite_side(side: PortSide) -> PortSide {
    match side {
        PortSide::Left => PortSide::Right,
        PortSide::Right => PortSide::Left,
        PortSide::Top => PortSide::Bottom,
        PortSide::Bottom => PortSide::Top,
    }
}

pub(crate) fn satisfies_border_plan(poly: &[Point], bp: &EdgeBorderPlan) -> bool {
    let s_ok = bp
        .src_border
        .as_ref()
        .is_none_or(|b| crosses_border_on_side(poly, b.container_bbox, b.side, true));
    let d_ok = bp
        .dst_border
        .as_ref()
        .is_none_or(|b| crosses_border_on_side(poly, b.container_bbox, b.side, false));
    s_ok && d_ok
}

struct BorderLegSpec<'a> {
    src_pt: Point,
    src_side: PortSide,
    src_stub_len: f64,
    dst_pt: Point,
    dst_side: PortSide,
    dst_stub_len: f64,
    obstacles: &'a [Rect],
    outer_obstacles: &'a [Rect],
    prior_segments: &'a [Segment],
    col_lanes: &'a [f64],
    row_lanes: &'a [f64],
}

fn border_pass_stub_len(
    anchor: Point,
    side: PortSide,
    obstacles: &[Rect],
    col_lanes: &[f64],
    row_lanes: &[f64],
) -> f64 {
    let ahead = nearest_ahead_clearance(anchor, side, obstacles);
    let max_len = if ahead < 22.0 {
        MAX_STUB_LEN.min((ahead * 0.5).max(4.0))
    } else {
        (ahead - 8.0).clamp(4.0, 42.0)
    };
    let mut len = 10.0_f64.min(max_len);
    let (base, sign, used) = match side {
        PortSide::Left => (anchor.x, -1.0, col_lanes),
        PortSide::Right => (anchor.x, 1.0, col_lanes),
        PortSide::Top => (anchor.y, -1.0, row_lanes),
        PortSide::Bottom => (anchor.y, 1.0, row_lanes),
    };
    for _step in 0..4 {
        let track = base + sign * len;
        if used.iter().any(|&u| (u - track).abs() < 8.0) && len + 9.0 <= max_len {
            len += 9.0;
        } else {
            break;
        }
    }
    len
}

fn build_border_route_polyline(
    spec: &BorderLegSpec<'_>,
    sb: Option<&crate::layout::hierarchy::ContainerBorderPort>,
    db: Option<&crate::layout::hierarchy::ContainerBorderPort>,
) -> Vec<Point> {
    let route_leg = |s_pt: Point,
                     s_side: PortSide,
                     s_len: f64,
                     d_pt: Point,
                     d_side: PortSide,
                     d_len: f64,
                     obs: &[Rect]| {
        route_single_edge_with_stubs(
            s_pt,
            s_side,
            s_len,
            d_pt,
            d_side,
            d_len,
            obs,
            spec.prior_segments,
            spec.col_lanes,
            spec.row_lanes,
        )
    };

    let mut raw_pts = Vec::new();
    match (sb, db) {
        (Some(s_b), Some(d_b)) => {
            let s_in = opposite_side(s_b.side);
            let d_in = opposite_side(d_b.side);
            let l1_d = border_pass_stub_len(
                s_b.position,
                s_in,
                spec.obstacles,
                spec.col_lanes,
                spec.row_lanes,
            );
            let l2_s = border_pass_stub_len(
                s_b.position,
                s_b.side,
                spec.outer_obstacles,
                spec.col_lanes,
                spec.row_lanes,
            );
            let l2_d = border_pass_stub_len(
                d_b.position,
                d_b.side,
                spec.outer_obstacles,
                spec.col_lanes,
                spec.row_lanes,
            );
            let l3_s = border_pass_stub_len(
                d_b.position,
                d_in,
                spec.obstacles,
                spec.col_lanes,
                spec.row_lanes,
            );
            raw_pts.extend(route_leg(
                spec.src_pt,
                spec.src_side,
                spec.src_stub_len,
                s_b.position,
                s_in,
                l1_d,
                spec.obstacles,
            ));
            raw_pts.extend(route_leg(
                s_b.position,
                s_b.side,
                l2_s,
                d_b.position,
                d_b.side,
                l2_d,
                spec.outer_obstacles,
            ));
            raw_pts.extend(route_leg(
                d_b.position,
                d_in,
                l3_s,
                spec.dst_pt,
                spec.dst_side,
                spec.dst_stub_len,
                spec.obstacles,
            ));
        }
        (Some(s_b), None) => {
            let s_in = opposite_side(s_b.side);
            raw_pts.extend(route_leg(
                spec.src_pt,
                spec.src_side,
                spec.src_stub_len,
                s_b.position,
                s_in,
                border_pass_stub_len(
                    s_b.position,
                    s_in,
                    spec.obstacles,
                    spec.col_lanes,
                    spec.row_lanes,
                ),
                spec.obstacles,
            ));
            raw_pts.extend(route_leg(
                s_b.position,
                s_b.side,
                border_pass_stub_len(
                    s_b.position,
                    s_b.side,
                    spec.outer_obstacles,
                    spec.col_lanes,
                    spec.row_lanes,
                ),
                spec.dst_pt,
                spec.dst_side,
                spec.dst_stub_len,
                spec.outer_obstacles,
            ));
        }
        (None, Some(d_b)) => {
            let d_in = opposite_side(d_b.side);
            raw_pts.extend(route_leg(
                spec.src_pt,
                spec.src_side,
                spec.src_stub_len,
                d_b.position,
                d_b.side,
                border_pass_stub_len(
                    d_b.position,
                    d_b.side,
                    spec.outer_obstacles,
                    spec.col_lanes,
                    spec.row_lanes,
                ),
                spec.outer_obstacles,
            ));
            raw_pts.extend(route_leg(
                d_b.position,
                d_in,
                border_pass_stub_len(
                    d_b.position,
                    d_in,
                    spec.obstacles,
                    spec.col_lanes,
                    spec.row_lanes,
                ),
                spec.dst_pt,
                spec.dst_side,
                spec.dst_stub_len,
                spec.obstacles,
            ));
        }
        (None, None) => {}
    }
    simplify_orthogonal_polyline(&raw_pts)
}

#[expect(
    clippy::too_many_arguments,
    reason = "attempts 2/3-leg opaque-container border-port route when primary exits non-facing borders"
)]
fn try_border_port_route(
    plan: &EdgeEndpointPlan<'_>,
    nodes: &[NodeLayout],
    node_map: &BTreeMap<&str, usize>,
    src_pt: Point,
    src_stub_len: f64,
    dst_pt: Point,
    dst_stub_len: f64,
    obstacles: &[Rect],
    prior_segments: &[Segment],
    col_lanes: &[f64],
    row_lanes: &[f64],
    primary: Vec<Point>,
) -> Vec<Point> {
    let Some(bp) = plan.border_plan else {
        return primary;
    };
    if bp.src_border.is_none() && bp.dst_border.is_none() {
        return primary;
    }
    let src_is_cont = node_map
        .get(plan.edge.source.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .is_some_and(|n| n.is_container);
    let dst_is_cont = node_map
        .get(plan.edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .is_some_and(|n| n.is_container);
    if src_is_cont || dst_is_cont || plan.src_port.is_some() || plan.dst_port.is_some() {
        return primary;
    }

    let primary_ok = satisfies_border_plan(&primary, bp);
    if primary_ok {
        return primary;
    }
    let cur_score = measure_route_defects(&primary, obstacles, prior_segments);

    let mut outer_obstacles = obstacles.to_vec();
    let cont_obstacle = |cid: &str, fallback: Rect| {
        node_map
            .get(cid)
            .and_then(|&i| nodes.get(i))
            .map_or(fallback, super::elevated_bbox)
    };
    if let Some(sb) = &bp.src_border {
        outer_obstacles.push(cont_obstacle(&sb.container_id, sb.container_bbox));
    }
    if let Some(db) = &bp.dst_border {
        outer_obstacles.push(cont_obstacle(&db.container_id, db.container_bbox));
    }

    let sb_active = bp
        .src_border
        .as_ref()
        .filter(|b| b.container_id != plan.edge.source.node_id);
    let db_active = bp
        .dst_border
        .as_ref()
        .filter(|b| b.container_id != plan.edge.target.node_id);
    let spec = BorderLegSpec {
        src_pt,
        src_side: plan.src_side,
        src_stub_len,
        dst_pt,
        dst_side: plan.dst_side,
        dst_stub_len,
        obstacles,
        outer_obstacles: &outer_obstacles,
        prior_segments,
        col_lanes,
        row_lanes,
    };
    let cand = build_border_route_polyline(&spec, sb_active, db_active);
    let (Some(&[a, next]), Some(&[prev, b])) = (cand.first_chunk(), cand.last_chunk()) else {
        return primary;
    };
    if !points_outward(a, next, plan.src_side) || !points_outward(b, prev, plan.dst_side) {
        return primary;
    }

    let cand_score = measure_route_defects(&cand, obstacles, prior_segments);
    if cand_score.0 > cur_score.0 {
        return primary;
    }
    let cand_ok = satisfies_border_plan(&cand, bp);
    if cand_ok
        && cand_score.1 <= cur_score.1
        && cand_score.2 <= cur_score.2 + 1.0
        && cand_score.4 <= cur_score.4 * 1.35 + 120.0
    {
        return cand;
    }
    primary
}

fn approx_span(
    entry: Option<&EdgeEndpointPlan<'_>>,
    node_map: &BTreeMap<&str, usize>,
    nodes: &[NodeLayout],
) -> f64 {
    let Some(plan) = entry else {
        return 0.0;
    };
    let s = node_map
        .get(plan.edge.source.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or_else(Point::default, |n| n.bbox.center());
    let d = node_map
        .get(plan.edge.target.node_id.as_str())
        .and_then(|&i| nodes.get(i))
        .map_or_else(Point::default, |n| n.bbox.center());
    s.manhattan(d)
}

fn evenly_spaced_staggered(bbox: Rect, side: PortSide, slot: usize, total: usize) -> Point {
    let raw_frac = (slot.saturating_add(1).to_f64()) / (total.saturating_add(1).to_f64());
    let side_len = match side {
        PortSide::Top | PortSide::Bottom => bbox.width,
        PortSide::Left | PortSide::Right => bbox.height,
    };
    let margin = (8.0 / side_len.max(16.0)).clamp(0.08, 0.22);
    let frac = margin + raw_frac * (1.0 - 2.0 * margin);
    match side {
        PortSide::Top => Point::new(bbox.x + bbox.width * frac, bbox.y),
        PortSide::Bottom => Point::new(bbox.x + bbox.width * frac, bbox.bottom()),
        PortSide::Left => Point::new(bbox.x, bbox.y + bbox.height * frac),
        PortSide::Right => Point::new(bbox.right(), bbox.y + bbox.height * frac),
    }
}

pub(super) fn choose_preferred_sides(src: Rect, dst: Rect) -> (PortSide, PortSide) {
    let sc = src.center();
    let dc = dst.center();
    let dx = dc.x - sc.x;
    let dy = dc.y - sc.y;
    if dy.abs() >= dx.abs() {
        if dy >= 0.0 {
            (PortSide::Bottom, PortSide::Top)
        } else {
            (PortSide::Top, PortSide::Bottom)
        }
    } else if dx >= 0.0 {
        (PortSide::Right, PortSide::Left)
    } else {
        (PortSide::Left, PortSide::Right)
    }
}

pub(super) fn step_outward(anchor: Point, side: PortSide, dist: f64) -> Point {
    match side {
        PortSide::Top => Point::new(anchor.x, anchor.y - dist),
        PortSide::Bottom => Point::new(anchor.x, anchor.y + dist),
        PortSide::Left => Point::new(anchor.x - dist, anchor.y),
        PortSide::Right => Point::new(anchor.x + dist, anchor.y),
    }
}

fn nearest_ahead_clearance(anchor: Point, side: PortSide, obstacles: &[Rect]) -> f64 {
    let mut best = 90.0_f64;
    for obs in obstacles {
        let gap = match side {
            PortSide::Top
                if anchor.x > obs.x - 4.0
                    && anchor.x < obs.right() + 4.0
                    && obs.bottom() < anchor.y =>
            {
                Some(anchor.y - obs.bottom())
            }
            PortSide::Bottom
                if anchor.x > obs.x - 4.0 && anchor.x < obs.right() + 4.0 && obs.y > anchor.y =>
            {
                Some(obs.y - anchor.y)
            }
            PortSide::Left
                if anchor.y > obs.y - 4.0
                    && anchor.y < obs.bottom() + 4.0
                    && obs.right() < anchor.x =>
            {
                Some(anchor.x - obs.right())
            }
            PortSide::Right
                if anchor.y > obs.y - 4.0 && anchor.y < obs.bottom() + 4.0 && obs.x > anchor.x =>
            {
                Some(obs.x - anchor.x)
            }
            PortSide::Top | PortSide::Bottom | PortSide::Left | PortSide::Right => None,
        };
        if let Some(d) = gap
            && d > 0.5
        {
            best = best.min(d);
        }
    }
    best
}

fn clamp_stub_len(anchor: Point, side: PortSide, obstacles: &[Rect]) -> f64 {
    let ahead = nearest_ahead_clearance(anchor, side, obstacles);
    if ahead < 22.0 {
        MAX_STUB_LEN.min((ahead * 0.5).max(4.0))
    } else {
        MAX_STUB_LEN
    }
}

fn compute_staircase_stub_len(
    anchor: Point,
    side: PortSide,
    slot: usize,
    total: usize,
    is_ported: bool,
    obstacles: &[Rect],
) -> f64 {
    if is_ported || total <= 2 {
        return clamp_stub_len(anchor, side, obstacles);
    }
    let open_gap = nearest_ahead_clearance(anchor, side, obstacles).min(90.0);
    let depth_rank = slot.min(total.saturating_sub(1).saturating_sub(slot));
    let max_rank = (total.saturating_sub(1) / 2).max(1).to_f64();
    let base = 10.0_f64.min(open_gap * 0.35).max(4.0);
    let step = ((open_gap * 0.78 - base) / max_rank).clamp(4.0, 8.5);
    let desired = base + depth_rank.to_f64() * step;
    desired.min((open_gap - 5.0).max(4.0))
}

/// Walk clockwise on the padded perimeter between the two requested port stubs.
fn port_loop(
    b: Rect,
    src: Point,
    src_side: PortSide,
    dst: Point,
    dst_side: PortSide,
) -> Vec<Point> {
    let left = b.x - 22.0;
    let right = b.right() + 22.0;
    let top = b.y - 20.0;
    let bottom = b.bottom() + 20.0;
    let stub = |p: Point, side| match side {
        PortSide::Top => Point::new(p.x, top),
        PortSide::Right => Point::new(right, p.y),
        PortSide::Bottom => Point::new(p.x, bottom),
        PortSide::Left => Point::new(left, p.y),
    };
    let mut path = vec![src, stub(src, src_side)];
    let forward = match src_side {
        PortSide::Top => dst.x > src.x,
        PortSide::Right => dst.y > src.y,
        PortSide::Bottom => dst.x < src.x,
        PortSide::Left => dst.y < src.y,
    };
    if src_side != dst_side || !forward {
        let mut side = src_side;
        for _ in 0..4 {
            let (corner, next) = match side {
                PortSide::Top => (Point::new(right, top), PortSide::Right),
                PortSide::Right => (Point::new(right, bottom), PortSide::Bottom),
                PortSide::Bottom => (Point::new(left, bottom), PortSide::Left),
                PortSide::Left => (Point::new(left, top), PortSide::Top),
            };
            path.push(corner);
            side = next;
            if side == dst_side {
                break;
            }
        }
    }
    path.extend([stub(dst, dst_side), dst]);
    path
}

fn build_self_loop_polyline(bbox: Rect) -> Vec<Point> {
    let top_x = bbox.center().x;
    let top_y = bbox.y;
    let loop_y = bbox.y - 20.0;
    let loop_x = bbox.right() + 22.0;
    let right_y = bbox.center().y;
    vec![
        Point::new(top_x, top_y),
        Point::new(top_x, loop_y),
        Point::new(loop_x, loop_y),
        Point::new(loop_x, right_y),
        Point::new(bbox.right(), right_y),
    ]
}

fn routing_window(a: Point, b: Point, pad: f64) -> Rect {
    let min_x = a.x.min(b.x) - pad;
    let min_y = a.y.min(b.y) - pad;
    let max_x = a.x.max(b.x) + pad;
    let max_y = a.y.max(b.y) + pad;
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

#[expect(
    clippy::too_many_arguments,
    reason = "corridor state and spatial index passed directly"
)]
pub(crate) fn route_single_edge(
    src_pt: Point,
    src_side: PortSide,
    dst_pt: Point,
    dst_side: PortSide,
    obstacles: &[Rect],
    prior_segments: &[Segment],
    col_lanes: &[f64],
    row_lanes: &[f64],
) -> Vec<Point> {
    let src_stub_len = clamp_stub_len(src_pt, src_side, obstacles);
    let dst_stub_len = clamp_stub_len(dst_pt, dst_side, obstacles);
    route_single_edge_with_stubs(
        src_pt,
        src_side,
        src_stub_len,
        dst_pt,
        dst_side,
        dst_stub_len,
        obstacles,
        prior_segments,
        col_lanes,
        row_lanes,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "staircase stub lengths and corridor state passed directly"
)]
pub(crate) fn route_single_edge_with_stubs(
    src_pt: Point,
    src_side: PortSide,
    src_stub_len: f64,
    dst_pt: Point,
    dst_side: PortSide,
    dst_stub_len: f64,
    obstacles: &[Rect],
    prior_segments: &[Segment],
    col_lanes: &[f64],
    row_lanes: &[f64],
) -> Vec<Point> {
    let s_stub = step_outward(src_pt, src_side, src_stub_len);
    let d_stub = step_outward(dst_pt, dst_side, dst_stub_len);

    // Escalate the search when the best route still cuts through a node: a wider window, more
    // grid tracks and a larger A* budget let tight, dense layouts find the long way round.
    let mut best: Option<(Vec<Point>, f64, f64)> = None;
    for (pad, effort) in ROUTE_ESCALATION {
        let (pts, cost) = route_in_window(
            src_pt,
            src_side,
            s_stub,
            dst_pt,
            dst_side,
            d_stub,
            obstacles,
            prior_segments,
            col_lanes,
            row_lanes,
            pad,
            effort,
        );
        let full_obs_pen: f64 = pts
            .windows(2)
            .filter_map(|w| match (w.first(), w.get(1)) {
                (Some(&a), Some(&b)) => Some(segment_obstacle_penalty(Segment { a, b }, obstacles)),
                _ => None,
            })
            .sum();
        // Hardened mode ranks escalation steps by how much they still cut nodes, so a clean
        // wide detour beats a cheaper route that hits something outside the narrow window.
        let better = best.as_ref().is_none_or(|(_, best_obs, best_cost)| {
            if hardened() {
                full_obs_pen + 1e-6 < *best_obs
                    || ((full_obs_pen - *best_obs).abs() <= 1e-6 && cost < *best_cost)
            } else {
                cost < *best_cost
            }
        });
        if better {
            best = Some((pts, full_obs_pen, cost));
        }
        if full_obs_pen == 0.0 {
            break;
        }
    }
    best.map_or_default(|(p, _, _)| p)
}

/// `(window padding px, effort multiplier)` tried in order by [`route_single_edge_with_stubs`].
const ROUTE_ESCALATION: [(f64, usize); 3] = [(140.0, 1), (420.0, 3), (1100.0, 8)];

#[expect(
    clippy::too_many_arguments,
    reason = "one routing attempt: endpoints, stubs, obstacle state, window and effort"
)]
fn route_in_window(
    src_pt: Point,
    src_side: PortSide,
    s_stub: Point,
    dst_pt: Point,
    dst_side: PortSide,
    d_stub: Point,
    obstacles: &[Rect],
    prior_segments: &[Segment],
    col_lanes: &[f64],
    row_lanes: &[f64],
    pad: f64,
    effort: usize,
) -> (Vec<Point>, f64) {
    let win = routing_window(s_stub, d_stub, pad);
    let local_obstacles: Vec<Rect> = obstacles
        .iter()
        .copied()
        .filter(|r| {
            r.right() >= win.x && r.x <= win.right() && r.bottom() >= win.y && r.y <= win.bottom()
        })
        .collect();
    let local_prior: Vec<Segment> = prior_segments
        .iter()
        .copied()
        .filter(|seg| {
            seg.a.x.max(seg.b.x) >= win.x
                && seg.a.x.min(seg.b.x) <= win.right()
                && seg.a.y.max(seg.b.y) >= win.y
                && seg.a.y.min(seg.b.y) <= win.bottom()
        })
        .collect();

    let (fast_pts, fast_cost, fast_clean) = try_fast_direct_route(
        src_pt,
        src_side,
        s_stub,
        d_stub,
        dst_pt,
        dst_side,
        &local_obstacles,
        &local_prior,
    );
    if fast_clean {
        return (fast_pts, fast_cost);
    }

    let dense = local_obstacles.len() > 35 || local_prior.len() > 80;
    let hard = hardened();
    let track_cap =
        if dense { 28_usize } else { 42 }.saturating_mul(effort.min(if hard { 3 } else { 2 }));
    let max_iters = if dense { 3500_usize } else { 7000 }.saturating_mul(effort);

    let (xs, ys) = build_corridor_tracks(
        s_stub,
        d_stub,
        &local_obstacles,
        col_lanes,
        row_lanes,
        track_cap,
        (pad - 30.0).max(110.0),
    );
    let grid_win = match (xs.first(), xs.last(), ys.first(), ys.last()) {
        (Some(&x0), Some(&x1), Some(&y0), Some(&y1)) => {
            Rect::new(x0 - 2.0, y0 - 2.0, (x1 - x0) + 4.0, (y1 - y0) + 4.0)
        }
        _ => win,
    };
    // Hardened mode checks every obstacle the track grid reaches, not just those in the window.
    let grid_obstacles: Vec<Rect> = if hard {
        obstacles
            .iter()
            .copied()
            .filter(|r| {
                r.right() >= grid_win.x
                    && r.x <= grid_win.right()
                    && r.bottom() >= grid_win.y
                    && r.y <= grid_win.bottom()
            })
            .collect()
    } else {
        local_obstacles
    };

    let astar_cand = run_hanan_astar(
        s_stub,
        d_stub,
        &xs,
        &ys,
        &grid_obstacles,
        &local_prior,
        max_iters,
    )
    .map(|interior| {
        let mut pts = Vec::with_capacity(interior.len().saturating_add(2));
        pts.push(src_pt);
        pts.extend(interior);
        pts.push(dst_pt);
        simplify_orthogonal_polyline(&pts)
    });

    let (fb_pts, fb_cost) = fallback_orthogonal_route(
        src_pt,
        s_stub,
        d_stub,
        dst_pt,
        &xs,
        &ys,
        &grid_obstacles,
        &local_prior,
        fast_cost,
    );

    let mut best_pts = fast_pts;
    let mut best_cost = fast_cost;
    if fb_cost < best_cost {
        best_cost = fb_cost;
        best_pts = fb_pts;
    }
    if let Some(apts) = astar_cand
        && let Some(acost) = polyline_cost_below(&apts, &grid_obstacles, &local_prior, best_cost)
    {
        best_cost = acost;
        best_pts = apts;
    }
    (best_pts, best_cost)
}

#[expect(
    clippy::too_many_arguments,
    reason = "fast direct route probe evaluates 0/1/2-bend templates"
)]
fn try_fast_direct_route(
    src_pt: Point,
    src_side: PortSide,
    s_stub: Point,
    d_stub: Point,
    dst_pt: Point,
    dst_side: PortSide,
    obstacles: &[Rect],
    prior_segments: &[Segment],
) -> (Vec<Point>, f64, bool) {
    let mut cands: Vec<Vec<Point>> = Vec::with_capacity(6);
    if (src_pt.x - dst_pt.x).abs() <= 1.0
        && matches!(src_side, PortSide::Top | PortSide::Bottom)
        && matches!(dst_side, PortSide::Top | PortSide::Bottom)
    {
        cands.push(vec![src_pt, Point::new(src_pt.x, dst_pt.y)]);
    }
    if (src_pt.y - dst_pt.y).abs() <= 1.0
        && matches!(src_side, PortSide::Left | PortSide::Right)
        && matches!(dst_side, PortSide::Left | PortSide::Right)
    {
        cands.push(vec![src_pt, Point::new(dst_pt.x, src_pt.y)]);
    }

    // 1-bend L candidate when source & target exit on perpendicular sides.
    let s_horiz = matches!(src_side, PortSide::Left | PortSide::Right);
    let d_horiz = matches!(dst_side, PortSide::Left | PortSide::Right);
    if s_horiz != d_horiz {
        if s_horiz {
            let corner = Point::new(dst_pt.x, src_pt.y);
            let s_dir_ok = if src_side == PortSide::Right {
                corner.x > src_pt.x + 4.0
            } else {
                corner.x < src_pt.x - 4.0
            };
            let d_dir_ok = if dst_side == PortSide::Top {
                corner.y < dst_pt.y - 4.0
            } else {
                corner.y > dst_pt.y + 4.0
            };
            if s_dir_ok && d_dir_ok {
                cands.push(vec![src_pt, corner, dst_pt]);
            }
        } else {
            let corner = Point::new(src_pt.x, dst_pt.y);
            let s_dir_ok = if src_side == PortSide::Bottom {
                corner.y > src_pt.y + 4.0
            } else {
                corner.y < src_pt.y - 4.0
            };
            let d_dir_ok = if dst_side == PortSide::Left {
                corner.x < dst_pt.x - 4.0
            } else {
                corner.x > dst_pt.x + 4.0
            };
            if s_dir_ok && d_dir_ok {
                cands.push(vec![src_pt, corner, dst_pt]);
            }
        }
    }

    let mid_y = f64::midpoint(s_stub.y, d_stub.y);
    let mid_x = f64::midpoint(s_stub.x, d_stub.x);
    cands.push(vec![
        src_pt,
        s_stub,
        Point::new(d_stub.x, s_stub.y),
        d_stub,
        dst_pt,
    ]);
    cands.push(vec![
        src_pt,
        s_stub,
        Point::new(s_stub.x, d_stub.y),
        d_stub,
        dst_pt,
    ]);
    cands.push(vec![
        src_pt,
        s_stub,
        Point::new(s_stub.x, mid_y),
        Point::new(d_stub.x, mid_y),
        d_stub,
        dst_pt,
    ]);
    cands.push(vec![
        src_pt,
        s_stub,
        Point::new(mid_x, s_stub.y),
        Point::new(mid_x, d_stub.y),
        d_stub,
        dst_pt,
    ]);

    let mut best_pts = vec![
        src_pt,
        s_stub,
        Point::new(s_stub.x, d_stub.y),
        d_stub,
        dst_pt,
    ];
    let mut best_cost = f64::INFINITY;
    let mut best_clean = false;

    for raw in cands {
        let simp = simplify_orthogonal_polyline(&raw);
        if let Some(cost) = polyline_cost_below(&simp, obstacles, prior_segments, best_cost) {
            let clean = is_completely_clean(&simp, obstacles, prior_segments);
            best_cost = cost;
            best_pts = simp;
            best_clean = clean;
        }
    }

    (best_pts, best_cost, best_clean)
}

fn is_completely_clean(poly: &[Point], obstacles: &[Rect], prior_segments: &[Segment]) -> bool {
    for win in poly.windows(2) {
        if let [a, b] = *win {
            let seg = Segment { a, b };
            if segment_obstacle_penalty(seg, obstacles) > 0.0 {
                return false;
            }
            let (cross, colin) = segment_interaction_metrics(seg, prior_segments);
            if cross > 0 || colin > 1.0 {
                return false;
            }
        }
    }
    true
}

fn eval_polyline_cost(poly: &[Point], obstacles: &[Rect], prior_segments: &[Segment]) -> f64 {
    polyline_cost_below(poly, obstacles, prior_segments, f64::INFINITY).unwrap_or(f64::INFINITY)
}

/// The cost of `poly` if it is below `bound`, else `None`. Every term is non-negative, so a
/// route is dropped as soon as its running cost reaches `bound`, before the remaining segments
/// are compared with the obstacles and earlier routes.
fn polyline_cost_below(
    poly: &[Point],
    obstacles: &[Rect],
    prior_segments: &[Segment],
    bound: f64,
) -> Option<f64> {
    let bends = (poly.len().saturating_sub(2).to_f64()) * BEND_PENALTY;
    let mut cost = 0.0_f64;
    for win in poly.windows(2) {
        if let [a, b] = *win {
            let seg = Segment { a, b };
            let own = a.manhattan(b) + segment_obstacle_penalty(seg, obstacles);
            if cost + own + bends >= bound {
                return None;
            }
            cost += own + segment_interaction_penalty(seg, prior_segments);
        }
    }
    Some(cost + bends).filter(|total| *total < bound)
}

#[expect(
    clippy::too_many_arguments,
    reason = "fallback routing uses endpoint, stub, candidate lane, obstacle, and prior-segment slices"
)]
fn fallback_orthogonal_route(
    src_pt: Point,
    s_stub: Point,
    d_stub: Point,
    dst_pt: Point,
    xs: &[f64],
    ys: &[f64],
    obstacles: &[Rect],
    prior_segments: &[Segment],
    bound: f64,
) -> (Vec<Point>, f64) {
    let mut best_pts = vec![
        src_pt,
        s_stub,
        Point::new(s_stub.x, d_stub.y),
        d_stub,
        dst_pt,
    ];
    // Only a route cheaper than `bound` is of use to the caller.
    let mut best_cost = bound;

    let mut cand_paths: Vec<Vec<Point>> =
        Vec::with_capacity(xs.len().saturating_add(ys.len()).saturating_add(2));
    cand_paths.push(vec![
        src_pt,
        s_stub,
        Point::new(s_stub.x, d_stub.y),
        d_stub,
        dst_pt,
    ]);
    cand_paths.push(vec![
        src_pt,
        s_stub,
        Point::new(d_stub.x, s_stub.y),
        d_stub,
        dst_pt,
    ]);
    for &track_y in ys {
        cand_paths.push(vec![
            src_pt,
            s_stub,
            Point::new(s_stub.x, track_y),
            Point::new(d_stub.x, track_y),
            d_stub,
            dst_pt,
        ]);
    }
    for &track_x in xs {
        cand_paths.push(vec![
            src_pt,
            s_stub,
            Point::new(track_x, s_stub.y),
            Point::new(track_x, d_stub.y),
            d_stub,
            dst_pt,
        ]);
    }

    for cand in cand_paths {
        let simp = simplify_orthogonal_polyline(&cand);
        if let Some(cost) = polyline_cost_below(&simp, obstacles, prior_segments, best_cost) {
            best_cost = cost;
            best_pts = simp;
        }
    }
    (best_pts, best_cost)
}

fn build_corridor_tracks(
    s: Point,
    d: Point,
    obstacles: &[Rect],
    used_x: &[f64],
    used_y: &[f64],
    track_cap: usize,
    pad: f64,
) -> (Vec<f64>, Vec<f64>) {
    let min_x = s.x.min(d.x) - pad;
    let max_x = s.x.max(d.x) + pad;
    let min_y = s.y.min(d.y) - pad;
    let max_y = s.y.max(d.y) + pad;

    let mut xs = vec![s.x, d.x, f64::midpoint(s.x, d.x)];
    let mut ys = vec![s.y, d.y, f64::midpoint(s.y, d.y)];
    let mut req_x = vec![s.x, d.x];
    let mut req_y = vec![s.y, d.y];

    let mut local_obs: Vec<&Rect> = Vec::new();
    let (mut obs_min_x, mut obs_max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut obs_min_y, mut obs_max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for obs in obstacles {
        if obs.right() < min_x || obs.x > max_x || obs.bottom() < min_y || obs.y > max_y {
            continue;
        }
        local_obs.push(obs);
        obs_min_x = obs_min_x.min(obs.x);
        obs_max_x = obs_max_x.max(obs.right());
        obs_min_y = obs_min_y.min(obs.y);
        obs_max_y = obs_max_y.max(obs.bottom());
        xs.push(nudge_away(obs.x - 16.0, used_x, -10.0));
        xs.push(nudge_away(obs.right() + 16.0, used_x, 10.0));
        ys.push(nudge_away(obs.y - 16.0, used_y, -10.0));
        ys.push(nudge_away(obs.bottom() + 16.0, used_y, 10.0));
    }
    // Hardened mode always keeps a perimeter track around the local obstacles, so the search can
    // take the long way round instead of cutting through.
    let hard = hardened();
    if hard && !local_obs.is_empty() {
        let outer_lo_x = nudge_away(obs_min_x - 18.0, used_x, -10.0);
        let outer_hi_x = nudge_away(obs_max_x + 18.0, used_x, 10.0);
        let outer_lo_y = nudge_away(obs_min_y - 18.0, used_y, -10.0);
        let outer_hi_y = nudge_away(obs_max_y + 18.0, used_y, 10.0);
        xs.push(outer_lo_x);
        xs.push(outer_hi_x);
        ys.push(outer_lo_y);
        ys.push(outer_hi_y);
        req_x.push(outer_lo_x);
        req_x.push(outer_hi_x);
        req_y.push(outer_lo_y);
        req_y.push(outer_hi_y);
    }

    // Add open-corridor midpoints between adjacent obstacle faces for cleaner channels.
    local_obs.sort_by(|a, b| a.x.total_cmp(&b.x));
    for win in local_obs.windows(2) {
        if let [oa, ob] = *win {
            let gap = ob.x - oa.right();
            if (8.0..=240.0).contains(&gap) {
                xs.push(nudge_away(f64::midpoint(oa.right(), ob.x), used_x, 9.5));
            }
        }
    }
    local_obs.sort_by(|a, b| a.y.total_cmp(&b.y));
    for win in local_obs.windows(2) {
        if let [oa, ob] = *win {
            let gap = ob.y - oa.bottom();
            if (8.0..=240.0).contains(&gap) {
                ys.push(nudge_away(f64::midpoint(oa.bottom(), ob.y), used_y, 9.5));
            }
        }
    }

    xs.sort_by(f64::total_cmp);
    ys.sort_by(f64::total_cmp);
    if hard {
        (
            thin_tracks(xs, &req_x, track_cap),
            thin_tracks(ys, &req_y, track_cap),
        )
    } else {
        (
            thin_tracks_standard(xs, s.x, d.x, track_cap),
            thin_tracks_standard(ys, s.y, d.y, track_cap),
        )
    }
}

fn nudge_away(coord: f64, used: &[f64], delta: f64) -> f64 {
    let mut candidate = coord;
    for _step in 0..8 {
        if used.iter().any(|&u| (u - candidate).abs() < 9.0) {
            candidate += delta;
        } else {
            break;
        }
    }
    candidate
}

/// Track thinning used by [`RoutingMode::Standard`]: evenly samples down to `cap`, keeping the
/// two endpoint tracks.
fn thin_tracks_standard(sorted: Vec<f64>, req_a: f64, req_b: f64, cap: usize) -> Vec<f64> {
    let mut dedup: Vec<f64> = Vec::with_capacity(sorted.len());
    for v in sorted {
        let is_req = (v - req_a).abs() < 1e-4 || (v - req_b).abs() < 1e-4;
        if let Some(&last) = dedup.last()
            && (v - last).abs() < 2.0
        {
            if is_req {
                let _ = dedup.pop();
                dedup.push(v);
            }
            continue;
        }
        dedup.push(v);
    }
    if dedup.len() <= cap {
        return dedup;
    }
    let step = dedup.len().to_f64() / cap.to_f64();
    let mut out = Vec::with_capacity(cap.saturating_add(2));
    for k in 0..cap {
        let idx = (k.to_f64() * step).to_usize();
        if let Some(&v) = dedup.get(idx) {
            out.push(v);
        }
    }
    for req in [req_a, req_b] {
        if !out.iter().any(|&v| (v - req).abs() < 1e-4) {
            out.push(req);
        }
    }
    out.sort_by(f64::total_cmp);
    out
}

fn thin_tracks(sorted: Vec<f64>, required: &[f64], cap: usize) -> Vec<f64> {
    let is_required = |v: f64| required.iter().any(|&r| (v - r).abs() < 1e-4);
    let mut dedup: Vec<f64> = Vec::with_capacity(sorted.len());
    for v in sorted {
        let is_req = is_required(v);
        if let Some(&last) = dedup.last()
            && (v - last).abs() < 2.0
        {
            if is_req && !is_required(last) {
                let _ = dedup.pop();
                dedup.push(v);
            }
            continue;
        }
        dedup.push(v);
    }
    if dedup.len() <= cap {
        return dedup;
    }
    let mut out = Vec::with_capacity(cap.saturating_add(required.len()).saturating_add(4));
    if cap <= 1 {
        if let Some(&first) = dedup.first() {
            out.push(first);
        }
    } else {
        let last_idx = dedup.len().saturating_sub(1);
        let step = last_idx.to_f64() / (cap.saturating_sub(1).to_f64());
        for k in 0..cap {
            let idx = (k.to_f64() * step).round().to_usize();
            if let Some(&v) = dedup.get(idx.min(last_idx)) {
                out.push(v);
            }
        }
    }
    let push_if_absent = |out: &mut Vec<f64>, val: f64| {
        if !out.iter().any(|&v| (v - val).abs() < 1e-4) {
            out.push(val);
        }
    };
    for &req in required {
        push_if_absent(&mut out, req);
    }
    for &req in required.iter().take(2) {
        let pos = dedup.partition_point(|&v| v < req - 1e-4);
        if let Some(prev_idx) = pos.checked_sub(1)
            && let Some(&prev_v) = dedup.get(prev_idx)
        {
            push_if_absent(&mut out, prev_v);
        }
        if let Some(&next_v) = dedup
            .get(pos)
            .filter(|&&v| (v - req).abs() >= 1e-4)
            .or_else(|| dedup.get(pos.saturating_add(1)))
        {
            push_if_absent(&mut out, next_v);
        }
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AStarState {
    f_score: f64,
    g_score: f64,
    ix: usize,
    iy: usize,
    dir: u8,
}

impl Eq for AStarState {}

impl Ord for AStarState {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f_score.total_cmp(&self.f_score)
    }
}

impl PartialOrd for AStarState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn build_astar_edge_costs(
    xs: &[f64],
    ys: &[f64],
    obstacles: &[Rect],
    prior_segments: &[Segment],
) -> (Vec<f64>, Vec<f64>) {
    let nx = xs.len();
    let ny = ys.len();
    let mut h_priors: Vec<(f64, f64, f64)> = Vec::new();
    let mut v_priors: Vec<(f64, f64, f64)> = Vec::new();
    for &seg in prior_segments {
        if seg.is_horizontal() {
            h_priors.push((seg.a.y, seg.a.x.min(seg.b.x), seg.a.x.max(seg.b.x)));
        } else {
            v_priors.push((seg.a.x, seg.a.y.min(seg.b.y), seg.a.y.max(seg.b.y)));
        }
    }

    let mut h_step_cost = vec![0.0_f64; ny.saturating_mul(nx.saturating_sub(1))];
    if nx >= 2 {
        for (iy, &y) in ys.iter().enumerate() {
            let row_obs: Vec<(f64, f64)> = obstacles
                .iter()
                .filter(|o| y > o.y + 0.5 && y < o.bottom() - 0.5)
                .map(|o| (o.x, o.right()))
                .collect();
            let row_h: Vec<(f64, f64)> = h_priors
                .iter()
                .filter(|&&(py, _, _)| (y - py).abs() <= 2.5)
                .map(|&(_, x0, x1)| (x0, x1))
                .collect();
            let mut row_v_xs: Vec<f64> = v_priors
                .iter()
                .filter(|&&(_, y0, y1)| y > y0 + 1.0 && y < y1 - 1.0)
                .map(|&(px, _, _)| px)
                .collect();
            row_v_xs.sort_by(f64::total_cmp);

            for ix in 0..nx.saturating_sub(1) {
                let (Some(&ax), Some(&bx)) = (xs.get(ix), xs.get(ix.saturating_add(1))) else {
                    continue;
                };
                let (x0, x1) = (ax.min(bx), ax.max(bx));
                let mut cost = x1 - x0;
                for &(ox0, ox1) in &row_obs {
                    if x1 > ox0 + 0.5 && x0 < ox1 - 0.5 {
                        cost += obstacle_penalty();
                    }
                }
                for &(px0, px1) in &row_h {
                    let ov = (x1.min(px1) - x0.max(px0)).max(0.0);
                    if ov > 1.0 {
                        cost += ov * COLLINEAR_PENALTY_PER_PX;
                    }
                }
                let lo = row_v_xs.partition_point(|&vx| vx <= x0 + 1.0);
                let hi = row_v_xs.partition_point(|&vx| vx < x1 - 1.0);
                {
                    cost += (hi.saturating_sub(lo).to_f64()) * CROSSING_PENALTY;
                }
                if let Some(slot) =
                    h_step_cost.get_mut(iy.saturating_mul(nx.saturating_sub(1)).saturating_add(ix))
                {
                    *slot = cost;
                }
            }
        }
    }

    let mut v_step_cost = vec![0.0_f64; nx.saturating_mul(ny.saturating_sub(1))];
    if ny >= 2 {
        for (ix, &x) in xs.iter().enumerate() {
            let col_obs: Vec<(f64, f64)> = obstacles
                .iter()
                .filter(|o| x > o.x + 0.5 && x < o.right() - 0.5)
                .map(|o| (o.y, o.bottom()))
                .collect();
            let col_v: Vec<(f64, f64)> = v_priors
                .iter()
                .filter(|&&(px, _, _)| (x - px).abs() <= 2.5)
                .map(|&(_, y0, y1)| (y0, y1))
                .collect();
            let mut col_h_ys: Vec<f64> = h_priors
                .iter()
                .filter(|&&(_, x0, x1)| x > x0 + 1.0 && x < x1 - 1.0)
                .map(|&(py, _, _)| py)
                .collect();
            col_h_ys.sort_by(f64::total_cmp);

            for iy in 0..ny.saturating_sub(1) {
                let (Some(&ay), Some(&by)) = (ys.get(iy), ys.get(iy.saturating_add(1))) else {
                    continue;
                };
                let (y0, y1) = (ay.min(by), ay.max(by));
                let mut cost = y1 - y0;
                for &(oy0, oy1) in &col_obs {
                    if y1 > oy0 + 0.5 && y0 < oy1 - 0.5 {
                        cost += obstacle_penalty();
                    }
                }
                for &(py0, py1) in &col_v {
                    let ov = (y1.min(py1) - y0.max(py0)).max(0.0);
                    if ov > 1.0 {
                        cost += ov * COLLINEAR_PENALTY_PER_PX;
                    }
                }
                let lo = col_h_ys.partition_point(|&vy| vy <= y0 + 1.0);
                let hi = col_h_ys.partition_point(|&vy| vy < y1 - 1.0);
                {
                    cost += (hi.saturating_sub(lo).to_f64()) * CROSSING_PENALTY;
                }
                if let Some(slot) =
                    v_step_cost.get_mut(ix.saturating_mul(ny.saturating_sub(1)).saturating_add(iy))
                {
                    *slot = cost;
                }
            }
        }
    }

    (h_step_cost, v_step_cost)
}

fn run_hanan_astar(
    start: Point,
    goal: Point,
    xs: &[f64],
    ys: &[f64],
    obstacles: &[Rect],
    prior_segments: &[Segment],
    max_iters: usize,
) -> Option<Vec<Point>> {
    let nx = xs.len();
    let ny = ys.len();
    let start_col = nearest_idx(xs, start.x)?;
    let start_row = nearest_idx(ys, start.y)?;
    let goal_col = nearest_idx(xs, goal.x)?;
    let goal_row = nearest_idx(ys, goal.y)?;

    let (h_step_cost, v_step_cost) = build_astar_edge_costs(xs, ys, obstacles, prior_segments);

    let total_states = nx.saturating_mul(ny).saturating_mul(3);
    let mut best_g = vec![f64::INFINITY; total_states];
    let mut parent: Vec<Option<usize>> = vec![None; total_states];
    let mut heap = BinaryHeap::new();

    let start_id = state_id(start_col, start_row, 0, nx, ny);
    if let Some(s) = best_g.get_mut(start_id) {
        *s = 0.0;
    }
    heap.push(AStarState {
        f_score: start.manhattan(goal),
        g_score: 0.0,
        ix: start_col,
        iy: start_row,
        dir: 0,
    });

    let mut goal_state: Option<usize> = None;
    let mut iterations = 0_usize;

    while let Some(cur) = heap.pop() {
        iterations = iterations.saturating_add(1);
        if iterations > max_iters {
            break;
        }
        let cur_id = state_id(cur.ix, cur.iy, cur.dir, nx, ny);
        if cur.g_score > best_g.get(cur_id).copied().unwrap_or(f64::INFINITY) + 1e-6 {
            continue;
        }
        if cur.ix == goal_col && cur.iy == goal_row {
            goal_state = Some(cur_id);
            break;
        }

        let neighbors = [
            (cur.ix.checked_sub(1), Some(cur.iy), 1_u8),
            (
                (cur.ix.saturating_add(1) < nx).then_some(cur.ix.saturating_add(1)),
                Some(cur.iy),
                1_u8,
            ),
            (Some(cur.ix), cur.iy.checked_sub(1), 2_u8),
            (
                Some(cur.ix),
                (cur.iy.saturating_add(1) < ny).then_some(cur.iy.saturating_add(1)),
                2_u8,
            ),
        ];

        for (nix_opt, niy_opt, ndir) in neighbors {
            let (Some(nix), Some(niy)) = (nix_opt, niy_opt) else {
                continue;
            };
            let (Some(&cand_x), Some(&cand_y)) = (xs.get(nix), ys.get(niy)) else {
                continue;
            };
            let nxt_pt = Point::new(cand_x, cand_y);
            let bend_cost = if cur.dir != 0 && cur.dir != ndir {
                BEND_PENALTY
            } else {
                0.0
            };
            let edge_cost = if ndir == 1 {
                let min_ix = cur.ix.min(nix);
                h_step_cost
                    .get(
                        cur.iy
                            .saturating_mul(nx.saturating_sub(1))
                            .saturating_add(min_ix),
                    )
                    .copied()
                    .unwrap_or(0.0)
            } else {
                let min_iy = cur.iy.min(niy);
                v_step_cost
                    .get(
                        cur.ix
                            .saturating_mul(ny.saturating_sub(1))
                            .saturating_add(min_iy),
                    )
                    .copied()
                    .unwrap_or(0.0)
            };
            let ng = cur.g_score + edge_cost + bend_cost;
            let nid = state_id(nix, niy, ndir, nx, ny);
            if ng + 1e-6 < best_g.get(nid).copied().unwrap_or(f64::INFINITY) {
                if let Some(bg) = best_g.get_mut(nid) {
                    *bg = ng;
                }
                if let Some(p) = parent.get_mut(nid) {
                    *p = Some(cur_id);
                }
                heap.push(AStarState {
                    f_score: ng + nxt_pt.manhattan(goal),
                    g_score: ng,
                    ix: nix,
                    iy: niy,
                    dir: ndir,
                });
            }
        }
    }

    let mut sid = goal_state?;
    let mut rev_pts = Vec::new();
    loop {
        let (ix, iy) = decode_state(sid, nx, ny);
        if let (Some(&x), Some(&y)) = (xs.get(ix), ys.get(iy)) {
            rev_pts.push(Point::new(x, y));
        }
        match parent.get(sid).copied().flatten() {
            Some(prev) => sid = prev,
            None => break,
        }
    }
    rev_pts.reverse();
    Some(rev_pts)
}

fn state_id(ix: usize, iy: usize, dir: u8, nx: usize, ny: usize) -> usize {
    dir.to_usize()
        .saturating_mul(ny)
        .saturating_add(iy)
        .saturating_mul(nx)
        .saturating_add(ix)
}

fn decode_state(id: usize, nx: usize, ny: usize) -> (usize, usize) {
    let rem = id.checked_rem(nx.saturating_mul(ny)).unwrap_or(0);
    let iy = rem.checked_div(nx).unwrap_or(0);
    let ix = rem.checked_rem(nx).unwrap_or(0);
    (ix, iy)
}

fn nearest_idx(coords: &[f64], target: f64) -> Option<usize> {
    coords
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| ((*a - target).abs()).total_cmp(&((*b - target).abs())))
        .map(|(i, _)| i)
}

pub(crate) fn segment_hits_rect(seg: Segment, r: Rect) -> bool {
    let min_x = seg.a.x.min(seg.b.x);
    let max_x = seg.a.x.max(seg.b.x);
    let min_y = seg.a.y.min(seg.b.y);
    let max_y = seg.a.y.max(seg.b.y);
    if seg.is_horizontal() {
        let y = seg.a.y;
        y > r.y + 0.5 && y < r.bottom() - 0.5 && max_x > r.x + 0.5 && min_x < r.right() - 0.5
    } else {
        let x = seg.a.x;
        x > r.x + 0.5 && x < r.right() - 0.5 && max_y > r.y + 0.5 && min_y < r.bottom() - 0.5
    }
}

pub(crate) fn segment_obstacle_penalty(seg: Segment, obstacles: &[Rect]) -> f64 {
    let mut pen = 0.0_f64;
    for obs in obstacles {
        if segment_hits_rect(seg, *obs) {
            pen += obstacle_penalty();
        }
    }
    pen
}

pub(crate) fn segment_interaction_metrics(seg: Segment, prior: &[Segment]) -> (usize, f64) {
    let mut crossings = 0_usize;
    let mut collinear = 0.0_f64;
    let s_h = seg.is_horizontal();
    let (s_min_x, s_max_x) = (seg.a.x.min(seg.b.x), seg.a.x.max(seg.b.x));
    let (s_min_y, s_max_y) = (seg.a.y.min(seg.b.y), seg.a.y.max(seg.b.y));

    for other in prior {
        let o_h = other.is_horizontal();
        let (o_min_x, o_max_x) = (other.a.x.min(other.b.x), other.a.x.max(other.b.x));
        let (o_min_y, o_max_y) = (other.a.y.min(other.b.y), other.a.y.max(other.b.y));

        if s_h == o_h {
            if s_h && (seg.a.y - other.a.y).abs() <= 2.5 {
                let overlap = (s_max_x.min(o_max_x) - s_min_x.max(o_min_x)).max(0.0);
                if overlap > 1.0 {
                    collinear += overlap;
                }
            } else if !s_h && (seg.a.x - other.a.x).abs() <= 2.5 {
                let overlap = (s_max_y.min(o_max_y) - s_min_y.max(o_min_y)).max(0.0);
                if overlap > 1.0 {
                    collinear += overlap;
                }
            }
        } else if s_h {
            let y = seg.a.y;
            let x = other.a.x;
            if x > s_min_x + 1.0 && x < s_max_x - 1.0 && y > o_min_y + 1.0 && y < o_max_y - 1.0 {
                crossings = crossings.saturating_add(1);
            }
        } else {
            let x = seg.a.x;
            let y = other.a.y;
            if x > o_min_x + 1.0 && x < o_max_x - 1.0 && y > s_min_y + 1.0 && y < s_max_y - 1.0 {
                crossings = crossings.saturating_add(1);
            }
        }
    }
    (crossings, collinear)
}

pub(crate) fn segment_interaction_penalty(seg: Segment, prior: &[Segment]) -> f64 {
    let (crossings, collinear) = segment_interaction_metrics(seg, prior);
    let c_pen = crossings.to_f64() * CROSSING_PENALTY;
    c_pen + collinear * COLLINEAR_PENALTY_PER_PX
}

pub(crate) fn simplify_orthogonal_polyline(pts: &[Point]) -> Vec<Point> {
    let mut cleaned: Vec<Point> = Vec::with_capacity(pts.len());
    for &p in pts {
        if let Some(&last) = cleaned.last()
            && p.manhattan(last) < 1e-4
        {
            continue;
        }
        while cleaned.len() >= 2 {
            let n = cleaned.len();
            let Some(&a) = cleaned.get(n.saturating_sub(2)) else {
                break;
            };
            let Some(&b) = cleaned.get(n.saturating_sub(1)) else {
                break;
            };
            let same_x = (a.x - b.x).abs() <= 1e-4 && (b.x - p.x).abs() <= 1e-4;
            let same_y = (a.y - b.y).abs() <= 1e-4 && (b.y - p.y).abs() <= 1e-4;
            if same_x || same_y {
                let _ = cleaned.pop();
            } else {
                break;
            }
        }
        cleaned.push(p);
    }
    let mut ortho: Vec<Point> = Vec::with_capacity(cleaned.len().saturating_mul(2));
    for (idx, &p) in cleaned.iter().enumerate() {
        if idx > 0
            && let Some(&prev) = ortho.last()
            && (prev.x - p.x).abs() > 1e-3
            && (prev.y - p.y).abs() > 1e-3
        {
            ortho.push(Point::new(p.x, prev.y));
        }
        ortho.push(p);
    }
    ortho
}

pub(crate) fn place_edge_labels(
    nodes: &[NodeLayout],
    parent_of: &BTreeMap<&str, Option<&str>>,
    edges: &mut [EdgeLayout],
) {
    let all_segs: Vec<Vec<Segment>> = edges
        .iter()
        .map(|e| {
            e.polyline
                .windows(2)
                .filter_map(|w| {
                    Some(Segment {
                        a: *w.first()?,
                        b: *w.get(1)?,
                    })
                })
                .collect()
        })
        .collect();

    let headers: Vec<_> = nodes.iter().filter_map(container_header_obstacle).collect();
    let mut placed_labels: Vec<Rect> = Vec::with_capacity(edges.len());
    for (edge_idx, edge) in edges.iter_mut().enumerate() {
        let Some(label_text) = edge.label.as_deref() else {
            continue;
        };
        if label_text.is_empty() {
            continue;
        }
        let (raw_w, raw_h) = estimate_text_box(label_text, 11.5);
        let box_w = raw_w + 10.0;
        let box_h = raw_h + 6.0;

        let segs = all_segs.get(edge_idx).map_or(&[][..], Vec::as_slice);
        let candidates = build_label_candidates(segs, box_w, box_h);

        let mut best_center = candidates.first().map_or_else(
            || {
                edge.polyline
                    .first()
                    .copied()
                    .unwrap_or_else(|| Point::new(0.0, 0.0))
            },
            |(pt, _)| *pt,
        );
        let mut best_penalty = f64::INFINITY;

        let frames: Vec<_> = nodes
            .iter()
            .filter(|n| n.is_container)
            .map(|n| {
                let related = is_ancestor_or_same(parent_of, &edge.source.node_id, &n.id)
                    || is_ancestor_or_same(parent_of, &edge.target.node_id, &n.id);
                (n.bbox, related)
            })
            .collect();
        let collision_cost = |center: Point, budget: Budget| {
            let cand_rect = Rect::new(center.x - box_w * 0.5, center.y - box_h * 0.5, box_w, box_h);
            label_candidate_penalty(
                cand_rect,
                nodes,
                &headers,
                &frames,
                &all_segs,
                &placed_labels,
                budget,
            )
        };
        for (center, pref_cost) in candidates {
            if let Some(penalty) = collision_cost(
                center,
                Budget {
                    base: pref_cost,
                    bound: best_penalty,
                },
            ) {
                best_penalty = penalty;
                best_center = center;
            }
        }
        // A short segment between boxes may have no room directly beside it.
        // Search just beyond its corners before letting the caption cross a frame.
        let overlaps_box = |p: Point| {
            let label = Rect::new(p.x - box_w * 0.5, p.y - box_h * 0.5, box_w, box_h);
            nodes.iter().any(|node| {
                let b = node.bbox;
                label.overlaps_with_margin(b, 0.0)
                    && (!node.is_container
                        || label.x < b.x
                        || label.right() > b.right()
                        || label.y < b.y
                        || label.bottom() > b.bottom())
            })
        };
        if overlaps_box(best_center) {
            let original = best_center;
            for &corner in std::iter::once(&original).chain(&edge.polyline) {
                for dx in [-1.0, 1.0] {
                    for dy in [-1.0, 1.0] {
                        let center = Point::new(
                            corner.x + dx * (box_w * 0.5 + 6.0),
                            corner.y + dy * (box_h * 0.5 + 6.0),
                        );
                        if overlaps_box(center) {
                            continue;
                        }
                        if let Some(penalty) = collision_cost(
                            center,
                            Budget {
                                base: 100.0,
                                bound: best_penalty,
                            },
                        ) {
                            best_penalty = penalty;
                            best_center = center;
                        }
                    }
                }
            }
        }

        placed_labels.push(Rect::new(
            best_center.x - box_w * 0.5,
            best_center.y - box_h * 0.5,
            box_w,
            box_h,
        ));
        edge.label_pos = Some(best_center);
    }
}

fn build_label_candidates(segs: &[Segment], box_w: f64, box_h: f64) -> Vec<(Point, f64)> {
    let mut ranked: Vec<(usize, Segment, f64)> = segs
        .iter()
        .enumerate()
        .map(|(i, &s)| (i, s, s.a.manhattan(s.b)))
        .collect();
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2));
    let max_len = ranked.first().map_or(1.0, |r| r.2).max(1.0);

    let mut out = Vec::new();
    let offset_y = box_h * 0.5 + 8.0;
    let offset_x = box_w * 0.5 + 9.0;

    for (_idx, seg, seg_len) in ranked {
        let len_pref = (1.0 - seg_len / max_len) * 25.0;
        let is_h = seg.is_horizontal();
        for t in [0.5_f64, 0.36, 0.64, 0.24, 0.76, 0.16, 0.84] {
            let anchor = Point::new(
                seg.a.x + (seg.b.x - seg.a.x) * t,
                seg.a.y + (seg.b.y - seg.a.y) * t,
            );
            let t_pref = (t - 0.5).abs() * 30.0;
            if is_h {
                out.push((Point::new(anchor.x, anchor.y - offset_y), len_pref + t_pref));
                out.push((
                    Point::new(anchor.x, anchor.y + offset_y),
                    len_pref + t_pref + 4.0,
                ));
                out.push((
                    Point::new(anchor.x, anchor.y - (offset_y + 14.0)),
                    len_pref + t_pref + 26.0,
                ));
                out.push((
                    Point::new(anchor.x, anchor.y + (offset_y + 14.0)),
                    len_pref + t_pref + 28.0,
                ));
            } else {
                out.push((Point::new(anchor.x + offset_x, anchor.y), len_pref + t_pref));
                out.push((
                    Point::new(anchor.x - offset_x, anchor.y),
                    len_pref + t_pref + 4.0,
                ));
                out.push((
                    Point::new(anchor.x + (offset_x + 14.0), anchor.y),
                    len_pref + t_pref + 26.0,
                ));
                out.push((
                    Point::new(anchor.x - (offset_x + 14.0), anchor.y),
                    len_pref + t_pref + 28.0,
                ));
            }
            out.push((anchor, len_pref + t_pref + 900.0));
        }
    }
    out
}

/// What a label position already costs, and what it must stay below to be chosen.
#[derive(Clone, Copy)]
struct Budget {
    base: f64,
    bound: f64,
}

/// `budget.base` plus the collisions of `cand`, if below `budget.bound`. Penalties only add up,
/// so the search stops as soon as they reach it.
fn label_candidate_penalty(
    cand: Rect,
    nodes: &[NodeLayout],
    headers: &[Rect],
    frames: &[(Rect, bool)],
    all_segs: &[Vec<Segment>],
    placed_labels: &[Rect],
    Budget { base, bound }: Budget,
) -> Option<f64> {
    let over = |pen: f64| base + pen >= bound;
    let mut pen = 0.0_f64;
    if cand.x < 4.0 || cand.y < 4.0 {
        pen += 800.0;
    }

    for header in headers {
        if cand.overlaps_with_margin(*header, 4.0) {
            pen += 12000.0;
        }
    }
    for &(frame, related) in frames {
        let inside = cand.x >= frame.x + 4.0
            && cand.right() <= frame.right() - 4.0
            && cand.y >= frame.y + 4.0
            && cand.bottom() <= frame.bottom() - 4.0;
        if (!related || !inside) && cand.overlaps_with_margin(frame, 4.0) {
            pen += 12000.0;
        }
    }
    if over(pen) {
        return None;
    }
    for leaf in nodes.iter().filter(|n| !n.is_container) {
        if cand.overlaps_with_margin(leaf.bbox, 2.0) {
            pen += 12000.0;
        }
    }

    let padded = cand.expand(2.0);
    for seg_list in all_segs {
        if over(pen) {
            return None;
        }
        for &seg in seg_list {
            if segment_hits_rect(seg, padded) {
                pen += 1200.0;
            }
        }
    }

    for prev in placed_labels {
        if cand.overlaps_with_margin(*prev, 3.0) {
            pen += 6000.0;
        }
    }
    Some(base + pen).filter(|total| *total < bound)
}

/// Minimum straight run (`px`) an arrowhead needs at a directed edge end.
pub const MIN_ARROW_RUN: f64 = 14.0;

/// Lengthen too-short final runs at arrow ends so arrowheads do not crowd a bend,
/// upgrading tight Z-edges and two-point stubs that simple run sliding cannot extend.
pub fn enforce_min_arrow_runs(edges: &mut [EdgeLayout], nodes: &[NodeLayout], min_run: f64) {
    if classic_routing() {
        enforce_min_arrow_runs_classic(edges, nodes, min_run);
        return;
    }
    bend_budget::complete_arrow_runs(edges, nodes, min_run);
}

fn enforce_min_arrow_runs_classic(edges: &mut [EdgeLayout], nodes: &[NodeLayout], min_run: f64) {
    for edge in edges.iter_mut() {
        let leaf_hits = |a: Point, b: Point| -> bool {
            nodes.iter().any(|n| {
                !n.is_container
                    && n.id != edge.source.node_id
                    && n.id != edge.target.node_id
                    && shrink_rect(n.bbox, 1.0).is_some_and(|r| run_hits_rect_classic(a, b, r))
            })
        };
        if edge.directed {
            let mut pts = edge.polyline.clone();
            if slide_end_run_classic(&mut pts, min_run, &leaf_hits) {
                edge.polyline = pts;
            }
        }
        if edge.bidirectional {
            let mut pts: Vec<Point> = edge.polyline.iter().rev().copied().collect();
            if slide_end_run_classic(&mut pts, min_run, &leaf_hits) {
                pts.reverse();
                edge.polyline = pts;
            }
        }
    }
}

fn run_hits_rect_classic(a: Point, b: Point, r: Rect) -> bool {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    x0 < r.right() && x1 > r.x && y0 < r.bottom() && y1 > r.y
}

/// Slide the bend nearest the polyline tail away from it; returns whether `pts` changed.
fn slide_end_run_classic(
    pts: &mut [Point],
    min_run: f64,
    leaf_hits: &dyn Fn(Point, Point) -> bool,
) -> bool {
    let n = pts.len();
    if n < 4 {
        return false;
    }
    let (Some(&p4), Some(&p3), Some(&p2), Some(&p1)) = (
        pts.get(n.saturating_sub(4)),
        pts.get(n.saturating_sub(3)),
        pts.get(n.saturating_sub(2)),
        pts.get(n.saturating_sub(1)),
    ) else {
        return false;
    };
    let horizontal = (p2.y - p1.y).abs() < 1e-6;
    let vertical = (p2.x - p1.x).abs() < 1e-6;
    if horizontal == vertical {
        return false;
    }
    let run = (p2.x - p1.x).abs() + (p2.y - p1.y).abs();
    if run >= min_run {
        return false;
    }
    let delta = min_run - run;
    // Unit step from the end point toward the bend (away from the arrowhead).
    let (ux, uy) = if horizontal {
        ((p2.x - p1.x).signum(), 0.0)
    } else {
        (0.0, (p2.y - p1.y).signum())
    };
    let shift = |p: Point| Point {
        x: p.x + ux * delta,
        y: p.y + uy * delta,
    };
    let (n3, n2) = (shift(p3), shift(p2));
    // The run P4 -> P3 must stay a positive-length run in its original direction.
    let before = (p3.x - p4.x) * ux + (p3.y - p4.y) * uy;
    let after = (n3.x - p4.x) * ux + (n3.y - p4.y) * uy;
    if after * before <= 0.0 || after.abs() < 6.0 {
        return false;
    }
    if leaf_hits(p4, n3) || leaf_hits(n3, n2) || leaf_hits(n2, p1) {
        return false;
    }
    if let Some(slot) = pts.get_mut(n.saturating_sub(3)) {
        *slot = n3;
    }
    if let Some(slot) = pts.get_mut(n.saturating_sub(2)) {
        *slot = n2;
    }
    true
}

/// Offsets (px) tried below a header strip, then above the frame, when moving a run out of it.
const HEADER_LANE_BELOW: [f64; 3] = [8.0, 14.0, 20.0];
const HEADER_LANE_ABOVE: [f64; 2] = [10.0, 16.0];

/// Title strip height the scorer and analyzer treat as a container header.
fn header_strip_height(n: &NodeLayout) -> f64 {
    28.0_f64.min((n.bbox.height - 2.0).max(1.0))
}

/// Move interior horizontal runs out of the title strip of a container that encloses an
/// endpoint.
///
/// The router only avoids the title text, but a run along the strip still reads as a wire
/// through the header (the scorer and analyzer count it as an edge-node hit). Each such run
/// slides just below the strip or just above the frame; the move is kept only when it removes
/// hits for that edge without shortening an end run below [`MIN_ARROW_RUN`] or reversing a
/// segment. Among valid moves the one adding the fewest crossings, then the smallest shift, wins.
pub fn clear_header_lanes(edges: &mut [EdgeLayout], nodes: &[NodeLayout]) {
    let parent_of: BTreeMap<&str, Option<&str>> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()))
        .collect();
    let strip_of = |n: &NodeLayout| {
        let h = header_strip_height(n);
        (
            n.bbox.y + 1.0,
            n.bbox.y + h,
            n.bbox.x + 2.0,
            n.bbox.right() - 2.0,
        )
    };
    for idx in 0..edges.len() {
        let Some(edge) = edges.get(idx) else {
            continue;
        };
        let (src, dst) = (edge.source.node_id.clone(), edge.target.node_id.clone());
        let frames: Vec<&NodeLayout> = nodes
            .iter()
            .filter(|n| {
                n.is_container
                    && !n.label.is_empty()
                    && (is_ancestor_or_same(&parent_of, &src, &n.id)
                        || is_ancestor_or_same(&parent_of, &dst, &n.id))
            })
            .collect();
        if frames.is_empty() {
            continue;
        }
        for _ in 0..4 {
            let Some(edge) = edges.get(idx) else {
                break;
            };
            let pts = edge.polyline.clone();
            let hits_before = edge_hits(nodes, edge);
            if hits_before == 0 || pts.len() < 4 {
                break;
            }
            // First interior horizontal run lying in an enclosing title strip.
            let found = (1..pts.len().saturating_sub(2)).find_map(|k| {
                let (a, b) = (*pts.get(k)?, *pts.get(k.saturating_add(1))?);
                if (a.y - b.y).abs() > 1e-6 || (a.x - b.x).abs() < 12.0 {
                    return None;
                }
                frames.iter().find_map(|f| {
                    let (top, bottom, left, right) = strip_of(f);
                    (a.y >= top - 0.01
                        && a.y <= bottom + 0.01
                        && a.x.max(b.x) >= left
                        && a.x.min(b.x) <= right)
                        .then_some((k, *f))
                })
            });
            let Some((k, frame)) = found else {
                break;
            };
            let old_y = pts.get(k).map_or(0.0, |p| p.y);
            let below = frame.bbox.y + header_strip_height(frame) + 1.0;
            let targets = HEADER_LANE_BELOW
                .iter()
                .map(|d| below + d)
                .chain(HEADER_LANE_ABOVE.iter().map(|d| frame.bbox.y - d));
            let others: Vec<Segment> = edges
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != idx)
                .flat_map(|(_, e)| polyline_segments(&e.polyline))
                .collect();
            let crossings = |poly: &[Point]| -> usize {
                polyline_segments(poly)
                    .map(|seg| segment_interaction_metrics(seg, &others).0)
                    .sum()
            };
            let mut best: Option<((usize, f64), Vec<Point>)> = None;
            for y in targets {
                let Some(cand) = shift_run(&pts, k, y) else {
                    continue;
                };
                let mut trial = edge.clone();
                trial.polyline.clone_from(&cand);
                if edge_hits(nodes, &trial) >= hits_before {
                    continue;
                }
                let key = (crossings(&cand), (y - old_y).abs());
                if best.as_ref().is_none_or(|(k0, _)| key < *k0) {
                    best = Some((key, cand));
                }
            }
            let Some((_, cand)) = best else {
                break;
            };
            let new_y = cand.get(k).map_or(old_y, |p| p.y);
            let Some(edge) = edges.get_mut(idx) else {
                break;
            };
            let (x0, x1) = (
                pts.get(k).map_or(0.0, |p| p.x),
                pts.get(k.saturating_add(1)).map_or(0.0, |p| p.x),
            );
            if let Some(lp) = edge.label_pos.as_mut()
                && (lp.y - old_y).abs() <= 20.0
                && lp.x >= x0.min(x1) - 1.0
                && lp.x <= x0.max(x1) + 1.0
            {
                lp.y += new_y - old_y;
            }
            edge.polyline = cand;
        }
    }
}

fn polyline_segments(poly: &[Point]) -> impl Iterator<Item = Segment> + '_ {
    poly.windows(2).filter_map(|w| match *w {
        [a, b] => Some(Segment { a, b }),
        _ => None,
    })
}

fn edge_hits(nodes: &[NodeLayout], edge: &EdgeLayout) -> usize {
    let mut hits = 0_usize;
    super::scorer::visit_edge_node_hits(nodes, std::slice::from_ref(edge), |_, _| {
        hits = hits.saturating_add(1);
    });
    hits
}

/// Move the horizontal run between points `k` and `k + 1` to `y`, keeping the neighbouring
/// vertical segments' directions and the end runs at least [`MIN_ARROW_RUN`] long.
fn shift_run(pts: &[Point], k: usize, y: f64) -> Option<Vec<Point>> {
    let last = pts.len().checked_sub(1)?;
    let mut out = pts.to_vec();
    for i in [k, k.saturating_add(1)] {
        out.get_mut(i)?.y = y;
    }
    for (fixed, moved) in [
        (k.checked_sub(1)?, k),
        (k.saturating_add(2), k.saturating_add(1)),
    ] {
        let (Some(&f), Some(&old), Some(&new)) = (pts.get(fixed), pts.get(moved), out.get(moved))
        else {
            return None;
        };
        if (f.x - old.x).abs() > 1e-6 {
            return None;
        }
        let (before, after) = (old.y - f.y, new.y - f.y);
        let terminal = fixed == 0 || fixed == last;
        let min_len = if terminal { MIN_ARROW_RUN } else { 4.0 };
        if before.signum() != after.signum() || after.abs() < min_len {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod face_slot_order_tests {
    use super::*;

    #[test]
    fn face_slot_order_is_a_total_order_for_near_equal_angle_keys() {
        // Keys 0.7e-3 apart: neighbours compare "equal" but the ends do not (non-transitive
        // with a raw epsilon test), which makes `sort_by` panic on large inputs.
        let entries: Vec<FaceSlotEntry> = (0..400_usize)
            .map(|i| FaceSlotEntry {
                angle_key: i.to_f64() * 0.0007 - 0.14,
                span: ((i * 7919) % 13).to_f64(),
                plan_idx: i,
                is_src: i % 2 == 0,
                cyclic_band: 0,
                cyclic_coord: 0.0,
                target_axis_coord: 0.0,
            })
            .collect();
        for a in &entries {
            for b in &entries {
                assert_eq!(face_slot_order(a, b), face_slot_order(b, a).reverse());
                for c in entries.iter().step_by(37) {
                    if face_slot_order(a, b).is_le() && face_slot_order(b, c).is_le() {
                        assert!(
                            face_slot_order(a, c).is_le(),
                            "not transitive: {} {} {}",
                            a.plan_idx,
                            b.plan_idx,
                            c.plan_idx
                        );
                    }
                }
            }
        }
        let mut sorted = entries;
        sorted.sort_by(face_slot_order);
        assert!(sorted.is_sorted_by(|a, b| face_slot_order(a, b).is_le()));
    }

    #[test]
    fn thin_tracks_preserves_outer_perimeters_and_endpoint_escape_lanes() {
        let mut sorted: Vec<f64> = (0..120_usize).map(|i| i.to_f64() * 10.0).collect();
        let s = 350.0;
        let d = 820.0;
        let outer_lo = -18.0;
        let outer_hi = 1218.0;
        sorted.extend([outer_lo, outer_hi]);
        sorted.sort_by(f64::total_cmp);

        let required = [s, d, outer_lo, outer_hi];
        let out = thin_tracks(sorted, &required, 20);

        for req in [
            outer_lo,
            outer_hi,
            s,
            d,
            s - 10.0,
            s + 10.0,
            d - 10.0,
            d + 10.0,
        ] {
            assert!(
                out.iter().any(|&v| (v - req).abs() < 1e-4),
                "expected preserved track {req} in {out:?}"
            );
        }
    }

    fn test_node(id: &str, is_container: bool, bbox: Rect, label: &str) -> NodeLayout {
        NodeLayout {
            id: id.to_owned(),
            parent_id: None,
            is_container,
            label: label.to_owned(),
            shape: NodeShape::Rectangle,
            bbox,
            detail_lines: Vec::new(),
            style: crate::ir::VisualStyle::default(),
        }
    }

    #[test]
    fn container_header_obstacle_blocks_x_plus_10_vertical_wire() {
        let container = test_node(
            "c0",
            true,
            Rect::new(100.0, 200.0, 240.0, 180.0),
            "Edge Ingress",
        );

        let obs = container_header_obstacle(&container).expect("header obstacle");
        let seg = Segment {
            a: Point::new(110.0, 180.0),
            b: Point::new(110.0, 250.0),
        };
        assert!(
            segment_obstacle_penalty(seg, &[obs]) > 0.0,
            "x = bbox.x + 10.0 vertical segment must be blocked by {obs:?}"
        );
    }

    #[test]
    fn route_single_edge_prefers_clean_escalated_route_over_out_of_window_hit() {
        let src_pt = Point::new(0.0, 100.0);
        let dst_pt = Point::new(0.0, 200.0);
        // Obstacle 1 straddles x=140 so the first window sees it; obstacle 2 sits at
        // `obs1.right() + 16.0` right outside `pad = 140` on its outer escape lane.
        let obs1 = Rect::new(80.0, 80.0, 100.0, 140.0);
        let obs2 = Rect::new(186.0, 60.0, 120.0, 180.0);
        let obstacles = [obs1, obs2];

        let pts = route_single_edge(
            src_pt,
            PortSide::Right,
            dst_pt,
            PortSide::Right,
            &obstacles,
            &[],
            &[],
            &[],
        );
        let total_pen: f64 = pts
            .windows(2)
            .map(|w| segment_obstacle_penalty(Segment { a: w[0], b: w[1] }, &obstacles))
            .sum();
        assert_eq!(total_pen, 0.0, "expected obstacle-free route, got {pts:?}");
    }

    #[test]
    fn repair_endpoint_approach_avoids_close_neighbor_obstacle() {
        let src = test_node("src", false, Rect::new(100.0, 100.0, 80.0, 60.0), "S");
        let blocker = test_node("blk", false, Rect::new(192.0, 90.0, 80.0, 80.0), "B");
        let dst = test_node("dst", false, Rect::new(320.0, 100.0, 80.0, 60.0), "D");

        let nodes = vec![src.clone(), blocker, dst.clone()];
        let parents = BTreeMap::from([("src", None), ("blk", None), ("dst", None)]);
        // Simulate a reversed initial approach into `src` (going left inside src.bbox).
        let mut edge = EdgeLayout {
            id: "e0".to_owned(),
            label: None,
            label_pos: None,
            directed: true,
            bidirectional: false,
            style: crate::ir::EdgeVisualStyle::default(),
            source: crate::ir::EndpointRef::node("src"),
            target: crate::ir::EndpointRef::node("dst"),
            polyline: vec![
                Point::new(180.0, 130.0),
                Point::new(165.0, 130.0),
                Point::new(305.0, 130.0),
                Point::new(320.0, 130.0),
            ],
        };
        repair_endpoint_approach(&mut edge, &src, &dst, &nodes, &parents);
        let [_, s] = [edge.polyline[0], edge.polyline[1]];
        let [d, end] = [
            edge.polyline[edge.polyline.len() - 2],
            edge.polyline[edge.polyline.len() - 1],
        ];
        assert!(points_outward(edge.polyline[0], s, PortSide::Right));
        assert!(points_outward(end, d, PortSide::Left));
        let obs = collect_edge_obstacles(&nodes, &parents, "src", "dst", src.bbox, dst.bbox);
        let pen: f64 = edge
            .polyline
            .windows(2)
            .map(|w| segment_obstacle_penalty(Segment { a: w[0], b: w[1] }, &obs))
            .sum();
        assert_eq!(
            pen, 0.0,
            "expected obstacle-free repair: {:?}",
            edge.polyline
        );
    }

    #[test]
    fn inter_container_vertically_offset_leaves_route_through_facing_borders() {
        let mut nodes = vec![
            test_node("left", true, Rect::new(0.0, 0.0, 160.0, 320.0), "Left"),
            test_node("left.a", false, Rect::new(30.0, 50.0, 90.0, 40.0), "a"),
            test_node("right", true, Rect::new(220.0, 0.0, 160.0, 320.0), "Right"),
            test_node("right.b", false, Rect::new(250.0, 240.0, 90.0, 40.0), "b"),
        ];
        nodes[1].parent_id = Some("left".to_owned());
        nodes[3].parent_id = Some("right".to_owned());
        let edges = vec![EdgeSpec {
            id: "e0".to_owned(),
            source: crate::ir::EndpointRef::node("left.a"),
            target: crate::ir::EndpointRef::node("right.b"),
            label: None,
            directed: true,
            bidirectional: false,
            style: crate::ir::EdgeVisualStyle::default(),
        }];
        let border_plans = crate::layout::hierarchy::assign_container_border_ports(&nodes, &edges);
        let routed = route_edges_with_border_ports(&nodes, &[], &edges, &border_plans);
        assert!(
            satisfies_border_plan(&routed[0].polyline, &border_plans[0]),
            "expected route through facing Right->Left borders: {:?}",
            routed[0].polyline
        );
    }

    #[test]
    fn planar_cyclic_order_preserves_unequal_parallel_branches_and_explicit_port_intervals() {
        // 1) Unequal-length parallel branches feeding a tall collector keep ascending y order.
        let nodes = vec![
            test_node("upper", false, Rect::new(195.0, 111.0, 90.0, 44.0), "upper"),
            test_node(
                "middle",
                false,
                Rect::new(534.0, 171.0, 90.0, 44.0),
                "middle",
            ),
            test_node("lower", false, Rect::new(218.0, 263.0, 90.0, 44.0), "lower"),
            test_node(
                "collect",
                false,
                Rect::new(850.0, 0.0, 100.0, 580.0),
                "collect",
            ),
        ];
        let edges: Vec<EdgeSpec> = ["lower", "upper", "middle"]
            .into_iter()
            .enumerate()
            .map(|(i, src)| EdgeSpec {
                id: format!("e{i}"),
                source: crate::ir::EndpointRef::node(src),
                target: crate::ir::EndpointRef::node("collect"),
                label: None,
                directed: true,
                bidirectional: false,
                style: crate::ir::EdgeVisualStyle::default(),
            })
            .collect();
        let routed = route_edges(&nodes, &[], &edges);
        let y_for = |src: &str| {
            routed
                .iter()
                .find(|e| e.source.node_id == src)
                .and_then(|e| e.polyline.last().map(|p| p.y))
                .expect("endpoint y")
        };
        assert!(y_for("upper") < y_for("middle") && y_for("middle") < y_for("lower"));

        // 2) Mixed explicit + implicit ports partition implicit slots on matching intervals.
        let mut mixed_edges = edges;
        mixed_edges[2].target.port_id = Some("in_mid".to_owned());
        let ports = vec![PortLayout {
            node_id: "collect".to_owned(),
            port_id: "in_mid".to_owned(),
            side: PortSide::Left,
            position: Point::new(850.0, 193.0),
        }];
        let mixed = route_edges(&nodes, &ports, &mixed_edges);
        let my_for = |src: &str| {
            mixed
                .iter()
                .find(|e| e.source.node_id == src)
                .and_then(|e| e.polyline.last().map(|p| p.y))
                .expect("mixed endpoint y")
        };
        assert!(my_for("upper") < 193.0);
        assert!((my_for("middle") - 193.0).abs() < 1e-4);
        assert!(my_for("lower") > 193.0);
    }
}
