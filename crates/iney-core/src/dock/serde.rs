use std::fmt::Write as _;
use std::io;

use super::{DockNode, DockTab, DockTree, PaneId, SplitAxis, SplitId, clamp_ratio};

impl DockTree {
    /// Serializes the docking workspace layout to compact JSON (ready for `iney-storage::KvStore`).
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "{{\"next_pane_id\":{},\"next_split_id\":{},\"root\":",
            self.next_pane_id, self.next_split_id
        );
        match &self.root {
            Some(node) => encode_node_json(node, &mut out),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }

    /// Restores a docking workspace layout from JSON produced by [`Self::to_json`].
    pub fn from_json(raw: &str) -> io::Result<Self> {
        let mut p = JsonCursor::new(raw);
        let tree = p.parse_tree()?;
        p.skip_ws();
        if !p.is_eof() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "trailing bytes after DockTree JSON",
            ));
        }
        Ok(tree)
    }
}

fn push_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_node_json(node: &DockNode, out: &mut String) {
    match node {
        DockNode::Tabs { id, tabs, active } => {
            let _ = write!(
                out,
                "{{\"type\":\"tabs\",\"id\":{},\"active\":{},\"tabs\":[",
                id.get(),
                active
            );
            for (i, t) in tabs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str("{\"id\":");
                push_json_str(&t.id, out);
                out.push_str(",\"title\":");
                push_json_str(&t.title, out);
                let _ = write!(out, ",\"closable\":{}}}", t.closable);
            }
            out.push_str("]}");
        }
        DockNode::Split {
            id,
            axis,
            ratio,
            first,
            second,
        } => {
            let ax = match axis {
                SplitAxis::Horizontal => "h",
                SplitAxis::Vertical => "v",
            };
            let _ = write!(
                out,
                "{{\"type\":\"split\",\"id\":{},\"axis\":\"{}\",\"ratio\":{:.4},\"first\":",
                id.get(),
                ax,
                clamp_ratio(*ratio)
            );
            encode_node_json(first, out);
            out.push_str(",\"second\":");
            encode_node_json(second, out);
            out.push('}');
        }
    }
}

fn max_ids(node: &DockNode) -> (u32, u32) {
    match node {
        DockNode::Tabs { id, .. } => (id.get(), 0),
        DockNode::Split {
            id, first, second, ..
        } => {
            let (p1, s1) = max_ids(first);
            let (p2, s2) = max_ids(second);
            (p1.max(p2), id.get().max(s1).max(s2))
        }
    }
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    const fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, expected: u8) -> io::Result<()> {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "expected '{}' in DockTree JSON at {}",
                    expected as char, self.pos
                ),
            ))
        }
    }

    fn parse_hex4(&mut self) -> io::Result<u16> {
        let slice = self
            .pos
            .checked_add(4)
            .and_then(|end| self.bytes.get(self.pos..end))
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated \\u escape"))?;
        let hex = std::str::from_utf8(slice)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid \\u escape"))?;
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid hex in \\u escape"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_str(&mut self) -> io::Result<String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                let esc = *self.bytes.get(self.pos).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "truncated escape")
                })?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        match code {
                            0xD800..=0xDBFF => {
                                if !self.bytes[self.pos..].starts_with(b"\\u") {
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "unpaired high surrogate in JSON string",
                                    ));
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "invalid low surrogate in JSON string",
                                    ));
                                }
                                let cp = 0x0001_0000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let ch = char::from_u32(cp).ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "invalid unicode scalar value",
                                    )
                                })?;
                                out.push(ch);
                            }
                            0xDC00..=0xDFFF => {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "unexpected low surrogate in JSON string",
                                ));
                            }
                            _ => {
                                let ch = char::from_u32(u32::from(code)).ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "invalid unicode scalar value",
                                    )
                                })?;
                                out.push(ch);
                            }
                        }
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unsupported JSON escape",
                        ));
                    }
                }
            } else {
                let start = self.pos - 1;
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b'"'
                    && self.bytes[self.pos] != b'\\'
                {
                    self.pos += 1;
                }
                let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf-8"))?;
                out.push_str(slice);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "unterminated string",
        ))
    }

    fn parse_num(&mut self) -> io::Result<f64> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len()
            && (self.bytes[self.pos].is_ascii_digit()
                || matches!(self.bytes[self.pos], b'-' | b'.' | b'e' | b'E' | b'+'))
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid number"))?;
        let val = s
            .parse::<f64>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid number"))?;
        if !val.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite number in DockTree JSON",
            ));
        }
        Ok(val)
    }

    fn parse_bool(&mut self) -> io::Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "expected bool"))
        }
    }

    fn parse_tree(&mut self) -> io::Result<DockTree> {
        self.expect(b'{')?;
        let mut next_pane_id = 1_u32;
        let mut next_split_id = 1_u32;
        let mut root = None;
        loop {
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_str()?;
            self.expect(b':')?;
            match key.as_str() {
                "next_pane_id" => next_pane_id = self.parse_num()? as u32,
                "next_split_id" => next_split_id = self.parse_num()? as u32,
                "root" => {
                    self.skip_ws();
                    if self.bytes[self.pos..].starts_with(b"null") {
                        self.pos += 4;
                        root = None;
                    } else {
                        root = Some(self.parse_node(0)?);
                    }
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected DockTree key '{key}'"),
                    ));
                }
            }
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        let (max_pane, max_split) = root.as_ref().map_or((0, 0), max_ids);
        Ok(DockTree {
            root,
            next_pane_id: next_pane_id.max(max_pane.saturating_add(1)).max(1),
            next_split_id: next_split_id.max(max_split.saturating_add(1)).max(1),
        })
    }

    fn parse_node(&mut self, depth: usize) -> io::Result<DockNode> {
        if depth > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "DockTree nesting exceeds 64 levels",
            ));
        }
        self.expect(b'{')?;
        let mut kind = String::new();
        let mut id = 0_u32;
        let mut active = 0_usize;
        let mut tabs = Vec::new();
        let mut axis = SplitAxis::Horizontal;
        let mut ratio = 0.5_f32;
        let mut first = None;
        let mut second = None;

        loop {
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_str()?;
            self.expect(b':')?;
            match key.as_str() {
                "type" => kind = self.parse_str()?,
                "id" => id = self.parse_num()? as u32,
                "active" => active = self.parse_num()? as usize,
                "tabs" => tabs = self.parse_tabs()?,
                "axis" => {
                    let s = self.parse_str()?;
                    axis = if s == "v" {
                        SplitAxis::Vertical
                    } else {
                        SplitAxis::Horizontal
                    };
                }
                "ratio" => ratio = clamp_ratio(self.parse_num()? as f32),
                "first" => first = Some(Box::new(self.parse_node(depth + 1)?)),
                "second" => second = Some(Box::new(self.parse_node(depth + 1)?)),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected DockNode key '{key}'"),
                    ));
                }
            }
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }

        match kind.as_str() {
            "tabs" => {
                let pane_id = PaneId::new(id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "DockNode tabs id must be >= 1")
                })?;
                let active = if tabs.is_empty() {
                    0
                } else {
                    active.min(tabs.len() - 1)
                };
                Ok(DockNode::Tabs {
                    id: pane_id,
                    tabs,
                    active,
                })
            }
            "split" => Ok(DockNode::Split {
                id: SplitId::new(id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "DockNode split id must be >= 1")
                })?,
                axis,
                ratio,
                first: first.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "split missing first child")
                })?,
                second: second.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "split missing second child")
                })?,
            }),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown DockNode type '{other}'"),
            )),
        }
    }

    fn parse_tabs(&mut self) -> io::Result<Vec<DockTab>> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        loop {
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            self.expect(b'{')?;
            let mut id = String::new();
            let mut title = String::new();
            let mut closable = true;
            loop {
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    break;
                }
                let k = self.parse_str()?;
                self.expect(b':')?;
                match k.as_str() {
                    "id" => id = self.parse_str()?,
                    "title" => title = self.parse_str()?,
                    "closable" => closable = self.parse_bool()?,
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("unexpected DockTab key '{k}'"),
                        ));
                    }
                }
                if self.peek() == Some(b',') {
                    self.pos += 1;
                }
            }
            out.push(DockTab {
                id,
                title,
                closable,
            });
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Ok(out)
    }
}
