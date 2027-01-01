//! Native multi-threaded **Language Server Protocol (LSP)** client over `stdin`/`stdout`
//! JSON-RPC 2.0 (`Content-Length` framing).
//!
//! Runs completely off the UI thread: any existing LSP server (`rust-analyzer`, `clangd`,
//! `pyright-langserver`, `typescript-language-server`, `iney-lsp`, etc.) can be declared in a
//! plugin's `plugin.toml` and connected live without recompiling the IDE.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use iney_reactive::{Signal, SignalSender, create_signal};

use crate::json_lite::{JsonValue, parse_json};
use crate::manifest::LspServerSpec;

/// Lifecycle state of a managed stdio LSP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspStatus {
    Stopped,
    Starting,
    Ready { server_name: String },
    Error(String),
}

/// One diagnostic published by an external LSP server (`textDocument/publishDiagnostics`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    /// `1 = Error`, `2 = Warning`, `3 = Info`, `4 = Hint` (per LSP spec).
    pub severity: u8,
    pub message: String,
    pub source: Option<String>,
}

/// A single LSP text replacement edit (0-based line and UTF-16 character offsets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspTextEdit {
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub new_text: String,
}

/// One completion item returned by `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCompletionItem {
    pub label: String,
    /// LSP `CompletionItemKind` (`1..=25`, e.g. `2 = Method`, `3 = Function`, `6 = Variable`, `14 = Keyword`).
    pub kind: Option<u8>,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub insert_text: Option<String>,
    /// `true` when `insertTextFormat == 2` (LSP snippet containing `$1`, `${1:arg}`, `$0` tabstops).
    pub is_snippet: bool,
    pub filter_text: Option<String>,
    pub sort_text: Option<String>,
    pub text_edit: Option<LspTextEdit>,
    /// Optional auxiliary edits (e.g. `rust-analyzer` auto-imports).
    pub additional_text_edits: Vec<LspTextEdit>,
}

/// One navigation target returned by `textDocument/definition`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    /// 0-based line index.
    pub line: usize,
    /// 0-based UTF-16 character column.
    pub col: usize,
}

/// Multi-file edits returned by `textDocument/rename` or `textDocument/codeAction`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LspWorkspaceEdit {
    pub file_edits: Vec<(PathBuf, Vec<LspTextEdit>)>,
}

/// One code action (quick fix, import, refactor) returned by `textDocument/codeAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub is_preferred: bool,
    pub edit: Option<LspWorkspaceEdit>,
}

type PendingCallback = Box<dyn FnOnce(Result<JsonValue, String>) + Send + 'static>;

struct SendState {
    writer_tx: Option<mpsc::Sender<String>>,
    initialized: bool,
    pre_init_queue: Vec<String>,
}

struct SharedClientState {
    send_state: Mutex<SendState>,
    pending: Mutex<HashMap<u64, PendingCallback>>,
    diagnostics: Mutex<HashMap<String, Vec<LspDiagnostic>>>,
    status: Mutex<LspStatus>,
    trigger_characters: Mutex<Vec<String>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    rev_sender: Option<SignalSender<u64>>,
}

impl SharedClientState {
    fn notify_ui(&self) {
        if let Some(ref sender) = self.rev_sender {
            sender.update(|r| *r = r.wrapping_add(1));
        }
    }

    fn encode_frame(payload: &JsonValue) -> String {
        let json = payload.to_json_string();
        let mut frame = String::with_capacity(json.len() + 32);
        let _ = write!(frame, "Content-Length: {}\r\n\r\n", json.len());
        frame.push_str(&json);
        frame
    }

    /// Sends a JSON-RPC frame directly to the writer thread without waiting for `initialized`.
    /// Used for `initialize`, `initialized`, `shutdown`, `exit`, and server-request replies.
    fn send_frame_immediate(&self, payload: &JsonValue) -> Result<(), String> {
        let frame = Self::encode_frame(payload);
        let guard = self
            .send_state
            .lock()
            .map_err(|_| String::from("LSP writer lock poisoned"))?;
        let Some(tx) = guard.writer_tx.as_ref() else {
            return Err(String::from("LSP server process is not running"));
        };
        tx.send(frame)
            .map_err(|_| String::from("LSP writer thread disconnected"))
    }

    /// Sends a JSON-RPC frame, buffering it until the `initialize` / `initialized` handshake
    /// completes so early `didOpen` / completion calls never race with server startup.
    fn send_frame(&self, payload: &JsonValue) -> Result<(), String> {
        let frame = Self::encode_frame(payload);
        let mut guard = self
            .send_state
            .lock()
            .map_err(|_| String::from("LSP writer lock poisoned"))?;
        let Some(tx) = guard.writer_tx.as_ref() else {
            return Err(String::from("LSP server process is not running"));
        };
        if !guard.initialized {
            guard.pre_init_queue.push(frame);
            return Ok(());
        }
        tx.send(frame)
            .map_err(|_| String::from("LSP writer thread disconnected"))
    }

    fn mark_initialized_and_flush(&self, initialized_payload: &JsonValue) {
        let init_frame = Self::encode_frame(initialized_payload);
        if let Ok(mut guard) = self.send_state.lock() {
            guard.initialized = true;
            let queued = std::mem::take(&mut guard.pre_init_queue);
            if let Some(ref tx) = guard.writer_tx {
                let _ = tx.send(init_frame);
                for frame in queued {
                    let _ = tx.send(frame);
                }
            }
        }
    }

    fn fail_all_pending(&self, reason: &str) {
        if let Ok(mut guard) = self.send_state.lock() {
            guard.pre_init_queue.clear();
        }
        let callbacks: Vec<PendingCallback> = self
            .pending
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, cb)| cb).collect())
            .unwrap_or_default();
        for cb in callbacks {
            cb(Err(reason.to_owned()));
        }
    }
}

/// Live connection to a single external LSP process speaking JSON-RPC 2.0 over stdio.
pub struct LspClient {
    pub spec: LspServerSpec,
    shared: Arc<SharedClientState>,
    child: Mutex<Option<Child>>,
    reader_thread: Mutex<Option<JoinHandle<()>>>,
    writer_thread: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for LspClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspClient")
            .field("id", &self.spec.id)
            .field("command", &self.spec.command)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl LspClient {
    /// Spawns `spec.command` with piped `stdin`/`stdout`, starts the background reader thread,
    /// and sends the LSP `initialize` handshake asynchronously.
    pub fn spawn(
        spec: LspServerSpec,
        root_dir: Option<&Path>,
        init_options: Option<JsonValue>,
        rev_sender: Option<SignalSender<u64>>,
    ) -> Result<Arc<Self>, String> {
        let mut child = spawn_lsp_process(&spec, root_dir)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("LSP `{}` missing stdin pipe", spec.command))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("LSP `{}` missing stdout pipe", spec.command))?;

        let (writer_tx, writer_rx) = mpsc::channel::<String>();
        let writer = thread::Builder::new()
            .name(format!("iney-lsp-tx-{}", spec.id))
            .spawn(move || writer_loop(stdin, &writer_rx))
            .map_err(|e| format!("failed to spawn LSP writer thread: {e}"))?;

        let shared = Arc::new(SharedClientState {
            send_state: Mutex::new(SendState {
                writer_tx: Some(writer_tx),
                initialized: false,
                pre_init_queue: Vec::new(),
            }),
            pending: Mutex::new(HashMap::new()),
            diagnostics: Mutex::new(HashMap::new()),
            status: Mutex::new(LspStatus::Starting),
            trigger_characters: Mutex::new(vec![String::from("."), String::from(":")]),
            next_id: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            rev_sender,
        });

        let reader_shared = Arc::clone(&shared);
        let reader = thread::Builder::new()
            .name(format!("iney-lsp-{}", spec.id))
            .spawn(move || reader_loop(stdout, &reader_shared))
            .map_err(|e| format!("failed to spawn LSP reader thread: {e}"))?;

        let client = Arc::new(Self {
            spec,
            shared,
            child: Mutex::new(Some(child)),
            reader_thread: Mutex::new(Some(reader)),
            writer_thread: Mutex::new(Some(writer)),
        });

        // Kick off LSP initialize handshake immediately.
        let root_uri = root_dir.map(path_to_file_uri);
        let workspace_folders = match (root_dir, &root_uri) {
            (Some(dir), Some(uri)) => {
                let name = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace");
                JsonValue::Array(vec![JsonValue::object([
                    ("uri", JsonValue::str(uri.clone())),
                    ("name", JsonValue::str(name)),
                ])])
            }
            _ => JsonValue::Null,
        };
        let mut init_params = vec![
            ("processId", JsonValue::u64(u64::from(std::process::id()))),
            (
                "rootUri",
                root_uri.map_or(JsonValue::Null, JsonValue::String),
            ),
            ("workspaceFolders", workspace_folders),
            (
                "clientInfo",
                JsonValue::object([
                    ("name", JsonValue::str("Iney Studio")),
                    ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
                ]),
            ),
            (
                "capabilities",
                JsonValue::object([
                    (
                        "workspace",
                        JsonValue::object([("workspaceFolders", JsonValue::Bool(true))]),
                    ),
                    (
                        "textDocument",
                        JsonValue::object([
                            (
                                "synchronization",
                                JsonValue::object([
                                    ("dynamicRegistration", JsonValue::Bool(false)),
                                    ("didSave", JsonValue::Bool(true)),
                                    ("willSave", JsonValue::Bool(false)),
                                ]),
                            ),
                            (
                                "publishDiagnostics",
                                JsonValue::object([("relatedInformation", JsonValue::Bool(true))]),
                            ),
                            (
                                "hover",
                                JsonValue::object([(
                                    "contentFormat",
                                    JsonValue::Array(vec![
                                        JsonValue::str("markdown"),
                                        JsonValue::str("plaintext"),
                                    ]),
                                )]),
                            ),
                            (
                                "completion",
                                JsonValue::object([(
                                    "completionItem",
                                    JsonValue::object([
                                        ("snippetSupport", JsonValue::Bool(true)),
                                        ("commitCharactersSupport", JsonValue::Bool(false)),
                                        (
                                            "documentationFormat",
                                            JsonValue::Array(vec![
                                                JsonValue::str("markdown"),
                                                JsonValue::str("plaintext"),
                                            ]),
                                        ),
                                        ("deprecatedSupport", JsonValue::Bool(false)),
                                        ("preselectSupport", JsonValue::Bool(false)),
                                    ]),
                                )]),
                            ),
                            (
                                "definition",
                                JsonValue::object([("linkSupport", JsonValue::Bool(true))]),
                            ),
                            (
                                "rename",
                                JsonValue::object([("prepareSupport", JsonValue::Bool(false))]),
                            ),
                            ("formatting", JsonValue::empty_object()),
                            (
                                "codeAction",
                                JsonValue::object([(
                                    "codeActionLiteralSupport",
                                    JsonValue::object([(
                                        "codeActionKind",
                                        JsonValue::object([(
                                            "valueSet",
                                            JsonValue::Array(vec![
                                                JsonValue::str("quickfix"),
                                                JsonValue::str("refactor"),
                                                JsonValue::str("source"),
                                                JsonValue::str("source.organizeImports"),
                                            ]),
                                        )]),
                                    )]),
                                )]),
                            ),
                        ]),
                    ),
                ]),
            ),
        ];
        if let Some(opts) = init_options {
            init_params.push(("initializationOptions", opts));
        }

        let shared_init = Arc::clone(&client.shared);
        let fallback_name = client.spec.id.clone();
        client.request_immediate(
            "initialize",
            JsonValue::object(init_params),
            move |res| match res {
                Ok(val) => {
                    let srv_name = val
                        .get("serverInfo")
                        .and_then(|s| s.get("name"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or(&fallback_name)
                        .to_owned();
                    if let Some(triggers) = val
                        .get("capabilities")
                        .and_then(|c| c.get("completionProvider"))
                        .and_then(|cp| cp.get("triggerCharacters"))
                        .and_then(JsonValue::as_array)
                    {
                        let parsed: Vec<String> = triggers
                            .iter()
                            .filter_map(JsonValue::as_str)
                            .map(str::to_owned)
                            .collect();
                        if !parsed.is_empty()
                            && let Ok(mut tc) = shared_init.trigger_characters.lock()
                        {
                            *tc = parsed;
                        }
                    }
                    if let Ok(mut st) = shared_init.status.lock() {
                        *st = LspStatus::Ready {
                            server_name: srv_name,
                        };
                    }
                    shared_init.mark_initialized_and_flush(&JsonValue::object([
                        ("jsonrpc", JsonValue::str("2.0")),
                        ("method", JsonValue::str("initialized")),
                        ("params", JsonValue::empty_object()),
                    ]));
                    shared_init.notify_ui();
                }
                Err(err) => {
                    if let Ok(mut st) = shared_init.status.lock() {
                        *st = LspStatus::Error(err.clone());
                    }
                    shared_init.fail_all_pending(&err);
                    shared_init.notify_ui();
                }
            },
        )?;

        Ok(client)
    }

    /// Current lifecycle status of this LSP client.
    #[must_use]
    pub fn status(&self) -> LspStatus {
        self.shared
            .status
            .lock()
            .map_or(LspStatus::Stopped, |g| g.clone())
    }

    /// Completion trigger characters advertised by the server (e.g. `[".", ":"]`).
    #[must_use]
    pub fn trigger_characters(&self) -> Vec<String> {
        self.shared.trigger_characters.lock().map_or_else(
            |_| vec![String::from("."), String::from(":")],
            |g| g.clone(),
        )
    }

    fn request_immediate(
        &self,
        method: &str,
        params: JsonValue,
        on_reply: impl FnOnce(Result<JsonValue, String>) + Send + 'static,
    ) -> Result<u64, String> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = self.shared.pending.lock() {
            map.insert(id, Box::new(on_reply));
        }
        let msg = JsonValue::object([
            ("jsonrpc", JsonValue::str("2.0")),
            ("id", JsonValue::u64(id)),
            ("method", JsonValue::str(method)),
            ("params", params),
        ]);
        if let Err(err) = self.shared.send_frame_immediate(&msg) {
            if let Ok(mut map) = self.shared.pending.lock() {
                let _ = map.remove(&id);
            }
            return Err(err);
        }
        Ok(id)
    }

    /// Sends a JSON-RPC request and registers `on_reply` to run on the reader thread when answered.
    pub fn request(
        &self,
        method: &str,
        params: JsonValue,
        on_reply: impl FnOnce(Result<JsonValue, String>) + Send + 'static,
    ) -> Result<u64, String> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = self.shared.pending.lock() {
            map.insert(id, Box::new(on_reply));
        }
        let msg = JsonValue::object([
            ("jsonrpc", JsonValue::str("2.0")),
            ("id", JsonValue::u64(id)),
            ("method", JsonValue::str(method)),
            ("params", params),
        ]);
        if let Err(err) = self.shared.send_frame(&msg) {
            if let Ok(mut map) = self.shared.pending.lock() {
                let _ = map.remove(&id);
            }
            return Err(err);
        }
        Ok(id)
    }

    /// Sends a JSON-RPC notification (no response expected).
    pub fn notify(&self, method: &str, params: JsonValue) -> Result<(), String> {
        let msg = JsonValue::object([
            ("jsonrpc", JsonValue::str("2.0")),
            ("method", JsonValue::str(method)),
            ("params", params),
        ]);
        self.shared.send_frame(&msg)
    }

    /// Sends `textDocument/didOpen`.
    pub fn did_open(
        &self,
        path: &Path,
        language_id: &str,
        version: i64,
        text: &str,
    ) -> Result<(), String> {
        self.notify(
            "textDocument/didOpen",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([
                    ("uri", JsonValue::str(path_to_file_uri(path))),
                    ("languageId", JsonValue::str(language_id)),
                    ("version", JsonValue::i64(version)),
                    ("text", JsonValue::str(text)),
                ]),
            )]),
        )
    }

    /// Sends full-text `textDocument/didChange`.
    pub fn did_change(&self, path: &Path, version: i64, text: &str) -> Result<(), String> {
        self.notify(
            "textDocument/didChange",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([
                        ("uri", JsonValue::str(path_to_file_uri(path))),
                        ("version", JsonValue::i64(version)),
                    ]),
                ),
                (
                    "contentChanges",
                    JsonValue::Array(vec![JsonValue::object([("text", JsonValue::str(text))])]),
                ),
            ]),
        )
    }

    /// Sends `textDocument/didSave`.
    pub fn did_save(&self, path: &Path, text: &str) -> Result<(), String> {
        self.notify(
            "textDocument/didSave",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                ("text", JsonValue::str(text)),
            ]),
        )
    }

    /// Sends `textDocument/didClose`.
    pub fn did_close(&self, path: &Path) -> Result<(), String> {
        self.notify(
            "textDocument/didClose",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
            )]),
        )
    }

    /// Requests hover markdown/plain text at 0-based `(line, character)`.
    pub fn request_hover(
        &self,
        path: &Path,
        line: usize,
        character: usize,
        on_hover: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Result<(), String> {
        let _ = self.request(
            "textDocument/hover",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u64(line as u64)),
                        ("character", JsonValue::u64(character as u64)),
                    ]),
                ),
            ]),
            move |res| {
                let text = res.ok().and_then(|v| {
                    let contents = v.get("contents")?;
                    extract_hover_contents(contents)
                });
                on_hover(text);
            },
        )?;
        Ok(())
    }

    /// Requests completions at 0-based `(line, character)`.
    pub fn request_completion(
        &self,
        path: &Path,
        line: usize,
        character: usize,
        on_items: impl FnOnce(Vec<LspCompletionItem>) + Send + 'static,
    ) -> Result<(), String> {
        self.request_completion_with_context(path, line, character, 1, None, on_items)
    }

    /// Requests completions at 0-based `(line, character)` with explicit LSP `CompletionContext`
    /// (`trigger_kind`: `1 = Invoked`, `2 = TriggerCharacter`, `3 = TriggerForIncompleteCompletions`).
    pub fn request_completion_with_context(
        &self,
        path: &Path,
        line: usize,
        character: usize,
        trigger_kind: u8,
        trigger_character: Option<&str>,
        on_items: impl FnOnce(Vec<LspCompletionItem>) + Send + 'static,
    ) -> Result<(), String> {
        let mut ctx_fields = vec![("triggerKind", JsonValue::u64(u64::from(trigger_kind)))];
        if let Some(tc) = trigger_character {
            ctx_fields.push(("triggerCharacter", JsonValue::str(tc)));
        }
        let _ = self.request(
            "textDocument/completion",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u64(line as u64)),
                        ("character", JsonValue::u64(character as u64)),
                    ]),
                ),
                ("context", JsonValue::object(ctx_fields)),
            ]),
            move |res| {
                let mut out = Vec::new();
                if let Ok(val) = res {
                    let arr = val
                        .as_array()
                        .or_else(|| val.get("items").and_then(JsonValue::as_array));
                    if let Some(items) = arr {
                        for item in items {
                            if let Some(parsed) = parse_completion_item(item) {
                                out.push(parsed);
                            }
                        }
                    }
                }
                on_items(out);
            },
        )?;
        Ok(())
    }

    /// Requests go-to-definition locations (`textDocument/definition`) at 0-based `(line, character)`.
    pub fn request_definition(
        &self,
        path: &Path,
        line: usize,
        character: usize,
        on_locations: impl FnOnce(Vec<LspLocation>) + Send + 'static,
    ) -> Result<(), String> {
        let _ = self.request(
            "textDocument/definition",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u64(line as u64)),
                        ("character", JsonValue::u64(character as u64)),
                    ]),
                ),
            ]),
            move |res| {
                let mut out = Vec::new();
                if let Ok(val) = res {
                    if let Some(arr) = val.as_array() {
                        for entry in arr {
                            if let Some(loc) = parse_location_entry(entry) {
                                out.push(loc);
                            }
                        }
                    } else if let Some(loc) = parse_location_entry(&val) {
                        out.push(loc);
                    }
                }
                on_locations(out);
            },
        )?;
        Ok(())
    }

    /// Requests symbol rename across the workspace (`textDocument/rename`).
    pub fn request_rename(
        &self,
        path: &Path,
        line: usize,
        character: usize,
        new_name: &str,
        on_edit: impl FnOnce(Result<LspWorkspaceEdit, String>) + Send + 'static,
    ) -> Result<(), String> {
        let _ = self.request(
            "textDocument/rename",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u64(line as u64)),
                        ("character", JsonValue::u64(character as u64)),
                    ]),
                ),
                ("newName", JsonValue::str(new_name)),
            ]),
            move |res| match res {
                Ok(val) => {
                    if val == JsonValue::Null {
                        on_edit(Ok(LspWorkspaceEdit::default()));
                    } else {
                        on_edit(Ok(parse_workspace_edit(&val)));
                    }
                }
                Err(err) => on_edit(Err(err)),
            },
        )?;
        Ok(())
    }

    /// Requests full-document formatting (`textDocument/formatting`).
    pub fn request_formatting(
        &self,
        path: &Path,
        tab_size: usize,
        insert_spaces: bool,
        on_edits: impl FnOnce(Result<Vec<LspTextEdit>, String>) + Send + 'static,
    ) -> Result<(), String> {
        let _ = self.request(
            "textDocument/formatting",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "options",
                    JsonValue::object([
                        ("tabSize", JsonValue::u64(tab_size.max(1) as u64)),
                        ("insertSpaces", JsonValue::Bool(insert_spaces)),
                        ("trimTrailingWhitespace", JsonValue::Bool(true)),
                        ("insertFinalNewline", JsonValue::Bool(true)),
                    ]),
                ),
            ]),
            move |res| match res {
                Ok(val) => {
                    let edits = val
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|e| parse_text_edit(e, false))
                                .collect()
                        })
                        .unwrap_or_default();
                    on_edits(Ok(edits));
                }
                Err(err) => on_edits(Err(err)),
            },
        )?;
        Ok(())
    }

    /// Requests LSP code actions / quick fixes (`textDocument/codeAction`) at a 0-based UTF-16 range.
    pub fn request_code_action(
        &self,
        path: &Path,
        start_line: usize,
        start_col: usize,
        end_line: usize,
        end_col: usize,
        on_actions: impl FnOnce(Vec<LspCodeAction>) + Send + 'static,
    ) -> Result<(), String> {
        let overlapping: Vec<JsonValue> = self
            .diagnostics_for(path)
            .into_iter()
            .filter(|d| d.end_line >= start_line && d.line <= end_line)
            .map(|d| {
                let mut fields = vec![
                    (
                        "range",
                        JsonValue::object([
                            (
                                "start",
                                JsonValue::object([
                                    ("line", JsonValue::u64(d.line as u64)),
                                    ("character", JsonValue::u64(d.col as u64)),
                                ]),
                            ),
                            (
                                "end",
                                JsonValue::object([
                                    ("line", JsonValue::u64(d.end_line as u64)),
                                    ("character", JsonValue::u64(d.end_col as u64)),
                                ]),
                            ),
                        ]),
                    ),
                    ("severity", JsonValue::u64(u64::from(d.severity))),
                    ("message", JsonValue::str(d.message)),
                ];
                if let Some(src) = d.source {
                    fields.push(("source", JsonValue::str(src)));
                }
                JsonValue::object(fields)
            })
            .collect();

        let _ = self.request(
            "textDocument/codeAction",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(path_to_file_uri(path)))]),
                ),
                (
                    "range",
                    JsonValue::object([
                        (
                            "start",
                            JsonValue::object([
                                ("line", JsonValue::u64(start_line as u64)),
                                ("character", JsonValue::u64(start_col as u64)),
                            ]),
                        ),
                        (
                            "end",
                            JsonValue::object([
                                ("line", JsonValue::u64(end_line as u64)),
                                ("character", JsonValue::u64(end_col as u64)),
                            ]),
                        ),
                    ]),
                ),
                (
                    "context",
                    JsonValue::object([("diagnostics", JsonValue::Array(overlapping))]),
                ),
            ]),
            move |res| {
                let mut out = Vec::new();
                if let Ok(val) = res
                    && let Some(arr) = val.as_array()
                {
                    for entry in arr {
                        let Some(title) = entry.get("title").and_then(JsonValue::as_str) else {
                            continue;
                        };
                        let edit = entry
                            .get("edit")
                            .map(parse_workspace_edit)
                            .filter(|e| !e.file_edits.is_empty());
                        if edit.is_none() {
                            continue;
                        }
                        out.push(LspCodeAction {
                            title: title.to_owned(),
                            kind: entry
                                .get("kind")
                                .and_then(JsonValue::as_str)
                                .map(str::to_owned),
                            is_preferred: entry
                                .get("isPreferred")
                                .and_then(JsonValue::as_bool)
                                .unwrap_or(false),
                            edit,
                        });
                    }
                }
                on_actions(out);
            },
        )?;
        Ok(())
    }

    /// Returns the latest diagnostics published for `path`.
    #[must_use]
    pub fn diagnostics_for(&self, path: &Path) -> Vec<LspDiagnostic> {
        let uri = path_to_file_uri(path);
        self.shared
            .diagnostics
            .lock()
            .ok()
            .and_then(|m| m.get(&uri).cloned())
            .unwrap_or_default()
    }

    /// Gracefully shuts down the LSP child process (`shutdown` + `exit` + reap).
    pub fn shutdown(&self) {
        if !self.shared.alive.swap(false, Ordering::SeqCst) {
            return;
        }
        let _ = self.request_immediate("shutdown", JsonValue::Null, |_| {});
        let _ = self.shared.send_frame_immediate(&JsonValue::object([
            ("jsonrpc", JsonValue::str("2.0")),
            ("method", JsonValue::str("exit")),
            ("params", JsonValue::Null),
        ]));
        if let Ok(mut guard) = self.shared.send_state.lock() {
            let _ = guard.writer_tx.take();
            guard.pre_init_queue.clear();
        }
        self.shared.fail_all_pending("LSP client shut down");
        if let Ok(mut guard) = self.writer_thread.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(mut guard) = self.reader_thread.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
        if let Ok(mut st) = self.shared.status.lock() {
            *st = LspStatus::Stopped;
        }
        self.shared.notify_ui();
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn writer_loop(mut stdin: ChildStdin, rx: &mpsc::Receiver<String>) {
    while let Ok(frame) = rx.recv() {
        if stdin.write_all(frame.as_bytes()).is_err() {
            break;
        }
        // Drain any back-to-back queued notifications before flushing once.
        while let Ok(next_frame) = rx.try_recv() {
            if stdin.write_all(next_frame.as_bytes()).is_err() {
                return;
            }
        }
        if stdin.flush().is_err() {
            break;
        }
    }
}

fn reader_loop(stdout: std::process::ChildStdout, shared: &Arc<SharedClientState>) {
    let mut reader = BufReader::new(stdout);
    let mut header_line = String::new();
    let mut body = Vec::new();

    while shared.alive.load(Ordering::Relaxed) {
        let mut content_length: Option<usize> = None;
        loop {
            header_line.clear();
            match reader.read_line(&mut header_line) {
                Ok(0) | Err(_) => {
                    shared.alive.store(false, Ordering::SeqCst);
                    shared.fail_all_pending("LSP server exited");
                    if let Ok(mut st) = shared.status.lock()
                        && !matches!(*st, LspStatus::Error(_))
                    {
                        *st = LspStatus::Stopped;
                    }
                    shared.notify_ui();
                    return;
                }
                Ok(_) => {
                    let trimmed = header_line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':')
                        && k.trim().eq_ignore_ascii_case("Content-Length")
                    {
                        content_length = v.trim().parse::<usize>().ok();
                    }
                }
            }
        }

        let Some(len) = content_length else {
            continue;
        };
        if len > 64 * 1024 * 1024 {
            continue;
        }
        body.resize(len, 0);
        if reader.read_exact(&mut body).is_err() {
            break;
        }
        let Ok(text) = std::str::from_utf8(&body) else {
            continue;
        };
        let Ok(mut msg) = parse_json(text) else {
            continue;
        };
        if body.capacity() > 262_144 {
            body.clear();
            body.shrink_to(65_536);
        }

        // 1. Response to an outgoing client request (`id` without `method`)
        if msg.get("method").is_none()
            && let Some(id) = msg.get("id").and_then(JsonValue::as_u64)
        {
            let cb = shared
                .pending
                .lock()
                .ok()
                .and_then(|mut map| map.remove(&id));
            if let Some(callback) = cb {
                if let Some(err) = msg.get("error") {
                    let err_msg = err
                        .get("message")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("LSP error")
                        .to_owned();
                    callback(Err(err_msg));
                } else {
                    let result = if let JsonValue::Object(ref mut obj) = msg {
                        obj.remove("result").unwrap_or(JsonValue::Null)
                    } else {
                        JsonValue::Null
                    };
                    callback(Ok(result));
                }
            }
            continue;
        }

        // 1b. Server-to-client request (`id` AND `method`), e.g. `window/workDoneProgress/create`,
        //     `client/registerCapability`, `workspace/configuration` — reply cleanly so strict
        //     servers like `rust-analyzer` never stall waiting for responses.
        if let Some(req_id) = msg.get("id").cloned()
            && let Some(method) = msg.get("method").and_then(JsonValue::as_str)
        {
            let result = if method == "workspace/configuration" {
                let count = msg
                    .get("params")
                    .and_then(|p| p.get("items"))
                    .and_then(JsonValue::as_array)
                    .map_or(0, <[JsonValue]>::len);
                JsonValue::Array(vec![JsonValue::Null; count])
            } else {
                JsonValue::Null
            };
            let _ = shared.send_frame_immediate(&JsonValue::object([
                ("jsonrpc", JsonValue::str("2.0")),
                ("id", req_id),
                ("result", result),
            ]));
            continue;
        }

        // 2. Incoming notification from server (`textDocument/publishDiagnostics`)
        if let Some(method) = msg.get("method").and_then(JsonValue::as_str)
            && method == "textDocument/publishDiagnostics"
            && let Some(params) = msg.get("params")
            && let Some(uri) = params.get("uri").and_then(JsonValue::as_str)
        {
            let mut diags = Vec::new();
            if let Some(arr) = params.get("diagnostics").and_then(JsonValue::as_array) {
                for d in arr {
                    let range = d.get("range");
                    let start = range.and_then(|r| r.get("start"));
                    let end = range.and_then(|r| r.get("end"));
                    let line = start
                        .and_then(|p| p.get("line"))
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(0) as usize;
                    let col = start
                        .and_then(|p| p.get("character"))
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(0) as usize;
                    let end_line = end
                        .and_then(|p| p.get("line"))
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(line as u64) as usize;
                    let end_col = end
                        .and_then(|p| p.get("character"))
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(col as u64) as usize;
                    let severity = d
                        .get("severity")
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(1)
                        .clamp(1, 4) as u8;
                    let message = d
                        .get("message")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let source = d
                        .get("source")
                        .and_then(JsonValue::as_str)
                        .map(str::to_owned);
                    if !message.is_empty() {
                        diags.push(LspDiagnostic {
                            line,
                            col,
                            end_line,
                            end_col,
                            severity,
                            message,
                            source,
                        });
                    }
                }
            }
            if let Ok(mut map) = shared.diagnostics.lock() {
                map.insert(uri.to_owned(), diags);
            }
            shared.notify_ui();
        }
    }
}

/// Converts a local filesystem path into a standards-compliant `file://` URI.
#[must_use]
pub fn path_to_file_uri(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 8);
    encoded.push_str("file://");
    if !raw.starts_with('/') {
        encoded.push('/');
    }
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                encoded.push(char::from(b));
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{other:02X}");
            }
        }
    }
    encoded
}

/// Converts a `file://` URI back into a local filesystem [`PathBuf`].
#[must_use]
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let mut bytes = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2]))
        {
            bytes.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let decoded = String::from_utf8(bytes).ok()?;
    #[cfg(windows)]
    let decoded = if decoded.starts_with('/') && decoded.as_bytes().get(2) == Some(&b':') {
        decoded[1..].to_owned()
    } else {
        decoded
    };
    Some(PathBuf::from(decoded))
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn spawn_lsp_process(spec: &LspServerSpec, root_dir: Option<&Path>) -> Result<Child, String> {
    let try_spawn = |program: &Path| -> std::io::Result<Child> {
        let mut cmd = Command::new(program);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(root) = root_dir
            && root.is_dir()
        {
            cmd.current_dir(root);
        }
        cmd.spawn()
    };

    match try_spawn(Path::new(&spec.command)) {
        Ok(child) => Ok(child),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Also probe alongside the current executable (e.g. `target/release/iney-lsp`) and
            // `$HOME/.cargo/bin` for desktop launches without shell PATH initialization.
            let mut fallbacks = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                fallbacks.push(dir.join(&spec.command));
            }
            if let Ok(home) = std::env::var("HOME") {
                fallbacks.push(PathBuf::from(home).join(".cargo/bin").join(&spec.command));
            }
            for candidate in fallbacks {
                if candidate.is_file()
                    && let Ok(child) = try_spawn(&candidate)
                {
                    return Ok(child);
                }
            }
            Err(format!("failed to launch LSP `{}`: {err}", spec.command))
        }
        Err(err) => Err(format!("failed to launch LSP `{}`: {err}", spec.command)),
    }
}

fn extract_hover_contents(contents: &JsonValue) -> Option<String> {
    if let Some(s) = contents.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    if let Some(v) = contents.get("value").and_then(JsonValue::as_str) {
        let t = v.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    if let Some(arr) = contents.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(s) = item.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    parts.push(t.to_owned());
                }
            } else if let Some(v) = item.get("value").and_then(JsonValue::as_str) {
                let t = v.trim();
                if !t.is_empty() {
                    parts.push(t.to_owned());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n\n"));
        }
    }
    None
}

fn parse_completion_item(item: &JsonValue) -> Option<LspCompletionItem> {
    let label = item.get("label").and_then(JsonValue::as_str)?.to_owned();
    let kind = item
        .get("kind")
        .and_then(JsonValue::as_u64)
        .map(|k| k.clamp(1, 25) as u8);
    let is_snippet = item.get("insertTextFormat").and_then(JsonValue::as_u64) == Some(2);
    let detail = item
        .get("detail")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let documentation = item.get("documentation").and_then(|d| {
        d.as_str()
            .or_else(|| d.get("value").and_then(JsonValue::as_str))
            .map(str::to_owned)
    });
    let insert_text = item
        .get("insertText")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let filter_text = item
        .get("filterText")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let sort_text = item
        .get("sortText")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let text_edit = item
        .get("textEdit")
        .and_then(|te| parse_text_edit(te, is_snippet));
    let additional_text_edits = item
        .get("additionalTextEdits")
        .and_then(JsonValue::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| parse_text_edit(e, false))
                .collect()
        })
        .unwrap_or_default();
    Some(LspCompletionItem {
        label,
        kind,
        detail,
        documentation,
        insert_text,
        is_snippet,
        filter_text,
        sort_text,
        text_edit,
        additional_text_edits,
    })
}

fn parse_text_edit(te: &JsonValue, preserve_snippet: bool) -> Option<LspTextEdit> {
    let range = te.get("range").or_else(|| te.get("replace"))?;
    let start = range.get("start")?;
    let end = range.get("end")?;
    let new_text = te.get("newText").and_then(JsonValue::as_str)?;
    Some(LspTextEdit {
        start_line: start.get("line").and_then(JsonValue::as_u64)? as usize,
        start_col: start.get("character").and_then(JsonValue::as_u64)? as usize,
        end_line: end.get("line").and_then(JsonValue::as_u64)? as usize,
        end_col: end.get("character").and_then(JsonValue::as_u64)? as usize,
        new_text: if preserve_snippet {
            new_text.to_owned()
        } else {
            strip_lsp_snippet(new_text)
        },
    })
}

fn parse_workspace_edit(val: &JsonValue) -> LspWorkspaceEdit {
    let mut by_path: std::collections::BTreeMap<PathBuf, Vec<LspTextEdit>> =
        std::collections::BTreeMap::new();
    if let Some(changes) = val.get("changes").and_then(JsonValue::as_object) {
        for (uri, edits_val) in changes {
            let Some(path) = file_uri_to_path(uri) else {
                continue;
            };
            if let Some(arr) = edits_val.as_array() {
                let entry = by_path.entry(path).or_default();
                for e in arr {
                    if let Some(parsed) = parse_text_edit(e, false) {
                        entry.push(parsed);
                    }
                }
            }
        }
    }
    if let Some(doc_changes) = val.get("documentChanges").and_then(JsonValue::as_array) {
        for change in doc_changes {
            let Some(uri) = change
                .get("textDocument")
                .and_then(|td| td.get("uri"))
                .and_then(JsonValue::as_str)
            else {
                continue;
            };
            let Some(path) = file_uri_to_path(uri) else {
                continue;
            };
            if let Some(arr) = change.get("edits").and_then(JsonValue::as_array) {
                let entry = by_path.entry(path).or_default();
                for e in arr {
                    if let Some(parsed) = parse_text_edit(e, false) {
                        entry.push(parsed);
                    }
                }
            }
        }
    }
    LspWorkspaceEdit {
        file_edits: by_path.into_iter().collect(),
    }
}

/// Strips simple LSP snippet tabstop syntax (`$0`, `$1`, `${1:placeholder}`) into clean plain text
/// in case a server returns snippet text despite `snippetSupport: false`.
fn strip_lsp_snippet(raw: &str) -> String {
    if !raw.contains('$') {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'$' | b'}' | b'\\') {
            out.push(char::from(bytes[i + 1]));
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                // `${N}` or `${N:default}`
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    let start = j + 1;
                    let mut depth = 1_usize;
                    let mut k = start;
                    while k < bytes.len() && depth > 0 {
                        if bytes[k] == b'{' {
                            depth += 1;
                        } else if bytes[k] == b'}' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        k += 1;
                    }
                    if depth == 0 {
                        out.push_str(&raw[start..k]);
                        i = k + 1;
                        continue;
                    }
                } else if j < bytes.len() && bytes[j] == b'}' {
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_location_entry(entry: &JsonValue) -> Option<LspLocation> {
    let uri = entry
        .get("uri")
        .or_else(|| entry.get("targetUri"))
        .and_then(JsonValue::as_str)?;
    let range = entry
        .get("targetSelectionRange")
        .or_else(|| entry.get("targetRange"))
        .or_else(|| entry.get("range"))?;
    let start = range.get("start")?;
    let line = start.get("line").and_then(JsonValue::as_u64)? as usize;
    let col = start.get("character").and_then(JsonValue::as_u64)? as usize;
    let path = file_uri_to_path(uri)?;
    Some(LspLocation { path, line, col })
}

fn resolve_lsp_root(
    path: &Path,
    spec: &LspServerSpec,
    workspace_root: Option<&Path>,
) -> Option<PathBuf> {
    let abs_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(ws) = workspace_root {
        let abs_ws = ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf());
        if abs_path.starts_with(&abs_ws)
            && (spec.root_markers.is_empty()
                || spec.root_markers.iter().any(|m| abs_ws.join(m).exists()))
        {
            return Some(abs_ws);
        }
    }
    if !spec.root_markers.is_empty() {
        let mut best: Option<PathBuf> = None;
        for dir in abs_path.ancestors().skip(1) {
            if spec.root_markers.iter().any(|m| dir.join(m).exists()) {
                // For Cargo workspaces, prefer an outer `Cargo.toml` declaring `[workspace]`.
                if best.is_none()
                    || (dir.join("Cargo.toml").is_file()
                        && std::fs::read_to_string(dir.join("Cargo.toml"))
                            .is_ok_and(|s| s.contains("[workspace]")))
                {
                    best = Some(dir.to_path_buf());
                }
            }
        }
        if best.is_some() {
            return best;
        }
    }
    workspace_root
        .map(Path::to_path_buf)
        .or_else(|| abs_path.parent().map(Path::to_path_buf))
}

/// Multi-server LSP coordinator driven by plugin-contributed [`LspServerSpec`] entries.
#[derive(Clone)]
pub struct LspManager {
    specs: std::rc::Rc<std::cell::RefCell<Vec<LspServerSpec>>>,
    clients: std::rc::Rc<std::cell::RefCell<HashMap<String, Arc<LspClient>>>>,
    spawn_errors: std::rc::Rc<std::cell::RefCell<HashMap<String, String>>>,
    workspace_root: std::rc::Rc<std::cell::RefCell<Option<PathBuf>>>,
    /// Reactive revision bumped whenever any LSP status or diagnostic set changes.
    pub revision: Signal<u64>,
}

impl std::fmt::Debug for LspManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspManager")
            .field("configured", &self.specs.borrow().len())
            .field("running", &self.clients.borrow().len())
            .finish_non_exhaustive()
    }
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LspManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            specs: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            clients: std::rc::Rc::new(std::cell::RefCell::new(HashMap::new())),
            spawn_errors: std::rc::Rc::new(std::cell::RefCell::new(HashMap::new())),
            workspace_root: std::rc::Rc::new(std::cell::RefCell::new(None)),
            revision: create_signal(0_u64),
        }
    }

    /// Sets the active workspace root handed to newly started LSP servers.
    /// Shuts down running servers if the workspace root actually changed.
    pub fn set_workspace_root(&self, root: Option<PathBuf>) {
        let changed = *self.workspace_root.borrow() != root;
        *self.workspace_root.borrow_mut() = root;
        if changed {
            self.spawn_errors.borrow_mut().clear();
            self.shutdown_all();
        }
    }

    /// Replaces the configured LSP specs (e.g. when plugins are enabled/disabled/reloaded),
    /// shutting down any running server whose spec was removed.
    pub fn sync_specs(&self, next_specs: Vec<LspServerSpec>) {
        let keep_ids: std::collections::HashSet<String> =
            next_specs.iter().map(|s| s.id.clone()).collect();
        let to_stop: Vec<Arc<LspClient>> = {
            let mut clients = self.clients.borrow_mut();
            let dead_keys: Vec<String> = clients
                .keys()
                .filter(|k| !keep_ids.contains(*k))
                .cloned()
                .collect();
            dead_keys
                .into_iter()
                .filter_map(|k| clients.remove(&k))
                .collect()
        };
        for c in to_stop {
            c.shutdown();
        }
        self.spawn_errors.borrow_mut().clear();
        *self.specs.borrow_mut() = next_specs;
        let _ = self.revision.try_update(|r| *r = r.wrapping_add(1));
    }

    /// Lists all configured servers and their live [`LspStatus`].
    #[must_use]
    pub fn server_statuses(&self) -> Vec<(String, String, LspStatus)> {
        let _ = self.revision.get();
        let specs = self.specs.borrow();
        let clients = self.clients.borrow();
        let errors = self.spawn_errors.borrow();
        specs
            .iter()
            .map(|s| {
                let st = if let Some(c) = clients.get(&s.id) {
                    c.status()
                } else if let Some(err) = errors.get(&s.id) {
                    LspStatus::Error(err.clone())
                } else {
                    LspStatus::Stopped
                };
                (s.id.clone(), s.command.clone(), st)
            })
            .collect()
    }

    /// Returns the configured LSP `languageId` for `path`'s extension, if any server handles it.
    #[must_use]
    pub fn language_id_for_path(&self, path: &Path) -> Option<String> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)?;
        let specs = self.specs.borrow();
        specs
            .iter()
            .find(|s| s.extensions.iter().any(|e| e == &ext))
            .and_then(|s| s.language_ids.first().cloned())
            .or(Some(ext))
    }

    /// Returns an already-running LSP client handling `path` without spawning a new process.
    #[must_use]
    pub fn active_client_for_path(&self, path: &Path) -> Option<Arc<LspClient>> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)?;
        let spec_id = {
            let specs = self.specs.borrow();
            specs
                .iter()
                .find(|s| s.extensions.iter().any(|e| e == &ext))
                .map(|s| s.id.clone())
        }?;
        let existing = self.clients.borrow().get(&spec_id).cloned()?;
        (!matches!(existing.status(), LspStatus::Stopped | LspStatus::Error(_))).then_some(existing)
    }

    /// Finds or lazily starts the LSP server configured for `path`'s extension.
    pub fn client_for_path(
        &self,
        path: &Path,
        init_options: Option<JsonValue>,
    ) -> Result<Option<Arc<LspClient>>, String> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if ext.is_empty() {
            return Ok(None);
        }
        let spec = {
            let specs = self.specs.borrow();
            specs
                .iter()
                .find(|s| s.extensions.iter().any(|e| e == &ext))
                .cloned()
        };
        let Some(spec) = spec else {
            return Ok(None);
        };
        if let Some(existing) = self.clients.borrow().get(&spec.id).cloned()
            && !matches!(existing.status(), LspStatus::Stopped | LspStatus::Error(_))
        {
            return Ok(Some(existing));
        }
        if let Some(prev_err) = self.spawn_errors.borrow().get(&spec.id).cloned() {
            return Err(prev_err);
        }
        let ws_root = self.workspace_root.borrow().clone();
        let root = resolve_lsp_root(path, &spec, ws_root.as_deref());
        let client = match LspClient::spawn(
            spec.clone(),
            root.as_deref(),
            init_options,
            Some(self.revision.sender()),
        ) {
            Ok(c) => c,
            Err(err) => {
                self.spawn_errors.borrow_mut().insert(spec.id, err.clone());
                self.revision.update(|r| *r = r.wrapping_add(1));
                return Err(err);
            }
        };
        self.spawn_errors.borrow_mut().remove(&spec.id);
        self.clients
            .borrow_mut()
            .insert(spec.id, Arc::clone(&client));
        self.revision.update(|r| *r = r.wrapping_add(1));
        Ok(Some(client))
    }

    /// Returns merged LSP diagnostics across all running servers for `path`.
    #[must_use]
    pub fn diagnostics_for(&self, path: &Path) -> Vec<LspDiagnostic> {
        let mut out = Vec::new();
        for client in self.clients.borrow().values() {
            out.extend(client.diagnostics_for(path));
        }
        out
    }

    /// Shuts down all active LSP servers cleanly.
    pub fn shutdown_all(&self) {
        let all: Vec<Arc<LspClient>> = self.clients.borrow_mut().drain().map(|(_, c)| c).collect();
        for c in all {
            c.shutdown();
        }
        let _ = self.revision.try_update(|r| *r = r.wrapping_add(1));
    }
}
