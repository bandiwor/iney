//! Stateful JSON-RPC 2.0 LSP server for `.iney` UI DSL files.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use crate::analyzer::{DocumentAnalysis, analyze_document};
use crate::features;
use crate::json::{JsonValue, parse_json};
use crate::protocol::{
    LineIndex, Position, Range, read_lsp_message, uri_to_path, write_lsp_message,
};
use crate::semantic_tokens::{encode_semantic_tokens, semantic_tokens_legend_json};
use crate::workspace::{WorkspaceIndex, index_workspace, resolve_crate_root};

/// Complete stateful `.iney` Language Server handling LSP over stdio or any `BufRead` + `Write`.
#[derive(Debug)]
pub struct IneyLspServer {
    workspace_root: PathBuf,
    documents: HashMap<String, Arc<String>>,
    analyses: HashMap<String, Arc<DocumentAnalysis>>,
    /// Cached workspace index keyed by nearest crate root directory.
    indexes: HashMap<PathBuf, Arc<WorkspaceIndex>>,
    shutdown_requested: bool,
}

impl IneyLspServer {
    /// Creates a new LSP server rooted at `workspace_root`.
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            workspace_root,
            documents: HashMap::new(),
            analyses: HashMap::new(),
            indexes: HashMap::new(),
            shutdown_requested: false,
        }
    }

    /// Runs the LSP JSON-RPC 2.0 loop until `exit` or EOF.
    pub fn run_stdio<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> io::Result<()> {
        while let Some(raw) = read_lsp_message(reader)? {
            let Ok(msg) = parse_json(&raw) else {
                continue;
            };
            let method = msg.get("method").and_then(JsonValue::as_str);
            let id = msg.get("id").cloned();
            let params = msg.get("params");

            match method {
                Some("initialize") => {
                    self.handle_initialize(params);
                    let result = server_capabilities_json();
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("initialized" | "$/cancelRequest" | "$/setTrace") => {}
                Some("textDocument/didOpen") => {
                    if let Some(td) = params.and_then(|p| p.get("textDocument"))
                        && let (Some(uri), Some(text)) = (
                            td.get("uri").and_then(JsonValue::as_str),
                            td.get("text").and_then(JsonValue::as_str),
                        )
                    {
                        self.documents
                            .insert(uri.to_owned(), Arc::new(text.to_owned()));
                        self.update_index_for_uri(uri);
                        self.reanalyze_and_publish(uri, writer)?;
                    }
                }
                Some("textDocument/didChange") => {
                    if let Some(p) = params
                        && let Some(uri) = p
                            .get("textDocument")
                            .and_then(|td| td.get("uri"))
                            .and_then(JsonValue::as_str)
                        && let Some(changes) = p.get("contentChanges").and_then(JsonValue::as_array)
                    {
                        self.apply_content_changes(uri, changes);
                        self.update_index_for_uri(uri);
                        self.reanalyze_and_publish(uri, writer)?;
                    }
                }
                Some("textDocument/didSave") => {
                    if let Some(uri) = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|td| td.get("uri"))
                        .and_then(JsonValue::as_str)
                    {
                        self.indexes.clear();
                        self.reanalyze_and_publish(uri, writer)?;
                    }
                }
                Some("textDocument/didClose") => {
                    if let Some(uri) = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|td| td.get("uri"))
                        .and_then(JsonValue::as_str)
                    {
                        self.documents.remove(uri);
                        self.analyses.remove(uri);
                        // Clear diagnostics for closed buffer.
                        let notif = JsonValue::object([
                            ("jsonrpc", JsonValue::str("2.0")),
                            ("method", JsonValue::str("textDocument/publishDiagnostics")),
                            (
                                "params",
                                JsonValue::object([
                                    ("uri", JsonValue::str(uri)),
                                    ("diagnostics", JsonValue::Array(Vec::new())),
                                ]),
                            ),
                        ]);
                        write_lsp_message(writer, &notif.to_json_string())?;
                    }
                }
                Some("workspace/didChangeWatchedFiles") => {
                    self.indexes.clear();
                    let uris: Vec<String> = self.documents.keys().cloned().collect();
                    for uri in uris {
                        self.reanalyze_and_publish(&uri, writer)?;
                    }
                }
                Some("textDocument/semanticTokens/full") => {
                    let result = if let Some(uri) = extract_doc_uri(params) {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let data = encode_semantic_tokens(&src, &analysis);
                        JsonValue::object([(
                            "data",
                            JsonValue::Array(data.into_iter().map(JsonValue::u32).collect()),
                        )])
                    } else {
                        JsonValue::object([("data", JsonValue::Array(Vec::new()))])
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/completion") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        features::completion(&src, &analysis, &ws, pos)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/hover") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        features::hover(&src, &analysis, &ws, pos)
                    } else {
                        JsonValue::Null
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/signatureHelp") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        features::signature_help(&src, &analysis, &ws, pos)
                    } else {
                        JsonValue::Null
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/inlayHint") => {
                    let result = if let Some(uri) = extract_doc_uri(params) {
                        let range = params.and_then(|p| p.get("range")).and_then(parse_range);
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        features::inlay_hints(&src, &analysis, &ws, range)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/definition") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        features::definition(&uri, &src, &analysis, &ws, pos)
                    } else {
                        JsonValue::Null
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/references") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        let ws = self.workspace_for_uri(&uri).clone();
                        let open = self.open_path_buffers();
                        features::references(&uri, &src, &analysis, &ws, &open, pos)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/prepareRename") => {
                    let result = if let (Some(uri), Some(pos)) =
                        (extract_doc_uri(params), extract_position(params))
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        features::prepare_rename(&src, &analysis, pos)
                    } else {
                        JsonValue::Null
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/rename") => {
                    let result = if let (Some(uri), Some(pos), Some(new_name)) = (
                        extract_doc_uri(params),
                        extract_position(params),
                        params
                            .and_then(|p| p.get("newName"))
                            .and_then(JsonValue::as_str),
                    ) {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        features::rename(&uri, &src, &analysis, pos, new_name)
                    } else {
                        JsonValue::Null
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/documentSymbol") => {
                    let result = if let Some(uri) = extract_doc_uri(params) {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        features::document_symbols(&src, &analysis)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("workspace/symbol") => {
                    let query = params
                        .and_then(|p| p.get("query"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let ws = self.default_workspace().clone();
                    let result = features::workspace_symbols(&ws, query);
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/documentColor") => {
                    let result = if let Some(uri) = extract_doc_uri(params) {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        features::document_colors(&src, &analysis)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/colorPresentation") => {
                    let result = if let Some(p) = params
                        && let Some(c) = p.get("color")
                        && let Some(range) = p.get("range").and_then(parse_range)
                    {
                        let r = c.get("red").and_then(JsonValue::as_f64).unwrap_or(0.0);
                        let g = c.get("green").and_then(JsonValue::as_f64).unwrap_or(0.0);
                        let b = c.get("blue").and_then(JsonValue::as_f64).unwrap_or(0.0);
                        let a = c.get("alpha").and_then(JsonValue::as_f64).unwrap_or(1.0);
                        features::color_presentations(r, g, b, a, range)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/foldingRange") => {
                    let result = if let Some(uri) = extract_doc_uri(params) {
                        let (_, analysis) = self.ensure_analyzed(&uri);
                        features::folding_ranges(&analysis)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("textDocument/codeAction") => {
                    let result = if let Some(uri) = extract_doc_uri(params)
                        && let Some(range) =
                            params.and_then(|p| p.get("range")).and_then(parse_range)
                    {
                        let (src, analysis) = self.ensure_analyzed(&uri);
                        features::code_actions(&uri, &src, &analysis, range)
                    } else {
                        JsonValue::Array(Vec::new())
                    };
                    if let Some(req_id) = id {
                        send_result(writer, req_id, result)?;
                    }
                }
                Some("shutdown") => {
                    self.shutdown_requested = true;
                    if let Some(req_id) = id {
                        send_result(writer, req_id, JsonValue::Null)?;
                    }
                }
                Some("exit") => break,
                _ => {
                    if let Some(req_id) = id {
                        send_result(writer, req_id, JsonValue::Null)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_initialize(&mut self, params: Option<&JsonValue>) {
        let root_from_uri = params
            .and_then(|p| p.get("rootUri"))
            .and_then(JsonValue::as_str)
            .and_then(uri_to_path);
        let root_from_folders = params
            .and_then(|p| p.get("workspaceFolders"))
            .and_then(JsonValue::as_array)
            .and_then(|arr| arr.first())
            .and_then(|f| f.get("uri"))
            .and_then(JsonValue::as_str)
            .and_then(uri_to_path);
        let root_from_path = params
            .and_then(|p| p.get("rootPath"))
            .and_then(JsonValue::as_str)
            .map(PathBuf::from);

        if let Some(root) = root_from_uri.or(root_from_folders).or(root_from_path) {
            self.workspace_root = root;
            self.indexes.clear();
        }
    }

    fn apply_content_changes(&mut self, uri: &str, changes: &[JsonValue]) {
        for change in changes {
            let Some(new_text) = change.get("text").and_then(JsonValue::as_str) else {
                continue;
            };
            if let Some(range) = change.get("range").and_then(parse_range) {
                let doc = Arc::make_mut(
                    self.documents
                        .entry(uri.to_owned())
                        .or_insert_with(|| Arc::new(String::new())),
                );
                let idx = LineIndex::new(doc);
                let start = idx.position_to_offset(doc, range.start);
                let end = idx.position_to_offset(doc, range.end);
                if start <= end && end <= doc.len() {
                    doc.replace_range(start..end, new_text);
                }
            } else {
                self.documents
                    .insert(uri.to_owned(), Arc::new(new_text.to_owned()));
            }
        }
    }

    fn open_path_buffers(&self) -> HashMap<PathBuf, String> {
        self.documents
            .iter()
            .filter_map(|(u, text)| uri_to_path(u).map(|p| (p, (**text).clone())))
            .collect()
    }

    /// Incrementally refreshes an already-cached `.iney` file in `self.indexes` without re-walking
    /// disk directories or re-parsing `locales/*.json` on every keystroke.
    fn update_index_for_uri(&mut self, uri: &str) {
        let doc_path = uri_to_path(uri);
        let crate_root = resolve_crate_root(&self.workspace_root, doc_path.as_deref());
        if let (Some(path), Some(src), Some(idx_arc)) = (
            doc_path.as_deref(),
            self.documents.get(uri),
            self.indexes.get_mut(&crate_root),
        ) && path.extension().is_some_and(|e| e == "iney")
        {
            Arc::make_mut(idx_arc).update_iney_file(path, src);
            return;
        }
        self.indexes.remove(&crate_root);
    }

    fn workspace_for_uri(&mut self, uri: &str) -> Arc<WorkspaceIndex> {
        let doc_path = uri_to_path(uri);
        let crate_root = resolve_crate_root(&self.workspace_root, doc_path.as_deref());
        if let Some(existing) = self.indexes.get(&crate_root) {
            return Arc::clone(existing);
        }
        let open = self.open_path_buffers();
        let idx = Arc::new(index_workspace(
            &self.workspace_root,
            doc_path.as_deref(),
            &open,
        ));
        self.indexes.insert(crate_root, Arc::clone(&idx));
        idx
    }

    fn default_workspace(&mut self) -> Arc<WorkspaceIndex> {
        let root = self.workspace_root.clone();
        if let Some(existing) = self.indexes.get(&root) {
            return Arc::clone(existing);
        }
        let open = self.open_path_buffers();
        let idx = Arc::new(index_workspace(&root, None, &open));
        self.indexes.insert(root, Arc::clone(&idx));
        idx
    }

    fn ensure_analyzed(&mut self, uri: &str) -> (Arc<String>, Arc<DocumentAnalysis>) {
        let src = self
            .documents
            .get(uri)
            .cloned()
            .unwrap_or_else(|| Arc::new(String::new()));
        if let Some(a) = self.analyses.get(uri) {
            return (src, Arc::clone(a));
        }
        let ws = self.workspace_for_uri(uri);
        let analysis = Arc::new(analyze_document(&src, Some(&ws)));
        self.analyses.insert(uri.to_owned(), Arc::clone(&analysis));
        (src, analysis)
    }

    fn reanalyze_and_publish<W: Write>(&mut self, uri: &str, writer: &mut W) -> io::Result<()> {
        let src = self
            .documents
            .get(uri)
            .cloned()
            .unwrap_or_else(|| Arc::new(String::new()));
        let ws = self.workspace_for_uri(uri);
        let analysis = Arc::new(analyze_document(&src, Some(&ws)));
        let diags: Vec<JsonValue> = analysis
            .diagnostics
            .iter()
            .map(|d| {
                let range = analysis.diag_range(&src, d);
                JsonValue::object([
                    ("range", range.to_json()),
                    ("severity", JsonValue::u32(d.severity as u32)),
                    ("source", JsonValue::str("iney-lsp")),
                    ("message", JsonValue::str(&d.message)),
                ])
            })
            .collect();
        self.analyses.insert(uri.to_owned(), analysis);

        let notif = JsonValue::object([
            ("jsonrpc", JsonValue::str("2.0")),
            ("method", JsonValue::str("textDocument/publishDiagnostics")),
            (
                "params",
                JsonValue::object([
                    ("uri", JsonValue::str(uri)),
                    ("diagnostics", JsonValue::Array(diags)),
                ]),
            ),
        ]);
        write_lsp_message(writer, &notif.to_json_string())
    }
}

fn server_capabilities_json() -> JsonValue {
    JsonValue::object([
        (
            "capabilities",
            JsonValue::object([
                (
                    "textDocumentSync",
                    JsonValue::object([
                        ("openClose", JsonValue::Bool(true)),
                        ("change", JsonValue::u32(1)), // Full document sync (also supports incremental ranges)
                        (
                            "save",
                            JsonValue::object([("includeText", JsonValue::Bool(false))]),
                        ),
                    ]),
                ),
                (
                    "completionProvider",
                    JsonValue::object([
                        ("resolveProvider", JsonValue::Bool(false)),
                        (
                            "triggerCharacters",
                            JsonValue::Array(vec![
                                JsonValue::str("@"),
                                JsonValue::str("$"),
                                JsonValue::str("\""),
                                JsonValue::str("="),
                                JsonValue::str("("),
                                JsonValue::str(","),
                                JsonValue::str(":"),
                                JsonValue::str(" "),
                            ]),
                        ),
                    ]),
                ),
                ("hoverProvider", JsonValue::Bool(true)),
                (
                    "signatureHelpProvider",
                    JsonValue::object([(
                        "triggerCharacters",
                        JsonValue::Array(vec![JsonValue::str("("), JsonValue::str(",")]),
                    )]),
                ),
                ("definitionProvider", JsonValue::Bool(true)),
                ("referencesProvider", JsonValue::Bool(true)),
                ("documentSymbolProvider", JsonValue::Bool(true)),
                ("workspaceSymbolProvider", JsonValue::Bool(true)),
                ("inlayHintProvider", JsonValue::Bool(true)),
                ("colorProvider", JsonValue::Bool(true)),
                ("foldingRangeProvider", JsonValue::Bool(true)),
                ("codeActionProvider", JsonValue::Bool(true)),
                (
                    "renameProvider",
                    JsonValue::object([("prepareProvider", JsonValue::Bool(true))]),
                ),
                (
                    "semanticTokensProvider",
                    JsonValue::object([
                        ("legend", semantic_tokens_legend_json()),
                        ("full", JsonValue::Bool(true)),
                        ("range", JsonValue::Bool(false)),
                    ]),
                ),
            ]),
        ),
        (
            "serverInfo",
            JsonValue::object([
                ("name", JsonValue::str("iney-lsp")),
                ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
    ])
}

fn send_result<W: Write>(writer: &mut W, id: JsonValue, result: JsonValue) -> io::Result<()> {
    let resp = JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", id),
        ("result", result),
    ]);
    write_lsp_message(writer, &resp.to_json_string())
}

fn extract_doc_uri(params: Option<&JsonValue>) -> Option<String> {
    params?
        .get("textDocument")?
        .get("uri")?
        .as_str()
        .map(str::to_owned)
}

fn extract_position(params: Option<&JsonValue>) -> Option<Position> {
    let p = params?.get("position")?;
    let line = p.get("line")?.as_u32()?;
    let ch = p.get("character")?.as_u32()?;
    Some(Position::new(line, ch))
}

fn parse_range(v: &JsonValue) -> Option<Range> {
    let s = v.get("start")?;
    let e = v.get("end")?;
    Some(Range::new(
        Position::new(s.get("line")?.as_u32()?, s.get("character")?.as_u32()?),
        Position::new(e.get("line")?.as_u32()?, e.get("character")?.as_u32()?),
    ))
}
