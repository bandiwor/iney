//! Atomic multi-cursor text editing, indentation, comments, search/replace, and delta-compressed
//! Undo/Redo for [`CodeDocument`].

use std::ops::Range;
use std::time::Instant;

use super::{
    CodeDocument, Cursor, TextEdit, UndoGroupKind, clamp_boundary, next_char_boundary,
    prev_char_boundary,
};

impl CodeDocument {
    /// Inserts an auto-closing `(open, close)` pair at every collapsed cursor (placing the caret
    /// between them) and wraps every non-empty selection with `open`..`close` (preserving the
    /// inner selection) in one atomic multi-cursor undo step.
    pub fn insert_pair_all(&mut self, open: char, close: char) {
        self.normalize_cursors();
        let before_cursors = self.cursors.clone();
        let first_edit_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_edit_byte).0;
        let open_len = open.len_utf8();

        let mut edits: Vec<TextEdit> = Vec::with_capacity(self.cursors.len());
        let mut shapes: Vec<(usize, bool, bool, usize)> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let start = c.start();
            let end = c.end();
            let selected = &self.text[start..end];
            let mut inserted = String::with_capacity(open_len + selected.len() + close.len_utf8());
            inserted.push(open);
            inserted.push_str(selected);
            inserted.push(close);
            shapes.push((start, c.is_collapsed(), c.head >= c.anchor, selected.len()));
            edits.push(TextEdit {
                start,
                removed: selected.to_owned(),
                inserted,
            });
        }

        let mut deltas: Vec<isize> = Vec::with_capacity(edits.len());
        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), &e.inserted);
            deltas.push((e.inserted.len() as isize) - (e.removed.len() as isize));
        }
        deltas.reverse();

        let mut cumulative: isize = 0;
        for ((cursor, (orig_start, was_collapsed, forward, sel_len)), delta) in
            self.cursors.iter_mut().zip(shapes).zip(deltas)
        {
            let inner_start = ((orig_start as isize) + cumulative) as usize + open_len;
            *cursor = if was_collapsed {
                Cursor::caret(inner_start)
            } else if forward {
                Cursor::new(inner_start, inner_start + sel_len)
            } else {
                Cursor::new(inner_start + sel_len, inner_start)
            };
            cumulative += delta;
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// If every cursor is collapsed and sits immediately between a matching `(open, close)` pair
    /// from `pairs`, removes both characters around every cursor in one atomic undo step.
    pub fn delete_surrounding_pair_all(&mut self, pairs: &[(char, char)]) -> bool {
        self.normalize_cursors();
        if self.cursors.is_empty() || !self.cursors.iter().all(|c| c.is_collapsed()) {
            return false;
        }
        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let pos = c.head;
            if pos == 0 || pos >= self.text.len() {
                return false;
            }
            let prev_start = prev_char_boundary(&self.text, pos);
            let next_end = next_char_boundary(&self.text, pos);
            let Some(prev_ch) = self.text[prev_start..pos].chars().next() else {
                return false;
            };
            let Some(next_ch) = self.text[pos..next_end].chars().next() else {
                return false;
            };
            if !pairs.contains(&(prev_ch, next_ch)) {
                return false;
            }
            ranges.push(prev_start..next_end);
        }

        // Guard against overlapping deletion ranges when adjacent cursors sit inside `""`.
        if ranges.windows(2).any(|w| w[0].end > w[1].start) {
            return false;
        }

        let before_cursors = self.cursors.clone();
        let first_line = self.byte_to_line_col(ranges[0].start).0;
        let edits: Vec<TextEdit> = ranges
            .iter()
            .map(|r| TextEdit {
                start: r.start,
                removed: self.text[r.clone()].to_owned(),
                inserted: String::new(),
            })
            .collect();

        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), "");
        }

        let mut cumulative_removed = 0_usize;
        for (cursor, e) in self.cursors.iter_mut().zip(&edits) {
            let new_pos = e.start.saturating_sub(cumulative_removed);
            *cursor = Cursor::caret(new_pos);
            cumulative_removed += e.removed.len();
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
        true
    }

    /// If every cursor is collapsed and sits immediately between a matching bracket pair from
    /// `pairs` (e.g. `{|}`, `[|]`, `(|)`), expands into an indented middle line plus an aligned
    /// closing line (`\n{indent}{tab}\n{indent}`) in one atomic undo step.
    pub fn expand_bracket_newline_all(
        &mut self,
        pairs: &[(char, char)],
        tab_spaces: usize,
    ) -> bool {
        self.normalize_cursors();
        if self.cursors.is_empty() || !self.cursors.iter().all(|c| c.is_collapsed()) {
            return false;
        }
        for c in &self.cursors {
            let pos = c.head;
            if pos == 0 || pos >= self.text.len() {
                return false;
            }
            let prev_start = prev_char_boundary(&self.text, pos);
            let next_end = next_char_boundary(&self.text, pos);
            let prev_ch = self.text[prev_start..pos].chars().next();
            let next_ch = self.text[pos..next_end].chars().next();
            if !matches!((prev_ch, next_ch), (Some(o), Some(cl)) if pairs.contains(&(o, cl))) {
                return false;
            }
        }

        let before_cursors = self.cursors.clone();
        let first_line = self.byte_to_line_col(self.cursors[0].head).0;
        let extra = " ".repeat(tab_spaces.max(1));

        let mut edits: Vec<TextEdit> = Vec::with_capacity(self.cursors.len());
        let mut caret_offsets: Vec<usize> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let pos = c.head;
            let (line, _) = self.byte_to_line_col(pos);
            let line_slice = self.line_str(line).unwrap_or("");
            let prefix_len = pos
                .saturating_sub(self.line_starts[line])
                .min(line_slice.len());
            let before_caret = &line_slice[..clamp_boundary(line_slice, prefix_len)];
            let indent: String = before_caret
                .chars()
                .take_while(|ch| *ch == ' ' || *ch == '\t')
                .collect();
            let middle = format!("\n{indent}{extra}");
            let caret_rel = middle.len();
            let inserted = format!("{middle}\n{indent}");
            caret_offsets.push(caret_rel);
            edits.push(TextEdit {
                start: pos,
                removed: String::new(),
                inserted,
            });
        }

        for e in edits.iter().rev() {
            self.text.insert_str(e.start, &e.inserted);
        }

        let mut cumulative = 0_usize;
        for ((cursor, e), caret_rel) in self.cursors.iter_mut().zip(&edits).zip(caret_offsets) {
            *cursor = Cursor::caret(e.start + cumulative + caret_rel);
            cumulative += e.inserted.len();
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
        true
    }

    /// If every cursor is collapsed and immediately precedes `ch`, advances every cursor past `ch`
    /// without mutating text (closing-delimiter overtype).
    pub fn skip_over_char_all(&mut self, ch: char) -> bool {
        self.normalize_cursors();
        if self.cursors.is_empty() || !self.cursors.iter().all(|c| c.is_collapsed()) {
            return false;
        }
        let step = ch.len_utf8();
        for c in &self.cursors {
            if !self.text[c.head..].starts_with(ch) {
                return false;
            }
        }
        for c in &mut self.cursors {
            *c = Cursor::caret(c.head + step);
        }
        self.break_undo_group();
        true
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

    /// Inserts a newline at every cursor while preserving each line's leading indentation
    /// (adding an extra 4-space indent after `{`, `[`, or `(`).
    pub fn insert_newline_auto_indent(&mut self) {
        self.normalize_cursors();
        let before_cursors = self.cursors.clone();
        let first_edit_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_edit_byte).0;

        let mut edits: Vec<TextEdit> = Vec::with_capacity(self.cursors.len());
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
            edits.push(TextEdit {
                start,
                removed: self.text[start..end].to_owned(),
                inserted: format!("\n{indent}{extra}"),
            });
        }

        let mut deltas: Vec<(usize, usize, isize)> = Vec::with_capacity(edits.len());
        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), &e.inserted);
            let delta = (e.inserted.len() as isize) - (e.removed.len() as isize);
            deltas.push((e.start, e.inserted.len(), delta));
        }
        deltas.reverse();

        let mut cumulative: isize = 0;
        for (cursor, (orig_start, ins_len, delta)) in self.cursors.iter_mut().zip(deltas) {
            let new_pos = ((orig_start as isize) + cumulative + (ins_len as isize)) as usize;
            *cursor = Cursor::caret(new_pos);
            cumulative += delta;
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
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
        let before_cursors = self.cursors.clone();
        let first_line = lines[0];
        let mut edits: Vec<TextEdit> = Vec::with_capacity(lines.len());
        let mut shifts: Vec<(usize, usize)> = Vec::with_capacity(lines.len());
        for &line in &lines {
            let start = self.line_starts[line];
            edits.push(TextEdit {
                start,
                removed: String::new(),
                inserted: indent.clone(),
            });
            shifts.push((start, indent.len()));
        }
        for e in edits.iter().rev() {
            self.text.insert_str(e.start, &e.inserted);
        }
        for c in &mut self.cursors {
            c.anchor += shift_offset_for_insertions(c.anchor, &shifts);
            c.head += shift_offset_for_insertions(c.head, &shifts);
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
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
        let before_cursors = self.cursors.clone();
        let first_line = lines[0];
        let mut edits: Vec<TextEdit> = Vec::with_capacity(removals.len());
        for &(start, len) in &removals {
            edits.push(TextEdit {
                start,
                removed: self.text[start..(start + len)].to_owned(),
                inserted: String::new(),
            });
        }
        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), "");
        }
        for c in &mut self.cursors {
            c.anchor = shift_offset_for_removals(c.anchor, &removals);
            c.head = shift_offset_for_removals(c.head, &removals);
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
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
        let before_cursors = self.cursors.clone();
        let mut edits: Vec<TextEdit> = Vec::with_capacity(lines.len());

        if all_commented {
            let mut removals = Vec::new();
            for &line in &lines {
                let s = self.line_str(line).unwrap_or("");
                let ws = s.len() - s.trim_start().len();
                let rest = &s[ws..];
                if let Some(after) = rest.strip_prefix(prefix) {
                    let extra_space = usize::from(after.starts_with(' '));
                    let start = self.line_starts[line] + ws;
                    let len = prefix.len() + extra_space;
                    removals.push((start, len));
                    edits.push(TextEdit {
                        start,
                        removed: self.text[start..(start + len)].to_owned(),
                        inserted: String::new(),
                    });
                }
            }
            if edits.is_empty() {
                return;
            }
            for e in edits.iter().rev() {
                self.text
                    .replace_range(e.start..(e.start + e.removed.len()), "");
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
                let start = self.line_starts[line] + ws;
                insertions.push((start, insert_token.len()));
                edits.push(TextEdit {
                    start,
                    removed: String::new(),
                    inserted: insert_token.clone(),
                });
            }
            for e in edits.iter().rev() {
                self.text.insert_str(e.start, &e.inserted);
            }
            for c in &mut self.cursors {
                c.anchor += shift_offset_for_insertions(c.anchor, &insertions);
                c.head += shift_offset_for_insertions(c.head, &insertions);
            }
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// Duplicates every line touched by active cursors directly underneath itself atomically.
    pub fn duplicate_lines(&mut self) {
        let lines = self.touched_lines();
        if lines.is_empty() {
            return;
        }
        let first_line = lines[0];
        let before_cursors = self.cursors.clone();
        let mut edits = Vec::with_capacity(lines.len());
        let mut shifts = Vec::with_capacity(lines.len());
        for &line in &lines {
            if let Some(range) = self.line_range(line) {
                let copy = format!("\n{}", &self.text[range.clone()]);
                shifts.push((range.end, copy.len()));
                edits.push(TextEdit {
                    start: range.end,
                    removed: String::new(),
                    inserted: copy,
                });
            }
        }
        if edits.is_empty() {
            return;
        }
        for e in edits.iter().rev() {
            self.text.insert_str(e.start, &e.inserted);
        }
        for c in &mut self.cursors {
            c.anchor += shift_offset_for_insertions(c.anchor, &shifts);
            c.head += shift_offset_for_insertions(c.head, &shifts);
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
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
        } else if query.is_ascii() {
            // Zero-allocation ASCII case-insensitive byte scan. Valid for ANY UTF-8 haystack
            // because UTF-8 guarantees multi-byte sequences never contain ASCII bytes (`0x00..0x7F`).
            let hay = self.text.as_bytes();
            let needle = query.as_bytes();
            let nlen = needle.len();
            if nlen <= hay.len() {
                let first_lo = needle[0].to_ascii_lowercase();
                let first_hi = needle[0].to_ascii_uppercase();
                let mut i = 0;
                let limit = hay.len() - nlen;
                while i <= limit {
                    let b = hay[i];
                    if (b == first_lo || b == first_hi)
                        && hay[i + 1..i + nlen].eq_ignore_ascii_case(&needle[1..])
                    {
                        matches.push(i..i + nlen);
                        i += nlen;
                    } else {
                        i += 1;
                    }
                }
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
                // Skip mid-expansion indices produced by multi-char Unicode lowercase mappings (e.g. `İ`).
                if i > 0 && text_chars[i].0 == text_chars[i - 1].0 {
                    i += 1;
                    continue;
                }
                let mut found = true;
                for j in 0..qlen {
                    if text_chars[i + j].1 != q_chars[j] {
                        found = false;
                        break;
                    }
                }
                let ends_at_char_boundary = i + qlen == text_chars.len()
                    || text_chars[i + qlen].0 != text_chars[i + qlen - 1].0;
                if found && ends_at_char_boundary {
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
        let before_cursors = self.cursors.clone();
        let edit = TextEdit {
            start,
            removed: self.text[start..end].to_owned(),
            inserted: replacement.to_owned(),
        };
        if edit.removed.is_empty() && edit.inserted.is_empty() {
            return;
        }
        self.text.replace_range(start..end, replacement);
        self.cursors.clear();
        self.cursors.push(Cursor::caret(start + replacement.len()));
        let edits = vec![edit];
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// Applies an arbitrary set of byte-range replacements in a single atomic O(N) undoable
    /// transaction (used for LSP Rename, Formatting, and Code Actions). Overlapping ranges are
    /// skipped after ascending sort; existing cursor offsets are preserved across the edit.
    pub fn apply_byte_edits(&mut self, replacements: Vec<(Range<usize>, String)>) -> usize {
        if replacements.is_empty() {
            return 0;
        }
        let mut normalized: Vec<(Range<usize>, String)> = replacements
            .into_iter()
            .map(|(r, text)| {
                let s = self.clamp_char_boundary(r.start);
                let e = self.clamp_char_boundary(r.end).max(s);
                (s..e, text)
            })
            .collect();
        normalized.sort_by_key(|(r, _)| (r.start, r.end));

        let mut edits: Vec<TextEdit> = Vec::with_capacity(normalized.len());
        let mut prev_end = 0_usize;
        for (r, inserted) in normalized {
            if r.start < prev_end {
                continue;
            }
            if &self.text[r.start..r.end] == inserted.as_str() {
                continue;
            }
            prev_end = r.end;
            edits.push(TextEdit {
                start: r.start,
                removed: self.text[r.start..r.end].to_owned(),
                inserted,
            });
        }
        if edits.is_empty() {
            return 0;
        }
        let count = edits.len();
        let first_line = self.byte_to_line_col(edits[0].start).0;
        let before_cursors = self.cursors.clone();
        self.apply_sorted_edits_forward(&edits);
        for c in &mut self.cursors {
            c.anchor = shift_offset_for_edits(c.anchor, &edits).min(self.text.len());
            c.head = shift_offset_for_edits(c.head, &edits).min(self.text.len());
        }
        self.normalize_cursors();
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
        count
    }

    /// Applies sorted, non-overlapping edits in a single `O(N)` forward pass when `edits.len() > 1`
    /// (avoiding `O(M * N)` repeated `memmove`s in `replace_all` / multi-cursor `insert_all`).
    fn apply_sorted_edits_forward(&mut self, edits: &[TextEdit]) {
        if edits.is_empty() {
            return;
        }
        if edits.len() == 1 {
            let e = &edits[0];
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), &e.inserted);
            return;
        }
        let mut new_len = self.text.len() as isize;
        for e in edits {
            new_len += (e.inserted.len() as isize) - (e.removed.len() as isize);
        }
        let mut out = String::with_capacity(new_len.max(0) as usize);
        let mut cursor = 0_usize;
        for e in edits {
            out.push_str(&self.text[cursor..e.start]);
            out.push_str(&e.inserted);
            cursor = e.start + e.removed.len();
        }
        out.push_str(&self.text[cursor..]);
        self.text = out;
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
        let before_cursors = self.cursors.clone();
        let mut edits = Vec::with_capacity(count);
        for r in &matches {
            edits.push(TextEdit {
                start: r.start,
                removed: self.text[r.clone()].to_owned(),
                inserted: replacement.to_owned(),
            });
        }
        self.apply_sorted_edits_forward(&edits);
        let end_pos = matches[0].start + replacement.len();
        self.cursors.clear();
        self.cursors
            .push(Cursor::caret(end_pos.min(self.text.len())));
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();
        self.push_undo_entry(edits, before_cursors, after_cursors);
        count
    }

    /// Inserts `inserted` simultaneously at EVERY active cursor (replacing selections),
    /// recording a single atomic delta undo entry.
    pub fn insert_all(&mut self, inserted: &str) {
        self.normalize_cursors();
        let before_cursors = self.cursors.clone();
        let first_edit_byte = self.cursors.first().map_or(0, |c| c.start());
        let first_line = self.byte_to_line_col(first_edit_byte).0;

        let mut edits: Vec<TextEdit> = Vec::with_capacity(self.cursors.len());
        let mut deltas: Vec<(usize, isize)> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let start = c.start();
            let end = c.end();
            let removed_len = end - start;
            if removed_len > 0 || !inserted.is_empty() {
                edits.push(TextEdit {
                    start,
                    removed: self.text[start..end].to_owned(),
                    inserted: inserted.to_owned(),
                });
            }
            let delta = (inserted.len() as isize) - (removed_len as isize);
            deltas.push((start, delta));
        }
        if edits.is_empty() {
            return;
        }

        // Single-pass O(N) splice when multiple non-overlapping sorted edits are applied.
        self.apply_sorted_edits_forward(&edits);

        // Update every cursor position cumulatively left-to-right.
        let mut cumulative: isize = 0;
        for (cursor, (orig_start, delta)) in self.cursors.iter_mut().zip(deltas) {
            let new_pos = ((orig_start as isize) + cumulative + (inserted.len() as isize)) as usize;
            *cursor = Cursor::caret(new_pos);
            cumulative += delta;
        }
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();

        // Coalesce single-character collapsed typing into logical word/token/whitespace chunks.
        let single_char = single_non_newline_char(inserted);
        let all_collapsed_insert =
            single_char.is_some() && before_cursors.iter().all(|c| c.is_collapsed());
        if let Some(ch) = single_char
            && all_collapsed_insert
        {
            let now = Instant::now();
            let class = classify_undo_char(ch);
            if let Some(next_group) = coalesce_insert_group(self.undo_group, class)
                && self.within_undo_coalesce_window(now)
                && let Some(prev) = self.undo_stack.back_mut()
                && prev.after_cursors == before_cursors
                && prev.edits.len() == edits.len()
                && prev.edits.iter().all(|e| e.removed.is_empty())
            {
                for (prev_edit, cur_edit) in prev.edits.iter_mut().zip(&edits) {
                    prev_edit.inserted.push_str(&cur_edit.inserted);
                }
                prev.after_cursors = after_cursors;
                self.redo_stack.clear();
                self.undo_group = next_group;
                self.last_edit_at = Some(now);
                return;
            }
            let new_group = match class {
                UndoCharClass::Word => UndoGroupKind::InsertWord,
                UndoCharClass::Space => UndoGroupKind::InsertSpace,
                UndoCharClass::Punct => UndoGroupKind::InsertPunct,
            };
            self.push_undo_entry_with_group(
                edits,
                before_cursors,
                after_cursors,
                new_group,
                Some(now),
            );
            return;
        }
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// Deletes the active selection or the previous UTF-8 character at EVERY cursor atomically.
    pub fn backspace_all(&mut self) {
        self.backspace_inner(None);
    }

    /// Code-aware Backspace: when a collapsed cursor sits inside pure leading spaces at the start
    /// of a line, removes spaces back to the previous `tab_spaces` indent stop (e.g. 4 spaces -> 0,
    /// 6 spaces -> 4). Mid-line spaces, tabs, column 0, and selections behave like normal Backspace.
    pub fn backspace_indent_aware(&mut self, tab_spaces: usize) {
        self.backspace_inner((tab_spaces > 1).then_some(tab_spaces));
    }

    fn backspace_inner(&mut self, smart_tab_spaces: Option<usize>) {
        self.normalize_cursors();
        let before_cursors = self.cursors.clone();

        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            if !c.is_collapsed() {
                ranges.push(c.start()..c.end());
            } else if c.head > 0 {
                let mut start = prev_char_boundary(&self.text, c.head);
                if let Some(tab) = smart_tab_spaces {
                    let (line, col_bytes) = self.byte_to_line_col(c.head);
                    let line_start = self.line_starts[line];
                    if col_bytes > 0 && self.text[line_start..c.head].bytes().all(|b| b == b' ') {
                        let rem = col_bytes % tab;
                        let remove = if rem == 0 { tab } else { rem };
                        start = c.head.saturating_sub(remove);
                    }
                }
                ranges.push(start..c.head);
            } else {
                ranges.push(0..0);
            }
        }
        // Merge overlapping deletion ranges before applying back-to-front.
        // Compute dirty line from the first actual deletion start so backspacing across a
        // newline at column 0 marks the preceding line dirty too.
        let merged = merge_ranges(ranges);
        let first_byte = merged.first().map_or(0, |r| r.start);
        let first_line = self.byte_to_line_col(first_byte).0;

        let mut edits: Vec<TextEdit> = Vec::with_capacity(merged.len());
        for r in &merged {
            if r.start < r.end {
                edits.push(TextEdit {
                    start: r.start,
                    removed: self.text[r.clone()].to_owned(),
                    inserted: String::new(),
                });
            }
        }
        if edits.is_empty() {
            return;
        }
        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), "");
        }

        let mut new_cursors = Vec::with_capacity(merged.len());
        let mut removed_so_far = 0_usize;
        for r in merged {
            let pos = r.start.saturating_sub(removed_so_far);
            new_cursors.push(Cursor::caret(pos));
            removed_so_far += r.end - r.start;
        }
        self.cursors = new_cursors;
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();

        // Coalesce consecutive collapsed single-char Backspaces into word/whitespace chunks.
        let all_collapsed = before_cursors.iter().all(|c| c.is_collapsed());
        let first_char = if all_collapsed && edits.len() == before_cursors.len() {
            edits
                .first()
                .and_then(|e| single_non_newline_char(&e.removed))
                .filter(|_| {
                    edits
                        .iter()
                        .all(|e| single_non_newline_char(&e.removed).is_some())
                })
        } else {
            None
        };
        if let Some(ch) = first_char {
            let now = Instant::now();
            let class = classify_undo_char(ch);
            let strictly_disjoint = edits.iter().enumerate().all(|(i, e)| {
                e.start + e.removed.len() == before_cursors[i].head
                    && (i == 0 || e.start > before_cursors[i - 1].head)
            });
            if strictly_disjoint
                && let Some(next_group) = coalesce_backspace_group(self.undo_group, class)
                && self.within_undo_coalesce_window(now)
                && let Some(prev) = self.undo_stack.back_mut()
                && prev.after_cursors == before_cursors
                && prev.edits.len() == edits.len()
                && prev
                    .edits
                    .iter()
                    .zip(&edits)
                    .all(|(pe, ce)| pe.inserted.is_empty() && pe.start >= ce.removed.len())
            {
                for (prev_edit, cur_edit) in prev.edits.iter_mut().zip(&edits) {
                    prev_edit.start -= cur_edit.removed.len();
                    prev_edit.removed.insert_str(0, &cur_edit.removed);
                }
                prev.after_cursors = after_cursors;
                self.redo_stack.clear();
                self.undo_group = next_group;
                self.last_edit_at = Some(now);
                return;
            }
            let new_group = match class {
                UndoCharClass::Word => UndoGroupKind::BackspaceWord,
                UndoCharClass::Space => UndoGroupKind::BackspaceSpace,
                UndoCharClass::Punct => UndoGroupKind::BackspacePunct,
            };
            self.push_undo_entry_with_group(
                edits,
                before_cursors,
                after_cursors,
                new_group,
                Some(now),
            );
            return;
        }
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// Deletes the active selection or the next UTF-8 character at EVERY cursor atomically.
    pub fn delete_all(&mut self) {
        self.normalize_cursors();
        let before_cursors = self.cursors.clone();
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
        let mut edits: Vec<TextEdit> = Vec::with_capacity(merged.len());
        for r in &merged {
            if r.start < r.end {
                edits.push(TextEdit {
                    start: r.start,
                    removed: self.text[r.clone()].to_owned(),
                    inserted: String::new(),
                });
            }
        }
        if edits.is_empty() {
            return;
        }
        for e in edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), "");
        }

        let mut new_cursors = Vec::with_capacity(merged.len());
        let mut removed_so_far = 0_usize;
        for r in merged {
            let pos = r.start.saturating_sub(removed_so_far);
            new_cursors.push(Cursor::caret(pos));
            removed_so_far += r.end - r.start;
        }
        self.cursors = new_cursors;
        self.finish_edits(&edits, first_line, false);
        let after_cursors = self.cursors.clone();

        // Coalesce consecutive collapsed single-char forward Deletes into word/whitespace chunks.
        let all_collapsed = before_cursors.iter().all(|c| c.is_collapsed());
        let first_char = if all_collapsed && edits.len() == before_cursors.len() {
            edits
                .first()
                .and_then(|e| single_non_newline_char(&e.removed))
                .filter(|_| {
                    edits
                        .iter()
                        .all(|e| single_non_newline_char(&e.removed).is_some())
                })
        } else {
            None
        };
        if let Some(ch) = first_char {
            let now = Instant::now();
            let class = classify_undo_char(ch);
            let strictly_disjoint = edits.iter().enumerate().all(|(i, e)| {
                e.start == before_cursors[i].head
                    && (i + 1 == edits.len()
                        || e.start + e.removed.len() < before_cursors[i + 1].head)
            });
            if strictly_disjoint
                && let Some(next_group) = coalesce_delete_group(self.undo_group, class)
                && self.within_undo_coalesce_window(now)
                && let Some(prev) = self.undo_stack.back_mut()
                && prev.after_cursors == before_cursors
                && prev.edits.len() == edits.len()
                && prev.edits.iter().all(|pe| pe.inserted.is_empty())
            {
                for (prev_edit, cur_edit) in prev.edits.iter_mut().zip(&edits) {
                    prev_edit.removed.push_str(&cur_edit.removed);
                }
                prev.after_cursors = after_cursors;
                self.redo_stack.clear();
                self.undo_group = next_group;
                self.last_edit_at = Some(now);
                return;
            }
            let new_group = match class {
                UndoCharClass::Word => UndoGroupKind::DeleteWord,
                UndoCharClass::Space => UndoGroupKind::DeleteSpace,
                UndoCharClass::Punct => UndoGroupKind::DeletePunct,
            };
            self.push_undo_entry_with_group(
                edits,
                before_cursors,
                after_cursors,
                new_group,
                Some(now),
            );
            return;
        }
        self.push_undo_entry(edits, before_cursors, after_cursors);
    }

    /// Reverts the last multi-cursor edit atomically using compact forward delta replay.
    pub fn undo(&mut self) -> bool {
        self.break_undo_group();
        let Some(entry) = self.undo_stack.pop_back() else {
            return false;
        };
        let first_line = entry
            .edits
            .first()
            .map_or(0, |e| self.byte_to_line_col(e.start).0);
        // Applying recorded edits in forward ascending order restores `T1 -> T0` exactly:
        // after step `i-1`, prefix `0..edits[i].start` is back to `T0`, so edit `i` sits at `edits[i].start`.
        for e in &entry.edits {
            self.text
                .replace_range(e.start..(e.start + e.inserted.len()), &e.removed);
        }
        self.cursors.clone_from(&entry.before_cursors);
        self.finish_edits(&entry.edits, first_line, true);
        self.redo_stack.push_back(entry);
        true
    }

    /// Reapplies the last undone multi-cursor edit atomically using reverse delta replay.
    pub fn redo(&mut self) -> bool {
        self.break_undo_group();
        let Some(entry) = self.redo_stack.pop_back() else {
            return false;
        };
        let first_line = entry
            .edits
            .first()
            .map_or(0, |e| self.byte_to_line_col(e.start).0);
        for e in entry.edits.iter().rev() {
            self.text
                .replace_range(e.start..(e.start + e.removed.len()), &e.inserted);
        }
        self.cursors.clone_from(&entry.after_cursors);
        self.finish_edits(&entry.edits, first_line, false);
        self.undo_stack.push_back(entry);
        true
    }
}

fn shift_offset_for_edits(pos: usize, edits: &[TextEdit]) -> usize {
    let mut delta = 0_isize;
    for e in edits {
        let end = e.start + e.removed.len();
        if end <= pos {
            delta += (e.inserted.len() as isize) - (e.removed.len() as isize);
        } else if e.start < pos {
            return ((e.start as isize) + delta + (e.inserted.len() as isize)).max(0) as usize;
        } else {
            break;
        }
    }
    ((pos as isize) + delta).max(0) as usize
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UndoCharClass {
    Word,
    Space,
    Punct,
}

#[inline]
fn single_non_newline_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch == '\n' || ch == '\r' {
        return None;
    }
    Some(ch)
}

#[inline]
fn classify_undo_char(ch: char) -> UndoCharClass {
    if ch.is_alphanumeric() || ch == '_' {
        UndoCharClass::Word
    } else if ch == ' ' || ch == '\t' {
        UndoCharClass::Space
    } else {
        UndoCharClass::Punct
    }
}

#[inline]
const fn coalesce_insert_group(prev: UndoGroupKind, cur: UndoCharClass) -> Option<UndoGroupKind> {
    match (prev, cur) {
        (UndoGroupKind::InsertWord, UndoCharClass::Word) => Some(UndoGroupKind::InsertWord),
        // Trailing whitespace attaches to the preceding word/operator chunk; the next word starts fresh.
        (
            UndoGroupKind::InsertWord | UndoGroupKind::InsertPunct | UndoGroupKind::InsertSpace,
            UndoCharClass::Space,
        ) => Some(UndoGroupKind::InsertSpace),
        (UndoGroupKind::InsertPunct, UndoCharClass::Punct) => Some(UndoGroupKind::InsertPunct),
        _ => None,
    }
}

#[inline]
const fn coalesce_backspace_group(
    prev: UndoGroupKind,
    cur: UndoCharClass,
) -> Option<UndoGroupKind> {
    match (prev, cur) {
        (UndoGroupKind::BackspaceWord, UndoCharClass::Word) => Some(UndoGroupKind::BackspaceWord),
        (
            UndoGroupKind::BackspaceWord
            | UndoGroupKind::BackspacePunct
            | UndoGroupKind::BackspaceSpace,
            UndoCharClass::Space,
        ) => Some(UndoGroupKind::BackspaceSpace),
        (UndoGroupKind::BackspacePunct, UndoCharClass::Punct) => {
            Some(UndoGroupKind::BackspacePunct)
        }
        _ => None,
    }
}

#[inline]
const fn coalesce_delete_group(prev: UndoGroupKind, cur: UndoCharClass) -> Option<UndoGroupKind> {
    match (prev, cur) {
        (UndoGroupKind::DeleteWord, UndoCharClass::Word) => Some(UndoGroupKind::DeleteWord),
        (
            UndoGroupKind::DeleteWord | UndoGroupKind::DeletePunct | UndoGroupKind::DeleteSpace,
            UndoCharClass::Space,
        ) => Some(UndoGroupKind::DeleteSpace),
        (UndoGroupKind::DeletePunct, UndoCharClass::Punct) => Some(UndoGroupKind::DeletePunct),
        _ => None,
    }
}
