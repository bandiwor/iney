//! Configuration and reactive state controller for [`super::code_editor`].

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use iney_core::{FocusHandle, KeyContext, KeyEvent};
use iney_platform::Key;
use iney_reactive::{Signal, batch, create_signal};
use iney_text::{CodeDocument, Diagnostic, DiagnosticSeverity, MoveDir, SyntaxLanguage};

use super::plugin::{AutoClosePairsPlugin, CodeEditorPlugin, PluginAction};

pub const DEFAULT_EDITOR_FONT_SIZE: f32 = 13.5;
pub const MIN_EDITOR_FONT_SIZE: f32 = 6.0;
pub const MAX_EDITOR_FONT_SIZE: f32 = 64.0;
pub const EDITOR_FONT_ZOOM_STEP: f32 = 1.5;

/// Computes a crisp monospace line height for `font_size`.
#[must_use]
pub fn line_height_for_font(font_size: f32) -> f32 {
    (font_size.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE) * 1.56)
        .round()
        .max(10.0)
}

/// Computes proportional gutter width for `font_size`.
#[must_use]
pub fn gutter_width_for_font(font_size: f32) -> f32 {
    (font_size.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE) * 4.0)
        .round()
        .max(36.0)
}

/// Visual and editing configuration for [`super::code_editor`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodeEditorConfig {
    pub font_size: f32,
    pub line_height: f32,
    pub tab_spaces: usize,
    pub show_line_numbers: bool,
    pub show_minimap: bool,
    /// Optional shared workspace signal controlling minimap visibility across tabs/windows.
    pub minimap_visible: Option<Signal<bool>>,
    /// Optional shared workspace signal controlling editor font size (`Ctrl+-`, `Ctrl+=`, `Ctrl+0`).
    pub font_size_signal: Option<Signal<f32>>,
    /// Enables the built-in [`AutoClosePairsPlugin`] (brackets & string quotes, smart Enter, paired Backspace).
    pub auto_close_pairs: bool,
    /// Optional shared workspace signal toggling [`AutoClosePairsPlugin`] live across all tabs/windows.
    pub auto_close_signal: Option<Signal<bool>>,
    /// Optional shared workspace signal controlling tab width (`2`, `4`, `8`, etc.) live across tabs.
    pub tab_spaces_signal: Option<Signal<usize>>,
    pub read_only: bool,
}

impl Default for CodeEditorConfig {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_EDITOR_FONT_SIZE,
            line_height: 21.0,
            tab_spaces: 4,
            show_line_numbers: true,
            show_minimap: true,
            minimap_visible: None,
            font_size_signal: None,
            auto_close_pairs: true,
            auto_close_signal: None,
            tab_spaces_signal: None,
            read_only: false,
        }
    }
}

/// Reactive state controller backing a [`super::code_editor`] widget.
///
/// Cloning [`CodeEditorState`] is cheap (`Rc` + `Copy` signals) so status bars, search bars,
/// problems panels, and outline views can observe and control the active buffer reactively.
#[derive(Clone)]
pub struct CodeEditorState {
    doc: Rc<RefCell<CodeDocument>>,
    plugins: Rc<RefCell<Vec<Rc<dyn CodeEditorPlugin>>>>,
    /// Bumps on any text, cursor, selection, search, or diagnostic change.
    pub version: Signal<u64>,
    /// Bumps strictly when buffer text mutates (ideal trigger for background/live diagnostics).
    pub content_version: Signal<u64>,
    /// Bumps on cursor/selection mutations (drives lightweight overlay canvas; zero row rebuilds).
    pub(super) cursor_version: Signal<u64>,
    /// Bumps ONLY when all visible virtual-list line rows must be rebuilt (theme/zoom/multi-line/etc.).
    pub(super) full_lines_version: Signal<u64>,
    /// Bumps with specific line indices when a localized edit touches only a few lines (`RefreshVirtualIndices`).
    pub(super) dirty_line_indices: Signal<(u64, Vec<usize>)>,
    /// Bumps when search matches or active match index change (drives minimap cache & row highlights).
    pub(super) search_version: Signal<u64>,
    pub language: Signal<SyntaxLanguage>,
    pub line_count: Signal<usize>,
    /// 1-based `(line, col_chars)` of the primary cursor for direct status-bar display.
    pub cursor_line_col: Signal<(usize, usize)>,
    pub cursor_count: Signal<usize>,
    pub dirty: Signal<bool>,
    pub font_size: Signal<f32>,
    pub scroll_x: Signal<f32>,
    pub scroll_y: Signal<f32>,
    pub viewport_width: Signal<f32>,
    pub viewport_height: Signal<f32>,
    pub scroll_to_line: Signal<Option<usize>>,
    pub scroll_to_offset: Signal<Option<f32>>,
    pub search_query: Signal<String>,
    pub search_case_sensitive: Signal<bool>,
    pub search_matches: Signal<Vec<Range<usize>>>,
    pub active_match: Signal<usize>,
    pub diagnostics_version: Signal<u64>,
    pub error_count: Signal<usize>,
    pub warning_count: Signal<usize>,
    pub show_minimap: Signal<bool>,
    pub focus: FocusHandle,
}

impl std::fmt::Debug for CodeEditorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeEditorState")
            .field("lines", &self.line_count.get_untracked())
            .field("cursors", &self.cursor_count.get_untracked())
            .field("dirty", &self.dirty.get_untracked())
            .finish_non_exhaustive()
    }
}

impl CodeEditorState {
    /// Creates a new editor buffer initialized with `initial` text and syntax `language`.
    #[must_use]
    pub fn new(initial: impl Into<String>, language: SyntaxLanguage) -> Self {
        let mut doc = CodeDocument::new(initial);
        let _ = doc.take_dirty_lines();
        let lines = doc.line_count();
        Self {
            doc: Rc::new(RefCell::new(doc)),
            plugins: Rc::new(RefCell::new(Vec::new())),
            version: create_signal(1_u64),
            content_version: create_signal(1_u64),
            cursor_version: create_signal(1_u64),
            full_lines_version: create_signal(1_u64),
            dirty_line_indices: create_signal((0_u64, Vec::new())),
            search_version: create_signal(0_u64),
            language: create_signal(language),
            line_count: create_signal(lines),
            cursor_line_col: create_signal((1, 1)),
            cursor_count: create_signal(1),
            dirty: create_signal(false),
            font_size: create_signal(DEFAULT_EDITOR_FONT_SIZE),
            scroll_x: create_signal(0.0_f32),
            scroll_y: create_signal(0.0_f32),
            viewport_width: create_signal(640.0_f32),
            viewport_height: create_signal(400.0_f32),
            scroll_to_line: create_signal(None),
            scroll_to_offset: create_signal(None),
            search_query: create_signal(String::new()),
            search_case_sensitive: create_signal(false),
            search_matches: create_signal(Vec::new()),
            active_match: create_signal(0),
            diagnostics_version: create_signal(0),
            error_count: create_signal(0),
            warning_count: create_signal(0),
            show_minimap: create_signal(true),
            focus: FocusHandle::new(),
        }
    }

    /// Borrows the underlying [`CodeDocument`] immutably.
    pub fn with_doc<R>(&self, f: impl FnOnce(&CodeDocument) -> R) -> R {
        let borrowed = self.doc.borrow();
        f(&borrowed)
    }

    /// Attaches a custom [`CodeEditorPlugin`] to this editor buffer (replacing any existing plugin
    /// with the same [`CodeEditorPlugin::id`]).
    pub fn add_plugin(&self, plugin: impl CodeEditorPlugin + 'static) {
        let plugin: Rc<dyn CodeEditorPlugin> = Rc::new(plugin);
        let id = plugin.id();
        let mut list = self.plugins.borrow_mut();
        list.retain(|p| p.id() != id);
        list.push(plugin);
    }

    /// Removes a previously attached [`CodeEditorPlugin`] by its [`CodeEditorPlugin::id`].
    pub fn remove_plugin(&self, id: &str) -> bool {
        let mut list = self.plugins.borrow_mut();
        let before = list.len();
        list.retain(|p| p.id() != id);
        list.len() != before
    }

    /// Returns `true` if a custom [`CodeEditorPlugin`] with `id` is currently attached.
    #[must_use]
    pub fn has_plugin(&self, id: &str) -> bool {
        self.plugins.borrow().iter().any(|p| p.id() == id)
    }

    pub(crate) fn with_doc_mut<R>(&self, f: impl FnOnce(&mut CodeDocument) -> R) -> R {
        let mut borrowed = self.doc.borrow_mut();
        f(&mut borrowed)
    }

    /// Returns a cloned snapshot of the buffer text.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.borrow().text().to_owned()
    }

    /// Returns the currently selected UTF-8 text (multi-cursor selections joined by `\n`).
    #[must_use]
    pub fn selected_text(&self) -> String {
        self.doc.borrow().selected_text()
    }

    /// Returns `true` if any cursor currently has a non-empty text selection.
    #[must_use]
    pub fn has_selection(&self) -> bool {
        self.doc
            .borrow()
            .cursors()
            .iter()
            .any(|c| c.anchor != c.head)
    }

    /// Selects the entire document.
    pub fn select_all(&self) {
        self.doc.borrow_mut().select_all();
        self.sync_cursor_only(false);
    }

    /// Copies the active selection (or current line if nothing is selected) and returns it.
    #[must_use]
    pub fn copy_selection_or_line(&self) -> Option<String> {
        let doc = self.doc.borrow();
        let selected = doc.selected_text();
        if !selected.is_empty() {
            return Some(selected);
        }
        let line = doc.primary_line_col_chars().0;
        let line_txt = doc.line_str(line)?;
        Some(format!("{line_txt}\n"))
    }

    /// Cuts the active selection (or current line if nothing is selected) and returns the cut text.
    #[must_use]
    pub fn cut_selection_or_line(&self) -> Option<String> {
        let cut = {
            let mut doc = self.doc.borrow_mut();
            let selected = doc.cut_selected();
            if selected.is_empty() {
                let line = doc.primary_line_col_chars().0;
                if let Some(range) = doc.line_full_range(line) {
                    let removed = doc.text().get(range.clone()).unwrap_or("").to_owned();
                    doc.set_selection(range.start, range.end);
                    let _ = doc.cut_selected();
                    (!removed.is_empty()).then_some(removed)
                } else {
                    None
                }
            } else {
                Some(selected)
            }
        };
        if cut.is_some() {
            self.after_content_mutation(true);
        }
        cut
    }

    /// Deletes the current line(s) containing cursors.
    pub fn delete_lines(&self) {
        let mut changed = false;
        {
            let mut doc = self.doc.borrow_mut();
            let line = doc.primary_line_col_chars().0;
            if let Some(range) = doc.line_full_range(line)
                && !range.is_empty()
            {
                doc.set_selection(range.start, range.end);
                let _ = doc.cut_selected();
                changed = true;
            }
        }
        if changed {
            self.after_content_mutation(true);
        }
    }

    /// Transforms the currently selected text in place (e.g. uppercase / lowercase).
    /// Returns `true` if the document changed.
    pub fn transform_selection(&self, f: impl FnOnce(&str) -> String) -> bool {
        let current = self.doc.borrow().selected_text();
        if current.is_empty() {
            return false;
        }
        let next = f(&current);
        if next == current {
            return false;
        }
        self.insert_text(&next);
        true
    }

    /// Strips trailing spaces/tabs from every line in the document (preserving line endings).
    /// Returns `true` if any line was modified.
    pub fn trim_trailing_whitespace(&self) -> bool {
        let original = self.text();
        let mut out = String::with_capacity(original.len());
        let mut changed = false;
        for chunk in original.split_inclusive('\n') {
            let (body, nl) = if let Some(s) = chunk.strip_suffix("\r\n") {
                (s, "\r\n")
            } else if let Some(s) = chunk.strip_suffix('\n') {
                (s, "\n")
            } else {
                (chunk, "")
            };
            let trimmed = body.trim_end_matches([' ', '\t']);
            if trimmed.len() != body.len() {
                changed = true;
            }
            out.push_str(trimmed);
            out.push_str(nl);
        }
        if !changed {
            return false;
        }
        {
            let mut doc = self.doc.borrow_mut();
            let prev_head = doc.primary_cursor().head;
            let total_len = doc.text().len();
            doc.replace_range(0..total_len, &out);
            let mut clamped = prev_head.min(doc.text().len());
            while clamped > 0 && !doc.text().is_char_boundary(clamped) {
                clamped -= 1;
            }
            doc.set_cursor(clamped);
        }
        self.after_content_mutation(false);
        true
    }

    /// Replaces the entire buffer contents and resets undo/dirty state (e.g. when loading a file).
    pub fn set_text(&self, text: impl Into<String>, language: SyntaxLanguage) {
        let mut new_doc = CodeDocument::new(text);
        let _ = new_doc.take_dirty_lines();
        let lines = new_doc.line_count();
        *self.doc.borrow_mut() = new_doc;
        batch(|| {
            self.language.set(language);
            self.line_count.set(lines);
            self.cursor_line_col.set((1, 1));
            self.cursor_count.set(1);
            self.dirty.set(false);
            self.error_count.set(0);
            self.warning_count.set(0);
            self.diagnostics_version.update(|v| *v = v.wrapping_add(1));
            self.search_matches.set(Vec::new());
            self.active_match.set(0);
            self.search_version.update(|v| *v = v.wrapping_add(1));
            self.scroll_x.set(0.0);
            self.scroll_to_line.set(Some(0));
            self.scroll_to_offset.set(Some(0.0));
            self.content_version.update(|v| *v = v.wrapping_add(1));
            self.cursor_version.update(|v| *v = v.wrapping_add(1));
            self.full_lines_version.update(|v| *v = v.wrapping_add(1));
            self.version.update(|v| *v = v.wrapping_add(1));
        });
        let q = self.search_query.get_untracked();
        if !q.is_empty() {
            self.recompute_search();
        }
    }

    /// Marks the buffer clean after saving to disk and seals the active undo group so edits
    /// made after a save checkpoint never merge into pre-save typing.
    pub fn mark_saved(&self) {
        self.doc.borrow_mut().break_undo_group();
        if self.dirty.get_untracked() {
            self.dirty.set(false);
        }
    }

    /// Increases the buffer's font size by one zoom step (clamped to `6.0..=64.0`).
    pub fn zoom_in(&self) {
        self.set_font_size(self.font_size.get_untracked() + EDITOR_FONT_ZOOM_STEP);
    }

    /// Decreases the buffer's font size by one zoom step (clamped to `6.0..=64.0`).
    pub fn zoom_out(&self) {
        self.set_font_size(self.font_size.get_untracked() - EDITOR_FONT_ZOOM_STEP);
    }

    /// Resets the buffer's font size to the default (`13.5` px).
    pub fn zoom_reset(&self) {
        self.set_font_size(DEFAULT_EDITOR_FONT_SIZE);
    }

    /// Sets the buffer's font size in logical pixels (`6.0..=64.0`).
    pub fn set_font_size(&self, px: f32) {
        let clamped = px.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
        if (self.font_size.get_untracked() - clamped).abs() > 0.05 {
            self.font_size.set(clamped);
        }
    }

    /// Replaces inline diagnostics on this buffer and updates error/warning counters reactively.
    /// No-ops cleanly when diagnostics are unchanged, and selectively refreshes only affected lines
    /// when few lines changed (avoiding full visible-row rebuilds during live editing).
    pub fn set_diagnostics(&self, diagnostics: Vec<Diagnostic>) {
        let mut errs = 0_usize;
        let mut warns = 0_usize;
        for d in &diagnostics {
            match d.severity {
                DiagnosticSeverity::Error => errs += 1,
                DiagnosticSeverity::Warning => warns += 1,
                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {}
            }
        }
        let localized_lines = {
            let mut doc = self.doc.borrow_mut();
            if doc.diagnostics() == diagnostics.as_slice() {
                return;
            }
            let mut affected: Option<Vec<usize>> = Some(Vec::new());
            let mut collect = |list: &[Diagnostic]| {
                for d in list {
                    let Some(ref mut lines) = affected else {
                        return;
                    };
                    let l0 = doc.byte_to_line_col(d.range.start).0;
                    let l1 = doc.byte_to_line_col(d.range.end).0;
                    if l1.saturating_sub(l0) > 16 {
                        affected = None;
                        return;
                    }
                    for line in l0..=l1 {
                        if !lines.contains(&line) {
                            if lines.len() >= 16 {
                                affected = None;
                                return;
                            }
                            lines.push(line);
                        }
                    }
                }
            };
            collect(doc.diagnostics());
            collect(&diagnostics);
            doc.set_diagnostics(diagnostics);
            affected
        };
        batch(|| {
            if self.error_count.get_untracked() != errs {
                self.error_count.set(errs);
            }
            if self.warning_count.get_untracked() != warns {
                self.warning_count.set(warns);
            }
            self.diagnostics_version.update(|v| *v = v.wrapping_add(1));
            if let Some(lines) = localized_lines
                && !lines.is_empty()
            {
                self.dirty_line_indices.update(|(g, slots)| {
                    *g = g.wrapping_add(1);
                    *slots = lines;
                });
            } else {
                self.full_lines_version.update(|v| *v = v.wrapping_add(1));
            }
            self.version.update(|v| *v = v.wrapping_add(1));
        });
    }

    /// Returns a cloned snapshot of all active diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.doc.borrow().diagnostics().to_vec()
    }

    /// Moves the primary cursor to 0-based `line`, scrolls it into view, and focuses the editor.
    pub fn jump_to_line(&self, line: usize) {
        let target = {
            let mut doc = self.doc.borrow_mut();
            let clamped = line.min(doc.line_count().saturating_sub(1));
            let byte = doc.line_col_to_byte(clamped, 0);
            doc.set_cursor(byte);
            clamped
        };
        self.sync_cursor_only(true);
        self.scroll_to_line.set(Some(target));
        self.focus.focus();
    }

    /// Moves the primary cursor to `byte_pos`, scrolls its line into view, and focuses the editor.
    pub fn jump_to_byte(&self, byte_pos: usize) {
        let line = {
            let mut doc = self.doc.borrow_mut();
            doc.set_cursor(byte_pos);
            doc.primary_line_col().0
        };
        self.sync_cursor_only(true);
        self.scroll_to_line.set(Some(line));
        self.focus.focus();
    }

    /// Updates the live search query and highlights all matches across the buffer.
    pub fn update_search(&self, query: impl Into<String>, case_sensitive: bool) {
        let q = query.into();
        batch(|| {
            self.search_query.set(q);
            self.search_case_sensitive.set(case_sensitive);
        });
        self.recompute_search();
        self.select_active_match(false);
    }

    /// Advances to the next search match and scrolls it into view.
    pub fn next_match(&self) {
        let (len, old_range, new_idx, new_range) = self.search_matches.with_untracked(|matches| {
            let len = matches.len();
            if len == 0 {
                return (0, None, 0, None);
            }
            let cur = self.active_match.get_untracked().min(len - 1);
            let next = (cur + 1) % len;
            (
                len,
                matches.get(cur).cloned(),
                next,
                matches.get(next).cloned(),
            )
        });
        if len == 0 {
            return;
        }
        self.active_match.set(new_idx);
        self.refresh_match_lines(old_range, new_range);
        self.select_active_match(true);
    }

    /// Moves to the previous search match and scrolls it into view.
    pub fn prev_match(&self) {
        let (len, old_range, new_idx, new_range) = self.search_matches.with_untracked(|matches| {
            let len = matches.len();
            if len == 0 {
                return (0, None, 0, None);
            }
            let cur = self.active_match.get_untracked().min(len - 1);
            let prev = if cur == 0 { len - 1 } else { cur - 1 };
            (
                len,
                matches.get(cur).cloned(),
                prev,
                matches.get(prev).cloned(),
            )
        });
        if len == 0 {
            return;
        }
        self.active_match.set(new_idx);
        self.refresh_match_lines(old_range, new_range);
        self.select_active_match(true);
    }

    /// Replaces the currently active search match with `replacement`.
    pub fn replace_active_match(&self, replacement: &str) -> bool {
        let range = self.search_matches.with_untracked(|m| {
            let idx = self.active_match.get_untracked();
            m.get(idx).cloned()
        });
        let Some(r) = range else {
            return false;
        };
        self.doc.borrow_mut().replace_range(r, replacement);
        self.after_content_mutation(true);
        true
    }

    /// Replaces every search match with `replacement` in one atomic undo entry.
    pub fn replace_all_matches(&self, replacement: &str) -> usize {
        let query = self.search_query.get_untracked();
        if query.is_empty() {
            return 0;
        }
        let cs = self.search_case_sensitive.get_untracked();
        let count = self.doc.borrow_mut().replace_all(&query, replacement, cs);
        if count > 0 {
            self.after_content_mutation(true);
        }
        count
    }

    pub fn undo(&self) -> bool {
        let ok = self.doc.borrow_mut().undo();
        if ok {
            self.after_content_mutation(true);
        }
        ok
    }

    pub fn redo(&self) -> bool {
        let ok = self.doc.borrow_mut().redo();
        if ok {
            self.after_content_mutation(true);
        }
        ok
    }

    pub fn toggle_comment(&self) {
        let prefix = self.language.get_untracked().comment_prefix();
        self.doc.borrow_mut().toggle_line_comment(prefix);
        self.after_content_mutation(false);
    }

    pub fn indent(&self, spaces: usize) {
        self.doc.borrow_mut().indent_lines(spaces);
        self.after_content_mutation(false);
    }

    pub fn outdent(&self, spaces: usize) {
        self.doc.borrow_mut().outdent_lines(spaces);
        self.after_content_mutation(false);
    }

    pub fn add_next_occurrence(&self) -> bool {
        let ok = self.doc.borrow_mut().add_cursor_next_occurrence();
        if ok {
            self.sync_cursor_only(true);
        }
        ok
    }

    pub fn duplicate_lines(&self) {
        self.doc.borrow_mut().duplicate_lines();
        self.after_content_mutation(true);
    }

    /// Inserts UTF-8 text at every active cursor atomically (used by typing, paste, and IME).
    pub fn insert_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.doc.borrow_mut().insert_all(text);
        self.after_content_mutation(true);
    }

    /// Handles an IDE key event against this buffer, updating clipboard via `kctx` when copying/cutting.
    pub fn handle_key_event(
        &self,
        ev: &KeyEvent<'_>,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
    ) -> bool {
        let mods = ev.modifiers;
        match ev.key {
            Key::Escape => {
                let had_multi = self.doc.borrow().cursors().len() > 1;
                if had_multi {
                    self.doc.borrow_mut().clear_secondary_cursors();
                    self.sync_cursor_only(false);
                    return true;
                }
                false
            }
            Key::ArrowLeft => {
                let dir = if mods.ctrl {
                    MoveDir::WordLeft
                } else {
                    MoveDir::Left
                };
                self.doc.borrow_mut().move_cursors(dir, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::ArrowRight => {
                let dir = if mods.ctrl {
                    MoveDir::WordRight
                } else {
                    MoveDir::Right
                };
                self.doc.borrow_mut().move_cursors(dir, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::ArrowUp => {
                self.doc.borrow_mut().move_cursors(MoveDir::Up, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::ArrowDown => {
                if mods.alt && mods.shift && !cfg.read_only {
                    self.duplicate_lines();
                    return true;
                }
                self.doc
                    .borrow_mut()
                    .move_cursors(MoveDir::Down, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::Home => {
                let dir = if mods.ctrl {
                    MoveDir::DocStart
                } else {
                    MoveDir::LineStart
                };
                self.doc.borrow_mut().move_cursors(dir, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::End => {
                let dir = if mods.ctrl {
                    MoveDir::DocEnd
                } else {
                    MoveDir::LineEnd
                };
                self.doc.borrow_mut().move_cursors(dir, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::PageUp => {
                let lh = line_height_for_font(
                    cfg.font_size_signal
                        .map_or_else(|| self.font_size.get_untracked(), Signal::get_untracked),
                );
                let step = ((self.viewport_height.get_untracked() / lh.max(1.0)) as usize)
                    .saturating_sub(2)
                    .max(5);
                self.doc
                    .borrow_mut()
                    .move_cursors(MoveDir::PageUp(step), mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::PageDown => {
                let lh = line_height_for_font(
                    cfg.font_size_signal
                        .map_or_else(|| self.font_size.get_untracked(), Signal::get_untracked),
                );
                let step = ((self.viewport_height.get_untracked() / lh.max(1.0)) as usize)
                    .saturating_sub(2)
                    .max(5);
                self.doc
                    .borrow_mut()
                    .move_cursors(MoveDir::PageDown(step), mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::Character('=' | '+') if mods.ctrl && !mods.alt => {
                let target = cfg.font_size_signal.unwrap_or(self.font_size);
                let next = (target.get_untracked() + EDITOR_FONT_ZOOM_STEP)
                    .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
                target.set(next);
                true
            }
            Key::Character('-' | '_') if mods.ctrl && !mods.alt => {
                let target = cfg.font_size_signal.unwrap_or(self.font_size);
                let next = (target.get_untracked() - EDITOR_FONT_ZOOM_STEP)
                    .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
                target.set(next);
                true
            }
            Key::Character('0') if mods.ctrl && !mods.alt => {
                let target = cfg.font_size_signal.unwrap_or(self.font_size);
                target.set(DEFAULT_EDITOR_FONT_SIZE);
                true
            }
            Key::Character('a' | 'A') if mods.ctrl && !mods.alt && !mods.shift => {
                self.doc.borrow_mut().select_all();
                self.sync_cursor_only(false);
                true
            }
            Key::Character('c' | 'C') if mods.ctrl && !mods.alt && !mods.shift => {
                let selected = self.doc.borrow().selected_text();
                if !selected.is_empty() {
                    kctx.set_clipboard(selected);
                }
                true
            }
            Key::Character('x' | 'X')
                if mods.ctrl && !mods.alt && !mods.shift && !cfg.read_only =>
            {
                let cut = self.doc.borrow_mut().cut_selected();
                if !cut.is_empty() {
                    kctx.set_clipboard(cut);
                    self.after_content_mutation(true);
                }
                true
            }
            Key::Character('v' | 'V')
                if mods.ctrl && !mods.alt && !mods.shift && !cfg.read_only =>
            {
                if let Some(clip) = ev.clipboard_in
                    && !clip.is_empty()
                {
                    self.insert_text(clip);
                }
                true
            }
            Key::Character('z' | 'Z') if mods.ctrl && !mods.alt && !cfg.read_only => {
                if mods.shift {
                    let _ = self.redo();
                } else {
                    let _ = self.undo();
                }
                true
            }
            Key::Character('y' | 'Y') if mods.ctrl && !mods.alt && !cfg.read_only => {
                let _ = self.redo();
                true
            }
            Key::Character('d' | 'D') if mods.ctrl && !mods.alt => {
                if mods.shift {
                    if !cfg.read_only {
                        self.duplicate_lines();
                    }
                } else {
                    let _ = self.add_next_occurrence();
                }
                true
            }
            Key::Character('/') if mods.ctrl && !mods.alt && !cfg.read_only => {
                self.toggle_comment();
                true
            }
            Key::Tab if !mods.ctrl && !mods.alt && !cfg.read_only => {
                let tab_w = cfg
                    .tab_spaces_signal
                    .map_or(cfg.tab_spaces, Signal::get_untracked)
                    .clamp(1, 16);
                if mods.shift {
                    self.outdent(tab_w);
                } else {
                    self.indent(tab_w);
                }
                true
            }
            Key::Enter if !mods.ctrl && !mods.alt && !cfg.read_only => {
                let tab_w = cfg
                    .tab_spaces_signal
                    .map_or(cfg.tab_spaces, Signal::get_untracked)
                    .clamp(1, 16);
                match self.run_plugins(cfg, |plugin, doc, lang| plugin.on_enter(doc, lang, tab_w)) {
                    PluginAction::MutatedText => self.after_content_mutation(true),
                    PluginAction::MovedCursor => self.sync_cursor_only(true),
                    PluginAction::Pass => {
                        self.doc.borrow_mut().insert_newline_auto_indent();
                        self.after_content_mutation(true);
                    }
                }
                true
            }
            Key::Backspace if !mods.alt && !cfg.read_only => {
                let tab_w = cfg
                    .tab_spaces_signal
                    .map_or(cfg.tab_spaces, Signal::get_untracked)
                    .clamp(1, 16);
                if mods.ctrl {
                    let mut doc = self.doc.borrow_mut();
                    doc.move_cursors(MoveDir::WordLeft, true);
                    doc.backspace_all();
                    drop(doc);
                    self.after_content_mutation(true);
                } else {
                    match self.run_plugins(cfg, |plugin, doc, lang| {
                        plugin.on_backspace(doc, lang, tab_w)
                    }) {
                        PluginAction::MutatedText => self.after_content_mutation(true),
                        PluginAction::MovedCursor => self.sync_cursor_only(true),
                        PluginAction::Pass => {
                            if self.language.get_untracked().uses_smart_indent_backspace()
                                && tab_w > 1
                            {
                                self.doc.borrow_mut().backspace_indent_aware(tab_w);
                            } else {
                                self.doc.borrow_mut().backspace_all();
                            }
                            self.after_content_mutation(true);
                        }
                    }
                }
                true
            }
            Key::Delete if !mods.alt && !cfg.read_only => {
                if mods.ctrl {
                    self.doc.borrow_mut().move_cursors(MoveDir::WordRight, true);
                }
                self.doc.borrow_mut().delete_all();
                self.after_content_mutation(true);
                true
            }
            Key::Space if !mods.ctrl && !mods.alt && !cfg.read_only => {
                self.insert_text(" ");
                true
            }
            _ => {
                if !cfg.read_only
                    && !mods.ctrl
                    && !mods.alt
                    && !mods.super_key
                    && let Some(t) = ev.text
                    && !t.is_empty()
                    && !t.chars().all(char::is_control)
                {
                    let mut chars = t.chars();
                    let single_ch = chars.next().filter(|_| chars.next().is_none());
                    if let Some(ch) = single_ch {
                        let tab_w = cfg
                            .tab_spaces_signal
                            .map_or(cfg.tab_spaces, Signal::get_untracked)
                            .clamp(1, 16);
                        match self.run_plugins(cfg, |plugin, doc, lang| {
                            plugin.on_char_input(doc, lang, ch, tab_w)
                        }) {
                            PluginAction::MutatedText => {
                                self.after_content_mutation(true);
                                return true;
                            }
                            PluginAction::MovedCursor => {
                                self.sync_cursor_only(true);
                                return true;
                            }
                            PluginAction::Pass => {}
                        }
                    }
                    self.insert_text(t);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn run_plugins(
        &self,
        cfg: CodeEditorConfig,
        mut call: impl FnMut(&dyn CodeEditorPlugin, &mut CodeDocument, SyntaxLanguage) -> PluginAction,
    ) -> PluginAction {
        let lang = self.language.get_untracked();
        let has_custom = !self.plugins.borrow().is_empty();
        let mut has_custom_auto_close = false;
        let mut doc = self.doc.borrow_mut();
        if has_custom {
            let custom: Vec<Rc<dyn CodeEditorPlugin>> = self.plugins.borrow().clone();
            for plugin in &custom {
                if plugin.id() == "auto-close-pairs" {
                    has_custom_auto_close = true;
                }
                let act = call(plugin.as_ref(), &mut doc, lang);
                if act != PluginAction::Pass {
                    return act;
                }
            }
        }
        let auto_close_on = cfg
            .auto_close_signal
            .map_or(cfg.auto_close_pairs, Signal::get_untracked);
        if auto_close_on && !has_custom_auto_close {
            let builtin = AutoClosePairsPlugin::new();
            let act = call(&builtin, &mut doc, lang);
            if act != PluginAction::Pass {
                return act;
            }
        }
        PluginAction::Pass
    }

    fn refresh_match_lines(
        &self,
        old_range: Option<Range<usize>>,
        new_range: Option<Range<usize>>,
    ) {
        let mut lines = Vec::with_capacity(4);
        let doc = self.doc.borrow();
        for r in old_range.into_iter().chain(new_range) {
            let l0 = doc.byte_to_line_col(r.start).0;
            let l1 = doc.byte_to_line_col(r.end).0;
            for line in l0..=l1 {
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
        drop(doc);
        if !lines.is_empty() {
            self.dirty_line_indices.update(|(g, slots)| {
                *g = g.wrapping_add(1);
                *slots = lines;
            });
        }
    }

    fn recompute_search(&self) {
        let cs = self.search_case_sensitive.get_untracked();
        let matches = self
            .search_query
            .with_untracked(|query| self.doc.borrow().find_all(query, cs));
        let unchanged = self.search_matches.with_untracked(|old| *old == matches);
        if unchanged {
            return;
        }
        let len = matches.len();
        batch(|| {
            self.search_matches.set(matches);
            self.active_match
                .update(|idx| *idx = if len == 0 { 0 } else { (*idx).min(len - 1) });
            self.search_version.update(|v| *v = v.wrapping_add(1));
            self.full_lines_version.update(|v| *v = v.wrapping_add(1));
            self.version.update(|v| *v = v.wrapping_add(1));
        });
    }

    fn select_active_match(&self, scroll: bool) {
        let range = self.search_matches.with_untracked(|m| {
            let idx = self.active_match.get_untracked();
            m.get(idx).cloned()
        });
        if let Some(r) = range {
            let line = {
                let mut doc = self.doc.borrow_mut();
                doc.set_selection(r.start, r.end);
                doc.byte_to_line_col(r.start).0
            };
            self.sync_cursor_only(scroll);
            if scroll {
                self.scroll_to_line.set(Some(line));
            }
        }
    }

    pub(super) fn sync_cursor_only(&self, scroll_into_view: bool) {
        let ((line, col), count) = {
            let doc = self.doc.borrow();
            (doc.primary_line_col_chars(), doc.cursors().len())
        };
        let next_lc = (line + 1, col + 1);
        batch(|| {
            if self.cursor_line_col.get_untracked() != next_lc {
                self.cursor_line_col.set(next_lc);
            }
            if self.cursor_count.get_untracked() != count {
                self.cursor_count.set(count);
            }
            if scroll_into_view {
                self.scroll_to_line.set(Some(line));
            }
            self.cursor_version.update(|v| *v = v.wrapping_add(1));
            self.version.update(|v| *v = v.wrapping_add(1));
        });
    }

    fn after_content_mutation(&self, scroll_into_view: bool) {
        let prev_lines = self.line_count.get_untracked();
        let (lines, (line, col), count, dirty_range) = {
            let mut doc = self.doc.borrow_mut();
            let dirty_range = doc.take_dirty_lines();
            (
                doc.line_count(),
                doc.primary_line_col_chars(),
                doc.cursors().len(),
                dirty_range,
            )
        };
        let has_query = self.search_query.with_untracked(|q| !q.is_empty());
        let localized_lines: Option<Vec<usize>> = if lines == prev_lines
            && let Some(r) = dirty_range
            && !r.is_empty()
            && r.len() <= 8
        {
            Some(r.collect())
        } else {
            None
        };
        let next_lc = (line + 1, col + 1);
        batch(|| {
            if lines != prev_lines {
                self.line_count.set(lines);
            }
            if self.cursor_line_col.get_untracked() != next_lc {
                self.cursor_line_col.set(next_lc);
            }
            if self.cursor_count.get_untracked() != count {
                self.cursor_count.set(count);
            }
            if !self.dirty.get_untracked() {
                self.dirty.set(true);
            }
            if scroll_into_view {
                self.scroll_to_line.set(Some(line));
            }
            self.content_version.update(|v| *v = v.wrapping_add(1));
            self.cursor_version.update(|v| *v = v.wrapping_add(1));
            if let Some(indices) = localized_lines {
                self.dirty_line_indices.update(|(g, slots)| {
                    *g = g.wrapping_add(1);
                    *slots = indices;
                });
            } else {
                self.full_lines_version.update(|v| *v = v.wrapping_add(1));
            }
            self.version.update(|v| *v = v.wrapping_add(1));
        });
        if has_query {
            self.recompute_search();
        }
    }
}
