//! IDE-grade virtualized multi-line document engine (`CodeDocument`):
//! - `O(1)` line lookup & `O(log L)` byte->(line, col) indexing for 100k+ line files;
//! - multi-cursor editing with automatic overlap merging and atomic Undo/Redo;
//! - dirty-line incremental shaping cache (`O(visible)` viewport shaping);
//! - zero-dependency lexical syntax highlighting (Rust, `.iney` DSL, JSON, TOML) and diagnostic layers.

mod editing;
mod highlight;
mod navigation;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ops::Range;

use crate::{ShapedText, TextAlign, TextEngine, TextStyle, TextWrap};

pub use highlight::{
    SyntaxPalette, highlight_iney_line, highlight_json_line, highlight_line, highlight_rust_line,
    highlight_toml_line, line_to_rich_text,
};

/// Cursor navigation direction for [`CodeDocument::move_cursors`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDir {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    PageUp(usize),
    PageDown(usize),
}

/// Built-in syntax highlighting language modes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SyntaxLanguage {
    Rust,
    Iney,
    Json,
    Toml,
    #[default]
    Plain,
}

impl SyntaxLanguage {
    /// Detects the syntax language from a file extension (case-insensitive, with or without `.`).
    #[must_use]
    pub fn from_extension(ext: &str) -> Self {
        let e = ext.trim_start_matches('.').to_ascii_lowercase();
        match e.as_str() {
            "rs" => Self::Rust,
            "iney" => Self::Iney,
            "json" => Self::Json,
            "toml" => Self::Toml,
            _ => Self::Plain,
        }
    }

    /// Detects the syntax language from a file name or path.
    #[must_use]
    pub fn from_path(path: &str) -> Self {
        path.rsplit_once('.')
            .map_or(Self::Plain, |(_, ext)| Self::from_extension(ext))
    }

    /// Default single-line comment prefix for `Ctrl+/` toggling.
    #[must_use]
    pub const fn comment_prefix(self) -> &'static str {
        match self {
            Self::Toml => "#",
            Self::Rust | Self::Iney | Self::Json | Self::Plain => "//",
        }
    }

    /// Human-readable display label (e.g. for IDE status bars).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Iney => "Iney DSL",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Plain => "Plain Text",
        }
    }
}

/// A single text cursor or selection (`anchor == head` means collapsed caret).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub anchor: usize,
    pub head: usize,
}

impl Cursor {
    #[must_use]
    pub const fn caret(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    #[must_use]
    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    #[must_use]
    pub const fn is_collapsed(self) -> bool {
        self.anchor == self.head
    }

    #[must_use]
    pub const fn start(self) -> usize {
        if self.anchor <= self.head {
            self.anchor
        } else {
            self.head
        }
    }

    #[must_use]
    pub const fn end(self) -> usize {
        if self.anchor >= self.head {
            self.anchor
        } else {
            self.head
        }
    }
}

/// Semantic token category emitted by syntax highlighters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxKind {
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Attribute,
    Tag,
    Property,
    Operator,
    Macro,
}

/// Byte-range syntax highlight span within a [`CodeDocument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: SyntaxKind,
}

/// Severity level for inline editor diagnostics (LSP / compiler / validator).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

/// Inline diagnostic squiggle/message attached to a byte range in a [`CodeDocument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone)]
struct UndoSnapshot {
    text: String,
    cursors: Vec<Cursor>,
}

const MAX_UNDO_DEPTH: usize = 256;

/// Multi-line IDE document supporting multi-cursor editing, incremental line shaping,
/// syntax highlight spans, and inline diagnostics.
pub struct CodeDocument {
    text: String,
    /// Cumulative UTF-8 byte start of every line (`line_starts[0] == 0`, len >= 1).
    line_starts: Vec<usize>,
    cursors: Vec<Cursor>,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    version: u64,
    dirty_lines: Option<Range<usize>>,
    diagnostics: Vec<Diagnostic>,
    /// Incremental per-line shaped text cache `(line_index -> (line_hash, width_q, ShapedText))`.
    line_cache: HashMap<usize, (u64, i32, ShapedText)>,
}

impl std::fmt::Debug for CodeDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeDocument")
            .field("bytes", &self.text.len())
            .field("lines", &self.line_starts.len())
            .field("cursors", &self.cursors.len())
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Default for CodeDocument {
    fn default() -> Self {
        Self::new("")
    }
}

impl CodeDocument {
    /// Creates a new multi-line document from `initial` UTF-8 text.
    #[must_use]
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let line_starts = compute_line_starts(&text);
        let line_count = line_starts.len();
        Self {
            text,
            line_starts,
            cursors: vec![Cursor::caret(0)],
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            version: 1,
            dirty_lines: Some(0..line_count),
            diagnostics: Vec::new(),
            line_cache: HashMap::new(),
        }
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Returns the byte range of `line` (excluding trailing `\n` / `\r\n`).
    #[must_use]
    pub fn line_range(&self, line: usize) -> Option<Range<usize>> {
        let start = *self.line_starts.get(line)?;
        let raw_end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len());
        let mut end = raw_end;
        if end > start && self.text.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && self.text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        Some(start..end)
    }

    /// Returns the byte range of `line` including its trailing `\n` / `\r\n` if present.
    #[must_use]
    pub fn line_full_range(&self, line: usize) -> Option<Range<usize>> {
        let start = *self.line_starts.get(line)?;
        let end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len());
        Some(start..end)
    }

    /// Returns the slice of `line` (without trailing line ending) in `O(1)`.
    #[must_use]
    pub fn line_str(&self, line: usize) -> Option<&str> {
        let range = self.line_range(line)?;
        Some(&self.text[range])
    }

    /// Converts a UTF-8 byte offset to `(line_index, column_bytes)` in `O(log L)`.
    #[must_use]
    pub fn byte_to_line_col(&self, byte: usize) -> (usize, usize) {
        let clamped = self.clamp_char_boundary(byte);
        let idx = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        (idx, clamped - self.line_starts[idx])
    }

    /// Converts `(line, col_bytes)` to a valid UTF-8 byte offset.
    #[must_use]
    pub fn line_col_to_byte(&self, line: usize, col_bytes: usize) -> usize {
        let line_idx = line.min(self.line_starts.len().saturating_sub(1));
        let Some(range) = self.line_range(line_idx) else {
            return 0;
        };
        let target = range.start.saturating_add(col_bytes).min(range.end);
        self.clamp_char_boundary(target)
    }

    /// Computes the exact range of lines visible in a scrolled viewport (for `O(visible)` rendering).
    #[must_use]
    pub fn visible_line_range(
        &self,
        scroll_y: f32,
        viewport_h: f32,
        line_height: f32,
        overscan: usize,
    ) -> Range<usize> {
        let lh = line_height.max(1.0);
        let first = ((scroll_y.max(0.0) / lh).floor() as usize).saturating_sub(overscan);
        let visible_count = ((viewport_h.max(0.0) / lh).ceil() as usize)
            .saturating_add(overscan.saturating_mul(2))
            .saturating_add(1);
        let total = self.line_count();
        let start = first.min(total);
        let end = start.saturating_add(visible_count).min(total);
        start..end
    }

    #[must_use]
    pub fn cursors(&self) -> &[Cursor] {
        &self.cursors
    }

    /// Returns the primary cursor (first active cursor; always present).
    #[must_use]
    pub fn primary_cursor(&self) -> Cursor {
        self.cursors.first().copied().unwrap_or(Cursor::caret(0))
    }

    /// Returns the primary caret's `(line_index, col_bytes)` (0-based).
    #[must_use]
    pub fn primary_line_col(&self) -> (usize, usize) {
        self.byte_to_line_col(self.primary_cursor().head)
    }

    /// Returns the primary caret's `(line_index, col_chars)` (0-based UTF-8 scalar count).
    #[must_use]
    pub fn primary_line_col_chars(&self) -> (usize, usize) {
        let (line, col_bytes) = self.primary_line_col();
        let line_text = self.line_str(line).unwrap_or("");
        let clamped = clamp_boundary(line_text, col_bytes);
        (line, line_text[..clamped].chars().count())
    }

    /// Converts a `(line, col_chars)` UTF-8 character column into a document byte offset.
    #[must_use]
    pub fn line_col_chars_to_byte(&self, line: usize, col_chars: usize) -> usize {
        let line_idx = line.min(self.line_starts.len().saturating_sub(1));
        let Some(range) = self.line_range(line_idx) else {
            return 0;
        };
        let slice = &self.text[range.clone()];
        let col_bytes = slice
            .char_indices()
            .nth(col_chars)
            .map_or(slice.len(), |(idx, _)| idx);
        range.start + col_bytes
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Replaces the inline diagnostics layer (e.g. from `.iney` LSP or compiler output).
    pub fn set_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) {
        self.diagnostics = diagnostics;
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Returns all diagnostics overlapping `line`.
    #[must_use]
    pub fn diagnostics_for_line(&self, line: usize) -> Vec<&Diagnostic> {
        let Some(range) = self.line_range(line) else {
            return Vec::new();
        };
        self.diagnostics
            .iter()
            .filter(|d| {
                if d.range.start == d.range.end {
                    d.range.start >= range.start && d.range.start <= range.end
                } else {
                    d.range.start <= range.end && d.range.end > range.start
                }
            })
            .collect()
    }

    /// Returns and clears the dirty line range accumulated since the last incremental pass.
    pub fn take_dirty_lines(&mut self) -> Option<Range<usize>> {
        self.dirty_lines.take()
    }

    /// Incrementally shapes ONLY the requested `visible_lines`, reusing cached [`ShapedText`] for
    /// unchanged lines. Returns the number of lines actually re-shaped.
    pub fn shape_visible_lines(
        &mut self,
        engine: &mut TextEngine,
        style: &TextStyle,
        max_width: Option<f32>,
        scale_factor: f32,
        visible_lines: Range<usize>,
    ) -> usize {
        let width_q = max_width.map_or(-1, |w| (w * 4.0).round() as i32);
        let base_hash = style_cache_hash(style, scale_factor);
        let end = visible_lines.end.min(self.line_count());
        let start = visible_lines.start.min(end);
        let mut shaped_count = 0;

        for line_idx in start..end {
            let line = self.line_str(line_idx).unwrap_or("");
            let hash = fnv1a_64_seeded(base_hash, line.as_bytes());
            let hit = self
                .line_cache
                .get(&line_idx)
                .is_some_and(|(h, wq, _)| *h == hash && *wq == width_q);
            if !hit {
                let shaped = engine.shape(line, style, max_width, scale_factor);
                self.line_cache.insert(line_idx, (hash, width_q, shaped));
                shaped_count += 1;
            }
        }
        // Evict stale entries well outside the document bounds.
        let total = self.line_count();
        self.line_cache.retain(|&idx, _| idx < total);
        shaped_count
    }

    /// Retrieves a cached shaped line populated by [`Self::shape_visible_lines`].
    #[must_use]
    pub fn shaped_line(&self, line: usize) -> Option<&ShapedText> {
        self.line_cache.get(&line).map(|(_, _, s)| s)
    }

    fn touched_lines(&self) -> Vec<usize> {
        let mut lines = Vec::new();
        for c in &self.cursors {
            let start_line = self.byte_to_line_col(c.start()).0;
            let end_line = self.byte_to_line_col(c.end()).0;
            for line in start_line..=end_line {
                lines.push(line);
            }
        }
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    fn push_undo(&mut self) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoSnapshot {
            text: self.text.clone(),
            cursors: self.cursors.clone(),
        });
    }

    fn after_text_mutation(&mut self, dirty_from_line: usize) {
        self.line_starts = compute_line_starts(&self.text);
        self.normalize_cursors();
        self.version = self.version.wrapping_add(1);
        let total = self.line_starts.len();
        let start = dirty_from_line.min(total);
        self.dirty_lines = Some(match self.dirty_lines.take() {
            Some(prev) => prev.start.min(start)..total,
            None => start..total,
        });
        // Invalidate shaped cache only from the first mutated line onwards!
        self.line_cache.retain(|&idx, _| idx < start);
    }

    fn normalize_cursors(&mut self) {
        let len = self.text.len();
        for c in &mut self.cursors {
            c.anchor = clamp_boundary(&self.text, c.anchor.min(len));
            c.head = clamp_boundary(&self.text, c.head.min(len));
        }
        self.cursors.sort_by_key(|c| (c.start(), c.end()));
        let mut merged: Vec<Cursor> = Vec::with_capacity(self.cursors.len());
        for c in self.cursors.drain(..) {
            if let Some(last) = merged.last_mut()
                && c.start() <= last.end()
            {
                let new_start = last.start().min(c.start());
                let new_end = last.end().max(c.end());
                *last = if last.head >= last.anchor {
                    Cursor::new(new_start, new_end)
                } else {
                    Cursor::new(new_end, new_start)
                };
            } else {
                merged.push(c);
            }
        }
        if merged.is_empty() {
            merged.push(Cursor::caret(0));
        }
        self.cursors = merged;
    }

    fn clamp_char_boundary(&self, idx: usize) -> usize {
        clamp_boundary(&self.text, idx)
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0_usize];
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn clamp_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len()).saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.saturating_add(1).min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[inline]
fn fnv1a_64_seeded(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn style_cache_hash(style: &TextStyle, scale_factor: f32) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    h = fnv1a_64_seeded(h, style.family.as_bytes());
    h = fnv1a_64_seeded(h, &style.size.to_bits().to_le_bytes());
    h = fnv1a_64_seeded(h, &style.weight.to_le_bytes());
    h = fnv1a_64_seeded(h, &style.line_height.to_bits().to_le_bytes());
    h = fnv1a_64_seeded(h, &style.color.r.to_bits().to_le_bytes());
    h = fnv1a_64_seeded(h, &style.color.g.to_bits().to_le_bytes());
    h = fnv1a_64_seeded(h, &style.color.b.to_bits().to_le_bytes());
    h = fnv1a_64_seeded(h, &style.color.a.to_bits().to_le_bytes());
    let wrap_tag: u8 = match style.wrap {
        TextWrap::Normal => 0,
        TextWrap::Balance => 1,
        TextWrap::Pretty => 2,
        TextWrap::NoWrap => 3,
    };
    let align_tag: u8 = match style.align {
        TextAlign::Start => 0,
        TextAlign::Center => 1,
        TextAlign::End => 2,
    };
    h = fnv1a_64_seeded(h, &[wrap_tag, align_tag, u8::from(style.trim_vertical_box)]);
    h = fnv1a_64_seeded(h, &scale_factor.max(0.5).to_bits().to_le_bytes());
    fnv1a_64_seeded(h, &[0xFF])
}
