//! SVG dialect detection, `usvg` scene flattening, and semantic/heuristic extraction.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use roxmltree::{Document, Node as XmlNode};
use usvg::{Options, Tree};

use crate::analyzer::error::AnalyzeError;
use crate::analyzer::geometry::{
    Point, Rect, collapse_hops_with_spans, flatten_path, polyline_length,
};
use crate::analyzer::{AnalysisMode, SvgDialect};

struct FontEnv {
    resolver: usvg::FontdbResolver,
    default_family: String,
}

static SYSTEM_FONT_ENV: OnceLock<FontEnv> = OnceLock::new();

fn family_resolves(db: &usvg::fontdb::Database, family: usvg::fontdb::Family<'_>) -> bool {
    db.query(&usvg::fontdb::Query {
        families: &[family],
        weight: usvg::fontdb::Weight(400),
        stretch: usvg::fontdb::Stretch::Normal,
        style: usvg::fontdb::Style::Normal,
    })
    .is_some()
}

fn first_available_family(db: &usvg::fontdb::Database, preferred: &[&str]) -> Option<String> {
    for &name in preferred {
        if family_resolves(db, usvg::fontdb::Family::Name(name)) {
            return Some(name.to_owned());
        }
    }
    db.faces()
        .find_map(|face| face.families.first().map(|(name, _)| name.clone()))
}

fn font_env() -> &'static FontEnv {
    SYSTEM_FONT_ENV.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();

        let serif_fallback = first_available_family(
            &db,
            &[
                "Liberation Serif",
                "DejaVu Serif",
                "Noto Serif",
                "FreeSerif",
                "Times",
                "Georgia",
                "Liberation Sans",
                "DejaVu Sans",
                "Noto Sans",
            ],
        );
        let sans_fallback = first_available_family(
            &db,
            &[
                "Liberation Sans",
                "DejaVu Sans",
                "Noto Sans",
                "Adwaita Sans",
                "Cantarell",
                "Inter",
                "Ubuntu",
                "Roboto",
                "Helvetica",
                "FreeSans",
            ],
        );
        let mono_fallback = first_available_family(
            &db,
            &[
                "Liberation Mono",
                "DejaVu Sans Mono",
                "Noto Sans Mono",
                "Adwaita Mono",
                "Source Code Pro",
                "Fira Code",
                "JetBrains Mono",
                "FreeMono",
            ],
        );

        if !family_resolves(&db, usvg::fontdb::Family::Serif)
            && let Some(family) = serif_fallback.as_deref()
        {
            db.set_serif_family(family);
        }
        if !family_resolves(&db, usvg::fontdb::Family::SansSerif)
            && let Some(family) = sans_fallback.as_deref()
        {
            db.set_sans_serif_family(family);
        }
        if !family_resolves(&db, usvg::fontdb::Family::Monospace)
            && let Some(family) = mono_fallback.as_deref()
        {
            db.set_monospace_family(family);
        }
        if !family_resolves(&db, usvg::fontdb::Family::Cursive)
            && let Some(family) = sans_fallback.as_deref().or(serif_fallback.as_deref())
        {
            db.set_cursive_family(family);
        }
        if !family_resolves(&db, usvg::fontdb::Family::Fantasy)
            && let Some(family) = sans_fallback.as_deref().or(serif_fallback.as_deref())
        {
            db.set_fantasy_family(family);
        }

        let default_family = sans_fallback
            .or(serif_fallback)
            .unwrap_or_else(|| "sans-serif".to_owned());

        FontEnv {
            resolver: usvg::FontdbResolver::new(move || db),
            default_family,
        }
    })
}

/// Extracted graph node or container bounding box.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ExtractedNode {
    /// Index in `ExtractedScene::nodes`.
    pub id: usize,
    /// Optional semantic key (D2 path, Graphviz node title, or Mermaid ID).
    pub key: Option<String>,
    /// World-space axis-aligned bounding box.
    pub bbox: Rect,
    /// Closed painted contour of a semantic shape when available.
    pub outline: Vec<Point>,
    /// Whether this box acts as a container enclosing child nodes.
    pub is_container: bool,
    /// Parent container index, if nested inside a container.
    pub parent: Option<usize>,
}

/// Extracted routed graph edge polyline.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ExtractedEdge {
    /// World-space polyline vertices along the edge curve (ordered source -> target).
    pub points: Vec<Point>,
    /// Resolved source node/container index, if known.
    pub source_node: Option<usize>,
    /// Resolved target node/container index, if known.
    pub target_node: Option<usize>,
    /// Whether this edge carries a directional semantics (`->`, `<-`, or single arrowhead).
    pub is_directed: bool,
    /// Whether the SVG edge element carries a `mask=` cutout (as emitted by D2 around labels).
    pub has_edge_mask: bool,
    /// World-space centres of "line hop" bumps collapsed out of [`Self::points`] (the polyline
    /// already follows the straight baseline through each hop).
    pub hops: Vec<Point>,
    /// Baseline `(start, end)` spans of collapsed hops so wide arches cover all interior tracks.
    pub hop_spans: Vec<(Point, Point)>,
}

/// Deduplicated world-space text label bounding box.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ExtractedLabel {
    /// World-space label bounding box.
    pub bbox: Rect,
    /// Optional index into `ExtractedScene::edges` if associated with an edge.
    pub owner_edge: Option<usize>,
    /// Optional index into `ExtractedScene::nodes` if associated with a shape or container.
    pub owner_node: Option<usize>,
    /// Whether the label has an opaque halo (`paint-order` stroke) or pill rectangle backdrop.
    pub has_backdrop: bool,
}

/// Unified extracted graph representation ready for geometric scoring.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ExtractedScene {
    /// Detected origin dialect of the SVG.
    pub dialect: SvgDialect,
    /// Extraction mode actually executed (`Auto` or `Generic`).
    pub mode_used: AnalysisMode,
    /// Canvas width in SVG user units.
    pub canvas_width: f64,
    /// Canvas height in SVG user units.
    pub canvas_height: f64,
    /// Extracted nodes and containers.
    pub nodes: Vec<ExtractedNode>,
    /// Extracted routed edges.
    pub edges: Vec<ExtractedEdge>,
    /// Deduplicated text labels.
    pub labels: Vec<ExtractedLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SemanticTag {
    Shape {
        key: String,
    },
    Container {
        key: String,
    },
    Edge {
        key: String,
        src_key: Option<String>,
        dst_key: Option<String>,
        is_directed: bool,
        reversed: bool,
    },
    Label {
        owner_edge_key: Option<String>,
    },
}

#[derive(Debug, Clone)]
struct FlatSubpath {
    points: Vec<Point>,
    closed: bool,
    bbox: Rect,
    has_stroke: bool,
    fill_alpha: f32,
    has_mask: bool,
    tag: Option<SemanticTag>,
}

#[derive(Debug, Clone)]
struct FlatText {
    bbox: Rect,
    has_halo: bool,
    tag: Option<SemanticTag>,
}

/// Detect the originating SVG dialect from XML attributes, comments, and CSS classes.
#[must_use]
pub fn detect_dialect(doc: &Document<'_>, raw_svg: &str) -> SvgDialect {
    let root = doc.root_element();
    if root.attribute("data-layout-engine").is_some() {
        return SvgDialect::Graphfu;
    }
    if root.attribute("data-d2-version").is_some() {
        return SvgDialect::D2;
    }

    let mut has_d2_svg = false;
    let mut has_d2_conn = false;
    let mut has_gv_graph = raw_svg.contains("Generated by graphviz");
    let mut has_gv_node = false;
    let mut has_gv_edge = false;
    let mut has_mermaid = false;

    for node in doc.descendants() {
        let Some(cls) = node.attribute("class") else {
            continue;
        };
        for tok in cls.split_whitespace() {
            match tok {
                "d2-svg" => has_d2_svg = true,
                "connection" => has_d2_conn = true,
                "graph" => has_gv_graph = true,
                "node" => has_gv_node = true,
                "edge" => has_gv_edge = true,
                "edgePath" | "edgePaths" | "flowchart-link" | "edgeLabel" => has_mermaid = true,
                _ => {}
            }
        }
    }

    if has_d2_svg || has_d2_conn {
        SvgDialect::D2
    } else if has_gv_graph && (has_gv_node || has_gv_edge) {
        SvgDialect::Graphviz
    } else if has_mermaid {
        SvgDialect::Mermaid
    } else {
        SvgDialect::Generic
    }
}

fn decode_d2_class(cls: &str) -> Option<String> {
    let first = cls.split_whitespace().next()?;
    if first.is_empty()
        || first == "shape"
        || first == "connection"
        || first == "md"
        || first.starts_with("d2-")
        || first.starts_with("fill-")
        || first.starts_with("stroke-")
        || first.starts_with("text")
        || first.ends_with("-overlay")
    {
        return None;
    }
    let bytes = BASE64_STANDARD.decode(first).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded.is_empty() || decoded.chars().any(char::is_control) {
        return None;
    }
    Some(decoded)
}

fn unescape_d2_ops(raw: &str) -> String {
    raw.replace("-&gt;", "->")
        .replace("&lt;-&gt;", "<->")
        .replace("&lt;-", "<-")
}

fn parse_d2_edge_keys(decoded: &str) -> Option<(String, String, bool, bool)> {
    let normalized = unescape_d2_ops(decoded);
    let open_paren = normalized.find('(')?;
    let close_paren = normalized.rfind(')')?;
    if close_paren <= open_paren {
        return None;
    }
    let prefix = normalized.get(..open_paren)?.trim_end_matches('.');
    let inner = normalized.get(open_paren.saturating_add(1)..close_paren)?;

    let op = ["<->", "->", "<-", "--"]
        .into_iter()
        .find(|op| inner.contains(op))?;
    let (lhs, rhs) = inner.split_once(op)?;
    let qual = |part: &str| {
        let p = part.trim();
        if prefix.is_empty() {
            p.to_owned()
        } else {
            format!("{prefix}.{p}")
        }
    };
    match op {
        "->" => Some((qual(lhs), qual(rhs), true, false)),
        "<-" => Some((qual(rhs), qual(lhs), true, true)),
        "<->" | "--" => Some((qual(lhs), qual(rhs), false, false)),
        _ => None,
    }
}

fn parse_graphviz_edge_keys(title: &str) -> (Option<String>, Option<String>, bool) {
    let (op, is_directed) = if title.contains("->") {
        ("->", true)
    } else if title.contains("--") {
        ("--", false)
    } else {
        return (None, None, false);
    };
    let Some((lhs, rhs)) = title.split_once(op) else {
        return (None, None, is_directed);
    };
    let clean = |s: &str| s.split(':').next().unwrap_or(s).trim().to_owned();
    (Some(clean(lhs)), Some(clean(rhs)), is_directed)
}

fn has_class_token(node: XmlNode<'_, '_>, token: &str) -> bool {
    node.attribute("class")
        .is_some_and(|cls| cls.split_whitespace().any(|t| t == token))
}

fn child_title_text(node: XmlNode<'_, '_>) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == "title")
        .and_then(|t| t.text())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn classify_xml_node(
    node: XmlNode<'_, '_>,
    dialect: SvgDialect,
    synth_counter: usize,
) -> Option<SemanticTag> {
    match dialect {
        SvgDialect::D2 => {
            if node.tag_name().name() != "g" {
                return None;
            }
            let cls = node.attribute("class")?;
            let decoded = decode_d2_class(cls)?;
            if let Some((src, dst, is_directed, reversed)) = parse_d2_edge_keys(&decoded) {
                return Some(SemanticTag::Edge {
                    key: unescape_d2_ops(&decoded),
                    src_key: Some(src),
                    dst_key: Some(dst),
                    is_directed,
                    reversed,
                });
            }
            let has_shape_child = node.children().any(|c| {
                c.is_element() && c.tag_name().name() == "g" && has_class_token(c, "shape")
            });
            if has_shape_child {
                return Some(SemanticTag::Shape { key: decoded });
            }
            None
        }
        SvgDialect::Graphviz => {
            if node.tag_name().name() != "g" {
                return None;
            }
            if has_class_token(node, "node") {
                let key =
                    child_title_text(node).unwrap_or_else(|| format!("gv_node_{synth_counter}"));
                Some(SemanticTag::Shape { key })
            } else if has_class_token(node, "cluster") {
                let key =
                    child_title_text(node).unwrap_or_else(|| format!("gv_cluster_{synth_counter}"));
                Some(SemanticTag::Container { key })
            } else if has_class_token(node, "edge") {
                let key =
                    child_title_text(node).unwrap_or_else(|| format!("gv_edge_{synth_counter}"));
                let (src_key, dst_key, is_directed) = parse_graphviz_edge_keys(&key);
                Some(SemanticTag::Edge {
                    key,
                    src_key,
                    dst_key,
                    is_directed,
                    reversed: false,
                })
            } else {
                None
            }
        }
        SvgDialect::Mermaid => {
            let key = node
                .attribute("id")
                .map_or_else(|| format!("mm_{synth_counter}"), str::to_owned);
            if has_class_token(node, "cluster") {
                Some(SemanticTag::Container { key })
            } else if has_class_token(node, "node") {
                Some(SemanticTag::Shape { key })
            } else if has_class_token(node, "edgePath") || has_class_token(node, "flowchart-link") {
                Some(SemanticTag::Edge {
                    key,
                    src_key: None,
                    dst_key: None,
                    is_directed: true,
                    reversed: false,
                })
            } else if has_class_token(node, "edgeLabel") {
                Some(SemanticTag::Label {
                    owner_edge_key: None,
                })
            } else {
                None
            }
        }
        SvgDialect::Graphfu => {
            if node.tag_name().name() != "g" {
                return None;
            }
            if let Some(key) = node.attribute("data-container-id") {
                return Some(SemanticTag::Container {
                    key: key.to_owned(),
                });
            }
            if let Some(key) = node.attribute("data-node-id") {
                return Some(SemanticTag::Shape {
                    key: key.to_owned(),
                });
            }
            if let Some(key) = node.attribute("data-edge-id") {
                let src_key = node.attribute("data-edge-src").map(str::to_owned);
                let dst_key = node.attribute("data-edge-dst").map(str::to_owned);
                let is_directed = node
                    .attribute("data-edge-directed")
                    .is_some_and(|v| v == "true");
                return Some(SemanticTag::Edge {
                    key: key.to_owned(),
                    src_key,
                    dst_key,
                    is_directed,
                    reversed: false,
                });
            }
            node.attribute("data-label-owner-edge")
                .map(|owner| SemanticTag::Label {
                    owner_edge_key: Some(owner.to_owned()),
                })
        }
        SvgDialect::Generic => None,
    }
}

fn id_insert_offset(svg: &str, node: XmlNode<'_, '_>) -> Option<usize> {
    let range = node.range();
    let slice = svg.get(range.clone())?;
    let first = slice.as_bytes().first().copied()?;
    if first != b'<' {
        return None;
    }
    let rel = slice
        .get(1..)?
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')?;
    Some(range.start.saturating_add(1).saturating_add(rel))
}

fn element_has_halo(node: XmlNode<'_, '_>) -> bool {
    let direct = node
        .attribute("paint-order")
        .is_some_and(|v| v.contains("stroke"))
        && node
            .attribute("stroke")
            .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
    let in_style = node.attribute("style").is_some_and(|st| {
        st.contains("paint-order") && st.contains("stroke") && !st.contains("stroke:none")
    });
    direct || in_style
}

fn has_ancestor_halo(node: XmlNode<'_, '_>) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if n.is_element() && element_has_halo(n) {
            return true;
        }
        cur = n.parent();
    }
    false
}

struct PreparedSvg {
    xml: String,
    tag_map: BTreeMap<String, SemanticTag>,
    masked_ids: BTreeSet<String>,
    halo_ids: BTreeSet<String>,
}

fn prepare_tagged_svg(
    svg: &str,
    doc: &Document<'_>,
    dialect: SvgDialect,
    use_semantic: bool,
) -> PreparedSvg {
    let mut tag_map = BTreeMap::new();
    let mut masked_ids = BTreeSet::new();
    let mut halo_ids = BTreeSet::new();
    let mut insertions: Vec<(usize, String)> = Vec::new();
    let mut counter = 0_usize;

    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let sem_tag = if use_semantic {
            classify_xml_node(node, dialect, counter)
        } else {
            None
        };
        let is_masked = node
            .attribute("mask")
            .is_some_and(|m| !m.is_empty() && !m.eq_ignore_ascii_case("none"));
        let is_halo = node.tag_name().name() == "text" && has_ancestor_halo(node);

        if sem_tag.is_none() && !is_masked && !is_halo {
            continue;
        }
        counter = counter.saturating_add(1);
        let id_str = if let Some(existing) = node.attribute("id").filter(|id| !id.is_empty()) {
            existing.to_owned()
        } else if let Some(offset) = id_insert_offset(svg, node) {
            let synthetic_id = format!("__gl_t{counter}");
            insertions.push((offset, format!(" id=\"{synthetic_id}\"")));
            synthetic_id
        } else {
            continue;
        };

        if let Some(tag) = sem_tag {
            tag_map.insert(id_str.clone(), tag);
        }
        if is_masked {
            masked_ids.insert(id_str.clone());
        }
        if is_halo {
            halo_ids.insert(id_str);
        }
    }

    if insertions.is_empty() {
        return PreparedSvg {
            xml: svg.to_owned(),
            tag_map,
            masked_ids,
            halo_ids,
        };
    }

    insertions.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut xml = svg.to_owned();
    for (offset, attr) in insertions {
        if offset <= xml.len() && xml.is_char_boundary(offset) {
            xml.insert_str(offset, &attr);
        }
    }
    PreparedSvg {
        xml,
        tag_map,
        masked_ids,
        halo_ids,
    }
}

struct WalkEnv<'a> {
    tag_map: &'a BTreeMap<String, SemanticTag>,
    masked_ids: &'a BTreeSet<String>,
    halo_ids: &'a BTreeSet<String>,
}

fn collect_flat_scene(
    node: &usvg::Node,
    env: &WalkEnv<'_>,
    inherited_tag: Option<&SemanticTag>,
    inherited_mask: bool,
    inherited_opacity: f32,
    subpaths: &mut Vec<FlatSubpath>,
    texts: &mut Vec<FlatText>,
) {
    match node {
        usvg::Node::Group(group) => {
            let gid = group.id();
            let next_tag = if gid.is_empty() {
                inherited_tag
            } else {
                env.tag_map.get(gid).or(inherited_tag)
            };
            let next_mask = inherited_mask
                || group.mask().is_some()
                || (!gid.is_empty() && env.masked_ids.contains(gid));
            let next_opacity = inherited_opacity * group.opacity().get();
            for child in group.children() {
                collect_flat_scene(
                    child,
                    env,
                    next_tag,
                    next_mask,
                    next_opacity,
                    subpaths,
                    texts,
                );
            }
        }
        usvg::Node::Path(path) => {
            if !path.is_visible() {
                return;
            }
            let has_fill = path.fill().is_some();
            let has_stroke = path.stroke().is_some();
            if !has_fill && !has_stroke {
                return;
            }
            let fill_alpha = path
                .fill()
                .map_or(0.0, |f| f.opacity().get() * inherited_opacity);
            let pid = path.id();
            let tag = if pid.is_empty() {
                inherited_tag.cloned()
            } else {
                env.tag_map
                    .get(pid)
                    .cloned()
                    .or_else(|| inherited_tag.cloned())
            };
            let has_mask = inherited_mask || (!pid.is_empty() && env.masked_ids.contains(pid));
            for sp in flatten_path(path.data(), path.abs_transform()) {
                subpaths.push(FlatSubpath {
                    points: sp.points,
                    closed: sp.closed,
                    bbox: sp.bbox,
                    has_stroke,
                    fill_alpha,
                    has_mask,
                    tag: tag.clone(),
                });
            }
        }
        usvg::Node::Text(text) => {
            let r = text.abs_bounding_box();
            let bbox = Rect::new(
                f64::from(r.left()),
                f64::from(r.top()),
                f64::from(r.right()),
                f64::from(r.bottom()),
            );
            if bbox.width() > 0.5 && bbox.height() > 0.5 {
                let tid = text.id();
                let tag = if tid.is_empty() {
                    inherited_tag.cloned()
                } else {
                    env.tag_map
                        .get(tid)
                        .cloned()
                        .or_else(|| inherited_tag.cloned())
                };
                let has_halo = !tid.is_empty() && env.halo_ids.contains(tid);
                texts.push(FlatText {
                    bbox,
                    has_halo,
                    tag,
                });
            }
        }
        usvg::Node::Image(_) => {}
    }
}

fn is_canvas_background(sp: &FlatSubpath, cw: f64, ch: f64) -> bool {
    let w_ratio = sp.bbox.width() / cw.max(1.0);
    let h_ratio = sp.bbox.height() / ch.max(1.0);
    (!sp.has_stroke && w_ratio >= 0.90 && h_ratio >= 0.90) || (w_ratio >= 0.97 && h_ratio >= 0.97)
}

fn is_shadow_fill_only(sp: &FlatSubpath) -> bool {
    !sp.has_stroke && sp.fill_alpha <= 0.25
}

fn assign_container_parents(nodes: &mut [ExtractedNode]) {
    let areas: Vec<f64> = nodes.iter().map(|n| n.bbox.area()).collect();
    for i in 0..nodes.len() {
        let Some(child_bbox) = nodes.get(i).map(|n| n.bbox) else {
            continue;
        };
        let child_area = areas.get(i).copied().unwrap_or(0.0);
        let mut best_parent: Option<(usize, f64)> = None;
        for (p_idx, p) in nodes.iter().enumerate() {
            if p_idx == i || !p.is_container {
                continue;
            }
            let p_area = areas.get(p_idx).copied().unwrap_or(0.0);
            if child_area < 0.995 * p_area
                && p.bbox.contains_fraction(child_bbox) >= 0.90
                && best_parent.is_none_or(|(_, best_a)| p_area < best_a)
            {
                best_parent = Some((p_idx, p_area));
            }
        }
        if let Some(node) = nodes.get_mut(i) {
            node.parent = best_parent.map(|(p_idx, _)| p_idx);
        }
    }
}

fn link_key_prefix_parents(nodes: &mut [ExtractedNode], key_to_idx: &BTreeMap<String, usize>) {
    for i in 0..nodes.len() {
        let Some((cur_parent, key_opt, bbox)) =
            nodes.get(i).map(|n| (n.parent, n.key.clone(), n.bbox))
        else {
            continue;
        };
        if cur_parent.is_some() {
            continue;
        }
        let Some(key) = key_opt else {
            continue;
        };
        let mut cursor = key.as_str();
        while let Some((prefix, _)) = cursor.rsplit_once('.') {
            if let Some(&p_idx) = key_to_idx.get(prefix)
                && p_idx != i
                && let Some(p_node) = nodes.get(p_idx)
                && p_node.is_container
                && p_node.bbox.contains_fraction(bbox) >= 0.85
            {
                if let Some(node) = nodes.get_mut(i) {
                    node.parent = Some(p_idx);
                }
                break;
            }
            cursor = prefix;
        }
    }
}

fn snap_endpoint(pt: Point, nodes: &[ExtractedNode], snap_tol: f64) -> Option<usize> {
    let mut best_leaf: Option<(usize, f64)> = None;
    let mut best_container: Option<(usize, f64)> = None;
    for node in nodes {
        let d = node.bbox.distance_to_point(pt);
        if d > snap_tol {
            continue;
        }
        if node.is_container {
            if best_container.is_none_or(|(_, bd)| d < bd) {
                best_container = Some((node.id, d));
            }
        } else if best_leaf.is_none_or(|(_, bd)| d < bd) {
            best_leaf = Some((node.id, d));
        }
    }
    best_leaf.or(best_container).map(|(idx, _)| idx)
}

fn deduplicate_labels(
    texts: &[FlatText],
    subpaths: &[FlatSubpath],
    nodes: &[ExtractedNode],
    edge_key_to_idx: &BTreeMap<String, usize>,
    node_key_to_idx: &BTreeMap<String, usize>,
) -> Vec<ExtractedLabel> {
    let mut kept: Vec<(Rect, Option<usize>, Option<usize>, bool)> = Vec::new();
    for t in texts {
        let mut owner_edge = None;
        let mut owner_node = None;
        match &t.tag {
            Some(
                SemanticTag::Edge { key, .. }
                | SemanticTag::Label {
                    owner_edge_key: Some(key),
                },
            ) => {
                owner_edge = edge_key_to_idx.get(key).copied();
            }
            Some(SemanticTag::Shape { key } | SemanticTag::Container { key }) => {
                owner_node = node_key_to_idx.get(key).copied();
            }
            Some(SemanticTag::Label {
                owner_edge_key: None,
            })
            | None => {}
        }

        if owner_edge.is_none() && owner_node.is_none() && node_key_to_idx.is_empty() {
            owner_node = nodes
                .iter()
                .filter(|n| !n.is_container && n.bbox.contains_fraction(t.bbox) >= 0.85)
                .min_by(|a, b| a.bbox.area().total_cmp(&b.bbox.area()))
                .map(|n| n.id);
        }

        let has_pill = !t.has_halo
            && subpaths.iter().any(|sp| {
                sp.closed
                    && sp.fill_alpha > 0.7
                    && sp.bbox.width() <= 240.0
                    && sp.bbox.height() <= 60.0
                    && sp.bbox.contains_fraction(t.bbox) >= 0.70
                    && !nodes.iter().any(|n| n.bbox.iou(sp.bbox) >= 0.75)
            });
        let has_backdrop = t.has_halo || has_pill;

        if let Some(existing) = kept.iter_mut().find(|(r, _, _, _)| {
            if r.iou(t.bbox) >= 0.65 {
                return true;
            }
            let dist = r.center().distance(t.bbox.center());
            let w_ratio = r.width().max(t.bbox.width()) / r.width().min(t.bbox.width()).max(1.0);
            let h_ratio =
                r.height().max(t.bbox.height()) / r.height().min(t.bbox.height()).max(1.0);
            dist <= 3.5 && w_ratio <= 1.25 && h_ratio <= 1.25
        }) {
            if existing.1.is_none() {
                existing.1 = owner_edge;
            }
            if existing.2.is_none() {
                existing.2 = owner_node;
            }
            existing.3 |= has_backdrop;
        } else {
            kept.push((t.bbox, owner_edge, owner_node, has_backdrop));
        }
    }

    kept.into_iter()
        .map(
            |(bbox, owner_edge, owner_node, has_backdrop)| ExtractedLabel {
                bbox,
                owner_edge,
                owner_node,
                has_backdrop,
            },
        )
        .collect()
}

fn resolve_key(key: &str, key_to_idx: &BTreeMap<String, usize>) -> Option<usize> {
    if let Some(&idx) = key_to_idx.get(key) {
        return Some(idx);
    }
    if let Some((parent, _)) = key.rsplit_once('.')
        && let Some(&idx) = key_to_idx.get(parent)
    {
        return Some(idx);
    }
    None
}

struct EdgeSubpathGroup<'a> {
    src_key: Option<String>,
    dst_key: Option<String>,
    is_directed: bool,
    reversed: bool,
    subpaths: Vec<&'a FlatSubpath>,
}

fn semantic_contours(subpaths: &[FlatSubpath], cw: f64, ch: f64) -> BTreeMap<&str, Vec<Point>> {
    let mut contours: BTreeMap<&str, &FlatSubpath> = BTreeMap::new();
    for sp in subpaths {
        if let Some(SemanticTag::Shape { key }) = &sp.tag
            && sp.closed
            && !is_canvas_background(sp, cw, ch)
            && !is_shadow_fill_only(sp)
            && contours
                .get(key.as_str())
                .is_none_or(|old| old.bbox.area() < sp.bbox.area())
        {
            contours.insert(key, sp);
        }
    }
    contours
        .into_iter()
        .map(|(key, sp)| (key, sp.points.clone()))
        .collect()
}

fn extract_semantic(
    dialect: SvgDialect,
    cw: f64,
    ch: f64,
    subpaths: &[FlatSubpath],
    texts: &[FlatText],
) -> ExtractedScene {
    let mut contours = semantic_contours(subpaths, cw, ch);
    let mut shape_boxes: BTreeMap<String, (Rect, bool)> = BTreeMap::new();
    let mut edge_groups: BTreeMap<String, EdgeSubpathGroup<'_>> = BTreeMap::new();

    for sp in subpaths {
        if is_canvas_background(sp, cw, ch) || is_shadow_fill_only(sp) {
            continue;
        }
        match &sp.tag {
            Some(SemanticTag::Shape { key }) => {
                shape_boxes
                    .entry(key.clone())
                    .and_modify(|(r, _)| *r = r.union(sp.bbox))
                    .or_insert((sp.bbox, false));
            }
            Some(SemanticTag::Container { key }) => {
                shape_boxes
                    .entry(key.clone())
                    .and_modify(|(r, c)| {
                        *r = r.union(sp.bbox);
                        *c = true;
                    })
                    .or_insert((sp.bbox, true));
            }
            Some(SemanticTag::Edge {
                key,
                src_key,
                dst_key,
                is_directed,
                reversed,
            }) => {
                edge_groups
                    .entry(key.clone())
                    .and_modify(|group| group.subpaths.push(sp))
                    .or_insert_with(|| EdgeSubpathGroup {
                        src_key: src_key.clone(),
                        dst_key: dst_key.clone(),
                        is_directed: *is_directed,
                        reversed: *reversed,
                        subpaths: vec![sp],
                    });
            }
            Some(SemanticTag::Label { .. }) | None => {}
        }
    }

    let keys: Vec<String> = shape_boxes.keys().cloned().collect();
    let mut nodes: Vec<ExtractedNode> = Vec::with_capacity(shape_boxes.len());
    let mut key_to_idx: BTreeMap<String, usize> = BTreeMap::new();

    for (idx, (key, (bbox, explicit_container))) in shape_boxes.iter().enumerate() {
        let is_prefix_container = dialect == SvgDialect::D2
            && keys
                .iter()
                .any(|other| other != key && other.starts_with(&format!("{key}.")));
        key_to_idx.insert(key.clone(), idx);
        nodes.push(ExtractedNode {
            id: idx,
            key: Some(key.clone()),
            bbox: *bbox,
            outline: contours.remove(key.as_str()).unwrap_or_default(),
            is_container: *explicit_container || is_prefix_container,
            parent: None,
        });
    }

    // Also infer containment if an outer semantic shape strictly encloses >=2 inner shapes.
    let node_snapshot: Vec<Rect> = nodes.iter().map(|n| n.bbox).collect();
    for (i, node) in nodes.iter_mut().enumerate() {
        if node.is_container {
            continue;
        }
        let enclosed = node_snapshot
            .iter()
            .enumerate()
            .filter(|&(j, inner)| {
                j != i
                    && inner.area() <= 0.85 * node.bbox.area()
                    && node.bbox.contains_fraction(*inner) >= 0.90
            })
            .count();
        if enclosed >= 2 {
            node.is_container = true;
        }
    }
    assign_container_parents(&mut nodes);
    link_key_prefix_parents(&mut nodes, &key_to_idx);

    let snap_tol = (0.04 * cw.min(ch)).clamp(20.0, 56.0);
    let mut edges = Vec::with_capacity(edge_groups.len());
    let mut edge_key_to_idx = BTreeMap::new();
    for (key, group) in edge_groups {
        let best_open = group
            .subpaths
            .iter()
            .copied()
            .filter(|sp| !sp.closed && sp.has_stroke)
            .max_by(|a, b| polyline_length(&a.points).total_cmp(&polyline_length(&b.points)));
        let best_any = best_open.or_else(|| {
            group
                .subpaths
                .iter()
                .copied()
                .filter(|sp| sp.has_stroke)
                .max_by(|a, b| polyline_length(&a.points).total_cmp(&polyline_length(&b.points)))
        });
        let Some(chosen) = best_any else {
            continue;
        };
        if polyline_length(&chosen.points) < 6.0 {
            continue;
        }
        let (mut points, hops, hop_spans) = collapse_hops_with_spans(&chosen.points);
        if group.reversed {
            points.reverse();
        }
        let source_node = group
            .src_key
            .as_deref()
            .and_then(|k| resolve_key(k, &key_to_idx))
            .or_else(|| {
                points
                    .first()
                    .and_then(|p| snap_endpoint(*p, &nodes, snap_tol))
            });
        let target_node = group
            .dst_key
            .as_deref()
            .and_then(|k| resolve_key(k, &key_to_idx))
            .or_else(|| {
                points
                    .last()
                    .and_then(|p| snap_endpoint(*p, &nodes, snap_tol))
            });
        let edge_idx = edges.len();
        edge_key_to_idx.insert(key, edge_idx);
        edges.push(ExtractedEdge {
            points,
            source_node,
            target_node,
            is_directed: group.is_directed,
            has_edge_mask: chosen.has_mask,
            hops,
            hop_spans,
        });
    }

    let labels = deduplicate_labels(texts, subpaths, &nodes, &edge_key_to_idx, &key_to_idx);
    ExtractedScene {
        dialect,
        mode_used: AnalysisMode::Auto,
        canvas_width: cw,
        canvas_height: ch,
        nodes,
        edges,
        labels,
    }
}

fn is_closed_shape_candidate(sp: &FlatSubpath) -> bool {
    let closed_loop = sp.closed
        || (sp.points.len() >= 4
            && sp
                .points
                .first()
                .zip(sp.points.last())
                .is_some_and(|(a, b)| a.distance(*b) <= 2.5));
    closed_loop && sp.bbox.width() >= 8.0 && sp.bbox.height() >= 8.0 && sp.bbox.area() >= 64.0
}

fn is_duplicate_edge(a: &[Point], b: &[Point]) -> bool {
    let (Some(&a0), Some(&a1), Some(&b0), Some(&b1)) = (a.first(), a.last(), b.first(), b.last())
    else {
        return false;
    };
    let same_dir = a0.distance(b0) <= 10.0 && a1.distance(b1) <= 10.0;
    let rev_dir = a0.distance(b1) <= 10.0 && a1.distance(b0) <= 10.0;
    if !same_dir && !rev_dir {
        return false;
    }
    let la = polyline_length(a);
    let lb = polyline_length(b);
    (la - lb).abs() <= 0.15 * la.max(lb)
}

fn partition_generic_boxes(
    raw_closed: Vec<Rect>,
    edge_endpoints: &[Point],
) -> (Vec<Rect>, Vec<Rect>) {
    let mut arrowhead_boxes = Vec::new();
    let mut candidate_boxes = Vec::with_capacity(raw_closed.len());
    for b in raw_closed {
        let max_dim = b.width().max(b.height());
        let area = b.area();
        if max_dim <= 14.0 && area <= 120.0 {
            arrowhead_boxes.push(b);
            continue;
        }
        let near_endpoint = edge_endpoints
            .iter()
            .any(|&ep| b.distance_to_point(ep) <= 14.0);
        if near_endpoint && max_dim <= 24.0 && area <= 360.0 {
            arrowhead_boxes.push(b);
            continue;
        }
        candidate_boxes.push(b);
    }
    (candidate_boxes, arrowhead_boxes)
}

fn extract_generic(
    dialect: SvgDialect,
    cw: f64,
    ch: f64,
    subpaths: &[FlatSubpath],
    texts: &[FlatText],
) -> ExtractedScene {
    let filtered: Vec<&FlatSubpath> = subpaths
        .iter()
        .filter(|sp| !is_canvas_background(sp, cw, ch) && !is_shadow_fill_only(sp))
        .collect();

    let mut raw_open_edges: Vec<&FlatSubpath> = Vec::new();
    let mut raw_closed: Vec<Rect> = Vec::new();
    for &sp in &filtered {
        if is_closed_shape_candidate(sp) {
            raw_closed.push(sp.bbox);
        } else if !sp.closed && sp.has_stroke && polyline_length(&sp.points) >= 12.0 {
            raw_open_edges.push(sp);
        }
    }

    let edge_endpoints: Vec<Point> = raw_open_edges
        .iter()
        .flat_map(|sp| [sp.points.first().copied(), sp.points.last().copied()])
        .flatten()
        .collect();

    let (candidate_boxes, arrowhead_boxes) = partition_generic_boxes(raw_closed, &edge_endpoints);

    // Merge near-duplicate overlapping boxes (shadows, sketch borders, double borders).
    let mut merged: Vec<Rect> = Vec::new();
    for box_r in candidate_boxes {
        if let Some(existing) = merged.iter_mut().find(|m| m.iou(box_r) >= 0.65) {
            *existing = existing.union(box_r);
        } else {
            merged.push(box_r);
        }
    }

    // Absorb tiny interior icons/badges enclosed inside larger shapes.
    let snapshot = merged.clone();
    merged.retain(|&b| {
        let max_dim = b.width().max(b.height());
        let absorbed = max_dim <= 36.0
            && snapshot.iter().any(|&outer| {
                outer != b && b.area() < 0.20 * outer.area() && outer.contains_fraction(b) >= 0.90
            });
        !absorbed
    });

    // Sort largest-first for deterministic parent container inference.
    merged.sort_by(|a, b| b.area().total_cmp(&a.area()));
    let mut nodes: Vec<ExtractedNode> = merged
        .iter()
        .enumerate()
        .map(|(id, &bbox)| {
            let children_inside = merged
                .iter()
                .enumerate()
                .filter(|&(j, inner)| {
                    j != id
                        && inner.area() <= 0.85 * bbox.area()
                        && bbox.contains_fraction(*inner) >= 0.90
                })
                .collect::<Vec<_>>();
            let is_container = children_inside.len() >= 2
                || (children_inside.len() == 1
                    && children_inside
                        .first()
                        .is_some_and(|(_, child)| bbox.area() >= 3.5 * child.area()));
            ExtractedNode {
                id,
                key: None,
                outline: Vec::new(),
                bbox,
                is_container,
                parent: None,
            }
        })
        .collect();
    assign_container_parents(&mut nodes);

    let snap_tol = (0.04 * cw.min(ch)).clamp(20.0, 56.0);
    let mut edge_pts: Vec<(Vec<Point>, bool)> = Vec::new();
    for sp in raw_open_edges {
        if nodes.iter().any(|n| n.bbox.iou(sp.bbox) >= 0.78) {
            continue;
        }
        let inside_leaf = nodes
            .iter()
            .any(|n| !n.is_container && n.bbox.contains_fraction(sp.bbox) >= 0.95);
        if inside_leaf {
            continue;
        }
        if edge_pts
            .iter()
            .any(|(prev, _)| is_duplicate_edge(prev, &sp.points))
        {
            continue;
        }
        edge_pts.push((sp.points.clone(), sp.has_mask));
    }

    let edges: Vec<ExtractedEdge> = edge_pts
        .into_iter()
        .filter_map(|(raw_points, has_edge_mask)| {
            let (mut points, hops, hop_spans) = collapse_hops_with_spans(&raw_points);
            let mut source_node = points
                .first()
                .and_then(|p| snap_endpoint(*p, &nodes, snap_tol));
            let mut target_node = points
                .last()
                .and_then(|p| snap_endpoint(*p, &nodes, snap_tol));
            if !nodes.is_empty()
                && source_node.is_none()
                && target_node.is_none()
                && polyline_length(&points) < 25.0
            {
                return None;
            }
            let head_at_first = points.first().is_some_and(|p| {
                arrowhead_boxes
                    .iter()
                    .any(|b| b.distance_to_point(*p) <= 14.0)
            });
            let head_at_last = points.last().is_some_and(|p| {
                arrowhead_boxes
                    .iter()
                    .any(|b| b.distance_to_point(*p) <= 14.0)
            });
            let is_directed = head_at_first ^ head_at_last;
            if head_at_first && !head_at_last {
                points.reverse();
                std::mem::swap(&mut source_node, &mut target_node);
            }
            Some(ExtractedEdge {
                points,
                source_node,
                target_node,
                is_directed,
                has_edge_mask,
                hops,
                hop_spans,
            })
        })
        .collect();

    let empty_keys = BTreeMap::new();
    let labels = deduplicate_labels(texts, subpaths, &nodes, &empty_keys, &empty_keys);
    ExtractedScene {
        dialect,
        mode_used: AnalysisMode::Generic,
        canvas_width: cw,
        canvas_height: ch,
        nodes,
        edges,
        labels,
    }
}

/// Parse `svg`, optionally tag dialect semantics, flatten with `usvg`, and extract scene.
///
/// # Errors
///
/// Returns [`AnalyzeError::is_svg_parse`] if the XML or SVG tree fails to parse.
pub fn extract_scene(svg: &str, mode: AnalysisMode) -> Result<ExtractedScene, AnalyzeError> {
    let parse_opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let doc = Document::parse_with_options(svg, parse_opts)
        .map_err(|err| AnalyzeError::svg_parse(format!("XML parse error: {err}")))?;
    let dialect = detect_dialect(&doc, svg);
    let use_semantic = mode == AnalysisMode::Auto && dialect != SvgDialect::Generic;

    let prepared = prepare_tagged_svg(svg, &doc, dialect, use_semantic);

    let fonts = font_env();
    let options = Options {
        font_family: fonts.default_family.clone(),
        ..Options::default()
    };
    let resolvers = usvg::Resolvers {
        font: &fonts.resolver,
        ..usvg::Resolvers::default()
    };
    let tree = Tree::from_str(&prepared.xml, &options, &resolvers)
        .map_err(|err| AnalyzeError::svg_parse(format!("usvg parse error: {err}")))?;

    let size = tree.size();
    let cw = f64::from(size.width());
    let ch = f64::from(size.height());

    let walk_env = WalkEnv {
        tag_map: &prepared.tag_map,
        masked_ids: &prepared.masked_ids,
        halo_ids: &prepared.halo_ids,
    };
    let mut subpaths = Vec::new();
    let mut texts = Vec::new();
    for child in tree.root().children() {
        collect_flat_scene(
            child,
            &walk_env,
            None,
            false,
            1.0,
            &mut subpaths,
            &mut texts,
        );
    }

    if use_semantic {
        let semantic = extract_semantic(dialect, cw, ch, &subpaths, &texts);
        if !semantic.nodes.is_empty() || !semantic.edges.is_empty() {
            return Ok(semantic);
        }
    }

    Ok(extract_generic(dialect, cw, ch, &subpaths, &texts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_scene_rejects_malformed_xml() {
        let err = extract_scene("<svg><unclosed>", AnalysisMode::Auto).unwrap_err();
        assert!(err.is_svg_parse());
    }

    #[test]
    fn generic_extractor_strips_background_arrowheads_infers_containers_and_dedups_halos() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 400">
  <rect x="0" y="0" width="600" height="400" fill="#ffffff"/>
  <rect x="30" y="30" width="540" height="340" fill="#f8fafc" stroke="#64748b"/>
  <rect x="60" y="80" width="120" height="60" fill="#dbeafe" stroke="#1d4ed8"/>
  <rect x="400" y="80" width="120" height="60" fill="#dbeafe" stroke="#1d4ed8"/>
  <line x1="180" y1="110" x2="392" y2="110" stroke="#111" stroke-width="2"/>
  <polygon points="392,105 400,110 392,115" fill="#111"/>
  <text x="290" y="100" stroke="#ffffff" stroke-width="3">gRPC</text>
  <text x="290" y="100" fill="#111111">gRPC</text>
</svg>"##;

        let scene = extract_scene(svg, AnalysisMode::Generic).unwrap();
        assert_eq!(scene.dialect, SvgDialect::Generic);
        let containers: Vec<_> = scene.nodes.iter().filter(|n| n.is_container).collect();
        let leaves: Vec<_> = scene.nodes.iter().filter(|n| !n.is_container).collect();
        assert_eq!(containers.len(), 1);
        assert_eq!(leaves.len(), 2);
        assert!(leaves.iter().all(|n| n.parent == Some(containers[0].id)));
        assert_eq!(scene.edges.len(), 1);
        assert_eq!(scene.labels.len(), 1);
    }

    #[test]
    fn d2_extractor_decodes_base64_ids_with_user_defined_classes() {
        let b64_a = BASE64_STANDARD.encode("alpha");
        let b64_b = BASE64_STANDARD.encode("beta");
        let b64_edge = BASE64_STANDARD.encode("(alpha -> beta)[0]");
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" data-d2-version="v0.10.1" viewBox="0 0 500 300">
  <svg class="d2-1 d2-svg" viewBox="0 0 500 300">
    <rect x="0" y="0" width="500" height="300" fill="#ffffff"/>
    <g class="{b64_a} card">
      <g class="shape">
        <rect x="40" y="100" width="120" height="60" fill="#eef" stroke="#336"/>
      </g>
      <g class="md md-native">
        <rect x="50" y="110" width="100" height="20" fill="none" stroke="none"/>
      </g>
    </g>
    <g class="{b64_b} relay">
      <g class="shape">
        <rect x="340" y="100" width="120" height="60" fill="#eef" stroke="#336"/>
      </g>
    </g>
    <g class="{b64_edge} signal">
      <path class="connection" d="M 160 130 L 340 130" fill="none" stroke="#111" stroke-width="2"/>
    </g>
  </svg>
</svg>"##
        );

        let scene = extract_scene(&svg, AnalysisMode::Auto).unwrap();
        assert_eq!(scene.dialect, SvgDialect::D2);
        assert_eq!(scene.mode_used, AnalysisMode::Auto);
        assert_eq!(scene.nodes.len(), 2);
        assert!(scene.nodes.iter().all(|n| !n.is_container));
        assert_eq!(scene.edges.len(), 1);
        assert_eq!(scene.edges[0].source_node, Some(0));
        assert_eq!(scene.edges[0].target_node, Some(1));
    }
}
