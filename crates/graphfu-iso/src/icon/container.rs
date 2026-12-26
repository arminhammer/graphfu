//! Open containers for software packages and source code.
use crate::icon::{ArtDefs, IconError, InlineSvgOpts, inline_svg_element, shade};
use std::fmt::Write as _;

/// Container shapes available on the shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "sibling crates match every variant"
)]
pub enum Container {
    /// An open package containing manuals and a gear.
    SoftwarePackage,
    /// A file box containing upright source documents.
    CodeStorage,
    /// A closed, ribbed freight container.
    Cargo,
    /// A freight container with an open door and visible contents.
    OpenCargo,
    /// A configuration binder with fanned pages.
    Configuration,
    /// Three bound library volumes.
    LibraryBundle,
}

impl Container {
    /// Every container shape, in declaration order.
    pub const ALL: [Self; 6] = [
        Self::SoftwarePackage,
        Self::CodeStorage,
        Self::Cargo,
        Self::OpenCargo,
        Self::Configuration,
        Self::LibraryBundle,
    ];

    /// Look up a shape by its kebab-case name, e.g. `software-package`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shape| shape.name() == name)
    }

    /// The shape's kebab-case name, e.g. `software-package`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SoftwarePackage => "software-package",
            Self::CodeStorage => "code-storage",
            Self::Cargo => "cargo",
            Self::OpenCargo => "open-cargo",
            Self::Configuration => "configuration",
            Self::LibraryBundle => "library-bundle",
        }
    }

    /// Default front face color from the banana and sapphire palettes.
    #[must_use]
    pub const fn default_color(self) -> [u8; 3] {
        match self {
            Self::SoftwarePackage => [249, 174, 38],
            Self::CodeStorage | Self::Configuration => [8, 111, 189],
            Self::OpenCargo => [12, 190, 241],
            Self::LibraryBundle => [170, 189, 200],
            Self::Cargo => [230, 112, 49],
        }
    }
}

/// Look up a named palette tone for any icon shape.
#[must_use]
pub fn tone(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "banana" => Container::SoftwarePackage.default_color(),
        "sapphire" => Container::CodeStorage.default_color(),
        "azure" => [0, 156, 229],
        "black" => [74, 74, 74],
        "carrot" => [230, 112, 49],
        "emeraude" => [65, 164, 163],
        "grape" => [133, 62, 241],
        "gray" => [197, 197, 197],
        "green" => [136, 206, 90],
        "lagoon" => [12, 190, 241],
        "magenta" => [251, 38, 208],
        "metal" | "metal-light" => [199, 211, 221],
        "metal-dark" => [113, 131, 148],
        "petrol" => [30, 54, 72],
        "poussin" => [227, 179, 34],
        "raspberry" => [165, 58, 62],
        "white" => [239, 239, 239],
        _ => return None,
    })
}

/// The mark on a container's front, in face units.
const fn mark(shape: Container) -> &'static str {
    match shape {
        Container::SoftwarePackage => {
            r#"<g fill="white" opacity=".48"><path fill-rule="evenodd" d="M56 13a30 30 0 1 1 0 60 30 30 0 1 1 0-60Zm-8 14v32l25-16Z"/></g>"#
        }
        Container::Cargo | Container::OpenCargo => "",
        Container::Configuration => {
            r#"<path d="M22 30h60M22 46h60M22 62h60" fill="none" stroke="white" opacity=".55" stroke-width="4"/><path d="M39 24v12m25 4v12m-30 4v12" stroke="white" stroke-width="8"/>"#
        }
        Container::LibraryBundle => {
            r#"<path d="m43 25-16 19 16 15m22-34 16 19-16 15" fill="none" stroke="white" opacity=".65" stroke-width="6"/>"#
        }
        Container::CodeStorage => {
            r#"<path d="m42 29-15 15 15 15m29-30 15 15-15 15m-9-35-11 40" fill="none" stroke="white" opacity=".45" stroke-width="5"/>"#
        }
    }
}

/// A container seen from above in a 130-unit cell: its rim, the opening of an open one, and
/// its artwork.
pub(crate) fn plan(
    shape: Container,
    color: [u8; 3],
    artwork: Option<&str>,
    prefix: &str,
) -> Result<String, IconError> {
    let scope = format!("{prefix}cplan-art");
    let artwork_markup = artwork
        .map(|art| {
            inline_svg_element(
                art,
                &InlineSvgOpts {
                    id: None,
                    xy: Some(("29", "29")),
                    width: "72",
                    height: "72",
                    aspect: None,
                    scope: &scope,
                    mark_art: false,
                },
            )
        })
        .transpose()?;
    Ok(render_plan(shape, color, artwork_markup.as_deref()))
}

pub(crate) fn plan_dedup(
    shape: Container,
    color: [u8; 3],
    artwork: Option<&str>,
    defs: &mut ArtDefs,
) -> Result<String, IconError> {
    let artwork_markup = artwork
        .map(|art| {
            let id = defs.intern_svg(art, "72", "72", None)?;
            Ok::<_, IconError>(format!(
                r##"<use x="29" y="29" width="72" height="72" xlink:href="#{id}"/>"##
            ))
        })
        .transpose()?;
    Ok(render_plan(shape, color, artwork_markup.as_deref()))
}

fn render_plan(shape: Container, color: [u8; 3], artwork_markup: Option<&str>) -> String {
    let open = matches!(
        shape,
        Container::SoftwarePackage | Container::CodeStorage | Container::OpenCargo
    );
    let mut body = format!(
        r#"<rect x="4" y="4" width="122" height="122" rx="8" fill="{}" stroke="{}" stroke-width="4"/>"#,
        shade(color, 100),
        shade(color, 68)
    );
    if open {
        write!(
            body,
            r#"<rect x="16" y="16" width="98" height="98" rx="4" fill="{}"/>"#,
            shade(color, 68)
        )
        .unwrap_or_default();
    }
    if let Some(mark_svg) = artwork_markup {
        body.push_str(mark_svg);
    } else {
        // The front's mark, laid on the lid.
        write!(
            body,
            r#"<g transform="translate(9 22)">{}</g>"#,
            mark(shape)
        )
        .unwrap_or_default();
    }
    body
}

pub(super) fn contents(
    shape: Container,
    color: [u8; 3],
    artwork: Option<&str>,
    prefix: &str,
) -> Result<String, IconError> {
    let scope = format!("{prefix}cbody-art");
    let mark = if let Some(source) = artwork {
        inline_svg_element(
            source,
            &InlineSvgOpts {
                id: None,
                xy: Some(("26", "15")),
                width: "62",
                height: "59",
                aspect: None,
                scope: &scope,
                mark_art: false,
            },
        )?
    } else {
        mark(shape).into()
    };
    Ok(render_shape(shape, color, &mark))
}

pub(super) fn contents_dedup(
    shape: Container,
    color: [u8; 3],
    artwork: Option<&str>,
    defs: &mut ArtDefs,
) -> Result<String, IconError> {
    let mark = if let Some(source) = artwork {
        let id = defs.intern_svg(source, "62", "59", None)?;
        format!(r##"<use x="26" y="15" width="62" height="59" xlink:href="#{id}"/>"##)
    } else {
        mark(shape).into()
    };
    Ok(render_shape(shape, color, &mark))
}

fn render_shape(shape: Container, color: [u8; 3], mark: &str) -> String {
    let front = shade(color, 100);
    let side = shade(color, 80);
    let inside = shade(color, 68);
    let top = shade(
        color.map(|c| c.saturating_add(255_u8.saturating_sub(c) / 3)),
        100,
    );
    match shape {
        Container::SoftwarePackage => {
            let rim = color.map(|v| v.saturating_add(255_u8.saturating_sub(v) / 2));
            format!(
                include_str!("software-package.svg"),
                front = front,
                side = side,
                inside = inside,
                rim = shade(rim, 100),
                mark = mark,
                gear = include_str!("gear.svg")
            )
        }
        Container::Configuration => format!(
            include_str!("configuration.svg"),
            front = front,
            side = side,
            mark = mark
        ),
        Container::LibraryBundle => {
            let mut volumes = String::new();
            for (x, y) in [(0, 0), (-35, 20), (-70, 40)] {
                write!(
                    volumes,
                    include_str!("library-bundle.svg"),
                    x = x,
                    y = y,
                    front = front,
                    side = side,
                    mark = if x == -70 { mark } else { "" }
                )
                .unwrap_or_default();
            }
            volumes
        }
        Container::OpenCargo => format!(
            include_str!("open-cargo.svg"),
            gear = include_str!("gear.svg"),
            top = top,
            front = front,
            side = side,
            inside = inside,
            mark = mark
        ),
        Container::Cargo => format!(
            include_str!("cargo.svg"),
            front = front,
            side = side,
            top = top,
            mark = mark
        ),
        Container::CodeStorage => format!(
            include_str!("code-storage.svg"),
            front = front,
            side = side,
            inside = inside,
            mark = mark
        ),
    }
}

/// Draw a package or code box. With multiple marks, place the boxes on shelves
/// in the same order as compute modules. An empty slice draws one stock symbol.
///
/// # Errors
/// Returns an error for invalid SVG artwork.
pub fn generate_containers<S: AsRef<str>>(
    shape: Container,
    sources: &[S],
    title: &str,
    color: [u8; 3],
) -> Result<String, IconError> {
    containers(shape, sources, title, color, "")
}

pub(crate) fn containers<S: AsRef<str>>(
    shape: Container,
    sources: &[S],
    title: &str,
    color: [u8; 3],
    prefix: &str,
) -> Result<String, IconError> {
    if sources.len() <= 1 {
        let body = contents(shape, color, sources.first().map(AsRef::as_ref), prefix)?;
        let title = super::escape_title(title);
        let viewport = if shape == Container::Cargo {
            "-16 -32 288 288"
        } else {
            "0 0 256 256"
        };
        return Ok(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="256" height="256" viewBox="{viewport}" role="img" aria-labelledby="{prefix}title"><title id="{prefix}title">{title}</title>{body}</svg>"#
        ));
    }
    super::stack(sources, title, prefix, |source, defs| {
        contents_dedup(shape, color, Some(source.as_ref()), defs)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::Document;

    #[test]
    fn stock_symbols_and_custom_shelves_are_valid_svg() {
        let mark = r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
        let mark_b = r#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="1"/></svg>"#;
        for shape in Container::ALL {
            let stock =
                generate_containers::<&str>(shape, &[], "A & B", shape.default_color()).unwrap();
            let doc = Document::parse(&stock).unwrap();
            assert_eq!(
                doc.descendants()
                    .find(|n| n.has_tag_name("title"))
                    .and_then(|n| n.text()),
                Some("A & B")
            );
            let shelf = generate_containers(shape, &[mark; 10], "Shelf", [120, 78, 201]).unwrap();
            let doc = Document::parse(&shelf).unwrap();
            assert_eq!(
                doc.descendants()
                    .filter(|n| n.parent().is_some_and(|p| p.has_tag_name("defs"))
                        && n.has_tag_name("svg"))
                    .count(),
                1
            );
            assert_eq!(
                doc.descendants().filter(|n| n.has_tag_name("use")).count(),
                10
            );
            assert_eq!(
                doc.descendants()
                    .filter(|n| n.attribute("class") == Some("shelf"))
                    .count(),
                2
            );
            let distinct =
                generate_containers(shape, &[mark, mark_b], "Distinct", [120, 78, 201]).unwrap();
            let distinct_doc = Document::parse(&distinct).unwrap();
            assert_eq!(
                distinct_doc
                    .descendants()
                    .filter(|n| n.parent().is_some_and(|p| p.has_tag_name("defs"))
                        && n.has_tag_name("svg"))
                    .count(),
                2
            );
            assert_eq!(
                distinct_doc
                    .descendants()
                    .filter(|n| n.has_tag_name("use"))
                    .count(),
                2
            );
            assert!(generate_containers(shape, &["<bad/>"], "", [0; 3]).is_err());
        }
    }
}
