//! LSP stdio framing, UTF-16 position indexing, and `file://` URI conversion.

use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use crate::json::JsonValue;

/// LSP 0-based UTF-16 position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }

    pub fn to_json(self) -> JsonValue {
        JsonValue::object([
            ("line", JsonValue::u32(self.line)),
            ("character", JsonValue::u32(self.character)),
        ])
    }
}

/// LSP range (start inclusive, end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

impl Range {
    pub const fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }

    pub fn to_json(self) -> JsonValue {
        JsonValue::object([("start", self.start.to_json()), ("end", self.end.to_json())])
    }
}

/// Fast line-start table for converting between UTF-8 byte offsets and LSP UTF-16 positions.
#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<usize>,
    total_len: usize,
}

impl LineIndex {
    /// Builds a line index for `text`.
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            line_starts,
            total_len: text.len(),
        }
    }

    /// Number of lines in the document.
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Returns the byte slice (excluding trailing `\r\n` or `\n`) of 0-based `line`.
    pub fn line_text<'a>(&self, text: &'a str, line: u32) -> &'a str {
        let idx = line as usize;
        let Some(&start) = self.line_starts.get(idx) else {
            return "";
        };
        let mut end = self
            .line_starts
            .get(idx + 1)
            .copied()
            .unwrap_or(self.total_len);
        if end > start && text.as_bytes().get(end - 1) == Some(&b'\n') {
            end -= 1;
        }
        if end > start && text.as_bytes().get(end - 1) == Some(&b'\r') {
            end -= 1;
        }
        &text[start..end]
    }

    /// Byte offset of the start of 0-based `line`.
    pub fn line_start_offset(&self, line: u32) -> usize {
        self.line_starts
            .get(line as usize)
            .copied()
            .unwrap_or(self.total_len)
    }

    /// Converts a UTF-8 byte offset into an LSP UTF-16 [`Position`].
    pub fn offset_to_position(&self, text: &str, byte_offset: usize) -> Position {
        let clamped = byte_offset.min(text.len());
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let slice = &text[line_start..clamped];
        let utf16_col: u32 = slice.chars().map(|c| c.len_utf16() as u32).sum();
        Position::new(line_idx as u32, utf16_col)
    }

    /// Converts an LSP UTF-16 [`Position`] into a UTF-8 byte offset.
    pub fn position_to_offset(&self, text: &str, pos: Position) -> usize {
        let idx = pos.line as usize;
        let Some(&start) = self.line_starts.get(idx) else {
            return text.len();
        };
        let line = self.line_text(text, pos.line);
        let mut utf16 = 0_u32;
        for (byte_i, ch) in line.char_indices() {
            if utf16 >= pos.character {
                return start + byte_i;
            }
            utf16 += ch.len_utf16() as u32;
        }
        start + line.len()
    }

    /// Converts a byte span `(start..end)` into an LSP [`Range`].
    pub fn span_to_range(&self, text: &str, start: usize, end: usize) -> Range {
        Range::new(
            self.offset_to_position(text, start),
            self.offset_to_position(text, end),
        )
    }

    /// Converts a byte column on a given 0-based line to UTF-16 column.
    pub fn byte_col_to_utf16(&self, text: &str, line: u32, byte_col: usize) -> u32 {
        let s = self.line_text(text, line);
        let clamped = byte_col.min(s.len());
        // Ensure char boundary.
        let mut boundary = clamped;
        while boundary > 0 && !s.is_char_boundary(boundary) {
            boundary -= 1;
        }
        s[..boundary].chars().map(|c| c.len_utf16() as u32).sum()
    }
}

/// Reads a single `Content-Length:` framed JSON-RPC 2.0 LSP message.
pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let n = reader.read_line(&mut header_line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = header_line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("Content-Length")
        {
            content_length = v.trim().parse::<usize>().ok();
        }
    }
    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;
    if len > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LSP message exceeds 16 MiB safety limit",
        ));
    }
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body)?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 LSP body"))
}

/// Writes a single `Content-Length:` framed JSON-RPC 2.0 LSP message.
pub fn write_lsp_message<W: Write>(writer: &mut W, json_body: &str) -> io::Result<()> {
    write!(
        writer,
        "Content-Length: {}\r\n\r\n{}",
        json_body.len(),
        json_body
    )?;
    writer.flush()
}

/// Converts a `file://` URI into a local filesystem [`PathBuf`] (with percent-decoding).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let decoded = percent_decode(raw);
    Some(PathBuf::from(decoded))
}

/// Converts a local filesystem [`Path`] into a `file://` URI.
pub fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::with_capacity(s.len() + 7);
    out.push_str("file://");
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(b as char);
            }
            other => {
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}
