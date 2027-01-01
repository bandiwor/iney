//! Native LSP bridge wiring [`iney::plugins::LspManager`] into [`Workspace`] buffers:
//! - Automatic lazy server startup & `didOpen` / `didChange` / `didSave` / `didClose` sync
//! - Live LSP diagnostics merged with local plugin diagnostics (squiggles + Problems panel)
//! - Auto-triggered & manual (`Ctrl+Space`) code completion popup
//! - Pointer-dwell & command-triggered hover tooltips
//! - Go to Definition (`F12`, `Ctrl+Click`, context menu, Command Palette)

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iney::plugins::{
    LspClient, LspCodeAction, LspCompletionItem, LspLocation, LspTextEdit, LspWorkspaceEdit,
};
use iney::prelude::*;
use iney::reactive::SignalSender;
use iney::runtime::{TaskHandle, sleep, spawn_local};
use iney::ui::{CompletionEdit, CompletionItem, CompletionKind, CompletionTrigger};

use crate::fs_io::{atomic_write_file, normalize_path, read_text_file};
use crate::workspace::{BufferEntry, FilePromptKind, ToastLevel, Workspace};

/// Async LSP reply delivered from an off-thread `LspClient` reader back to the UI thread.
pub enum LspUiEvent {
    Completion {
        buffer_id: String,
        request_id: u64,
        req_line: usize,
        items: Vec<LspCompletionItem>,
    },
    Hover {
        buffer_id: String,
        request_id: u64,
        line: usize,
        col_chars: usize,
        text: Option<String>,
    },
    Definition {
        request_id: u64,
        locations: Vec<LspLocation>,
    },
    Rename {
        request_id: u64,
        new_name: String,
        result: Result<LspWorkspaceEdit, String>,
    },
    Formatting {
        buffer_id: String,
        request_id: u64,
        save_after: bool,
        result: Result<Vec<LspTextEdit>, String>,
    },
    CodeActions {
        buffer_id: String,
        request_id: u64,
        actions: Vec<LspCodeAction>,
    },
}

/// Workspace-scoped LSP coordinator state stored inside [`crate::workspace::WorkspaceInner`].
pub struct LspBridgeState {
    /// Tracks `(server_id, last_sent_content_version)` for each opened file path.
    pub opened: RefCell<HashMap<PathBuf, (String, i64)>>,
    pub pending_events: Arc<Mutex<Vec<LspUiEvent>>>,
    /// Wakeup signal incremented via `SignalSender` whenever background LSP replies arrive.
    pub event_seq: Signal<u64>,
    pub next_req_id: Cell<u64>,
    pub latest_comp_req: RefCell<HashMap<String, u64>>,
    pub latest_hover_req: RefCell<HashMap<String, u64>>,
    pub latest_def_req: Cell<u64>,
    pub latest_rename_req: Cell<u64>,
    pub latest_format_req: RefCell<HashMap<String, u64>>,
    pub latest_code_action_req: Cell<u64>,
    pub logged_errors: RefCell<HashSet<String>>,
}

impl LspBridgeState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            opened: RefCell::new(HashMap::new()),
            pending_events: Arc::new(Mutex::new(Vec::new())),
            event_seq: create_signal(0_u64),
            next_req_id: Cell::new(1),
            latest_comp_req: RefCell::new(HashMap::new()),
            latest_hover_req: RefCell::new(HashMap::new()),
            latest_def_req: Cell::new(0),
            latest_rename_req: Cell::new(0),
            latest_format_req: RefCell::new(HashMap::new()),
            latest_code_action_req: Cell::new(0),
            logged_errors: RefCell::new(HashSet::new()),
        }
    }

    fn alloc_req_id(&self) -> u64 {
        let id = self.next_req_id.get();
        self.next_req_id.set(id.wrapping_add(1));
        id
    }

    fn push_event_sender(&self) -> (Arc<Mutex<Vec<LspUiEvent>>>, SignalSender<u64>) {
        (Arc::clone(&self.pending_events), self.event_seq.sender())
    }
}

fn push_ui_event(queue: &Arc<Mutex<Vec<LspUiEvent>>>, seq: &SignalSender<u64>, event: LspUiEvent) {
    if let Ok(mut guard) = queue.lock() {
        guard.push(event);
    }
    seq.update(|v| *v = v.wrapping_add(1));
}

fn lsp_language_id(path: &Path, lang: SyntaxLanguage, ws: &Workspace) -> String {
    if let Some(id) = ws.ext_plugins.lsp.language_id_for_path(path) {
        return id;
    }
    match lang {
        SyntaxLanguage::Rust => String::from("rust"),
        SyntaxLanguage::Iney => String::from("iney"),
        SyntaxLanguage::Toml => String::from("toml"),
        SyntaxLanguage::Json => String::from("json"),
        _ => String::from("plaintext"),
    }
}

impl Workspace {
    /// Installs reactive watchers draining async LSP callbacks and re-syncing open buffers
    /// whenever plugins reload or toggle.
    pub(crate) fn install_lsp_watchers(&self) {
        let ev_seq = self.lsp.event_seq;
        let ws_ev = self.clone();
        watch(move || ev_seq.get(), move |_| ws_ev.drain_lsp_events());

        let ext_rev = self.ext_plugins.revision;
        let ws_sync = self.clone();
        watch(
            move || ext_rev.get(),
            move |_| ws_sync.lsp_sync_all_open_buffers(),
        );
    }

    /// Ensures the matching LSP server for `path` is started and has received `didOpen` for `editor`.
    pub(crate) fn ensure_lsp_open(
        &self,
        path: &Path,
        editor: &CodeEditorState,
    ) -> Option<Arc<LspClient>> {
        let client = match self.ext_plugins.lsp.client_for_path(path, None) {
            Ok(Some(c)) => c,
            Ok(None) => return None,
            Err(err) => {
                if self.lsp.logged_errors.borrow_mut().insert(err.clone()) {
                    self.log(format!("[lsp] {err}"));
                }
                return None;
            }
        };

        let server_id = client.spec.id.clone();
        let already_opened = self
            .lsp
            .opened
            .borrow()
            .get(path)
            .is_some_and(|(sid, _)| sid == &server_id);
        if !already_opened {
            let lang = editor.language.get_untracked();
            let lang_id = lsp_language_id(path, lang, self);
            let ver = editor.content_version.get_untracked() as i64;
            let text = editor.text();
            if client.did_open(path, &lang_id, ver, &text).is_ok() {
                self.lsp
                    .opened
                    .borrow_mut()
                    .insert(path.to_path_buf(), (server_id.clone(), ver));
                self.log(format!(
                    "[lsp] Attached `{server_id}` to {}",
                    self.display_path(&path.to_string_lossy())
                ));
            }
        }
        Some(client)
    }

    /// Sends `didOpen` for every currently open disk-backed buffer whose extension matches an
    /// active LSP server (e.g., after `attach_runtime_plugins`, `open_folder`, or plugin reload).
    pub(crate) fn lsp_sync_all_open_buffers(&self) {
        // Drop stale opened records whose servers are no longer running.
        let active_paths: Vec<PathBuf> = self.lsp.opened.borrow().keys().cloned().collect();
        for p in active_paths {
            let still_running = self
                .ext_plugins
                .lsp
                .active_client_for_path(&p)
                .is_some_and(|c| {
                    self.lsp
                        .opened
                        .borrow()
                        .get(&p)
                        .is_some_and(|(sid, _)| sid == &c.spec.id)
                });
            if !still_running {
                self.lsp.opened.borrow_mut().remove(&p);
            }
        }

        let entries: Vec<BufferEntry> = self.buffers.borrow().values().cloned().collect();
        for entry in entries {
            if let Some(ref path) = entry.path {
                let _ = self.ensure_lsp_open(path, &entry.editor);
            }
        }
    }

    /// Flushes full-document `textDocument/didChange` if `editor.content_version` advanced since
    /// the last synced version.
    pub(crate) fn lsp_sync_change(
        &self,
        path: &Path,
        editor: &CodeEditorState,
    ) -> Option<Arc<LspClient>> {
        let client = self.ensure_lsp_open(path, editor)?;
        let ver = editor.content_version.get_untracked() as i64;
        let last_ver = self.lsp.opened.borrow().get(path).map_or(-1, |(_, v)| *v);
        if ver > last_ver {
            let text = editor.text();
            if client.did_change(path, ver, &text).is_ok() {
                self.lsp
                    .opened
                    .borrow_mut()
                    .insert(path.to_path_buf(), (client.spec.id.clone(), ver));
            }
        }
        Some(client)
    }

    /// Sends `textDocument/didSave` to the active LSP client for `path`, if any.
    pub(crate) fn lsp_did_save(&self, path: &Path, text: &str) {
        if let Some(client) = self.ext_plugins.lsp.active_client_for_path(path) {
            let _ = client.did_save(path, text);
        }
    }

    /// Sends `textDocument/didClose` when a file buffer is closed or renamed.
    pub(crate) fn lsp_did_close(&self, path: &Path) {
        let removed = self.lsp.opened.borrow_mut().remove(path);
        if removed.is_some()
            && let Some(client) = self.ext_plugins.lsp.active_client_for_path(path)
        {
            let _ = client.did_close(path);
        }
    }

    /// Resets tracked open documents after a workspace root change and re-opens open buffers.
    pub(crate) fn lsp_on_workspace_root_changed(&self, root: Option<PathBuf>) {
        self.lsp.opened.borrow_mut().clear();
        self.lsp.logged_errors.borrow_mut().clear();
        self.ext_plugins.lsp.set_workspace_root(root);
        self.lsp_sync_all_open_buffers();
    }

    /// Wires per-buffer LSP hooks (auto-completion, Ctrl+Click definition, hover dwell, `didChange`
    /// sync, and live diagnostics merging) inside the buffer's reactive scope.
    pub(crate) fn attach_buffer_lsp_hooks(
        &self,
        buf_key: &Rc<RefCell<(String, Option<PathBuf>)>>,
        editor: &CodeEditorState,
        last_local_diags: &Rc<RefCell<Vec<Diagnostic>>>,
    ) {
        // 1. Open document immediately on its LSP server if already configured.
        if let Some(path) = buf_key.borrow().1.clone() {
            let _ = self.ensure_lsp_open(&path, editor);
        }

        // 2. Debounced `didChange` sync whenever buffer text changes.
        let change_timer: Rc<RefCell<Option<TaskHandle>>> = Rc::new(RefCell::new(None));
        {
            let ws_chg = self.clone();
            let key_chg = Rc::clone(buf_key);
            let ed_chg = editor.clone();
            let timer_chg = Rc::clone(&change_timer);
            watch(
                move || ed_chg.content_version.get(),
                move |_| {
                    if let Some(prev) = timer_chg.borrow_mut().take() {
                        prev.cancel();
                    }
                    let ws_run = ws_chg.clone();
                    let key_run = Rc::clone(&key_chg);
                    let ed_run = ed_chg.clone();
                    let handle = spawn_local(async move {
                        sleep(Duration::from_millis(120)).await;
                        let (buf_id, path_opt) = key_run.borrow().clone();
                        if let Some(path) = path_opt
                            && ws_run.buffers.borrow().contains_key(&buf_id)
                        {
                            let _ = ws_run.lsp_sync_change(&path, &ed_run);
                        }
                    });
                    *timer_chg.borrow_mut() = Some(handle);
                },
            );
        }

        // 3. Merge live LSP diagnostics whenever `LspManager::revision` advances.
        {
            let lsp_rev = self.ext_plugins.lsp.revision;
            let ws_diag = self.clone();
            let key_diag = Rc::clone(buf_key);
            let ed_diag = editor.clone();
            let local_diag = Rc::clone(last_local_diags);
            watch(
                move || lsp_rev.get(),
                move |_| {
                    let (buf_id, path_opt) = key_diag.borrow().clone();
                    let Some(path) = path_opt else {
                        return;
                    };
                    if !ws_diag.buffers.borrow().contains_key(&buf_id) {
                        return;
                    }
                    let merged = merge_local_and_lsp_diagnostics(
                        &ws_diag,
                        &path,
                        &ed_diag,
                        &local_diag.borrow(),
                    );
                    let changed = ed_diag.with_doc(|doc| doc.diagnostics() != merged.as_slice());
                    if changed {
                        ed_diag.set_diagnostics(merged);
                        ws_diag.sync_tabs();
                    }
                },
            );
        }

        // 4. Completion trigger (auto-trigger on typing/trigger-chars + manual Ctrl+Space).
        let comp_timer: Rc<RefCell<Option<TaskHandle>>> = Rc::new(RefCell::new(None));
        {
            let ws_comp = self.clone();
            let key_comp = Rc::clone(buf_key);
            let ed_comp = editor.clone();
            let timer_comp = Rc::clone(&comp_timer);
            editor.set_completion_trigger(move |trigger| {
                if let Some(prev) = timer_comp.borrow_mut().take() {
                    prev.cancel();
                }
                let (buf_id, path_opt) = key_comp.borrow().clone();
                let Some(path) = path_opt else {
                    return;
                };
                let (delay_ms, trigger_kind, trigger_char) = match trigger {
                    CompletionTrigger::Manual => (0_u64, 1_u8, None),
                    CompletionTrigger::PostAccept => (15_u64, 1_u8, None),
                    CompletionTrigger::Backspace => (90_u64, 1_u8, None),
                    CompletionTrigger::TypedChar(ch) => {
                        if ch.is_alphanumeric() || ch == '_' {
                            (85_u64, 1_u8, None)
                        } else if ch == ':' {
                            // In Rust/C++, avoid flashing noisy completions on the first `:` of `::`.
                            let is_double_colon = ed_comp.with_doc(|doc| {
                                let head = doc.primary_cursor().head;
                                let (line, col_b) = doc.byte_to_line_col(head);
                                let line_str = doc.line_str(line).unwrap_or("");
                                line_str
                                    .get(..col_b.min(line_str.len()))
                                    .is_some_and(|b| b.ends_with("::"))
                            });
                            if is_double_colon {
                                (15_u64, 2_u8, Some(String::from(":")))
                            } else {
                                return;
                            }
                        } else if ch == '(' || ch == ',' {
                            // Inside call arguments: offer local variables/symbols automatically.
                            (45_u64, 1_u8, None)
                        } else {
                            let ch_s = ch.to_string();
                            let is_server_trigger = ws_comp
                                .ext_plugins
                                .lsp
                                .active_client_for_path(&path)
                                .is_some_and(|c| c.trigger_characters().iter().any(|t| t == &ch_s));
                            if is_server_trigger || matches!(ch, '.' | '>' | '@' | '$' | '/') {
                                (15_u64, 2_u8, Some(ch_s))
                            } else {
                                return;
                            }
                        }
                    }
                };

                let ws_run = ws_comp.clone();
                let ed_run = ed_comp.clone();
                let run_now = move || {
                    if !ws_run.buffers.borrow().contains_key(&buf_id) {
                        return;
                    }
                    ws_run.request_lsp_completion_for(
                        &buf_id,
                        &path,
                        &ed_run,
                        trigger_kind,
                        trigger_char.as_deref(),
                    );
                };

                if delay_ms == 0 {
                    run_now();
                } else {
                    let handle = spawn_local(async move {
                        sleep(Duration::from_millis(delay_ms)).await;
                        run_now();
                    });
                    *timer_comp.borrow_mut() = Some(handle);
                }
            });
        }

        // 5. Pointer-dwell hover tooltips.
        {
            let ws_hov = self.clone();
            let key_hov = Rc::clone(buf_key);
            let ed_hov = editor.clone();
            editor.set_hover_request_handler(move |line, col_utf16, col_chars| {
                let (buf_id, path_opt) = key_hov.borrow().clone();
                let Some(path) = path_opt else {
                    return;
                };
                ws_hov.request_lsp_hover_for(&buf_id, &path, &ed_hov, line, col_utf16, col_chars);
            });
        }

        // 6. Ctrl+Click Go to Definition.
        {
            let ws_def = self.clone();
            let key_def = Rc::clone(buf_key);
            let ed_def = editor.clone();
            editor.set_ctrl_click_handler(move |line, col_utf16| {
                let (_, path_opt) = key_def.borrow().clone();
                let Some(path) = path_opt else {
                    return;
                };
                ws_def.request_lsp_definition_for(&path, &ed_def, line, col_utf16);
            });
        }

        on_cleanup(move || {
            if let Some(h) = change_timer.borrow_mut().take() {
                h.cancel();
            }
            if let Some(h) = comp_timer.borrow_mut().take() {
                h.cancel();
            }
        });
    }

    fn request_lsp_completion_for(
        &self,
        buf_id: &str,
        path: &Path,
        editor: &CodeEditorState,
        trigger_kind: u8,
        trigger_char: Option<&str>,
    ) {
        let Some(client) = self.lsp_sync_change(path, editor) else {
            return;
        };
        let (line, col_utf16) = editor.primary_cursor_utf16();
        let req_id = self.lsp.alloc_req_id();
        self.lsp
            .latest_comp_req
            .borrow_mut()
            .insert(buf_id.to_owned(), req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let bid = buf_id.to_owned();
        let _ = client.request_completion_with_context(
            path,
            line,
            col_utf16,
            trigger_kind,
            trigger_char,
            move |items| {
                push_ui_event(
                    &queue,
                    &seq,
                    LspUiEvent::Completion {
                        buffer_id: bid,
                        request_id: req_id,
                        req_line: line,
                        items,
                    },
                );
            },
        );
    }

    fn request_lsp_hover_for(
        &self,
        buf_id: &str,
        path: &Path,
        editor: &CodeEditorState,
        line: usize,
        col_utf16: usize,
        col_chars: usize,
    ) {
        let Some(client) = self.lsp_sync_change(path, editor) else {
            return;
        };
        let req_id = self.lsp.alloc_req_id();
        self.lsp
            .latest_hover_req
            .borrow_mut()
            .insert(buf_id.to_owned(), req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let bid = buf_id.to_owned();
        let _ = client.request_hover(path, line, col_utf16, move |text| {
            push_ui_event(
                &queue,
                &seq,
                LspUiEvent::Hover {
                    buffer_id: bid,
                    request_id: req_id,
                    line,
                    col_chars,
                    text,
                },
            );
        });
    }

    fn request_lsp_definition_for(
        &self,
        path: &Path,
        editor: &CodeEditorState,
        line: usize,
        col_utf16: usize,
    ) {
        let Some(client) = self.lsp_sync_change(path, editor) else {
            return;
        };
        let req_id = self.lsp.alloc_req_id();
        self.lsp.latest_def_req.set(req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let _ = client.request_definition(path, line, col_utf16, move |locations| {
            push_ui_event(
                &queue,
                &seq,
                LspUiEvent::Definition {
                    request_id: req_id,
                    locations,
                },
            );
        });
    }

    /// Triggers LSP completion immediately at the active editor's cursor (`Ctrl+Space`).
    pub fn trigger_lsp_completion(&self) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let Some(ref path) = buf.path else {
            return;
        };
        self.request_lsp_completion_for(&buf.id, path, &buf.editor, 1, None);
    }

    /// Triggers LSP hover documentation at the active editor's primary cursor.
    pub fn trigger_lsp_hover(&self) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let Some(ref path) = buf.path else {
            return;
        };
        let (line, col_utf16) = buf.editor.primary_cursor_utf16();
        let (_, col_chars) = buf.editor.with_doc(CodeDocument::primary_line_col_chars);
        self.request_lsp_hover_for(&buf.id, path, &buf.editor, line, col_utf16, col_chars);
    }

    /// Triggers LSP Go to Definition at the active editor's primary cursor (`F12` / `gd`).
    pub fn trigger_lsp_definition(&self) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let Some(ref path) = buf.path else {
            return;
        };
        let (line, col_utf16) = buf.editor.primary_cursor_utf16();
        self.request_lsp_definition_for(path, &buf.editor, line, col_utf16);
    }

    /// Opens the inline Rename Symbol modal prefilled with the identifier under the active cursor
    /// (`F2` / `<Space>rn`).
    pub fn trigger_lsp_rename_prompt(&self) -> bool {
        let Some(buf) = self.active_buffer() else {
            return false;
        };
        let Some(path) = buf.path.clone() else {
            self.notify_toast(
                ToastLevel::Info,
                "Save buffer to disk before renaming symbols via LSP",
            );
            return false;
        };
        let Some(old_name) = buf.editor.identifier_at_cursor() else {
            self.notify_toast(ToastLevel::Info, "Place cursor on a symbol to rename");
            return false;
        };
        let (line, col_utf16) = buf.editor.primary_cursor_utf16();
        self.open_prompt(
            FilePromptKind::RenameSymbol {
                path,
                line,
                col_utf16,
                old_name: old_name.clone(),
            },
            &old_name,
        );
        true
    }

    /// Dispatches an LSP `textDocument/rename` request for `path` at `(line, col_utf16)`.
    pub fn execute_lsp_rename(
        &self,
        path: &Path,
        line: usize,
        col_utf16: usize,
        new_name: &str,
    ) -> Result<(), String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(String::from("New symbol name cannot be empty"));
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err(String::from("Symbol name cannot contain spaces"));
        }
        let norm = normalize_path(path);
        let client = if let Some(buf) = self
            .buffers
            .borrow()
            .values()
            .find(|b| b.path.as_deref() == Some(norm.as_path()))
            .cloned()
        {
            self.lsp_sync_change(&norm, &buf.editor)
        } else {
            self.ext_plugins
                .lsp
                .client_for_path(&norm, None)
                .ok()
                .flatten()
        };
        let Some(client) = client else {
            return Err(String::from("No active LSP server for this file"));
        };
        let req_id = self.lsp.alloc_req_id();
        self.lsp.latest_rename_req.set(req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let new_name_owned = trimmed.to_owned();
        let new_name_ev = new_name_owned.clone();
        client
            .request_rename(&norm, line, col_utf16, &new_name_owned, move |result| {
                push_ui_event(
                    &queue,
                    &seq,
                    LspUiEvent::Rename {
                        request_id: req_id,
                        new_name: new_name_ev,
                        result,
                    },
                );
            })
            .map_err(|e| format!("LSP rename failed: {e}"))
    }

    /// Triggers LSP `textDocument/formatting` on the active buffer (`Alt+Shift+F` / `<Space>fm` /
    /// `format_on_save`). When `save_after` is true, persists formatted edits atomically to disk.
    pub fn trigger_lsp_format(&self, save_after: bool) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let Some(ref path) = buf.path else {
            if !save_after {
                self.notify_toast(ToastLevel::Info, "Save file first to format via LSP");
            }
            return;
        };
        let client = if save_after {
            self.ext_plugins.lsp.active_client_for_path(path)
        } else {
            self.lsp_sync_change(path, &buf.editor)
        };
        let Some(client) = client else {
            if !save_after {
                self.notify_toast(ToastLevel::Info, "No active LSP formatter for this file");
            }
            return;
        };
        let tab_size = self.tab_spaces.get_untracked().clamp(1, 16);
        let req_id = self.lsp.alloc_req_id();
        self.lsp
            .latest_format_req
            .borrow_mut()
            .insert(buf.id.clone(), req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let bid = buf.id.clone();
        let _ = client.request_formatting(path, tab_size, true, move |result| {
            push_ui_event(
                &queue,
                &seq,
                LspUiEvent::Formatting {
                    buffer_id: bid,
                    request_id: req_id,
                    save_after,
                    result,
                },
            );
        });
    }

    /// Triggers LSP `textDocument/codeAction` at the primary cursor/selection (`Ctrl+.` / `<Space>ca`).
    pub fn trigger_lsp_code_actions(&self) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let Some(ref path) = buf.path else {
            self.notify_toast(ToastLevel::Info, "Save file first for LSP code actions");
            return;
        };
        let Some(client) = self.lsp_sync_change(path, &buf.editor) else {
            self.notify_toast(ToastLevel::Info, "No active LSP server for this file");
            return;
        };
        let (sl, sc, el, ec) = buf.editor.primary_selection_utf16_range();
        let req_id = self.lsp.alloc_req_id();
        self.lsp.latest_code_action_req.set(req_id);
        let (queue, seq) = self.lsp.push_event_sender();
        let bid = buf.id.clone();
        let _ = client.request_code_action(path, sl, sc, el, ec, move |actions| {
            push_ui_event(
                &queue,
                &seq,
                LspUiEvent::CodeActions {
                    buffer_id: bid,
                    request_id: req_id,
                    actions,
                },
            );
        });
    }

    /// Jumps to the next (`next == true`, `]d`) or previous (`next == false`, `[d`) diagnostic in
    /// the active buffer, wrapping cleanly at document boundaries.
    pub fn jump_diagnostic(&self, next: bool) -> bool {
        let Some(buf) = self.active_buffer() else {
            return false;
        };
        let diags = buf.editor.diagnostics();
        if diags.is_empty() {
            self.notify_toast(ToastLevel::Info, "No diagnostics in current buffer");
            return false;
        }
        let mut starts: Vec<usize> = diags.iter().map(|d| d.range.start).collect();
        starts.sort_unstable();
        starts.dedup();
        let head = buf.editor.with_doc(|d| d.primary_cursor().head);
        let target = if next {
            starts
                .iter()
                .copied()
                .find(|&s| s > head)
                .unwrap_or(starts[0])
        } else {
            starts
                .iter()
                .rev()
                .copied()
                .find(|&s| s < head)
                .unwrap_or(*starts.last().unwrap_or(&0))
        };
        buf.editor.jump_to_byte(target);
        if let Some(diag) = diags.iter().find(|d| d.range.start == target) {
            let (line, col_chars) = buf.editor.with_doc(CodeDocument::primary_line_col_chars);
            buf.editor.show_hover(diag.message.clone(), line, col_chars);
        }
        true
    }

    /// Applies an LSP [`LspWorkspaceEdit`] across both open editor buffers (in single undoable
    /// transactions) and closed workspace files on disk. Returns `(files_touched, edits_applied)`.
    pub fn apply_workspace_edit(&self, edit: LspWorkspaceEdit) -> (usize, usize) {
        let mut files_touched = 0_usize;
        let mut edits_applied = 0_usize;

        for (raw_path, text_edits) in edit.file_edits {
            if text_edits.is_empty() {
                continue;
            }
            let norm = normalize_path(&raw_path);
            let open_buf = self
                .buffers
                .borrow()
                .values()
                .find(|b| b.path.as_deref() == Some(norm.as_path()))
                .cloned();
            if let Some(buf) = open_buf {
                let converted: Vec<CompletionEdit> = text_edits
                    .into_iter()
                    .map(lsp_edit_to_completion_edit)
                    .collect();
                let applied = buf.editor.apply_lsp_edits(&converted);
                if applied > 0 {
                    files_touched += 1;
                    edits_applied += applied;
                    let _ = self.lsp_sync_change(&norm, &buf.editor);
                }
            } else if norm.is_file()
                && let Ok(content) = read_text_file(&norm)
                && let Some((updated, count)) = apply_lsp_edits_to_string(&content, &text_edits)
                && count > 0
                && atomic_write_file(&norm, &updated).is_ok()
            {
                files_touched += 1;
                edits_applied += count;
            }
        }
        if files_touched > 0 {
            self.sync_tabs();
        }
        (files_touched, edits_applied)
    }

    fn drain_lsp_events(&self) {
        let events: Vec<LspUiEvent> = self
            .lsp
            .pending_events
            .lock()
            .ok()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();

        for ev in events {
            match ev {
                LspUiEvent::Completion {
                    buffer_id,
                    request_id,
                    req_line,
                    items,
                } => {
                    if self.lsp.latest_comp_req.borrow().get(&buffer_id).copied()
                        != Some(request_id)
                    {
                        continue;
                    }
                    if self.active_id.get_untracked().as_deref() != Some(buffer_id.as_str()) {
                        continue;
                    }
                    let Some(buf) = self.buffers.borrow().get(&buffer_id).cloned() else {
                        continue;
                    };
                    let (cur_line, anchor_col_chars, replace_start_byte, prefix) =
                        buf.editor.identifier_prefix_at_cursor();
                    if cur_line != req_line {
                        continue;
                    }
                    let converted: Vec<CompletionItem> = items
                        .into_iter()
                        .map(|it| CompletionItem {
                            label: it.label,
                            kind: CompletionKind::from_lsp(it.kind),
                            detail: it.detail,
                            documentation: it.documentation,
                            insert_text: it.insert_text,
                            is_snippet: it.is_snippet,
                            filter_text: it.filter_text,
                            sort_text: it.sort_text,
                            text_edit: it.text_edit.map(lsp_edit_to_completion_edit),
                            additional_text_edits: it
                                .additional_text_edits
                                .into_iter()
                                .map(lsp_edit_to_completion_edit)
                                .collect(),
                        })
                        .collect();
                    buf.editor.show_completions(
                        converted,
                        cur_line,
                        anchor_col_chars,
                        replace_start_byte,
                        prefix,
                    );
                }
                LspUiEvent::Hover {
                    buffer_id,
                    request_id,
                    line,
                    col_chars,
                    text,
                } => {
                    if self.lsp.latest_hover_req.borrow().get(&buffer_id).copied()
                        != Some(request_id)
                    {
                        continue;
                    }
                    if self.active_id.get_untracked().as_deref() != Some(buffer_id.as_str()) {
                        continue;
                    }
                    let Some(buf) = self.buffers.borrow().get(&buffer_id).cloned() else {
                        continue;
                    };
                    if let Some(txt) = text {
                        buf.editor.show_hover(txt, line, col_chars);
                    } else {
                        buf.editor.dismiss_hover();
                    }
                }
                LspUiEvent::Definition {
                    request_id,
                    locations,
                } => {
                    if self.lsp.latest_def_req.get() != request_id {
                        continue;
                    }
                    let Some(loc) = locations.into_iter().next() else {
                        self.log("[lsp] No definition found".to_owned());
                        continue;
                    };
                    if loc.path.is_file() {
                        match self.open_path(&loc.path) {
                            Ok(id) => {
                                if let Some(buf) = self.buffers.borrow().get(&id).cloned() {
                                    buf.editor.jump_to_utf16(loc.line, loc.col);
                                }
                            }
                            Err(err) => self.log(format!("[lsp] Failed to open definition: {err}")),
                        }
                    }
                }
                LspUiEvent::Rename {
                    request_id,
                    new_name,
                    result,
                } => {
                    if self.lsp.latest_rename_req.get() != request_id {
                        continue;
                    }
                    match result {
                        Ok(ws_edit) => {
                            let (files, edits) = self.apply_workspace_edit(ws_edit);
                            if edits > 0 {
                                let msg = format!(
                                    "Renamed to `{new_name}` ({edits} edit(s) in {files} file(s))"
                                );
                                self.log(format!("[lsp] {msg}"));
                                self.notify_toast(ToastLevel::Success, msg);
                            } else {
                                self.notify_toast(ToastLevel::Info, "LSP rename returned no edits");
                            }
                        }
                        Err(err) => {
                            self.log(format!("[lsp] Rename failed: {err}"));
                            self.notify_toast(ToastLevel::Danger, format!("Rename failed: {err}"));
                        }
                    }
                }
                LspUiEvent::Formatting {
                    buffer_id,
                    request_id,
                    save_after,
                    result,
                } => {
                    if self.lsp.latest_format_req.borrow().get(&buffer_id).copied()
                        != Some(request_id)
                    {
                        continue;
                    }
                    let Some(buf) = self.buffers.borrow().get(&buffer_id).cloned() else {
                        continue;
                    };
                    match result {
                        Ok(edits) => {
                            let converted: Vec<CompletionEdit> =
                                edits.into_iter().map(lsp_edit_to_completion_edit).collect();
                            let applied = buf.editor.apply_lsp_edits(&converted);
                            if applied > 0 {
                                if save_after
                                    && let Some(ref path) = buf.path
                                    && let Err(e) = self.write_buffer_direct_no_format(&buf, path)
                                {
                                    self.log(format!("[lsp] Format-on-save write failed: {e}"));
                                    self.notify_toast(ToastLevel::Danger, e);
                                } else if !save_after {
                                    self.notify_toast(
                                        ToastLevel::Success,
                                        format!("Formatted ({applied} edit(s))"),
                                    );
                                }
                            } else if !save_after {
                                self.notify_toast(ToastLevel::Info, "Document already formatted");
                            }
                        }
                        Err(err) => {
                            self.log(format!("[lsp] Formatting failed: {err}"));
                            if !save_after {
                                self.notify_toast(
                                    ToastLevel::Danger,
                                    format!("Format failed: {err}"),
                                );
                            }
                        }
                    }
                }
                LspUiEvent::CodeActions {
                    buffer_id,
                    request_id,
                    actions,
                } => {
                    if self.lsp.latest_code_action_req.get() != request_id {
                        continue;
                    }
                    if self.active_id.get_untracked().as_deref() != Some(buffer_id.as_str()) {
                        continue;
                    }
                    let Some(buf) = self.buffers.borrow().get(&buffer_id).cloned() else {
                        continue;
                    };
                    if actions.is_empty() {
                        self.notify_toast(ToastLevel::Info, "No LSP code actions available");
                        continue;
                    }
                    let mut menu_items = Vec::with_capacity(actions.len());
                    for action in actions {
                        let ws_act = self.clone();
                        let title = action.title;
                        let title_toast = title.clone();
                        let edit_opt = action.edit;
                        let mut item = ContextMenuItem::action(title, move || {
                            if let Some(ref edit) = edit_opt {
                                let (files, edits) = ws_act.apply_workspace_edit(edit.clone());
                                ws_act.notify_toast(
                                    ToastLevel::Success,
                                    format!(
                                        "Applied `{title_toast}` ({edits} edit(s), {files} file(s))"
                                    ),
                                );
                            } else {
                                ws_act.notify_toast(
                                    ToastLevel::Info,
                                    format!("Action `{title_toast}` has no direct workspace edit"),
                                );
                            }
                            ws_act.focus_editor();
                        })
                        .icon(Icon::Code);
                        if action.is_preferred {
                            item = item.shortcut("★");
                        }
                        menu_items.push(item);
                    }
                    let (ln1, col1) = buf.editor.cursor_line_col.get_untracked();
                    let lh = (self.editor_font_size.get_untracked() * 1.56)
                        .round()
                        .max(10.0);
                    let scroll_y = buf.editor.scroll_y.get_untracked();
                    let sidebar_x = if self.sidebar_open.get_untracked() {
                        self.sidebar_width.get_untracked() + 48.0
                    } else {
                        48.0
                    };
                    let x = (sidebar_x + 56.0 + (col1.saturating_sub(1) as f32) * 8.0)
                        .clamp(120.0, 820.0);
                    let y = (110.0 + ((ln1.saturating_sub(1) as f32) * lh - scroll_y))
                        .clamp(110.0, 520.0);
                    self.context_menu.open_at(Point::new(x, y), menu_items);
                }
            }
        }
    }
}

fn lsp_edit_to_completion_edit(te: LspTextEdit) -> CompletionEdit {
    CompletionEdit {
        start_line: te.start_line,
        start_col_utf16: te.start_col,
        end_line: te.end_line,
        end_col_utf16: te.end_col,
        new_text: te.new_text,
    }
}

/// Applies UTF-16 LSP [`LspTextEdit`]s directly to a closed disk file string.
fn apply_lsp_edits_to_string(text: &str, edits: &[LspTextEdit]) -> Option<(String, usize)> {
    if edits.is_empty() {
        return None;
    }
    let mut line_starts = vec![0_usize];
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx + 1);
        }
    }
    let utf16_to_byte = |line: usize, col_utf16: usize| -> usize {
        if line >= line_starts.len() {
            return text.len();
        }
        let start = line_starts[line];
        let mut end = line_starts.get(line + 1).copied().unwrap_or(text.len());
        if end > start && text.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        let slice = &text[start..end];
        let mut u16_acc = 0_usize;
        for (b_idx, ch) in slice.char_indices() {
            if u16_acc >= col_utf16 {
                return start + b_idx;
            }
            u16_acc += ch.len_utf16();
        }
        end
    };

    let mut byte_edits: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let s = utf16_to_byte(e.start_line, e.start_col);
            let end = utf16_to_byte(e.end_line, e.end_col).max(s);
            (s, end, e.new_text.as_str())
        })
        .collect();
    byte_edits.sort_by_key(|&(s, e, _)| (s, e));

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0_usize;
    let mut applied = 0_usize;
    for (s, e, replacement) in byte_edits {
        if s < cursor {
            continue;
        }
        if &text[s..e] == replacement {
            continue;
        }
        out.push_str(&text[cursor..s]);
        out.push_str(replacement);
        cursor = e;
        applied += 1;
    }
    if applied == 0 {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some((out, applied))
}

/// Merges local static plugin diagnostics with live external LSP diagnostics converted into
/// `CodeDocument` byte ranges.
pub(crate) fn merge_local_and_lsp_diagnostics(
    ws: &Workspace,
    path: &Path,
    editor: &CodeEditorState,
    local: &[Diagnostic],
) -> Vec<Diagnostic> {
    let lsp_raw = ws.ext_plugins.lsp.diagnostics_for(path);
    if lsp_raw.is_empty() {
        return local.to_vec();
    }
    let text_len = editor.with_doc(|d| d.text().len());
    let mut merged = Vec::with_capacity(lsp_raw.len() + local.len());
    for d in lsp_raw {
        let start = editor.utf16_to_byte(d.line, d.col).min(text_len);
        let mut end = editor.utf16_to_byte(d.end_line, d.end_col).min(text_len);
        if end <= start && start < text_len {
            // Ensure zero-width diagnostics still draw a visible squiggle over one character.
            end = editor.with_doc(|doc| {
                let s = doc.text();
                s.get(start..)
                    .and_then(|tail| tail.chars().next())
                    .map_or(start, |ch| (start + ch.len_utf8()).min(text_len))
            });
        }
        let severity = match d.severity {
            1 => DiagnosticSeverity::Error,
            2 => DiagnosticSeverity::Warning,
            _ => DiagnosticSeverity::Info,
        };
        let message = match d.source {
            Some(ref src) if !src.is_empty() => format!("[{src}] {}", d.message),
            _ => d.message,
        };
        merged.push(Diagnostic {
            range: start..end.max(start),
            severity,
            message,
        });
    }
    merged.extend(local.iter().cloned());
    merged
}
