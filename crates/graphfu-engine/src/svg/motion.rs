//! CSS animation for live diagrams: flowing edges, blinking status lights and pulsing nodes.
//!
//! Everything here is added on top of a drawing that already reads correctly on its own. The
//! animation lives in one `<style>` block, driven by classes and CSS custom properties, so:
//!
//! - it plays wherever SVG CSS runs, including SVGs loaded through `<img>` (no script);
//! - rasterizers that ignore CSS animation (resvg) draw the static frame, which is the
//!   un-animated diagram;
//! - `prefers-reduced-motion: reduce` turns it all off.
//!
//! # Edges
//!
//! An edge with `style.animated` flows from source to target. A dashed edge's dashes march; a
//! solid edge gets a row of beads drawn over it that travel along it. Both move at
//! 40 px per second, whatever the dash length.
//!
//! # Status lights
//!
//! Icon artwork marks its status lights with `class="gl-led"`. Such an element's own `fill` and
//! `opacity` are its unlit look; a node's `style.led` recolors it (see [`recolor_leds`]). An
//! animated node sets `--gl-led-anim` on its group, which the `.gl-led` rule plays, so lights
//! inside a shared `<symbol>` animate per node: custom properties inherit into `<use>` trees.
//!
//! A light blinks in its color, or cycles through `style.led`'s colors when there are several.
//! Nodes without lights pulse instead: an outline (`.gl-pulse`) swells and fades around them,
//! or, under isometric blocks, a ring (`.gl-ripple`) spreads out across the floor.
//!
//! # Frames
//!
//! With a [`Clock`], the same animations are drawn frozen at one moment instead: every moving
//! value is written as a plain attribute, so a rasterizer that ignores CSS draws that frame.
//! Each period is stretched or squeezed slightly to divide the clock's loop, so frames taken
//! across one loop repeat seamlessly (an animated PNG, for example).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::escape_xml;
use crate::ir::VisualStyle;
use crate::layout::EdgeLayout;

/// Class marking a status light in icon artwork.
pub const LED_CLASS: &str = "gl-led";

/// Speed edges flow at, in px per second.
const FLOW_SPEED: f64 = 40.0;
/// Bead pattern drawn over solid animated edges: bead every this many px.
const BEAD_PITCH: f64 = 16.0;
/// Blink period of a single-color light, in seconds.
const BLINK_SECS: f64 = 1.2;
/// Time each color of a cycling light is shown, in seconds.
const CYCLE_STEP_SECS: f64 = 0.9;
/// Pulse period, in seconds.
const PULSE_SECS: f64 = 2.0;

/// Length of the loop a diff is played in, in seconds.
pub const PLAYBACK_SECS: f64 = 7.0;

/// `(name, selector, keyframes)`.
type Played = (&'static str, &'static str, &'static [(f64, f64)]);

/// What a played diff shows and hides, as CSS selectors with `(moment, opacity)` keyframes over
/// the loop (moments are fractions of it). The old version holds, what was removed fades out,
/// what was added fades in, the new version holds, and the loop returns to the old one.
const PLAYBACK: [Played; 5] = [
    (
        "removed",
        r#"[data-diff="removed"]"#,
        &[(0.0, 1.0), (0.25, 1.0), (0.4, 0.0), (0.92, 0.0), (1.0, 1.0)],
    ),
    (
        "added",
        r#"[data-diff="added"]"#,
        &[(0.0, 0.0), (0.4, 0.0), (0.55, 1.0), (0.92, 1.0), (1.0, 0.0)],
    ),
    (
        "before",
        r#"[data-diff-phase="before"]"#,
        &[
            (0.0, 1.0),
            (0.24, 1.0),
            (0.26, 0.0),
            (0.96, 0.0),
            (1.0, 1.0),
        ],
    ),
    (
        "changing",
        r#"[data-diff-phase="changing"]"#,
        &[
            (0.0, 0.0),
            (0.24, 0.0),
            (0.26, 1.0),
            (0.54, 1.0),
            (0.56, 0.0),
            (1.0, 0.0),
        ],
    ),
    (
        "after",
        r#"[data-diff-phase="after"]"#,
        &[
            (0.0, 0.0),
            (0.54, 0.0),
            (0.56, 1.0),
            (0.94, 1.0),
            (0.96, 0.0),
            (1.0, 0.0),
        ],
    ),
];

/// The value of `keys` at `t`, linear between keyframes.
fn keyframed(keys: &[(f64, f64)], t: f64) -> f64 {
    keys.windows(2)
        .find_map(|pair| {
            let (&(t0, v0), &(t1, v1)) = (pair.first()?, pair.get(1)?);
            (t0..=t1)
                .contains(&t)
                .then(|| v0 + (v1 - v0) * (t - t0) / (t1 - t0))
        })
        .unwrap_or(1.0)
}

/// `svg`, a drawing of a diff, playing the change: a looping animation from the old version
/// to the new one. Nothing moves; what was removed fades out and what was added fades in.
///
/// Without a `clock` this is CSS, which viewers asking for reduced motion (and rasterizers that
/// ignore CSS animation) skip, seeing the whole diff. With one, it is the still frame of that
/// moment.
#[must_use]
pub fn play_diff(svg: &str, clock: Option<Clock>) -> String {
    let mut css = String::new();
    if let Some(clock) = clock {
        let t = clock.progress(PLAYBACK_SECS, 0.0);
        for (_, selector, keys) in PLAYBACK {
            write!(css, "{selector}{{opacity:{:.3}}}", keyframed(keys, t)).unwrap_or_default();
        }
    } else {
        for (name, selector, keys) in PLAYBACK {
            write!(css, "@keyframes gl-diff-{name}{{").unwrap_or_default();
            for (at, opacity) in keys {
                write!(css, "{:.0}%{{opacity:{opacity}}}", at * 100.0).unwrap_or_default();
            }
            write!(
                css,
                "}}{selector}{{animation:gl-diff-{name} {PLAYBACK_SECS}s linear infinite}}"
            )
            .unwrap_or_default();
        }
        let selectors: Vec<&str> = PLAYBACK.iter().map(|(_, selector, _)| *selector).collect();
        write!(
            css,
            "@media (prefers-reduced-motion:reduce){{{}{{animation:none!important}}}}",
            selectors.join(",")
        )
        .unwrap_or_default();
    }
    // Straight after the opening `<svg …>` tag.
    let at = svg.find('>').map_or(0, |end| end + 1);
    let (head, rest) = svg.split_at(at);
    format!("{head}\n  <style>{css}</style>{rest}")
}

/// A moment of an animation loop, to draw a still frame of it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct Clock {
    /// Seconds into the loop.
    pub at: f64,
    /// Length of the loop in seconds. Every animation repeats a whole number of times in it.
    pub loop_secs: f64,
}

impl Clock {
    /// `secs` adjusted to divide the loop a whole number of times.
    fn fit(self, secs: f64) -> f64 {
        let repeats = (self.loop_secs / secs).round().max(1.0);
        self.loop_secs / repeats
    }

    /// How far into its `secs`-long cycle (fitted to the loop) an animation started `phase`
    /// cycles early is, in `[0, 1)`.
    fn progress(self, secs: f64, phase: f64) -> f64 {
        let progress = (self.at / self.fit(secs) + phase).rem_euclid(1.0);
        // A whole number of cycles is the start again, not a hair before the end.
        if 1.0 - progress < 1e-9 { 0.0 } else { progress }
    }
}

/// How an animated edge is drawn moving.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Flow {
    /// The edge's own dashes march: add `attrs` to its path.
    Dashes {
        /// Attributes (with a leading space) to add to the edge path.
        attrs: String,
    },
    /// Beads travel over a solid edge: draw a copy of its path with these attributes.
    Beads {
        /// Attributes (with a leading space) for the overlay path, which shares the edge's `d`.
        attrs: String,
    },
}

/// What to add to an animated or lit node's drawing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeMotion {
    /// ` style="…"` for the node's group, or empty.
    pub group_attr: String,
    /// The node pulses: draw an outline with [`Motion::pulse_attrs`] or
    /// [`Motion::ripple_attrs`].
    pub pulse: bool,
    /// How its status lights look, when they differ from the artwork's own.
    pub light: Option<Light>,
    /// Phase of its animation in `[0, 1)`, so nodes do not all beat together.
    phase: f64,
}

/// How a node's status lights look.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Light {
    /// Color they are lit in, or `None` for the artwork's own.
    pub fill: Option<String>,
    /// Dimmed: the off half of a blink.
    pub dim: bool,
}

/// Opacity of a light in the off half of a blink.
const DIM_OPACITY: &str = ".25";

impl Light {
    /// `opacity` attribute value for the light, if it changes it.
    #[must_use]
    pub const fn opacity(&self) -> Option<&'static str> {
        if self.dim {
            Some(DIM_OPACITY)
        } else if self.fill.is_some() {
            Some("1")
        } else {
            None
        }
    }

    /// `doc` with every status light drawn this way: each element carrying the `gl-led` class
    /// gets this fill and opacity, and every ID gets `suffix` so the copy can sit beside the
    /// original in one document.
    #[must_use]
    pub fn apply(&self, doc: &str, suffix: &str) -> String {
        let fill = self.fill.as_deref().map(|c| escape_xml(&css_value(c)));
        let mut out = String::with_capacity(doc.len() + 64);
        let mut rest = doc;
        while let Some(start) = rest.find('<') {
            let (before, tag_on) = rest.split_at(start);
            out.push_str(before);
            let end = tag_on.find('>').map_or(tag_on.len(), |e| e + 1);
            let (tag, after) = tag_on.split_at(end);
            if tag_classes(tag).is_some_and(|c| c.split_whitespace().any(|c| c == LED_CLASS)) {
                let mut tag = tag.to_owned();
                if let Some(fill) = &fill {
                    tag = set_attr(&tag, "fill", fill);
                }
                if let Some(opacity) = self.opacity() {
                    tag = set_attr(&tag, "opacity", opacity);
                }
                out.push_str(&tag);
            } else {
                out.push_str(tag);
            }
            rest = after;
        }
        out.push_str(rest);
        suffix_ids(&out, suffix)
    }
}

/// Collects which animations a drawing uses, and writes the `<style>` block for them.
#[derive(Debug, Default)]
pub struct Motion {
    enabled: bool,
    /// Draw this moment as a still frame instead of writing CSS.
    clock: Option<Clock>,
    /// Flow periods in hundredths of a px.
    flows: BTreeSet<u64>,
    /// Color lists of cycling lights, in first-use order.
    cycles: Vec<Vec<String>>,
    /// Node effects in use.
    effects: BTreeSet<Effect>,
}

/// A node animation that needs its keyframes written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Blink,
    Pulse,
    Ripple,
}

impl Motion {
    /// A collector that adds nothing when `enabled` is false. With a `clock`, it draws that
    /// moment as a still frame instead of writing CSS.
    #[must_use]
    pub fn new(enabled: bool, clock: Option<Clock>) -> Self {
        Self {
            enabled,
            clock,
            ..Self::default()
        }
    }

    /// How `edge` flows, if it is animated. `width` is its stroke width.
    pub fn edge(&mut self, edge: &EdgeLayout, width: f64) -> Option<Flow> {
        if !self.enabled || !edge.style.animated {
            return None;
        }
        if let Some(dash) = edge.style.stroke_dash.filter(|d| *d > 0.0) {
            let attrs = self.flow_attr(2.0 * dash);
            return Some(Flow::Dashes { attrs });
        }
        let flow = self.flow_attr(BEAD_PITCH);
        Some(Flow::Beads {
            attrs: format!(
                r#" fill="none" stroke-width="{:.1}" stroke-linecap="round" stroke-dasharray="0 {BEAD_PITCH:.0}"{flow}"#,
                (width * 2.4).max(3.5)
            ),
        })
    }

    /// The attribute that moves a dash pattern repeating every `period` px: a class playing
    /// it, or, for a frame, its offset at that moment.
    fn flow_attr(&mut self, period: f64) -> String {
        if let Some(clock) = self.clock {
            let progress = clock.progress(period / FLOW_SPEED, 0.0);
            return format!(r#" stroke-dashoffset="{:.2}""#, 0.0 - progress * period);
        }
        format!(r#" class="{}""#, self.flow_class(period))
    }

    /// What to add to a node with `style`. `has_leds` says whether its drawing has status
    /// lights; nodes without any pulse when animated.
    pub fn node(&mut self, id: &str, style: &VisualStyle, has_leds: bool) -> NodeMotion {
        let lit = style.led.first().filter(|_| has_leds).map(|color| Light {
            fill: Some(color.clone()),
            dim: false,
        });
        if !self.enabled || !style.animated {
            return NodeMotion {
                light: lit,
                ..NodeMotion::default()
            };
        }
        let phase = phase(id);
        if !has_leds {
            let group_attr = if self.clock.is_some() {
                String::new()
            } else {
                format!(r#" style="--gl-delay:{:.2}s""#, -phase * PULSE_SECS)
            };
            return NodeMotion {
                group_attr,
                pulse: true,
                light: None,
                phase,
            };
        }
        if let Some(clock) = self.clock {
            let light = if style.led.len() > 1 {
                #[expect(clippy::cast_precision_loss, reason = "a handful of colors")]
                let n = style.led.len() as f64;
                let progress = clock.progress(CYCLE_STEP_SECS * n, phase);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "progress is in [0, 1)"
                )]
                let step = ((progress * n) as usize).min(style.led.len() - 1);
                Light {
                    fill: style.led.get(step).cloned(),
                    dim: false,
                }
            } else {
                Light {
                    fill: style.led.first().cloned(),
                    dim: clock.progress(BLINK_SECS, phase) >= 0.5,
                }
            };
            let light = (light.fill.is_some() || light.dim).then_some(light);
            return NodeMotion {
                light,
                phase,
                ..NodeMotion::default()
            };
        }
        let anim = if style.led.len() > 1 {
            let idx = if let Some(idx) = self.cycles.iter().position(|c| *c == style.led) {
                idx
            } else {
                self.cycles.push(style.led.clone());
                self.cycles.len() - 1
            };
            #[expect(clippy::cast_precision_loss, reason = "a handful of colors")]
            let secs = CYCLE_STEP_SECS * style.led.len() as f64;
            format!(
                "gl-led-cycle-{idx} {secs:.2}s step-end {:.2}s infinite",
                -phase * secs
            )
        } else {
            self.effects.insert(Effect::Blink);
            format!(
                "gl-led-blink {BLINK_SECS:.2}s step-end {:.2}s infinite",
                -phase * BLINK_SECS
            )
        };
        NodeMotion {
            group_attr: format!(r#" style="--gl-led-anim:{anim}""#),
            pulse: false,
            light: lit,
            phase,
        }
    }

    fn flow_class(&mut self, period: f64) -> String {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "dash periods are small positive numbers"
        )]
        let key = (period * 100.0).round().max(1.0) as u64;
        self.flows.insert(key);
        format!("gl-flow-{key}")
    }

    /// The `<style>` element for everything used, or an empty string when nothing is animated.
    #[must_use]
    pub fn style_element(&self) -> String {
        if self.flows.is_empty() && self.cycles.is_empty() && self.effects.is_empty() {
            return String::new();
        }
        let mut css = String::new();
        let mut animated = Vec::new();
        for key in &self.flows {
            #[expect(clippy::cast_precision_loss, reason = "small periods")]
            let period = *key as f64 / 100.0;
            write!(
                css,
                "@keyframes gl-flow-{key}{{to{{stroke-dashoffset:-{period:.2}}}}}.gl-flow-{key}{{animation:gl-flow-{key} {:.2}s linear infinite}}",
                period / FLOW_SPEED
            ).unwrap_or_default();
            animated.push(format!(".gl-flow-{key}"));
        }
        let blink = self.effects.contains(&Effect::Blink);
        if blink || !self.cycles.is_empty() {
            css.push_str(".gl-led{animation:var(--gl-led-anim,none)}");
            animated.push(".gl-led".to_owned());
        }
        if blink {
            css.push_str("@keyframes gl-led-blink{50%{opacity:.25}}");
        }
        for (idx, colors) in self.cycles.iter().enumerate() {
            write!(css, "@keyframes gl-led-cycle-{idx}{{").unwrap_or_default();
            #[expect(clippy::cast_precision_loss, reason = "a handful of colors")]
            let step = 100.0 / colors.len() as f64;
            for (i, color) in colors.iter().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "a handful of colors")]
                let at = step * i as f64;
                write!(css, "{at:.2}%{{fill:{};opacity:1}}", css_value(color)).unwrap_or_default();
            }
            css.push('}');
        }
        if self.effects.contains(&Effect::Pulse) {
            write!(
                css,
                "@keyframes gl-pulse{{from{{stroke-opacity:.55;stroke-width:2}}to{{stroke-opacity:0;stroke-width:22}}}}.gl-pulse{{animation:gl-pulse {PULSE_SECS:.1}s ease-out var(--gl-delay,0s) infinite}}"
            ).unwrap_or_default();
            animated.push(".gl-pulse".to_owned());
        }
        if self.effects.contains(&Effect::Ripple) {
            write!(
                css,
                "@keyframes gl-ripple{{from{{stroke-opacity:.7;transform:scale(1)}}to{{stroke-opacity:0;transform:scale(1.7)}}}}.gl-ripple{{transform-box:fill-box;transform-origin:center;animation:gl-ripple {PULSE_SECS:.1}s ease-out var(--gl-delay,0s) infinite}}"
            ).unwrap_or_default();
            animated.push(".gl-ripple".to_owned());
        }
        write!(
            css,
            "@media (prefers-reduced-motion:reduce){{{}{{animation:none!important}}}}",
            animated.join(",")
        )
        .unwrap_or_default();
        format!("  <style>{}</style>\n", escape_xml(&css))
    }
}

impl Motion {
    /// Attributes for `node`'s pulsing outline, which swells and fades (invisible when still).
    pub fn pulse_attrs(&mut self, node: &NodeMotion) -> String {
        if let Some(clock) = self.clock {
            let t = ease_out(clock.progress(PULSE_SECS, node.phase));
            return format!(
                r#" fill="none" stroke-opacity="{:.3}" stroke-width="{:.2}""#,
                0.55 * (1.0 - t),
                2.0 + 20.0 * t
            );
        }
        self.effects.insert(Effect::Pulse);
        r#" fill="none" stroke-opacity="0" class="gl-pulse""#.to_owned()
    }

    /// Attributes for `node`'s floor ring around `center`, which spreads out and fades like a
    /// ripple (invisible when still): for blocks that stand on their outline and would hide a
    /// pulse.
    pub fn ripple_attrs(&mut self, node: &NodeMotion, (cx, cy): (f64, f64)) -> String {
        if let Some(clock) = self.clock {
            let t = ease_out(clock.progress(PULSE_SECS, node.phase));
            let scale = 1.0 + 0.7 * t;
            return format!(
                r#" fill="none" stroke-width="3" stroke-opacity="{:.3}" transform="translate({cx:.2} {cy:.2}) scale({scale:.4}) translate({:.2} {:.2})""#,
                0.7 * (1.0 - t),
                -cx,
                -cy
            );
        }
        self.effects.insert(Effect::Ripple);
        r#" fill="none" stroke-width="3" stroke-opacity="0" class="gl-ripple""#.to_owned()
    }
}

/// CSS `ease-out` (`cubic-bezier(0, 0, 0.58, 1)`) at progress `x` in `[0, 1]`.
fn ease_out(x: f64) -> f64 {
    let bezier = |s: f64, p1: f64, p2: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = f64::midpoint(lo, hi);
        if bezier(mid, 0.0, 0.58) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier(f64::midpoint(lo, hi), 0.0, 1.0)
}

/// A stable phase in `[0, 1)` for `id`, so lights and pulses do not all beat together.
fn phase(id: &str) -> f64 {
    // FNV-1a: stable across runs and platforms.
    let mut hash: u32 = 0x811c_9dc5;
    for byte in id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    f64::from(hash % 1000) / 1000.0
}

/// Keep a color from closing its declaration or rule.
fn css_value(color: &str) -> String {
    color
        .chars()
        .filter(|c| !matches!(c, ';' | '{' | '}' | '<' | '>'))
        .collect()
}

/// Whether `doc` has any status lights.
#[must_use]
pub fn has_leds(doc: &str) -> bool {
    doc.contains(LED_CLASS)
}

/// `doc` with every status light lit in `color` (see [`Light::apply`]).
#[must_use]
pub fn recolor_leds(doc: &str, color: &str, suffix: &str) -> String {
    Light {
        fill: Some(color.to_owned()),
        dim: false,
    }
    .apply(doc, suffix)
}

fn tag_classes(tag: &str) -> Option<&str> {
    attr_value(tag, "class")
}

/// The value of `name` in a start tag.
fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    attr_span(tag, name).map(|(_, value, _)| value)
}

/// `(start of the attribute, its value, end of the attribute)` for `name` in a start tag.
fn attr_span<'a>(tag: &'a str, name: &str) -> Option<(usize, &'a str, usize)> {
    let mut from = 0;
    while let Some(found) = tag.get(from..)?.find(name) {
        let at = from + found;
        from = at + name.len();
        let preceded = tag.get(..at)?.ends_with(|c: char| c.is_ascii_whitespace());
        let after = tag.get(from..)?;
        let Some(eq) = after.strip_prefix('=') else {
            continue;
        };
        if !preceded {
            continue;
        }
        let quote = eq.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let body = eq.get(1..)?;
        let close = body.find(quote)?;
        let value_start = from + 2;
        return Some((at, body.get(..close)?, value_start + close + 1));
    }
    None
}

/// `tag` with attribute `name` set to `value`.
fn set_attr(tag: &str, name: &str, value: &str) -> String {
    if let Some((start, _, end)) = attr_span(tag, name) {
        let head = tag.get(..start).unwrap_or_default();
        let tail = tag.get(end..).unwrap_or_default();
        format!("{head}{name}=\"{value}\"{tail}")
    } else {
        let close = if tag.ends_with("/>") {
            tag.len() - 2
        } else {
            tag.len() - 1
        };
        let (head, tail) = tag.split_at_checked(close).unwrap_or((tag, ""));
        format!("{} {name}=\"{value}\"{tail}", head.trim_end())
    }
}

/// `doc` with every `id` and every same-document reference to one (`#id` in `href`,
/// `xlink:href` and `url(…)`) given `suffix`.
fn suffix_ids(doc: &str, suffix: &str) -> String {
    let mut ids = Vec::new();
    let mut rest = doc;
    while let Some((_, value)) = rest.split_once(" id=\"") {
        let Some((id, after)) = value.split_once('"') else {
            break;
        };
        ids.push(id);
        rest = after;
    }
    ids.sort_unstable_by_key(|id| std::cmp::Reverse(id.len()));
    let mut out = doc.to_owned();
    for id in ids.into_iter().filter(|id| !id.is_empty()) {
        for (old, new) in [
            (format!(" id=\"{id}\""), format!(" id=\"{id}{suffix}\"")),
            (format!("\"#{id}\""), format!("\"#{id}{suffix}\"")),
            (format!("url(#{id})"), format!("url(#{id}{suffix})")),
        ] {
            out = out.replace(&old, &new);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recolors_only_lights_and_keeps_references_working() {
        let doc = r##"<svg><defs><image id="art" href="x.png"/></defs><use href="#art"/><circle class="gl-led" cx="1" fill="#fff" opacity=".6"/><circle cx="2" fill="#fff"/><rect class="a gl-led"/></svg>"##;
        let out = recolor_leds(doc, "#e53935", "-l0");
        assert!(out.contains(r##"<circle class="gl-led" cx="1" fill="#e53935" opacity="1"/>"##));
        assert!(out.contains(r##"<circle cx="2" fill="#fff"/>"##));
        assert!(out.contains(r##"<rect class="a gl-led" fill="#e53935" opacity="1"/>"##));
        assert!(out.contains(r#"<image id="art-l0""#));
        assert!(out.contains(r##"<use href="#art-l0"/>"##));
    }

    #[test]
    fn nothing_animated_writes_no_style() {
        let motion = Motion::new(true, None);
        assert_eq!(motion.style_element(), "");
    }

    #[test]
    fn cycles_share_keyframes_per_palette() {
        let mut motion = Motion::new(true, None);
        let style = VisualStyle {
            animated: true,
            led: vec!["green".into(), "red".into()],
            ..VisualStyle::default()
        };
        let a = motion.node("a", &style, true);
        let b = motion.node("b", &style, true);
        assert!(a.group_attr.contains("gl-led-cycle-0"));
        assert!(b.group_attr.contains("gl-led-cycle-0"));
        let css = motion.style_element();
        assert_eq!(css.matches("@keyframes gl-led-cycle-").count(), 1);
        assert!(css.contains("prefers-reduced-motion"));
    }

    #[test]
    fn a_played_diff_goes_from_the_old_version_to_the_new() {
        let at = |t: f64| {
            play_diff(
                "<svg>\n</svg>",
                Some(Clock {
                    at: t,
                    loop_secs: PLAYBACK_SECS,
                }),
            )
        };
        let shows = |svg: &str, what: &str, opacity: &str| {
            svg.contains(&format!(r#"[data-diff="{what}"]{{opacity:{opacity}}}"#))
        };
        assert!(shows(&at(0.0), "removed", "1.000") && shows(&at(0.0), "added", "0.000"));
        let after = at(PLAYBACK_SECS * 0.75);
        assert!(shows(&after, "removed", "0.000") && shows(&after, "added", "1.000"));
        assert_eq!(at(0.0), at(PLAYBACK_SECS));
        let live = play_diff("<svg>\n</svg>", None);
        assert!(live.starts_with("<svg>\n  <style>@keyframes gl-diff-removed{"));
        assert!(live.contains("prefers-reduced-motion"));
    }

    #[test]
    fn disabled_motion_adds_nothing() {
        let mut motion = Motion::new(false, None);
        let style = VisualStyle {
            animated: true,
            ..VisualStyle::default()
        };
        assert_eq!(motion.node("a", &style, false), NodeMotion::default());
        assert_eq!(motion.style_element(), "");
    }

    #[test]
    fn frames_freeze_each_animation_and_loop_seamlessly() {
        let style = |led: &[&str]| VisualStyle {
            animated: true,
            led: led.iter().map(|c| (*c).to_owned()).collect(),
            ..VisualStyle::default()
        };
        let at = |t: f64| {
            Motion::new(
                true,
                Some(Clock {
                    at: t,
                    loop_secs: 2.4,
                }),
            )
        };
        // Frames write values, never CSS.
        let mut m = at(0.3);
        let blink = m.node("a", &style(&["red"]), true);
        let pulse = m.node("b", &style(&[]), false);
        assert!(blink.group_attr.is_empty() && pulse.group_attr.is_empty());
        assert!(m.pulse_attrs(&pulse).contains("stroke-width="));
        assert!(m.ripple_attrs(&pulse, (10.0, 10.0)).contains("scale("));
        assert_eq!(m.style_element(), "");
        // A blink spends half its period dimmed; a cycle shows every color.
        let lights: Vec<Light> = (0..24)
            .filter_map(|i| {
                at(f64::from(i) * 0.1)
                    .node("a", &style(&["red"]), true)
                    .light
            })
            .collect();
        assert_eq!(lights.iter().filter(|l| l.dim).count(), 12);
        let colors: BTreeSet<String> = (0..24)
            .filter_map(|i| {
                at(f64::from(i) * 0.1)
                    .node("c", &style(&["red", "green", "blue"]), true)
                    .light?
                    .fill
            })
            .collect();
        assert_eq!(colors.len(), 3);
        // The end of the loop is its start again.
        let flow = |t: f64| at(t).flow_attr(BEAD_PITCH);
        assert_eq!(flow(0.0), r#" stroke-dashoffset="0.00""#);
        assert_eq!(flow(0.1), r#" stroke-dashoffset="-4.00""#);
        assert_eq!(flow(2.4), flow(0.0));
        assert_eq!(
            at(0.0).node("a", &style(&["red"]), true),
            at(2.4).node("a", &style(&["red"]), true)
        );
    }
}
