//! Reading text: a cursor over one statement, label cleanup and `key:value` lists.

use crate::input::mermaid::MermaidError;

/// A failure inside a statement: where (a character index) and what.
pub(crate) type Fail = (usize, String);

/// A read position in one statement.
pub(crate) struct Cursor {
    chars: Vec<char>,
    pos: usize,
}

impl Cursor {
    pub(crate) fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
        }
    }

    pub(crate) const fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) const fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    pub(crate) fn peek(&self) -> Option<char> {
        self.at(0)
    }

    pub(crate) fn at(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos.saturating_add(ahead)).copied()
    }

    pub(crate) const fn at_end(&self) -> bool {
        self.pos >= self.chars.len()
    }

    pub(crate) fn advance(&mut self, count: usize) {
        self.pos = self.pos.saturating_add(count).min(self.chars.len());
    }

    pub(crate) fn starts_with(&self, prefix: &str) -> bool {
        prefix
            .chars()
            .enumerate()
            .all(|(i, c)| self.at(i) == Some(c))
    }

    pub(crate) fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos = self.pos.saturating_add(1);
        }
    }

    /// Take characters while `keep` holds.
    pub(crate) fn take_while(&mut self, mut keep: impl FnMut(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(&mut keep) {
            self.pos = self.pos.saturating_add(1);
        }
        self.slice(start, self.pos)
    }

    /// The characters from `from` to `to`.
    pub(crate) fn slice(&self, from: usize, to: usize) -> String {
        self.chars
            .get(from..to.min(self.chars.len()))
            .map_or_else(String::new, |s| s.iter().collect())
    }

    /// Everything not read yet.
    pub(crate) fn rest(&self) -> String {
        self.slice(self.pos, self.chars.len())
    }

    /// A node or subgraph ID.
    pub(crate) fn take_id(&mut self) -> String {
        self.take_while(is_id_char)
    }

    pub(crate) fn fail<T>(&self, message: impl Into<String>) -> Result<T, Fail> {
        Err((self.pos, message.into()))
    }
}

/// One statement of the text and where it started.
pub(crate) struct Statement {
    /// Line in the text, from 1.
    pub(crate) line: usize,
    /// Characters before it in its line.
    pub(crate) column: usize,
    /// The statement.
    pub(crate) text: String,
}

/// Split `text` into statements (one per line, or `;`), skipping blank lines and `%%` comments,
/// and read the `title` of the front matter.
pub(crate) fn read_statements(text: &str) -> (Option<String>, Vec<Statement>) {
    let mut title = None;
    let mut lines = text.lines().enumerate().peekable();
    while lines.peek().is_some_and(|(_, l)| l.trim().is_empty()) {
        lines.next();
    }
    if lines.peek().is_some_and(|(_, l)| l.trim() == "---") {
        lines.next();
        for (_, line) in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
            if let Some(value) = line.trim().strip_prefix("title:") {
                title = Some(clean_label(value)).filter(|t| !t.is_empty());
            }
        }
    }
    let mut out = Vec::new();
    for (index, line) in lines {
        if line.trim().is_empty() || line.trim_start().starts_with("%%") {
            continue;
        }
        let mut start = 0;
        let mut quoted = false;
        let mut column = 0;
        let mut push = |from: usize, to: usize| {
            let piece: String = line
                .chars()
                .skip(from)
                .take(to.saturating_sub(from))
                .collect();
            if !piece.trim().is_empty() {
                out.push(Statement {
                    line: index.saturating_add(1),
                    column: from,
                    text: piece,
                });
            }
        };
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => {
                    push(start, column);
                    start = column.saturating_add(1);
                }
                _ => {}
            }
            column = column.saturating_add(1);
        }
        push(start, column);
    }
    (title, out)
}

/// A failure inside `statement` as an error of the text.
pub(crate) fn locate(statement: &Statement, (pos, message): Fail) -> MermaidError {
    if let Some(kind) = message.strip_prefix("unsupported:").map(str::to_owned) {
        return MermaidError::Unsupported(kind);
    }
    MermaidError::Syntax {
        line: statement.line,
        column: statement.column.saturating_add(pos).saturating_add(1),
        message,
    }
}

/// Whether `c` can be part of a node ID.
pub(crate) fn is_id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A label as written (`"quoted"`, markdown string, HTML line breaks, `#quot;` entities) as the
/// text to draw.
pub(crate) fn clean_label(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        text = inner.trim();
        if let Some(markdown) = text.strip_prefix('`').and_then(|t| t.strip_suffix('`')) {
            text = markdown;
        }
    }
    decode_entities(&break_lines(text))
}

/// `<br>`, `<br/>` and `<br />` (any case) and a literal `\n` as line breaks.
fn break_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let lower: String = rest
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_lowercase();
        let skip = if lower.starts_with("<br />") {
            Some(6)
        } else if lower.starts_with("<br/>") {
            Some(5)
        } else if lower.starts_with("<br>") {
            Some(4)
        } else if rest.starts_with("\\n") {
            Some(2)
        } else {
            None
        };
        if let Some(n) = skip {
            out.push('\n');
            rest = rest.get(n..).unwrap_or_default();
        } else {
            out.push(ch);
            rest = rest.get(ch.len_utf8()..).unwrap_or_default();
        }
    }
    out
}

/// Mermaid's `#quot;` and `#35;` entities, and the common HTML ones.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let entity = (ch == '#' || ch == '&')
            .then(|| {
                let body = rest.get(1..)?;
                let end = body.find(';').filter(|&e| e > 0 && e <= 8)?;
                let name = body.get(..end)?;
                let decoded = match name {
                    "quot" => '"',
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "apos" => '\'',
                    "nbsp" => ' ',
                    _ => name
                        .strip_prefix('#')
                        .unwrap_or(name)
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)?,
                };
                Some((decoded, end.saturating_add(2)))
            })
            .flatten();
        if let Some((decoded, length)) = entity {
            out.push(decoded);
            rest = rest.get(length..).unwrap_or_default();
        } else {
            out.push(ch);
            rest = rest.get(ch.len_utf8()..).unwrap_or_default();
        }
    }
    out
}

/// Split `text` at `separator`, except inside parentheses and quotes.
pub(crate) fn split_outside(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut quoted = false;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth = depth.saturating_add(1),
            ')' if !quoted => depth = depth.saturating_sub(1),
            c if c == separator && !quoted && depth == 0 => {
                parts.push(text.get(start..i).unwrap_or_default());
                start = i.saturating_add(c.len_utf8());
            }
            _ => {}
        }
    }
    parts.push(text.get(start..).unwrap_or_default());
    parts
}

/// A `key:value,key:value` list, as `classDef`, `style` and `linkStyle` write them.
pub(crate) fn parse_props(text: &str) -> Vec<(String, String)> {
    split_outside(text.trim().trim_end_matches(';'), ',')
        .into_iter()
        .filter_map(|pair| {
            let (key, value) = pair.split_once(':')?;
            let value = value.trim().trim_end_matches("!important").trim();
            (!key.trim().is_empty()).then(|| (key.trim().to_owned(), value.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_cleaned() {
        assert_eq!(clean_label(r#" "a<br/>b" "#), "a\nb");
        assert_eq!(
            clean_label("say #quot;hi#quot; &amp; #35;1;"),
            "say \"hi\" & #1;"
        );
        assert_eq!(clean_label(r#""`**bold**`""#), "**bold**");
        assert_eq!(clean_label("naïve <BR>é"), "naïve \né");
    }

    #[test]
    fn props_split_outside_parentheses() {
        assert_eq!(
            parse_props("fill:rgb(1,2,3),stroke:#333,stroke-width:4px;"),
            vec![
                ("fill".to_owned(), "rgb(1,2,3)".to_owned()),
                ("stroke".to_owned(), "#333".to_owned()),
                ("stroke-width".to_owned(), "4px".to_owned()),
            ]
        );
    }
}
