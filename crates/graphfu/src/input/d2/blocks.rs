//! D2's `|md` and `|latex` blocks, typeset into self-contained SVG pictures.

use std::fmt::Write as _;

use base64::Engine as _;
use graphfu_engine::VisualStyle;
use roxmltree::Node;

const SANS: &str = "Inter, system-ui, sans-serif";
const MONO: &str = "ui-monospace, SFMono-Regular, Menlo, monospace";

/// A typeset block: a data URI and the size it was set at.
pub(super) struct Block {
    pub(super) href: String,
    pub(super) width: f64,
    pub(super) height: f64,
}

/// Typeset `source`, unless its language is not one drawn as a picture or it cannot be read.
pub(super) fn render(language: &str, source: &str, style: &VisualStyle) -> Option<Block> {
    let (svg, width, height) = match language {
        "latex" => {
            let size = d2_rs_math::measure(source).ok()?;
            let svg = d2_rs_math::render(source).ok()?;
            (svg, size.width, size.height)
        }
        "markdown" => markdown(source, style)?,
        _ => return None,
    };
    let data = base64::engine::general_purpose::STANDARD.encode(svg);
    Some(Block {
        href: format!("data:image/svg+xml;base64,{data}"),
        width,
        height,
    })
}

fn markdown(source: &str, style: &VisualStyle) -> Option<(String, f64, f64)> {
    let html = d2_rs_text::markdown::html::render_markdown_html(source.as_bytes());
    let tree = d2_rs_text::markdown::html_tree::measurement_fragment(&html);
    let tree = format!("<r>{tree}</r>");
    let tree = roxmltree::Document::parse(&tree).ok()?;
    let mut page = Page {
        size: style.font_size.unwrap_or(14.0),
        color: escape(style.font_color.as_deref().unwrap_or("#0f172a")),
        out: String::new(),
        pending: Vec::new(),
        marker: None,
        width: 1.0,
        y: 0.0,
    };
    page.flow(tree.root_element(), &Look::default(), 0.0);
    page.flush(&Look::default(), 0.0);
    let (width, height) = (page.width.ceil() + 2.0, page.y.ceil().max(1.0));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">{}</svg>"#,
        page.out
    );
    Some((svg, width, height))
}

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const CODE: u8 = 4;
const STRIKE: u8 = 8;
const LINK: u8 = 16;

/// How a run of text is set.
#[derive(Clone, Default)]
struct Look {
    /// Any of [`BOLD`], [`ITALIC`], [`CODE`], [`STRIKE`] and [`LINK`].
    face: u8,
    /// Size relative to the body text; zero means the body text's.
    scale: f64,
}

impl Look {
    const fn has(&self, face: u8) -> bool {
        self.face & face != 0
    }

    fn size(&self, body: f64) -> f64 {
        if self.scale > 0.0 {
            body * self.scale
        } else {
            body
        }
    }
}

struct Span {
    text: String,
    look: Look,
}

/// The block being set, from the top down.
struct Page {
    size: f64,
    color: String,
    out: String,
    /// Runs of the line not yet written.
    pending: Vec<Span>,
    /// A list marker for the next line written.
    marker: Option<String>,
    width: f64,
    y: f64,
}

impl Page {
    fn flow(&mut self, node: Node<'_, '_>, look: &Look, indent: f64) {
        for child in node.children() {
            if child.is_text() {
                self.push(child.text().unwrap_or_default(), look);
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let mut inner = look.clone();
            match child.tag_name().name() {
                "strong" | "b" => inner.face |= BOLD,
                "em" | "i" => inner.face |= ITALIC,
                "code" | "kbd" => inner.face |= CODE,
                "del" | "s" => inner.face |= STRIKE,
                "a" => inner.face |= LINK,
                "br" => {
                    self.flush(look, indent);
                    continue;
                }
                "img" => {
                    self.push(child.attribute("alt").unwrap_or_default(), look);
                    continue;
                }
                name => {
                    self.block(name, child, look, indent);
                    continue;
                }
            }
            self.flow(child, &inner, indent);
        }
    }

    fn block(&mut self, name: &str, node: Node<'_, '_>, look: &Look, indent: f64) {
        self.flush(look, indent);
        let step = self.size * 1.6;
        let mut inner = look.clone();
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                inner.face |= BOLD;
                inner.scale = match name {
                    "h1" => 2.0,
                    "h2" => 1.5,
                    "h3" => 1.25,
                    "h4" => 1.0,
                    _ => 0.875,
                };
                self.gap();
                self.flow(node, &inner, indent);
                self.flush(&inner, indent);
            }
            "p" => {
                if self.marker.is_none() {
                    self.gap();
                }
                self.flow(node, look, indent);
                self.flush(look, indent);
            }
            "ul" | "ol" => {
                if indent <= 0.0 {
                    self.gap();
                }
                let first: u64 = node
                    .attribute("start")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                let items = node.children().filter(|c| c.has_tag_name("li"));
                for (number, item) in (first..).zip(items) {
                    self.marker = Some(if name == "ol" {
                        format!("{number}.")
                    } else {
                        "\u{2022}".to_owned()
                    });
                    self.flow(item, look, indent + step);
                    self.flush(look, indent + step);
                }
            }
            "pre" => self.code(node, indent),
            "blockquote" => {
                self.gap();
                let top = self.y;
                self.flow(node, look, indent + step);
                self.flush(look, indent + step);
                writeln!(
                    self.out,
                    r##"<rect x="{:.1}" y="{top:.1}" width="3" height="{:.1}" fill="#cbd5e1"/>"##,
                    indent + 2.0,
                    self.y - top
                )
                .unwrap_or_default();
            }
            "table" => self.table(node, look, indent),
            "hr" => {
                self.gap();
                writeln!(
                    self.out,
                    r##"<rect x="{indent:.1}" y="{:.1}" width="{:.1}" height="2" fill="#cbd5e1"/>"##,
                    self.y,
                    (self.width - indent).max(self.size * 8.0)
                )
                .unwrap_or_default();
                self.y += 6.0;
            }
            _ => {
                self.flow(node, look, indent);
                self.flush(look, indent);
            }
        }
    }

    fn push(&mut self, text: &str, look: &Look) {
        let mut set = String::with_capacity(text.len());
        let mut space = self.pending.last().is_none_or(|s| s.text.ends_with(' '));
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                if !space {
                    set.push(' ');
                }
                space = true;
            } else {
                set.push(c);
                space = false;
            }
        }
        if !set.is_empty() {
            self.pending.push(Span {
                text: set,
                look: look.clone(),
            });
        }
    }

    /// Space between blocks.
    fn gap(&mut self) {
        if self.y > 0.0 {
            self.y += self.size * 0.6;
        }
    }

    /// Write the pending runs as one line.
    fn flush(&mut self, look: &Look, indent: f64) {
        if let Some(last) = self.pending.last_mut() {
            let end = last.text.trim_end().len();
            last.text.truncate(end);
        }
        if self.pending.iter().all(|s| s.text.is_empty()) {
            self.pending.clear();
            return;
        }
        let spans = std::mem::take(&mut self.pending);
        let size = look.size(self.size);
        let baseline = self.y + size;
        if let Some(marker) = self.marker.take() {
            writeln!(
                self.out,
                r#"<text x="{:.1}" y="{baseline:.1}" text-anchor="end" font-family="{SANS}" font-size="{size:.1}" fill="{}">{marker}</text>"#,
                indent - self.size * 0.4,
                self.color
            )
            .unwrap_or_default();
        }
        self.line(&spans, indent, baseline, size);
        self.y += size * 1.45;
    }

    fn line(&mut self, spans: &[Span], x: f64, baseline: f64, size: f64) {
        write!(
            self.out,
            r#"<text x="{x:.1}" y="{baseline:.1}" xml:space="preserve" font-family="{SANS}" font-size="{size:.1}" fill="{}">"#,
            self.color
        )
        .unwrap_or_default();
        for span in spans {
            let look = &span.look;
            let mut attributes = String::new();
            if look.has(BOLD) {
                attributes.push_str(r#" font-weight="700""#);
            }
            if look.has(ITALIC) {
                attributes.push_str(r#" font-style="italic""#);
            }
            if look.has(CODE) {
                write!(attributes, r#" font-family="{MONO}""#).unwrap_or_default();
            }
            if look.has(STRIKE) {
                attributes.push_str(r#" text-decoration="line-through""#);
            }
            if look.has(LINK) {
                attributes.push_str(r##" fill="#1d4ed8" text-decoration="underline""##);
            }
            write!(
                self.out,
                "<tspan{attributes}>{}</tspan>",
                escape(&span.text)
            )
            .unwrap_or_default();
        }
        self.out.push_str("</text>\n");
        self.width = self.width.max(x + measure(spans, size));
    }

    fn code(&mut self, node: Node<'_, '_>, indent: f64) {
        self.gap();
        let source: String = node
            .descendants()
            .filter(Node::is_text)
            .filter_map(|n| n.text())
            .collect();
        let look = Look {
            face: CODE,
            ..Look::default()
        };
        let lines: Vec<[Span; 1]> = source
            .trim_end_matches('\n')
            .split('\n')
            .map(|line| {
                [Span {
                    text: line.to_owned(),
                    look: look.clone(),
                }]
            })
            .collect();
        let size = self.size * 0.9;
        let pad = size * 0.7;
        let width = lines
            .iter()
            .map(|line| measure(line, size))
            .fold(0.0, f64::max);
        let mut height = pad;
        for _ in &lines {
            height += size * 1.45;
        }
        writeln!(
            self.out,
            r##"<rect x="{indent:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="4" fill="#f1f5f9"/>"##,
            self.y,
            width + 2.0 * pad,
            height + pad * 0.5
        )
        .unwrap_or_default();
        self.y += pad * 0.5;
        for line in &lines {
            self.line(line, indent + pad, self.y + size, size);
            self.y += size * 1.45;
        }
        self.width = self.width.max(indent + width + 2.0 * pad);
        self.y += pad;
    }

    fn table(&mut self, node: Node<'_, '_>, look: &Look, indent: f64) {
        self.gap();
        let rows: Vec<Vec<Vec<Span>>> = node
            .descendants()
            .filter(|n| n.has_tag_name("tr"))
            .map(|row| {
                row.children()
                    .filter(Node::is_element)
                    .map(|cell| {
                        let mut inner = look.clone();
                        if cell.has_tag_name("th") {
                            inner.face |= BOLD;
                        }
                        self.flow(cell, &inner, indent);
                        std::mem::take(&mut self.pending)
                    })
                    .collect()
            })
            .collect();
        let size = self.size;
        let pad = size * 0.6;
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f64> = (0..columns)
            .map(|column| {
                rows.iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| measure(cell, size) + 2.0 * pad)
                    .fold(2.0 * pad, f64::max)
            })
            .collect();
        let height = size * 1.45 + pad;
        for row in &rows {
            let mut x = indent;
            for (column, width) in widths.iter().enumerate() {
                writeln!(
                    self.out,
                    r##"<rect x="{x:.1}" y="{:.1}" width="{width:.1}" height="{height:.1}" fill="none" stroke="#cbd5e1"/>"##,
                    self.y
                )
                .unwrap_or_default();
                if let Some(cell) = row.get(column) {
                    self.line(cell, x + pad, self.y + pad * 0.5 + size, size);
                }
                x += width;
            }
            self.width = self.width.max(x);
            self.y += height;
        }
    }
}

/// The width of a line, a little generous: the fonts that draw it are not known here.
fn measure(spans: &[Span], size: f64) -> f64 {
    let mut width = 0.0;
    for span in spans {
        for c in span.text.chars() {
            let em = if span.look.has(CODE) {
                0.61
            } else {
                match c {
                    'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' => 0.3,
                    ' ' | 'f' | 't' | 'r' | '(' | ')' | '[' | ']' => 0.4,
                    'm' | 'w' | 'M' | 'W' | '@' => 0.95,
                    'A'..='Z' => 0.72,
                    '\u{2E80}'.. => 1.05,
                    _ => 0.59,
                }
            };
            width += em * size * if span.look.has(BOLD) { 1.07 } else { 1.0 };
        }
    }
    width
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
