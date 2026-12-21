//! Virtualized, multi-cursor IDE code editor component (`code_editor`) built directly atop
//! `iney-core` (`virtual_list`, `rich_text`, `canvas`) and `iney-text::CodeDocument`.
//!
//! Features:
//! - `O(visible)` virtualized line rendering supporting 100k+ line buffers with `0.0%` idle CPU;
//! - Syntax highlighting (`Rust`, `.iney` DSL, `JSON`, `TOML`) synced to the active OKLCH [`Theme`];
//! - Multi-cursor editing (`Alt+Click`, `Ctrl+D` add next match), `Shift+Click` range select,
//!   double-click word select, atomic Undo/Redo (`Ctrl+Z`/`Ctrl+Y`), auto-indent `Enter`,
//!   `Tab`/`Shift+Tab` indent/outdent, `Ctrl+/` toggle line comment, clipboard (`Ctrl+C`/`X`/`V`),
//!   and native IME composition;
//! - Inline search match highlighting, active match navigation, and diagnostic underlines + gutter dots;
//! - Interactive GPU-accelerated `Canvas` minimap with dirty-invalidation and click/drag scrubbing.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use iney_core::{
    Align, FocusHandle, Justify, KeyContext, KeyEvent, PointerDownEvent, Role, View, canvas, col,
    rich_text, row, stack, text, virtual_list,
};
use iney_math::{Color, Corners, Point, Rect, Transform2D};
use iney_platform::{ColorScheme, CursorShape, ImeEvent, Key};
use iney_reactive::{Signal, batch, create_effect, create_signal};
use iney_text::{
    CodeDocument, Cursor, Diagnostic, DiagnosticSeverity, MoveDir, RichTextPalette, SyntaxLanguage,
    SyntaxPalette, TextAlign, TextWrap, highlight_line, line_to_rich_text,
};

use crate::theme::Theme;

/// Visual and editing configuration for [`code_editor`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodeEditorConfig {
    pub font_size: f32,
    pub line_height: f32,
    pub tab_spaces: usize,
    pub show_line_numbers: bool,
    pub show_minimap: bool,
    /// Optional shared workspace signal controlling minimap visibility across tabs/windows.
    pub minimap_visible: Option<Signal<bool>>,
    pub read_only: bool,
}

impl Default for CodeEditorConfig {
    fn default() -> Self {
        Self {
            font_size: 13.5,
            line_height: 21.0,
            tab_spaces: 4,
            show_line_numbers: true,
            show_minimap: true,
            minimap_visible: None,
            read_only: false,
        }
    }
}

/// Reactive state controller backing a [`code_editor`] widget.
///
/// Cloning [`CodeEditorState`] is cheap (`Rc` + `Copy` signals) so status bars, search bars,
/// problems panels, and outline views can observe and control the active buffer reactively.
#[derive(Clone)]
pub struct CodeEditorState {
    doc: Rc<RefCell<CodeDocument>>,
    /// Bumps on any text, cursor, selection, search, or diagnostic change (drives line/minimap redraw).
    pub version: Signal<u64>,
    /// Bumps strictly when buffer text mutates (ideal trigger for background/live diagnostics).
    pub content_version: Signal<u64>,
    pub language: Signal<SyntaxLanguage>,
    pub line_count: Signal<usize>,
    /// 1-based `(line, col_chars)` of the primary cursor for direct status-bar display.
    pub cursor_line_col: Signal<(usize, usize)>,
    pub cursor_count: Signal<usize>,
    pub dirty: Signal<bool>,
    pub scroll_y: Signal<f32>,
    pub viewport_height: Signal<f32>,
    pub scroll_to_line: Signal<Option<usize>>,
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
        let doc = CodeDocument::new(initial);
        let lines = doc.line_count();
        Self {
            doc: Rc::new(RefCell::new(doc)),
            version: create_signal(1_u64),
            content_version: create_signal(1_u64),
            language: create_signal(language),
            line_count: create_signal(lines),
            cursor_line_col: create_signal((1, 1)),
            cursor_count: create_signal(1),
            dirty: create_signal(false),
            scroll_y: create_signal(0.0_f32),
            viewport_height: create_signal(400.0_f32),
            scroll_to_line: create_signal(None),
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

    /// Replaces the entire buffer contents and resets undo/dirty state (e.g. when loading a file).
    pub fn set_text(&self, text: impl Into<String>, language: SyntaxLanguage) {
        let new_doc = CodeDocument::new(text);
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
            self.search_matches.set(Vec::new());
            self.active_match.set(0);
            self.scroll_to_line.set(Some(0));
            self.content_version.update(|v| *v = v.wrapping_add(1));
            self.version.update(|v| *v = v.wrapping_add(1));
        });
        let q = self.search_query.get_untracked();
        if !q.is_empty() {
            self.recompute_search();
        }
    }

    /// Marks the buffer clean after saving to disk.
    pub fn mark_saved(&self) {
        self.dirty.set(false);
    }

    /// Replaces inline diagnostics on this buffer and updates error/warning counters reactively.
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
        self.doc.borrow_mut().set_diagnostics(diagnostics);
        batch(|| {
            self.error_count.set(errs);
            self.warning_count.set(warns);
            self.diagnostics_version.update(|v| *v = v.wrapping_add(1));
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
        let len = self.search_matches.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let next = (self.active_match.get_untracked() + 1) % len;
        self.active_match.set(next);
        self.select_active_match(true);
    }

    /// Moves to the previous search match and scrolls it into view.
    pub fn prev_match(&self) {
        let len = self.search_matches.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let cur = self.active_match.get_untracked();
        let prev = if cur == 0 { len - 1 } else { cur - 1 };
        self.active_match.set(prev);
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
                let step = ((self.viewport_height.get_untracked() / cfg.line_height.max(1.0))
                    as usize)
                    .saturating_sub(2)
                    .max(5);
                self.doc
                    .borrow_mut()
                    .move_cursors(MoveDir::PageUp(step), mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::PageDown => {
                let step = ((self.viewport_height.get_untracked() / cfg.line_height.max(1.0))
                    as usize)
                    .saturating_sub(2)
                    .max(5);
                self.doc
                    .borrow_mut()
                    .move_cursors(MoveDir::PageDown(step), mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::Character('a' | 'A') if mods.ctrl && !mods.alt => {
                self.doc.borrow_mut().select_all();
                self.sync_cursor_only(false);
                true
            }
            Key::Character('c' | 'C') if mods.ctrl && !mods.alt => {
                let selected = self.doc.borrow().selected_text();
                if !selected.is_empty() {
                    kctx.set_clipboard(selected);
                }
                true
            }
            Key::Character('x' | 'X') if mods.ctrl && !mods.alt && !cfg.read_only => {
                let cut = self.doc.borrow_mut().cut_selected();
                if !cut.is_empty() {
                    kctx.set_clipboard(cut);
                    self.after_content_mutation(true);
                }
                true
            }
            Key::Character('v' | 'V') if mods.ctrl && !mods.alt && !cfg.read_only => {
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
                if mods.shift && !cfg.read_only {
                    self.duplicate_lines();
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
                if mods.shift {
                    self.outdent(cfg.tab_spaces);
                } else {
                    self.indent(cfg.tab_spaces);
                }
                true
            }
            Key::Enter if !mods.ctrl && !mods.alt && !cfg.read_only => {
                self.doc.borrow_mut().insert_newline_auto_indent();
                self.after_content_mutation(true);
                true
            }
            Key::Backspace if !mods.alt && !cfg.read_only => {
                if mods.ctrl {
                    self.doc.borrow_mut().move_cursors(MoveDir::WordLeft, true);
                }
                self.doc.borrow_mut().backspace_all();
                self.after_content_mutation(true);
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
                    self.insert_text(t);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn recompute_search(&self) {
        let query = self.search_query.get_untracked();
        let cs = self.search_case_sensitive.get_untracked();
        let matches = self.doc.borrow().find_all(&query, cs);
        let len = matches.len();
        batch(|| {
            self.search_matches.set(matches);
            self.active_match
                .update(|idx| *idx = if len == 0 { 0 } else { (*idx).min(len - 1) });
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

    fn sync_cursor_only(&self, scroll_into_view: bool) {
        let ((line, col), count) = {
            let doc = self.doc.borrow();
            (doc.primary_line_col_chars(), doc.cursors().len())
        };
        batch(|| {
            self.cursor_line_col.set((line + 1, col + 1));
            self.cursor_count.set(count);
            if scroll_into_view {
                self.scroll_to_line.set(Some(line));
            }
            self.version.update(|v| *v = v.wrapping_add(1));
        });
    }

    fn after_content_mutation(&self, scroll_into_view: bool) {
        let (lines, (line, col), count) = {
            let doc = self.doc.borrow();
            (
                doc.line_count(),
                doc.primary_line_col_chars(),
                doc.cursors().len(),
            )
        };
        let has_query = self.search_query.with_untracked(|q| !q.is_empty());
        batch(|| {
            self.line_count.set(lines);
            self.cursor_line_col.set((line + 1, col + 1));
            self.cursor_count.set(count);
            self.dirty.set(true);
            if scroll_into_view {
                self.scroll_to_line.set(Some(line));
            }
            self.content_version.update(|v| *v = v.wrapping_add(1));
            self.version.update(|v| *v = v.wrapping_add(1));
        });
        if has_query {
            self.recompute_search();
        }
    }
}

/// Computes the theme-synchronized `OKLCH` [`SyntaxPalette`] matching `theme`.
#[must_use]
pub fn syntax_palette_for_theme(theme: Theme) -> SyntaxPalette {
    let t = theme.get_untracked();
    if t.high_contrast {
        SyntaxPalette::high_contrast(t.scheme == ColorScheme::Dark)
    } else if t.scheme == ColorScheme::Dark {
        SyntaxPalette::dark()
    } else {
        SyntaxPalette::light()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSelectMode {
    Char {
        anchor: usize,
    },
    MultiCursor,
    Word {
        anchor_start: usize,
        anchor_end: usize,
    },
    Line {
        anchor_line: usize,
    },
}

/// Interactive IDE code editor widget with virtualized syntax-highlighted lines, multi-cursor
/// carets, multi-line mouse-drag selection, inline diagnostic underlines, gutter line numbers,
/// and a GPU `Canvas` minimap.
#[allow(clippy::too_many_lines)]
pub fn code_editor(theme: Theme, state: &CodeEditorState, config: CodeEditorConfig) -> View {
    let line_h = config.line_height.max(16.0);
    let font_sz = config.font_size.max(10.0);
    let char_w = font_sz * 0.602;
    let gutter_w = if config.show_line_numbers { 54.0 } else { 0.0 };
    let gutter_total = if config.show_line_numbers {
        gutter_w + 1.0
    } else {
        0.0
    };
    let code_pad_x = 12.0_f32;

    let show_minimap_sig = if let Some(shared) = config.minimap_visible {
        shared
    } else {
        state.show_minimap.set(config.show_minimap);
        state.show_minimap
    };

    // Re-tint visible syntax-highlighted lines immediately when Theme switches Dark/Light/HighContrast.
    let version_theme = state.version;
    let theme_init = Cell::new(false);
    create_effect(move || {
        let _ = theme.get();
        if theme_init.replace(true) {
            version_theme.update(|v| *v = v.wrapping_add(1));
        }
    });

    let initial_lines = state.line_count.get_untracked();
    let st_item = state.clone();
    let st_key = state.clone();
    let st_paste = state.clone();
    let st_ime = state.clone();
    let st_scroll = state.clone();
    let st_layout = state.clone();
    let st_down = state.clone();
    let st_move = state.clone();

    let lines_view = virtual_list(initial_lines, line_h, false, move |line_idx| {
        let palette = syntax_palette_for_theme(theme);
        let lang = st_item.language.get_untracked();
        let active_match_range = st_item.search_matches.with_untracked(|m| {
            let idx = st_item.active_match.get_untracked();
            m.get(idx).cloned()
        });
        let all_matches = st_item.search_matches.get_untracked();

        let (
            line_text,
            line_start,
            line_end,
            is_primary_line,
            has_any_selection,
            sel_char_spans,
            caret_cols,
            diags_local,
            worst_diag,
        ) = st_item.with_doc(|doc| {
            let range = doc.line_range(line_idx).unwrap_or(0..0);
            let txt = doc.text().get(range.clone()).unwrap_or("").to_owned();
            let line_chars = txt.chars().count();
            let primary_line = doc.primary_line_col().0;
            let any_sel = doc.cursors().iter().any(|c| !c.is_collapsed());
            let mut sel_cols: Vec<(usize, usize)> = Vec::new();
            let mut carets = Vec::new();
            for c in doc.cursors() {
                let head_line = doc.byte_to_line_col(c.head).0;
                if head_line == line_idx {
                    let col_b = c.head.saturating_sub(range.start).min(txt.len());
                    let mut cb = col_b;
                    while cb > 0 && !txt.is_char_boundary(cb) {
                        cb -= 1;
                    }
                    carets.push(txt[..cb].chars().count());
                }
                if !c.is_collapsed() {
                    let sel_start = c.start();
                    let sel_end = c.end();
                    let crosses_newline = sel_start <= range.end && sel_end > range.end;
                    let lo = sel_start.max(range.start);
                    let hi = sel_end.min(range.end);
                    if lo < hi || crosses_newline {
                        let start_col = if lo <= range.start {
                            0
                        } else {
                            let mut b = (lo - range.start).min(txt.len());
                            while b > 0 && !txt.is_char_boundary(b) {
                                b -= 1;
                            }
                            txt[..b].chars().count()
                        };
                        let mut end_col = if hi >= range.end {
                            line_chars
                        } else {
                            let mut b = (hi - range.start).min(txt.len());
                            while b > 0 && !txt.is_char_boundary(b) {
                                b -= 1;
                            }
                            txt[..b].chars().count()
                        };
                        // Extend by 1 char width when the selection includes this line's trailing `\n`
                        // (ensures empty selected lines and multi-line tails look continuous!).
                        if crosses_newline {
                            end_col = end_col.max(start_col) + 1;
                        }
                        if end_col > start_col {
                            sel_cols.push((start_col, end_col));
                        }
                    }
                }
            }
            let mut diags = Vec::new();
            let mut worst: Option<DiagnosticSeverity> = None;
            for d in doc.diagnostics_for_line(line_idx) {
                let lo = d.range.start.max(range.start).min(range.end);
                let hi = d.range.end.max(lo).min(range.end);
                diags.push(((lo - range.start)..(hi - range.start), d.severity));
                worst = Some(match (worst, d.severity) {
                    (Some(DiagnosticSeverity::Error), _) | (_, DiagnosticSeverity::Error) => {
                        DiagnosticSeverity::Error
                    }
                    (Some(DiagnosticSeverity::Warning), _) | (_, DiagnosticSeverity::Warning) => {
                        DiagnosticSeverity::Warning
                    }
                    _ => d.severity,
                });
            }
            (
                txt,
                range.start,
                range.end,
                primary_line == line_idx,
                any_sel,
                sel_cols,
                carets,
                diags,
                worst,
            )
        });

        let mut search_local = Vec::new();
        for m in &all_matches {
            if m.end > line_start && m.start < line_end {
                let lo = m.start.max(line_start) - line_start;
                let hi = m.end.min(line_end) - line_start;
                if lo < hi {
                    search_local.push(lo..hi);
                }
            }
        }
        let active_local = active_match_range.and_then(|m| {
            if m.end > line_start && m.start < line_end {
                let lo = m.start.max(line_start) - line_start;
                let hi = m.end.min(line_end) - line_start;
                (lo < hi).then_some(lo..hi)
            } else {
                None
            }
        });

        // Render syntax + search + diagnostic underlines; selection highlights are painted as
        // full-height flush bars underneath the glyphs so multi-line selection has zero seams.
        let rich = line_to_rich_text(
            &line_text,
            lang,
            &palette,
            &[],
            &search_local,
            active_local.as_ref(),
            &diags_local,
        );
        let rich_pal = RichTextPalette {
            text: palette.text,
            selection: palette.selection_bg,
            ..RichTextPalette::default()
        };

        let mut code_cell = stack()
            .flex_grow(1.0)
            .min_w(0.0)
            .h(line_h)
            .px(code_pad_x)
            .align(Align::Start)
            .justify(Justify::Center)
            .cursor(CursorShape::Text)
            .clip();

        // Continuous full-height selection rectangles behind syntax-highlighted text.
        for (start_col, end_col) in sel_char_spans {
            let sel_x = (start_col as f32) * char_w;
            let sel_w = ((end_col - start_col) as f32 * char_w).max(char_w);
            code_cell = code_cell.child(
                row()
                    .w(sel_w)
                    .h(line_h)
                    .rounded(2.0)
                    .transform(Transform2D::translate(sel_x, 0.0))
                    .bg(palette.selection_bg),
            );
        }

        code_cell = code_cell.child(
            rich_text(rich)
                .non_selectable()
                .rich_palette(rich_pal)
                .font_family("monospace")
                .font_size(font_sz)
                .line_height(1.25)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box(),
        );

        // Paint crisp multi-cursor vertical carets directly on active lines!
        for col_chars in caret_cols {
            let caret_x = (col_chars as f32) * char_w;
            code_cell = code_cell.child(
                row()
                    .w(2.0)
                    .h((line_h - 3.0).max(12.0))
                    .rounded(1.0)
                    .transform(Transform2D::translate(caret_x, 0.0))
                    .bind_bg(move || theme.get().accent),
            );
        }

        let mut line_row = row().w_full().h(line_h).align_center().bind_bg(move || {
            let t = theme.get();
            if is_primary_line && !has_any_selection {
                t.surface.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.55
                } else {
                    0.65
                })
            } else {
                Color::TRANSPARENT
            }
        });

        if config.show_line_numbers {
            let diag_dot = match worst_diag {
                Some(DiagnosticSeverity::Error) => Some(palette.error_underline),
                Some(DiagnosticSeverity::Warning) => Some(palette.warning_underline),
                Some(DiagnosticSeverity::Info | DiagnosticSeverity::Hint) => {
                    Some(palette.info_underline)
                }
                None => None,
            };
            let mut gutter = row()
                .w(gutter_w)
                .h(line_h)
                .px(10.0)
                .gap(5.0)
                .align_center()
                .justify(Justify::End)
                .cursor(CursorShape::Pointer);
            if let Some(dot_col) = diag_dot {
                gutter = gutter.child(row().w(6.0).h(6.0).rounded(3.0).bg(dot_col));
            }
            gutter = gutter.child(
                text(format!("{}", line_idx + 1))
                    .font_family("monospace")
                    .font_size(font_sz - 1.5)
                    .text_align(TextAlign::End)
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if is_primary_line {
                            t.text
                        } else {
                            t.text_muted.with_alpha(0.58)
                        }
                    }),
            );
            line_row = line_row.child(gutter).child(
                row()
                    .w(1.0)
                    .h(line_h)
                    .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
            );
        }

        line_row.child(code_cell)
    })
    .w_full()
    .h_full()
    .flex_grow(1.0)
    .gap(0.0)
    .bind_virtual_count(state.line_count.read_only())
    .bind_virtual_refresh(state.version)
    .bind_virtual_scroll_to(state.scroll_to_line)
    .on_scroll_state(move |_, y| st_scroll.scroll_y.set(y))
    .on_layout_size(move |sz| {
        if sz.height > 1.0 {
            st_layout.viewport_height.set(sz.height);
        }
    });

    // Coordinate -> (line_idx, byte_offset, in_gutter) helper shared between pointer-down & drag.
    let map_point = move |doc: &CodeDocument, scroll_y: f32, pos: Point, rect: Rect| {
        let total = doc.line_count().max(1);
        let rel_y = (pos.y - rect.top()) + scroll_y;
        let line_idx = if rel_y <= 0.0 {
            0
        } else {
            ((rel_y / line_h).floor() as usize).min(total - 1)
        };
        let in_gutter = config.show_line_numbers && pos.x < rect.left() + gutter_total;
        let rel_x = (pos.x - (rect.left() + gutter_total + code_pad_x)).max(0.0);
        let col_chars = (rel_x / char_w).round() as usize;
        let byte = doc.line_col_chars_to_byte(line_idx, col_chars);
        (line_idx, byte, in_gutter)
    };

    let drag_mode = Rc::new(Cell::new(DragSelectMode::Char { anchor: 0 }));
    let drag_mode_down = Rc::clone(&drag_mode);
    let drag_mode_move = drag_mode;

    // Stable viewport wrapper owns pointer-down & drag-move capture so refreshing VirtualList rows
    // never drops drag capture — enabling seamless multi-line, word, and gutter-line drag selection!
    let editor_viewport = col()
        .flex_grow(1.0)
        .min_w(0.0)
        .h_full()
        .cursor(CursorShape::Text)
        .clip()
        .on_pointer_event(move |ev: PointerDownEvent| {
            let scroll_y = st_down.scroll_y.get_untracked();
            {
                let mut doc = st_down.doc.borrow_mut();
                let (line_idx, byte, in_gutter) = map_point(&doc, scroll_y, ev.pos, ev.rect);
                if in_gutter || ev.click_count >= 3 {
                    if ev.modifiers.shift && in_gutter {
                        let anchor_line = doc.byte_to_line_col(doc.primary_cursor().anchor).0;
                        let (lo_line, hi_line) = if line_idx >= anchor_line {
                            (anchor_line, line_idx)
                        } else {
                            (line_idx, anchor_line)
                        };
                        let start = doc.line_full_range(lo_line).map_or(0, |r| r.start);
                        let end = doc
                            .line_full_range(hi_line)
                            .map_or(doc.text().len(), |r| r.end);
                        if line_idx >= anchor_line {
                            doc.set_selection(start, end);
                        } else {
                            doc.set_selection(end, start);
                        }
                        drag_mode_down.set(DragSelectMode::Line { anchor_line });
                    } else {
                        let r = doc
                            .line_full_range(line_idx)
                            .unwrap_or_else(|| 0..doc.text().len());
                        doc.set_selection(r.start, r.end);
                        drag_mode_down.set(DragSelectMode::Line {
                            anchor_line: line_idx,
                        });
                    }
                } else if ev.click_count == 2 {
                    let r = doc.word_range_at(byte);
                    doc.set_selection(r.start, r.end);
                    drag_mode_down.set(DragSelectMode::Word {
                        anchor_start: r.start,
                        anchor_end: r.end,
                    });
                } else if ev.modifiers.alt {
                    doc.add_cursor(Cursor::caret(byte));
                    drag_mode_down.set(DragSelectMode::MultiCursor);
                } else if ev.modifiers.shift {
                    let anchor = doc.primary_cursor().anchor;
                    doc.set_selection(anchor, byte);
                    drag_mode_down.set(DragSelectMode::Char { anchor });
                } else {
                    doc.set_cursor(byte);
                    drag_mode_down.set(DragSelectMode::Char { anchor: byte });
                }
            }
            st_down.sync_cursor_only(false);
            st_down.focus.focus();
        })
        .on_pointer_move(move |pos, rect| {
            let scroll_y = st_move.scroll_y.get_untracked();
            let (changed, auto_scroll_line) = {
                let mut doc = st_move.doc.borrow_mut();
                let total = doc.line_count().max(1);
                let (line_idx, byte, _) = map_point(&doc, scroll_y, pos, rect);
                let prev_cursors = doc.cursors().to_vec();

                match drag_mode_move.get() {
                    DragSelectMode::Char { anchor } => {
                        doc.set_selection(anchor, byte);
                    }
                    DragSelectMode::MultiCursor => {
                        doc.set_last_cursor_head(byte);
                    }
                    DragSelectMode::Word {
                        anchor_start,
                        anchor_end,
                    } => {
                        let cur_word = doc.word_range_at(byte);
                        if byte < anchor_start {
                            doc.set_selection(anchor_end, cur_word.start);
                        } else if byte > anchor_end {
                            doc.set_selection(anchor_start, cur_word.end);
                        } else {
                            doc.set_selection(anchor_start, anchor_end);
                        }
                    }
                    DragSelectMode::Line { anchor_line } => {
                        if line_idx >= anchor_line {
                            let start = doc.line_full_range(anchor_line).map_or(0, |r| r.start);
                            let end = doc
                                .line_full_range(line_idx)
                                .map_or(doc.text().len(), |r| r.end);
                            doc.set_selection(start, end);
                        } else {
                            let anchor = doc
                                .line_full_range(anchor_line)
                                .map_or(doc.text().len(), |r| r.end);
                            let head = doc.line_full_range(line_idx).map_or(0, |r| r.start);
                            doc.set_selection(anchor, head);
                        }
                    }
                }

                let auto_scroll = if pos.y < rect.top() + line_h * 0.35 && line_idx > 0 {
                    Some(line_idx.saturating_sub(1))
                } else if pos.y > rect.bottom() - line_h * 0.35 && line_idx + 1 < total {
                    Some((line_idx + 1).min(total - 1))
                } else {
                    None
                };

                (doc.cursors() != prev_cursors.as_slice(), auto_scroll)
            };

            if changed {
                st_move.sync_cursor_only(false);
            }
            if let Some(target_line) = auto_scroll_line {
                st_move.scroll_to_line.set(Some(target_line));
            }
        })
        .child(lines_view);

    // Interactive GPU Canvas Minimap (0.0% CPU when idle; invalidates strictly on signals!).
    let st_mini_draw = state.clone();
    let st_mini_track = state.clone();
    let st_mini_down = state.clone();
    let st_mini_move = state.clone();

    let scrub_minimap = Rc::new(move |st: &CodeEditorState, pos: Point, rect: Rect| {
        let total = st.line_count.get_untracked().max(1);
        let ratio = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let target_line = ((ratio * (total.saturating_sub(1) as f32)).round() as usize)
            .min(total.saturating_sub(1));
        st.scroll_to_line.set(Some(target_line));
    });
    let scrub_down = Rc::clone(&scrub_minimap);
    let scrub_move = scrub_minimap;

    let minimap = row()
        .w(84.0)
        .h_full()
        .visible_when(move || show_minimap_sig.get())
        .bind_bg(move || theme.get().bg)
        .child(
            col()
                .w(1.0)
                .h_full()
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        )
        .child(
            col()
                .flex_grow(1.0)
                .h_full()
                .cursor(CursorShape::Pointer)
                .on_pointer_down(move |pos, rect| scrub_down(&st_mini_down, pos, rect))
                .on_pointer_move(move |pos, rect| scrub_move(&st_mini_move, pos, rect))
                .child(
                    canvas(move |ctx| {
                        let sz = ctx.size();
                        if sz.width < 4.0 || sz.height < 4.0 {
                            return;
                        }
                        let palette = syntax_palette_for_theme(theme);
                        let t = theme.get_untracked();
                        let lang = st_mini_draw.language.get_untracked();
                        let total_lines = st_mini_draw.line_count.get_untracked().max(1);
                        let scroll_y = st_mini_draw.scroll_y.get_untracked();
                        let view_h = st_mini_draw.viewport_height.get_untracked().max(line_h);

                        // Viewport indicator slider box
                        let total_doc_px = (total_lines as f32 * line_h).max(view_h);
                        let top_frac = (scroll_y / total_doc_px).clamp(0.0, 1.0);
                        let vis_frac = (view_h / total_doc_px).clamp(0.06, 1.0);
                        let slider_y = top_frac * sz.height;
                        let slider_h = (vis_frac * sz.height).clamp(18.0, sz.height);
                        ctx.fill_solid_rect(
                            Rect::new(2.0, slider_y, (sz.width - 4.0).max(4.0), slider_h),
                            Corners::all(4.0),
                            t.text.with_alpha(if t.scheme == ColorScheme::Dark {
                                0.06
                            } else {
                                0.055
                            }),
                        );

                        // Sample up to 240 micro-bars across the document height for instant O(1) draw.
                        let max_bars = ((sz.height / 3.0).floor() as usize).clamp(1, 240);
                        let step = (total_lines as f32 / max_bars as f32).max(1.0);
                        let bar_h = 2.0_f32;
                        let max_bar_w = (sz.width - 14.0).max(8.0);

                        st_mini_draw.with_doc(|doc| {
                            let mut sample_idx = 0_usize;
                            while sample_idx < max_bars {
                                let line_idx = ((sample_idx as f32) * step).floor() as usize;
                                if line_idx >= total_lines {
                                    break;
                                }
                                let y = if total_lines <= max_bars {
                                    (line_idx as f32) * 3.0 + 4.0
                                } else {
                                    ((line_idx as f32) / (total_lines as f32)) * (sz.height - 8.0)
                                        + 4.0
                                };
                                let line = doc.line_str(line_idx).unwrap_or("");
                                let trimmed = line.trim();
                                if !trimmed.is_empty() {
                                    let indent =
                                        (line.len() - line.trim_start().len()).min(24) as f32;
                                    let x = 6.0 + indent * 0.7;
                                    let w = ((trimmed.len() as f32) * 0.72)
                                        .clamp(4.0, (max_bar_w - indent * 0.7).max(4.0));
                                    let spans = highlight_line(lang, line, 0);
                                    let bar_col = spans
                                        .first()
                                        .map_or(palette.text, |sp| palette.color_for(sp.kind))
                                        .with_alpha(0.54);
                                    ctx.fill_solid_rect(
                                        Rect::new(x, y, w, bar_h),
                                        Corners::all(1.0),
                                        bar_col,
                                    );
                                }
                                sample_idx += 1;
                            }

                            // Diagnostic markers on the right minimap rail.
                            for diag in doc.diagnostics() {
                                let line_idx = doc.byte_to_line_col(diag.range.start).0;
                                let y = ((line_idx as f32) / (total_lines as f32))
                                    * (sz.height - 4.0)
                                    + 2.0;
                                let col = match diag.severity {
                                    DiagnosticSeverity::Error => palette.error_underline,
                                    DiagnosticSeverity::Warning => palette.warning_underline,
                                    DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                        palette.info_underline
                                    }
                                };
                                ctx.fill_solid_rect(
                                    Rect::new(sz.width - 7.0, y, 5.0, 3.0),
                                    Corners::all(1.5),
                                    col,
                                );
                            }
                        });

                        // Search match markers on the minimap rail.
                        let matches = st_mini_draw.search_matches.get_untracked();
                        if !matches.is_empty() {
                            st_mini_draw.with_doc(|doc| {
                                for m in matches.iter().take(128) {
                                    let line_idx = doc.byte_to_line_col(m.start).0;
                                    let y = ((line_idx as f32) / (total_lines as f32))
                                        * (sz.height - 4.0)
                                        + 2.0;
                                    ctx.fill_solid_rect(
                                        Rect::new(sz.width - 13.0, y, 4.0, 2.5),
                                        Corners::all(1.0),
                                        palette.active_match_bg.with_alpha(0.95),
                                    );
                                }
                            });
                        }
                    })
                    .w_full()
                    .h_full()
                    .invalidate_canvas_when(move || {
                        let _ = st_mini_track.version.get();
                        let _ = st_mini_track.scroll_y.get();
                        let _ = st_mini_track.viewport_height.get();
                        let _ = theme.get();
                    }),
                ),
        );

    row()
        .w_full()
        .h_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .role(Role::TextInput)
        .aria_label("Code editor")
        .focus_handle(state.focus)
        .bind_bg(move || theme.get().bg)
        .bind_focus_ring(move || theme.get().focus_ring)
        .clip()
        .on_key_event(move |ev, kctx| st_key.handle_key_event(ev, kctx, config))
        .on_paste(move |txt| {
            if config.read_only || txt.is_empty() {
                return false;
            }
            st_paste.insert_text(txt);
            true
        })
        .on_ime(move |ev| {
            if !config.read_only
                && let ImeEvent::Commit(committed) = ev
                && !committed.is_empty()
            {
                st_ime.insert_text(committed);
            }
        })
        .child(editor_viewport)
        .child(minimap)
}
