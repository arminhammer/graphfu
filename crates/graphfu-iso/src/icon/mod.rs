//! Isometric icon generation: recessed compute modules, containers, hosts and catalog shapes
//! from self-contained SVG artwork.
//!
//! ```
//! use graphfu_iso::icon::{IconOptions, generate};
//!
//! let mark = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
//!   <circle cx="5" cy="5" r="4" fill="white"/></svg>"#;
//! let svg = generate(mark, "Service", &IconOptions::default())?;
//! # Ok::<(), graphfu_iso::icon::IconError>(())
//! ```

mod artwork;
mod catalog;
pub use artwork::{Artwork, Mount};
mod iso;
mod kube;
pub use catalog::Catalog;
pub use catalog::CatalogIcon;
mod container;
mod host;
mod placement;
pub use container::{Container, generate_containers, tone};
pub use host::{Host, generate_hosts, platform};
pub use placement::{CELL, Placed, Placement, Slot, place_host, place_icon, place_stack};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use roxmltree::Document;
use std::backtrace::Backtrace;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::fmt::Write as _;

/// Appearance of the three isometric faces.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct IconOptions {
    /// Top panel's sRGB color. The side panels use darker shades.
    pub panel_color: [u8; 3],
    /// Width of the bevel in face-local units, from 0 to 16 inclusive.
    pub recess_depth: u8,
}

impl Default for IconOptions {
    fn default() -> Self {
        Self {
            panel_color: [0xf3, 0x8a, 0x2c],
            recess_depth: 8,
        }
    }
}

/// Artwork could not be wrapped into an icon.
#[derive(Debug)]
pub struct IconError {
    kind: IconErrorKind,
    captured: Backtrace,
}

/// What went wrong while wrapping artwork.
#[derive(Debug)]
enum IconErrorKind {
    /// Input is malformed XML.
    Xml(roxmltree::Error),
    /// Root element is outside the SVG namespace or has the wrong name.
    NotSvg,
    /// Recess would exceed the supported range.
    Depth,
    /// An icon list must contain at least one entry.
    Count,
    /// The name is not a built-in catalog shape.
    UnknownShape(String),
}

impl IconError {
    fn of(kind: IconErrorKind) -> Self {
        Self {
            kind,
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn not_svg() -> Self {
        Self::of(IconErrorKind::NotSvg)
    }

    pub(crate) fn depth() -> Self {
        Self::of(IconErrorKind::Depth)
    }

    pub(crate) fn count() -> Self {
        Self::of(IconErrorKind::Count)
    }

    pub(crate) fn unknown_shape(name: impl Into<String>) -> Self {
        Self::of(IconErrorKind::UnknownShape(name.into()))
    }

    /// The input is malformed XML.
    #[must_use]
    pub const fn is_xml(&self) -> bool {
        matches!(self.kind, IconErrorKind::Xml(_))
    }

    /// The input is XML but not an SVG document.
    #[must_use]
    pub const fn is_not_svg(&self) -> bool {
        matches!(self.kind, IconErrorKind::NotSvg)
    }

    /// The recess depth is outside `0..=16`.
    #[must_use]
    pub const fn is_depth(&self) -> bool {
        matches!(self.kind, IconErrorKind::Depth)
    }

    /// An icon list is empty.
    #[must_use]
    pub const fn is_count(&self) -> bool {
        matches!(self.kind, IconErrorKind::Count)
    }

    /// The name of the built-in shape that does not exist, if that is the failure.
    #[must_use]
    pub fn unknown_shape_name(&self) -> Option<&str> {
        match &self.kind {
            IconErrorKind::UnknownShape(name) => Some(name),
            IconErrorKind::Xml(_)
            | IconErrorKind::NotSvg
            | IconErrorKind::Depth
            | IconErrorKind::Count => None,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            IconErrorKind::Xml(source) => write!(f, "invalid SVG: {source}"),
            IconErrorKind::NotSvg => f.write_str("input must be an SVG document"),
            IconErrorKind::Depth => f.write_str("recess depth must be in 0..=16"),
            IconErrorKind::Count => f.write_str("supply at least one icon"),
            IconErrorKind::UnknownShape(name) => {
                write!(f, "unknown built-in shape '{name}' (see --list-assets)")
            }
        }
    }
}

impl Error for IconError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.kind {
            IconErrorKind::Xml(source) => Some(source),
            IconErrorKind::NotSvg
            | IconErrorKind::Depth
            | IconErrorKind::Count
            | IconErrorKind::UnknownShape(_) => None,
        }
    }
}

impl From<roxmltree::Error> for IconError {
    fn from(source: roxmltree::Error) -> Self {
        Self::of(IconErrorKind::Xml(source))
    }
}

/// Generate a standalone SVG, preserving the input's viewport and artwork.
///
/// Supply a self-contained SVG document and a plain-text title for the icon.
///
/// # Errors
/// Returns an error for invalid SVG documents or unsupported recess depths.
pub fn generate(source: &str, title: &str, options: &IconOptions) -> Result<String, IconError> {
    module(source, title, *options, "")
}

/// [`generate`] with every document ID prefixed by `prefix`.
fn module(
    source: &str,
    title: &str,
    options: IconOptions,
    prefix: &str,
) -> Result<String, IconError> {
    validate(source, options)?;
    Ok(format!(
        include_str!("module.svg"),
        prefix = prefix,
        title = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
        width = 62_u8.saturating_sub(options.recess_depth.saturating_mul(2)),
        height = 60_u8.saturating_sub(options.recess_depth.saturating_mul(2)),
        art = STANDARD.encode(source),
        faces = faces(options, &format!("{prefix}art"))
    ))
}

fn validate(source: &str, options: IconOptions) -> Result<(), IconError> {
    let depth = options.recess_depth;
    if depth > 16 {
        return Err(IconError::depth());
    }
    validate_svg(source)
}

fn validate_svg(source: &str) -> Result<(), IconError> {
    let doc = parse(source)?;
    if !doc
        .root_element()
        .has_tag_name(("http://www.w3.org/2000/svg", "svg"))
    {
        return Err(IconError::not_svg());
    }
    Ok(())
}

/// Parse SVG, tolerating the SVG 1.1 DOCTYPE many editors still emit.
fn parse(source: &str) -> Result<Document<'_>, roxmltree::Error> {
    Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        },
    )
}

fn faces(options: IconOptions, id: &str) -> String {
    let depth = options.recess_depth;
    let color = options.panel_color;
    let front = panel(
        "1.4125 .8125 0 1.625 15 44",
        &shade(color, 88),
        "#83909b",
        "#58636f",
        depth,
        Some(id),
    );
    let side = panel(
        "1.4125 -.8125 0 1.625 128 109",
        &shade(color, 73),
        "#69747e",
        "#48525d",
        depth,
        None,
    );
    let top = panel(
        "1.4125 .8125 -1.4125 .8125 128 -21",
        &shade(color, 100),
        "#929ea8",
        "#717e89",
        depth,
        Some(id),
    );
    format!(
        include_str!("faces.svg"),
        front = front,
        side = side,
        top = top
    )
}

fn shade(rgb: [u8; 3], percent: u16) -> String {
    let [r, g, b] = rgb.map(|c| {
        let value = u16::from(c).saturating_mul(percent);
        value.saturating_add(49).saturating_add((value / 100) % 2) / 100
    });
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn panel(
    matrix: &str,
    base: &str,
    wall: &str,
    shadow: &str,
    depth: u8,
    art: Option<&str>,
) -> String {
    let x = depth.saturating_add(5);
    let y = depth.saturating_add(6);
    let w = 70_u8.saturating_sub(depth.saturating_mul(2));
    let h = 68_u8.saturating_sub(depth.saturating_mul(2));
    let used = art.map(|id| {
        format!(
            r##"<use xlink:href="#{id}" x="{}" y="{}"/>"##,
            x.saturating_add(4),
            y.saturating_add(4)
        )
    });
    let insert = used.unwrap_or_else(|| {
        format!(
            r##"<svg x="{x}" y="{y}" width="{w}" height="{h}" viewBox="0 0 100 100" preserveAspectRatio="none">
      <g fill="#000" opacity=".22">
        <rect x="10" y="12" width="80" height="10" rx="2"/>
        <rect x="10" y="32" width="80" height="10" rx="2"/>
        <rect x="10" y="52" width="80" height="10" rx="2"/>
      </g>
      <circle class="gl-led" cx="86" cy="85" r="3.5" fill="#fff" opacity=".6"/>
    </svg>"##
        )
    });
    format!(
        include_str!("panel.svg"),
        matrix = matrix,
        x = x,
        y = y,
        w = w,
        h = h,
        right = x.saturating_add(w),
        bottom = y.saturating_add(h),
        base = base,
        wall = wall,
        shadow = shadow,
        insert = insert
    )
}

// Module faces project 113 × 65 per grid axis. A 128 × 74 pitch leaves
// a gutter; the vertical pitch fits the 130-unit body, 12-unit shelf and 46 units of headroom.
const LAYER_PITCH: i16 = 188;

/// Compose flat SVG marks into side-by-side isometric stacks of up to 27 modules each.
///
/// Each 3×3 layer fills in input order, one row at a time from the far corner.
/// Positions 10 and 19 start directly above position 1. Multi-icon stacks
/// have a full-width shelf under each occupied layer. Interior artwork is occluded by the modules in front of it.
///
/// # Errors
/// Returns an error for an empty stack, invalid input or invalid options.
pub fn generate_stack<S: AsRef<str>>(
    sources: &[S],
    title: &str,
    options: &IconOptions,
) -> Result<String, IconError> {
    if let [source] = sources {
        return generate(source.as_ref(), title, options);
    }
    stack(sources, title, "", |source, defs| {
        compute_cell(source.as_ref(), *options, defs)
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ArtKey {
    width: String,
    height: String,
    aspect: Option<String>,
    data: String,
}

struct ArtDef {
    id: String,
    width: String,
    height: String,
    aspect: Option<String>,
    data: String,
}

/// Shared `<defs>` table of base64 SVG artwork images referenced via `<use>` across a scene.
pub(crate) struct ArtDefs {
    prefix: String,
    entries: Vec<ArtDef>,
    by_key: HashMap<ArtKey, usize>,
    raw_b64: HashMap<String, String>,
}

impl ArtDefs {
    pub(crate) fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            entries: Vec::new(),
            by_key: HashMap::new(),
            raw_b64: HashMap::new(),
        }
    }

    pub(crate) fn intern_svg(
        &mut self,
        source: &str,
        width: &str,
        height: &str,
        aspect: Option<&str>,
    ) -> Result<String, IconError> {
        let data = if let Some(cached) = self.raw_b64.get(source) {
            cached.clone()
        } else {
            validate_svg(source)?;
            let encoded = STANDARD.encode(source);
            self.raw_b64.insert(source.to_owned(), encoded.clone());
            encoded
        };
        Ok(self.intern_b64(data, width, height, aspect))
    }

    pub(crate) fn intern_b64(
        &mut self,
        data: String,
        width: &str,
        height: &str,
        aspect: Option<&str>,
    ) -> String {
        let key = ArtKey {
            width: width.to_owned(),
            height: height.to_owned(),
            aspect: aspect.map(str::to_owned),
            data,
        };
        if let Some(&idx) = self.by_key.get(&key)
            && let Some(entry) = self.entries.get(idx)
        {
            return entry.id.clone();
        }
        let idx = self.entries.len();
        let id = format!("{}art-{idx}", self.prefix);
        self.by_key.insert(key.clone(), idx);
        self.entries.push(ArtDef {
            id: id.clone(),
            width: key.width,
            height: key.height,
            aspect: key.aspect,
            data: key.data,
        });
        id
    }

    /// Replace embedded SVG `<image .../>` elements with `<use>` links to shared `<defs>` entries.
    pub(crate) fn intern_inline_images(&mut self, markup: &str) -> String {
        let mut out = String::with_capacity(markup.len());
        let mut rest = markup;
        while let Some(start) = rest.find("<image") {
            let (before, after_start) = rest.split_at(start);
            out.push_str(before);
            let after_name = after_start.get(6..).unwrap_or_default();
            if !after_name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_whitespace())
            {
                out.push_str("<image");
                rest = after_name;
                continue;
            }
            let Some(gt) = after_start.find('>') else {
                out.push_str(after_start);
                return out;
            };
            let Some(tag) = after_start.get(..=gt) else {
                out.push_str(after_start);
                return out;
            };
            rest = after_start.get(gt.saturating_add(1)..).unwrap_or_default();
            if let Some(replacement) = self.try_intern_image_tag(tag) {
                out.push_str(&replacement);
            } else {
                out.push_str(tag);
            }
        }
        out.push_str(rest);
        out
    }

    fn try_intern_image_tag(&mut self, tag: &str) -> Option<String> {
        if !tag.ends_with("/>") {
            return None;
        }
        let wrapped = format!(r#"<r xmlns:xlink="http://www.w3.org/1999/xlink">{tag}</r>"#);
        let doc = Document::parse(&wrapped).ok()?;
        let img = doc.root_element().first_element_child()?;
        if !img.has_tag_name("image") || img.has_children() {
            return None;
        }
        let known_only = img.attributes().all(|attr| {
            matches!(
                (attr.namespace(), attr.name()),
                (
                    None,
                    "x" | "y" | "width" | "height" | "preserveAspectRatio" | "transform"
                ) | (None | Some("http://www.w3.org/1999/xlink"), "href")
            )
        });
        if !known_only {
            return None;
        }
        let width = img.attribute("width")?;
        let height = img.attribute("height")?;
        let href = img
            .attribute("href")
            .or_else(|| img.attribute(("http://www.w3.org/1999/xlink", "href")))?;
        let data = href.strip_prefix("data:image/svg+xml;base64,")?;
        let id = self.intern_b64(
            data.to_owned(),
            width,
            height,
            img.attribute("preserveAspectRatio"),
        );
        let mut out = String::from("<use");
        if let Some(transform) = img.attribute("transform") {
            write!(out, r#" transform="{}""#, escape_attr(transform)).unwrap_or_default();
        }
        if let Some(x) = img.attribute("x") {
            write!(out, r#" x="{}""#, escape_attr(x)).unwrap_or_default();
        }
        if let Some(y) = img.attribute("y") {
            write!(out, r#" y="{}""#, escape_attr(y)).unwrap_or_default();
        }
        write!(out, r##" xlink:href="#{id}"/>"##).unwrap_or_default();
        Some(out)
    }

    pub(crate) fn write_defs(&self) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let mut out = String::from("<defs>\n");
        for entry in &self.entries {
            let par = entry.aspect.as_deref().map_or_else(String::new, |a| {
                format!(r#" preserveAspectRatio="{}""#, escape_attr(a))
            });
            writeln!(
                out,
                r#"  <image id="{}" width="{}" height="{}"{par} xlink:href="data:image/svg+xml;base64,{}"/>"#,
                entry.id, entry.width, entry.height, entry.data
            ).unwrap_or_default();
        }
        out.push_str("</defs>\n");
        out
    }
}

fn compute_cell(
    source: &str,
    options: IconOptions,
    defs: &mut ArtDefs,
) -> Result<String, IconError> {
    if options.recess_depth > 16 {
        return Err(IconError::depth());
    }
    let w = 62_u8
        .saturating_sub(options.recess_depth.saturating_mul(2))
        .to_string();
    let h = 60_u8
        .saturating_sub(options.recess_depth.saturating_mul(2))
        .to_string();
    let id = defs.intern_svg(source, &w, &h, Some("xMidYMid meet"))?;
    Ok(format!("\n  {}\n", faces(options, &id)))
}

/// A single entry in a heterogeneous icon stack.
#[derive(Debug)]
#[non_exhaustive]
pub enum StackIcon {
    /// An inline procedural shape placed directly on its footprint.
    Catalog(CatalogIcon),
    /// A recessed compute module with flat SVG artwork.
    Compute {
        /// Self-contained SVG source.
        artwork: String,
        /// Panel color and depth.
        options: IconOptions,
    },
    /// An open or closed container with an optional custom front mark.
    Container {
        /// Container geometry.
        shape: Container,
        /// Front face color.
        color: [u8; 3],
        /// Self-contained SVG source, or the shape's default mark when omitted.
        artwork: Option<String>,
    },
}

/// Render an ordered list of independently styled icons in bottom-up shelf order.
///
/// # Errors
/// Returns an error for invalid artwork, invalid options, or an empty list.
pub fn generate_mixed_stack(icons: &[StackIcon], title: &str) -> Result<String, IconError> {
    mixed_stack(icons, title, "")
}

pub(crate) fn mixed_stack(
    icons: &[StackIcon],
    title: &str,
    prefix: &str,
) -> Result<String, IconError> {
    if let [icon] = icons {
        return single(icon, title, prefix);
    }
    stack(icons, title, prefix, mixed_cell)
}

/// A standalone drawing of one icon.
pub(crate) fn single(icon: &StackIcon, title: &str, prefix: &str) -> Result<String, IconError> {
    match icon {
        StackIcon::Catalog(asset) => Ok(asset.render_with(title, prefix)),
        StackIcon::Compute { artwork, options } => module(artwork, title, *options, prefix),
        StackIcon::Container {
            shape,
            color,
            artwork,
        } => container::containers(*shape, artwork.as_slice(), title, *color, prefix),
    }
}

fn mixed_cell(icon: &StackIcon, defs: &mut ArtDefs) -> Result<String, IconError> {
    match icon {
        StackIcon::Catalog(asset) => Ok(defs.intern_inline_images(&asset.body)),
        StackIcon::Compute { artwork, options } => compute_cell(artwork, *options, defs),
        StackIcon::Container {
            shape,
            color,
            artwork,
        } => container::contents_dedup(*shape, *color, artwork.as_deref(), defs),
    }
}

fn stack<S>(
    sources: &[S],
    title: &str,
    prefix: &str,
    mut cell: impl FnMut(&S, &mut ArtDefs) -> Result<String, IconError>,
) -> Result<String, IconError> {
    if sources.is_empty() {
        return Err(IconError::count());
    }
    let mut defs = ArtDefs::new(prefix);
    let mut cells = String::new();
    append_stacks(&mut cells, sources, false, |source| cell(source, &mut defs))?;
    let last_group = sources.len().saturating_sub(1) / CAPACITY;
    let width = last_group.saturating_mul(SHELF_EDGE_X).saturating_add(786);
    let top = stack_top(sources.len());
    let height = usize::from(565_i16.saturating_sub(top).unsigned_abs())
        .saturating_add(last_group.saturating_mul(SHELF_EDGE_Y));
    Ok(scene(
        &defs.write_defs(),
        &cells,
        title,
        top,
        width,
        height,
        prefix,
    ))
}

const CAPACITY: usize = 27;
// One projected shelf edge, from the back corner to the right corner in shelf.svg.
const SHELF_EDGE_X: usize = 385;
const SHELF_EDGE_Y: usize = 223;

const fn stack_top(count: usize) -> i16 {
    let layer = match count {
        0..=9 => 0_i16,
        10..=18 => 1,
        _ => 2,
    };
    (-29_i16).saturating_sub(layer.saturating_mul(LAYER_PITCH))
}

fn append_stacks<S>(
    cells: &mut String,
    sources: &[S],
    on_chassis: bool,
    mut cell: impl FnMut(&S) -> Result<String, IconError>,
) -> Result<(), IconError> {
    for (group, members) in sources.chunks(CAPACITY).enumerate() {
        let x = group.saturating_mul(SHELF_EDGE_X);
        let y = group.saturating_mul(SHELF_EDGE_Y);
        writeln!(cells, r#"<g class="stack" transform="translate({x} {y})">"#).unwrap_or_default();
        // Draw lower shelves and far rows first for correct occlusion.
        for (i, source) in (0_u8..).zip(members) {
            let col = i16::from(i % 3);
            let row = i16::from(i / 3 % 3);
            let layer = i16::from(i / 9);
            let x = col.saturating_sub(row).saturating_mul(128);
            let offset = layer.saturating_neg().saturating_mul(LAYER_PITCH);
            let y = col
                .saturating_add(row)
                .saturating_mul(74)
                .saturating_add(offset);
            if i % 9 == 0 {
                if layer > 0 {
                    // Posts sit on the outer rim of the lower shelf, clear of the modules.
                    for (post_x, surface_y) in [(-249, 322_i16), (505, 322), (128, 540)] {
                        let post_y = surface_y.saturating_add(offset).saturating_add(12);
                        let height = LAYER_PITCH - 12;
                        write!(
                            cells,
                            r##"<path fill="#718894" d="M{post_x} {post_y}l4 2v{height}l-4-2z"/><path fill="#adc0c9" d="M{post_x} {post_y}l-4-2v{height}l4 2z"/>"##
                        ).unwrap_or_default();
                    }
                }
                if layer > 0 || !on_chassis {
                    write!(cells, include_str!("shelf.svg"), offset = offset).unwrap_or_default();
                }
            }
            let body = cell(source)?;
            writeln!(cells, r#"<g transform="translate({x} {y})">{body}</g>"#).unwrap_or_default();
        }
        cells.push_str("</g>\n");
    }
    Ok(())
}

fn scene(
    defs: &str,
    cells: &str,
    title: &str,
    top: i16,
    width: usize,
    height: usize,
    prefix: &str,
) -> String {
    let title = escape_title(title);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="-265 {top} {width} {height}" role="img" aria-labelledby="{prefix}title">
<title id="{prefix}title">{title}</title>
{defs}{cells}</svg>
"#
    )
}

fn escape_title(title: &str) -> String {
    title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(value: &str) -> String {
    escape_title(value).replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;

    #[test]
    fn starts_a_layer_after_every_ninth_input() {
        for (count, last) in [
            (9, "translate(0 296)"),
            (10, "translate(0 -188)"),
            (18, "translate(0 108)"),
            (19, "translate(0 -376)"),
            (27, "translate(0 -80)"),
        ] {
            let svg = generate_stack(&vec![MARK; count], "Stack", &IconOptions::default()).unwrap();
            let doc = Document::parse(&svg).unwrap();
            let shelves = doc
                .descendants()
                .filter(|n| n.attribute("class") == Some("shelf"))
                .count();
            assert_eq!(shelves, usize::div_ceil(count, 9));
            let mut cells = doc
                .descendants()
                .filter(|node| node.parent().and_then(|p| p.attribute("class")) == Some("stack"))
                .filter(|node| node.attribute("class") != Some("shelf"))
                .filter_map(|node| node.attribute("transform"));
            assert_eq!(cells.clone().count(), count);
            assert_eq!(cells.next_back(), Some(last));
        }
    }

    #[test]
    fn rejects_empty_lists() {
        let err = generate_stack::<&str>(&[], "Stack", &IconOptions::default()).unwrap_err();
        assert!(err.is_count());
    }

    #[test]
    fn fills_side_by_side_groups_in_order() {
        for count in [28_usize, 54, 55, 256] {
            let marks: Vec<String> = (0..count)
                .map(|i| {
                    format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><desc>{i}</desc></svg>"#)
                })
                .collect();
            let svg = generate_stack(&marks, "Pods", &IconOptions::default()).unwrap();
            let doc = Document::parse(&svg).unwrap();
            let def_ids: Vec<_> = doc
                .descendants()
                .filter(|n| n.has_tag_name("image"))
                .filter_map(|n| n.attribute("id"))
                .collect();
            assert_eq!(
                def_ids,
                (0..count).map(|i| format!("art-{i}")).collect::<Vec<_>>()
            );
            let mut groups = doc
                .descendants()
                .filter(|n| n.attribute("class") == Some("stack"));
            assert_eq!(groups.clone().count(), count.div_ceil(27));
            for (group, inputs) in (0..count).collect::<Vec<_>>().chunks(27).enumerate() {
                let node = groups.next().unwrap();
                assert_eq!(
                    node.attribute("transform"),
                    Some(format!("translate({} {})", group * 385, group * 223).as_str())
                );
                let uses: Vec<_> = node
                    .descendants()
                    .filter(|n| n.has_tag_name("use"))
                    .filter_map(|n| {
                        n.attribute(("http://www.w3.org/1999/xlink", "href"))
                            .or_else(|| n.attribute("href"))
                    })
                    .collect();
                assert_eq!(
                    uses,
                    inputs
                        .iter()
                        .flat_map(|i| [format!("#art-{i}"), format!("#art-{i}")])
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn deduplicates_identical_artwork_across_stacks_and_hosts() {
        let svg = generate_stack(&vec![MARK; 27], "Stack", &IconOptions::default()).unwrap();
        let doc = Document::parse(&svg).unwrap();
        assert_eq!(
            doc.descendants()
                .filter(|n| n.has_tag_name("image"))
                .count(),
            1
        );
        assert_eq!(
            doc.descendants().filter(|n| n.has_tag_name("use")).count(),
            54
        );
        assert!(svg.contains(r#"<image id="art-0""#));

        // Mixed stack sharing identical container artwork across containers stays deduplicated.
        let icons = vec![
            StackIcon::Compute {
                artwork: MARK.to_owned(),
                options: IconOptions::default(),
            },
            StackIcon::Compute {
                artwork: MARK.to_owned(),
                options: IconOptions::default(),
            },
            StackIcon::Container {
                shape: Container::SoftwarePackage,
                color: [249, 174, 38],
                artwork: Some(MARK.to_owned()),
            },
            StackIcon::Container {
                shape: Container::SoftwarePackage,
                color: [8, 111, 189],
                artwork: Some(MARK.to_owned()),
            },
        ];
        let mixed = generate_mixed_stack(&icons, "Mixed").unwrap();
        let mdoc = Document::parse(&mixed).unwrap();
        assert_eq!(
            mdoc.descendants()
                .filter(|n| n.has_tag_name("image"))
                .count(),
            2
        );
        assert_eq!(
            mdoc.descendants().filter(|n| n.has_tag_name("use")).count(),
            6
        );

        // Multi-host scenes share artwork definitions across hosts.
        let host = |name: &str| Host {
            kind: "kubernetes".into(),
            name: name.into(),
            icons: (0..3)
                .map(|_| StackIcon::Compute {
                    artwork: MARK.to_owned(),
                    options: IconOptions::default(),
                })
                .collect(),
        };
        let hosts_svg = generate_hosts(&[host("n1"), host("n2")], "Cluster").unwrap();
        let hdoc = Document::parse(&hosts_svg).unwrap();
        assert_eq!(
            hdoc.descendants()
                .filter(|n| n.has_tag_name("image"))
                .count(),
            1
        );
        assert_eq!(
            hdoc.descendants().filter(|n| n.has_tag_name("use")).count(),
            12
        );
    }

    #[cfg(feature = "artwork")]
    #[test]
    fn deduplicates_builtin_artwork_stacks_to_compact_svgs() {
        let art = Artwork::builtin("aws/lambda")
            .ok_or_else(IconError::count)
            .unwrap();
        let single_mod = generate(&art.svg, "Lambdas", &IconOptions::default())
            .unwrap()
            .len();
        let stack = generate_mixed_stack(
            &(0..27)
                .map(|_| {
                    Artwork::builtin("aws/lambda")
                        .ok_or_else(IconError::count)
                        .unwrap()
                        .into_icon(Mount::Compute, None, 8)
                })
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            "Lambdas",
        )
        .unwrap();
        assert!(stack.len() < 60_000, "bytes: {}", stack.len());
        assert!(
            stack.len() < (27 * single_mod) / 2,
            "stack {} vs naive >= {}",
            stack.len(),
            27 * single_mod
        );
        let doc = Document::parse(&stack).unwrap();
        assert_eq!(
            doc.descendants()
                .filter(|n| n.has_tag_name("image"))
                .count(),
            1
        );

        // Catalog mount with embedded base64 artwork (S3 bucket).
        let bucket_icon = Artwork::builtin("aws/simple-storage-service")
            .ok_or_else(IconError::count)
            .unwrap()
            .into_icon(Mount::Bucket, None, 8)
            .unwrap();
        let single_bucket = single(&bucket_icon, "Buckets", "").unwrap().len();
        let buckets = generate_mixed_stack(
            &(0..9)
                .map(|_| {
                    Artwork::builtin("aws/simple-storage-service")
                        .ok_or_else(IconError::count)
                        .unwrap()
                        .into_icon(Mount::Bucket, None, 8)
                })
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            "Buckets",
        )
        .unwrap();
        assert!(
            buckets.len() + 15_000 < 9 * single_bucket,
            "buckets {} vs naive {}",
            buckets.len(),
            9 * single_bucket
        );
        let bdoc = Document::parse(&buckets).unwrap();
        assert_eq!(
            bdoc.descendants()
                .filter(|n| n.has_tag_name("image"))
                .count(),
            1
        );
        assert_eq!(
            bdoc.descendants().filter(|n| n.has_tag_name("use")).count(),
            9
        );
        // Heavy embedded artwork stack achieves >5x size reduction vs repeating artwork per cell.
        let heavy_mark = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><desc>{}</desc></svg>"#,
            "x".repeat(8_000)
        );
        let single_heavy = generate(&heavy_mark, "Heavy", &IconOptions::default())
            .unwrap()
            .len();
        let heavy_stack =
            generate_stack(&vec![heavy_mark; 27], "Heavy", &IconOptions::default()).unwrap();
        assert!(
            heavy_stack.len() * 5 < 27 * single_heavy,
            "heavy {} vs naive {}",
            heavy_stack.len(),
            27 * single_heavy
        );
    }
}
