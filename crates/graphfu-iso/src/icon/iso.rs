//! True isometric projection and shaded solids for the procedural catalog.
//!
//! World units: `x` runs from the footprint's front corner toward the right
//! corner, `y` toward the left corner and `z` upward. A 130-unit footprint
//! fills one stack cell, with the front corner at (128, 239) in icon space.
use graphfu_engine::num::Cast as _;
use std::cell::RefCell;
use std::fmt::Write as _;

pub(crate) type Rgb = [u8; 3];
pub(crate) type Pt = (f32, f32);

const C: f32 = 0.866_025_4;
const S: f32 = 0.5;
/// Horizontal and vertical components of an isometric axis.
pub(crate) const ISO_C: f32 = C;
pub(crate) const ISO_S: f32 = S;
const ARC_STEPS: u8 = 8;

thread_local! {
    /// Top-down drawing collected while [`top_down`] runs: what each horizontal surface
    /// shows, by height.
    static PLAN: RefCell<Option<Vec<(f32, String)>>> = const { RefCell::new(None) };
}

/// Run `draw`, collecting what its horizontal surfaces (lids, flat polygons and artwork laid
/// on top) look like from straight above.
///
/// Returns `draw`'s result and the drawing in a 130-unit floor cell, in the floor's own
/// orientation (`x` right, `y` down, the front corner at the bottom right), higher surfaces
/// over lower ones. The drawing is empty when `draw` drew no horizontal surface.
pub(crate) fn top_down<T>(draw: impl FnOnce() -> T) -> (T, String) {
    let outer = PLAN.with(|p| p.replace(Some(Vec::new())));
    let value = draw();
    let mut parts = PLAN.with(|p| p.replace(outer)).unwrap_or_default();
    parts.sort_by(|a, b| a.0.total_cmp(&b.0));
    (value, parts.into_iter().map(|(_, svg)| svg).collect())
}

/// A world point in the top-down cell: the world's `x` runs toward the right corner, which is
/// up the cell's `y` axis seen from above, and `y` toward the left corner.
fn floor(p: Pt) -> Pt {
    (130.0 - p.1, 130.0 - p.0)
}

fn record(z: f32, svg: impl FnOnce() -> String) {
    PLAN.with(|p| {
        if let Some(parts) = p.borrow_mut().as_mut() {
            parts.push((z, svg()));
        }
    });
}

fn record_polygon(outline: &[Pt], z: f32, fill: &str, opacity: Option<f32>) {
    record(z, || {
        let opacity = opacity.map_or_else(String::new, |o| format!(r#" fill-opacity="{o}""#));
        format!(
            r#"<path d="{}" fill="{fill}"{opacity}/>"#,
            path(outline.iter().map(|p| floor(*p)))
        )
    });
}

/// Run `draw` with everything it draws scaled `s` times about the floor point `center` and
/// lifted by `lift`, in both the isometric and the top-down drawing.
pub(crate) fn scaled<T>(
    svg: &mut String,
    s: f32,
    center: Pt,
    lift: f32,
    draw: impl FnOnce(&mut String) -> T,
) -> T {
    // Projection is affine, so scaling the world about a floor point scales the picture about
    // that point's projection.
    let (ax, ay) = project(center.0, center.1, 0.0);
    let (bx, by) = project(center.0, center.1, lift);
    write!(
        svg,
        r#"<g transform="translate({bx:.2} {by:.2}) scale({s}) translate({:.2} {:.2})">"#,
        -ax, -ay
    )
    .unwrap_or_default();
    let start = PLAN.with(|p| p.borrow().as_ref().map_or(0, Vec::len));
    let value = draw(svg);
    svg.push_str("</g>");
    let (fx, fy) = floor(center);
    PLAN.with(|p| {
        if let Some(parts) = p.borrow_mut().as_mut() {
            for part in parts.iter_mut().skip(start) {
                part.0 = lift + part.0 * s;
                part.1 = format!(
                    r#"<g transform="translate({fx:.2} {fy:.2}) scale({s}) translate({:.2} {:.2})">{}</g>"#,
                    -fx, -fy, part.1
                );
            }
        }
    });
    value
}

pub(crate) fn project(x: f32, y: f32, z: f32) -> Pt {
    (128.0 + C * (x - y), 239.0 - S * (x + y) - z)
}

pub(crate) fn hex(c: Rgb) -> String {
    let [r, g, b] = c;
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let mut out = a;
    for ((o, x), y) in out.iter_mut().zip(a).zip(b) {
        let v = f32::from(x) + (f32::from(y) - f32::from(x)) * t;
        *o = v.round().clamp(0.0, 255.0).to_u8();
    }
    out
}

/// Scale a color toward black (`k` < 1) or white (`k` > 1).
pub(crate) fn shade(c: Rgb, k: f32) -> Rgb {
    if k < 1.0 {
        mix([0, 0, 0], c, k)
    } else {
        mix(c, [255, 255, 255], k - 1.0)
    }
}

pub(crate) fn path(points: impl IntoIterator<Item = Pt>) -> String {
    let mut d = String::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        write!(d, "{}{x:.1} {y:.1}", if i == 0 { "M" } else { "L" }).unwrap_or_default();
    }
    d.push('Z');
    d
}

/// Expand a convex, counter-clockwise polygon outward by `r` with round joins.
pub(crate) fn rounded(core: &[Pt], r: f32) -> Vec<Pt> {
    let n = core.len();
    let mut out = Vec::new();
    let edges: Vec<Pt> = core
        .iter()
        .zip(core.iter().cycle().skip(1))
        .map(|(a, b)| outward(*a, *b))
        .collect();
    for (i, p) in core.iter().enumerate() {
        let (Some(n_in), Some(n_out)) = (
            edges.get(
                i.saturating_add(n)
                    .saturating_sub(1)
                    .checked_rem(n)
                    .unwrap_or(0),
            ),
            edges.get(i),
        ) else {
            continue;
        };
        let a0 = n_in.1.atan2(n_in.0);
        let mut a1 = n_out.1.atan2(n_out.0);
        if a1 < a0 {
            a1 += std::f32::consts::TAU;
        }
        for step in 0..=ARC_STEPS {
            let a = a0 + (a1 - a0) * f32::from(step) / f32::from(ARC_STEPS);
            out.push((p.0 + r * a.cos(), p.1 + r * a.sin()));
        }
    }
    out
}

pub(crate) fn rounded_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Vec<Pt> {
    rounded(
        &[
            (x1 - r, y0 + r),
            (x1 - r, y1 - r),
            (x0 + r, y1 - r),
            (x0 + r, y0 + r),
        ],
        r,
    )
}

pub(crate) fn circle(cx: f32, cy: f32, r: f32) -> Vec<Pt> {
    (0..48_u8)
        .map(|i| {
            let a = f32::from(i) * std::f32::consts::TAU / 48.0;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Octagon with edges facing the world axes and the viewer, softly rounded.
pub(crate) fn octagon(cx: f32, cy: f32, apothem: f32, r: f32) -> Vec<Pt> {
    let circum = (apothem - r) / (std::f32::consts::PI / 8.0).cos();
    let core: Vec<Pt> = (0..8_u8)
        .map(|i| {
            let a = (22.5 + 45.0 * f32::from(i)).to_radians();
            (cx + circum * a.cos(), cy + circum * a.sin())
        })
        .collect();
    rounded(&core, r)
}

fn outward(a: Pt, b: Pt) -> Pt {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy).max(f32::EPSILON);
    (dy / len, -dx / len)
}

/// Colors for the two vertical faces and the lid of a solid.
#[derive(Clone, Copy)]
pub(crate) struct Paint {
    pub left: Rgb,
    pub right: Rgb,
    pub top: Rgb,
}

impl Paint {
    pub(crate) const fn new(top: Rgb, left: Rgb, right: Rgb) -> Self {
        Self { left, right, top }
    }
}

/// Extrude a convex counter-clockwise footprint from `z0` to `z1`.
///
/// Each visible facet is shaded by its normal so curved and rounded walls
/// blend smoothly from the lit left face to the shaded right face.
pub(crate) fn prism(svg: &mut String, outline: &[Pt], z0: f32, z1: f32, paint: Paint) {
    walls(svg, outline, z0, z1, paint);
    let d = path(outline.iter().map(|p| project(p.0, p.1, z1)));
    write!(svg, r#"<path d="{d}" fill="{}"/>"#, hex(paint.top)).unwrap_or_default();
    // From above, a solid's top is told from the floor by its edge.
    record(z1, || {
        format!(
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="2.5" stroke-linejoin="round"/>"#,
            path(outline.iter().map(|p| floor(*p))),
            hex(paint.top),
            hex(paint.right)
        )
    });
}

pub(crate) fn walls(svg: &mut String, outline: &[Pt], z0: f32, z1: f32, paint: Paint) {
    for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
        let (nx, ny) = outward(*a, *b);
        if nx + ny > -1e-3 {
            continue;
        }
        let mut angle = ny.atan2(nx).to_degrees();
        if angle < 0.0 {
            angle += 360.0;
        }
        let color = hex(mix(
            paint.left,
            paint.right,
            ((angle - 180.0) / 90.0).clamp(0.0, 1.0),
        ));
        let d = path([
            project(a.0, a.1, z0),
            project(b.0, b.1, z0),
            project(b.0, b.1, z1),
            project(a.0, a.1, z1),
        ]);
        write!(
            svg,
            r#"<path d="{d}" fill="{color}" stroke="{color}" stroke-width=".7" stroke-linejoin="round"/>"#
        ).unwrap_or_default();
    }
}

/// Walls of a vertical frustum (a tapered round solid, e.g. a bucket), shaded like
/// `walls`: `bottom` and `top` must be outlines with matching vertices.
pub(crate) fn frustum(svg: &mut String, bottom: &[Pt], top: &[Pt], z0: f32, z1: f32, paint: Paint) {
    let edges = bottom
        .iter()
        .zip(bottom.iter().cycle().skip(1))
        .zip(top.iter().zip(top.iter().cycle().skip(1)));
    for ((a0, b0), (a1, b1)) in edges {
        let (nx, ny) = outward(*a1, *b1);
        if nx + ny > -1e-3 {
            continue;
        }
        let mut angle = ny.atan2(nx).to_degrees();
        if angle < 0.0 {
            angle += 360.0;
        }
        let color = hex(mix(
            paint.left,
            paint.right,
            ((angle - 180.0) / 90.0).clamp(0.0, 1.0),
        ));
        let d = path([
            project(a0.0, a0.1, z0),
            project(b0.0, b0.1, z0),
            project(b1.0, b1.1, z1),
            project(a1.0, a1.1, z1),
        ]);
        write!(
            svg,
            r#"<path d="{d}" fill="{color}" stroke="{color}" stroke-width=".7" stroke-linejoin="round"/>"#
        ).unwrap_or_default();
    }
}

pub(crate) fn lid(svg: &mut String, outline: &[Pt], z: f32, color: Rgb) {
    let d = path(outline.iter().map(|p| project(p.0, p.1, z)));
    write!(svg, r#"<path d="{d}" fill="{}"/>"#, hex(color)).unwrap_or_default();
    record(z, || {
        format!(
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="2.5"/>"#,
            path(outline.iter().map(|p| floor(*p))),
            hex(color),
            hex(shade(color, 0.72))
        )
    });
}

/// Flat polygon lying in the plane `z`.
pub(crate) fn flat(svg: &mut String, outline: &[Pt], z: f32, fill: &str) {
    let d = path(outline.iter().map(|p| project(p.0, p.1, z)));
    write!(svg, r#"<path d="{d}" fill="{fill}"/>"#).unwrap_or_default();
    record_polygon(outline, z, fill, None);
}

/// A see-through lid (glass): drawn like [`lid`] by the caller's group opacity, and recorded
/// for the top-down drawing with `opacity` of its own.
pub(crate) fn glass_lid(svg: &mut String, outline: &[Pt], z: f32, color: Rgb, opacity: f32) {
    let d = path(outline.iter().map(|p| project(p.0, p.1, z)));
    write!(svg, r#"<path d="{d}" fill="{}"/>"#, hex(color)).unwrap_or_default();
    record_polygon(outline, z, &hex(color), Some(opacity));
}

/// How much the projection enlarges world lengths: a sphere of radius `r` is a circle of radius
/// `r * SPHERE_SCALE` on screen.
pub(crate) const SPHERE_SCALE: f32 = 1.224_744_9;

/// A shaded ball of radius `r` centred on (`x`, `y`, `z`), lit from the upper left.
///
/// Returns the ball's centre and radius on screen, for artwork drawn over it.
pub(crate) fn sphere(svg: &mut String, x: f32, y: f32, z: f32, r: f32, color: Rgb) -> (Pt, f32) {
    shaded_sphere(svg, (x, y, z), r, color, "")
}

/// A [`sphere`] that is a status light: its body carries the `gl-led` class, so a node's
/// `style.led` relights it and an animated node blinks it.
pub(crate) fn led(svg: &mut String, x: f32, y: f32, z: f32, r: f32, color: Rgb) -> (Pt, f32) {
    shaded_sphere(svg, (x, y, z), r, color, r#" class="gl-led""#)
}

fn shaded_sphere(
    svg: &mut String,
    (x, y, z): (f32, f32, f32),
    r: f32,
    color: Rgb,
    face: &str,
) -> (Pt, f32) {
    let (cx, cy) = project(x, y, z);
    let sr = r * SPHERE_SCALE;
    write!(
        svg,
        r##"<circle{face} cx="{cx:.1}" cy="{cy:.1}" r="{sr:.1}" fill="{}"/><circle{face} cx="{:.1}" cy="{:.1}" r="{:.1}" fill="{}"/><circle cx="{:.1}" cy="{:.1}" r="{:.1}" fill="#fff" fill-opacity=".45"/>"##,
        hex(shade(color, 0.78)),
        cx - 0.1 * sr,
        cy - 0.1 * sr,
        0.85 * sr,
        hex(color),
        cx - 0.38 * sr,
        cy - 0.38 * sr,
        0.16 * sr,
    ).unwrap_or_default();
    record(z + r, || {
        format!(
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="2.5"/>"#,
            path(circle(x, y, r).iter().map(|p| floor(*p))),
            hex(color),
            hex(shade(color, 0.72))
        )
    });
    ((cx, cy), sr)
}

fn matrix(u: Pt, v: Pt, origin: Pt) -> String {
    format!(
        "matrix({:.4} {:.4} {:.4} {:.4} {:.1} {:.1})",
        u.0, u.1, v.0, v.1, origin.0, origin.1
    )
}

/// Draw flat artwork on the `x = x` plane: `u` runs from `y` toward the front, `v` down from `z`.
pub(crate) fn on_left(svg: &mut String, x: f32, y: f32, z: f32, art: &str) {
    let m = matrix((C, S), (0.0, 1.0), project(x, y, z));
    write!(svg, r#"<g transform="{m}">{art}</g>"#).unwrap_or_default();
}

/// Draw flat artwork on the `y = y` plane: `u` runs from `x` toward the right corner, `v` down from `z`.
pub(crate) fn on_right(svg: &mut String, x: f32, y: f32, z: f32, art: &str) {
    let m = matrix((C, -S), (0.0, 1.0), project(x, y, z));
    write!(svg, r#"<g transform="{m}">{art}</g>"#).unwrap_or_default();
}

/// Draw flat artwork on a horizontal plane centred on (`x`, `y`, `z`).
///
/// Local `u` points toward the right corner and `v` toward the left corner.
pub(crate) fn on_top(svg: &mut String, x: f32, y: f32, z: f32, art: &str) {
    let m = matrix((C, S), (-C, S), project(x, y, z));
    write!(svg, r#"<g transform="{m}">{art}</g>"#).unwrap_or_default();
    // `u` runs toward the right corner and `v` toward the left: the cell's `x` and `y`.
    record(z, || {
        let (fx, fy) = floor((x, y));
        format!(r#"<g transform="translate({fx:.1} {fy:.1})">{art}</g>"#)
    });
}

/// Draw flat artwork on the vertical face that looks straight at the viewer.
pub(crate) fn on_front(svg: &mut String, origin: Pt, art: &str) {
    let m = matrix((C * std::f32::consts::SQRT_2, 0.0), (0.0, 1.0), origin);
    write!(svg, r#"<g transform="{m}">{art}</g>"#).unwrap_or_default();
}

/// Intersect two convex screen-space polygons (Sutherland–Hodgman).
pub(crate) fn clip(subject: &[Pt], window: &[Pt]) -> Vec<Pt> {
    let area: f32 = window
        .iter()
        .zip(window.iter().cycle().skip(1))
        .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
        .sum();
    let side = |a: Pt, b: Pt, p: Pt| ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)) * area;
    let mut out = subject.to_vec();
    for (&a, &b) in window.iter().zip(window.iter().cycle().skip(1)) {
        let input = std::mem::take(&mut out);
        for (&p, &q) in input.iter().zip(input.iter().cycle().skip(1)) {
            let (sp, sq) = (side(a, b, p), side(a, b, q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
    }
    out
}

/// Andrew's monotone-chain convex hull.
pub(crate) fn hull(mut pts: Vec<Pt>) -> Vec<Pt> {
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let cross = |o: Pt, a: Pt, b: Pt| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<Pt> = Vec::new();
    for &p in &pts {
        while let [.., a, b] = lower.as_slice() {
            if cross(*a, *b, p) > 0.0 {
                break;
            }
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Pt> = Vec::new();
    for &p in pts.iter().rev() {
        while let [.., a, b] = upper.as_slice() {
            if cross(*a, *b, p) > 0.0 {
                break;
            }
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Soft contact shadow for a footprint, cast toward the front-right.
pub(crate) fn contact_shadow(outline: &[Pt], spread: f32) -> String {
    let mut svg = String::new();
    for k in [1.0, 0.66, 0.33] {
        let grown: Vec<Pt> = hull(
            outline
                .iter()
                .flat_map(|&(x, y)| {
                    let g = spread * k;
                    [
                        (x + g, y - g),
                        (x + g * 0.5, y - g * 1.6),
                        (x - g * 0.4, y - g * 0.4),
                    ]
                })
                .collect(),
        );
        let d = path(grown.iter().map(|p| project(p.0, p.1, 0.0)));
        write!(
            svg,
            r##"<path d="{d}" fill="#2f4a5c" fill-opacity=".07"/>"##
        )
        .unwrap_or_default();
    }
    svg
}
