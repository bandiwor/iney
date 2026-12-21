//! Atomic multi-cursor text editing, indentation, comments, search/replace, and Undo/Redo
//! for [`CodeDocument`].

use std::ops::Range;

use super::{
    CodeDocument, Cursor, UndoSnapshot, clamp_boundary, next_char_boundary, prev_char_boundary,
};

impl CodeDocument {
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
        // Compute dirty line from the first actual deletion start so backspacing across a
        // newline at column 0 marks the preceding line dirty too.
        let merged = merge_ranges(ranges);
        let first_byte = merged.first().map_or(0, |r| r.start);
        let first_line = self.byte_to_line_col(first_byte).0;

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
