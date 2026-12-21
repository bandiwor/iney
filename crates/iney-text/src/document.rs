//! IDE-grade virtualized multi-line document engine (`CodeDocument`):
//! - `O(1)` line lookup & `O(log L)` byte->(line, col) indexing for 100k+ line files;
//! - multi-cursor editing with automatic overlap merging and atomic Undo/Redo;
//! - dirty-line incremental shaping cache (`O(visible)` viewport shaping);
//! - zero-dependency lexical syntax highlighting (Rust & `.iney` DSL) and diagnostic layers.

use std::collections::HashMap;
use std::ops::Range;

use iney_math::Color;

use crate::{RichSpan, RichText, ShapedText, TextEngine, TextStyle, word_bounds_at};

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

/// Perceptual `OKLCH` syntax highlighting and editor decoration color palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxPalette {
    pub text: Color,
    pub keyword: Color,
    pub ty: Color,
    pub string: Color,
    pub comment: Color,
    pub number: Color,
    pub attribute: Color,
    pub tag: Color,
    pub property: Color,
    pub operator: Color,
    pub macro_call: Color,
    pub selection_bg: Color,
    pub search_match_bg: Color,
    pub active_match_bg: Color,
    pub error_underline: Color,
    pub warning_underline: Color,
    pub info_underline: Color,
}

impl SyntaxPalette {
    #[must_use]
    pub fn dark() -> Self {
        Self {
            text: Color::oklch(0.91, 0.012, 255.0),
            keyword: Color::oklch(0.76, 0.16, 315.0),
            ty: Color::oklch(0.80, 0.14, 195.0),
            string: Color::oklch(0.79, 0.14, 145.0),
            comment: Color::oklch(0.58, 0.02, 255.0),
            number: Color::oklch(0.80, 0.15, 65.0),
            attribute: Color::oklch(0.77, 0.14, 85.0),
            tag: Color::oklch(0.76, 0.16, 240.0),
            property: Color::oklch(0.82, 0.11, 210.0),
            operator: Color::oklch(0.76, 0.04, 255.0),
            macro_call: Color::oklch(0.78, 0.16, 35.0),
            selection_bg: Color::oklch(0.54, 0.17, 255.0).with_alpha(0.38),
            search_match_bg: Color::oklch(0.76, 0.16, 85.0).with_alpha(0.28),
            active_match_bg: Color::oklch(0.74, 0.19, 55.0).with_alpha(0.52),
            error_underline: Color::oklch(0.66, 0.22, 25.0),
            warning_underline: Color::oklch(0.78, 0.17, 80.0),
            info_underline: Color::oklch(0.72, 0.16, 240.0),
        }
    }

    #[must_use]
    pub fn light() -> Self {
        Self {
            text: Color::oklch(0.20, 0.015, 255.0),
            keyword: Color::oklch(0.46, 0.20, 315.0),
            ty: Color::oklch(0.44, 0.14, 210.0),
            string: Color::oklch(0.43, 0.15, 145.0),
            comment: Color::oklch(0.52, 0.02, 255.0),
            number: Color::oklch(0.48, 0.16, 55.0),
            attribute: Color::oklch(0.48, 0.15, 85.0),
            tag: Color::oklch(0.44, 0.20, 245.0),
            property: Color::oklch(0.40, 0.15, 215.0),
            operator: Color::oklch(0.36, 0.03, 255.0),
            macro_call: Color::oklch(0.48, 0.18, 30.0),
            selection_bg: Color::oklch(0.58, 0.18, 255.0).with_alpha(0.24),
            search_match_bg: Color::oklch(0.78, 0.17, 85.0).with_alpha(0.36),
            active_match_bg: Color::oklch(0.72, 0.20, 55.0).with_alpha(0.52),
            error_underline: Color::oklch(0.52, 0.23, 25.0),
            warning_underline: Color::oklch(0.58, 0.17, 75.0),
            info_underline: Color::oklch(0.48, 0.19, 245.0),
        }
    }

    #[must_use]
    pub fn high_contrast(dark: bool) -> Self {
        if dark {
            Self {
                text: Color::WHITE,
                keyword: Color::oklch(0.84, 0.20, 315.0),
                ty: Color::oklch(0.88, 0.17, 195.0),
                string: Color::oklch(0.88, 0.18, 145.0),
                comment: Color::oklch(0.74, 0.02, 255.0),
                number: Color::oklch(0.88, 0.18, 70.0),
                attribute: Color::oklch(0.86, 0.17, 88.0),
                tag: Color::oklch(0.84, 0.19, 240.0),
                property: Color::oklch(0.90, 0.14, 210.0),
                operator: Color::oklch(0.90, 0.03, 255.0),
                macro_call: Color::oklch(0.86, 0.19, 35.0),
                selection_bg: Color::oklch(0.62, 0.20, 255.0).with_alpha(0.48),
                search_match_bg: Color::oklch(0.82, 0.19, 85.0).with_alpha(0.38),
                active_match_bg: Color::oklch(0.78, 0.21, 50.0).with_alpha(0.62),
                error_underline: Color::oklch(0.74, 0.24, 25.0),
                warning_underline: Color::oklch(0.86, 0.19, 82.0),
                info_underline: Color::oklch(0.82, 0.19, 240.0),
            }
        } else {
            Self {
                text: Color::BLACK,
                keyword: Color::oklch(0.36, 0.22, 315.0),
                ty: Color::oklch(0.34, 0.16, 210.0),
                string: Color::oklch(0.34, 0.17, 145.0),
                comment: Color::oklch(0.42, 0.02, 255.0),
                number: Color::oklch(0.38, 0.18, 55.0),
                attribute: Color::oklch(0.38, 0.17, 85.0),
                tag: Color::oklch(0.34, 0.22, 245.0),
                property: Color::oklch(0.32, 0.17, 215.0),
                operator: Color::oklch(0.24, 0.03, 255.0),
                macro_call: Color::oklch(0.38, 0.20, 30.0),
                selection_bg: Color::oklch(0.50, 0.22, 255.0).with_alpha(0.30),
                search_match_bg: Color::oklch(0.74, 0.19, 85.0).with_alpha(0.44),
                active_match_bg: Color::oklch(0.66, 0.22, 50.0).with_alpha(0.58),
                error_underline: Color::oklch(0.44, 0.25, 25.0),
                warning_underline: Color::oklch(0.48, 0.19, 75.0),
                info_underline: Color::oklch(0.40, 0.21, 245.0),
            }
        }
    }

    #[must_use]
    pub const fn color_for(&self, kind: SyntaxKind) -> Color {
        match kind {
            SyntaxKind::Keyword => self.keyword,
            SyntaxKind::Type => self.ty,
            SyntaxKind::String => self.string,
            SyntaxKind::Comment => self.comment,
            SyntaxKind::Number => self.number,
            SyntaxKind::Attribute => self.attribute,
            SyntaxKind::Tag => self.tag,
            SyntaxKind::Property => self.property,
            SyntaxKind::Operator => self.operator,
            SyntaxKind::Macro => self.macro_call,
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

    /// Resets selection to a single caret at `byte_pos`.
    pub fn set_cursor(&mut self, byte_pos: usize) {
        let pos = self.clamp_char_boundary(byte_pos);
        self.cursors.clear();
        self.cursors.push(Cursor::caret(pos));
    }

    /// Resets selection to a single anchor..head cursor range.
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        let a = self.clamp_char_boundary(anchor);
        let h = self.clamp_char_boundary(head);
        self.cursors.clear();
        self.cursors.push(Cursor::new(a, h));
    }

    /// Selects the entire document with a single cursor.
    pub fn select_all(&mut self) {
        self.cursors.clear();
        self.cursors.push(Cursor::new(0, self.text.len()));
    }

    /// Returns the word byte range around `byte_pos` without mutating cursor state.
    #[must_use]
    pub fn word_range_at(&self, byte_pos: usize) -> Range<usize> {
        let pos = self.clamp_char_boundary(byte_pos);
        let (a, b) = word_bounds_at(&self.text, pos);
        a..b
    }

    /// Selects the word (identifier, whitespace, or punctuation run) around `byte_pos`.
    pub fn select_word_at(&mut self, byte_pos: usize) {
        let r = self.word_range_at(byte_pos);
        self.set_selection(r.start, r.end);
    }

    /// Updates the head of the most recently added cursor (preserving multi-cursor sets during `Alt+Drag`).
    pub fn set_last_cursor_head(&mut self, head: usize) {
        let h = self.clamp_char_boundary(head);
        if let Some(last) = self.cursors.last_mut() {
            last.head = h;
        } else {
            self.cursors.push(Cursor::caret(h));
        }
    }

    /// Selects the entire content of `line` (without trailing newline).
    pub fn select_line(&mut self, line: usize) {
        if let Some(range) = self.line_range(line) {
            self.set_selection(range.start, range.end);
        }
    }

    /// Moves every active cursor in `dir`, either extending or collapsing selections, and merges overlaps.
    pub fn move_cursors(&mut self, dir: MoveDir, extend_selection: bool) {
        let text_len = self.text.len();
        let line_count = self.line_count();
        let mut next = Vec::with_capacity(self.cursors.len());

        for c in &self.cursors {
            let new_head = match dir {
                MoveDir::Left => {
                    if !extend_selection && !c.is_collapsed() {
                        c.start()
                    } else if c.head > 0 {
                        prev_char_boundary(&self.text, c.head)
                    } else {
                        0
                    }
                }
                MoveDir::Right => {
                    if !extend_selection && !c.is_collapsed() {
                        c.end()
                    } else if c.head < text_len {
                        next_char_boundary(&self.text, c.head)
                    } else {
                        text_len
                    }
                }
                MoveDir::WordLeft => prev_word_boundary(&self.text, c.head),
                MoveDir::WordRight => next_word_boundary(&self.text, c.head),
                MoveDir::LineStart => {
                    let (line, _) = self.byte_to_line_col(c.head);
                    let range = self.line_range(line).unwrap_or(0..0);
                    let line_str = &self.text[range.clone()];
                    let indent = line_str.len() - line_str.trim_start_matches([' ', '\t']).len();
                    let first_non_ws = range.start + indent;
                    if c.head == first_non_ws || indent == line_str.len() {
                        range.start
                    } else {
                        first_non_ws
                    }
                }
                MoveDir::LineEnd => {
                    let (line, _) = self.byte_to_line_col(c.head);
                    self.line_range(line).map_or(text_len, |r| r.end)
                }
                MoveDir::DocStart => 0,
                MoveDir::DocEnd => text_len,
                MoveDir::Up => {
                    let (line, col_bytes) = self.byte_to_line_col(c.head);
                    if line == 0 {
                        0
                    } else {
                        let col_chars = self
                            .line_str(line)
                            .map_or(0, |s| s[..clamp_boundary(s, col_bytes)].chars().count());
                        self.line_col_chars_to_byte(line - 1, col_chars)
                    }
                }
                MoveDir::Down => {
                    let (line, col_bytes) = self.byte_to_line_col(c.head);
                    if line + 1 >= line_count {
                        text_len
                    } else {
                        let col_chars = self
                            .line_str(line)
                            .map_or(0, |s| s[..clamp_boundary(s, col_bytes)].chars().count());
                        self.line_col_chars_to_byte(line + 1, col_chars)
                    }
                }
                MoveDir::PageUp(step) => {
                    let (line, col_bytes) = self.byte_to_line_col(c.head);
                    let col_chars = self
                        .line_str(line)
                        .map_or(0, |s| s[..clamp_boundary(s, col_bytes)].chars().count());
                    self.line_col_chars_to_byte(line.saturating_sub(step.max(1)), col_chars)
                }
                MoveDir::PageDown(step) => {
                    let (line, col_bytes) = self.byte_to_line_col(c.head);
                    let col_chars = self
                        .line_str(line)
                        .map_or(0, |s| s[..clamp_boundary(s, col_bytes)].chars().count());
                    let target = line
                        .saturating_add(step.max(1))
                        .min(line_count.saturating_sub(1));
                    self.line_col_chars_to_byte(target, col_chars)
                }
            };
            let new_anchor = if extend_selection { c.anchor } else { new_head };
            next.push(Cursor::new(new_anchor, new_head));
        }

        self.cursors = next;
        self.normalize_cursors();
    }

    /// Concatenates the selected text across all active cursors (joined with `\n`).
    #[must_use]
    pub fn selected_text(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for c in &self.cursors {
            if !c.is_collapsed()
                && let Some(slice) = self.text.get(c.start()..c.end())
            {
                parts.push(slice);
            }
        }
        parts.join("\n")
    }

    /// Cuts all non-empty cursor selections atomically and returns the removed text.
    pub fn cut_selected(&mut self) -> String {
        let copied = self.selected_text();
        if copied.is_empty() {
            return copied;
        }
        self.insert_all("");
        copied
    }

    /// VS Code-style `Ctrl+D`: if the primary cursor is collapsed, selects the word under it;
    /// otherwise locates the next matching occurrence in the document and adds a cursor there.
    pub fn add_cursor_next_occurrence(&mut self) -> bool {
        let primary = self.primary_cursor();
        if primary.is_collapsed() {
            let (a, b) = word_bounds_at(&self.text, primary.head);
            if a < b {
                self.set_selection(a, b);
                return true;
            }
            return false;
        }
        let Some(needle) = self.text.get(primary.start()..primary.end()) else {
            return false;
        };
        if needle.is_empty() {
            return false;
        }
        let needle_owned = needle.to_owned();
        let search_from = self
            .cursors
            .last()
            .map_or(primary.end(), |c| c.end())
            .min(self.text.len());

        let found_start = self.text[search_from..]
            .find(&needle_owned)
            .map(|rel| search_from + rel)
            .or_else(|| {
                self.text[..search_from].find(&needle_owned).filter(|&pos| {
                    let end = pos + needle_owned.len();
                    !self
                        .cursors
                        .iter()
                        .any(|c| c.start() == pos && c.end() == end)
                })
            });

        if let Some(pos) = found_start {
            let end = pos + needle_owned.len();
            if self
                .cursors
                .iter()
                .any(|c| c.start() == pos && c.end() == end)
            {
                return false;
            }
            self.add_cursor(Cursor::new(pos, end));
            true
        } else {
            false
        }
    }

    /// Inserts a newline at every cursor while preserving each line's leading indentation
    /// (adding an extra 4-space indent after `{`, `[`, or `(`).
    pub fn insert_newline_auto_indent(&mut self) {
        self.push_undo();
        self.normalize_cursors();
        let first_edit_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_edit_byte).0;

        let mut insertions: Vec<(usize, usize, String)> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let start = c.start();
            let end = c.end();
            let (line, _) = self.byte_to_line_col(start);
            let line_slice = self.line_str(line).unwrap_or("");
            let prefix_len = start
                .saturating_sub(self.line_starts[line])
                .min(line_slice.len());
            let before_caret = &line_slice[..clamp_boundary(line_slice, prefix_len)];
            let indent: String = before_caret
                .chars()
                .take_while(|ch| *ch == ' ' || *ch == '\t')
                .collect();
            let extra = if matches!(
                before_caret.trim_end().as_bytes().last(),
                Some(b'{' | b'[' | b'(')
            ) {
                "    "
            } else {
                ""
            };
            insertions.push((start, end, format!("\n{indent}{extra}")));
        }

        let mut deltas: Vec<(usize, usize, isize)> = Vec::with_capacity(insertions.len());
        for (start, end, ins) in insertions.iter().rev() {
            self.text.replace_range(*start..*end, ins);
            let removed = end - start;
            let delta = (ins.len() as isize) - (removed as isize);
            deltas.push((*start, ins.len(), delta));
        }
        deltas.reverse();

        let mut cumulative: isize = 0;
        for (cursor, (orig_start, ins_len, delta)) in self.cursors.iter_mut().zip(deltas) {
            let new_pos = ((orig_start as isize) + cumulative + (ins_len as isize)) as usize;
            *cursor = Cursor::caret(new_pos);
            cumulative += delta;
        }
        self.after_text_mutation(first_line);
    }

    /// Indents every line touched by any active cursor by `spaces` spaces (or inserts spaces
    /// inline when a single collapsed cursor is mid-line).
    pub fn indent_lines(&mut self, spaces: usize) {
        let indent = " ".repeat(spaces.max(1));
        if self.cursors.len() == 1 && self.cursors[0].is_collapsed() {
            self.insert_all(&indent);
            return;
        }
        let lines = self.touched_lines();
        if lines.is_empty() {
            return;
        }
        self.push_undo();
        let first_line = lines[0];
        let mut shifts: Vec<(usize, usize)> = Vec::with_capacity(lines.len());
        for &line in lines.iter().rev() {
            let start = self.line_starts[line];
            self.text.insert_str(start, &indent);
            shifts.push((start, indent.len()));
        }
        shifts.reverse();
        for c in &mut self.cursors {
            c.anchor += shift_offset_for_insertions(c.anchor, &shifts);
            c.head += shift_offset_for_insertions(c.head, &shifts);
        }
        self.after_text_mutation(first_line);
    }

    /// Removes up to `spaces` leading spaces (or one leading `\t`) from every touched line.
    pub fn outdent_lines(&mut self, spaces: usize) {
        let lines = self.touched_lines();
        if lines.is_empty() {
            return;
        }
        let mut removals: Vec<(usize, usize)> = Vec::new();
        for &line in &lines {
            let start = self.line_starts[line];
            let s = self.line_str(line).unwrap_or("");
            let remove_len = if s.starts_with('\t') {
                1
            } else {
                s.bytes()
                    .take(spaces.max(1))
                    .take_while(|&b| b == b' ')
                    .count()
            };
            if remove_len > 0 {
                removals.push((start, remove_len));
            }
        }
        if removals.is_empty() {
            return;
        }
        self.push_undo();
        let first_line = lines[0];
        for &(start, len) in removals.iter().rev() {
            self.text.replace_range(start..(start + len), "");
        }
        for c in &mut self.cursors {
            c.anchor = shift_offset_for_removals(c.anchor, &removals);
            c.head = shift_offset_for_removals(c.head, &removals);
        }
        self.after_text_mutation(first_line);
    }

    /// Toggles `prefix` (e.g. `"//"` or `"#"`) line comments across all lines touched by cursors.
    pub fn toggle_line_comment(&mut self, prefix: &str) {
        if prefix.is_empty() {
            return;
        }
        let lines = self.touched_lines();
        if lines.is_empty() {
            return;
        }
        let all_commented = lines.iter().all(|&line| {
            let trimmed = self.line_str(line).unwrap_or("").trim_start();
            trimmed.is_empty() || trimmed.starts_with(prefix)
        });
        let first_line = lines[0];
        self.push_undo();

        if all_commented {
            let mut removals = Vec::new();
            for &line in &lines {
                let s = self.line_str(line).unwrap_or("");
                let ws = s.len() - s.trim_start().len();
                let rest = &s[ws..];
                if let Some(after) = rest.strip_prefix(prefix) {
                    let extra_space = usize::from(after.starts_with(' '));
                    removals.push((self.line_starts[line] + ws, prefix.len() + extra_space));
                }
            }
            for &(start, len) in removals.iter().rev() {
                self.text.replace_range(start..(start + len), "");
            }
            for c in &mut self.cursors {
                c.anchor = shift_offset_for_removals(c.anchor, &removals);
                c.head = shift_offset_for_removals(c.head, &removals);
            }
        } else {
            let insert_token = format!("{prefix} ");
            let mut insertions = Vec::new();
            for &line in &lines {
                let s = self.line_str(line).unwrap_or("");
                let ws = s.len() - s.trim_start().len();
                insertions.push((self.line_starts[line] + ws, insert_token.len()));
            }
            for &(start, _) in insertions.iter().rev() {
                self.text.insert_str(start, &insert_token);
            }
            for c in &mut self.cursors {
                c.anchor += shift_offset_for_insertions(c.anchor, &insertions);
                c.head += shift_offset_for_insertions(c.head, &insertions);
            }
        }
        self.after_text_mutation(first_line);
    }

    /// Duplicates every line touched by active cursors directly underneath itself atomically.
    pub fn duplicate_lines(&mut self) {
        let lines = self.touched_lines();
        if lines.is_empty() {
            return;
        }
        let first_line = lines[0];
        self.push_undo();
        let mut insertions = Vec::new();
        for &line in &lines {
            if let Some(range) = self.line_range(line) {
                let copy = format!("\n{}", &self.text[range.clone()]);
                insertions.push((range.end, copy));
            }
        }
        let mut shifts = Vec::with_capacity(insertions.len());
        for (pos, copy) in insertions.iter().rev() {
            self.text.insert_str(*pos, copy);
            shifts.push((*pos, copy.len()));
        }
        shifts.reverse();
        for c in &mut self.cursors {
            c.anchor += shift_offset_for_insertions(c.anchor, &shifts);
            c.head += shift_offset_for_insertions(c.head, &shifts);
        }
        self.after_text_mutation(first_line);
    }

    /// Finds all non-overlapping byte ranges matching `query` in the document.
    #[must_use]
    pub fn find_all(&self, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        if case_sensitive {
            let mut offset = 0;
            while let Some(rel) = self.text[offset..].find(query) {
                let start = offset + rel;
                let end = start + query.len();
                matches.push(start..end);
                offset = end;
            }
        } else {
            let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
            if q_chars.is_empty() {
                return Vec::new();
            }
            let text_chars: Vec<(usize, char)> = self
                .text
                .char_indices()
                .flat_map(|(i, c)| c.to_lowercase().map(move |lc| (i, lc)))
                .collect();
            let qlen = q_chars.len();
            let mut i = 0;
            while i + qlen <= text_chars.len() {
                let mut found = true;
                for j in 0..qlen {
                    if text_chars[i + j].1 != q_chars[j] {
                        found = false;
                        break;
                    }
                }
                if found {
                    let start = text_chars[i].0;
                    let end = if i + qlen < text_chars.len() {
                        text_chars[i + qlen].0
                    } else {
                        self.text.len()
                    };
                    if start < end {
                        matches.push(start..end);
                    }
                    i += qlen;
                } else {
                    i += 1;
                }
            }
        }
        matches
    }

    /// Replaces a single byte range atomically and places the cursor at the end of `replacement`.
    pub fn replace_range(&mut self, range: Range<usize>, replacement: &str) {
        let start = self.clamp_char_boundary(range.start);
        let end = self.clamp_char_boundary(range.end).max(start);
        let first_line = self.byte_to_line_col(start).0;
        self.push_undo();
        self.text.replace_range(start..end, replacement);
        self.cursors.clear();
        self.cursors.push(Cursor::caret(start + replacement.len()));
        self.after_text_mutation(first_line);
    }

    /// Replaces all occurrences of `query` with `replacement` in one atomic undo entry.
    /// Returns the number of replaced occurrences.
    pub fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) -> usize {
        let matches = self.find_all(query, case_sensitive);
        if matches.is_empty() {
            return 0;
        }
        let count = matches.len();
        let first_line = self.byte_to_line_col(matches[0].start).0;
        self.push_undo();
        for r in matches.iter().rev() {
            self.text.replace_range(r.clone(), replacement);
        }
        let end_pos = matches[0].start + replacement.len();
        self.cursors.clear();
        self.cursors
            .push(Cursor::caret(end_pos.min(self.text.len())));
        self.after_text_mutation(first_line);
        count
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

/// Zero-dependency lexical syntax highlighter for a single line of **JSON**.
#[must_use]
pub fn highlight_json_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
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
            let after = line[i..].trim_start();
            let kind = if after.starts_with(':') {
                SyntaxKind::Property
            } else {
                SyntaxKind::String
            };
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind,
            });
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Number,
            });
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            if matches!(&line[start..i], "true" | "false" | "null") {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Keyword,
                });
            }
            continue;
        }
        i += 1;
    }
    spans
}

/// Zero-dependency lexical syntax highlighter for a single line of **TOML**.
#[must_use]
pub fn highlight_toml_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let trimmed_start = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_start..];
    let mut spans = Vec::new();
    if trimmed.is_empty() {
        return spans;
    }
    if trimmed.starts_with('#') {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + line.len()),
            kind: SyntaxKind::Comment,
        });
        return spans;
    }
    if trimmed.starts_with('[') {
        let end = trimmed.find(']').map_or(trimmed.len(), |idx| idx + 1);
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + trimmed_start + end),
            kind: SyntaxKind::Tag,
        });
        return spans;
    }
    if let Some(eq_rel) = trimmed.find('=') {
        let key_end = trimmed[..eq_rel].trim_end().len();
        if key_end > 0 {
            spans.push(HighlightSpan {
                range: (base_offset + trimmed_start)..(base_offset + trimmed_start + key_end),
                kind: SyntaxKind::Property,
            });
        }
        let val_start = trimmed_start + eq_rel + 1;
        let val_str = &line[val_start..];
        let comment_rel = val_str.find('#');
        let code_part = comment_rel.map_or(val_str, |c| &val_str[..c]);
        spans.extend(highlight_json_line(code_part, base_offset + val_start));
        if let Some(c_rel) = comment_rel {
            spans.push(HighlightSpan {
                range: (base_offset + val_start + c_rel)..(base_offset + line.len()),
                kind: SyntaxKind::Comment,
            });
        }
        return spans;
    }
    spans
}

/// Dispatches line syntax highlighting for any supported [`SyntaxLanguage`].
#[must_use]
pub fn highlight_line(lang: SyntaxLanguage, line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    match lang {
        SyntaxLanguage::Rust => highlight_rust_line(line, base_offset),
        SyntaxLanguage::Iney => highlight_iney_line(line, base_offset),
        SyntaxLanguage::Json => highlight_json_line(line, base_offset),
        SyntaxLanguage::Toml => highlight_toml_line(line, base_offset),
        SyntaxLanguage::Plain => Vec::new(),
    }
}

/// Converts one source line plus syntax tokens, selection ranges, search hits, and inline
/// diagnostics (all in line-local byte offsets) into a ready-to-render [`RichText`].
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn line_to_rich_text(
    line: &str,
    lang: SyntaxLanguage,
    palette: &SyntaxPalette,
    selections: &[Range<usize>],
    search_hits: &[Range<usize>],
    active_search_hit: Option<&Range<usize>>,
    diagnostics: &[(Range<usize>, DiagnosticSeverity)],
) -> RichText {
    let mut rich = RichText::plain(line);
    let len = line.len();
    if len == 0 {
        return rich;
    }

    for span in highlight_line(lang, line, 0) {
        let start = clamp_boundary(line, span.range.start);
        let end = clamp_boundary(line, span.range.end);
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.color = Some(palette.color_for(span.kind));
            if span.kind == SyntaxKind::Comment {
                rs.italic = true;
            } else if matches!(span.kind, SyntaxKind::Keyword | SyntaxKind::Tag) {
                rs.weight = Some(600);
            }
            rich.spans.push(rs);
        }
    }

    for hit in search_hits {
        let start = clamp_boundary(line, hit.start);
        let end = clamp_boundary(line, hit.end);
        if start < end {
            let is_active = active_search_hit
                .as_ref()
                .is_some_and(|a| a.start == hit.start && a.end == hit.end);
            let mut rs = RichSpan::new(start..end);
            rs.bg_color = Some(if is_active {
                palette.active_match_bg
            } else {
                palette.search_match_bg
            });
            rich.spans.push(rs);
        }
    }

    for sel in selections {
        let start = clamp_boundary(line, sel.start);
        let end = clamp_boundary(line, sel.end);
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.bg_color = Some(palette.selection_bg);
            rich.spans.push(rs);
        }
    }

    for (range, severity) in diagnostics {
        let start = clamp_boundary(line, range.start);
        let end = clamp_boundary(line, range.end).max(next_char_boundary(line, start).min(len));
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.underline_color = Some(match severity {
                DiagnosticSeverity::Error => palette.error_underline,
                DiagnosticSeverity::Warning => palette.warning_underline,
                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => palette.info_underline,
            });
            rich.spans.push(rs);
        }
    }

    rich
}

fn prev_word_boundary(s: &str, idx: usize) -> usize {
    let mut i = clamp_boundary(s, idx);
    while i > 0 {
        let prev = prev_char_boundary(s, i);
        let ch = s[prev..i].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            i = prev;
        } else {
            break;
        }
    }
    if i == 0 {
        return 0;
    }
    let prev = prev_char_boundary(s, i);
    let first = s[prev..i].chars().next().unwrap_or(' ');
    let is_word = first.is_alphanumeric() || first == '_';
    i = prev;
    while i > 0 {
        let p = prev_char_boundary(s, i);
        let ch = s[p..i].chars().next().unwrap_or(' ');
        let same = if is_word {
            ch.is_alphanumeric() || ch == '_'
        } else {
            !ch.is_alphanumeric() && ch != '_' && !ch.is_whitespace()
        };
        if same {
            i = p;
        } else {
            break;
        }
    }
    i
}

fn next_word_boundary(s: &str, idx: usize) -> usize {
    let mut i = clamp_boundary(s, idx);
    let len = s.len();
    while i < len {
        let ch = s[i..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    if i >= len {
        return len;
    }
    let first = s[i..].chars().next().unwrap_or(' ');
    let is_word = first.is_alphanumeric() || first == '_';
    i += first.len_utf8();
    while i < len {
        let ch = s[i..].chars().next().unwrap_or(' ');
        let same = if is_word {
            ch.is_alphanumeric() || ch == '_'
        } else {
            !ch.is_alphanumeric() && ch != '_' && !ch.is_whitespace()
        };
        if same {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}

fn shift_offset_for_insertions(pos: usize, insertions: &[(usize, usize)]) -> usize {
    let mut delta = 0_usize;
    for &(ins_pos, ins_len) in insertions {
        if ins_pos <= pos {
            delta += ins_len;
        }
    }
    delta
}

fn shift_offset_for_removals(pos: usize, removals: &[(usize, usize)]) -> usize {
    let mut out = pos;
    for &(rem_pos, rem_len) in removals {
        if rem_pos + rem_len <= pos {
            out = out.saturating_sub(rem_len);
        } else if rem_pos < pos {
            out = out.saturating_sub(pos - rem_pos);
        }
    }
    out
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

    #[test]
    fn ide_navigation_ctrl_d_indent_comment_and_find_replace() {
        let mut doc =
            CodeDocument::new("fn main() {\n    let foo = 1;\n    let bar = foo + foo;\n}");
        // Jump to `foo` on line 1 (`col = 8`), select word & add next 2 occurrences with Ctrl+D!
        let foo_pos = doc.line_col_to_byte(1, 8);
        doc.set_cursor(foo_pos);
        assert!(doc.add_cursor_next_occurrence()); // selects first `foo`
        assert_eq!(doc.selected_text(), "foo");
        assert!(doc.add_cursor_next_occurrence()); // adds second `foo`
        assert!(doc.add_cursor_next_occurrence()); // adds third `foo`
        assert_eq!(doc.cursors().len(), 3);

        doc.insert_all("value");
        assert!(doc.text().contains("let value = 1;"));
        assert!(doc.text().contains("let bar = value + value;"));

        // Toggle line comment on line 1 & undo cleanly.
        doc.set_cursor(doc.line_col_to_byte(1, 4));
        doc.toggle_line_comment("//");
        assert_eq!(doc.line_str(1), Some("    // let value = 1;"));
        doc.toggle_line_comment("//");
        assert_eq!(doc.line_str(1), Some("    let value = 1;"));

        // Case-insensitive search & replace_all.
        let hits = doc.find_all("VALUE", false);
        assert_eq!(hits.len(), 3);
        assert_eq!(doc.replace_all("value", "num", true), 3);
        assert!(doc.text().contains("let bar = num + num;"));

        // Auto-indent after `{`
        let brace_end = doc.line_range(0).unwrap().end;
        doc.set_cursor(brace_end);
        doc.insert_newline_auto_indent();
        assert_eq!(doc.line_str(1), Some("    "));

        // JSON & TOML highlighters + line_to_rich_text
        let json_spans = highlight_json_line("  \"theme\": \"dark\", \"size\": 14", 0);
        assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::Property));
        assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::String));
        assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::Number));

        let toml_spans = highlight_toml_line("edition = \"2024\" # latest", 0);
        assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::Property));
        assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::String));
        assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::Comment));

        let palette = SyntaxPalette::dark();
        let sel_range = 0..3;
        let search_range = 7..11;
        let rich = line_to_rich_text(
            "pub fn test() {}",
            SyntaxLanguage::Rust,
            &palette,
            std::slice::from_ref(&sel_range),
            std::slice::from_ref(&search_range),
            Some(&search_range),
            &[(7..11, DiagnosticSeverity::Warning)],
        );
        assert!(rich.spans.iter().any(|s| s.bg_color.is_some()));
        assert!(rich.spans.iter().any(|s| s.underline_color.is_some()));
    }
}
