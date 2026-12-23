//! Reactive state controller for [`super::file_dialog`]: navigation history, filtering,
//! single/multi selection (files, folders, mixed, save), sorting, search, and folder creation.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use iney_core::FocusHandle;
use iney_reactive::{Signal, batch, create_signal, on_cleanup};
use iney_runtime::{CancelHandle, spawn_blocking, spawn_local};

use super::model::{
    FileDialogConfig, FileDialogResult, FileEntry, FileFilter, FileSelectionMode, FileSortKey,
    QuickPlace, SortOrder, discover_quick_places, glob_matches, scan_directory, sort_entries,
};

const DOUBLE_CLICK_MS: u64 = 400;

/// Reactive controller driving the file dialog UI (fully testable headlessly in isolation).
#[derive(Clone)]
pub struct FileDialogState {
    pub config: Signal<FileDialogConfig>,
    pub current_dir: Signal<PathBuf>,
    pub raw_entries: Signal<Vec<FileEntry>>,
    pub filtered_entries: Signal<Vec<FileEntry>>,
    pub filtered_count: Signal<usize>,
    pub list_revision: Signal<u64>,
    pub selected: Signal<Vec<PathBuf>>,
    pub focused_index: Signal<Option<usize>>,
    pub scroll_to_index: Signal<Option<usize>>,
    pub keyboard_nav_active: Signal<bool>,
    pub list_focus: FocusHandle,
    pub active_filter_idx: Signal<usize>,
    pub search_query: Signal<String>,
    pub search_open: Signal<bool>,
    pub search_focus: FocusHandle,
    pub show_hidden: Signal<bool>,
    pub sort_key: Signal<FileSortKey>,
    pub sort_order: Signal<SortOrder>,
    pub save_filename: Signal<String>,
    pub save_focus: FocusHandle,
    pub new_folder_open: Signal<bool>,
    pub new_folder_name: Signal<String>,
    pub new_folder_focus: FocusHandle,
    pub error_message: Signal<Option<String>>,
    pub quick_places: Signal<Vec<QuickPlace>>,
    pub history_back_len: Signal<usize>,
    pub history_fwd_len: Signal<usize>,
    pub is_loading: Signal<bool>,

    history_back: Rc<RefCell<Vec<PathBuf>>>,
    history_fwd: Rc<RefCell<Vec<PathBuf>>>,
    last_click: Rc<RefCell<Option<(PathBuf, Instant)>>>,
    scan_gen: Rc<Cell<u64>>,
    active_scan: Rc<RefCell<Option<CancelHandle>>>,
}

impl std::fmt::Debug for FileDialogState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDialogState")
            .field("current_dir", &self.current_dir.get_untracked())
            .field("filtered_count", &self.filtered_count.get_untracked())
            .field("selected_count", &self.selected.get_untracked().len())
            .finish_non_exhaustive()
    }
}

impl FileDialogState {
    pub fn new(config_sig: Signal<FileDialogConfig>) -> Self {
        let state = Self::new_deferred(config_sig);
        state.reload_current_dir();
        state
    }

    /// Creates a dialog controller without immediately scanning the filesystem
    /// (used by [`super::file_dialog`] when mounted closed so startup does zero disk I/O).
    pub fn new_deferred(config_sig: Signal<FileDialogConfig>) -> Self {
        let cfg = config_sig.get_untracked();
        let initial_dir = cfg.resolved_initial_dir();
        let places = discover_quick_places(&cfg.custom_places);
        let filters = cfg.resolved_filters();
        let init_filter = cfg
            .initial_filter_index
            .min(filters.len().saturating_sub(1));

        let active_scan: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
        {
            let cancel_ref = Rc::clone(&active_scan);
            on_cleanup(move || {
                if let Some(prev) = cancel_ref.borrow_mut().take() {
                    prev.cancel();
                }
            });
        }

        Self {
            config: config_sig,
            current_dir: create_signal(initial_dir),
            raw_entries: create_signal(Vec::new()),
            filtered_entries: create_signal(Vec::new()),
            filtered_count: create_signal(0_usize),
            list_revision: create_signal(0_u64),
            selected: create_signal(Vec::new()),
            focused_index: create_signal(None),
            scroll_to_index: create_signal(None),
            keyboard_nav_active: create_signal(false),
            list_focus: FocusHandle::new(),
            active_filter_idx: create_signal(init_filter),
            search_query: create_signal(String::new()),
            search_open: create_signal(false),
            search_focus: FocusHandle::new(),
            show_hidden: create_signal(cfg.show_hidden),
            sort_key: create_signal(FileSortKey::Name),
            sort_order: create_signal(SortOrder::Asc),
            save_filename: create_signal(cfg.default_file_name),
            save_focus: FocusHandle::new(),
            new_folder_open: create_signal(false),
            new_folder_name: create_signal(String::new()),
            new_folder_focus: FocusHandle::new(),
            error_message: create_signal(None),
            quick_places: create_signal(places),
            history_back_len: create_signal(0_usize),
            history_fwd_len: create_signal(0_usize),
            is_loading: create_signal(false),
            history_back: Rc::new(RefCell::new(Vec::new())),
            history_fwd: Rc::new(RefCell::new(Vec::new())),
            last_click: Rc::new(RefCell::new(None)),
            scan_gen: Rc::new(Cell::new(0)),
            active_scan,
        }
    }

    /// Re-initializes dialog state from current `config` (called each time the dialog opens).
    pub fn reset_from_config(&self) {
        let cfg = self.config.get_untracked();
        let dir = cfg.resolved_initial_dir();
        let filters = cfg.resolved_filters();
        let init_filter = cfg
            .initial_filter_index
            .min(filters.len().saturating_sub(1));
        let places = discover_quick_places(&cfg.custom_places);

        self.history_back.borrow_mut().clear();
        self.history_fwd.borrow_mut().clear();
        *self.last_click.borrow_mut() = None;

        batch(|| {
            self.current_dir.set(dir);
            self.selected.set(Vec::new());
            self.focused_index.set(None);
            self.scroll_to_index.set(None);
            self.keyboard_nav_active.set(false);
            self.active_filter_idx.set(init_filter);
            self.search_query.set(String::new());
            self.search_open.set(false);
            self.show_hidden.set(cfg.show_hidden);
            self.save_filename.set(cfg.default_file_name.clone());
            self.new_folder_open.set(false);
            self.new_folder_name.set(String::new());
            self.error_message.set(None);
            self.quick_places.set(places);
            self.history_back_len.set(0);
            self.history_fwd_len.set(0);
        });
        self.reload_current_dir();
    }

    pub fn active_filter(&self) -> FileFilter {
        let cfg = self.config.get_untracked();
        let filters = cfg.resolved_filters();
        let idx = self
            .active_filter_idx
            .get_untracked()
            .min(filters.len().saturating_sub(1));
        filters.into_iter().nth(idx).unwrap_or_else(FileFilter::all)
    }

    /// Scans `current_dir` synchronously from disk and applies active filters, search query, and sorting.
    pub fn reload_current_dir(&self) {
        self.cancel_pending_scan();
        let dir = self.current_dir.get_untracked();
        match scan_directory(&dir) {
            Ok(entries) => {
                self.error_message.set(None);
                self.raw_entries.set(entries);
                self.recompute_filtered();
            }
            Err(err) => {
                self.error_message.set(Some(err));
                self.raw_entries.set(Vec::new());
                self.recompute_filtered();
            }
        }
        self.is_loading.set(false);
    }

    /// Scans `current_dir` asynchronously on the background blocking pool without stalling the UI
    /// thread. Rapid navigations automatically cancel superseded scans and reject stale results.
    pub fn reload_current_dir_async(&self) {
        let gen_id = self.cancel_pending_scan();
        let dir = self.current_dir.get_untracked();
        // Immediately hide stale rows from the previous directory while preserving any
        // cross-folder multi-select items in `self.selected`.
        batch(|| {
            self.is_loading.set(true);
            self.raw_entries.set(Vec::new());
            self.filtered_entries.set(Vec::new());
            self.filtered_count.set(0);
            self.focused_index.set(None);
            self.list_revision.update(|r| *r = r.wrapping_add(1));
        });

        let st = self.clone();
        let expected_dir = dir.clone();
        let handle = spawn_local(async move {
            let result = spawn_blocking(move || scan_directory(&dir)).await;
            if st.scan_gen.get() != gen_id || st.current_dir.get_untracked() != expected_dir {
                return;
            }
            let _ = st.active_scan.borrow_mut().take();
            match result {
                Ok(Ok(entries)) => {
                    st.error_message.set(None);
                    st.raw_entries.set(entries);
                    st.recompute_filtered();
                }
                Ok(Err(err)) => {
                    st.error_message.set(Some(err));
                    st.raw_entries.set(Vec::new());
                    st.recompute_filtered();
                }
                Err(_) => {}
            }
            st.is_loading.set(false);
        });
        *self.active_scan.borrow_mut() = Some(handle.cancel_handle());
    }

    pub(crate) fn cancel_active_scan(&self) {
        let _ = self.cancel_pending_scan();
        self.is_loading.set(false);
    }

    fn cancel_pending_scan(&self) -> u64 {
        if let Some(prev) = self.active_scan.borrow_mut().take() {
            prev.cancel();
        }
        let next = self.scan_gen.get().wrapping_add(1);
        self.scan_gen.set(next);
        next
    }

    /// Re-filters and re-sorts already-scanned entries in memory without hitting the filesystem.
    pub fn recompute_filtered(&self) {
        let mode = self.config.with_untracked(|c| c.mode);
        let filter = self.active_filter();
        let show_hidden = self.show_hidden.get_untracked();
        let query = self.search_query.get_untracked();
        let query_trimmed = query.trim();
        let query_is_glob = query_trimmed.contains('*') || query_trimmed.contains('?');
        let query_ascii = query_trimmed.is_ascii();
        let query_lc = if query_ascii {
            query_trimmed.to_ascii_lowercase()
        } else {
            query_trimmed.to_lowercase()
        };
        let sort_key = self.sort_key.get_untracked();
        let sort_order = self.sort_order.get_untracked();

        let mut list: Vec<FileEntry> = self.raw_entries.with_untracked(|raw| {
            raw.iter()
                .filter(|entry| {
                    if !show_hidden && entry.is_hidden {
                        return false;
                    }
                    // Live search box matches both substring and `*`/`?` glob expressions.
                    if !query_trimmed.is_empty() {
                        let matched = if query_is_glob {
                            glob_matches(query_trimmed, &entry.name, false)
                        } else if query_ascii {
                            contains_ascii_ci(&entry.name, query_lc.as_bytes())
                        } else {
                            entry.name.to_lowercase().contains(&query_lc)
                        };
                        if !matched {
                            return false;
                        }
                    }
                    if mode.is_folder_only() {
                        // Folder picker focuses exclusively on directories (filtering folders if rules apply).
                        return entry.is_dir && filter.matches(entry);
                    }
                    if entry.is_dir {
                        // Directories stay visible in file & mixed modes so users can always navigate!
                        return true;
                    }
                    filter.matches(entry)
                })
                .cloned()
                .collect()
        });

        sort_entries(&mut list, sort_key, sort_order);
        let count = list.len();
        batch(|| {
            self.filtered_entries.set(list);
            self.filtered_count.set(count);
            self.focused_index.set((count > 0).then_some(0));
            self.list_revision.update(|r| *r = r.wrapping_add(1));
        });
    }

    fn enter_directory(&self, target_dir: PathBuf, async_scan: bool) {
        *self.last_click.borrow_mut() = None;

        // In single-selection modes, clear selection when changing directories via direct nav,
        // Back, or Forward; in multi-selection modes, preserve selections across folders.
        let mode = self.config.get_untracked().mode;
        batch(|| {
            if !mode.allows_multiple() {
                self.selected.set(Vec::new());
            }
            self.error_message.set(None);
            self.search_query.set(String::new());
            self.search_open.set(false);
            self.new_folder_open.set(false);
            self.scroll_to_index.set(None);
            self.keyboard_nav_active.set(false);
            self.current_dir.set(target_dir);
        });
        if async_scan {
            self.reload_current_dir_async();
        } else {
            self.reload_current_dir();
        }
        if mode.is_save() {
            self.save_focus.focus();
        } else {
            self.list_focus.focus();
        }
    }

    fn navigate_to_inner(&self, target_dir: PathBuf, async_scan: bool) {
        if !target_dir.is_dir() {
            self.error_message
                .set(Some(format!("Not a folder: {}", target_dir.display())));
            return;
        }
        let prev = self.current_dir.get_untracked();
        if prev == target_dir {
            if async_scan {
                self.reload_current_dir_async();
            } else {
                self.reload_current_dir();
            }
            return;
        }
        {
            let mut back = self.history_back.borrow_mut();
            back.push(prev);
            self.history_back_len.set(back.len());
        }
        {
            self.history_fwd.borrow_mut().clear();
            self.history_fwd_len.set(0);
        }
        self.enter_directory(target_dir, async_scan);
    }

    /// Navigates into `target_dir` synchronously, recording back history and clearing forward history.
    pub fn navigate_to(&self, target_dir: PathBuf) {
        self.navigate_to_inner(target_dir, false);
    }

    /// Navigates into `target_dir` using non-blocking background directory scanning.
    pub fn navigate_to_async(&self, target_dir: PathBuf) {
        self.navigate_to_inner(target_dir, true);
    }

    pub fn go_up(&self) {
        let cur = self.current_dir.get_untracked();
        if let Some(parent) = cur.parent()
            && parent != cur
        {
            self.navigate_to(parent.to_path_buf());
        }
    }

    pub fn go_up_async(&self) {
        let cur = self.current_dir.get_untracked();
        if let Some(parent) = cur.parent()
            && parent != cur
        {
            self.navigate_to_async(parent.to_path_buf());
        }
    }

    fn go_back_inner(&self, async_scan: bool) {
        let next = self.history_back.borrow_mut().pop();
        if let Some(dir) = next {
            if !dir.is_dir() {
                self.history_back_len.set(self.history_back.borrow().len());
                self.error_message
                    .set(Some(format!("Folder no longer exists: {}", dir.display())));
                return;
            }
            let cur = self.current_dir.get_untracked();
            self.history_fwd.borrow_mut().push(cur);
            self.history_back_len.set(self.history_back.borrow().len());
            self.history_fwd_len.set(self.history_fwd.borrow().len());
            self.enter_directory(dir, async_scan);
        }
    }

    pub fn go_back(&self) {
        self.go_back_inner(false);
    }

    pub fn go_back_async(&self) {
        self.go_back_inner(true);
    }

    fn go_forward_inner(&self, async_scan: bool) {
        let next = self.history_fwd.borrow_mut().pop();
        if let Some(dir) = next {
            if !dir.is_dir() {
                self.history_fwd_len.set(self.history_fwd.borrow().len());
                self.error_message
                    .set(Some(format!("Folder no longer exists: {}", dir.display())));
                return;
            }
            let cur = self.current_dir.get_untracked();
            self.history_back.borrow_mut().push(cur);
            self.history_back_len.set(self.history_back.borrow().len());
            self.history_fwd_len.set(self.history_fwd.borrow().len());
            self.enter_directory(dir, async_scan);
        }
    }

    pub fn go_forward(&self) {
        self.go_forward_inner(false);
    }

    pub fn go_forward_async(&self) {
        self.go_forward_inner(true);
    }

    pub fn set_sort(&self, key: FileSortKey) {
        if self.sort_key.get_untracked() == key {
            self.sort_order.update(|o| *o = o.toggle());
        } else {
            self.sort_key.set(key);
            self.sort_order.set(SortOrder::Asc);
        }
        self.recompute_filtered();
    }

    pub fn set_filter_index(&self, idx: usize) {
        self.active_filter_idx.set(idx);
        self.recompute_filtered();
    }

    pub fn toggle_hidden(&self) {
        self.show_hidden.update(|v| *v = !*v);
        self.recompute_filtered();
    }

    /// Expands the inline search box and moves keyboard focus directly into it (`Ctrl+F`).
    pub fn open_search(&self) {
        self.search_open.set(true);
        self.search_focus.focus();
    }

    /// Clears the live filter query and collapses the search box back to an icon button.
    pub fn close_search(&self) {
        batch(|| {
            self.search_query.set(String::new());
            self.search_open.set(false);
        });
    }

    /// Returns whether `entry` is eligible to be selected in the active `FileSelectionMode`.
    pub fn is_selectable(&self, entry: &FileEntry) -> bool {
        let mode = self.config.get_untracked().mode;
        if entry.is_dir {
            mode.allows_folders()
        } else {
            mode.allows_files()
        }
    }

    pub fn is_path_selected(&self, path: &Path) -> bool {
        self.selected.with(|sel| sel.iter().any(|p| p == path))
    }

    pub fn toggle_path_selection(&self, entry: &FileEntry) {
        if !self.is_selectable(entry) {
            return;
        }
        let mode = self.config.get_untracked().mode;
        if mode == FileSelectionMode::SaveFile {
            if !entry.is_dir {
                self.save_filename.set(entry.name.clone());
                self.selected.set(vec![entry.path.clone()]);
            }
            return;
        }
        if mode.allows_multiple() {
            self.selected.update(|sel| {
                if let Some(pos) = sel.iter().position(|p| p == &entry.path) {
                    sel.remove(pos);
                } else {
                    sel.push(entry.path.clone());
                }
            });
        } else {
            self.selected.set(vec![entry.path.clone()]);
        }
    }

    /// Handles a row click with built-in double-click detection:
    /// - Double-click on a folder navigates inside.
    /// - Double-click on a selectable file in single-file mode returns `Some(result)` to confirm immediately.
    /// - Single-click selects/toggles selectable items, or opens folders when in file-only modes.
    pub fn handle_row_click(&self, index: usize) -> Option<FileDialogResult> {
        self.handle_row_click_inner(index, false)
    }

    /// Async-scanning variant of [`Self::handle_row_click`] used by interactive UI rows.
    pub fn handle_row_click_async(&self, index: usize) -> Option<FileDialogResult> {
        self.handle_row_click_inner(index, true)
    }

    fn handle_row_click_inner(&self, index: usize, async_scan: bool) -> Option<FileDialogResult> {
        let entry = self
            .filtered_entries
            .with_untracked(|v| v.get(index).cloned())?;
        self.focused_index.set(Some(index));
        self.keyboard_nav_active.set(false);

        let now = Instant::now();
        let is_double = {
            let mut last = self.last_click.borrow_mut();
            let hit = last.as_ref().is_some_and(|(p, t)| {
                p == &entry.path && now.duration_since(*t) <= Duration::from_millis(DOUBLE_CLICK_MS)
            });
            *last = Some((entry.path.clone(), now));
            hit
        };

        let mode = self.config.get_untracked().mode;
        if is_double {
            *self.last_click.borrow_mut() = None;
            if entry.is_dir {
                self.navigate_to_inner(entry.path, async_scan);
                return None;
            }
            if mode == FileSelectionMode::SingleFile {
                self.selected.set(vec![entry.path]);
                return self.try_confirm();
            }
            if mode == FileSelectionMode::SaveFile {
                self.save_filename.set(entry.name);
                return self.try_confirm();
            }
        }

        if entry.is_dir && !mode.allows_folders() {
            // In file-only modes, single-clicking a folder navigates smoothly without friction.
            self.navigate_to_inner(entry.path, async_scan);
            return None;
        }

        self.toggle_path_selection(&entry);
        None
    }

    /// Selects every eligible item currently visible in the directory listing (multi-select modes only).
    pub fn select_all_visible(&self) {
        let mode = self.config.with_untracked(|c| c.mode);
        if !mode.allows_multiple() {
            return;
        }
        self.filtered_entries.with_untracked(|entries| {
            self.selected.update(|sel| {
                let mut existing: HashSet<PathBuf> = sel.iter().cloned().collect();
                sel.reserve(entries.len());
                for entry in entries {
                    let ok = if entry.is_dir {
                        mode.allows_folders()
                    } else {
                        mode.allows_files()
                    };
                    if ok && existing.insert(entry.path.clone()) {
                        sel.push(entry.path.clone());
                    }
                }
            });
        });
    }

    pub fn clear_selection(&self) {
        self.selected.set(Vec::new());
    }

    /// Moves the keyboard focus cursor by `delta` rows, auto-scrolling the virtual list.
    pub fn move_focus_by(&self, delta: isize) -> bool {
        let count = self.filtered_count.get_untracked();
        if count == 0 {
            return false;
        }
        let was_active = self.keyboard_nav_active.get_untracked();
        let next = if was_active {
            let cur = self.focused_index.get_untracked().unwrap_or(0);
            if delta >= 0 {
                cur.saturating_add(delta.unsigned_abs()).min(count - 1)
            } else {
                cur.saturating_sub(delta.unsigned_abs())
            }
        } else if delta < 0 {
            count - 1
        } else if delta == 1 {
            0
        } else {
            (delta.unsigned_abs().saturating_sub(1)).min(count - 1)
        };
        batch(|| {
            self.focused_index.set(Some(next));
            self.keyboard_nav_active.set(true);
            self.scroll_to_index.set(Some(next));
        });
        self.list_focus.focus();
        true
    }

    /// Jumps the keyboard focus cursor directly to `index` (clamped), auto-scrolling into view.
    pub fn move_focus_to(&self, index: usize) -> bool {
        let count = self.filtered_count.get_untracked();
        if count == 0 {
            return false;
        }
        let next = index.min(count - 1);
        batch(|| {
            self.focused_index.set(Some(next));
            self.keyboard_nav_active.set(true);
            self.scroll_to_index.set(Some(next));
        });
        self.list_focus.focus();
        true
    }

    /// Toggles selection of the currently keyboard-focused item (`Space`).
    pub fn toggle_focused_selection(&self) -> bool {
        let count = self.filtered_count.get_untracked();
        if count == 0 {
            return false;
        }
        let idx = self
            .focused_index
            .get_untracked()
            .unwrap_or(0)
            .min(count - 1);
        let Some(entry) = self
            .filtered_entries
            .with_untracked(|v| v.get(idx).cloned())
        else {
            return false;
        };
        batch(|| {
            self.focused_index.set(Some(idx));
            self.keyboard_nav_active.set(true);
            self.scroll_to_index.set(Some(idx));
        });
        self.list_focus.focus();
        if !self.is_selectable(&entry) {
            return true;
        }
        let mode = self.config.get_untracked().mode;
        if mode == FileSelectionMode::SaveFile {
            if !entry.is_dir {
                let already = self
                    .selected
                    .with_untracked(|sel| sel.iter().any(|p| p == &entry.path));
                if already {
                    self.selected.set(Vec::new());
                } else {
                    self.save_filename.set(entry.name.clone());
                    self.selected.set(vec![entry.path]);
                }
            }
            return true;
        }
        if mode.allows_multiple() {
            self.toggle_path_selection(&entry);
        } else {
            let already = self
                .selected
                .with_untracked(|sel| sel.iter().any(|p| p == &entry.path));
            if already {
                self.selected.set(Vec::new());
            } else {
                self.selected.set(vec![entry.path]);
            }
        }
        true
    }

    /// Confirms the active selection, or opens/enters the keyboard-focused row when navigating with
    /// arrows, or falls back to confirming the current directory when nothing is focused/selected.
    pub fn activate_or_confirm_async(&self) -> Option<FileDialogResult> {
        if !self.selected.with_untracked(Vec::is_empty) {
            return self.try_confirm();
        }
        if self.keyboard_nav_active.get_untracked()
            && let Some(idx) = self.focused_index.get_untracked()
            && let Some(entry) = self
                .filtered_entries
                .with_untracked(|v| v.get(idx).cloned())
        {
            if entry.is_dir {
                self.navigate_to_async(entry.path);
                return None;
            }
            if self.is_selectable(&entry) {
                self.toggle_path_selection(&entry);
                return self.try_confirm();
            }
        }
        self.try_confirm()
    }

    pub fn remove_selected(&self, path: &Path) {
        self.selected.update(|sel| sel.retain(|p| p != path));
    }

    /// Creates a new subdirectory inside `current_dir`, refreshes, and selects it if folders are selectable.
    pub fn create_new_folder(&self) -> Result<PathBuf, String> {
        let raw = self.new_folder_name.get_untracked();
        let name = raw.trim();
        if name.is_empty() {
            let msg = String::from("Folder name cannot be empty.");
            self.error_message.set(Some(msg.clone()));
            return Err(msg);
        }
        if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
            let msg = String::from("Folder name cannot contain path separators.");
            self.error_message.set(Some(msg.clone()));
            return Err(msg);
        }
        let target = self.current_dir.get_untracked().join(name);
        if let Err(e) = std::fs::create_dir(&target) {
            let msg = format!("Failed to create folder '{name}': {e}");
            self.error_message.set(Some(msg.clone()));
            return Err(msg);
        }
        self.new_folder_open.set(false);
        self.new_folder_name.set(String::new());
        self.error_message.set(None);
        self.reload_current_dir();
        if self.config.get_untracked().mode.allows_folders() {
            self.selected.set(vec![target.clone()]);
        }
        Ok(target)
    }

    /// Resolves the target save path when in `SaveFile` mode (auto-appending active extension if omitted).
    pub fn resolved_save_path(&self) -> Option<PathBuf> {
        let mut path = self.save_filename.with(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(self.current_dir.with(|dir| dir.join(trimmed)))
            }
        })?;
        if path.extension().is_none() {
            let idx = self.active_filter_idx.get();
            let ext = self.config.with(|cfg| {
                let filters = cfg.resolved_filters();
                let clamped = idx.min(filters.len().saturating_sub(1));
                filters
                    .get(clamped)
                    .and_then(FileFilter::primary_extension)
                    .map(str::to_owned)
            });
            if let Some(ext) = ext {
                path.set_extension(ext);
            }
        }
        Some(path)
    }

    /// Checks whether the resolved save path already exists as a file without running a blocking
    /// filesystem `stat` syscall per keystroke whenever the target is in `current_dir`.
    pub(super) fn save_target_exists(&self) -> bool {
        let Some(target) = self.resolved_save_path() else {
            return false;
        };
        let in_current_dir = self
            .current_dir
            .with(|dir| target.parent() == Some(dir.as_path()));
        if in_current_dir {
            self.raw_entries
                .with(|entries| entries.iter().any(|e| !e.is_dir && e.path == target))
        } else {
            target.is_file()
        }
    }

    /// Returns `true` if confirming right now produces a valid non-empty selection.
    pub fn can_confirm(&self) -> bool {
        let cfg = self.config.get();
        match cfg.mode {
            FileSelectionMode::SaveFile => self.resolved_save_path().is_some(),
            FileSelectionMode::SingleFolder => true, // picks selected folder OR current directory
            FileSelectionMode::SingleFile
            | FileSelectionMode::MultipleFiles
            | FileSelectionMode::MultipleFolders
            | FileSelectionMode::FilesAndFolders => {
                cfg.allow_empty_dir_confirm || !self.selected.get().is_empty()
            }
        }
    }

    /// Validates and builds [`FileDialogResult::Selected`] if current selection is valid.
    pub fn try_confirm(&self) -> Option<FileDialogResult> {
        let cfg = self.config.get_untracked();
        let mode = cfg.mode;
        match mode {
            FileSelectionMode::SaveFile => {
                let target = self.resolved_save_path()?;
                if target.is_dir() {
                    self.error_message
                        .set(Some(String::from("Target path is an existing folder.")));
                    return None;
                }
                Some(FileDialogResult::Selected(vec![target]))
            }
            FileSelectionMode::SingleFolder => {
                let sel = self.selected.get_untracked();
                let picked = sel
                    .into_iter()
                    .find(|p| p.is_dir())
                    .unwrap_or_else(|| self.current_dir.get_untracked());
                if !picked.is_dir() {
                    self.error_message.set(Some(format!(
                        "Folder is no longer accessible: {}",
                        picked.display()
                    )));
                    return None;
                }
                Some(FileDialogResult::Selected(vec![picked]))
            }
            FileSelectionMode::SingleFile | FileSelectionMode::MultipleFiles => {
                let sel = self.selected.get_untracked();
                if sel.is_empty() {
                    if cfg.allow_empty_dir_confirm {
                        let dir = self.current_dir.get_untracked();
                        if !dir.is_dir() {
                            self.error_message.set(Some(format!(
                                "Folder is no longer accessible: {}",
                                dir.display()
                            )));
                            return None;
                        }
                        return Some(FileDialogResult::Selected(vec![dir]));
                    }
                    return None;
                }
                if let Some(missing) = sel.iter().find(|p| !p.is_file()) {
                    self.error_message.set(Some(format!(
                        "Selected file is no longer accessible: {}",
                        missing.display()
                    )));
                    return None;
                }
                Some(FileDialogResult::Selected(sel))
            }
            FileSelectionMode::MultipleFolders => {
                let sel = self.selected.get_untracked();
                if sel.is_empty() {
                    if cfg.allow_empty_dir_confirm {
                        let dir = self.current_dir.get_untracked();
                        if !dir.is_dir() {
                            self.error_message.set(Some(format!(
                                "Folder is no longer accessible: {}",
                                dir.display()
                            )));
                            return None;
                        }
                        return Some(FileDialogResult::Selected(vec![dir]));
                    }
                    return None;
                }
                if let Some(missing) = sel.iter().find(|p| !p.is_dir()) {
                    self.error_message.set(Some(format!(
                        "Selected folder is no longer accessible: {}",
                        missing.display()
                    )));
                    return None;
                }
                Some(FileDialogResult::Selected(sel))
            }
            FileSelectionMode::FilesAndFolders => {
                let sel = self.selected.get_untracked();
                if sel.is_empty() {
                    if cfg.allow_empty_dir_confirm {
                        let dir = self.current_dir.get_untracked();
                        if !dir.is_dir() {
                            self.error_message.set(Some(format!(
                                "Folder is no longer accessible: {}",
                                dir.display()
                            )));
                            return None;
                        }
                        return Some(FileDialogResult::Selected(vec![dir]));
                    }
                    return None;
                }
                if let Some(missing) = sel.iter().find(|p| !p.exists()) {
                    self.error_message.set(Some(format!(
                        "Selected path is no longer accessible: {}",
                        missing.display()
                    )));
                    return None;
                }
                Some(FileDialogResult::Selected(sel))
            }
        }
    }

    /// Returns path breadcrumb segments `(label, full_path)` from filesystem root down to `current_dir`.
    pub fn breadcrumb_segments(&self) -> Vec<(String, PathBuf)> {
        let cur = self.current_dir.get();
        let mut chain: Vec<PathBuf> = cur.ancestors().map(Path::to_path_buf).collect();
        chain.reverse();
        let mut out: Vec<(String, PathBuf)> = chain
            .into_iter()
            .map(|p| {
                let lbl = p.file_name().map_or_else(
                    || p.to_string_lossy().into_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
                (lbl, p)
            })
            .collect();
        if out.len() > 5 {
            let root = out[0].clone();
            let tail = out.split_off(out.len() - 4);
            let mut compact = Vec::with_capacity(5);
            compact.push(root);
            compact.extend(tail);
            compact
        } else {
            out
        }
    }
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower_ascii: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    let nlen = needle_lower_ascii.len();
    if nlen == 0 {
        return true;
    }
    if nlen > hb.len() {
        return false;
    }
    let first = needle_lower_ascii[0];
    let limit = hb.len() - nlen;
    let mut i = 0;
    while i <= limit {
        if hb[i].to_ascii_lowercase() == first {
            let mut j = 1;
            while j < nlen && hb[i + j].to_ascii_lowercase() == needle_lower_ascii[j] {
                j += 1;
            }
            if j == nlen {
                return true;
            }
        }
        i += 1;
    }
    false
}
