//! Interactive single-line / multi-line text editing state machine supporting selection,
//! word navigation, clipboard, IME preedit/commit, and undo/redo history.

use std::ops::Range;

/// Interactive text buffer with selection anchor, caret, IME composition, and undo stack.
#[derive(Debug, Clone)]
pub struct TextEditor {
    text: String,
    caret: usize,
    anchor: usize,
    preedit: Option<String>,
    undo_stack: Vec<(String, usize)>,
    redo_stack: Vec<(String, usize)>,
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
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            multiline: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the display string including active IME preedit composition at the caret.
    pub fn display_text(&self) -> String {
        match &self.preedit {
            Some(comp) if !comp.is_empty() => {
                let mut out = String::with_capacity(self.text.len() + comp.len());
                out.push_str(&self.text[..self.caret]);
                out.push_str(comp);
                out.push_str(&self.text[self.caret..]);
                out
            }
            _ => self.text.clone(),
        }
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
        self.push_undo();
        self.text = next.into();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.preedit = None;
    }

    pub fn clear(&mut self) {
        if !self.text.is_empty() {
            self.push_undo();
            self.text.clear();
            self.caret = 0;
            self.anchor = 0;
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
        let filtered: String = if self.multiline {
            s.to_owned()
        } else {
            s.chars().filter(|&c| c != '\n' && c != '\r').collect()
        };
        if filtered.is_empty() {
            return;
        }
        self.push_undo();
        let range = self.selection();
        self.text.replace_range(range.clone(), &filtered);
        self.caret = range.start + filtered.len();
        self.anchor = self.caret;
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
        self.push_undo();
        let prev = if word {
            prev_word_boundary(&self.text, self.caret)
        } else {
            prev_char_boundary(&self.text, self.caret)
        };
        self.text.replace_range(prev..self.caret, "");
        self.caret = prev;
        self.anchor = prev;
    }

    pub fn delete_forward(&mut self, word: bool) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.caret >= self.text.len() {
            return;
        }
        self.push_undo();
        let next = if word {
            next_word_boundary(&self.text, self.caret)
        } else {
            next_char_boundary(&self.text, self.caret)
        };
        self.text.replace_range(self.caret..next, "");
    }

    pub fn delete_selection(&mut self) -> String {
        if !self.has_selection() {
            return String::new();
        }
        self.push_undo();
        let range = self.selection();
        let removed = self.text[range.clone()].to_owned();
        self.text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = range.start;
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
        let Some((prev_text, prev_caret)) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push((self.text.clone(), self.caret));
        self.text = prev_text;
        self.caret = prev_caret.min(self.text.len());
        self.anchor = self.caret;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((next_text, next_caret)) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push((self.text.clone(), self.caret));
        self.text = next_text;
        self.caret = next_caret.min(self.text.len());
        self.anchor = self.caret;
        true
    }

    fn push_undo(&mut self) {
        const MAX_UNDO: usize = 64;
        self.undo_stack.push((self.text.clone(), self.caret));
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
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
