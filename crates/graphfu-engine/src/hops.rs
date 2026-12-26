//! Line-hop ("bridge") planning for crossing orthogonal edges.
//!
//! Where a horizontal edge segment crosses a vertical one, the horizontal segment is drawn with a
//! small semicircular bump over the vertical edge so readers can see the two edges *cross* rather
//! than *join*. Hops are purely a rendering refinement: the routed [`EdgeLayout::polyline`]
//! geometry is unchanged, and the analyzer collapses hops back to their straight baseline
//! (`graphfu_eval::analyzer::geometry::collapse_hops`) so they never count as bends, extra length
//! or non-orthogonality.
//!
//! # Rules
//!
//! A crossing is only bridged when *all* of the following hold; otherwise it stays a plain
//! crossing:
//!
//! 1. A horizontal segment crosses a vertical one in both segments' interiors (horizontal hops
//!    over vertical, by convention, so the choice is deterministic and consistent).
//! 2. The hop clears both segments' ends: a radius plus padding, plus the corner fillet radius
//!    at bends and the arrowhead length at arrow ends.
//! 3. Crossings closer together than a hop is wide are merged into one wider hop (up to
//!    [`MAX_GROUP`] crossings and [`MAX_GROUP_SPAN`] px) so dense parallel "metro" bundles are
//!    bridged by a single semicircular or flat-top stadium bridge arch; larger bundles are left as
//!    plain crossings.
//! 4. The hop footprint (above, else below) must not touch a leaf node, an edge label, a
//!    container border, or any other edge segment.

use crate::ir::{Point, Rect};
use crate::layout::{EdgeLayout, LayoutResult, NodeLayout};
use crate::num::Cast as _;

/// Maximum number of parallel crossings bridged by one merged hop.
pub const MAX_GROUP: usize = 32;
/// Maximum distance between the outer crossings of a merged hop.
pub const MAX_GROUP_SPAN: f64 = 180.0;
/// Arrowhead marker length (px) that a hop must stay clear of.
const ARROW_LEN: f64 = 12.0;
/// Extra padding beyond the hop radius kept on each side of a hop.
const SIDE_PAD: f64 = 3.5;
/// Maximum hop height (px).
const MAX_HEIGHT: f64 = 8.0;

/// A planned hop along one polyline segment.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Hop {
    /// Centre of the hop on the segment baseline.
    pub center: Point,
    /// Half-width along the segment.
    pub rx: f64,
    /// Bump height perpendicular to the segment.
    pub ry: f64,
    /// True when the bump rises toward smaller `y`.
    pub up: bool,
    /// Number of crossings this hop bridges (from 1 to [`MAX_GROUP`]).
    pub members: usize,
}

/// Hops per edge, then per polyline segment (`plan[edge][segment]`).
pub type HopPlan = Vec<Vec<Vec<Hop>>>;

struct Seg {
    edge: usize,
    idx: usize,
    a: Point,
    b: Point,
    /// What sits at the `a` end of the segment.
    end_a: End,
    /// What sits at the `b` end of the segment.
    end_b: End,
}

/// Feature at a segment end that a hop must keep clear of.
#[derive(Clone, Copy)]
struct End {
    /// An arrowhead marker is drawn here.
    arrow: bool,
    /// The end is a polyline bend rather than an edge endpoint.
    bend: bool,
}

impl Seg {
    fn is_horizontal(&self) -> bool {
        (self.a.y - self.b.y).abs() < 1e-6 && (self.a.x - self.b.x).abs() > 1e-6
    }

    fn is_vertical(&self) -> bool {
        (self.a.x - self.b.x).abs() < 1e-6 && (self.a.y - self.b.y).abs() > 1e-6
    }

    fn bbox(&self, pad: f64) -> Rect {
        let x0 = self.a.x.min(self.b.x) - pad;
        let y0 = self.a.y.min(self.b.y) - pad;
        let x1 = self.a.x.max(self.b.x) + pad;
        let y1 = self.a.y.max(self.b.y) + pad;
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// Approximate edge-label box as emitted by the SVG renderer (`11.5px` text, `14px` lines).
pub(crate) fn label_box(edge: &EdgeLayout) -> Option<Rect> {
    let text = edge.label.as_deref().filter(|t| !t.is_empty())?;
    let pos = edge.label_pos?;
    let lines: Vec<&str> = text.lines().collect();
    let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let (w, h) = (
        widest.to_f64() * 6.6 + 10.0,
        (lines.len().max(1).to_f64()) * 14.0 + 4.0,
    );
    Some(Rect::new(pos.x - w * 0.5, pos.y - h * 0.5, w, h))
}

fn collect_segments(edges: &[EdgeLayout]) -> Vec<Seg> {
    let mut segs = Vec::new();
    for (e_idx, edge) in edges.iter().enumerate() {
        let n = edge.polyline.len();
        if n < 2 || edge.style.lifeline {
            continue;
        }
        for (i, w) in edge.polyline.windows(2).enumerate() {
            let [a, b] = *w else {
                continue;
            };
            segs.push(Seg {
                edge: e_idx,
                idx: i,
                a,
                b,
                end_a: End {
                    arrow: i == 0 && edge.bidirectional,
                    bend: i > 0,
                },
                end_b: End {
                    arrow: i.saturating_add(2) == n && (edge.directed || edge.bidirectional),
                    bend: i.saturating_add(2) < n,
                },
            });
        }
    }
    segs
}

/// Required clearance from a segment end to the nearest hop edge.
fn end_margin(base: f64, end: End, corner_radius: f64) -> f64 {
    base + if end.bend { corner_radius } else { 0.0 } + if end.arrow { ARROW_LEN } else { 0.0 }
}

struct Candidate {
    x: f64,
    vert: usize,
}

/// Plan hops for every edge in `layout`.
///
/// `radius` is the base hop radius (`px`); `corner_radius` is the edge corner fillet radius used
/// by the renderer (so hops never run into a fillet).
#[must_use]
pub fn plan_hops(layout: &LayoutResult, radius: f64, corner_radius: f64) -> HopPlan {
    plan_hops_for(&layout.nodes, &layout.edges, radius, corner_radius)
}

/// Like [`plan_hops`], for a node/edge set that is not (yet) wrapped in a [`LayoutResult`].
#[must_use]
pub fn plan_hops_for(
    nodes: &[NodeLayout],
    edges: &[EdgeLayout],
    radius: f64,
    corner_radius: f64,
) -> HopPlan {
    let mut plan: HopPlan = edges
        .iter()
        .map(|e| vec![Vec::new(); e.polyline.len().saturating_sub(1)])
        .collect();
    if radius <= 0.5 {
        return plan;
    }

    let segs = collect_segments(edges);
    let leaf_rects: Vec<Rect> = nodes
        .iter()
        .filter(|n| !n.is_container)
        .map(|n| n.bbox)
        .collect();
    let container_rects: Vec<Rect> = nodes
        .iter()
        .filter(|n| n.is_container)
        .map(|n| n.bbox)
        .collect();
    let labels: Vec<Rect> = edges.iter().filter_map(label_box).collect();

    for (h_i, h) in segs.iter().enumerate() {
        if !h.is_horizontal() {
            continue;
        }
        let y = h.a.y;
        let (x_lo, x_hi) = (h.a.x.min(h.b.x), h.a.x.max(h.b.x));
        let left_is_a = h.a.x < h.b.x;
        let (m_lo, m_hi) = {
            let ma = end_margin(radius + SIDE_PAD, h.end_a, corner_radius);
            let mb = end_margin(radius + SIDE_PAD, h.end_b, corner_radius);
            if left_is_a { (ma, mb) } else { (mb, ma) }
        };

        // 1. Crossing candidates with vertical segments of *other* edges.
        let mut cands: Vec<Candidate> = Vec::new();
        for (v_i, v) in segs.iter().enumerate() {
            if v.edge == h.edge || !v.is_vertical() {
                continue;
            }
            let x = v.a.x;
            let (y_lo, y_hi) = (v.a.y.min(v.b.y), v.a.y.max(v.b.y));
            if y <= y_lo || y >= y_hi || x <= x_lo || x >= x_hi {
                continue;
            }
            let v_margin_a = end_margin(3.0, v.end_a, corner_radius);
            let v_margin_b = end_margin(3.0, v.end_b, corner_radius);
            let (near_a, near_b) = ((y - v.a.y).abs(), (y - v.b.y).abs());
            if near_a < v_margin_a || near_b < v_margin_b {
                continue;
            }
            cands.push(Candidate { x, vert: v_i });
        }
        if cands.is_empty() {
            continue;
        }
        cands.sort_by(|a, b| a.x.total_cmp(&b.x));

        // 2. Cluster crossings that cannot each get their own hop.
        let min_gap = 2.0 * (radius + SIDE_PAD);
        let mut groups: Vec<Vec<&Candidate>> = Vec::new();
        for c in &cands {
            match groups.last_mut() {
                Some(g) if c.x - g.last().map_or(f64::MIN, |p| p.x) < min_gap => g.push(c),
                _ => groups.push(vec![c]),
            }
        }

        for group in groups {
            let (Some(first), Some(last)) = (group.first(), group.last()) else {
                continue;
            };
            let span = last.x - first.x;
            if group.len() > MAX_GROUP || span > MAX_GROUP_SPAN {
                continue;
            }
            let cx = f64::midpoint(first.x, last.x);
            let rx = span * 0.5 + radius;
            let ry = if span > radius {
                (radius + 1.5).min(MAX_HEIGHT)
            } else {
                rx.min(MAX_HEIGHT)
            };
            if cx - rx - (m_lo - radius) < x_lo || cx + rx + (m_hi - radius) > x_hi {
                continue;
            }
            let member_verts: Vec<usize> = group.iter().map(|c| c.vert).collect();

            let try_dir = |up: bool| -> bool {
                let pad = 1.5;
                let (fy0, fy1) = if up {
                    (y - ry - pad, y - 0.75)
                } else {
                    (y + 0.75, y + ry + pad)
                };
                let foot = Rect::new(cx - rx - pad, fy0, 2.0 * (rx + pad), fy1 - fy0);
                if leaf_rects.iter().any(|r| rects_overlap(foot, *r))
                    || labels.iter().any(|r| rects_overlap(foot, *r))
                {
                    return false;
                }
                // Keep clear of container borders (all four sides, 2px band).
                for c in &container_rects {
                    let outer = Rect::new(c.x - 2.0, c.y - 2.0, c.width + 4.0, c.height + 4.0);
                    let inner = Rect::new(c.x + 2.0, c.y + 2.0, c.width - 4.0, c.height - 4.0);
                    let inside_inner = foot.x >= inner.x
                        && foot.y >= inner.y
                        && foot.right() <= inner.right()
                        && foot.bottom() <= inner.bottom();
                    if rects_overlap(foot, outer) && !inside_inner {
                        return false;
                    }
                }
                for (o_i, o) in segs.iter().enumerate() {
                    if o_i == h_i || member_verts.contains(&o_i) {
                        continue;
                    }
                    if rects_overlap(foot, o.bbox(0.75)) {
                        return false;
                    }
                }
                true
            };

            let up = if try_dir(true) {
                true
            } else if try_dir(false) {
                false
            } else {
                continue;
            };
            if let Some(slot) = plan
                .get_mut(h.edge)
                .and_then(|per_edge| per_edge.get_mut(h.idx))
            {
                slot.push(Hop {
                    center: Point { x: cx, y },
                    rx,
                    ry,
                    up,
                    members: group.len(),
                });
            }
        }
    }

    for per_edge in &mut plan {
        for per_seg in per_edge {
            per_seg.sort_by(|a, b| a.center.x.total_cmp(&b.center.x));
        }
    }
    plan
}
