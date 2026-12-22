//! Multi-buffer IDE workspace controller backed by real filesystem I/O, `DockTree`,
//! `TreeViewState`, native `FileDialog`, and per-buffer `CodeEditorState` instances
//! (shared live across detached OS windows!).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use iney::prelude::*;

use crate::analyzer::analyze_buffer;
use crate::fs_io::{
    atomic_write_file, display_rel_path, normalize_path, read_text_file, scan_workspace_tree,
    vector_icon_for_lang, walk_workspace_files,
};
use crate::terminal::TerminalManager;

pub const DEFAULT_FONT_SIZE: f32 = iney::ui::DEFAULT_EDITOR_FONT_SIZE;
pub const MIN_FONT_SIZE: f32 = iney::ui::MIN_EDITOR_FONT_SIZE;
pub const MAX_FONT_SIZE: f32 = iney::ui::MAX_EDITOR_FONT_SIZE;
pub const FONT_ZOOM_STEP: f32 = iney::ui::EDITOR_FONT_ZOOM_STEP;

/// One open document buffer inside the workspace (disk-backed or new untitled buffer).
#[derive(Clone)]
pub struct BufferEntry {
    pub id: String,
    pub title: String,
    pub path: Option<PathBuf>,
    pub language: SyntaxLanguage,
    pub editor: CodeEditorState,
}

impl std::fmt::Debug for BufferEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferEntry")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("path", &self.path)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

/// Result of attempting to save the active buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    NoActiveBuffer,
    NeedsSaveAs {
        buffer_id: String,
        suggested_name: String,
    },
    SavedDisk {
        title: String,
        path: PathBuf,
    },
    Error {
        title: String,
        error: String,
    },
}

/// Active purpose of the mounted native `file_dialog` modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogPurpose {
    OpenFiles,
    OpenFolder,
    SaveAs(String),
}

/// One cross-buffer or disk workspace search match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub buffer_id: String,
    pub buffer_title: String,
    pub path: Option<PathBuf>,
    pub line: usize,
    pub col: usize,
    pub byte_offset: usize,
    pub preview: String,
}

/// View-ready diagnostic row for the Problems bottom panel.
pub struct DiagnosticRow {
    pub editor: CodeEditorState,
    pub byte_start: usize,
    pub line: usize,
    pub col: usize,
    pub severity: DiagnosticSeverity,
    pub icon: Icon,
    pub message: String,
}

/// View-ready outline symbol row for the Document Outline sidebar.
pub struct OutlineRow {
    pub editor: CodeEditorState,
    pub line: usize,
    pub kind: &'static str,
    pub name: String,
}

/// View-ready breadcrumb segments and language badge for the active buffer.
pub struct BreadcrumbInfo {
    pub parts: Vec<(String, Rc<dyn Fn()>)>,
    pub lang_label: &'static str,
}

/// Active sidebar tool tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Explorer,
    Search,
    Outline,
}

/// Active bottom panel tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Problems,
    Output,
    Terminal,
    Metrics,
}

/// Shared inner state owned behind a single 8-byte `Rc` in [`Workspace`].
pub struct WorkspaceInner {
    /// Root reactive scope captured at workspace creation so dynamically opened buffers
    /// (triggered from transient `VirtualList` rows or `dynamic_view` scopes) are never
    /// prematurely disposed when a tree row or empty state unmounts.
    pub owner_scope: ScopeId,
    pub root_dir: Signal<Option<PathBuf>>,
    pub buffers: RefCell<HashMap<String, BufferEntry>>,
    pub detached_ids: RefCell<HashSet<String>>,
    pub dock: RefCell<DockTree>,
    pub tabs: Signal<Vec<TabItem>>,
    pub active_id: Signal<Option<String>>,
    pub tree_roots: Signal<Vec<TreeNode>>,
    pub tree_state: TreeViewState,
    pub tree_focus: FocusHandle,
    pub sidebar_mode: Signal<SidebarMode>,
    pub sidebar_open: Signal<bool>,
    pub sidebar_width: Signal<f32>,
    pub bottom_open: Signal<bool>,
    pub bottom_tab: Signal<BottomTab>,
    pub bottom_height: Signal<f32>,
    pub terminal: TerminalManager,
    pub show_minimap: Signal<bool>,
    pub auto_close_pairs: Signal<bool>,
    pub editor_font_size: Signal<f32>,
    pub find_open: Signal<bool>,
    pub replace_open: Signal<bool>,
    pub find_query: Signal<String>,
    pub replace_query: Signal<String>,
    pub find_case_sensitive: Signal<bool>,
    pub find_focus: FocusHandle,
    pub global_search_query: Signal<String>,
    pub search_in_open_buffers: Signal<bool>,
    pub search_in_project: Signal<bool>,
    pub palette_open: Signal<bool>,
    pub dialog_open: Signal<bool>,
    pub dialog_config: Signal<FileDialogConfig>,
    pub dialog_purpose: RefCell<FileDialogPurpose>,
    pub output_log: Signal<Vec<String>>,
    pub next_scratch_num: Signal<usize>,
    pub detached_count: Signal<usize>,
    /// Bumps whenever any buffer's dirty/diagnostic/open state changes so tab badges refresh cleanly.
    pub tabs_revision: Signal<u64>,
}

/// Central reactive IDE workspace handle shared across primary and detached windows
/// (compact 8-byte `Rc` handle — cloning is a single refcount increment).
#[derive(Clone)]
pub struct Workspace(Rc<WorkspaceInner>);

const _: () = {
    assert!(size_of::<Workspace>() == size_of::<usize>());
};

impl std::ops::Deref for Workspace {
    type Target = WorkspaceInner;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("root_dir", &self.root_dir.get_untracked())
            .field("buffers", &self.buffers.borrow().len())
            .field("active_id", &self.active_id.get_untracked())
            .finish_non_exhaustive()
    }
}

impl Workspace {
    /// Initializes a workspace. When launched without CLI arguments, starts cleanly with no
    /// project opened in the Explorer (`root_dir == None`); passing a directory or file paths
    /// populates the Explorer and opens those files immediately.
    pub fn new(initial_dir: Option<PathBuf>, initial_files: Vec<PathBuf>) -> Self {
        let owner_scope = current_scope();
        let resolved_root = initial_dir.map(|d| normalize_path(&d));
        let picker_start = resolved_root
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let dock = DockTree::new();
        let initial_dialog_cfg =
            FileDialogConfig::new(FileSelectionMode::MultipleFiles).initial_dir(picker_start);
        let ready_msg = match &resolved_root {
            Some(dir) => format!("[ready] Iney Studio workspace: {}", dir.display()),
            None => String::from("[ready] Iney Studio ready (no folder opened)"),
        };

        let ws = Self(Rc::new(WorkspaceInner {
            owner_scope,
            root_dir: create_signal(resolved_root),
            buffers: RefCell::new(HashMap::new()),
            detached_ids: RefCell::new(HashSet::new()),
            dock: RefCell::new(dock),
            tabs: create_signal(Vec::new()),
            active_id: create_signal(None),
            tree_roots: create_signal(Vec::new()),
            tree_state: TreeViewState::new(),
            tree_focus: FocusHandle::new(),
            sidebar_mode: create_signal(SidebarMode::Explorer),
            sidebar_open: create_signal(true),
            sidebar_width: create_signal(256.0),
            bottom_open: create_signal(false),
            bottom_tab: create_signal(BottomTab::Problems),
            bottom_height: create_signal(210.0),
            terminal: TerminalManager::new(owner_scope),
            show_minimap: create_signal(true),
            auto_close_pairs: create_signal(true),
            editor_font_size: create_signal(DEFAULT_FONT_SIZE),
            find_open: create_signal(false),
            replace_open: create_signal(false),
            find_query: create_signal(String::new()),
            replace_query: create_signal(String::new()),
            find_case_sensitive: create_signal(false),
            find_focus: FocusHandle::new(),
            global_search_query: create_signal(String::new()),
            search_in_open_buffers: create_signal(true),
            search_in_project: create_signal(true),
            palette_open: create_signal(false),
            dialog_open: create_signal(false),
            dialog_config: create_signal(initial_dialog_cfg),
            dialog_purpose: RefCell::new(FileDialogPurpose::OpenFiles),
            output_log: create_signal(vec![ready_msg]),
            next_scratch_num: create_signal(1),
            detached_count: create_signal(0),
            tabs_revision: create_signal(1),
        }));

        ws.refresh_folder();

        for path in initial_files {
            if let Err(err) = ws.open_path(&path) {
                ws.log(format!("[error] {err}"));
            }
        }
        ws
    }

    /// Scans `self.root_dir` on disk (or lists open loose files when no folder is open) and
    /// refreshes the Explorer tree while preserving expansion.
    pub fn refresh_folder(&self) {
        if let Some(dir) = self.root_dir.get_untracked() {
            let (root_id, roots) = scan_workspace_tree(&dir);
            self.tree_roots.set(roots);
            self.tree_state.set_expanded(&root_id, true);
        } else {
            self.sync_open_files_tree();
        }
    }

    /// Populates the Explorer tree with open loose files when no workspace folder is open.
    fn sync_open_files_tree(&self) {
        if self.root_dir.get_untracked().is_some() {
            return;
        }
        let dock_tabs: Vec<DockTab> = {
            let dock = self.dock.borrow();
            dock.all_pane_ids()
                .first()
                .map(|&pane| dock.tabs_in(pane).to_vec())
                .unwrap_or_default()
        };
        let buffers = self.buffers.borrow();
        let nodes: Vec<TreeNode> = dock_tabs
            .into_iter()
            .filter_map(|dt| {
                let buf = buffers.get(&dt.id)?;
                let mut node = TreeNode::leaf(buf.id.clone(), buf.title.clone())
                    .vector_icon(vector_icon_for_lang(buf.language));
                if buf.language != SyntaxLanguage::Plain {
                    node = node.badge(buf.language.label());
                }
                Some(node)
            })
            .collect();
        self.tree_roots.set(nodes);
    }

    /// Switches the workspace Explorer folder to `dir`.
    pub fn open_folder(&self, dir: &Path) -> Result<(), String> {
        if !dir.is_dir() {
            return Err(format!("not a folder: {}", dir.display()));
        }
        let normalized = normalize_path(dir);
        self.root_dir.set(Some(normalized.clone()));
        self.refresh_folder();
        self.focus_explorer_if_idle();
        self.log(format!("Opened folder {}", normalized.display()));
        Ok(())
    }

    /// Moves keyboard focus to the Explorer file tree whenever no editor buffer is active so
    /// users can immediately navigate the project with arrow keys and open files with `Enter`.
    pub fn focus_explorer_if_idle(&self) {
        if self.active_id.get_untracked().is_some()
            || !self.sidebar_open.get_untracked()
            || self.sidebar_mode.get_untracked() != SidebarMode::Explorer
            || self.dialog_open.get_untracked()
            || self.palette_open.get_untracked()
            || self.tree_roots.with_untracked(Vec::is_empty)
        {
            return;
        }
        if self.tree_state.selected.get_untracked().is_none()
            && let Some(first_id) = self
                .tree_roots
                .with_untracked(|roots| roots.first().map(|n| n.id.clone()))
        {
            self.tree_state.selected.set(Some(first_id));
        }
        self.tree_focus.focus();
    }

    /// Opens or switches the bottom panel directly to the integrated Terminal tab (or hides it
    /// if already open on Terminal).
    pub fn toggle_terminal(&self) {
        if !self.bottom_open.get_untracked() {
            self.bottom_tab.set(BottomTab::Terminal);
            self.bottom_open.set(true);
            self.terminal.focus_active();
        } else if self.bottom_tab.get_untracked() != BottomTab::Terminal {
            self.bottom_tab.set(BottomTab::Terminal);
            self.terminal.focus_active();
        } else {
            self.bottom_open.set(false);
        }
    }

    /// Returns IDs of all genuinely open buffers (docked tabs plus active detached windows).
    #[must_use]
    pub fn open_buffer_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        {
            let dock = self.dock.borrow();
            for pane in dock.all_pane_ids() {
                for tab in dock.tabs_in(pane) {
                    if seen.insert(tab.id.clone()) {
                        ids.push(tab.id.clone());
                    }
                }
            }
        }
        for id in self.detached_ids.borrow().iter() {
            if seen.insert(id.clone()) {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// Loads a real file from disk (or focuses its existing buffer if already open).
    pub fn open_path(&self, path: &Path) -> Result<String, String> {
        let normalized = normalize_path(path);
        let id = normalized.to_string_lossy().into_owned();
        if self.buffers.borrow().contains_key(&id) {
            let _ = self.open_buffer(&id);
            return Ok(id);
        }
        let content = read_text_file(&normalized)?;
        let title = normalized
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("untitled")
            .to_owned();
        self.register_buffer(&id, &title, Some(normalized), &content);
        let _ = self.open_buffer(&id);
        Ok(id)
    }

    /// Opens an Explorer tree item: focuses an existing buffer or lazy-loads a real file from disk.
    pub fn open_tree_item(&self, id: &str) -> Result<bool, String> {
        if id.starts_with("dir:") {
            return Ok(false);
        }
        if self.buffers.borrow().contains_key(id) {
            return Ok(self.open_buffer(id));
        }
        let path = Path::new(id);
        if path.is_file() {
            let _ = self.open_path(path)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Registers a buffer and wires reactive effects inside `self.owner_scope` so signals
    /// survive `VirtualList` row recycling and `dynamic_view` transitions cleanly.
    pub fn register_buffer(
        &self,
        id: &str,
        title: &str,
        path: Option<PathBuf>,
        content: &str,
    ) -> BufferEntry {
        with_scope(self.owner_scope, || {
            let lang = SyntaxLanguage::from_path(title);
            let editor = CodeEditorState::new(content, lang);
            editor.set_diagnostics(analyze_buffer(content, lang));

            let entry = BufferEntry {
                id: id.to_owned(),
                title: title.to_owned(),
                path,
                language: lang,
                editor: editor.clone(),
            };
            self.buffers
                .borrow_mut()
                .insert(id.to_owned(), entry.clone());

            let ws_rev = self.clone();
            let ed_watch = editor.clone();
            watch(
                move || ed_watch.content_version.get(),
                move |_| {
                    let cur_lang = ed_watch.language.get();
                    // Borrow document text directly in-place (zero full-file String clone per keystroke!)
                    // and skip outline symbol extraction unless the Outline sidebar is actually visible.
                    let (diags, diags_changed) = ed_watch.with_doc(|doc| {
                        let next_diags = analyze_buffer(doc.text(), cur_lang);
                        let changed = doc.diagnostics() != next_diags.as_slice();
                        (next_diags, changed)
                    });
                    if diags_changed {
                        ed_watch.set_diagnostics(diags);
                        ws_rev.sync_tabs();
                    }
                },
            );

            let ws_dirty = self.clone();
            watch(move || editor.dirty.get(), move |_| ws_dirty.sync_tabs());

            entry
        })
    }

    /// Returns the currently active [`BufferEntry`], if any.
    ///
    /// Reading inside a reactive effect automatically subscribes to `active_id`; outside effects
    /// (e.g. click handlers and shortcuts) it performs zero tracking work.
    pub fn active_buffer(&self) -> Option<BufferEntry> {
        let id = self.active_id.get()?;
        self.buffers.borrow().get(&id).cloned()
    }

    /// Returns reactive view-ready diagnostic rows for the active buffer (tracking `tabs_revision`
    /// and `active_id` automatically).
    pub fn active_diagnostics(&self) -> Vec<DiagnosticRow> {
        let _ = self.tabs_revision.get();
        let Some(buf) = self.active_buffer() else {
            return Vec::new();
        };
        buf.editor
            .diagnostics()
            .into_iter()
            .map(|d| {
                let (line, col) = buf
                    .editor
                    .with_doc(|doc| doc.byte_to_line_col(d.range.start));
                let icon = match d.severity {
                    DiagnosticSeverity::Error => Icon::ErrorCircle,
                    DiagnosticSeverity::Warning => Icon::WarningTriangle,
                    DiagnosticSeverity::Info | DiagnosticSeverity::Hint => Icon::InfoCircle,
                };
                DiagnosticRow {
                    editor: buf.editor.clone(),
                    byte_start: d.range.start,
                    line,
                    col,
                    severity: d.severity,
                    icon,
                    message: d.message,
                }
            })
            .collect()
    }

    /// Returns reactive outline symbol rows for the active buffer (tracking `active_id`,
    /// `content_version`, and `tabs_revision`).
    pub fn active_outline(&self) -> Vec<OutlineRow> {
        let _ = self.tabs_revision.get();
        let Some(buf) = self.active_buffer() else {
            return Vec::new();
        };
        let _ = buf.editor.content_version.get();
        let syms = buf
            .editor
            .with_doc(|doc| crate::analyzer::extract_symbols(doc.text(), buf.language));
        syms.into_iter()
            .map(|sym| OutlineRow {
                editor: buf.editor.clone(),
                line: sym.line,
                kind: sym.kind,
                name: sym.name,
            })
            .collect()
    }

    /// Reactively searches open buffers and/or workspace disk files based on the live search signals.
    pub fn search_hits(&self) -> Vec<SearchHit> {
        let q = self.global_search_query.get();
        let _ = self.tabs_revision.get();
        let in_open = self.search_in_open_buffers.get();
        let in_ws = self.search_in_project.get();
        let _ = self.root_dir.get();
        if !in_open && !in_ws {
            return Vec::new();
        }
        self.search_workspace(&q)
    }

    /// Opens the target file/buffer of a search hit and jumps directly to `byte_offset`.
    pub fn open_search_hit(&self, buffer_id: &str, path: Option<&Path>, byte_offset: usize) {
        let opened = if self.open_buffer(buffer_id) {
            true
        } else if let Some(p) = path {
            self.open_path(p).is_ok()
        } else {
            false
        };
        if opened && let Some(buf) = self.active_buffer() {
            buf.editor.jump_to_byte(byte_offset);
        }
    }

    /// Returns breadcrumb segments + language label for the active buffer (as `Option` iterable
    /// for `@for bc in ws.active_breadcrumb()`).
    pub fn active_breadcrumb(&self) -> Option<BreadcrumbInfo> {
        let _ = self.root_dir.get();
        let buf = self.active_buffer()?;
        let rel = self.display_path(&buf.id);
        let parts = rel
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty())
            .map(|seg| (seg.to_owned(), Rc::new(|| {}) as Rc<dyn Fn()>))
            .collect();
        Some(BreadcrumbInfo {
            parts,
            lang_label: buf.language.label(),
        })
    }

    /// Returns a concise, cleanly formatted title for the titlebar Quick Open bar.
    pub fn quick_open_label(&self) -> String {
        let active = self.active_id.get();
        let root = self.root_dir.get();
        let folder_name = root
            .as_deref()
            .and_then(|r| r.file_name())
            .and_then(|n| n.to_str());
        if let Some(id) = active
            && let Some(entry) = self.buffers.borrow().get(&id)
        {
            return match folder_name {
                Some(proj) => format!("{}  ·  {proj}", entry.title),
                None => entry.title.clone(),
            };
        }
        match folder_name {
            Some(proj) => format!("{proj}  ·  {}", t("app.quick_open")),
            None => t("app.quick_open"),
        }
    }

    /// Returns a human-readable relative path label for `buffer_id`.
    pub fn display_path(&self, buffer_id: &str) -> String {
        let root = self.root_dir.get_untracked();
        if let Some(entry) = self.buffers.borrow().get(buffer_id) {
            if let Some(path) = &entry.path {
                if let Some(ref root_dir) = root {
                    return display_rel_path(root_dir, path);
                }
                if let Some(parent_name) = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                {
                    return format!("{parent_name}/{}", entry.title);
                }
                return entry.title.clone();
            }
            return entry.title.clone();
        }
        buffer_id.to_owned()
    }

    /// Opens `id` in the tab bar (if registered) and focuses its editor.
    pub fn open_buffer(&self, id: &str) -> bool {
        let Some(entry) = self.buffers.borrow().get(id).cloned() else {
            return false;
        };
        {
            let mut dock = self.dock.borrow_mut();
            let pane = dock
                .all_pane_ids()
                .first()
                .copied()
                .unwrap_or(PaneId::FIRST);
            dock.add_tab(pane, DockTab::new(entry.id.clone(), entry.title.clone()));
            let _ = dock.set_active_tab(pane, &entry.id);
        }
        self.active_id.set(Some(entry.id.clone()));
        self.tree_state.selected.set(Some(entry.id.clone()));
        self.sync_tabs();
        self.sync_open_files_tree();
        entry.editor.focus.focus();
        self.log(format!("Opened {}", self.display_path(&entry.id)));
        true
    }

    /// Creates a clean empty untitled buffer ready to edit and save to disk via Save As.
    pub fn create_new_file(&self) -> String {
        let num = self.next_scratch_num.get_untracked();
        self.next_scratch_num.set(num + 1);
        let id = format!("untitled:{num}");
        let title = format!("untitled_{num}.txt");
        self.register_buffer(&id, &title, None, "");
        let _ = self.open_buffer(&id);
        self.log(format!("Created {title}"));
        id
    }

    /// Closes tab `id` from `DockTree`, drops non-detached buffer state so closed files no longer
    /// linger in Open-Buffer search, and focuses the Explorer tree if no tabs remain open.
    pub fn close_tab(&self, id: &str) {
        let next_active = {
            let mut dock = self.dock.borrow_mut();
            let _ = dock.close_tab(id);
            dock.all_pane_ids()
                .first()
                .and_then(|&pane| dock.active_tab_in(pane))
                .map(|t| t.id.clone())
        };
        let is_still_open = {
            let dock = self.dock.borrow();
            let in_dock = dock
                .all_pane_ids()
                .into_iter()
                .any(|p| dock.tabs_in(p).iter().any(|t| t.id == id));
            in_dock || self.detached_ids.borrow().contains(id)
        };
        self.active_id.set(next_active.clone());
        self.tree_state.selected.set(next_active.clone());
        if !is_still_open {
            self.buffers.borrow_mut().remove(id);
        }
        self.sync_tabs();
        self.sync_open_files_tree();
        if next_active.is_none() {
            self.focus_explorer_if_idle();
        }
        self.log(format!("Closed tab {id}"));
    }

    /// Atomically saves the active buffer to disk, or signals `NeedsSaveAs` if it has no path yet.
    pub fn save_active(&self) -> SaveOutcome {
        let Some(buf) = self.active_buffer() else {
            return SaveOutcome::NoActiveBuffer;
        };
        let Some(path) = buf.path.clone() else {
            return SaveOutcome::NeedsSaveAs {
                buffer_id: buf.id,
                suggested_name: buf.title,
            };
        };
        self.write_buffer_to_path(&buf, &path)
    }

    /// Atomically saves `buffer_id` to `target_path` (Save As), updating path, title, syntax
    /// language, tabs, and Explorer tree.
    pub fn save_buffer_as(&self, buffer_id: &str, target_path: &Path) -> Result<PathBuf, String> {
        let Some(old_entry) = self.buffers.borrow().get(buffer_id).cloned() else {
            return Err(format!("buffer not found: {buffer_id}"));
        };
        let content = old_entry.editor.text();
        atomic_write_file(target_path, &content)
            .map_err(|e| format!("{}: {e}", target_path.display()))?;

        let normalized = normalize_path(target_path);
        let new_id = normalized.to_string_lossy().into_owned();
        let new_title = normalized
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&old_entry.title)
            .to_owned();
        let new_lang = SyntaxLanguage::from_path(&new_title);

        old_entry.editor.language.set(new_lang);
        old_entry.editor.mark_saved();
        old_entry
            .editor
            .set_diagnostics(analyze_buffer(&content, new_lang));

        let updated = BufferEntry {
            id: new_id.clone(),
            title: new_title.clone(),
            path: Some(normalized.clone()),
            language: new_lang,
            editor: old_entry.editor,
        };

        {
            let mut map = self.buffers.borrow_mut();
            if new_id != buffer_id {
                map.remove(buffer_id);
            }
            map.insert(new_id.clone(), updated);
        }

        if new_id != buffer_id {
            let mut dock = self.dock.borrow_mut();
            let pane = dock
                .all_pane_ids()
                .first()
                .copied()
                .unwrap_or(PaneId::FIRST);
            let _ = dock.close_tab(buffer_id);
            dock.add_tab(pane, DockTab::new(new_id.clone(), new_title));
            let _ = dock.set_active_tab(pane, &new_id);
        }
        if self.active_id.get_untracked().as_deref() == Some(buffer_id) {
            self.active_id.set(Some(new_id.clone()));
            self.tree_state.selected.set(Some(new_id));
        }

        if let Some(root) = self.root_dir.get_untracked() {
            if normalized.starts_with(&root) {
                self.refresh_folder();
            }
        } else {
            self.sync_open_files_tree();
        }
        self.sync_tabs();
        self.log(format!("Saved {}", normalized.display()));
        Ok(normalized)
    }

    fn write_buffer_to_path(&self, buf: &BufferEntry, path: &Path) -> SaveOutcome {
        let text = buf.editor.text();
        match atomic_write_file(path, &text) {
            Ok(()) => {
                buf.editor.mark_saved();
                self.sync_tabs();
                self.log(format!("Saved {}", path.display()));
                SaveOutcome::SavedDisk {
                    title: buf.title.clone(),
                    path: path.to_path_buf(),
                }
            }
            Err(err) => {
                let msg = format!("{}: {err}", path.display());
                self.log(format!("[error] Save failed: {msg}"));
                SaveOutcome::Error {
                    title: buf.title.clone(),
                    error: msg,
                }
            }
        }
    }

    /// Opens the native File Picker modal to open one or more real files from disk (or the
    /// current folder directly when nothing is explicitly selected).
    pub fn open_file_picker(&self) {
        let dir = self.active_dir_or_root();
        *self.dialog_purpose.borrow_mut() = FileDialogPurpose::OpenFiles;
        self.dialog_config.set(
            FileDialogConfig::new(FileSelectionMode::MultipleFiles)
                .title(t("dialog.open_file_title"))
                .allow_empty_dir_confirm(true)
                .initial_dir(dir),
        );
        self.dialog_open.set(true);
    }

    /// Opens the native Folder Picker modal to switch the workspace root directory.
    pub fn open_folder_picker(&self) {
        let dir = self.active_dir_or_root();
        *self.dialog_purpose.borrow_mut() = FileDialogPurpose::OpenFolder;
        self.dialog_config.set(
            FileDialogConfig::new(FileSelectionMode::SingleFolder)
                .title(t("dialog.open_folder_title"))
                .initial_dir(dir),
        );
        self.dialog_open.set(true);
    }

    /// Opens the native Save As modal for `buffer_id`.
    pub fn open_save_as_picker(&self, buffer_id: String, suggested_name: String) {
        let dir = self.active_dir_or_root();
        *self.dialog_purpose.borrow_mut() = FileDialogPurpose::SaveAs(buffer_id);
        self.dialog_config.set(
            FileDialogConfig::new(FileSelectionMode::SaveFile)
                .default_file_name(suggested_name)
                .title(t("dialog.save_as_title"))
                .initial_dir(dir),
        );
        self.dialog_open.set(true);
    }

    fn active_dir_or_root(&self) -> PathBuf {
        self.active_buffer()
            .and_then(|b| b.path)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|d| d.is_dir())
            .or_else(|| self.root_dir.get_untracked())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Handles the result emitted by the mounted `file_dialog` modal.
    pub fn handle_file_dialog_result(&self, result: FileDialogResult, ctx: &AppContext) {
        let purpose = self.dialog_purpose.borrow().clone();
        match (purpose, result) {
            (_, FileDialogResult::Cancelled) => {}
            (FileDialogPurpose::OpenFiles, FileDialogResult::Selected(paths)) => {
                if paths.len() == 1 && paths[0].is_dir() {
                    let dir = &paths[0];
                    match self.open_folder(dir) {
                        Ok(()) => {
                            if let Some(toasts) = ctx.toasts() {
                                let name =
                                    dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                                toasts.info(format!("{}: {name}", t("toast.folder_opened")));
                            }
                        }
                        Err(err) => {
                            if let Some(toasts) = ctx.toasts() {
                                toasts.danger(err);
                            }
                        }
                    }
                } else {
                    for p in paths {
                        if let Err(err) = self.open_path(&p)
                            && let Some(toasts) = ctx.toasts()
                        {
                            toasts.danger(format!("{}: {err}", t("toast.open_failed")));
                        }
                    }
                }
            }
            (FileDialogPurpose::OpenFolder, FileDialogResult::Selected(paths)) => {
                if let Some(dir) = paths.into_iter().next() {
                    match self.open_folder(&dir) {
                        Ok(()) => {
                            if let Some(toasts) = ctx.toasts() {
                                let name =
                                    dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                                toasts.info(format!("{}: {name}", t("toast.folder_opened")));
                            }
                        }
                        Err(err) => {
                            if let Some(toasts) = ctx.toasts() {
                                toasts.danger(err);
                            }
                        }
                    }
                }
            }
            (FileDialogPurpose::SaveAs(buf_id), FileDialogResult::Selected(paths)) => {
                if let Some(path) = paths.into_iter().next() {
                    match self.save_buffer_as(&buf_id, &path) {
                        Ok(saved) => {
                            if let Some(toasts) = ctx.toasts() {
                                let name =
                                    saved.file_name().and_then(|n| n.to_str()).unwrap_or("file");
                                toasts.success(format!("{}: {name}", t("toast.saved_disk")));
                            }
                        }
                        Err(err) => {
                            if let Some(toasts) = ctx.toasts() {
                                toasts.danger(format!("{}: {err}", t("toast.save_failed")));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Opens files or a folder dropped onto the window from the OS file manager.
    pub fn handle_dropped_paths(&self, paths: &[PathBuf], ctx: &AppContext) {
        if paths.len() == 1 && paths[0].is_dir() {
            if let Err(err) = self.open_folder(&paths[0])
                && let Some(toasts) = ctx.toasts()
            {
                toasts.danger(err);
            }
            return;
        }
        for path in paths {
            if path.is_file()
                && let Err(err) = self.open_path(path)
                && let Some(toasts) = ctx.toasts()
            {
                toasts.danger(format!("{}: {err}", t("toast.open_failed")));
            }
        }
    }

    /// Increases shared editor font size (`Ctrl+=` / `Ctrl++`).
    pub fn zoom_in(&self) {
        let next = (self.editor_font_size.get_untracked() + FONT_ZOOM_STEP)
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.editor_font_size.set(next);
    }

    /// Decreases shared editor font size (`Ctrl+-`).
    pub fn zoom_out(&self) {
        let next = (self.editor_font_size.get_untracked() - FONT_ZOOM_STEP)
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.editor_font_size.set(next);
    }

    /// Resets shared editor font size to default `13.5` px (`Ctrl+0`).
    pub fn zoom_reset(&self) {
        self.editor_font_size.set(DEFAULT_FONT_SIZE);
    }

    /// Detaches tab `id` into an independent floating OS utility window sharing live `CodeEditorState`!
    pub fn detach_tab_to_window(&self, id: &str, ctx: &AppContext) -> Option<WindowHandle> {
        let entry = self.buffers.borrow().get(id).cloned()?;
        let _detached = {
            let mut dock = self.dock.borrow_mut();
            dock.detach_tab(id)
        }?;
        let next_active = {
            let dock = self.dock.borrow();
            dock.all_pane_ids()
                .first()
                .and_then(|&pane| dock.active_tab_in(pane))
                .map(|t| t.id.clone())
        };
        self.detached_ids.borrow_mut().insert(id.to_owned());
        self.active_id.set(next_active.clone());
        self.sync_tabs();
        self.detached_count.update(|c| *c += 1);
        if next_active.is_none() {
            self.focus_explorer_if_idle();
        }
        self.log(format!(
            "Detached `{}` into floating OS window",
            entry.title
        ));

        let title = format!("{} — Iney Studio (Detached)", entry.title);
        let ed = entry.editor.clone();
        let minimap_sig = self.show_minimap;
        let auto_close_sig = self.auto_close_pairs;
        let font_sig = self.editor_font_size;
        let lang_label = entry.language.label();
        let display_sub = self.display_path(&entry.id);
        let ws_child = self.clone();
        let buf_for_save = entry.clone();
        let handle = ctx.open_utility_window(title, Size::new(760.0, 520.0), move |child_ctx| {
            let theme = child_ctx.theme();
            let cfg = CodeEditorConfig {
                minimap_visible: Some(minimap_sig),
                font_size_signal: Some(font_sig),
                auto_close_signal: Some(auto_close_sig),
                ..CodeEditorConfig::default()
            };
            let child_ctx_sc = child_ctx.clone();
            Shell::desktop()
                .with_subtitle(format!("{display_sub} · {lang_label}"))
                .with_shortcuts(move |key, mods| {
                    if !mods.ctrl || mods.alt {
                        return false;
                    }
                    match key {
                        Key::Character('=' | '+') => {
                            ws_child.zoom_in();
                            true
                        }
                        Key::Character('-' | '_') => {
                            ws_child.zoom_out();
                            true
                        }
                        Key::Character('0') => {
                            ws_child.zoom_reset();
                            true
                        }
                        Key::Character('s' | 'S') => {
                            if let Some(ref p) = buf_for_save.path {
                                match ws_child.write_buffer_to_path(&buf_for_save, p) {
                                    SaveOutcome::SavedDisk { title, .. } => {
                                        if let Some(toasts) = child_ctx_sc.toasts() {
                                            toasts.success(format!(
                                                "{}: {title}",
                                                t("toast.saved_disk")
                                            ));
                                        }
                                    }
                                    SaveOutcome::Error { error, .. } => {
                                        if let Some(toasts) = child_ctx_sc.toasts() {
                                            toasts.danger(format!(
                                                "{}: {error}",
                                                t("toast.save_failed")
                                            ));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            true
                        }
                        _ => false,
                    }
                })
                .with_footer(move |_fctx| {
                    let ed_st = ed.clone();
                    ui! {
                        col(w = 100%, bg = $surface)
                            hairline()
                            row(w = 100%, h = 25px, px = 12px, gap = 14px, align = center, justify = between)
                                text(
                                    @{
                                        let (ln, col) = ed_st.cursor_line_col.get();
                                        let curs = ed_st.cursor_count.get();
                                        if curs > 1 {
                                            format!("Ln {ln}, Col {col}  ({curs} cursors)")
                                        } else {
                                            format!("Ln {ln}, Col {col}")
                                        }
                                    },
                                    size = 11.5px, mono, trim, muted,
                                )
                                text(
                                    @format!("{:.1}px · Live Sync · {lang_label} · UTF-8", font_sig.get()),
                                    size = 11.5px, trim, color = $accent,
                                )
                    }
                })
                .wrap(child_ctx, code_editor(theme, &entry.editor, cfg))
        });
        Some(handle)
    }

    /// Searches across open buffers and/or all workspace files on disk according to
    /// `search_in_open_buffers` and `search_in_workspace` (deduplicating open files so unsaved
    /// edits win and closed tabs never produce phantom hits).
    pub fn search_workspace(&self, query: &str) -> Vec<SearchHit> {
        const MAX_TOTAL_HITS: usize = 250;
        const MAX_HITS_PER_FILE: usize = 25;

        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let in_open = self.search_in_open_buffers.get_untracked();
        let in_workspace = self.search_in_project.get_untracked();
        if !in_open && !in_workspace {
            return Vec::new();
        }

        let mut hits = Vec::new();
        let mut searched_paths: HashSet<PathBuf> = HashSet::new();

        if in_open {
            let mut open_ids = self.open_buffer_ids();
            open_ids.sort();
            for id in open_ids {
                if hits.len() >= MAX_TOTAL_HITS {
                    break;
                }
                let entry_opt = self.buffers.borrow().get(&id).cloned();
                if let Some(entry) = entry_opt {
                    if let Some(ref path) = entry.path {
                        searched_paths.insert(path.clone());
                    }
                    let title = self.display_path(&entry.id);
                    entry.editor.with_doc(|doc| {
                        for m in doc.find_all(q, false).into_iter().take(MAX_HITS_PER_FILE) {
                            if hits.len() >= MAX_TOTAL_HITS {
                                break;
                            }
                            let (line, col) = doc.byte_to_line_col(m.start);
                            let preview = doc.line_str(line).unwrap_or("").trim().to_owned();
                            hits.push(SearchHit {
                                buffer_id: entry.id.clone(),
                                buffer_title: title.clone(),
                                path: entry.path.clone(),
                                line,
                                col,
                                byte_offset: m.start,
                                preview,
                            });
                        }
                    });
                }
            }
        }

        if in_workspace
            && hits.len() < MAX_TOTAL_HITS
            && let Some(root) = self.root_dir.get_untracked()
        {
            let q_lower = q.to_lowercase();
            for path in walk_workspace_files(&root, 2000) {
                if hits.len() >= MAX_TOTAL_HITS {
                    break;
                }
                if searched_paths.contains(&path) {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Ok(content) = String::from_utf8(bytes) else {
                    continue;
                };
                let rel_title = display_rel_path(&root, &path);
                let buf_id = path.to_string_lossy().into_owned();
                let mut file_hits = 0_usize;
                let mut line_start_byte = 0_usize;
                for (line_idx, raw_line) in content.split('\n').enumerate() {
                    let line_clean = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                    let line_lower = line_clean.to_lowercase();
                    let mut search_from = 0_usize;
                    while search_from < line_lower.len()
                        && file_hits < MAX_HITS_PER_FILE
                        && hits.len() < MAX_TOTAL_HITS
                    {
                        let Some(rel_pos) = line_lower[search_from..].find(&q_lower) else {
                            break;
                        };
                        let match_lower_byte = search_from + rel_pos;
                        let col_chars = line_lower[..match_lower_byte].chars().count();
                        let orig_col_byte = line_clean
                            .char_indices()
                            .nth(col_chars)
                            .map_or(line_clean.len(), |(b, _)| b);
                        hits.push(SearchHit {
                            buffer_id: buf_id.clone(),
                            buffer_title: rel_title.clone(),
                            path: Some(path.clone()),
                            line: line_idx,
                            col: col_chars,
                            byte_offset: line_start_byte + orig_col_byte,
                            preview: line_clean.trim().to_owned(),
                        });
                        file_hits += 1;
                        search_from = match_lower_byte + q_lower.len().max(1);
                    }
                    line_start_byte += raw_line.len() + 1;
                    if file_hits >= MAX_HITS_PER_FILE || hits.len() >= MAX_TOTAL_HITS {
                        break;
                    }
                }
            }
        }
        hits
    }

    /// Opens the inline Find bar (optionally with Replace row) and focuses its input immediately.
    pub fn open_find(&self, with_replace: bool) {
        self.find_open.set(true);
        self.replace_open.set(with_replace);
        self.find_focus.focus();
        let q = self.find_query.get_untracked();
        if !q.is_empty()
            && let Some(buf) = self.active_buffer()
        {
            buf.editor
                .update_search(q, self.find_case_sensitive.get_untracked());
        }
    }

    pub fn close_find(&self) {
        self.find_open.set(false);
        self.replace_open.set(false);
        for entry in self.buffers.borrow().values() {
            if !entry.editor.search_query.with_untracked(String::is_empty) {
                entry.editor.update_search("", false);
            }
        }
        if let Some(buf) = self.active_buffer() {
            buf.editor.focus.focus();
        }
    }

    pub fn log(&self, msg: impl Into<String>) {
        let entry = msg.into();
        self.output_log.update(|logs| {
            logs.push(entry);
            if logs.len() > 120 {
                logs.remove(0);
            }
        });
    }

    /// Rebuilds the reactive `tabs` signal from `DockTree` + current dirty/error states.
    pub fn sync_tabs(&self) {
        let dock_tabs: Vec<DockTab> = {
            let dock = self.dock.borrow();
            dock.all_pane_ids()
                .first()
                .map(|&pane| dock.tabs_in(pane).to_vec())
                .unwrap_or_default()
        };
        let buffers = self.buffers.borrow();
        let items: Vec<TabItem> = dock_tabs
            .into_iter()
            .filter_map(|dt| {
                let buf = buffers.get(&dt.id)?;
                let errs = buf.editor.error_count.get_untracked();
                let badge = (errs > 0).then(|| format!("{errs}"));
                Some(
                    TabItem::new(buf.id.clone(), buf.title.clone())
                        .with_vector_icon(vector_icon_for_lang(buf.language))
                        .with_dirty(buf.editor.dirty.get_untracked())
                        .with_badge(badge),
                )
            })
            .collect();
        batch(|| {
            self.tabs.set(items);
            self.tabs_revision.update(|v| *v = v.wrapping_add(1));
        });
    }
}
