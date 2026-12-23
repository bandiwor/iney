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

/// One completion item returned by `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCompletionItem {
    pub label: String,
    pub detail: Option<String>,
    pub insert_text: Option<String>,
}

type PendingCallback = Box<dyn FnOnce(Result<JsonValue, String>) + Send + 'static>;

struct SharedClientState {
    writer_tx: Mutex<Option<mpsc::Sender<String>>>,
    pending: Mutex<HashMap<u64, PendingCallback>>,
    diagnostics: Mutex<HashMap<String, Vec<LspDiagnostic>>>,
    status: Mutex<LspStatus>,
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

    fn send_frame(&self, payload: &JsonValue) -> Result<(), String> {
        let json = payload.to_json_string();
        let mut frame = String::with_capacity(json.len() + 32);
        let _ = write!(frame, "Content-Length: {}\r\n\r\n", json.len());
        frame.push_str(&json);
        let guard = self
            .writer_tx
            .lock()
            .map_err(|_| String::from("LSP writer lock poisoned"))?;
        let Some(tx) = guard.as_ref() else {
            return Err(String::from("LSP server process is not running"));
        };
        tx.send(frame)
            .map_err(|_| String::from("LSP writer thread disconnected"))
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
        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(root) = root_dir
            && root.is_dir()
        {
            cmd.current_dir(root);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch LSP `{}`: {e}", spec.command))?;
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
            writer_tx: Mutex::new(Some(writer_tx)),
            pending: Mutex::new(HashMap::new()),
            diagnostics: Mutex::new(HashMap::new()),
            status: Mutex::new(LspStatus::Starting),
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
        let mut init_params = vec![
            ("processId", JsonValue::u64(u64::from(std::process::id()))),
            (
                "rootUri",
                root_uri.map_or(JsonValue::Null, JsonValue::String),
            ),
            (
                "clientInfo",
                JsonValue::object([
                    ("name", JsonValue::str("Iney Studio")),
                    ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
                ]),
            ),
            (
                "capabilities",
                JsonValue::object([(
                    "textDocument",
                    JsonValue::object([
                        (
                            "synchronization",
                            JsonValue::object([
                                ("didSave", JsonValue::Bool(true)),
                                ("willSave", JsonValue::Bool(false)),
                            ]),
                        ),
                        (
                            "publishDiagnostics",
                            JsonValue::object([("relatedInformation", JsonValue::Bool(true))]),
                        ),
                        ("hover", JsonValue::empty_object()),
                        ("completion", JsonValue::empty_object()),
                    ]),
                )]),
            ),
        ];
        if let Some(opts) = init_options {
            init_params.push(("initializationOptions", opts));
        }

        let shared_init = Arc::clone(&client.shared);
        let fallback_name = client.spec.id.clone();
        client.request(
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
                    if let Ok(mut st) = shared_init.status.lock() {
                        *st = LspStatus::Ready {
                            server_name: srv_name,
                        };
                    }
                    let _ = shared_init.send_frame(&JsonValue::object([
                        ("jsonrpc", JsonValue::str("2.0")),
                        ("method", JsonValue::str("initialized")),
                        ("params", JsonValue::empty_object()),
                    ]));
                    shared_init.notify_ui();
                }
                Err(err) => {
                    if let Ok(mut st) = shared_init.status.lock() {
                        *st = LspStatus::Error(err);
                    }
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
                    if let Some(s) = contents.as_str() {
                        Some(s.to_owned())
                    } else {
                        contents
                            .get("value")
                            .and_then(JsonValue::as_str)
                            .map(str::to_owned)
                    }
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
            ]),
            move |res| {
                let mut out = Vec::new();
                if let Ok(val) = res {
                    let arr = val
                        .as_array()
                        .or_else(|| val.get("items").and_then(JsonValue::as_array));
                    if let Some(items) = arr {
                        for item in items {
                            if let Some(label) = item.get("label").and_then(JsonValue::as_str) {
                                out.push(LspCompletionItem {
                                    label: label.to_owned(),
                                    detail: item
                                        .get("detail")
                                        .and_then(JsonValue::as_str)
                                        .map(str::to_owned),
                                    insert_text: item
                                        .get("insertText")
                                        .and_then(JsonValue::as_str)
                                        .map(str::to_owned),
                                });
                            }
                        }
                    }
                }
                on_items(out);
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
        let _ = self.request("shutdown", JsonValue::Null, |_| {});
        let _ = self.notify("exit", JsonValue::Null);
        if let Ok(mut guard) = self.shared.writer_tx.lock() {
            let _ = guard.take();
        }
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

/// Multi-server LSP coordinator driven by plugin-contributed [`LspServerSpec`] entries.
#[derive(Clone)]
pub struct LspManager {
    specs: std::rc::Rc<std::cell::RefCell<Vec<LspServerSpec>>>,
    clients: std::rc::Rc<std::cell::RefCell<HashMap<String, Arc<LspClient>>>>,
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
            workspace_root: std::rc::Rc::new(std::cell::RefCell::new(None)),
            revision: create_signal(0_u64),
        }
    }

    /// Sets the active workspace root handed to newly started LSP servers.
    pub fn set_workspace_root(&self, root: Option<PathBuf>) {
        *self.workspace_root.borrow_mut() = root;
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
        *self.specs.borrow_mut() = next_specs;
        self.revision.update(|r| *r = r.wrapping_add(1));
    }

    /// Lists all configured servers and their live [`LspStatus`].
    #[must_use]
    pub fn server_statuses(&self) -> Vec<(String, String, LspStatus)> {
        let _ = self.revision.get();
        let specs = self.specs.borrow();
        let clients = self.clients.borrow();
        specs
            .iter()
            .map(|s| {
                let st = clients
                    .get(&s.id)
                    .map_or(LspStatus::Stopped, |c| c.status());
                (s.id.clone(), s.command.clone(), st)
            })
            .collect()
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
        let root = self.workspace_root.borrow().clone();
        let client = LspClient::spawn(
            spec.clone(),
            root.as_deref(),
            init_options,
            Some(self.revision.sender()),
        )?;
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
        self.revision.update(|r| *r = r.wrapping_add(1));
    }
}
