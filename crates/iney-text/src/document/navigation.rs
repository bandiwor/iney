//! Multi-cursor navigation, selection, and word/occurrence selection for [`CodeDocument`].

use std::ops::Range;

use crate::word_bounds_at;

use super::{
    CodeDocument, Cursor, MoveDir, clamp_boundary, next_char_boundary, prev_char_boundary,
};

impl CodeDocument {
    /// Resets selection to a single caret at `byte_pos`.
    pub fn set_cursor(&mut self, byte_pos: usize) {
        let pos = self.clamp_char_boundary(byte_pos);
        self.cursors.clear();
        self.cursors.push(Cursor::caret(pos));
        self.break_undo_group();
    }

    /// Resets selection to a single anchor..head cursor range.
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        let a = self.clamp_char_boundary(anchor);
        let h = self.clamp_char_boundary(head);
        self.cursors.clear();
        self.cursors.push(Cursor::new(a, h));
        self.break_undo_group();
    }

    /// Selects the entire document with a single cursor.
    pub fn select_all(&mut self) {
        self.cursors.clear();
        self.cursors.push(Cursor::new(0, self.text.len()));
        self.break_undo_group();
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
        self.break_undo_group();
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

        let mut found_start = None;
        let mut off = search_from;
        while off <= self.text.len()
            && let Some(rel) = self.text[off..].find(&needle_owned)
        {
            let pos = off + rel;
            let end = pos + needle_owned.len();
            if let Some(conflict) = self
                .cursors
                .iter()
                .find(|c| c.start() < end && c.end() > pos)
            {
                off = conflict.end();
            } else {
                found_start = Some(pos);
                break;
            }
        }

        if found_start.is_none() {
            let mut wrap_off = 0;
            while wrap_off < search_from
                && let Some(rel) = self.text[wrap_off..search_from].find(&needle_owned)
            {
                let pos = wrap_off + rel;
                let end = pos + needle_owned.len();
                if let Some(conflict) = self
                    .cursors
                    .iter()
                    .find(|c| c.start() < end && c.end() > pos)
                {
                    wrap_off = conflict.end();
                } else {
                    found_start = Some(pos);
                    break;
                }
            }
        }

        if let Some(pos) = found_start {
            let end = pos + needle_owned.len();
            self.add_cursor(Cursor::new(pos, end));
            true
        } else {
            false
        }
    }

    /// Adds a secondary cursor/selection and merges overlapping cursors automatically.
    pub fn add_cursor(&mut self, cursor: Cursor) {
        let anchor = self.clamp_char_boundary(cursor.anchor);
        let head = self.clamp_char_boundary(cursor.head);
        self.cursors.push(Cursor::new(anchor, head));
        self.normalize_cursors();
        self.break_undo_group();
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
        self.break_undo_group();
    }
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
