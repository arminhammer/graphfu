//! Pure 2D geometric primitives, Bézier flattening, and intersection utilities.

use crate::num::Portable;
use usvg::tiny_skia_path::{self, PathSegment, Transform};

const FLATTEN_TOLERANCE: f64 = 1.0;
const MAX_FLATTEN_DEPTH: u8 = 8;
const TAN_FIVE_DEG: f64 = 0.087_488_663_5;
const PARALLEL_SIN_EPS: f64 = 0.035;
const MIN_COLLINEAR_OVERLAP_PX: f64 = 6.0;

/// 2D Cartesian point in SVG user-space coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    /// Construct a point `(x, y)`.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Euclidean distance between `self` and `other`.
    #[must_use]
    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).det_hypot(self.y - other.y)
    }

    /// Linearly interpolate between `self` and `other` by `t`.
    #[must_use]
    pub fn lerp(self, other: Self, t: f64) -> Self {
        Self {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
        }
    }

    fn sub(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    fn cross(self, other: Self) -> f64 {
        self.x * other.y - self.y * other.x
    }

    fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y
    }

    fn len(self) -> f64 {
        self.x.det_hypot(self.y)
    }
}

/// Axis-aligned bounding rectangle in SVG user-space coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Rect {
    /// Left edge.
    pub min_x: f64,
    /// Top edge.
    pub min_y: f64,
    /// Right edge.
    pub max_x: f64,
    /// Bottom edge.
    pub max_y: f64,
}

impl Rect {
    /// Construct a normalized bounding box from two corners.
    #[must_use]
    pub const fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x: min_x.min(max_x),
            min_y: min_y.min(max_y),
            max_x: min_x.max(max_x),
            max_y: min_y.max(max_y),
        }
    }

    /// Build the bounding box enclosing `points`, or `None` if empty.
    #[must_use]
    pub fn from_points(points: &[Point]) -> Option<Self> {
        let first = points.first()?;
        let mut rect = Self::new(first.x, first.y, first.x, first.y);
        for p in points.iter().skip(1) {
            rect.min_x = rect.min_x.min(p.x);
            rect.min_y = rect.min_y.min(p.y);
            rect.max_x = rect.max_x.max(p.x);
            rect.max_y = rect.max_y.max(p.y);
        }
        Some(rect)
    }

    /// Bounding rectangle enclosing both `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    /// Rectangle width (`>= 0`).
    #[must_use]
    pub fn width(self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    /// Rectangle height (`>= 0`).
    #[must_use]
    pub fn height(self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    /// Rectangle area (`>= 0`).
    #[must_use]
    pub fn area(self) -> f64 {
        self.width() * self.height()
    }

    /// Geometric center of `self`.
    #[must_use]
    pub const fn center(self) -> Point {
        Point::new(
            f64::midpoint(self.min_x, self.max_x),
            f64::midpoint(self.min_y, self.max_y),
        )
    }

    /// Overlapping sub-rectangle of `self` and `other`, if their interiors intersect.
    #[must_use]
    pub fn intersection_rect(self, other: Self) -> Option<Self> {
        let min_x = self.min_x.max(other.min_x);
        let min_y = self.min_y.max(other.min_y);
        let max_x = self.max_x.min(other.max_x);
        let max_y = self.max_y.min(other.max_y);
        if max_x > min_x && max_y > min_y {
            Some(Self {
                min_x,
                min_y,
                max_x,
                max_y,
            })
        } else {
            None
        }
    }

    /// Intersection-over-Union ratio in `0.0..=1.0`.
    #[must_use]
    pub fn iou(self, other: Self) -> f64 {
        let Some(inter) = self.intersection_rect(other) else {
            return 0.0;
        };
        let inter_area = inter.area();
        let union_area = self.area() + other.area() - inter_area;
        if union_area <= 1e-9 {
            0.0
        } else {
            inter_area / union_area
        }
    }

    /// Fraction of `inner`'s area contained inside `self` (`0.0..=1.0`).
    #[must_use]
    pub fn contains_fraction(self, inner: Self) -> f64 {
        let inner_area = inner.area();
        if inner_area <= 1e-9 {
            return 0.0;
        }
        let Some(overlap) = self.intersection_rect(inner) else {
            return 0.0;
        };
        overlap.area() / inner_area
    }

    /// Return a box inset by `margin` on all sides, or `None` if collapsed.
    #[must_use]
    pub fn shrunk(self, margin: f64) -> Option<Self> {
        let min_x = self.min_x + margin;
        let min_y = self.min_y + margin;
        let max_x = self.max_x - margin;
        let max_y = self.max_y - margin;
        if max_x > min_x && max_y > min_y {
            Some(Self {
                min_x,
                min_y,
                max_x,
                max_y,
            })
        } else {
            None
        }
    }

    /// Return a box expanded outward by `margin` on all sides.
    #[must_use]
    pub const fn expanded(self, margin: f64) -> Self {
        Self {
            min_x: self.min_x - margin,
            min_y: self.min_y - margin,
            max_x: self.max_x + margin,
            max_y: self.max_y + margin,
        }
    }

    /// Minimum Euclidean distance from `p` to the rectangle (`0.0` if inside).
    #[must_use]
    pub fn distance_to_point(self, p: Point) -> f64 {
        let dx = if p.x < self.min_x {
            self.min_x - p.x
        } else if p.x > self.max_x {
            p.x - self.max_x
        } else {
            0.0
        };
        let dy = if p.y < self.min_y {
            self.min_y - p.y
        } else if p.y > self.max_y {
            p.y - self.max_y
        } else {
            0.0
        };
        dx.det_hypot(dy)
    }
}

/// Flattened subpath polyline extracted from a vector path.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FlattenedSubpath {
    /// World-space vertices along the subpath.
    pub points: Vec<Point>,
    /// Whether the subpath was closed (`Z` or coincident start/end).
    pub closed: bool,
    /// Bounding rectangle enclosing `points`.
    pub bbox: Rect,
}

fn map_pt(transform: Transform, pt: tiny_skia_path::Point) -> Point {
    let mut mapped = pt;
    transform.map_point(&mut mapped);
    Point::new(f64::from(mapped.x), f64::from(mapped.y))
}

fn push_distinct(pts: &mut Vec<Point>, p: Point) {
    if pts.last().is_none_or(|prev| prev.distance(p) > 1e-6) {
        pts.push(p);
    }
}

fn point_to_line_distance(p: Point, a: Point, b: Point) -> f64 {
    let ab = b.sub(a);
    let len = ab.len();
    if len <= 1e-9 {
        return p.distance(a);
    }
    ab.cross(p.sub(a)).abs() / len
}

/// Minimum Euclidean distance from `p` to the closed line segment `[a, b]`.
#[must_use]
pub fn point_to_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let ab = b.sub(a);
    let len_sq = ab.dot(ab);
    if len_sq <= 1e-12 {
        return p.distance(a);
    }
    let t = (p.sub(a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a.lerp(b, t))
}

/// Minimum Euclidean distance from `p` to any segment of `poly` (`f64::INFINITY` if empty).
#[must_use]
pub fn point_to_polyline_distance(p: Point, poly: &[Point]) -> f64 {
    let Some(&first) = poly.first() else {
        return f64::INFINITY;
    };
    if poly.len() == 1 {
        return p.distance(first);
    }
    poly.windows(2)
        .filter_map(|w| match *w {
            [a, b] => Some(point_to_segment_distance(p, a, b)),
            _ => None,
        })
        .fold(f64::INFINITY, f64::min)
}

/// Minimum Euclidean distance between `rect` and closed segment `[a, b]` (`0.0` if intersecting).
#[must_use]
pub fn rect_to_segment_distance(rect: Rect, a: Point, b: Point) -> f64 {
    if segment_intersects_rect(a, b, rect) {
        return 0.0;
    }
    let endpoint_min = rect.distance_to_point(a).min(rect.distance_to_point(b));
    let corners = [
        Point::new(rect.min_x, rect.min_y),
        Point::new(rect.max_x, rect.min_y),
        Point::new(rect.max_x, rect.max_y),
        Point::new(rect.min_x, rect.max_y),
    ];
    corners
        .into_iter()
        .map(|c| point_to_segment_distance(c, a, b))
        .fold(endpoint_min, f64::min)
}

fn flatten_quad(p0: Point, p1: Point, p2: Point, depth: u8, out: &mut Vec<Point>) {
    if depth >= MAX_FLATTEN_DEPTH || point_to_line_distance(p1, p0, p2) <= FLATTEN_TOLERANCE {
        push_distinct(out, p2);
        return;
    }
    let q0 = p0.lerp(p1, 0.5);
    let q1 = p1.lerp(p2, 0.5);
    let r = q0.lerp(q1, 0.5);
    flatten_quad(p0, q0, r, depth.saturating_add(1), out);
    flatten_quad(r, q1, p2, depth.saturating_add(1), out);
}

fn flatten_cubic(p0: Point, p1: Point, p2: Point, p3: Point, depth: u8, out: &mut Vec<Point>) {
    let d1 = point_to_line_distance(p1, p0, p3);
    let d2 = point_to_line_distance(p2, p0, p3);
    if depth >= MAX_FLATTEN_DEPTH || d1.max(d2) <= FLATTEN_TOLERANCE {
        push_distinct(out, p3);
        return;
    }
    let m01 = p0.lerp(p1, 0.5);
    let m12 = p1.lerp(p2, 0.5);
    let m23 = p2.lerp(p3, 0.5);
    let n012 = m01.lerp(m12, 0.5);
    let n123 = m12.lerp(m23, 0.5);
    let mid = n012.lerp(n123, 0.5);
    flatten_cubic(p0, m01, n012, mid, depth.saturating_add(1), out);
    flatten_cubic(mid, n123, m23, p3, depth.saturating_add(1), out);
}

/// Split `path` on `MoveTo` and flatten curves into world-space polylines.
#[must_use]
pub fn flatten_path(path: &tiny_skia_path::Path, transform: Transform) -> Vec<FlattenedSubpath> {
    let mut subpaths = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let mut start: Option<Point> = None;
    let mut closed = false;

    let flush = |pts: &mut Vec<Point>, is_closed: bool, out: &mut Vec<FlattenedSubpath>| {
        if pts.len() >= 2
            && let Some(bbox) = Rect::from_points(pts)
        {
            out.push(FlattenedSubpath {
                points: std::mem::take(pts),
                closed: is_closed,
                bbox,
            });
        } else {
            pts.clear();
        }
    };

    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(pt) => {
                flush(&mut current, closed, &mut subpaths);
                let p = map_pt(transform, pt);
                current.push(p);
                start = Some(p);
                closed = false;
            }
            PathSegment::LineTo(pt) => {
                push_distinct(&mut current, map_pt(transform, pt));
            }
            PathSegment::QuadTo(ctrl, end) => {
                if let Some(&p0) = current.last() {
                    flatten_quad(
                        p0,
                        map_pt(transform, ctrl),
                        map_pt(transform, end),
                        0,
                        &mut current,
                    );
                }
            }
            PathSegment::CubicTo(c1, c2, end) => {
                if let Some(&p0) = current.last() {
                    flatten_cubic(
                        p0,
                        map_pt(transform, c1),
                        map_pt(transform, c2),
                        map_pt(transform, end),
                        0,
                        &mut current,
                    );
                }
            }
            PathSegment::Close => {
                if let Some(s) = start {
                    push_distinct(&mut current, s);
                }
                flush(&mut current, true, &mut subpaths);
                start = None;
                closed = false;
            }
        }
    }
    flush(&mut current, closed, &mut subpaths);
    subpaths
}

/// Total Euclidean arc length along `points`.
#[must_use]
pub fn polyline_length(points: &[Point]) -> f64 {
    points.windows(2).fold(0.0, |acc, w| {
        if let [a, b] = w {
            acc + a.distance(*b)
        } else {
            acc
        }
    })
}

/// Trim `min(trim_px, 0.15 * length)` from both ends of `points`.
#[must_use]
pub fn trim_polyline_ends(points: &[Point], trim_px: f64) -> Vec<Point> {
    let total = polyline_length(points);
    if points.len() < 2 || total <= 1e-6 {
        return points.to_vec();
    }
    let cut = trim_px.min(0.15 * total);
    if cut <= 1e-6 {
        return points.to_vec();
    }
    let end_dist = total - cut;
    let mut acc = 0.0;
    let mut trimmed = Vec::with_capacity(points.len());

    for w in points.windows(2) {
        let [a, b] = *w else {
            continue;
        };
        let seg_len = a.distance(b);
        if seg_len <= 1e-9 {
            continue;
        }
        let next_acc = acc + seg_len;
        if next_acc <= cut {
            acc = next_acc;
            continue;
        }
        if acc < cut {
            let t0 = (cut - acc) / seg_len;
            push_distinct(&mut trimmed, a.lerp(b, t0));
        } else if trimmed.is_empty() {
            trimmed.push(a);
        }
        if next_acc >= end_dist {
            let t1 = (end_dist - acc) / seg_len;
            push_distinct(&mut trimmed, a.lerp(b, t1));
            break;
        }
        push_distinct(&mut trimmed, b);
        acc = next_acc;
    }

    if trimmed.len() < 2 {
        points.to_vec()
    } else {
        trimmed
    }
}

/// Simplify a polyline via Ramer-Douglas-Peucker with perpendicular tolerance `epsilon`.
#[must_use]
pub fn simplify_rdp(points: &[Point], epsilon: f64) -> Vec<Point> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let Some(&last) = points.last() else {
        return Vec::new();
    };
    let mut max_dist = 0.0;
    let mut split_idx = 0_usize;
    for (idx, &p) in points
        .iter()
        .enumerate()
        .take(points.len().saturating_sub(1))
        .skip(1)
    {
        let dist = point_to_line_distance(p, first, last);
        if dist > max_dist {
            max_dist = dist;
            split_idx = idx;
        }
    }
    if max_dist > epsilon && split_idx > 0 {
        let Some(left_slice) = points.get(..=split_idx) else {
            return points.to_vec();
        };
        let Some(right_slice) = points.get(split_idx..) else {
            return points.to_vec();
        };
        let mut left = simplify_rdp(left_slice, epsilon);
        let right = simplify_rdp(right_slice, epsilon);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![first, last]
    }
}

/// Maximum number of flattened vertices a single hop arch may span.
const HOP_MAX_VERTICES: usize = 48;

/// Narrowest flat-top stadium arch recognized as a hop. Below this the arch is all shoulder and
/// the narrow semicircle test applies.
const STADIUM_MIN_WIDTH_PX: f64 = 12.0;

/// Detect small "line hop" bumps (semicircular arcs or wide flat-top stadium arches) in a
/// flattened orthogonal polyline.
///
/// Hops are short excursions perpendicular to a straight axis-aligned run (`1.5..=10 px` tall,
/// up to `200 px` wide for stadium bundle arches) that return to the same baseline, so for scoring
/// they must not count as bends, extra length or non-orthogonality. Returns the polyline with
/// every hop replaced by its straight baseline run plus the world-space centre of each collapsed
/// hop.
#[must_use]
pub fn collapse_hops(points: &[Point]) -> (Vec<Point>, Vec<Point>) {
    let (out, hops, _) = collapse_hops_with_spans(points);
    (out, hops)
}

/// Like [`collapse_hops`], also returning the `(start, end)` baseline span of each hop arch so
/// wide multi-track arches match every bridged vertical crossing along their deck.
#[must_use]
pub(crate) fn collapse_hops_with_spans(
    points: &[Point],
) -> (Vec<Point>, Vec<Point>, Vec<(Point, Point)>) {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    let mut hops: Vec<Point> = Vec::new();
    let mut spans: Vec<(Point, Point)> = Vec::new();
    let mut i = 0_usize;
    while i < points.len() {
        let Some(&start) = points.get(i) else {
            break;
        };
        out.push(start);
        if let Some((end_idx, center, span)) = detect_hop_at(points, i) {
            hops.push(center);
            spans.push(span);
            i = end_idx;
            continue;
        }
        i = i.saturating_add(1);
    }
    (out, hops, spans)
}

fn has_curved_shoulders(
    points: &[Point],
    start: usize,
    end: usize,
    horizontal: bool,
    base: f64,
    peak: f64,
) -> bool {
    let off_at = |idx: usize| -> f64 {
        points.get(idx).map_or(0.0, |p| {
            let v = if horizontal { p.y } else { p.x };
            (v - base).abs()
        })
    };
    let plateau_floor = peak - 0.3;
    let first_peak = (start.saturating_add(1)..end).find(|&idx| off_at(idx) >= plateau_floor);
    let last_peak = (start.saturating_add(1)..end)
        .rev()
        .find(|&idx| off_at(idx) >= plateau_floor);
    let (Some(fp), Some(lp)) = (first_peak, last_peak) else {
        return false;
    };
    let has_rise_shoulder = (start.saturating_add(1)..fp).any(|idx| {
        let d = off_at(idx);
        d > 0.3 && d < plateau_floor
    });
    let has_fall_shoulder = (lp.saturating_add(1)..end).any(|idx| {
        let d = off_at(idx);
        d > 0.3 && d < plateau_floor
    });
    has_rise_shoulder && has_fall_shoulder
}

/// Try to match a hop beginning at `points[start]`; returns `(end_index, hop_centre, baseline_span)`.
fn detect_hop_at(points: &[Point], start: usize) -> Option<(usize, Point, (Point, Point))> {
    let p0 = *points.get(start)?;
    let limit = start
        .saturating_add(HOP_MAX_VERTICES)
        .min(points.len().saturating_sub(1));
    for horizontal in [true, false] {
        // Baseline coordinate along the run axis (`along`) and offset axis (`across`).
        let across = |p: Point| if horizontal { p.y } else { p.x };
        let along = |p: Point| if horizontal { p.x } else { p.y };
        let base = across(p0);
        // The vertex right after the baseline run must leave the baseline.
        let mut peak = 0.0_f64;
        let mut sign = 0_i8;
        let mut prev_along = along(p0);
        let mut dir = 0_i8;
        let mut left_baseline = false;
        for end in start.saturating_add(1)..=limit {
            let p = *points.get(end)?;
            let off = across(p) - base;
            let a = along(p);
            let step = a - prev_along;
            if step.abs() > 1e-6 {
                let step_sign = if step > 0.0 { 1_i8 } else { -1_i8 };
                if dir == 0 {
                    dir = step_sign;
                } else if step_sign != dir {
                    break;
                }
            }
            prev_along = a;
            if off.abs() > 0.6 {
                let off_sign = if off > 0.0 { 1_i8 } else { -1_i8 };
                if sign == 0 {
                    sign = off_sign;
                } else if off_sign != sign {
                    break;
                }
                peak = peak.max(off.abs());
                left_baseline = true;
            } else if left_baseline {
                let width = (a - along(p0)).abs();
                let height_ratio = peak / width.max(1e-9);
                let is_narrow = end >= start.saturating_add(3)
                    && (2.0..=22.0).contains(&width)
                    && (1.5..=10.0).contains(&peak)
                    && (0.28..=0.80).contains(&height_ratio);
                // A narrow flat-top arch is still a bridge: two crossings 10px apart share a 20px stadium (`0027`).
                let is_wide_stadium = end >= start.saturating_add(5)
                    && (STADIUM_MIN_WIDTH_PX..=200.0).contains(&width)
                    && (3.0..=10.0).contains(&peak)
                    && height_ratio <= 0.45
                    && has_curved_shoulders(points, start, end, horizontal, base, peak);
                if is_narrow || is_wide_stadium {
                    let center = Point::new(f64::midpoint(p0.x, p.x), f64::midpoint(p0.y, p.y));
                    return Some((end, center, (p0, p)));
                }
                break;
            } else if end > start.saturating_add(1) {
                // Wandered along the baseline without leaving it: not a hop start.
                break;
            }
        }
    }
    None
}

/// Count interior bends (`>= 25°`) along a simplified edge polyline.
#[must_use]
pub fn count_bends(points: &[Point]) -> usize {
    let simplified = simplify_rdp(points, 2.0);
    let mut bends = 0_usize;
    for w in simplified.windows(3) {
        let [a, b, c] = *w else {
            continue;
        };
        let v1 = b.sub(a);
        let v2 = c.sub(b);
        let l1 = v1.len();
        let l2 = v2.len();
        if l1 <= 1e-6 || l2 <= 1e-6 {
            continue;
        }
        let cos_theta = (v1.dot(v2) / (l1 * l2)).clamp(-1.0, 1.0);
        if cos_theta.det_acos().to_degrees() >= 25.0 {
            bends = bends.saturating_add(1);
        }
    }
    bends
}

/// Fraction (`0.0..=1.0`) of polyline segment length aligned within 5° of X/Y axes.
#[must_use]
pub fn orthogonality_ratio(points: &[Point]) -> f64 {
    let mut total = 0.0;
    let mut ortho = 0.0;
    for w in points.windows(2) {
        let [a, b] = *w else {
            continue;
        };
        let dx = (b.x - a.x).abs();
        let dy = (b.y - a.y).abs();
        let len = dx.det_hypot(dy);
        if len <= 1e-9 {
            continue;
        }
        total += len;
        if dy <= dx * TAN_FIVE_DEG || dx <= dy * TAN_FIVE_DEG {
            ortho += len;
        }
    }
    if total <= 1e-9 { 1.0 } else { ortho / total }
}

/// Transverse segment intersection `(point, acute_angle_deg)` in `(0..=90]`, if segments cross.
#[must_use]
pub fn segment_intersection(a1: Point, a2: Point, b1: Point, b2: Point) -> Option<(Point, f64)> {
    let va = a2.sub(a1);
    let vb = b2.sub(b1);
    let len_a = va.len();
    let len_b = vb.len();
    if len_a <= 1e-6 || len_b <= 1e-6 {
        return None;
    }
    let denom = va.cross(vb);
    if denom.abs() <= 1e-6 * len_a * len_b {
        return None;
    }
    let diff = b1.sub(a1);
    let t = diff.cross(vb) / denom;
    let u = diff.cross(va) / denom;
    if !(-1e-6..=1.0 + 1e-6).contains(&t) || !(-1e-6..=1.0 + 1e-6).contains(&u) {
        return None;
    }
    let hit = a1.lerp(a2, t.clamp(0.0, 1.0));
    let cos_a = (va.dot(vb) / (len_a * len_b)).abs().clamp(0.0, 1.0);
    let angle_deg = cos_a.det_acos().to_degrees();
    Some((hit, angle_deg))
}

/// Overlapping track length between two near-collinear segments within `width_tol` px.
#[must_use]
pub fn collinear_overlap_length(a1: Point, a2: Point, b1: Point, b2: Point, width_tol: f64) -> f64 {
    let va = a2.sub(a1);
    let vb = b2.sub(b1);
    let len_a = va.len();
    let len_b = vb.len();
    if len_a <= 1e-3 || len_b <= 1e-3 {
        return 0.0;
    }
    let ua = Point::new(va.x / len_a, va.y / len_a);
    let ub = Point::new(vb.x / len_b, vb.y / len_b);
    if ua.cross(ub).abs() >= PARALLEL_SIN_EPS {
        return 0.0;
    }
    let perp = b1.sub(a1).cross(ua).abs();
    if perp > width_tol {
        return 0.0;
    }
    let p0 = b1.sub(a1).dot(ua);
    let p1 = b2.sub(a1).dot(ua);
    let lo = p0.min(p1).max(0.0);
    let hi = p0.max(p1).min(len_a);
    let overlap = (hi - lo).max(0.0);
    if overlap >= MIN_COLLINEAR_OVERLAP_PX {
        overlap
    } else {
        0.0
    }
}

/// Liang-Barsky segment-vs-AABB intersection check.
#[must_use]
pub fn segment_intersects_rect(p1: Point, p2: Point, rect: Rect) -> bool {
    let dx = p2.x - p1.x;
    let dy = p2.y - p1.y;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;

    let checks = [
        (-dx, p1.x - rect.min_x),
        (dx, rect.max_x - p1.x),
        (-dy, p1.y - rect.min_y),
        (dy, rect.max_y - p1.y),
    ];
    for (p, q) in checks {
        if p.abs() <= 1e-9 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return false;
                }
                t1 = t1.min(r);
            }
        }
    }
    t0 <= t1
}

#[cfg(test)]
mod tests {
    use crate::num::Cast as _;
    fn hop_polyline(horizontal: bool, up: bool) -> Vec<Point> {
        let mut pts = vec![Point::new(0.0, 50.0)];
        let (r, n) = (5.0_f64, 8_usize);
        for k in 0..=n {
            let theta = std::f64::consts::PI * k.to_f64() / n.to_f64();
            let along = 40.0 - r * theta.det_cos();
            let off = r * theta.det_sin() * if up { -1.0 } else { 1.0 };
            pts.push(Point::new(along, 50.0 + off));
        }
        pts.push(Point::new(100.0, 50.0));
        if !horizontal {
            for p in &mut pts {
                *p = Point::new(p.y, p.x);
            }
        }
        pts
    }

    #[test]
    fn collapse_hops_removes_semicircular_bumps_and_reports_centres() {
        for horizontal in [true, false] {
            for up in [true, false] {
                let pts = hop_polyline(horizontal, up);
                let (clean, hops) = collapse_hops(&pts);
                assert_eq!(hops.len(), 1, "h={horizontal} up={up}");
                assert_eq!(count_bends(&clean), 0, "h={horizontal} up={up}");
                assert!(orthogonality_ratio(&clean) > 0.99);
                assert!((polyline_length(&clean) - 100.0).abs() < 1.0);
            }
        }
    }

    #[test]
    fn collapse_hops_leaves_corners_and_long_detours_untouched() {
        let corner = vec![
            Point::new(0.0, 0.0),
            Point::new(50.0, 0.0),
            Point::new(50.0, 40.0),
        ];
        let (clean, hops) = collapse_hops(&corner);
        assert_eq!(hops, Vec::<Point>::new());
        assert_eq!(clean, corner);

        let detour = vec![
            Point::new(0.0, 0.0),
            Point::new(20.0, 0.0),
            Point::new(20.0, -30.0),
            Point::new(80.0, -30.0),
            Point::new(80.0, 0.0),
            Point::new(100.0, 0.0),
        ];
        let (clean, hops) = collapse_hops(&detour);
        assert_eq!(hops, Vec::<Point>::new());
        assert_eq!(clean, detour);
    }

    #[test]
    fn collapse_hops_handles_wide_stadium_bundle_arch_and_rejects_sharp_jog() {
        let wide_arch = vec![
            Point::new(0.0, 150.0),
            Point::new(175.0, 150.0),
            Point::new(176.9, 145.4),
            Point::new(181.5, 143.5),
            Point::new(218.5, 143.5),
            Point::new(223.1, 145.4),
            Point::new(225.0, 150.0),
            Point::new(380.0, 150.0),
        ];
        let (clean, hops, spans) = collapse_hops_with_spans(&wide_arch);
        assert_eq!(hops.len(), 1);
        assert_eq!(
            spans,
            vec![(Point::new(175.0, 150.0), Point::new(225.0, 150.0))]
        );
        assert_eq!(count_bends(&clean), 0);
        assert!(orthogonality_ratio(&clean) > 0.99);
        assert!((polyline_length(&clean) - 380.0).abs() < 1.0);

        // Sharp 90-degree rectangular U-jog of the same 50x6.5 dimensions must NOT collapse.
        let sharp_jog = vec![
            Point::new(0.0, 150.0),
            Point::new(175.0, 150.0),
            Point::new(175.0, 143.5),
            Point::new(225.0, 143.5),
            Point::new(225.0, 150.0),
            Point::new(380.0, 150.0),
        ];
        let (clean_jog, hops_jog, _) = collapse_hops_with_spans(&sharp_jog);
        assert_eq!(hops_jog, Vec::<Point>::new());
        assert_eq!(clean_jog, sharp_jog);
    }

    #[test]
    fn collapse_hops_handles_a_short_flat_top_arch_over_two_close_crossings() {
        // Two crossings 10 px apart share one 20 px arch with 4.5 px quarter-circle shoulders.
        let mut arch = vec![Point::new(0.0, 100.0), Point::new(60.0, 100.0)];
        for k in 1..=4 {
            let t = f64::from(k) * std::f64::consts::FRAC_PI_2 / 4.0;
            arch.push(Point::new(
                60.0 + 4.5 * t.det_sin(),
                100.0 - 4.5 * (1.0 - t.det_cos()),
            ));
        }
        arch.push(Point::new(75.5, 95.5));
        for k in 1..=4 {
            let t = f64::from(k) * std::f64::consts::FRAC_PI_2 / 4.0;
            arch.push(Point::new(
                75.5 + 4.5 * (1.0 - t.det_cos()),
                95.5 + 4.5 * t.det_sin(),
            ));
        }
        arch.push(Point::new(140.0, 100.0));
        let (clean, hops, spans) = collapse_hops_with_spans(&arch);
        assert_eq!(hops.len(), 1);
        let [(start, end)] = spans.as_slice() else {
            panic!("one span expected: {spans:?}");
        };
        assert_eq!(*start, Point::new(60.0, 100.0));
        assert!(end.x > 78.0 && (end.y - 100.0).abs() < 0.6, "{end:?}");
        assert_eq!(count_bends(&clean), 0);
    }

    use super::*;

    #[test]
    fn segment_intersection_detects_crossings_and_angles() {
        let hit = segment_intersection(
            Point::new(0.0, 0.0),
            Point::new(100.0, 100.0),
            Point::new(0.0, 100.0),
            Point::new(100.0, 0.0),
        )
        .unwrap();
        assert!((hit.0.x - 50.0).abs() < 1e-6);
        assert!((hit.0.y - 50.0).abs() < 1e-6);
        assert!((hit.1 - 90.0).abs() < 1e-6);

        assert!(
            segment_intersection(
                Point::new(0.0, 0.0),
                Point::new(100.0, 0.0),
                Point::new(0.0, 10.0),
                Point::new(100.0, 10.0),
            )
            .is_none()
        );
    }

    #[test]
    fn collinear_overlap_length_detects_shared_tracks_and_ignores_gaps() {
        let ov = collinear_overlap_length(
            Point::new(0.0, 50.0),
            Point::new(100.0, 50.0),
            Point::new(40.0, 51.5),
            Point::new(140.0, 51.5),
            3.0,
        );
        assert!((ov - 60.0).abs() < 1e-6);

        let far = collinear_overlap_length(
            Point::new(0.0, 50.0),
            Point::new(100.0, 50.0),
            Point::new(40.0, 60.0),
            Point::new(140.0, 60.0),
            3.0,
        );
        assert!(far.abs() < 1e-6);
    }

    #[test]
    fn trim_bends_orthogonality_and_rect_clipping_behave_as_expected() {
        let l_shape = vec![
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 100.0),
        ];
        assert_eq!(count_bends(&l_shape), 1);
        assert!((orthogonality_ratio(&l_shape) - 1.0).abs() < 1e-6);

        let diag = vec![Point::new(0.0, 0.0), Point::new(100.0, 100.0)];
        assert_eq!(count_bends(&diag), 0);
        assert!(orthogonality_ratio(&diag) < 1e-6);

        let trimmed = trim_polyline_ends(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], 6.0);
        assert!((trimmed[0].x - 6.0).abs() < 1e-6);
        assert!((trimmed[1].x - 94.0).abs() < 1e-6);

        let box_r = Rect::new(20.0, 20.0, 60.0, 60.0);
        assert!(segment_intersects_rect(
            Point::new(0.0, 40.0),
            Point::new(100.0, 40.0),
            box_r
        ));
        assert!(!segment_intersects_rect(
            Point::new(0.0, 10.0),
            Point::new(100.0, 10.0),
            box_r
        ));
    }
}
