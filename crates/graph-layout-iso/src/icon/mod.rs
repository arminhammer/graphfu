//! Isometric icon generation: recessed compute modules, containers, hosts and catalog shapes
//! from self-contained SVG artwork.
//!
//! ```
//! use graph_layout_iso::icon::{IconOptions, generate};
//!
//! let mark = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
//!   <circle cx="5" cy="5" r="4" fill="white"/></svg>"#;
//! let svg = generate(mark, "Service", &IconOptions::default())?;
//! # Ok::<(), graph_layout_iso::icon::Error>(())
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
use std::fmt::Write as _;
use thiserror::Error;

/// Appearance of the three isometric faces.
#[derive(Clone, Copy, Debug)]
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

/// Errors encountered while wrapping artwork.
#[derive(Debug, Error)]
pub enum Error {
    /// Input is malformed XML.
    #[error("invalid SVG: {0}")]
    Xml(#[from] roxmltree::Error),
    /// Root element is outside the SVG namespace or has the wrong name.
    #[error("input must be an SVG document")]
    NotSvg,
    /// Recess would exceed the supported range.
    #[error("recess depth must be in 0..=16")]
    Depth,
    /// An icon list must contain at least one entry.
    #[error("supply at least one icon")]
    Count,
    /// The name is not a built-in catalog shape.
    #[error("unknown built-in shape '{0}' (see --list-assets)")]
    UnknownShape(String),
}

/// Generate a standalone SVG, preserving the input's viewport and artwork.
///
/// Supply a self-contained SVG document and a plain-text title for the icon.
///
/// # Errors
/// Returns an error for invalid SVG documents or unsupported recess depths.
pub fn generate(source: &str, title: &str, options: &IconOptions) -> Result<String, Error> {
    module(source, title, *options, "")
}

/// [`generate`] with every document ID prefixed by `prefix`.
fn module(source: &str, title: &str, options: IconOptions, prefix: &str) -> Result<String, Error> {
    validate(source, options)?;
    Ok(format!(
        include_str!("module.svg"),
        prefix = prefix,
        title = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
        width = 62 - 2 * options.recess_depth,
        height = 60 - 2 * options.recess_depth,
        art = STANDARD.encode(source),
        faces = faces(options, &format!("{prefix}art"))
    ))
}

fn validate(source: &str, options: IconOptions) -> Result<(), Error> {
    let depth = options.recess_depth;
    if depth > 16 {
        return Err(Error::Depth);
    }
    validate_svg(source)
}

fn validate_svg(source: &str) -> Result<(), Error> {
    let doc = parse(source)?;
    if !doc
        .root_element()
        .has_tag_name(("http://www.w3.org/2000/svg", "svg"))
    {
        return Err(Error::NotSvg);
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
        let value = u16::from(c) * percent;
        (value + 49 + (value / 100) % 2) / 100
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
    let x = 5 + depth;
    let y = 6 + depth;
    let w = 70 - 2 * depth;
    let h = 68 - 2 * depth;
    let insert = if let Some(id) = art {
        format!(r##"<use xlink:href="#{id}" x="{}" y="{}"/>"##, x + 4, y + 4)
    } else {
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
    };
    format!(
        include_str!("panel.svg"),
        matrix = matrix,
        x = x,
        y = y,
        w = w,
        h = h,
        right = x + w,
        bottom = y + h,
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
) -> Result<String, Error> {
    if let [source] = sources {
        return generate(source.as_ref(), title, options);
    }
    stack(sources, title, "", |i, source| {
        compute_cell(i, source.as_ref(), *options, "")
    })
}

fn compute_cell(
    i: usize,
    source: &str,
    options: IconOptions,
    prefix: &str,
) -> Result<String, Error> {
    validate(source, options)?;
    let id = format!("{prefix}art-{i}");
    Ok(format!(
        r#"
  <defs><image id="{id}" width="{w}" height="{h}" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/svg+xml;base64,{art}"/></defs>
  {faces}
"#,
        w = 62 - 2 * options.recess_depth,
        h = 60 - 2 * options.recess_depth,
        art = STANDARD.encode(source),
        faces = faces(options, &id)
    ))
}

/// A single entry in a heterogeneous icon stack.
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
pub fn generate_mixed_stack(icons: &[StackIcon], title: &str) -> Result<String, Error> {
    mixed_stack(icons, title, "")
}

pub(crate) fn mixed_stack(icons: &[StackIcon], title: &str, prefix: &str) -> Result<String, Error> {
    if let [icon] = icons {
        return single(icon, title, prefix);
    }
    stack(icons, title, prefix, |i, icon| mixed_cell(i, icon, prefix))
}

/// A standalone drawing of one icon.
pub(crate) fn single(icon: &StackIcon, title: &str, prefix: &str) -> Result<String, Error> {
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

fn mixed_cell(i: usize, icon: &StackIcon, prefix: &str) -> Result<String, Error> {
    match icon {
        StackIcon::Catalog(asset) => Ok(asset.body.clone()),
        StackIcon::Compute { artwork, options } => compute_cell(i, artwork, *options, prefix),
        StackIcon::Container {
            shape,
            color,
            artwork,
        } => container::contents(*shape, *color, artwork.as_deref()),
    }
}

fn stack<S>(
    sources: &[S],
    title: &str,
    prefix: &str,
    cell: impl Fn(usize, &S) -> Result<String, Error>,
) -> Result<String, Error> {
    if sources.is_empty() {
        return Err(Error::Count);
    }
    let mut cells = String::new();
    append_stacks(&mut cells, sources, false, cell)?;
    let last_group = (sources.len() - 1) / CAPACITY;
    let width = 786 + last_group * SHELF_EDGE_X;
    let top = stack_top(sources.len());
    let height = usize::from((565 - top).unsigned_abs()) + last_group * SHELF_EDGE_Y;
    Ok(scene(&cells, title, top, width, height, prefix))
}

const CAPACITY: usize = 27;
// One projected shelf edge, from the back corner to the right corner in shelf.svg.
const SHELF_EDGE_X: usize = 385;
const SHELF_EDGE_Y: usize = 223;

fn stack_top(count: usize) -> i16 {
    let layer = match count {
        0..=9 => 0,
        10..=18 => 1,
        _ => 2,
    };
    -29 - layer * LAYER_PITCH
}

fn append_stacks<S>(
    cells: &mut String,
    sources: &[S],
    on_chassis: bool,
    cell: impl Fn(usize, &S) -> Result<String, Error>,
) -> Result<(), Error> {
    for (group, members) in sources.chunks(CAPACITY).enumerate() {
        let x = group * SHELF_EDGE_X;
        let y = group * SHELF_EDGE_Y;
        let _ = writeln!(cells, r#"<g class="stack" transform="translate({x} {y})">"#);
        // Draw lower shelves and far rows first for correct occlusion.
        for (i, source) in (0_u8..).zip(members) {
            let col = i16::from(i % 3);
            let row = i16::from(i / 3 % 3);
            let layer = i16::from(i / 9);
            let x = (col - row) * 128;
            let offset = -layer * LAYER_PITCH;
            let y = (col + row) * 74 + offset;
            if i % 9 == 0 {
                if layer > 0 {
                    // Posts sit on the outer rim of the lower shelf, clear of the modules.
                    for (post_x, surface_y) in [(-249, 322), (505, 322), (128, 540)] {
                        let post_y = surface_y + offset + 12;
                        let height = LAYER_PITCH - 12;
                        let _ = write!(
                            cells,
                            r##"<path fill="#718894" d="M{post_x} {post_y}l4 2v{height}l-4-2z"/><path fill="#adc0c9" d="M{post_x} {post_y}l-4-2v{height}l4 2z"/>"##
                        );
                    }
                }
                if layer > 0 || !on_chassis {
                    let _ = write!(cells, include_str!("shelf.svg"), offset = offset);
                }
            }
            let body = cell(group * CAPACITY + usize::from(i), source)?;
            let _ = writeln!(cells, r#"<g transform="translate({x} {y})">{body}</g>"#);
        }
        cells.push_str("</g>\n");
    }
    Ok(())
}

fn scene(cells: &str, title: &str, top: i16, width: usize, height: usize, prefix: &str) -> String {
    let title = escape_title(title);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="-265 {top} {width} {height}" role="img" aria-labelledby="{prefix}title">
<title id="{prefix}title">{title}</title>
{cells}</svg>
"#
    )
}

fn escape_title(title: &str) -> String {
    title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;

    #[test]
    fn starts_a_layer_after_every_ninth_input() -> Result<(), Error> {
        for (count, last) in [
            (9, "translate(0 296)"),
            (10, "translate(0 -188)"),
            (18, "translate(0 108)"),
            (19, "translate(0 -376)"),
            (27, "translate(0 -80)"),
        ] {
            let svg = generate_stack(&vec![MARK; count], "Stack", &IconOptions::default())?;
            let doc = Document::parse(&svg)?;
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
        Ok(())
    }

    #[test]
    fn rejects_empty_lists() {
        assert!(matches!(
            generate_stack::<&str>(&[], "Stack", &IconOptions::default()),
            Err(Error::Count)
        ));
    }

    #[test]
    fn fills_side_by_side_groups_in_order() -> Result<(), Error> {
        for count in [28, 54, 55, 256] {
            let svg = generate_stack(&vec![MARK; count], "Pods", &IconOptions::default())?;
            let doc = Document::parse(&svg)?;
            let mut groups = doc
                .descendants()
                .filter(|n| n.attribute("class") == Some("stack"));
            assert_eq!(groups.clone().count(), count.div_ceil(27));
            for (group, inputs) in (0..count).collect::<Vec<_>>().chunks(27).enumerate() {
                let Some(node) = groups.next() else {
                    return Err(Error::Count);
                };
                assert_eq!(
                    node.attribute("transform"),
                    Some(format!("translate({} {})", group * 385, group * 223).as_str())
                );
                let ids: Vec<_> = node
                    .descendants()
                    .filter(|n| n.has_tag_name("image"))
                    .filter_map(|n| n.attribute("id"))
                    .collect();
                assert_eq!(
                    ids,
                    inputs
                        .iter()
                        .map(|i| format!("art-{i}"))
                        .collect::<Vec<_>>()
                );
            }
        }
        Ok(())
    }
}
