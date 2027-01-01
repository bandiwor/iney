//! Multi-buffer IDE workspace controller backed by real filesystem I/O, `DockTree`,
//! `TreeViewState`, native `FileDialog`, and per-buffer `CodeEditorState` instances
//! (shared live across detached OS windows!).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use iney::prelude::*;
use iney::runtime::{CancelHandle, spawn_blocking, spawn_local};

use crate::fs_io::{
    atomic_write_file, create_empty_file, create_subdirectory, delete_entry, display_rel_path,
    duplicate_file, normalize_path, read_text_file, rename_entry, scan_workspace_tree,
    vector_icon_for_lang, walk_workspace_files,
};
use crate::lsp_bridge::{LspBridgeState, merge_local_and_lsp_diagnostics};
use crate::plugins::PluginRegistry;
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
    pub scope: ScopeId,
    pub(crate) lsp_key: Rc<RefCell<(String, Option<PathBuf>)>>,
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
    InstallPlugin,
}

/// Toast severity emitted by workspace-level LSP and Vim actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Danger,
}

/// Active modal prompt kind triggered from Explorer, LSP Rename, or unsaved buffer close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePromptKind {
    Rename(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Delete(PathBuf),
    RenameSymbol {
        path: PathBuf,
        line: usize,
        col_utf16: usize,
        old_name: String,
    },
    ConfirmDiscardChanges {
        buffer_id: String,
        title: String,
        close_window_if_empty: bool,
    },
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
    Extensions,
    PluginPanel,
}

/// Active bottom panel tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Problems,
    Output,
    Terminal,
    Metrics,
}

/// Focused top-level IDE region tracked for `Ctrl+Arrow` / `Ctrl+w h/j/k/l` window switching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspacePane {
    Sidebar,
    #[default]
    Editor,
    Bottom,
}

pub(crate) type ToastHook = Rc<dyn Fn(ToastLevel, String)>;

/// Shared inner state owned behind a single 8-byte `Rc` in [`Workspace`].
pub struct WorkspaceInner {
    /// Root reactive scope captured at workspace creation so dynamically opened buffers
    /// (triggered from transient `VirtualList` rows or `dynamic_view` scopes) are never
    /// prematurely disposed when a tree row or empty state unmounts.
    pub owner_scope: ScopeId,
    pub root_dir: Signal<Option<PathBuf>>,
    pub buffers: RefCell<HashMap<String, BufferEntry>>,
    pub pending_dispose_scopes: RefCell<Vec<ScopeId>>,
    pub detached_ids: RefCell<HashSet<String>>,
    pub pinned_ids: RefCell<HashSet<String>>,
    pub dock: RefCell<DockTree>,
    pub tabs: Signal<Vec<TabItem>>,
    pub active_id: Signal<Option<String>>,
    pub tree_roots: Signal<Vec<TreeNode>>,
    pub tree_state: TreeViewState,
    pub tree_focus: FocusHandle,
    pub sidebar_focus: FocusHandle,
    pub bottom_focus: FocusHandle,
    pub active_pane: Signal<WorkspacePane>,
    pub sidebar_mode: Signal<SidebarMode>,
    pub active_plugin_panel: Signal<Option<(String, String)>>,
    pub sidebar_open: Signal<bool>,
    pub sidebar_width: Signal<f32>,
    pub bottom_open: Signal<bool>,
    pub bottom_tab: Signal<BottomTab>,
    pub bottom_height: Signal<f32>,
    pub terminal: TerminalManager,
    pub show_minimap: Signal<bool>,
    pub auto_close_pairs: Signal<bool>,
    pub vim_mode: Signal<bool>,
    pub format_on_save: Signal<bool>,
    pub tab_spaces: Signal<usize>,
    pub accent_hue: Signal<f32>,
    pub editor_font_size: Signal<f32>,
    pub plugins: PluginRegistry,
    pub ext_plugins: PluginManager,
    pub lsp: LspBridgeState,
    pub context_menu: ContextMenuState,
    pub settings_open: Signal<bool>,
    pub settings_query: Signal<String>,
    pub settings_focus: FocusHandle,
    pub prompt_open: Signal<bool>,
    pub prompt_kind: Signal<Option<FilePromptKind>>,
    pub prompt_input: Signal<String>,
    pub prompt_error: Signal<Option<String>>,
    pub prompt_focus: FocusHandle,
    pub prompt_confirm_focus: FocusHandle,
    pub(crate) toast_hook: RefCell<Option<ToastHook>>,
    pub db: RefCell<Option<Database>>,
    pub db_revision: Signal<u64>,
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
    pub palette_query: Signal<String>,
    pub dialog_open: Signal<bool>,
    pub dialog_config: Signal<FileDialogConfig>,
    pub dialog_purpose: RefCell<FileDialogPurpose>,
    pub output_log: Signal<Vec<String>>,
    pub next_scratch_num: Signal<usize>,
    pub detached_count: Signal<usize>,
    /// Bumps whenever any buffer's dirty/diagnostic/open state changes so tab badges refresh cleanly.
    pub tabs_revision: Signal<u64>,
}

impl Drop for WorkspaceInner {
    fn drop(&mut self) {
        self.ext_plugins.lsp.shutdown_all();
    }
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
        Self::new_with_plugin_dir(initial_dir, initial_files, None)
    }

    /// Initializes a workspace with an explicit writable `user_plugins_dir`.
    pub fn new_with_plugin_dir(
        initial_dir: Option<PathBuf>,
        initial_files: Vec<PathBuf>,
        user_plugins_dir: Option<PathBuf>,
    ) -> Self {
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

        let auto_close_pairs = create_signal(true);
        let plugins = PluginRegistry::with_defaults(auto_close_pairs);
        let bundled_dir = resolve_bundled_plugins_dir();
        let ext_plugins = PluginManager::new(user_plugins_dir, bundled_dir);
        ext_plugins.lsp.set_workspace_root(resolved_root.clone());

        let ws = Self(Rc::new(WorkspaceInner {
            owner_scope,
            root_dir: create_signal(resolved_root),
            buffers: RefCell::new(HashMap::new()),
            pending_dispose_scopes: RefCell::new(Vec::new()),
            detached_ids: RefCell::new(HashSet::new()),
            pinned_ids: RefCell::new(HashSet::new()),
            dock: RefCell::new(dock),
            tabs: create_signal(Vec::new()),
            active_id: create_signal(None),
            tree_roots: create_signal(Vec::new()),
            tree_state: TreeViewState::new(),
            tree_focus: FocusHandle::new(),
            sidebar_focus: FocusHandle::new(),
            bottom_focus: FocusHandle::new(),
            active_pane: create_signal(WorkspacePane::Editor),
            sidebar_mode: create_signal(SidebarMode::Explorer),
            active_plugin_panel: create_signal(None),
            sidebar_open: create_signal(true),
            sidebar_width: create_signal(256.0),
            bottom_open: create_signal(false),
            bottom_tab: create_signal(BottomTab::Problems),
            bottom_height: create_signal(210.0),
            terminal: TerminalManager::new(owner_scope),
            show_minimap: create_signal(true),
            auto_close_pairs,
            vim_mode: create_signal(false),
            format_on_save: create_signal(false),
            tab_spaces: create_signal(4_usize),
            accent_hue: create_signal(255.0_f32),
            editor_font_size: create_signal(DEFAULT_FONT_SIZE),
            plugins,
            ext_plugins,
            lsp: LspBridgeState::new(),
            context_menu: ContextMenuState::new(),
            settings_open: create_signal(false),
            settings_query: create_signal(String::new()),
            settings_focus: FocusHandle::new(),
            prompt_open: create_signal(false),
            prompt_kind: create_signal(None),
            prompt_input: create_signal(String::new()),
            prompt_error: create_signal(None),
            prompt_focus: FocusHandle::new(),
            prompt_confirm_focus: FocusHandle::new(),
            toast_hook: RefCell::new(None),
            db: RefCell::new(None),
            db_revision: create_signal(0_u64),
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
            palette_query: create_signal(String::new()),
            dialog_open: create_signal(false),
            dialog_config: create_signal(initial_dialog_cfg),
            dialog_purpose: RefCell::new(FileDialogPurpose::OpenFiles),
            output_log: create_signal(vec![ready_msg]),
            next_scratch_num: create_signal(1),
            detached_count: create_signal(0),
            tabs_revision: create_signal(1),
        }));

        ws.install_lsp_watchers();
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
        self.lsp_on_workspace_root_changed(Some(normalized.clone()));
        self.record_recent_project(&normalized);
        self.refresh_folder();
        self.focus_explorer_if_idle();
        self.log(format!("Opened folder {}", normalized.display()));
        Ok(())
    }

    /// Attaches the workspace SQLite [`Database`] handle (persisting recent projects & pinned tabs).
    pub fn attach_database(&self, db: Database) {
        *self.db.borrow_mut() = Some(db);
        if let Some(root) = self.root_dir.get_untracked() {
            self.record_recent_project(&root);
        }
        self.db_revision.update(|r| *r = r.wrapping_add(1));
    }

    fn record_recent_project(&self, dir: &Path) {
        let Some(db) = self.db.borrow().clone() else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_i64, |d| d.as_secs() as i64);
        let path_str = dir.display().to_string();
        let _ = db.insert(
            &InsertQuery::into("recent_projects")
                .or_replace()
                .set("path", path_str)
                .set("opened_at", now),
        );
        self.db_revision.update(|r| *r = r.wrapping_add(1));
    }

    /// Returns how many distinct recent project folders are persisted in SQLite.
    #[must_use]
    pub fn recent_projects_count(&self) -> usize {
        let _ = self.db_revision.get();
        let Some(db) = self.db.borrow().clone() else {
            return 0;
        };
        db.query_one::<(usize,)>("SELECT COUNT(*) FROM recent_projects", &[])
            .map_or(0, |r| r.0)
    }

    /// Returns how many tabs are currently pinned.
    #[must_use]
    pub fn pinned_count(&self) -> usize {
        let _ = self.tabs_revision.get();
        self.pinned_ids.borrow().len()
    }

    /// Opens the IDE Settings dialog and focuses its search input immediately.
    pub fn open_settings(&self) {
        self.context_menu.close();
        self.settings_open.set(true);
        self.settings_focus.focus();
    }

    /// Closes the IDE Settings dialog.
    pub fn close_settings(&self) {
        self.settings_open.set(false);
    }

    /// Opens the Extensions Manager sidebar tab (`Ctrl+Shift+X`).
    pub fn open_extensions(&self) {
        self.settings_open.set(false);
        self.sidebar_mode.set(SidebarMode::Extensions);
        self.sidebar_open.set(true);
    }

    /// Opens a runtime plugin's custom `.iney` sidebar panel in the left sidebar.
    pub fn open_plugin_panel(&self, plugin_id: &str, panel_id: &str) {
        self.active_plugin_panel
            .set(Some((plugin_id.to_owned(), panel_id.to_owned())));
        self.sidebar_mode.set(SidebarMode::PluginPanel);
        self.sidebar_open.set(true);
    }

    /// Attaches live `Theme`, `I18n`, toast feedback, and widget action dispatching to
    /// [`Self::ext_plugins`], then scans and activates enabled runtime plugins.
    pub fn attach_runtime_plugins(&self, ctx: &AppContext) {
        let ctx_toast = ctx.clone();
        *self.toast_hook.borrow_mut() = Some(Rc::new(move |level, msg| {
            if let Some(toasts) = ctx_toast.toasts() {
                match level {
                    ToastLevel::Info => toasts.info(msg),
                    ToastLevel::Success => toasts.success(msg),
                    ToastLevel::Danger => toasts.danger(msg),
                }
            }
        }));
        self.ext_plugins
            .attach_host(ctx.theme(), ctx.i18n().cloned());
        let ws_act = self.clone();
        let ctx_act = ctx.clone();
        self.ext_plugins
            .set_widget_action_hook(move |plugin_id, action, arg| {
                ws_act.invoke_plugin_action(plugin_id, action, arg, &ctx_act);
            });
        self.ext_plugins.reload_all();
        self.lsp_sync_all_open_buffers();
    }

    /// Emits a UI toast notification if an [`AppContext`] toast host is attached.
    pub(crate) fn notify_toast(&self, level: ToastLevel, msg: impl Into<String>) {
        let cb = self.toast_hook.borrow().clone();
        if let Some(cb) = cb {
            cb(level, msg.into());
        }
    }

    /// Builds a read-only [`ScriptContext`] snapshot for sandboxed Rhai plugin hooks.
    #[must_use]
    pub fn build_script_context(&self, target_path: Option<&Path>) -> ScriptContext {
        let active = self.active_buffer();
        ScriptContext {
            plugin_id: String::new(),
            workspace_root: self
                .root_dir
                .get_untracked()
                .map(|p| p.display().to_string()),
            active_file: active
                .as_ref()
                .and_then(|b| b.path.as_ref())
                .map(|p| p.display().to_string()),
            active_text: active.as_ref().map(|b| b.editor.text()),
            active_selection: active
                .as_ref()
                .map(|b| b.editor.selected_text())
                .filter(|s| !s.is_empty()),
            target_path: target_path.map(|p| p.display().to_string()),
            settings: std::collections::BTreeMap::new(),
            state: std::collections::BTreeMap::new(),
        }
    }

    /// Applies side-effects (`toasts`, `logs`, editor edits, jump-to-file) emitted by a Rhai hook
    /// without requiring an explicit [`AppContext`] (routing toasts through [`Self::notify_toast`]).
    pub fn apply_script_effects_headless(&self, effects: ScriptEffects) {
        for msg in effects.logs {
            self.log(format!("[plugin] {msg}"));
        }
        for toast in effects.toasts {
            match toast {
                ScriptToast::Info(m) | ScriptToast::Warning(m) => {
                    self.notify_toast(ToastLevel::Info, m);
                }
                ScriptToast::Danger(m) => self.notify_toast(ToastLevel::Danger, m),
            }
        }
        if let Some(new_text) = effects.replace_editor_text
            && let Some(buf) = self.active_buffer()
        {
            let lang = buf.editor.language.get_untracked();
            buf.editor.set_text(new_text, lang);
        }
        if let Some(insert) = effects.insert_editor_text
            && let Some(buf) = self.active_buffer()
        {
            buf.editor.insert_text(&insert);
        }
        if let Some((path_str, line_opt)) = effects.open_path {
            let p = PathBuf::from(&path_str);
            if p.is_file()
                && self.open_path(&p).is_ok()
                && let Some(line1) = line_opt
                && let Some(buf) = self.active_buffer()
            {
                buf.editor.jump_to_line(line1.saturating_sub(1));
            }
        }
    }

    /// Applies side-effects (`toasts`, `logs`, editor edits, jump-to-file) emitted by a Rhai hook.
    pub fn apply_script_effects(&self, effects: ScriptEffects, ctx: &AppContext) {
        for msg in effects.logs {
            self.log(format!("[plugin] {msg}"));
        }
        if let Some(toasts) = ctx.toasts() {
            for toast in effects.toasts {
                match toast {
                    ScriptToast::Info(m) => toasts.info(m),
                    ScriptToast::Warning(m) => toasts.warning(m),
                    ScriptToast::Danger(m) => toasts.danger(m),
                }
            }
        }
        if let Some(new_text) = effects.replace_editor_text
            && let Some(buf) = self.active_buffer()
        {
            let lang = buf.editor.language.get_untracked();
            buf.editor.set_text(new_text, lang);
        }
        if let Some(insert) = effects.insert_editor_text
            && let Some(buf) = self.active_buffer()
        {
            buf.editor.insert_text(&insert);
        }
        if let Some((path_str, line_opt)) = effects.open_path {
            let p = PathBuf::from(&path_str);
            if p.is_file()
                && self.open_path(&p).is_ok()
                && let Some(line1) = line_opt
                && let Some(buf) = self.active_buffer()
            {
                buf.editor.jump_to_line(line1.saturating_sub(1));
            }
        }
    }

    /// Invokes a runtime plugin's Rhai command / context-menu handler and applies its effects.
    pub fn invoke_plugin_command(
        &self,
        plugin_id: &str,
        handler: &str,
        target_path: Option<&Path>,
        ctx: &AppContext,
    ) {
        let sctx = self.build_script_context(target_path);
        match self.ext_plugins.invoke_command(plugin_id, handler, sctx) {
            Ok(eff) => self.apply_script_effects(eff, ctx),
            Err(err) => {
                self.log(format!("[plugin:{plugin_id}] {err}"));
                if let Some(toasts) = ctx.toasts() {
                    toasts.danger(err);
                }
            }
        }
    }

    /// Invokes a runtime `.iney` `@click` action on `plugin_id` and applies its effects.
    pub fn invoke_plugin_action(&self, plugin_id: &str, action: &str, arg: &str, ctx: &AppContext) {
        let sctx = self.build_script_context(None);
        match self.ext_plugins.invoke_action(plugin_id, action, arg, sctx) {
            Ok(eff) => self.apply_script_effects(eff, ctx),
            Err(err) => {
                self.log(format!("[plugin:{plugin_id}] {err}"));
                if let Some(toasts) = ctx.toasts() {
                    toasts.danger(err);
                }
            }
        }
    }

    /// Opens the inline modal prompt (Explorer actions, LSP Symbol Rename, or Unsaved Discard).
    pub fn open_prompt(&self, kind: FilePromptKind, initial_value: &str) {
        self.context_menu.close();
        let is_confirm_only = matches!(
            kind,
            FilePromptKind::Delete(_) | FilePromptKind::ConfirmDiscardChanges { .. }
        );
        batch(|| {
            self.prompt_kind.set(Some(kind));
            self.prompt_input.set(initial_value.to_owned());
            self.prompt_error.set(None);
            self.prompt_open.set(true);
        });
        if is_confirm_only {
            self.prompt_confirm_focus.focus();
        } else {
            self.prompt_focus.focus();
        }
    }

    /// Closes the active modal prompt without applying changes and restores editor focus.
    pub fn close_prompt(&self) {
        batch(|| {
            self.prompt_open.set(false);
            self.prompt_kind.set(None);
            self.prompt_error.set(None);
        });
        if self.active_pane.get_untracked() == WorkspacePane::Editor {
            self.focus_editor();
        }
    }

    /// Executes the active modal prompt (`Rename`, `NewFile`, `NewFolder`, `Delete`,
    /// `RenameSymbol`, `ConfirmDiscardChanges`).
    pub fn submit_prompt(&self, ctx: &AppContext) -> bool {
        let Some(kind) = self.prompt_kind.get_untracked() else {
            self.close_prompt();
            return false;
        };
        let input = self.prompt_input.get_untracked();
        let res = match kind {
            FilePromptKind::Rename(path) => self.rename_disk_entry(&path, &input).map(|new_p| {
                let name = new_p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                format!("{}: {name}", t("toast.renamed"))
            }),
            FilePromptKind::NewFile(dir) => self.create_file_in_dir(&dir, &input).map(|new_p| {
                let name = new_p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                format!("{}: {name}", t("toast.created"))
            }),
            FilePromptKind::NewFolder(dir) => {
                self.create_folder_in_dir(&dir, &input).map(|new_p| {
                    let name = new_p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    format!("{}: {name}", t("toast.created"))
                })
            }
            FilePromptKind::Delete(path) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_owned();
                self.delete_disk_entry(&path)
                    .map(|()| format!("{}: {name}", t("toast.deleted")))
            }
            FilePromptKind::RenameSymbol {
                path,
                line,
                col_utf16,
                ..
            } => self
                .execute_lsp_rename(&path, line, col_utf16, &input)
                .map(|()| String::new()),
            FilePromptKind::ConfirmDiscardChanges {
                buffer_id,
                close_window_if_empty,
                ..
            } => {
                self.close_tab(&buffer_id);
                if close_window_if_empty && self.active_id.get_untracked().is_none() {
                    ctx.close_self();
                }
                Ok(String::new())
            }
        };
        match res {
            Ok(msg) => {
                self.close_prompt();
                if !msg.is_empty()
                    && let Some(toasts) = ctx.toasts()
                {
                    toasts.success(msg);
                }
                true
            }
            Err(err) => {
                self.prompt_error.set(Some(err));
                false
            }
        }
    }

    /// Requests closing tab `id`: closes immediately when unmodified, or opens the
    /// `ConfirmDiscardChanges` modal (with Discard / Yes focused by default) when dirty.
    pub fn request_close_tab(&self, id: &str, close_window_if_empty: bool) -> bool {
        let dirty_title = self
            .buffers
            .borrow()
            .get(id)
            .filter(|b| b.editor.dirty.get_untracked())
            .map(|b| b.title.clone());
        if let Some(title) = dirty_title {
            self.open_prompt(
                FilePromptKind::ConfirmDiscardChanges {
                    buffer_id: id.to_owned(),
                    title,
                    close_window_if_empty,
                },
                "",
            );
            return false;
        }
        self.close_tab(id);
        true
    }

    /// Toggles pinned status of tab `id` (pinned tabs move to the left and cannot be closed by
    /// bulk close actions) and persists the state in SQLite when available.
    pub fn toggle_pin_tab(&self, id: &str) -> bool {
        let now_pinned = {
            let mut pinned = self.pinned_ids.borrow_mut();
            if pinned.remove(id) {
                false
            } else {
                pinned.insert(id.to_owned());
                true
            }
        };
        if let Some(db) = self.db.borrow().clone() {
            let ws_key = self
                .root_dir
                .get_untracked()
                .map_or_else(|| String::from("__default__"), |p| p.display().to_string());
            if now_pinned {
                let _ = db.insert(
                    &InsertQuery::into("pinned_tabs")
                        .or_replace()
                        .set("workspace", ws_key)
                        .set("tab_id", id),
                );
            } else {
                let _ = db.delete(
                    &DeleteQuery::from("pinned_tabs")
                        .where_eq("workspace", ws_key)
                        .where_eq("tab_id", id),
                );
            }
            self.db_revision.update(|r| *r = r.wrapping_add(1));
        }
        self.sync_tabs();
        now_pinned
    }

    #[must_use]
    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned_ids.borrow().contains(id)
    }

    /// Closes every unpinned docked tab except `keep_id`.
    pub fn close_other_tabs(&self, keep_id: &str) {
        let to_close: Vec<String> = self.tabs.with_untracked(|tabs| {
            tabs.iter()
                .filter(|tab| tab.id != keep_id && !tab.pinned)
                .map(|tab| tab.id.clone())
                .collect()
        });
        for id in to_close {
            self.close_tab(&id);
        }
    }

    /// Closes every unpinned docked tab positioned to the right of `anchor_id`.
    pub fn close_tabs_to_right(&self, anchor_id: &str) {
        let to_close: Vec<String> = self.tabs.with_untracked(|tabs| {
            let Some(pos) = tabs.iter().position(|tab| tab.id == anchor_id) else {
                return Vec::new();
            };
            tabs[pos + 1..]
                .iter()
                .filter(|tab| !tab.pinned)
                .map(|tab| tab.id.clone())
                .collect()
        });
        for id in to_close {
            self.close_tab(&id);
        }
    }

    /// Closes all unpinned docked tabs while keeping pinned tabs open.
    pub fn close_unpinned_tabs(&self) {
        let to_close: Vec<String> = self.tabs.with_untracked(|tabs| {
            tabs.iter()
                .filter(|tab| !tab.pinned)
                .map(|tab| tab.id.clone())
                .collect()
        });
        for id in to_close {
            self.close_tab(&id);
        }
    }

    /// Closes every docked tab (including pinned tabs).
    pub fn close_all_tabs(&self) {
        self.pinned_ids.borrow_mut().clear();
        let to_close: Vec<String> = self
            .tabs
            .with_untracked(|tabs| tabs.iter().map(|tab| tab.id.clone()).collect());
        for id in to_close {
            self.close_tab(&id);
        }
    }

    /// Renames a file or folder on disk and updates affected open buffers, tabs, and Explorer tree.
    pub fn rename_disk_entry(&self, old_path: &Path, new_name: &str) -> Result<PathBuf, String> {
        let old_norm = normalize_path(old_path);
        let new_path = rename_entry(&old_norm, new_name)?;
        let old_id = old_norm.to_string_lossy().into_owned();
        let new_id = new_path.to_string_lossy().into_owned();

        // Update matching single-file buffer if open (drop RefMut before re-inserting!).
        let removed_entry = self.buffers.borrow_mut().remove(&old_id);
        if let Some(mut entry) = removed_entry {
            let new_title = new_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&entry.title)
                .to_owned();
            let new_lang = SyntaxLanguage::from_path(&new_title);
            entry.id.clone_from(&new_id);
            entry.title.clone_from(&new_title);
            entry.path = Some(new_path.clone());
            entry.language = new_lang;
            entry.editor.language.set(new_lang);
            self.buffers.borrow_mut().insert(new_id.clone(), entry);

            let was_pinned = self.pinned_ids.borrow_mut().remove(&old_id);
            if was_pinned {
                self.pinned_ids.borrow_mut().insert(new_id.clone());
            }

            {
                let mut dock = self.dock.borrow_mut();
                let pane = dock
                    .all_pane_ids()
                    .first()
                    .copied()
                    .unwrap_or(PaneId::FIRST);
                if dock.close_tab(&old_id) {
                    dock.add_tab(pane, DockTab::new(new_id.clone(), new_title));
                }
            }
            if self.active_id.get_untracked().as_deref() == Some(old_id.as_str()) {
                self.active_id.set(Some(new_id.clone()));
            }
        }

        if self.root_dir.get_untracked().as_deref() == Some(old_norm.as_path()) {
            self.root_dir.set(Some(new_path.clone()));
        }
        self.refresh_folder();
        self.sync_tabs();
        self.log(format!(
            "Renamed {} -> {}",
            old_norm.display(),
            new_path.display()
        ));
        Ok(new_path)
    }

    /// Duplicates `src` on disk, refreshes Explorer, and opens the new copy in the editor.
    pub fn duplicate_disk_file(&self, src: &Path) -> Result<PathBuf, String> {
        let copied = duplicate_file(src)?;
        self.refresh_folder();
        let _ = self.open_path(&copied);
        self.log(format!(
            "Duplicated {} -> {}",
            src.display(),
            copied.display()
        ));
        Ok(copied)
    }

    /// Permanently deletes `target` (file or folder) from disk and closes any affected open tabs.
    pub fn delete_disk_entry(&self, target: &Path) -> Result<(), String> {
        let norm = normalize_path(target);
        delete_entry(&norm)?;
        let affected_ids: Vec<String> = self
            .buffers
            .borrow()
            .values()
            .filter(|b| {
                b.path
                    .as_deref()
                    .is_some_and(|p| p == norm.as_path() || p.starts_with(&norm))
            })
            .map(|b| b.id.clone())
            .collect();
        for id in affected_ids {
            self.pinned_ids.borrow_mut().remove(&id);
            self.close_tab(&id);
        }
        self.refresh_folder();
        self.log(format!("Deleted {}", norm.display()));
        Ok(())
    }

    /// Creates a new file inside `dir`, refreshes Explorer, expands `dir`, and opens the file.
    pub fn create_file_in_dir(&self, dir: &Path, name: &str) -> Result<PathBuf, String> {
        let created = create_empty_file(dir, name)?;
        self.tree_state
            .set_expanded(&format!("dir:{}", dir.display()), true);
        self.refresh_folder();
        let _ = self.open_path(&created);
        self.log(format!("Created file {}", created.display()));
        Ok(created)
    }

    /// Creates a new subdirectory inside `dir`, refreshes Explorer, and expands both parent & child.
    pub fn create_folder_in_dir(&self, dir: &Path, name: &str) -> Result<PathBuf, String> {
        let created = create_subdirectory(dir, name)?;
        self.tree_state
            .set_expanded(&format!("dir:{}", dir.display()), true);
        self.tree_state
            .set_expanded(&format!("dir:{}", created.display()), true);
        self.refresh_folder();
        self.log(format!("Created folder {}", created.display()));
        Ok(created)
    }

    /// Opens the Explorer sidebar, expands ancestor folders of `path`, and highlights it in the tree.
    pub fn reveal_in_explorer(&self, path: &Path) {
        let norm = normalize_path(path);
        self.sidebar_mode.set(SidebarMode::Explorer);
        self.sidebar_open.set(true);
        let mut cur = norm.parent();
        while let Some(ancestor) = cur {
            self.tree_state
                .set_expanded(&format!("dir:{}", ancestor.display()), true);
            if self
                .root_dir
                .get_untracked()
                .as_deref()
                .is_some_and(|root| root == ancestor)
            {
                break;
            }
            cur = ancestor.parent();
        }
        let target_id = if norm.is_dir() {
            format!("dir:{}", norm.display())
        } else {
            norm.to_string_lossy().into_owned()
        };
        self.tree_state.selected.set(Some(target_id));
        self.tree_focus.focus();
    }

    /// Opens `dir` as a complete independent IDE workspace inside a new native OS window.
    pub fn open_folder_in_new_window(&self, dir: &Path, ctx: &AppContext) -> WindowHandle {
        let norm = normalize_path(dir);
        let title_name = norm
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Workspace")
            .to_owned();
        let title = format!("{title_name} — Iney Studio");
        let db_opt = self.db.borrow().clone();
        self.log(format!("Opened {} in new OS window", norm.display()));
        ctx.open_window(
            WindowConfig {
                title,
                app_id: ctx.app_id().to_owned(),
                size: Size::new(1220.0, 780.0),
                min_size: Some(Size::new(760.0, 500.0)),
                kind: WindowKind::Normal,
                parent: None,
                ..WindowConfig::default()
            },
            move |child_ctx| {
                let child_ws = Workspace::new(Some(norm), Vec::new());
                if let Some(db) = db_opt {
                    child_ws.attach_database(db);
                }
                provide_context(child_ws);
                Shell::desktop()
                    .with_titlebar_center(crate::views::build_titlebar_center)
                    .with_titlebar_right(crate::views::build_titlebar_right)
                    .with_footer(crate::views::build_status_bar)
                    .wrap(child_ctx, crate::views::build_ide_workspace(child_ctx))
            },
        )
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
    ///
    /// Buffer diagnostics execute asynchronously off the UI thread (`spawn_blocking`) with
    /// monotonic revision tracking so fast edits cancel/discard stale analysis results without
    /// stalling the 60+ FPS UI thread on multi-megabyte files.
    pub fn register_buffer(
        &self,
        id: &str,
        title: &str,
        path: Option<PathBuf>,
        content: &str,
    ) -> BufferEntry {
        // Allocate each buffer in its own child scope under `self.owner_scope` so closing a tab
        // reclaims all 20+ buffer signals, watchers, and pending diagnostic tasks (`0` leaks!).
        let (_buf_scope, entry) = with_scope(self.owner_scope, || {
            iney::reactive::create_scope(|buf_scope| {
                let lang = SyntaxLanguage::from_path(title);
                let editor = CodeEditorState::new(content, lang);
                editor.vim_enabled.set(self.vim_mode.get_untracked());

                {
                    let ws_vim_sync = self.vim_mode;
                    let ed_vim_sync = editor.clone();
                    watch(
                        move || ws_vim_sync.get(),
                        move |enabled| {
                            ed_vim_sync.vim_enabled.set(enabled);
                            if enabled {
                                ed_vim_sync.set_vim_mode(VimMode::Normal);
                            }
                        },
                    );
                }
                {
                    let ws_vim_act = self.clone();
                    let ed_vim_act = editor.clone();
                    editor.set_vim_action_handler(move |action| match action {
                        VimHostAction::OpenCommandLine => ws_vim_act.open_vim_command_palette(),
                        VimHostAction::OpenPalette => {
                            ws_vim_act.palette_query.set(String::new());
                            ws_vim_act.palette_open.set(true);
                        }
                        VimHostAction::OpenSearch => ws_vim_act.open_find(false),
                        VimHostAction::OpenWorkspaceSearch => {
                            ws_vim_act.sidebar_mode.set(SidebarMode::Search);
                            ws_vim_act.focus_sidebar();
                        }
                        VimHostAction::SearchNext(fwd) => {
                            if fwd {
                                ed_vim_act.next_match();
                            } else {
                                ed_vim_act.prev_match();
                            }
                        }
                        VimHostAction::FocusDirection(dir) => ws_vim_act.focus_pane_direction(dir),
                        VimHostAction::NextTab => ws_vim_act.switch_tab_relative(1),
                        VimHostAction::PrevTab => ws_vim_act.switch_tab_relative(-1),
                        VimHostAction::CloseBuffer => {
                            if let Some(id) = ws_vim_act.active_id.get_untracked() {
                                let _ = ws_vim_act.request_close_tab(&id, false);
                            }
                        }
                        VimHostAction::SaveBuffer => ws_vim_act.save_active_with_feedback(),
                        VimHostAction::FocusExplorer => {
                            ws_vim_act.sidebar_mode.set(SidebarMode::Explorer);
                            ws_vim_act.focus_sidebar();
                        }
                        VimHostAction::ShowDiagnostics => {
                            ws_vim_act.bottom_tab.set(BottomTab::Problems);
                            ws_vim_act.focus_bottom();
                        }
                        VimHostAction::Hover => ws_vim_act.trigger_lsp_hover(),
                        VimHostAction::GotoDefinition => ws_vim_act.trigger_lsp_definition(),
                        VimHostAction::RenameSymbol => {
                            let _ = ws_vim_act.trigger_lsp_rename_prompt();
                        }
                        VimHostAction::CodeActions => ws_vim_act.trigger_lsp_code_actions(),
                        VimHostAction::FormatDocument => ws_vim_act.trigger_lsp_format(false),
                        VimHostAction::NextDiagnostic => {
                            let _ = ws_vim_act.jump_diagnostic(true);
                        }
                        VimHostAction::PrevDiagnostic => {
                            let _ = ws_vim_act.jump_diagnostic(false);
                        }
                    });
                }

                let entry = BufferEntry {
                    id: id.to_owned(),
                    title: title.to_owned(),
                    path: path.clone(),
                    language: lang,
                    editor: editor.clone(),
                    scope: buf_scope,
                    lsp_key: Rc::new(RefCell::new((id.to_owned(), path))),
                };
                self.buffers
                    .borrow_mut()
                    .insert(id.to_owned(), entry.clone());

                let latest_rev = Rc::new(std::cell::Cell::new(0_u64));
                let active_job: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
                let last_local_diags: Rc<RefCell<Vec<Diagnostic>>> =
                    Rc::new(RefCell::new(Vec::new()));

                let schedule_diagnostics = {
                    let ws_sched = self.clone();
                    let ed_sched = editor.clone();
                    let key_sched = Rc::clone(&entry.lsp_key);
                    let rev_cell = Rc::clone(&latest_rev);
                    let job_slot = Rc::clone(&active_job);
                    let local_slot = Rc::clone(&last_local_diags);
                    move || {
                        let rev = rev_cell.get().wrapping_add(1);
                        rev_cell.set(rev);
                        if let Some(prev) = job_slot.borrow_mut().take() {
                            prev.cancel();
                        }
                        let active_plugins = ws_sched.plugins.enabled_plugins_snapshot();
                        let cur_lang = ed_sched.language.get_untracked();
                        let content_ver = ed_sched.content_version.get_untracked();
                        let snapshot = ed_sched.with_doc(|doc| doc.text().to_owned());

                        let ws_apply = ws_sched.clone();
                        let ed_apply = ed_sched.clone();
                        let key_apply = Rc::clone(&key_sched);
                        let rev_check = Rc::clone(&rev_cell);
                        let job_clear = Rc::clone(&job_slot);
                        let local_apply = Rc::clone(&local_slot);

                        let handle = spawn_local(async move {
                            let bg = spawn_blocking(move || {
                                let mut diags = Vec::new();
                                for plugin in &active_plugins {
                                    diags.extend(plugin.analyze(&snapshot, cur_lang));
                                }
                                diags
                            });
                            let bg_cancel = bg.cancel_handle().cancel_on_drop();
                            let Ok(local_diags) = bg.await else {
                                return;
                            };
                            bg_cancel.detach();
                            let (buf_id_apply, path_opt) = key_apply.borrow().clone();
                            // Discard stale results if the buffer was closed or superseded by a newer edit.
                            if rev_check.get() != rev
                                || ed_apply.content_version.get_untracked() != content_ver
                                || !ws_apply.buffers.borrow().contains_key(&buf_id_apply)
                            {
                                return;
                            }
                            (*local_apply.borrow_mut()).clone_from(&local_diags);
                            let next_diags = if let Some(ref p) = path_opt {
                                merge_local_and_lsp_diagnostics(
                                    &ws_apply,
                                    p,
                                    &ed_apply,
                                    &local_diags,
                                )
                            } else {
                                local_diags
                            };
                            let changed =
                                ed_apply.with_doc(|doc| doc.diagnostics() != next_diags.as_slice());
                            if changed {
                                ed_apply.set_diagnostics(next_diags);
                                ws_apply.sync_tabs();
                            }
                            if rev_check.get() == rev {
                                *job_clear.borrow_mut() = None;
                            }
                        });
                        *job_slot.borrow_mut() = Some(handle.cancel_handle());
                    }
                };

                let cancel_on_dispose = Rc::clone(&active_job);
                on_cleanup(move || {
                    if let Some(prev) = cancel_on_dispose.borrow_mut().take() {
                        prev.cancel();
                    }
                });

                // Wire live LSP document sync, autocompletion, hover tooltips, Ctrl+Click
                // Go to Definition, and pushed LSP diagnostics for this buffer.
                self.attach_buffer_lsp_hooks(&entry.lsp_key, &editor, &last_local_diags);

                // Run initial diagnostics off the UI thread immediately upon buffer registration.
                schedule_diagnostics();

                let ed_watch = editor.clone();
                let plugins_watch = self.plugins.clone();
                watch(
                    move || (ed_watch.content_version.get(), plugins_watch.enabled_mask()),
                    move |_| schedule_diagnostics(),
                );

                let ws_dirty = self.clone();
                watch(move || editor.dirty.get(), move |_| ws_dirty.sync_tabs());

                entry
            })
        });
        entry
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
            .with_doc(|doc| self.plugins.run_outline(doc.text(), buf.language));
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
        let was_active = self
            .active_id
            .with_untracked(|cur| cur.as_deref() == Some(id));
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
        let removed_entry = if is_still_open {
            None
        } else {
            self.buffers.borrow_mut().remove(id)
        };
        if let Some(ref entry) = removed_entry
            && let Some(ref p) = entry.path
        {
            self.lsp_did_close(p);
        }
        let removed_scope = removed_entry.map(|entry| entry.scope);
        batch(|| {
            self.active_id.set(next_active.clone());
            self.tree_state.selected.set(next_active.clone());
            self.sync_tabs();
            self.sync_open_files_tree();
        });
        if let Some(scope) = removed_scope {
            if was_active {
                // Defer disposal until `editor_slot` unmounts the old `code_editor` view during
                // `apply_patches()`, preventing any live view effect from reading a disposed signal.
                self.pending_dispose_scopes.borrow_mut().push(scope);
            } else {
                iney::reactive::dispose_scope(scope);
            }
        }
        if next_active.is_none() {
            self.focus_explorer_if_idle();
        }
        self.log(format!("Closed tab {id}"));
    }

    /// Disposes buffer scopes whose views have finished unmounting from the center editor pane.
    pub fn drain_pending_buffer_disposals(&self) {
        let scopes: Vec<ScopeId> = std::mem::take(&mut *self.pending_dispose_scopes.borrow_mut());
        for scope in scopes {
            iney::reactive::dispose_scope(scope);
        }
    }

    /// Atomically saves the active buffer to disk and displays toast feedback (or opens Save As).
    pub fn save_active_with_feedback(&self) {
        match self.save_active() {
            SaveOutcome::NoActiveBuffer => {}
            SaveOutcome::NeedsSaveAs {
                buffer_id,
                suggested_name,
            } => {
                self.open_save_as_picker(buffer_id, suggested_name);
            }
            SaveOutcome::SavedDisk { title, .. } => {
                self.notify_toast(
                    ToastLevel::Success,
                    format!("{}: {title}", t("toast.saved_disk")),
                );
            }
            SaveOutcome::Error { error, .. } => {
                self.notify_toast(
                    ToastLevel::Danger,
                    format!("{}: {error}", t("toast.save_failed")),
                );
            }
        }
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

    /// Saves every dirty disk-backed open buffer, returning `(saved_count, error_count, untitled_dirty)`.
    pub fn save_all(&self) -> (usize, usize, usize) {
        let entries: Vec<BufferEntry> = self.buffers.borrow().values().cloned().collect();
        let mut saved = 0_usize;
        let mut errors = 0_usize;
        let mut untitled = 0_usize;
        for buf in entries {
            if !buf.editor.dirty.get_untracked() {
                continue;
            }
            if let Some(ref path) = buf.path {
                match self.write_buffer_to_path(&buf, path) {
                    SaveOutcome::SavedDisk { .. } => saved += 1,
                    SaveOutcome::Error { .. } => errors += 1,
                    _ => {}
                }
            } else {
                untitled += 1;
            }
        }
        (saved, errors, untitled)
    }

    /// Returns `true` if any open buffer currently has unsaved changes.
    #[must_use]
    pub fn has_dirty_buffers(&self) -> bool {
        self.buffers
            .borrow()
            .values()
            .any(|b| b.editor.dirty.get_untracked())
    }

    /// Cycles the active editor tab by `delta` (`+1` for `:bn`, `-1` for `:bp`).
    pub fn switch_tab_relative(&self, delta: isize) {
        let ids: Vec<String> = self
            .tabs
            .with_untracked(|tabs| tabs.iter().map(|t| t.id.clone()).collect());
        if ids.len() <= 1 {
            return;
        }
        let cur = self.active_id.get_untracked();
        let cur_idx = cur
            .as_deref()
            .and_then(|c| ids.iter().position(|id| id == c))
            .unwrap_or(0);
        let next_idx = (cur_idx as isize + delta).rem_euclid(ids.len() as isize) as usize;
        let _ = self.open_buffer(&ids[next_idx]);
    }

    /// Opens the Command Palette prefilled with `:` for Vim Ex commands (`:w`, `:wa`, `:q`, `:qa`, etc.).
    pub fn open_vim_command_palette(&self) {
        batch(|| {
            self.palette_query.set(String::from(":"));
            self.palette_open.set(true);
        });
    }

    /// Focuses the left sidebar (opening it if collapsed).
    pub fn focus_sidebar(&self) {
        if !self.sidebar_open.get_untracked() {
            self.sidebar_open.set(true);
        }
        self.active_pane.set(WorkspacePane::Sidebar);
        if self.sidebar_mode.get_untracked() == SidebarMode::Explorer
            && (self.root_dir.get_untracked().is_some()
                || !self.tree_roots.with_untracked(Vec::is_empty))
        {
            self.tree_focus.focus();
        } else {
            self.sidebar_focus.focus();
        }
    }

    /// Focuses the active center code editor buffer (if any).
    pub fn focus_editor(&self) {
        self.active_pane.set(WorkspacePane::Editor);
        if let Some(buf) = self.active_buffer() {
            buf.editor.focus.focus();
        }
    }

    /// Focuses the bottom panel (opening it if collapsed; focuses active Terminal when on Terminal tab).
    pub fn focus_bottom(&self) {
        if !self.bottom_open.get_untracked() {
            self.bottom_open.set(true);
        }
        self.active_pane.set(WorkspacePane::Bottom);
        if self.bottom_tab.get_untracked() == BottomTab::Terminal {
            if self.terminal.tabs_snapshot().is_empty() {
                let cwd = self.root_dir.get_untracked();
                self.terminal.new_tab(cwd.as_deref());
            }
            self.terminal.focus_active();
        } else {
            self.bottom_focus.focus();
        }
    }

    /// Moves focus between IDE windows/panes (`Sidebar` <-> `Editor` <-> `Bottom`) on `Ctrl+Arrows`
    /// or Vim `Ctrl+w h/j/k/l`.
    pub fn focus_pane_direction(&self, dir: VimPaneDir) {
        match dir {
            VimPaneDir::Left => self.focus_sidebar(),
            VimPaneDir::Right | VimPaneDir::Up => self.focus_editor(),
            VimPaneDir::Down => self.focus_bottom(),
        }
    }

    /// Atomically saves `buffer_id` to `target_path` (Save As), updating path, title, syntax
    /// language, tabs, and Explorer tree.
    pub fn save_buffer_as(&self, buffer_id: &str, target_path: &Path) -> Result<PathBuf, String> {
        let Some(old_entry) = self.buffers.borrow().get(buffer_id).cloned() else {
            return Err(format!("buffer not found: {buffer_id}"));
        };
        self.plugins.run_before_save(&old_entry.editor);
        let mut content = old_entry.editor.text();
        let target_str = target_path.display().to_string();
        let sctx = self.build_script_context(Some(target_path));
        let (transformed, before_eff) =
            self.ext_plugins
                .run_before_save_hooks(&content, &target_str, &sctx);
        if transformed != content {
            let lang = old_entry.editor.language.get_untracked();
            old_entry.editor.set_text(transformed.clone(), lang);
            content = transformed;
        }
        for eff in before_eff {
            self.apply_script_effects_headless(eff);
        }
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
            .set_diagnostics(self.plugins.run_diagnostics(&content, new_lang));

        let old_path = old_entry.path.clone();
        *old_entry.lsp_key.borrow_mut() = (new_id.clone(), Some(normalized.clone()));
        let updated = BufferEntry {
            id: new_id.clone(),
            title: new_title.clone(),
            path: Some(normalized.clone()),
            language: new_lang,
            editor: old_entry.editor.clone(),
            scope: old_entry.scope,
            lsp_key: old_entry.lsp_key,
        };

        if let Some(ref prev) = old_path
            && prev != &normalized
        {
            self.lsp_did_close(prev);
        }
        let _ = self.ensure_lsp_open(&normalized, &updated.editor);
        self.lsp_did_save(&normalized, &content);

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
        self.run_after_save_actions(&normalized, &content);
        self.log(format!("Saved {}", normalized.display()));
        Ok(normalized)
    }

    /// Writes `buf` directly to `path` after an asynchronous `format_on_save` pass without
    /// re-triggering formatting (preventing recursive save loops).
    pub(crate) fn write_buffer_direct_no_format(
        &self,
        buf: &BufferEntry,
        path: &Path,
    ) -> Result<(), String> {
        let text = buf.editor.text();
        atomic_write_file(path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
        buf.editor.mark_saved();
        let _ = self.lsp_sync_change(path, &buf.editor);
        self.lsp_did_save(path, &text);
        self.sync_tabs();
        Ok(())
    }

    fn run_after_save_actions(&self, path: &Path, text: &str) {
        let path_str = path.display().to_string();
        let sctx = self.build_script_context(Some(path));
        let after_eff = self
            .ext_plugins
            .run_after_save_hooks(text, &path_str, &sctx);
        for eff in after_eff {
            self.apply_script_effects_headless(eff);
        }
        if self.format_on_save.get_untracked()
            && self.ext_plugins.lsp.active_client_for_path(path).is_some()
        {
            self.trigger_lsp_format(true);
        }
    }

    fn write_buffer_to_path(&self, buf: &BufferEntry, path: &Path) -> SaveOutcome {
        self.plugins.run_before_save(&buf.editor);
        let mut text = buf.editor.text();
        let path_str = path.display().to_string();
        let sctx = self.build_script_context(Some(path));
        let (transformed, before_eff) = self
            .ext_plugins
            .run_before_save_hooks(&text, &path_str, &sctx);
        if transformed != text {
            let lang = buf.editor.language.get_untracked();
            buf.editor.set_text(transformed.clone(), lang);
            text = transformed;
        }
        for eff in before_eff {
            self.apply_script_effects_headless(eff);
        }
        match atomic_write_file(path, &text) {
            Ok(()) => {
                buf.editor.mark_saved();
                buf.editor.dismiss_completion();
                buf.editor.dismiss_hover();
                let _ = self.lsp_sync_change(path, &buf.editor);
                self.lsp_did_save(path, &text);
                self.sync_tabs();
                self.run_after_save_actions(path, &text);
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

    /// Opens the native Folder Picker to install an external user plugin folder (`plugin.toml`).
    pub fn open_install_plugin_picker(&self) {
        let dir = self.active_dir_or_root();
        *self.dialog_purpose.borrow_mut() = FileDialogPurpose::InstallPlugin;
        self.dialog_config.set(
            FileDialogConfig::new(FileSelectionMode::SingleFolder)
                .title(t("dialog.install_plugin_title"))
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
            (FileDialogPurpose::InstallPlugin, FileDialogResult::Selected(paths)) => {
                if let Some(dir) = paths.into_iter().next() {
                    match self.ext_plugins.install_from_dir(&dir) {
                        Ok(id) => {
                            if let Some(toasts) = ctx.toasts() {
                                toasts.success(format!("{}: {id}", t("ext.installed_ok")));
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
        let tab_spaces_sig = self.tab_spaces;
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
                tab_spaces_signal: Some(tab_spaces_sig),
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
            let q_ascii = q.is_ascii();
            let q_lower = if q_ascii {
                q.to_ascii_lowercase()
            } else {
                q.to_lowercase()
            };
            let q_bytes = q_lower.as_bytes();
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
                // Fast-path reject files containing zero matches before UTF-8 validation/line split.
                if q_ascii && find_ascii_ci_byte(&bytes, q_bytes).is_none() {
                    continue;
                }
                let Ok(content) = String::from_utf8(bytes) else {
                    continue;
                };
                let rel_title = display_rel_path(&root, &path);
                let buf_id = path.to_string_lossy().into_owned();
                let mut file_hits = 0_usize;
                let mut line_start_byte = 0_usize;
                for (line_idx, raw_line) in content.split('\n').enumerate() {
                    let line_clean = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                    if q_ascii {
                        let lb = line_clean.as_bytes();
                        let mut search_from = 0_usize;
                        while search_from < lb.len()
                            && file_hits < MAX_HITS_PER_FILE
                            && hits.len() < MAX_TOTAL_HITS
                        {
                            let Some(rel_pos) = find_ascii_ci_byte(&lb[search_from..], q_bytes)
                            else {
                                break;
                            };
                            let match_byte = search_from + rel_pos;
                            let col_chars = if line_clean.is_ascii() {
                                match_byte
                            } else {
                                line_clean[..match_byte].chars().count()
                            };
                            hits.push(SearchHit {
                                buffer_id: buf_id.clone(),
                                buffer_title: rel_title.clone(),
                                path: Some(path.clone()),
                                line: line_idx,
                                col: col_chars,
                                byte_offset: line_start_byte + match_byte,
                                preview: line_clean.trim().to_owned(),
                            });
                            file_hits += 1;
                            search_from = match_byte + q_bytes.len().max(1);
                        }
                    } else {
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
        let pinned_set = self.pinned_ids.borrow();
        let mut pinned_items = Vec::new();
        let mut regular_items = Vec::new();
        for dt in dock_tabs {
            let Some(buf) = buffers.get(&dt.id) else {
                continue;
            };
            let errs = buf.editor.error_count.get_untracked();
            let badge = (errs > 0).then(|| format!("{errs}"));
            let is_pinned = pinned_set.contains(&buf.id);
            let item = TabItem::new(buf.id.clone(), buf.title.clone())
                .with_vector_icon(vector_icon_for_lang(buf.language))
                .with_dirty(buf.editor.dirty.get_untracked())
                .with_pinned(is_pinned)
                .with_badge(badge);
            if is_pinned {
                pinned_items.push(item);
            } else {
                regular_items.push(item);
            }
        }
        pinned_items.extend(regular_items);
        batch(|| {
            self.tabs.set(pinned_items);
            self.tabs_revision.update(|v| *v = v.wrapping_add(1));
        });
    }
}

fn find_ascii_ci_byte(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return Some(0);
    }
    if nlen > haystack.len() {
        return None;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - nlen;
    let mut i = 0;
    while i <= limit {
        if haystack[i].to_ascii_lowercase() == first {
            let mut j = 1;
            while j < nlen && haystack[i + j].to_ascii_lowercase() == needle_lower[j] {
                j += 1;
            }
            if j == nlen {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn resolve_bundled_plugins_dir() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugins");
    if manifest_dir.is_dir() {
        return Some(manifest_dir);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let sibling = parent.join("plugins");
        if sibling.is_dir() {
            return Some(sibling);
        }
    }
    None
}
