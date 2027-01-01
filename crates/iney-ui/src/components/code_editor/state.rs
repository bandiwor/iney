//! Configuration and reactive state controller for [`super::code_editor`].

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use iney_core::{FocusHandle, KeyContext, KeyEvent};
use iney_platform::Key;
use iney_reactive::{Signal, batch, create_signal};
use iney_text::{CodeDocument, Diagnostic, DiagnosticSeverity, MoveDir, SyntaxLanguage};

use super::plugin::{AutoClosePairsPlugin, CodeEditorPlugin, PluginAction};
use super::snippet::{SnippetSession, parse_lsp_snippet, synthesize_callable_snippet};
use super::vim::{VimEngineState, VimHostAction, VimMode};

/// Kind badge category for an inline completion item (maps from LSP `CompletionItemKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Method,
    Function,
    Constructor,
    Field,
    Variable,
    Class,
    Interface,
    Module,
    Property,
    Enum,
    Keyword,
    Snippet,
    Constant,
    Struct,
    TypeParameter,
    Macro,
    Other,
}

impl CompletionKind {
    /// Maps an LSP `CompletionItemKind` (`1..=25`) to a compact badge category.
    #[must_use]
    pub const fn from_lsp(kind: Option<u8>) -> Self {
        match kind {
            Some(2) => Self::Method,
            Some(3) => Self::Function,
            Some(4) => Self::Constructor,
            Some(5) => Self::Field,
            Some(6) => Self::Variable,
            Some(7) => Self::Class,
            Some(8) => Self::Interface,
            Some(9) => Self::Module,
            Some(10) => Self::Property,
            Some(13 | 20) => Self::Enum,
            Some(14) => Self::Keyword,
            Some(15) => Self::Snippet,
            Some(21) => Self::Constant,
            Some(22) => Self::Struct,
            Some(25) => Self::TypeParameter,
            _ => Self::Other,
        }
    }

    /// Short 2–3 char monospace label rendered in the completion kind pill.
    #[must_use]
    pub const fn badge_text(self) -> &'static str {
        match self {
            Self::Method | Self::Function => "fn",
            Self::Constructor => "new",
            Self::Field | Self::Property => "fld",
            Self::Variable => "var",
            Self::Class | Self::Struct => "str",
            Self::Interface => "trt",
            Self::Module => "mod",
            Self::Enum => "enm",
            Self::Keyword => "kw",
            Self::Snippet => "snp",
            Self::Constant => "cst",
            Self::TypeParameter => "typ",
            Self::Macro => "mac",
            Self::Other => "sym",
        }
    }
}

/// Optional explicit LSP text edit range (0-based line + UTF-16 character columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionEdit {
    pub start_line: usize,
    pub start_col_utf16: usize,
    pub end_line: usize,
    pub end_col_utf16: usize,
    pub new_text: String,
}

/// One completion candidate shown inside the editor's inline autocomplete popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub insert_text: Option<String>,
    pub is_snippet: bool,
    pub filter_text: Option<String>,
    pub sort_text: Option<String>,
    pub text_edit: Option<CompletionEdit>,
    pub additional_text_edits: Vec<CompletionEdit>,
}

/// Reason a completion request callback was fired by the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionTrigger {
    /// Explicitly invoked via `Ctrl+Space` or Command Palette.
    Manual,
    /// Triggered after inserting a character (identifier char or trigger char like `.`, `:`).
    TypedChar(char),
    /// Triggered after pressing Backspace while the completion popup is open or onto a trigger char.
    Backspace,
    /// Automatically re-triggered right after accepting a completion (e.g. inside `foo(|)` or after `mod::`).
    PostAccept,
}

/// Reactive state of the inline code-completion popup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionPopupState {
    pub open: bool,
    pub items: Vec<CompletionItem>,
    pub filtered: Vec<usize>,
    pub selected: usize,
    pub anchor_line: usize,
    pub anchor_col_chars: usize,
    pub replace_start_byte: usize,
    pub prefix: String,
}

/// Reactive state of the floating hover tooltip card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverPopupState {
    pub text: String,
    pub line: usize,
    pub col_chars: usize,
}

type CompletionTriggerCallback = Rc<dyn Fn(CompletionTrigger)>;
type CtrlClickCallback = Rc<dyn Fn(usize, usize)>;
type HoverRequestCallback = Rc<dyn Fn(usize, usize, usize)>;
type VimActionCallback = Rc<dyn Fn(VimHostAction)>;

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
    /// Optional shared workspace signal toggling modal Vim editing across tabs/windows.
    pub vim_mode_signal: Option<Signal<bool>>,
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
            vim_mode_signal: None,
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
    pub completion: Signal<CompletionPopupState>,
    pub hover: Signal<Option<HoverPopupState>>,
    pub vim_enabled: Signal<bool>,
    pub vim_mode: Signal<VimMode>,
    pub vim_pending_keys: Signal<String>,
    pub(super) vim_state: Rc<RefCell<VimEngineState>>,
    pub(super) snippet_stack: Rc<RefCell<Vec<SnippetSession>>>,
    pub(super) snippet_version: Signal<u64>,
    on_completion_trigger: Rc<RefCell<Option<CompletionTriggerCallback>>>,
    on_ctrl_click: Rc<RefCell<Option<CtrlClickCallback>>>,
    on_hover_request: Rc<RefCell<Option<HoverRequestCallback>>>,
    on_vim_action: Rc<RefCell<Option<VimActionCallback>>>,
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
            completion: create_signal(CompletionPopupState::default()),
            hover: create_signal(None),
            vim_enabled: create_signal(false),
            vim_mode: create_signal(VimMode::Normal),
            vim_pending_keys: create_signal(String::new()),
            vim_state: Rc::new(RefCell::new(VimEngineState::default())),
            snippet_stack: Rc::new(RefCell::new(Vec::new())),
            snippet_version: create_signal(0_u64),
            on_completion_trigger: Rc::new(RefCell::new(None)),
            on_ctrl_click: Rc::new(RefCell::new(None)),
            on_hover_request: Rc::new(RefCell::new(None)),
            on_vim_action: Rc::new(RefCell::new(None)),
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
        self.clear_snippets();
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
        self.dismiss_completion();
        self.dismiss_hover();
        self.sync_cursor_only(true);
        self.scroll_to_line.set(Some(line));
        self.focus.focus();
    }

    /// Moves the primary cursor to 0-based `(line, col_utf16)` (LSP coordinates), scrolls it into
    /// view, and focuses the editor.
    pub fn jump_to_utf16(&self, line: usize, col_utf16: usize) {
        let byte = self.utf16_to_byte(line, col_utf16);
        self.jump_to_byte(byte);
    }

    /// Registers a callback fired when the user invokes completion (`Ctrl+Space`) or types
    /// identifier/trigger characters.
    pub fn set_completion_trigger(&self, cb: impl Fn(CompletionTrigger) + 'static) {
        *self.on_completion_trigger.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a callback fired on `Ctrl+Click` with 0-based `(line, col_utf16)` (e.g. Go to Definition).
    pub fn set_ctrl_click_handler(&self, cb: impl Fn(usize, usize) + 'static) {
        *self.on_ctrl_click.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a callback fired when the pointer dwells over an identifier, passing 0-based
    /// `(line, col_utf16, col_chars)`.
    pub fn set_hover_request_handler(&self, cb: impl Fn(usize, usize, usize) + 'static) {
        *self.on_hover_request.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a callback invoked for host-level Vim commands (`:`, `/`, `n`/`N`, pane switching).
    pub fn set_vim_action_handler(&self, cb: impl Fn(VimHostAction) + 'static) {
        *self.on_vim_action.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn emit_vim_action(&self, action: VimHostAction) -> bool {
        let cb = self.on_vim_action.borrow().clone();
        if let Some(f) = cb {
            f(action);
            true
        } else {
            false
        }
    }

    pub(super) fn emit_completion_trigger(&self, trigger: CompletionTrigger) {
        let cb = self.on_completion_trigger.borrow().clone();
        if let Some(f) = cb {
            f(trigger);
        }
    }

    pub(super) fn emit_ctrl_click(&self, line: usize, col_utf16: usize) {
        let cb = self.on_ctrl_click.borrow().clone();
        if let Some(f) = cb {
            f(line, col_utf16);
        }
    }

    pub(super) fn emit_hover_request(&self, line: usize, col_utf16: usize, col_chars: usize) {
        let cb = self.on_hover_request.borrow().clone();
        if let Some(f) = cb {
            f(line, col_utf16, col_chars);
        }
    }

    /// Returns the primary cursor position in LSP 0-based `(line, utf16_character)` coordinates.
    #[must_use]
    pub fn primary_cursor_utf16(&self) -> (usize, usize) {
        let head = self.doc.borrow().primary_cursor().head;
        self.byte_to_utf16_line_col(head)
    }

    /// Converts a UTF-8 byte offset into LSP 0-based `(line, utf16_character)` coordinates.
    #[must_use]
    pub fn byte_to_utf16_line_col(&self, byte: usize) -> (usize, usize) {
        let doc = self.doc.borrow();
        let (line, col_bytes) = doc.byte_to_line_col(byte);
        let line_str = doc.line_str(line).unwrap_or("");
        let mut valid = col_bytes.min(line_str.len());
        while valid > 0 && !line_str.is_char_boundary(valid) {
            valid -= 1;
        }
        let utf16 = line_str[..valid].encode_utf16().count();
        (line, utf16)
    }

    /// Converts LSP 0-based `(line, utf16_character)` coordinates into a UTF-8 byte offset.
    #[must_use]
    pub fn utf16_to_byte(&self, line: usize, col_utf16: usize) -> usize {
        let doc = self.doc.borrow();
        let total = doc.line_count();
        if total == 0 {
            return 0;
        }
        if line >= total {
            return doc.text().len();
        }
        let line_str = doc.line_str(line).unwrap_or("");
        let col_bytes = utf16_col_to_byte(line_str, col_utf16);
        doc.line_col_to_byte(line, col_bytes)
    }

    /// Returns `(line_idx, anchor_col_chars, replace_start_byte, prefix)` for the identifier
    /// immediately preceding the primary cursor.
    #[must_use]
    pub fn identifier_prefix_at_cursor(&self) -> (usize, usize, usize, String) {
        let doc = self.doc.borrow();
        let head = doc.primary_cursor().head;
        let (line, col_bytes) = doc.byte_to_line_col(head);
        let line_str = doc.line_str(line).unwrap_or("");
        let mut clamped = col_bytes.min(line_str.len());
        while clamped > 0 && !line_str.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let before = &line_str[..clamped];
        let mut start_in_line = clamped;
        for (idx, ch) in before.char_indices().rev() {
            if is_ident_char(ch) {
                start_in_line = idx;
            } else {
                break;
            }
        }
        let prefix = before[start_in_line..].to_owned();
        let col_chars = before[..start_in_line].chars().count();
        let line_start_byte = doc.line_col_to_byte(line, 0);
        (line, col_chars, line_start_byte + start_in_line, prefix)
    }

    /// Atomically replaces `range` (UTF-8 byte offsets) with `replacement` and records undo.
    pub fn replace_byte_range(&self, range: Range<usize>, replacement: &str) {
        let len = self.doc.borrow().text().len();
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        self.doc.borrow_mut().replace_range(start..end, replacement);
        self.after_content_mutation(true);
    }

    /// Returns the full identifier spanning the primary cursor (scanning both left and right),
    /// useful for prefilling LSP Rename prompts.
    #[must_use]
    pub fn identifier_at_cursor(&self) -> Option<String> {
        let doc = self.doc.borrow();
        let head = doc.primary_cursor().head;
        let (line, col_bytes) = doc.byte_to_line_col(head);
        let line_str = doc.line_str(line)?;
        let mut clamped = col_bytes.min(line_str.len());
        while clamped > 0 && !line_str.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let mut start = clamped;
        for (idx, ch) in line_str[..clamped].char_indices().rev() {
            if is_ident_char(ch) {
                start = idx;
            } else {
                break;
            }
        }
        let mut end = clamped;
        for (idx, ch) in line_str[clamped..].char_indices() {
            if is_ident_char(ch) {
                end = clamped + idx + ch.len_utf8();
            } else {
                break;
            }
        }
        let word = &line_str[start..end];
        (!word.is_empty()).then(|| word.to_owned())
    }

    /// Returns the primary cursor/selection range in 0-based LSP UTF-16 coordinates:
    /// `(start_line, start_col_utf16, end_line, end_col_utf16)`.
    #[must_use]
    pub fn primary_selection_utf16_range(&self) -> (usize, usize, usize, usize) {
        let doc = self.doc.borrow();
        let cur = doc.primary_cursor();
        let to_utf16 = |byte: usize| -> (usize, usize) {
            let (line, col_bytes) = doc.byte_to_line_col(byte);
            let line_str = doc.line_str(line).unwrap_or("");
            let mut clamped = col_bytes.min(line_str.len());
            while clamped > 0 && !line_str.is_char_boundary(clamped) {
                clamped -= 1;
            }
            let utf16_col: usize = line_str[..clamped].chars().map(char::len_utf16).sum();
            (line, utf16_col)
        };
        let (sl, sc) = to_utf16(cur.start());
        let (el, ec) = to_utf16(cur.end());
        (sl, sc, el, ec)
    }

    /// Applies LSP UTF-16 [`CompletionEdit`] replacements atomically in one undoable transaction,
    /// returning the number of edits actually applied.
    pub fn apply_lsp_edits(&self, edits: &[CompletionEdit]) -> usize {
        if edits.is_empty() {
            return 0;
        }
        let byte_edits: Vec<(Range<usize>, String)> = edits
            .iter()
            .map(|e| {
                let s = self.utf16_to_byte(e.start_line, e.start_col_utf16);
                let end = self.utf16_to_byte(e.end_line, e.end_col_utf16).max(s);
                (s..end, e.new_text.clone())
            })
            .collect();
        let count = self.doc.borrow_mut().apply_byte_edits(byte_edits);
        if count > 0 {
            self.clear_snippets();
            self.dismiss_completion();
            self.after_content_mutation(true);
        }
        count
    }

    /// Displays (or updates) the inline autocomplete popup with `items`.
    pub fn show_completions(
        &self,
        items: Vec<CompletionItem>,
        anchor_line: usize,
        anchor_col_chars: usize,
        replace_start_byte: usize,
        prefix: String,
    ) {
        let filtered = filter_and_rank_completions(&items, &prefix);
        if filtered.is_empty() {
            self.dismiss_completion();
            return;
        }
        self.completion.set(CompletionPopupState {
            open: true,
            items,
            filtered,
            selected: 0,
            anchor_line,
            anchor_col_chars,
            replace_start_byte,
            prefix,
        });
    }

    /// Immediately re-filters currently loaded completion items against the live identifier prefix.
    pub fn refilter_completions(&self) {
        let is_open = self.completion.with_untracked(|c| c.open);
        if !is_open {
            return;
        }
        let (cur_line, anchor_col_chars, replace_start_byte, prefix) =
            self.identifier_prefix_at_cursor();
        let mut should_dismiss = false;
        self.completion.update(|c| {
            if !c.open || cur_line != c.anchor_line {
                should_dismiss = true;
                return;
            }
            c.anchor_col_chars = anchor_col_chars;
            c.replace_start_byte = replace_start_byte;
            c.prefix = prefix;
            c.filtered = filter_and_rank_completions(&c.items, &c.prefix);
            if c.filtered.is_empty() {
                c.open = false;
                c.selected = 0;
            } else {
                c.selected = c.selected.min(c.filtered.len() - 1);
            }
        });
        if should_dismiss {
            self.dismiss_completion();
        }
    }

    /// Closes the inline autocomplete popup if open.
    pub fn dismiss_completion(&self) {
        let is_open = self.completion.with_untracked(|c| c.open);
        if is_open {
            self.completion.set(CompletionPopupState::default());
        }
    }

    /// Moves the active selection in the open completion popup by `delta` (wrapping around).
    pub fn move_completion_selection(&self, delta: isize) {
        self.completion.update(|c| {
            if !c.open || c.filtered.is_empty() {
                return;
            }
            let len = c.filtered.len() as isize;
            let next = (c.selected as isize + delta).rem_euclid(len) as usize;
            c.selected = next;
        });
    }

    /// Returns `true` if a multi-tabstop snippet placeholder session is currently active.
    #[must_use]
    pub fn has_active_snippet(&self) -> bool {
        !self.snippet_stack.borrow().is_empty()
    }

    /// Cancels all active snippet placeholder sessions.
    pub fn clear_snippets(&self) {
        if !self.snippet_stack.borrow().is_empty() {
            self.snippet_stack.borrow_mut().clear();
            self.snippet_version.update(|v| *v = v.wrapping_add(1));
        }
    }

    /// Jumps to the next (`forward == true`) or previous (`forward == false`) snippet placeholder
    /// (`Tab` / `Shift+Tab`). After the last placeholder, moves the cursor to `$0` (e.g. right
    /// after `foo(1, 2)|`) and finishes the snippet session.
    pub fn step_snippet(&self, forward: bool) -> bool {
        let next_step = {
            let mut stack = self.snippet_stack.borrow_mut();
            let Some(top) = stack.last_mut() else {
                return false;
            };
            let (range, finished) = top.step(forward);
            if finished {
                stack.pop();
            }
            Some(range)
        };
        if let Some(range) = next_step {
            let doc_len = self.doc.borrow().text().len();
            let s = range.start.min(doc_len);
            let e = range.end.min(doc_len).max(s);
            self.doc.borrow_mut().set_selection(s, e);
            self.snippet_version.update(|v| *v = v.wrapping_add(1));
            self.sync_cursor_only(true);
            return true;
        }
        false
    }

    /// Accepts completion candidate at `filtered_idx` into the document and dismisses the popup.
    ///
    /// Supports full LSP snippets (`$1`, `${1:arg}`, `${1|a,b|}`, `$0`), synthesizes multi-argument
    /// placeholder snippets for functions/methods from signature `detail`, allows `Tab` jumping
    /// between placeholders and out past `)` to `$0`, auto-inserts `::` for Rust modules,
    /// re-triggers completions for chaining/modules/arguments, and applies `additional_text_edits`
    /// (such as auto-imports).
    pub fn accept_completion_at(&self, filtered_idx: usize) -> bool {
        let choice = self.completion.with_untracked(|c| {
            if !c.open {
                return None;
            }
            let &item_idx = c.filtered.get(filtered_idx)?;
            let item = c.items.get(item_idx)?.clone();
            Some((item, c.anchor_line, c.replace_start_byte))
        });
        let Some((item, anchor_line, replace_start_byte)) = choice else {
            return false;
        };
        self.dismiss_completion();

        let (main_start, main_end, raw_insert) = if let Some(ref edit) = item.text_edit {
            let start_byte = self.utf16_to_byte(edit.start_line, edit.start_col_utf16);
            let mut end_byte = self.utf16_to_byte(edit.end_line, edit.end_col_utf16);
            let (cur_line, cur_utf16) = self.primary_cursor_utf16();
            if cur_line == edit.end_line && cur_utf16 > edit.end_col_utf16 {
                end_byte = self.doc.borrow().primary_cursor().head;
            }
            (start_byte, end_byte.max(start_byte), edit.new_text.clone())
        } else {
            let base = item
                .insert_text
                .as_deref()
                .unwrap_or_else(|| clean_completion_label(&item.label))
                .to_owned();
            let (cur_line, _, cur_ident_start, _) = self.identifier_prefix_at_cursor();
            let head = self.doc.borrow().primary_cursor().head;
            let start = if cur_line == anchor_line && replace_start_byte <= head {
                replace_start_byte.min(cur_ident_start)
            } else {
                cur_ident_start.min(head)
            };
            (start, head, base)
        };

        let lang = self.language.get_untracked();
        let (line_prefix, base_indent, next_char) = self.with_doc(|doc| {
            let (line, col_b) = doc.byte_to_line_col(main_start);
            let line_str = doc.line_str(line).unwrap_or("");
            let mut valid = col_b.min(line_str.len());
            while valid > 0 && !line_str.is_char_boundary(valid) {
                valid -= 1;
            }
            let prefix = line_str[..valid].to_owned();
            let indent: String = line_str
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let next_ch = doc.text().get(main_end..).and_then(|s| s.chars().next());
            (prefix, indent, next_ch)
        });
        let trimmed_prefix = line_prefix.trim_start();
        let in_import_or_decl = trimmed_prefix.starts_with("use ")
            || trimmed_prefix.starts_with("pub use ")
            || trimmed_prefix.starts_with("import ")
            || trimmed_prefix.starts_with("from ")
            || trimmed_prefix.starts_with("fn ")
            || trimmed_prefix.starts_with("pub fn ")
            || trimmed_prefix.starts_with("pub(crate) fn ")
            || trimmed_prefix.starts_with("async fn ")
            || trimmed_prefix.starts_with("pub async fn ")
            || trimmed_prefix.starts_with("def ");

        let is_callable = matches!(
            item.kind,
            CompletionKind::Function | CompletionKind::Method | CompletionKind::Constructor
        );
        let is_macro = (item.kind == CompletionKind::Macro || raw_insert.ends_with('!'))
            && raw_insert.ends_with('!');
        let has_params = callable_has_params(&item);

        let mut snippet_source: Option<String> = None;
        let mut final_insert = raw_insert.clone();
        let mut cursor_back_bytes: usize = 0;
        let mut should_retrigger = false;

        if item.is_snippet && raw_insert.contains('$') {
            snippet_source = Some(raw_insert);
        } else if is_callable && !in_import_or_decl {
            if !final_insert.contains('(') && next_char != Some('(') {
                if has_params
                    && let Some(synth) =
                        synthesize_callable_snippet(&final_insert, item.detail.as_deref())
                {
                    snippet_source = Some(synth);
                    should_retrigger = true;
                } else {
                    final_insert.push_str("()");
                    if has_params {
                        snippet_source =
                            Some(format!("{}($1)$0", final_insert.trim_end_matches("()")));
                        should_retrigger = true;
                    }
                }
            } else if final_insert.ends_with("()") && has_params {
                let stem = final_insert.trim_end_matches("()");
                if let Some(synth) = synthesize_callable_snippet(stem, item.detail.as_deref()) {
                    snippet_source = Some(synth);
                } else {
                    snippet_source = Some(format!("{stem}($1)$0"));
                }
                should_retrigger = true;
            }
        } else if is_macro
            && !in_import_or_decl
            && !final_insert.contains('(')
            && !final_insert.contains('[')
            && !final_insert.contains('{')
            && !matches!(next_char, Some('(' | '[' | '{'))
        {
            snippet_source = Some(format!("{final_insert}($1)$0"));
            should_retrigger = true;
        } else if item.kind == CompletionKind::Module
            && lang == SyntaxLanguage::Rust
            && !trimmed_prefix.starts_with("mod ")
            && !trimmed_prefix.starts_with("pub mod ")
            && !final_insert.ends_with("::")
            && next_char != Some(':')
        {
            final_insert.push_str("::");
            should_retrigger = true;
        }

        let parsed_snippet = snippet_source
            .as_deref()
            .map(|src| parse_lsp_snippet(src, &base_indent, 4));
        if let Some(ref parsed) = parsed_snippet {
            final_insert.clone_from(&parsed.text);
            cursor_back_bytes = 0;
        }

        if final_insert.ends_with("::")
            || final_insert.ends_with('.')
            || final_insert.ends_with("->")
            || final_insert.ends_with('/')
            || final_insert.ends_with('(')
        {
            should_retrigger = true;
        }

        // Convert any additional edits (e.g. auto-imports) to byte offsets before mutating.
        let mut all_edits: Vec<(usize, usize, String, bool)> =
            Vec::with_capacity(1 + item.additional_text_edits.len());
        all_edits.push((main_start, main_end, final_insert.clone(), true));
        for extra in &item.additional_text_edits {
            let es = self.utf16_to_byte(extra.start_line, extra.start_col_utf16);
            let ee = self
                .utf16_to_byte(extra.end_line, extra.end_col_utf16)
                .max(es);
            if ee <= main_start || es >= main_end {
                all_edits.push((es, ee, extra.new_text.clone(), false));
            }
        }

        let mut pre_delta: isize = 0;
        for &(es, ee, ref txt, is_main) in &all_edits {
            if !is_main && ee <= main_start {
                pre_delta += (txt.len() as isize) - ((ee - es) as isize);
            }
        }

        all_edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let final_base = (main_start as isize + pre_delta).max(0) as usize;

        {
            let mut doc = self.doc.borrow_mut();
            let len = doc.text().len();
            for (s, e, txt, _) in all_edits {
                let cs = s.min(len);
                let ce = e.min(len).max(cs);
                doc.replace_range(cs..ce, &txt);
            }
            let doc_len = doc.text().len();
            if let Some(ref parsed) = parsed_snippet {
                let first = parsed
                    .stops
                    .first()
                    .cloned()
                    .unwrap_or(parsed.text.len()..parsed.text.len());
                let s = (final_base + first.start).min(doc_len);
                let e = (final_base + first.end).min(doc_len).max(s);
                doc.set_selection(s, e);
            } else {
                let target_cursor = (final_base
                    + final_insert.len().saturating_sub(cursor_back_bytes))
                .min(doc_len);
                doc.set_cursor(target_cursor);
            }
        }
        // First let `after_content_mutation` shift any outer active snippet session using the
        // edits we just performed, THEN push the new inner snippet session if one was started!
        self.after_content_mutation(true);

        if let Some(ref parsed) = parsed_snippet
            && let Some(session) = SnippetSession::from_parsed(parsed, final_base)
        {
            let first_range = session.active_range();
            if first_range.start == first_range.end
                && self.with_doc(|d| d.text()[..first_range.start].ends_with('('))
            {
                should_retrigger = true;
            }
            self.snippet_stack.borrow_mut().push(session);
            self.snippet_version.update(|v| *v = v.wrapping_add(1));
        }

        if should_retrigger {
            self.emit_completion_trigger(CompletionTrigger::PostAccept);
        }
        true
    }

    /// Accepts the currently highlighted completion item, returning `true` if one was inserted.
    pub fn accept_selected_completion(&self) -> bool {
        let sel = self
            .completion
            .with_untracked(|c| c.open.then_some(c.selected));
        sel.is_some_and(|idx| self.accept_completion_at(idx))
    }

    /// Displays the floating hover tooltip card anchored near 0-based `(line, col_chars)`.
    pub fn show_hover(&self, text: String, line: usize, col_chars: usize) {
        if text.trim().is_empty() {
            self.dismiss_hover();
            return;
        }
        self.hover.set(Some(HoverPopupState {
            text,
            line,
            col_chars,
        }));
    }

    /// Returns `true` if the primary cursor currently sits inside a line comment or string literal
    /// (used to avoid noisy auto-completion popups while typing prose).
    #[must_use]
    pub fn cursor_in_comment_or_string(&self) -> bool {
        let lang = self.language.get_untracked();
        self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let line_str = doc.line_str(line).unwrap_or("");
            let mut valid = col_b.min(line_str.len());
            while valid > 0 && !line_str.is_char_boundary(valid) {
                valid -= 1;
            }
            is_inside_comment_or_string(&line_str[..valid], lang)
        })
    }

    /// Returns `true` if text immediately before the primary cursor ends with `.`, `::`, `->`, or `(`.
    #[must_use]
    pub fn cursor_precedes_completion_trigger(&self) -> bool {
        if self.cursor_in_comment_or_string() {
            return false;
        }
        self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let line_str = doc.line_str(line).unwrap_or("");
            let mut valid = col_b.min(line_str.len());
            while valid > 0 && !line_str.is_char_boundary(valid) {
                valid -= 1;
            }
            let before = &line_str[..valid];
            before.ends_with('.')
                || before.ends_with("::")
                || before.ends_with("->")
                || before.ends_with('(')
        })
    }

    /// Dismisses the floating hover tooltip card if visible.
    pub fn dismiss_hover(&self) {
        if self.hover.with_untracked(Option::is_some) {
            self.hover.set(None);
        }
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

        if self.is_vim_enabled(cfg)
            && let Some(handled) = self.handle_vim_key_event(ev, kctx, cfg)
        {
            return handled;
        }

        let comp_open = self
            .completion
            .with_untracked(|c| c.open && !c.filtered.is_empty());

        if comp_open {
            match ev.key {
                Key::Escape => {
                    self.dismiss_completion();
                    return true;
                }
                Key::ArrowDown if !mods.ctrl && !mods.alt && !mods.shift => {
                    self.move_completion_selection(1);
                    return true;
                }
                Key::ArrowUp if !mods.ctrl && !mods.alt && !mods.shift => {
                    self.move_completion_selection(-1);
                    return true;
                }
                Key::PageDown if !mods.ctrl && !mods.alt && !mods.shift => {
                    self.move_completion_selection(6);
                    return true;
                }
                Key::PageUp if !mods.ctrl && !mods.alt && !mods.shift => {
                    self.move_completion_selection(-6);
                    return true;
                }
                Key::Enter if !mods.ctrl && !mods.alt && !mods.shift && !cfg.read_only => {
                    if self.accept_selected_completion() {
                        return true;
                    }
                }
                Key::Tab if !mods.ctrl && !mods.alt && !cfg.read_only => {
                    self.dismiss_completion();
                }
                _ => {}
            }
        }

        if ev.key == Key::Space && mods.ctrl && !mods.alt && !cfg.read_only {
            self.dismiss_hover();
            self.emit_completion_trigger(CompletionTrigger::Manual);
            return true;
        }

        match ev.key {
            Key::Escape => {
                if self.has_active_snippet() {
                    self.clear_snippets();
                    return true;
                }
                if self.hover.with_untracked(Option::is_some) {
                    self.dismiss_hover();
                    return true;
                }
                let had_multi = self.doc.borrow().cursors().len() > 1;
                if had_multi {
                    self.doc.borrow_mut().clear_secondary_cursors();
                    self.sync_cursor_only(false);
                    return true;
                }
                false
            }
            Key::ArrowLeft => {
                self.dismiss_completion();
                self.dismiss_hover();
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
                self.dismiss_completion();
                self.dismiss_hover();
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
                self.dismiss_hover();
                self.doc.borrow_mut().move_cursors(MoveDir::Up, mods.shift);
                self.sync_cursor_only(true);
                true
            }
            Key::ArrowDown => {
                self.dismiss_hover();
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
                self.dismiss_completion();
                self.dismiss_hover();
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
                self.dismiss_completion();
                self.dismiss_hover();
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
                if self.has_active_snippet() && self.step_snippet(!mods.shift) {
                    return true;
                }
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
                self.dismiss_hover();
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
                    self.dismiss_completion();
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
                    if comp_open {
                        let (_, _, _, pref) = self.identifier_prefix_at_cursor();
                        if pref.is_empty() {
                            self.dismiss_completion();
                            if self.cursor_precedes_completion_trigger() {
                                self.emit_completion_trigger(CompletionTrigger::Backspace);
                            }
                        } else {
                            self.refilter_completions();
                            self.emit_completion_trigger(CompletionTrigger::Backspace);
                        }
                    } else if self.cursor_precedes_completion_trigger() {
                        self.emit_completion_trigger(CompletionTrigger::Backspace);
                    }
                }
                true
            }
            Key::Delete if !mods.alt && !cfg.read_only => {
                self.dismiss_completion();
                self.dismiss_hover();
                if mods.ctrl {
                    self.doc.borrow_mut().move_cursors(MoveDir::WordRight, true);
                }
                self.doc.borrow_mut().delete_all();
                self.after_content_mutation(true);
                true
            }
            Key::Space if !mods.ctrl && !mods.alt && !cfg.read_only => {
                self.dismiss_completion();
                self.dismiss_hover();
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
                    self.dismiss_hover();
                    let mut chars = t.chars();
                    let single_ch = chars.next().filter(|_| chars.next().is_none());
                    let mut handled_by_plugin = false;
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
                                handled_by_plugin = true;
                            }
                            PluginAction::MovedCursor => {
                                self.sync_cursor_only(true);
                                handled_by_plugin = true;
                            }
                            PluginAction::Pass => {}
                        }
                    }
                    if !handled_by_plugin {
                        self.insert_text(t);
                    }
                    if let Some(ch) = single_ch {
                        let in_comment_or_str = self.cursor_in_comment_or_string();
                        if is_ident_char(ch) {
                            if comp_open {
                                self.refilter_completions();
                            }
                            if !in_comment_or_str {
                                self.emit_completion_trigger(CompletionTrigger::TypedChar(ch));
                            }
                        } else if matches!(ch, '.' | ':' | '/' | '>' | '@' | '$' | '(' | ',') {
                            self.dismiss_completion();
                            if !in_comment_or_str || ch == '/' {
                                self.emit_completion_trigger(CompletionTrigger::TypedChar(ch));
                            }
                        } else {
                            self.dismiss_completion();
                        }
                    } else {
                        self.dismiss_completion();
                    }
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

    pub(super) fn after_content_mutation(&self, scroll_into_view: bool) {
        let prev_lines = self.line_count.get_untracked();
        let (lines, (line, col), count, dirty_range, byte_edits, doc_len) = {
            let mut doc = self.doc.borrow_mut();
            let dirty_range = doc.take_dirty_lines();
            let byte_edits = doc.take_byte_edits();
            (
                doc.line_count(),
                doc.primary_line_col_chars(),
                doc.cursors().len(),
                dirty_range,
                byte_edits,
                doc.text().len(),
            )
        };
        if !byte_edits.is_empty() && !self.snippet_stack.borrow().is_empty() {
            let mut stack = self.snippet_stack.borrow_mut();
            stack.retain_mut(|sess| sess.apply_byte_edits(&byte_edits, doc_len));
            drop(stack);
            self.snippet_version.update(|v| *v = v.wrapping_add(1));
        }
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

#[inline]
fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn clean_completion_label(label: &str) -> &str {
    label.split_once('(').map_or(label, |(head, _)| head).trim()
}

/// Inspects an LSP completion item's `detail` / `label` to determine whether calling the
/// function/method requires at least one argument at the call site (ignoring receiver `self` /
/// `&self` / `&mut self` / `cls` / C `void`).
fn callable_has_params(item: &CompletionItem) -> bool {
    if let Some(ref detail) = item.detail
        && let Some(inner) = extract_param_list(detail)
    {
        return param_list_has_call_args(inner);
    }
    if let Some(inner) = extract_param_list(&item.label) {
        let t = inner.trim();
        if t == "…" || t == "..." || t == ".." {
            return true;
        }
        return param_list_has_call_args(t);
    }
    false
}

fn extract_param_list(sig: &str) -> Option<&str> {
    // Find the first `(` outside generic `<...>` brackets.
    let mut angle_depth = 0_usize;
    let mut open_idx = None;
    for (idx, ch) in sig.char_indices() {
        match ch {
            '<' => angle_depth += 1,
            '>' => angle_depth = angle_depth.saturating_sub(1),
            '(' if angle_depth == 0 => {
                open_idx = Some(idx);
                break;
            }
            _ => {}
        }
    }
    let start = open_idx? + 1;
    let mut depth = 1_usize;
    for (rel, ch) in sig[start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&sig[start..start + rel]);
                }
            }
            _ => {}
        }
    }
    None
}

fn param_list_has_call_args(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed == "void" {
        return false;
    }
    // Split on top-level commas (outside nested `(...)`, `<...>`, `[...]`, `{...}`).
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut seg_start = 0_usize;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(trimmed[seg_start..idx].trim());
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = trimmed[seg_start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    if parts.is_empty() {
        return false;
    }
    // Drop leading method receiver (`self`, `&self`, `&mut self`, `&'a self`, `self: Box<Self>`, `cls`).
    let first = parts[0];
    let is_receiver = first == "self"
        || first == "mut self"
        || first == "&self"
        || first == "&mut self"
        || first == "cls"
        || first.starts_with("self:")
        || (first.starts_with('&') && first.ends_with(" self"));
    let remaining = if is_receiver { &parts[1..] } else { &parts[..] };
    remaining.iter().any(|p| !p.is_empty() && *p != "void")
}

fn is_inside_comment_or_string(before: &str, lang: SyntaxLanguage) -> bool {
    let bytes = before.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut i = 0;
    let hash_comments = matches!(lang, SyntaxLanguage::Toml | SyntaxLanguage::Plain);
    let slash_comments = matches!(
        lang,
        SyntaxLanguage::Rust | SyntaxLanguage::Iney | SyntaxLanguage::C | SyntaxLanguage::Json
    );
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if slash_comments && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return true;
        }
        if hash_comments && b == b'#' {
            return true;
        }
        if b == b'"' {
            in_double = true;
        } else if b == b'\'' && lang != SyntaxLanguage::Rust {
            // Avoid mistaking Rust lifetimes (`'a`, `'static`) for char/string literals.
            in_single = true;
        }
        i += 1;
    }
    in_double || in_single
}

fn utf16_col_to_byte(line: &str, col_utf16: usize) -> usize {
    let mut units = 0_usize;
    for (byte_idx, ch) in line.char_indices() {
        if units >= col_utf16 {
            return byte_idx;
        }
        units += ch.len_utf16();
    }
    line.len()
}

fn filter_and_rank_completions(items: &[CompletionItem], prefix: &str) -> Vec<usize> {
    if prefix.is_empty() {
        let mut indices: Vec<usize> = (0..items.len()).collect();
        indices.sort_by(|&a, &b| {
            let ka = items[a].sort_text.as_deref().unwrap_or(&items[a].label);
            let kb = items[b].sort_text.as_deref().unwrap_or(&items[b].label);
            ka.cmp(kb).then_with(|| a.cmp(&b))
        });
        return indices;
    }

    let needle = prefix.to_ascii_lowercase();
    let needle_chars: Vec<char> = needle.chars().collect();
    let mut scored: Vec<(u8, usize)> = Vec::new();

    for (idx, item) in items.iter().enumerate() {
        let hay = item.filter_text.as_deref().unwrap_or(&item.label);
        let score = if hay.starts_with(prefix) {
            Some(0_u8)
        } else {
            let hay_lower = hay.to_ascii_lowercase();
            if hay_lower.starts_with(&needle) {
                Some(1_u8)
            } else if hay_lower.contains(&needle) {
                Some(2_u8)
            } else if is_subsequence(&needle_chars, &hay_lower) {
                Some(3_u8)
            } else {
                None
            }
        };
        if let Some(s) = score {
            scored.push((s, idx));
        }
    }

    scored.sort_by(|&(sa, ia), &(sb, ib)| {
        sa.cmp(&sb)
            .then_with(|| {
                let ka = items[ia].sort_text.as_deref().unwrap_or(&items[ia].label);
                let kb = items[ib].sort_text.as_deref().unwrap_or(&items[ib].label);
                ka.cmp(kb)
            })
            .then_with(|| ia.cmp(&ib))
    });
    scored.into_iter().map(|(_, idx)| idx).collect()
}

fn is_subsequence(needle: &[char], haystack: &str) -> bool {
    let mut i = 0;
    for ch in haystack.chars() {
        if i < needle.len() && ch == needle[i] {
            i += 1;
        }
    }
    i == needle.len()
}
