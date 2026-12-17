//! Pure-Rust lexical scanner and statement AST builder for D2 source files.

use crate::error::LayoutError;

/// Edge direction operator recognized in D2 statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EdgeOp {
    /// `->`
    Forward,
    /// `<-`
    Backward,
    /// `<->`
    Both,
    /// `--`
    Undirected,
}

/// One node segment along an edge chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AstEdgeHop {
    /// Operator connecting the previous hop to this hop (`None` for first hop).
    pub op_from_prev: Option<EdgeOp>,
    /// Dotted endpoint path segments (for example `["fleet", "dispatch"]`).
    pub path: Vec<String>,
}

/// Parsed property/value payload after `:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AstValue {
    /// Single string / scalar value (stripped of quotes or pipe wrapper).
    Scalar {
        /// Decoded scalar text.
        text: String,
        /// `true` when the value came from a `|...|` markdown/code block string.
        is_block_string: bool,
    },
    /// Array value `[item1; item2; ...]` or `[item1, item2, ...]`.
    Array(Vec<String>),
}

/// Parsed D2 statement inside a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AstStmt {
    /// Object / property assignment statement (`path: value { block }`).
    Assign {
        /// 1-based starting line number.
        line: usize,
        /// Dotted target path segments.
        path: Vec<String>,
        /// Optional scalar/array value after `:`.
        value: Option<AstValue>,
        /// Optional nested `{ ... }` block.
        block: Option<Vec<Self>>,
    },
    /// Connection statement (`a -> b -> c: label { block }`).
    Edge {
        /// 1-based starting line number.
        line: usize,
        /// Ordered chain of at least two endpoints.
        chain: Vec<AstEdgeHop>,
        /// Optional label after `:`.
        label: Option<String>,
        /// Optional edge attribute `{ ... }` block.
        block: Option<Vec<Self>>,
    },
    /// Glob / indexed edge selector skipped during topology construction.
    Glob {
        /// 1-based starting line number.
        line: usize,
    },
}

struct Cursor<'a> {
    bytes: &'a [u8],
    src: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> Cursor<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            src,
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos.saturating_add(offset)).copied()
    }

    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn advance_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        if b == b'\n' {
            self.line = self.line.saturating_add(1);
        }
        Some(b)
    }

    fn advance_char(&mut self) -> Option<char> {
        let ch = self.rest().chars().next()?;
        self.pos = self.pos.saturating_add(ch.len_utf8());
        if ch == '\n' {
            self.line = self.line.saturating_add(1);
        }
        Some(ch)
    }

    fn skip_horizontal_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r')) {
            self.advance_byte();
        }
    }

    fn skip_line_comment(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'\n' {
                break;
            }
            self.advance_byte();
        }
    }

    fn skip_ws_comments_and_seps(&mut self) {
        loop {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n' | b';')) {
                self.advance_byte();
            }
            if self.peek() == Some(b'#') {
                self.skip_line_comment();
                continue;
            }
            break;
        }
    }

    fn skip_ws_no_newline(&mut self) {
        self.skip_horizontal_ws();
        if self.peek() == Some(b'#') {
            self.skip_line_comment();
        }
    }

    fn read_quoted(&mut self, quote: u8) -> Result<String, LayoutError> {
        let start_line = self.line;
        self.advance_byte(); // opening quote
        let mut out = String::new();
        loop {
            let Some(ch) = self.advance_char() else {
                return Err(LayoutError::Parse {
                    line: start_line,
                    message: "unterminated string literal".to_owned(),
                });
            };
            if ch == '\\' && quote == b'"' {
                let Some(esc) = self.advance_char() else {
                    return Err(LayoutError::Parse {
                        line: start_line,
                        message: "unterminated escape in string literal".to_owned(),
                    });
                };
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
                continue;
            }
            if u8::try_from(u32::from(ch)).is_ok_and(|b| b == quote) {
                return Ok(out);
            }
            out.push(ch);
        }
    }

    fn read_pipe_block(&mut self) -> Result<String, LayoutError> {
        let start_line = self.line;
        let mut delim_len = 0_usize;
        while self.peek() == Some(b'|') {
            self.advance_byte();
            delim_len = delim_len.saturating_add(1);
        }
        // Skip optional language/tag identifier (`|md`, `|ts`, etc.) up to whitespace/newline.
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
                self.advance_byte();
            } else {
                break;
            }
        }
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r')) {
            self.advance_byte();
        }
        if self.peek() == Some(b'\n') {
            self.advance_byte();
        }

        let mut raw = String::new();
        loop {
            let Some(b) = self.peek() else {
                return Err(LayoutError::Parse {
                    line: start_line,
                    message: "unterminated pipe block string".to_owned(),
                });
            };
            if b == b'|' && self.has_pipe_run(delim_len) {
                for _ in 0..delim_len {
                    self.advance_byte();
                }
                return Ok(dedent_block(&raw));
            }
            if let Some(ch) = self.advance_char() {
                raw.push(ch);
            }
        }
    }

    fn has_pipe_run(&self, count: usize) -> bool {
        for idx in 0..count {
            if self.peek_at(idx) != Some(b'|') {
                return false;
            }
        }
        true
    }
}

fn dedent_block(raw: &str) -> String {
    let lines: Vec<&str> = raw.trim_end().lines().collect();
    let min_indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed: String = line.chars().skip(min_indent).collect();
        out.push_str(trimmed.trim_end());
    }
    out.trim().to_owned()
}

/// Parse full D2 source into a list of top-level statements.
///
/// # Errors
///
/// Returns [`LayoutError::Parse`] on unmatched braces, brackets, strings, or pipe blocks.
pub(super) fn parse_statements(input: &str) -> Result<Vec<AstStmt>, LayoutError> {
    let mut cur = Cursor::new(input);
    parse_block_body(&mut cur, false)
}

fn parse_block_body(
    cur: &mut Cursor<'_>,
    stop_at_brace: bool,
) -> Result<Vec<AstStmt>, LayoutError> {
    let open_line = cur.line;
    let mut stmts = Vec::new();
    loop {
        cur.skip_ws_comments_and_seps();
        match cur.peek() {
            None => {
                if stop_at_brace {
                    return Err(LayoutError::Parse {
                        line: open_line,
                        message: "unclosed `{` block".to_owned(),
                    });
                }
                return Ok(stmts);
            }
            Some(b'}') => {
                if stop_at_brace {
                    cur.advance_byte();
                    return Ok(stmts);
                }
                return Err(LayoutError::Parse {
                    line: cur.line,
                    message: "unexpected `}` at top level".to_owned(),
                });
            }
            Some(_) => {
                if let Some(stmt) = parse_single_stmt(cur)? {
                    stmts.push(stmt);
                }
            }
        }
    }
}

fn parse_single_stmt(cur: &mut Cursor<'_>) -> Result<Option<AstStmt>, LayoutError> {
    let stmt_line = cur.line;
    let head = read_head_until_colon_brace_or_end(cur)?;
    cur.skip_ws_no_newline();

    let mut value: Option<AstValue> = None;
    if cur.peek() == Some(b':') {
        cur.advance_byte();
        cur.skip_horizontal_ws();
        if !matches!(cur.peek(), Some(b'{' | b';' | b'\n' | b'#') | None) {
            value = Some(read_value(cur)?);
        }
    }

    cur.skip_ws_no_newline();
    let block = if cur.peek() == Some(b'{') {
        cur.advance_byte();
        Some(parse_block_body(cur, true)?)
    } else {
        None
    };

    // Consume trailing semicolon/newline if present cleanly.
    if cur.peek() == Some(b';') {
        cur.advance_byte();
    }

    build_stmt(stmt_line, &head, value, block)
}

#[derive(Debug)]
enum HeadChunk {
    Text(String),
    Quoted(String),
    Group(String),
}

fn read_head_until_colon_brace_or_end(cur: &mut Cursor<'_>) -> Result<Vec<HeadChunk>, LayoutError> {
    let mut chunks = Vec::new();
    let mut buf = String::new();
    let mut bracket_depth = 0_usize;

    loop {
        match cur.peek() {
            None => break,
            Some(b'\n' | b';' | b'}' | b'{') if bracket_depth == 0 => break,
            Some(b'#') if bracket_depth == 0 && (buf.is_empty() || buf.ends_with([' ', '\t'])) => {
                cur.skip_line_comment();
                break;
            }
            Some(b':') if bracket_depth == 0 => {
                // Keep URL schemes (`http://`) intact if ever unquoted in a key.
                let is_scheme = cur.peek_at(1) == Some(b'/') && cur.peek_at(2) == Some(b'/');
                if !is_scheme {
                    break;
                }
                if let Some(ch) = cur.advance_char() {
                    buf.push(ch);
                }
            }
            Some(q @ (b'"' | b'\'')) => {
                flush_buf(&mut buf, &mut chunks);
                let text = cur.read_quoted(q)?;
                chunks.push(HeadChunk::Quoted(text));
            }
            Some(b'(') if bracket_depth == 0 => {
                flush_buf(&mut buf, &mut chunks);
                let group = read_balanced_group(cur, b'(', b')')?;
                chunks.push(HeadChunk::Group(group));
            }
            Some(b'[') => {
                bracket_depth = bracket_depth.saturating_add(1);
                if let Some(ch) = cur.advance_char() {
                    buf.push(ch);
                }
            }
            Some(b']') => {
                bracket_depth = bracket_depth.saturating_sub(1);
                if let Some(ch) = cur.advance_char() {
                    buf.push(ch);
                }
            }
            Some(_) => {
                if let Some(ch) = cur.advance_char() {
                    buf.push(ch);
                }
            }
        }
    }
    flush_buf(&mut buf, &mut chunks);
    Ok(chunks)
}

fn flush_buf(buf: &mut String, chunks: &mut Vec<HeadChunk>) {
    if !buf.is_empty() {
        chunks.push(HeadChunk::Text(std::mem::take(buf)));
    }
}

fn read_balanced_group(cur: &mut Cursor<'_>, open: u8, close: u8) -> Result<String, LayoutError> {
    let start_line = cur.line;
    let mut depth = 0_usize;
    let mut out = String::new();
    loop {
        let Some(b) = cur.peek() else {
            return Err(LayoutError::Parse {
                line: start_line,
                message: "unclosed group delimiter in statement head".to_owned(),
            });
        };
        if b == b'"' || b == b'\'' {
            let q_char = char::from(b);
            let s = cur.read_quoted(b)?;
            out.push(q_char);
            out.push_str(&s);
            out.push(q_char);
            continue;
        }
        let Some(ch) = cur.advance_char() else {
            return Err(LayoutError::Parse {
                line: start_line,
                message: "unclosed group delimiter in statement head".to_owned(),
            });
        };
        out.push(ch);
        if b == open {
            depth = depth.saturating_add(1);
        } else if b == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Ok(out);
            }
        }
    }
}

fn read_value(cur: &mut Cursor<'_>) -> Result<AstValue, LayoutError> {
    cur.skip_horizontal_ws();
    match cur.peek() {
        Some(q @ (b'"' | b'\'')) => {
            let text = cur.read_quoted(q)?;
            Ok(AstValue::Scalar {
                text,
                is_block_string: false,
            })
        }
        Some(b'|') => {
            let text = cur.read_pipe_block()?;
            Ok(AstValue::Scalar {
                text,
                is_block_string: true,
            })
        }
        Some(b'[') => {
            let items = read_array_value(cur)?;
            Ok(AstValue::Array(items))
        }
        _ => {
            let raw = read_unquoted_value_text(cur)?;
            Ok(AstValue::Scalar {
                text: raw,
                is_block_string: false,
            })
        }
    }
}

fn read_array_value(cur: &mut Cursor<'_>) -> Result<Vec<String>, LayoutError> {
    let start_line = cur.line;
    cur.advance_byte(); // `[`
    let mut items = Vec::new();
    let mut buf = String::new();
    loop {
        match cur.peek() {
            None => {
                return Err(LayoutError::Parse {
                    line: start_line,
                    message: "unclosed `[` array literal".to_owned(),
                });
            }
            Some(b']') => {
                cur.advance_byte();
                let trimmed = buf.trim();
                if !trimmed.is_empty() {
                    items.push(trimmed.to_owned());
                }
                return Ok(items);
            }
            Some(b';' | b'\n' | b',') => {
                cur.advance_byte();
                let trimmed = buf.trim();
                if !trimmed.is_empty() {
                    items.push(trimmed.to_owned());
                }
                buf.clear();
            }
            Some(q @ (b'"' | b'\'')) => {
                let s = cur.read_quoted(q)?;
                buf.push_str(&s);
            }
            Some(b'#') => cur.skip_line_comment(),
            Some(_) => {
                if let Some(ch) = cur.advance_char() {
                    buf.push(ch);
                }
            }
        }
    }
}

fn read_unquoted_value_text(cur: &mut Cursor<'_>) -> Result<String, LayoutError> {
    let mut out = String::new();
    loop {
        match cur.peek() {
            None | Some(b'\n' | b';' | b'}' | b'{') => break,
            Some(b'#') if out.is_empty() || out.ends_with([' ', '\t']) => {
                cur.skip_line_comment();
                break;
            }
            Some(q @ (b'"' | b'\'')) if out.trim().is_empty() => {
                return cur.read_quoted(q);
            }
            Some(_) => {
                if let Some(ch) = cur.advance_char() {
                    out.push(ch);
                }
            }
        }
    }
    Ok(out.trim().to_owned())
}

fn is_edge_group_or_glob(chunks: &[HeadChunk]) -> bool {
    chunks.iter().any(|c| match c {
        HeadChunk::Text(t) => t.contains('*'),
        HeadChunk::Group(g) => {
            g.contains('*') || g.contains("->") || g.contains("<-") || g.contains("--")
        }
        HeadChunk::Quoted(_) => false,
    })
}

fn build_stmt(
    line: usize,
    chunks: &[HeadChunk],
    value: Option<AstValue>,
    block: Option<Vec<AstStmt>>,
) -> Result<Option<AstStmt>, LayoutError> {
    if chunks.is_empty() {
        return Ok(None);
    }

    if is_edge_group_or_glob(chunks) {
        return Ok(Some(AstStmt::Glob { line }));
    }

    // Split head chunks into hops separated by `<->`, `->`, `<-`, `--`.
    let mut hops: Vec<(Option<EdgeOp>, Vec<HeadChunk>)> = Vec::new();
    let mut current_op: Option<EdgeOp> = None;
    let mut current_chunks: Vec<HeadChunk> = Vec::new();

    for chunk in chunks {
        match chunk {
            HeadChunk::Quoted(q) => current_chunks.push(HeadChunk::Quoted(q.clone())),
            HeadChunk::Group(g) => current_chunks.push(HeadChunk::Group(g.clone())),
            HeadChunk::Text(t) => {
                split_text_by_edge_ops(t, &mut current_op, &mut current_chunks, &mut hops);
            }
        }
    }
    hops.push((current_op, current_chunks));

    if hops.len() >= 2 {
        let mut chain = Vec::with_capacity(hops.len());
        for (op, ch) in hops {
            let path = extract_dotted_path(&ch);
            if path.is_empty() {
                return Err(LayoutError::Parse {
                    line,
                    message: "empty endpoint in edge statement".to_owned(),
                });
            }
            chain.push(AstEdgeHop {
                op_from_prev: op,
                path,
            });
        }
        let label = match value {
            Some(AstValue::Scalar { text, .. }) => Some(text),
            Some(AstValue::Array(items)) => Some(items.join(", ")),
            None => None,
        };
        return Ok(Some(AstStmt::Edge {
            line,
            chain,
            label,
            block,
        }));
    }

    let path = hops
        .first()
        .map_or_default(|(_, ch)| extract_dotted_path(ch));
    if path.is_empty() {
        return Ok(None);
    }

    Ok(Some(AstStmt::Assign {
        line,
        path,
        value,
        block,
    }))
}

fn split_text_by_edge_ops(
    text: &str,
    current_op: &mut Option<EdgeOp>,
    current_chunks: &mut Vec<HeadChunk>,
    hops: &mut Vec<(Option<EdgeOp>, Vec<HeadChunk>)>,
) {
    let bytes = text.as_bytes();
    let mut start = 0_usize;
    let mut i = 0_usize;
    while i < bytes.len() {
        let op_match = if text.get(i..i.saturating_add(3)) == Some("<->") {
            Some((EdgeOp::Both, 3))
        } else if text.get(i..i.saturating_add(2)) == Some("->") {
            Some((EdgeOp::Forward, 2))
        } else if text.get(i..i.saturating_add(2)) == Some("<-") {
            Some((EdgeOp::Backward, 2))
        } else if text.get(i..i.saturating_add(2)) == Some("--") {
            Some((EdgeOp::Undirected, 2))
        } else {
            None
        };

        if let Some((op, len)) = op_match {
            if let Some(slice) = text.get(start..i)
                && !slice.is_empty()
            {
                current_chunks.push(HeadChunk::Text(slice.to_owned()));
            }
            hops.push((*current_op, std::mem::take(current_chunks)));
            *current_op = Some(op);
            i = i.saturating_add(len);
            start = i;
        } else {
            i = i.saturating_add(1);
        }
    }
    if let Some(tail) = text.get(start..)
        && !tail.is_empty()
    {
        current_chunks.push(HeadChunk::Text(tail.to_owned()));
    }
}

fn extract_dotted_path(chunks: &[HeadChunk]) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = String::new();

    for chunk in chunks {
        match chunk {
            HeadChunk::Quoted(q) => {
                if current.trim().is_empty() {
                    current.push_str(q);
                } else {
                    let combined = format!("{}{q}", current.trim_end());
                    current = combined;
                }
            }
            HeadChunk::Group(g) => {
                current.push_str(g);
            }
            HeadChunk::Text(t) => {
                for ch in t.chars() {
                    if ch == '.' {
                        let seg = current.trim();
                        if !seg.is_empty() {
                            path.push(seg.to_owned());
                        }
                        current.clear();
                    } else {
                        current.push(ch);
                    }
                }
            }
        }
    }
    let tail = current.trim();
    if !tail.is_empty() {
        path.push(tail.to_owned());
    }
    path
}
