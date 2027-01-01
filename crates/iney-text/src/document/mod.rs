//! IDE-grade virtualized multi-line document engine (`CodeDocument`):
//! - `O(1)` line lookup & `O(log L)` byte->(line, col) indexing for 100k+ line files;
//! - multi-cursor editing with automatic overlap merging and atomic Undo/Redo;
//! - dirty-line incremental shaping cache (`O(visible)` viewport shaping);
//! - zero-dependency lexical syntax highlighting (Rust, C/H, `.iney` DSL, JSON, TOML) and diagnostic layers.

mod editing;
mod highlight;
mod navigation;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::{ShapedText, TextAlign, TextEngine, TextStyle, TextWrap};

pub use highlight::{
    SyntaxPalette, first_token_kind, highlight_c_line, highlight_iney_line, highlight_json_line,
    highlight_line, highlight_rust_line, highlight_toml_line, line_to_rich_text,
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
    C,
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
            "c" | "h" => Self::C,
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
            Self::Rust | Self::C | Self::Iney | Self::Json | Self::Plain => "//",
        }
    }

    /// Human-readable display label (e.g. for IDE status bars).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::C => "C",
            Self::Iney => "Iney DSL",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Plain => "Plain Text",
        }
    }

    /// Returns `true` for structured code/config languages where Backspace inside leading
    /// whitespace should remove one soft-tab indent stop at a time (disabled for plain prose).
    #[must_use]
    pub const fn uses_smart_indent_backspace(self) -> bool {
        match self {
            Self::Rust | Self::C | Self::Iney | Self::Json | Self::Toml => true,
            Self::Plain => false,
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

/// Single contiguous byte replacement in pre-edit (`T0`) document coordinates.
#[derive(Debug, Clone)]
pub(super) struct TextEdit {
    pub(super) start: usize,
    pub(super) removed: String,
    pub(super) inserted: String,
}

/// Sequential UTF-8 byte edit delta emitted by [`CodeDocument::take_byte_edits`] so overlays
/// (such as live snippet tabstops) can adjust byte ranges in O(1) per edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteEdit {
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
}

/// Compact delta-compressed undo/redo entry (stores only changed bytes instead of cloning the
/// entire file on every keystroke — 100x-10,000x smaller memory footprint).
#[derive(Debug, Clone)]
pub(super) struct UndoEntry {
    pub(super) edits: Vec<TextEdit>,
    pub(super) before_cursors: Vec<Cursor>,
    pub(super) after_cursors: Vec<Cursor>,
}

const MAX_UNDO_DEPTH: usize = 256;
/// Maximum idle pause between consecutive single-character edits before starting a fresh undo step.
const UNDO_COALESCE_WINDOW: Duration = Duration::from_millis(800);

/// Active edit-coalescing group so `Ctrl+Z` undoes logical words/chunks instead of single keystrokes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum UndoGroupKind {
    #[default]
    None,
    InsertWord,
    InsertSpace,
    InsertPunct,
    BackspaceWord,
    BackspaceSpace,
    BackspacePunct,
    DeleteWord,
    DeleteSpace,
    DeletePunct,
}

/// Compact 16-byte optional dirty line range (`start >= end` encodes `None`; saves 8 B vs `Option<Range<usize>>`).
#[derive(Debug, Clone, Copy, Default)]
struct DirtyLines {
    start: usize,
    end: usize,
}

impl DirtyLines {
    const NONE: Self = Self { start: 0, end: 0 };

    #[inline]
    const fn range(start: usize, end: usize) -> Self {
        if start < end {
            Self { start, end }
        } else {
            Self::NONE
        }
    }

    #[inline]
    fn take(&mut self) -> Option<Range<usize>> {
        let prev = *self;
        *self = Self::NONE;
        (prev.start < prev.end).then_some(prev.start..prev.end)
    }

    #[inline]
    fn merge(&mut self, start: usize, end: usize, total: usize) {
        if start >= end {
            return;
        }
        if self.start < self.end {
            self.start = self.start.min(start);
            self.end = self.end.max(end).min(total);
        } else {
            self.start = start;
            self.end = end.min(total);
        }
    }
}

const _: () = {
    assert!(size_of::<DirtyLines>() == 16);
};

/// Multi-line IDE document supporting multi-cursor editing, incremental line shaping,
/// syntax highlight spans, and inline diagnostics.
pub struct CodeDocument {
    text: String,
    /// Cumulative UTF-8 byte start of every line (`line_starts[0] == 0`, len >= 1).
    line_starts: Vec<usize>,
    cursors: Vec<Cursor>,
    undo_stack: VecDeque<UndoEntry>,
    redo_stack: VecDeque<UndoEntry>,
    undo_group: UndoGroupKind,
    last_edit_at: Option<Instant>,
    version: u64,
    dirty_lines: DirtyLines,
    pending_byte_edits: Vec<ByteEdit>,
    diagnostics: Vec<Diagnostic>,
    /// Maximum byte length among `diagnostics` for O(log D + K) line overlap binary search.
    max_diag_len: usize,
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
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            undo_group: UndoGroupKind::None,
            last_edit_at: None,
            version: 1,
            dirty_lines: DirtyLines::range(0, line_count),
            pending_byte_edits: Vec::new(),
            diagnostics: Vec::new(),
            max_diag_len: 0,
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

    /// Seals the current typing/deletion undo group so the next edit always creates a fresh
    /// undo step (called automatically on navigation, save checkpoints, newlines, and pastes).
    pub fn break_undo_group(&mut self) {
        self.undo_group = UndoGroupKind::None;
        self.last_edit_at = None;
    }

    /// Replaces the inline diagnostics layer (e.g. from `.iney` LSP or compiler output).
    pub fn set_diagnostics(&mut self, mut diagnostics: Vec<Diagnostic>) {
        diagnostics.sort_unstable_by_key(|d| (d.range.start, d.range.end));
        self.max_diag_len = diagnostics
            .iter()
            .map(|d| d.range.end.saturating_sub(d.range.start))
            .max()
            .unwrap_or(0);
        self.diagnostics = diagnostics;
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Visits every diagnostic overlapping `line` in `O(log D + K)` without heap allocations.
    #[inline]
    pub fn for_each_diagnostic_on_line<'a>(
        &'a self,
        line: usize,
        mut f: impl FnMut(&'a Diagnostic),
    ) {
        if self.diagnostics.is_empty() {
            return;
        }
        let Some(range) = self.line_range(line) else {
            return;
        };
        let min_start = range.start.saturating_sub(self.max_diag_len);
        let first = self
            .diagnostics
            .partition_point(|d| d.range.start < min_start);
        for d in &self.diagnostics[first..] {
            if d.range.start > range.end {
                break;
            }
            let overlaps = if d.range.start == d.range.end {
                d.range.start >= range.start && d.range.start <= range.end
            } else {
                d.range.start <= range.end && d.range.end > range.start
            };
            if overlaps {
                f(d);
            }
        }
    }

    /// Returns all diagnostics overlapping `line`.
    #[must_use]
    pub fn diagnostics_for_line(&self, line: usize) -> Vec<&Diagnostic> {
        let mut out = Vec::new();
        self.for_each_diagnostic_on_line(line, |d| out.push(d));
        out
    }

    /// Returns and clears the dirty line range accumulated since the last incremental pass.
    pub fn take_dirty_lines(&mut self) -> Option<Range<usize>> {
        self.dirty_lines.take()
    }

    /// Returns and clears sequential byte edit deltas accumulated since the last drain.
    pub fn take_byte_edits(&mut self) -> Vec<ByteEdit> {
        std::mem::take(&mut self.pending_byte_edits)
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
        const MAX_CACHED_LINES: usize = 512;
        const KEEP_MARGIN: usize = 256;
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
        // Keep `line_cache` bounded around the active viewport so scrolling through 100k-line
        // files uses O(visible) memory and avoids scanning the HashMap on every scroll tick.
        let total = self.line_count();
        if self.line_cache.len() > MAX_CACHED_LINES {
            let keep_start = start.saturating_sub(KEEP_MARGIN);
            let keep_end = end.saturating_add(KEEP_MARGIN).min(total);
            self.line_cache
                .retain(|&idx, _| idx >= keep_start && idx < keep_end);
        }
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

    pub(super) fn push_undo_entry(
        &mut self,
        edits: Vec<TextEdit>,
        before_cursors: Vec<Cursor>,
        after_cursors: Vec<Cursor>,
    ) {
        self.push_undo_entry_with_group(
            edits,
            before_cursors,
            after_cursors,
            UndoGroupKind::None,
            None,
        );
    }

    pub(super) fn push_undo_entry_with_group(
        &mut self,
        edits: Vec<TextEdit>,
        before_cursors: Vec<Cursor>,
        after_cursors: Vec<Cursor>,
        group: UndoGroupKind,
        now: Option<Instant>,
    ) {
        if edits.is_empty() {
            return;
        }
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_UNDO_DEPTH {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(UndoEntry {
            edits,
            before_cursors,
            after_cursors,
        });
        self.undo_group = group;
        self.last_edit_at = now;
    }

    #[inline]
    pub(super) fn within_undo_coalesce_window(&self, now: Instant) -> bool {
        self.last_edit_at
            .is_some_and(|prev| now.saturating_duration_since(prev) <= UNDO_COALESCE_WINDOW)
    }

    /// Updates `line_starts`, `dirty_lines`, `line_cache`, `cursors`, and `version` incrementally
    /// after `self.text` was mutated by `edits` (`is_undo == false`: applied `removed -> inserted`;
    /// `is_undo == true`: applied `inserted -> removed`).
    pub(super) fn finish_edits(&mut self, edits: &[TextEdit], first_line: usize, is_undo: bool) {
        if is_undo {
            for e in edits {
                self.pending_byte_edits.push(ByteEdit {
                    start: e.start,
                    old_len: e.inserted.len(),
                    new_len: e.removed.len(),
                });
            }
        } else {
            let mut shift: isize = 0;
            for e in edits {
                let start = (e.start as isize + shift).max(0) as usize;
                let old_len = e.removed.len();
                let new_len = e.inserted.len();
                self.pending_byte_edits.push(ByteEdit {
                    start,
                    old_len,
                    new_len,
                });
                shift += (new_len as isize) - (old_len as isize);
            }
        }

        let old_total = self.line_starts.len();
        let newlines_changed = edits.iter().any(|e| {
            e.removed.as_bytes().contains(&b'\n') || e.inserted.as_bytes().contains(&b'\n')
        });

        if !newlines_changed && edits.len() == 1 {
            let e = &edits[0];
            let delta = if is_undo {
                (e.removed.len() as isize) - (e.inserted.len() as isize)
            } else {
                (e.inserted.len() as isize) - (e.removed.len() as isize)
            };
            if delta != 0 && first_line + 1 < self.line_starts.len() {
                for s in &mut self.line_starts[first_line + 1..] {
                    *s = (*s as isize + delta) as usize;
                }
            }
        } else {
            self.recompute_line_starts_from(first_line);
        }

        self.normalize_cursors();
        self.version = self.version.wrapping_add(1);
        let total = self.line_starts.len();
        let start = first_line.min(total);

        let end = if newlines_changed {
            if edits.len() == 1 && !self.line_cache.is_empty() {
                // Shift cached shaped lines strictly below the edited line span by `line_delta`
                // instead of evicting the entire lower half of the viewport on every Enter/Backspace!
                let line_delta = (total as isize) - (old_total as isize);
                let removed_nl = if is_undo {
                    edits[0]
                        .inserted
                        .bytes()
                        .fold(0usize, |acc, b| acc + usize::from(b == b'\n'))
                } else {
                    edits[0]
                        .removed
                        .bytes()
                        .fold(0usize, |acc, b| acc + usize::from(b == b'\n'))
                };
                let old_after = start.saturating_add(removed_nl).saturating_add(1);
                let prev_cache = std::mem::take(&mut self.line_cache);
                self.line_cache.reserve(prev_cache.len());
                for (idx, val) in prev_cache {
                    if idx < start {
                        self.line_cache.insert(idx, val);
                    } else if idx >= old_after {
                        let shifted = (idx as isize) + line_delta;
                        if shifted >= 0 && (shifted as usize) < total {
                            self.line_cache.insert(shifted as usize, val);
                        }
                    }
                }
            } else {
                self.line_cache.retain(|&idx, _| idx < start);
            }
            total
        } else if edits.len() == 1 {
            self.line_cache.remove(&start);
            (start + 1).min(total)
        } else {
            // Compute inclusive last touched line in post-edit coordinates.
            let last_end_byte = if is_undo {
                edits
                    .last()
                    .map_or(0, |e| e.start.saturating_add(e.removed.len()))
            } else {
                let mut cum = 0_isize;
                let mut end_b = 0_usize;
                for e in edits {
                    let s_now = ((e.start as isize) + cum).max(0) as usize;
                    end_b = s_now.saturating_add(e.inserted.len());
                    cum += (e.inserted.len() as isize) - (e.removed.len() as isize);
                }
                end_b
            };
            let last_line = self.byte_to_line_col(last_end_byte).0;
            let excl_end = (last_line + 1).min(total);
            self.line_cache
                .retain(|&idx, _| idx < start || idx >= excl_end);
            excl_end
        };

        self.dirty_lines.merge(start, end, total);
    }

    fn recompute_line_starts_from(&mut self, from_line: usize) {
        let keep = (from_line + 1).min(self.line_starts.len()).max(1);
        self.line_starts.truncate(keep);
        let base = self.line_starts[keep - 1];
        if base < self.text.len() {
            for (rel, b) in self.text.as_bytes()[base..].iter().enumerate() {
                if *b == b'\n' {
                    self.line_starts.push(base + rel + 1);
                }
            }
        }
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
        TextWrap::Ellipsis => 4,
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
