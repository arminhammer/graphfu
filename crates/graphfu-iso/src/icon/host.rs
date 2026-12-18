//! Runtime hosts beneath shelves of workloads.
use crate::icon::{
    ArtDefs, CAPACITY, IconError, SHELF_EDGE_X, SHELF_EDGE_Y, StackIcon, append_stacks,
    escape_title, mixed_cell, scene, stack_top,
};
use std::fmt::Write as _;

/// A named runtime host with an explicitly assigned, ordered workload list.
#[derive(Debug)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct Host {
    /// Runtime platform, e.g. "kubernetes" or "ecs".
    pub kind: String,
    /// Machine or node name displayed on the chassis.
    pub name: String,
    /// Placed bottom-up in sections of 27 on this host.
    pub icons: Vec<StackIcon>,
}

/// Render a continuous chassis for each host, including hosts with no workloads.
///
/// # Errors
/// Returns an error for an empty host list or invalid workload artwork or options.
pub fn generate_hosts(hosts: &[Host], title: &str) -> Result<String, IconError> {
    hosts_svg(hosts, title, "")
}

pub(crate) fn hosts_svg(hosts: &[Host], title: &str, prefix: &str) -> Result<String, IconError> {
    if hosts.is_empty() {
        return Err(IconError::count());
    }
    let mut defs = ArtDefs::new(prefix);
    let mut cells = String::new();
    let (mut x, mut y) = (0_usize, 0_usize);
    let (mut width, mut height_below_origin) = (0_usize, 0_usize);
    let mut top = 91;
    for host in hosts {
        let sections = host.icons.len().div_ceil(CAPACITY).max(1);
        let run = sections.saturating_mul(SHELF_EDGE_X);
        let rise = sections.saturating_mul(SHELF_EDGE_Y);
        let host_top = if host.icons.is_empty() {
            91
        } else {
            stack_top(host.icons.len())
        };
        top = top.min(host_top.saturating_add(i16::try_from(y).unwrap_or(i16::MAX)));
        writeln!(cells, r#"<g class="host" transform="translate({x} {y})">"#).unwrap_or_default();
        write_chassis(&mut cells, host, run, rise);
        append_stacks(&mut cells, &host.icons, true, |icon| {
            mixed_cell(icon, &mut defs)
        })?;
        cells.push_str("</g>\n");
        width = x.saturating_add(run).saturating_add(401);
        height_below_origin = y.saturating_add(rise).saturating_add(434);
        // Separate machines along the same 5 → 6 axis as their shelf sections.
        x = x.saturating_add(run.saturating_add(72));
        y = y.saturating_add(rise.saturating_add(42));
    }
    Ok(scene(
        &defs.write_defs(),
        &cells,
        title,
        top,
        width,
        height_below_origin.saturating_add_signed(isize::from(top).saturating_neg()),
        prefix,
    ))
}

/// How a runtime platform is drawn.
///
/// Display name, accent color and badge markup (centered on the origin, about 36 units across,
/// drawn with the accent as `stroke` and `color`) for a runtime platform such as `kubernetes`
/// or `ecs`; other names are shown as they are with a generic badge.
#[must_use]
pub fn platform(kind: &str) -> (&str, &'static str, &'static str) {
    match kind.to_ascii_lowercase().as_str() {
        "kubernetes" => (
            "Kubernetes",
            "#72b3ff",
            r#"<circle r="13" stroke-width="3"/><path d="M0-18v36m-16-27 32 18m-32 0 32-18" stroke-width="3"/><circle r="4" fill="currentColor"/>"#,
        ),
        "ecs" => (
            "ECS",
            "#ffb05b",
            r#"<path d="m0-17 15 8v18L0 18l-15-9V-9Zm-15 8L0 0l15-9M0 0v18" stroke-width="3"/>"#,
        ),
        _ => (
            kind,
            "#86d5ca",
            r#"<rect x="-15" y="-11" width="30" height="22" rx="3" stroke-width="3"/>"#,
        ),
    }
}

fn write_chassis(cells: &mut String, host: &Host, run: usize, rise: usize) {
    let (platform, accent, badge) = platform(&host.kind);
    let platform = escape_title(platform);
    let name = escape_title(&host.name);
    // Keep long names inside the faceplate while retaining the full accessible title.
    let name_size = 470_usize
        .checked_div(host.name.chars().count().max(1))
        .unwrap_or(0)
        .clamp(8, 30);
    writeln!(
        cells,
        include_str!("chassis.svg"),
        run = run,
        rise = rise,
        platform = platform,
        name = name,
        accent = accent,
        badge = badge,
        name_size = name_size
    )
    .unwrap_or_default();
}
