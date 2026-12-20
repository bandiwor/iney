//! IDE-grade virtualized multi-line document engine (`CodeDocument`):
//! - `O(1)` line lookup & `O(log L)` byte->(line, col) indexing for 100k+ line files;
//! - multi-cursor editing with automatic overlap merging and atomic Undo/Redo;
//! - dirty-line incremental shaping cache (`O(visible)` viewport shaping);
//! - zero-dependency lexical syntax highlighting (Rust & `.iney` DSL) and diagnostic layers.

use std::collections::HashMap;
use std::ops::Range;

use crate::{ShapedText, TextEngine, TextStyle};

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
        let visible_count = ((viewport_h.max(0.0) / lh).ceil() as usize) + overscan * 2 + 1;
        let total = self.line_count();
        let start = first.min(total);
        let end = start.saturating_add(visible_count).min(total);
        start..end
    }

    #[must_use]
    pub fn cursors(&self) -> &[Cursor] {
        &self.cursors
    }

    /// Resets selection to a single caret at `byte_pos`.
    pub fn set_cursor(&mut self, byte_pos: usize) {
        let pos = self.clamp_char_boundary(byte_pos);
        self.cursors.clear();
        self.cursors.push(Cursor::caret(pos));
    }

    /// Adds a secondary cursor/selection and merges overlapping cursors automatically.
    pub fn add_cursor(&mut self, cursor: Cursor) {
        let anchor = self.clamp_char_boundary(cursor.anchor);
        let head = self.clamp_char_boundary(cursor.head);
        self.cursors.push(Cursor::new(anchor, head));
        self.normalize_cursors();
    }

    /// Adds a secondary collapsed caret at `(line, col_bytes)`.
    pub fn add_cursor_at_line_col(&mut self, line: usize, col_bytes: usize) {
        let pos = self.line_col_to_byte(line, col_bytes);
        self.add_cursor(Cursor::caret(pos));
    }

    /// Drops all secondary cursors, keeping only the primary cursor.
    pub fn clear_secondary_cursors(&mut self) {
        self.cursors.truncate(1);
        if self.cursors.is_empty() {
            self.cursors.push(Cursor::caret(0));
        }
    }

    /// Inserts `inserted` simultaneously at EVERY active cursor (replacing selections),
    /// recording a single atomic undo entry.
    pub fn insert_all(&mut self, inserted: &str) {
        self.push_undo();
        self.normalize_cursors();

        let first_edit_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_edit_byte).0;

        // Apply edits back-to-front so earlier byte offsets stay valid while mutating `self.text`.
        let mut deltas: Vec<(usize, usize, isize)> = Vec::with_capacity(self.cursors.len());
        for c in self.cursors.iter().rev() {
            let start = c.start();
            let end = c.end();
            self.text.replace_range(start..end, inserted);
            let removed = end - start;
            let delta = (inserted.len() as isize) - (removed as isize);
            deltas.push((start, removed, delta));
        }
        deltas.reverse();

        // Update every cursor position cumulatively left-to-right.
        let mut cumulative: isize = 0;
        for (cursor, (orig_start, _removed, delta)) in self.cursors.iter_mut().zip(deltas) {
            let new_pos = ((orig_start as isize) + cumulative + (inserted.len() as isize)) as usize;
            *cursor = Cursor::caret(new_pos);
            cumulative += delta;
        }
        self.after_text_mutation(first_line);
    }

    /// Deletes the active selection or the previous UTF-8 character at EVERY cursor atomically.
    pub fn backspace_all(&mut self) {
        self.push_undo();
        self.normalize_cursors();
        let first_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_byte).0;

        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            if !c.is_collapsed() {
                ranges.push(c.start()..c.end());
            } else if c.head > 0 {
                let prev = prev_char_boundary(&self.text, c.head);
                ranges.push(prev..c.head);
            } else {
                ranges.push(0..0);
            }
        }
        // Merge overlapping deletion ranges before applying back-to-front.
        let merged = merge_ranges(ranges);
        for r in merged.iter().rev() {
            if r.start < r.end {
                self.text.replace_range(r.clone(), "");
            }
        }

        let mut new_cursors = Vec::with_capacity(merged.len());
        let mut removed_so_far = 0_usize;
        for r in merged {
            let pos = r.start.saturating_sub(removed_so_far);
            new_cursors.push(Cursor::caret(pos));
            removed_so_far += r.end - r.start;
        }
        self.cursors = new_cursors;
        self.after_text_mutation(first_line);
    }

    /// Deletes the active selection or the next UTF-8 character at EVERY cursor atomically.
    pub fn delete_all(&mut self) {
        self.push_undo();
        self.normalize_cursors();
        let first_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_byte).0;

        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            if !c.is_collapsed() {
                ranges.push(c.start()..c.end());
            } else if c.head < self.text.len() {
                let next = next_char_boundary(&self.text, c.head);
                ranges.push(c.head..next);
            } else {
                ranges.push(c.head..c.head);
            }
        }
        let merged = merge_ranges(ranges);
        for r in merged.iter().rev() {
            if r.start < r.end {
                self.text.replace_range(r.clone(), "");
            }
        }

        let mut new_cursors = Vec::with_capacity(merged.len());
        let mut removed_so_far = 0_usize;
        for r in merged {
            let pos = r.start.saturating_sub(removed_so_far);
            new_cursors.push(Cursor::caret(pos));
            removed_so_far += r.end - r.start;
        }
        self.cursors = new_cursors;
        self.after_text_mutation(first_line);
    }

    /// Reverts the last multi-cursor edit atomically.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(UndoSnapshot {
            text: self.text.clone(),
            cursors: self.cursors.clone(),
        });
        self.text = prev.text;
        self.cursors = prev.cursors;
        self.after_text_mutation(0);
        true
    }

    /// Reapplies the last undone multi-cursor edit atomically.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(UndoSnapshot {
            text: self.text.clone(),
            cursors: self.cursors.clone(),
        });
        self.text = next.text;
        self.cursors = next.cursors;
        self.after_text_mutation(0);
        true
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
            .filter(|d| d.range.start <= range.end && d.range.end >= range.start)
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
        let end = visible_lines.end.min(self.line_count());
        let start = visible_lines.start.min(end);
        let mut shaped_count = 0;

        for line_idx in start..end {
            let line = self.line_str(line_idx).unwrap_or("");
            let hash = fnv1a_64(line.as_bytes());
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

/// Zero-dependency lexical syntax highlighter for a single line of **Rust** source code.
#[must_use]
pub fn highlight_rust_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "else", "enum", "extern",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where", "while",
    ];

    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            spans.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + bytes.len()),
                kind: SyntaxKind::Comment,
            });
            break;
        }
        // Attribute `#[...]`
        if b == b'#' && (bytes.get(i + 1) == Some(&b'[') || bytes.get(i + 1) == Some(&b'!')) {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b']' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Attribute,
            });
            continue;
        }
        // Double-quoted string literal
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::String,
            });
            continue;
        }
        // Numeric literal
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Number,
            });
            continue;
        }
        // Identifier / keyword / macro! / CamelCase type
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            if bytes.get(i) == Some(&b'!') {
                i += 1;
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Macro,
                });
            } else if KEYWORDS.contains(&word) {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Keyword,
                });
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Type,
                });
            }
            continue;
        }
        i += 1;
    }
    spans
}

/// Zero-dependency lexical syntax highlighter for a single line of **`.iney` DSL**.
#[must_use]
pub fn highlight_iney_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let trimmed_start = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_start..];
    let mut spans = Vec::new();

    if trimmed.is_empty() {
        return spans;
    }
    if trimmed.starts_with("//") {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + line.len()),
            kind: SyntaxKind::Comment,
        });
        return spans;
    }
    // Check `prop: value` vs tag line (`col`, `button`, `@nav = ...`, `@t(...)`).
    if let Some(colon_rel) = trimmed.find(':') {
        let key = trimmed[..colon_rel].trim();
        let valid_prop = !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@'));
        if valid_prop {
            spans.push(HighlightSpan {
                range: (base_offset + trimmed_start)..(base_offset + trimmed_start + colon_rel),
                kind: SyntaxKind::Property,
            });
            // Highlight strings & numbers in the property value tail.
            let val_base = trimmed_start + colon_rel + 1;
            spans.extend(highlight_rust_line(
                &line[val_base..],
                base_offset + val_base,
            ));
            return spans;
        }
    }

    // Tag identifier at start of line
    let tag_len = trimmed
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    if tag_len > 0 {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + trimmed_start + tag_len),
            kind: SyntaxKind::Tag,
        });
        let rest_off = trimmed_start + tag_len;
        spans.extend(highlight_rust_line(
            &line[rest_off..],
            base_offset + rest_off,
        ));
    }
    spans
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
    let mut i = idx.saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = (idx + 1).min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if let Some(last) = out.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            out.push(r);
        }
    }
    out
}

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_cursor_editing_undo_redo_and_incremental_shaping() {
        let mut doc = CodeDocument::new("let alpha = 1;\nlet beta = 2;\nlet gamma = 3;");
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line_str(1), Some("let beta = 2;"));
        assert_eq!(doc.byte_to_line_col(doc.line_col_to_byte(2, 4)), (2, 4));

        // Place 3 simultaneous cursors right after `let ` on all 3 lines!
        doc.set_cursor(4);
        doc.add_cursor_at_line_col(1, 4);
        doc.add_cursor_at_line_col(2, 4);
        assert_eq!(doc.cursors().len(), 3);

        doc.insert_all("mut ");
        assert_eq!(
            doc.text(),
            "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
        );

        // Atomic backspace across all 3 cursors removes the space after `mut`.
        doc.backspace_all();
        assert_eq!(
            doc.text(),
            "let mutalpha = 1;\nlet mutbeta = 2;\nlet mutgamma = 3;"
        );

        // Atomic undo restores both edits cleanly!
        assert!(doc.undo());
        assert_eq!(
            doc.text(),
            "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
        );
        assert!(doc.undo());
        assert_eq!(doc.text(), "let alpha = 1;\nlet beta = 2;\nlet gamma = 3;");
        assert!(doc.redo());
        assert_eq!(
            doc.text(),
            "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
        );

        // Incremental shaping shapes visible lines once, then reuses cache on unchanged lines!
        let mut engine = TextEngine::new();
        let style = TextStyle::default();
        assert_eq!(
            doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
            3
        );
        assert_eq!(
            doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
            0
        );

        // Mutating ONLY line 2 keeps lines 0 & 1 cached and re-shapes ONLY line 2!
        let _ = doc.take_dirty_lines();
        doc.set_cursor(doc.line_col_to_byte(2, 0));
        doc.insert_all("// ");
        assert_eq!(doc.take_dirty_lines(), Some(2..3));
        assert_eq!(
            doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
            1
        );
    }

    #[test]
    fn syntax_highlighting_and_diagnostics_work_for_rust_and_iney() {
        let rust_spans = highlight_rust_line("pub fn draw(n: u32) { println!(\"hi\"); // ok", 0);
        assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Keyword));
        assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Macro));
        assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::String));
        assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Comment));

        let iney_tag = highlight_iney_line("  button \"Save\"", 0);
        assert!(iney_tag.iter().any(|s| s.kind == SyntaxKind::Tag));
        assert!(iney_tag.iter().any(|s| s.kind == SyntaxKind::String));

        let iney_prop = highlight_iney_line("    p: 16px", 0);
        assert!(iney_prop.iter().any(|s| s.kind == SyntaxKind::Property));
        assert!(iney_prop.iter().any(|s| s.kind == SyntaxKind::Number));

        let mut doc = CodeDocument::new("col\n  unknown_prop: 12\n");
        doc.set_diagnostics(vec![Diagnostic {
            range: 6..18,
            severity: DiagnosticSeverity::Error,
            message: String::from("unknown property"),
        }]);
        assert_eq!(doc.diagnostics_for_line(0).len(), 0);
        assert_eq!(doc.diagnostics_for_line(1).len(), 1);
    }
}
