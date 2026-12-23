//! Interactive single-line / multi-line text editing state machine supporting selection,
//! word navigation, clipboard, IME preedit/commit, and memory-bounded delta undo/redo history.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

const MAX_UNDO_OPS: usize = 256;
const MAX_UNDO_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
struct EditDelta {
    start: usize,
    deleted: String,
    inserted: String,
    caret_before: usize,
    caret_after: usize,
}

impl EditDelta {
    #[inline]
    fn byte_cost(&self) -> usize {
        self.deleted.len() + self.inserted.len() + size_of::<Self>()
    }
}

/// Interactive text buffer with selection anchor, caret, IME composition, and delta undo/redo.
#[derive(Debug, Clone)]
pub struct TextEditor {
    text: String,
    caret: usize,
    anchor: usize,
    preedit: Option<String>,
    undo_stack: VecDeque<EditDelta>,
    undo_bytes: usize,
    redo_stack: Vec<EditDelta>,
    pub multiline: bool,
}

impl Default for TextEditor {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextEditor {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let len = text.len();
        Self {
            text,
            caret: len,
            anchor: len,
            preedit: None,
            undo_stack: VecDeque::new(),
            undo_bytes: 0,
            redo_stack: Vec::new(),
            multiline: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns `true` when both the committed text and any active IME preedit are empty
    /// (zero heap allocation).
    #[inline]
    pub fn is_display_empty(&self) -> bool {
        self.text.is_empty() && self.preedit.as_deref().is_none_or(str::is_empty)
    }

    /// Borrows the display string without allocating when no IME preedit is active.
    #[inline]
    pub fn display_text_cow(&self) -> Cow<'_, str> {
        match &self.preedit {
            Some(comp) if !comp.is_empty() => {
                let mut out = String::with_capacity(self.text.len() + comp.len());
                out.push_str(&self.text[..self.caret]);
                out.push_str(comp);
                out.push_str(&self.text[self.caret..]);
                Cow::Owned(out)
            }
            _ => Cow::Borrowed(&self.text),
        }
    }

    /// Returns the display string including active IME preedit composition at the caret.
    pub fn display_text(&self) -> String {
        self.display_text_cow().into_owned()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn set_text(&mut self, next: impl Into<String>) {
        let next = next.into();
        if next == self.text {
            self.caret = self.text.len();
            self.anchor = self.caret;
            self.preedit = None;
            return;
        }
        let len = self.text.len();
        let next_len = next.len();
        self.apply_delta(0..len, &next, next_len);
        self.preedit = None;
    }

    pub fn clear(&mut self) {
        if !self.text.is_empty() {
            let len = self.text.len();
            self.apply_delta(0..len, "", 0);
            self.preedit = None;
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Places the caret at a valid UTF-8 byte boundary (optionally extending selection).
    pub fn set_caret(&mut self, byte_index: usize, extend_selection: bool) {
        let mut idx = byte_index.min(self.text.len());
        while idx > 0 && !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        self.caret = idx;
        if !extend_selection {
            self.anchor = idx;
        }
    }

    pub fn insert_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let filtered: std::borrow::Cow<'_, str> = if self.multiline || !s.contains(['\n', '\r']) {
            std::borrow::Cow::Borrowed(s)
        } else {
            std::borrow::Cow::Owned(s.chars().filter(|&c| c != '\n' && c != '\r').collect())
        };
        if filtered.is_empty() {
            return;
        }
        let range = self.selection();
        let new_caret = range.start + filtered.len();
        self.apply_delta(range, &filtered, new_caret);
        self.preedit = None;
    }

    pub fn set_preedit(&mut self, preedit: Option<String>) {
        self.preedit = preedit.filter(|s| !s.is_empty());
    }

    /// Returns `true` while an IME composition string is active (guards Enter-to-submit).
    pub fn is_composing(&self) -> bool {
        self.preedit.as_deref().is_some_and(|p| !p.is_empty())
    }

    pub fn commit_ime(&mut self, text: &str) {
        self.preedit = None;
        self.insert_text(text);
    }

    pub fn backspace(&mut self, word: bool) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.caret == 0 {
            return;
        }
        let prev = if word {
            prev_word_boundary(&self.text, self.caret)
        } else {
            prev_char_boundary(&self.text, self.caret)
        };
        let end = self.caret;
        self.apply_delta(prev..end, "", prev);
    }

    pub fn delete_forward(&mut self, word: bool) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.caret >= self.text.len() {
            return;
        }
        let next = if word {
            next_word_boundary(&self.text, self.caret)
        } else {
            next_char_boundary(&self.text, self.caret)
        };
        let start = self.caret;
        self.apply_delta(start..next, "", start);
    }

    pub fn delete_selection(&mut self) -> String {
        if !self.has_selection() {
            return String::new();
        }
        let range = self.selection();
        let removed = self.text[range.clone()].to_owned();
        let start = range.start;
        self.apply_delta(range, "", start);
        removed
    }

    pub fn move_left(&mut self, select: bool, word: bool) {
        if !select && self.has_selection() {
            self.caret = self.selection().start;
            self.anchor = self.caret;
            return;
        }
        self.caret = if word {
            prev_word_boundary(&self.text, self.caret)
        } else {
            prev_char_boundary(&self.text, self.caret)
        };
        if !select {
            self.anchor = self.caret;
        }
    }

    pub fn move_right(&mut self, select: bool, word: bool) {
        if !select && self.has_selection() {
            self.caret = self.selection().end;
            self.anchor = self.caret;
            return;
        }
        self.caret = if word {
            next_word_boundary(&self.text, self.caret)
        } else {
            next_char_boundary(&self.text, self.caret)
        };
        if !select {
            self.anchor = self.caret;
        }
    }

    pub fn move_home(&mut self, select: bool) {
        self.caret = 0;
        if !select {
            self.anchor = 0;
        }
    }

    pub fn move_end(&mut self, select: bool) {
        self.caret = self.text.len();
        if !select {
            self.anchor = self.caret;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(delta) = self.undo_stack.pop_back() else {
            return false;
        };
        self.undo_bytes = self.undo_bytes.saturating_sub(delta.byte_cost());
        let end = (delta.start + delta.inserted.len()).min(self.text.len());
        self.text.replace_range(delta.start..end, &delta.deleted);
        self.caret = delta.caret_before.min(self.text.len());
        self.anchor = self.caret;
        self.redo_stack.push(delta);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(delta) = self.redo_stack.pop() else {
            return false;
        };
        let end = (delta.start + delta.deleted.len()).min(self.text.len());
        self.text.replace_range(delta.start..end, &delta.inserted);
        self.caret = delta.caret_after.min(self.text.len());
        self.anchor = self.caret;
        self.push_undo_delta(delta);
        true
    }

    fn apply_delta(&mut self, range: Range<usize>, inserted: &str, new_caret: usize) {
        let caret_before = self.caret;
        let deleted = self.text[range.clone()].to_owned();
        let start = range.start;
        self.text.replace_range(range, inserted);
        self.caret = new_caret.min(self.text.len());
        self.anchor = self.caret;
        self.redo_stack.clear();
        self.push_undo_delta(EditDelta {
            start,
            deleted,
            inserted: inserted.to_owned(),
            caret_before,
            caret_after: self.caret,
        });
    }

    fn push_undo_delta(&mut self, delta: EditDelta) {
        let cost = delta.byte_cost();
        // If a single massive replacement exceeds the entire undo budget, keep history bounded cleanly.
        if cost > MAX_UNDO_BYTES {
            self.undo_stack.clear();
            self.undo_bytes = 0;
            return;
        }
        self.undo_bytes = self.undo_bytes.saturating_add(cost);
        self.undo_stack.push_back(delta);
        while self.undo_stack.len() > MAX_UNDO_OPS || self.undo_bytes > MAX_UNDO_BYTES {
            if let Some(evicted) = self.undo_stack.pop_front() {
                self.undo_bytes = self.undo_bytes.saturating_sub(evicted.byte_cost());
            } else {
                break;
            }
        }
    }
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    let mut i = idx - 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn prev_word_boundary(s: &str, idx: usize) -> usize {
    let prefix = &s[..idx];
    let mut iter = prefix.char_indices().rev().peekable();
    while let Some(&(_, ch)) = iter.peek() {
        if !ch.is_whitespace() {
            break;
        }
        iter.next();
    }
    let mut pos = 0;
    for (i, ch) in iter {
        if ch.is_whitespace() {
            pos = i + ch.len_utf8();
            break;
        }
        pos = i;
    }
    pos
}

fn next_word_boundary(s: &str, idx: usize) -> usize {
    let suffix = &s[idx..];
    let mut iter = suffix.char_indices().peekable();
    while let Some(&(_, ch)) = iter.peek() {
        if !ch.is_whitespace() {
            break;
        }
        iter.next();
    }
    for (i, ch) in iter {
        if ch.is_whitespace() {
            return idx + i;
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_handles_cyrillic_selection_undo_redo_and_ime() {
        let mut ed = TextEditor::new("Привет мир");
        ed.move_left(true, true);
        assert_eq!(ed.selected_text(), "мир");
        ed.insert_text("iney");
        assert_eq!(ed.text(), "Привет iney");

        ed.set_preedit(Some(String::from("🚀")));
        assert_eq!(ed.display_text(), "Привет iney🚀");
        ed.commit_ime("!");
        assert_eq!(ed.text(), "Привет iney!");

        assert!(ed.undo());
        assert_eq!(ed.text(), "Привет iney");
        assert!(ed.redo());
        assert_eq!(ed.text(), "Привет iney!");
    }
}
