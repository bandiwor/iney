//! End-to-end LSP protocol & workspace validation tests for `iney-lsp`.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use iney_lsp::json::{JsonValue, parse_json};
use iney_lsp::protocol::{path_to_uri, read_lsp_message};
use iney_lsp::{IneyLspServer, analyze_document, index_workspace};

fn frame(val: &JsonValue) -> Vec<u8> {
    let body = val.to_json_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

fn read_all_responses(bytes: &[u8]) -> Vec<JsonValue> {
    let mut cursor = Cursor::new(bytes);
    let mut out = Vec::new();
    while let Ok(Some(raw)) = read_lsp_message(&mut cursor) {
        out.push(parse_json(&raw).expect("valid JSON response"));
    }
    out
}

fn find_by_id(msgs: &[JsonValue], id: i64) -> &JsonValue {
    msgs.iter()
        .find(|m| m.get("id") == Some(&JsonValue::Int(id)))
        .unwrap_or_else(|| panic!("missing response for id={id}"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn collect_all_iney_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|s| s.to_str())
                && matches!(name, "target" | ".git")
            {
                continue;
            }
            collect_all_iney_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "iney") {
            out.push(path);
        }
    }
}

#[test]
fn zero_false_positives_across_all_repo_iney_files() {
    let root = workspace_root();
    let mut files = Vec::new();
    collect_all_iney_files(&root.join("examples"), &mut files);
    collect_all_iney_files(&root.join("crates"), &mut files);
    assert!(
        files.len() >= 15,
        "expected at least 15 .iney files in repo, found {}",
        files.len()
    );

    let open = HashMap::new();
    for path in files {
        let src = std::fs::read_to_string(&path).expect("read .iney");
        let ws = index_workspace(&root, Some(&path), &open);
        let analysis = analyze_document(&src, Some(&ws));
        assert!(
            analysis.diagnostics.is_empty(),
            "unexpected diagnostics in {}:\n{:#?}",
            path.display(),
            analysis.diagnostics
        );
        let sem = iney_lsp::semantic_tokens::encode_semantic_tokens(&src, &analysis);
        assert!(
            !sem.is_empty() && sem.len().is_multiple_of(5),
            "invalid semantic tokens for {}",
            path.display()
        );
    }
}

#[test]
fn code_editor_lsp_roundtrip_all_features() {
    let root = workspace_root();
    let sidebar_path = root.join("examples/code-editor/ui/sidebar.iney");
    let components_path = root.join("examples/code-editor/ui/components.iney");
    let sidebar_src = std::fs::read_to_string(&sidebar_path).expect("read sidebar.iney");
    let components_src = std::fs::read_to_string(&components_path).expect("read components.iney");
    let sidebar_uri = path_to_uri(&sidebar_path);
    let comp_uri = path_to_uri(&components_path);

    let mut input = Vec::new();
    // 1. Initialize
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(1)),
        ("method", JsonValue::str("initialize")),
        (
            "params",
            JsonValue::object([("rootUri", JsonValue::str(path_to_uri(&root)))]),
        ),
    ])));
    // 2. Open sidebar.iney and components.iney
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("method", JsonValue::str("textDocument/didOpen")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([
                    ("uri", JsonValue::str(&sidebar_uri)),
                    ("text", JsonValue::str(&sidebar_src)),
                ]),
            )]),
        ),
    ])));
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("method", JsonValue::str("textDocument/didOpen")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([
                    ("uri", JsonValue::str(&comp_uri)),
                    ("text", JsonValue::str(&components_src)),
                ]),
            )]),
        ),
    ])));
    // 3. Semantic tokens on components.iney
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(2)),
        ("method", JsonValue::str("textDocument/semanticTokens/full")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([("uri", JsonValue::str(&comp_uri))]),
            )]),
        ),
    ])));
    // 4. Hover on `$surface` in sidebar.iney line 7 (`col(full, bg = $surface)`)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(3)),
        ("method", JsonValue::str("textDocument/hover")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(7)),
                        ("character", JsonValue::u32(18)),
                    ]),
                ),
            ]),
        ),
    ])));
    // 5. Go-to-definition from `PanelHeader` on sidebar.iney line 8 -> components.iney!
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(4)),
        ("method", JsonValue::str("textDocument/definition")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(8)),
                        ("character", JsonValue::u32(8)),
                    ]),
                ),
            ]),
        ),
    ])));
    // 6. Go-to-definition from `@t("actions.new_file")` in sidebar.iney -> locales/en.json!
    let (i18n_line, i18n_col) = sidebar_src
        .lines()
        .enumerate()
        .find_map(|(i, line)| {
            line.find("@t(\"actions.new_file\")")
                .map(|c| (i as u32, (c + 5) as u32))
        })
        .expect("@t(\"actions.new_file\") in sidebar.iney");
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(5)),
        ("method", JsonValue::str("textDocument/definition")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(i18n_line)),
                        ("character", JsonValue::u32(i18n_col)),
                    ]),
                ),
            ]),
        ),
    ])));
    // 7. Inlay hints on sidebar.iney (i18n previews + `: Signal` / `: Computed`)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(6)),
        ("method", JsonValue::str("textDocument/inlayHint")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
            )]),
        ),
    ])));
    // 8. Document symbols on components.iney
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(7)),
        ("method", JsonValue::str("textDocument/documentSymbol")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([("uri", JsonValue::str(&comp_uri))]),
            )]),
        ),
    ])));
    // 9. Signature help inside `ScopeCheckbox(...)` in sidebar.iney
    let (scope_line, scope_col) = sidebar_src
        .lines()
        .enumerate()
        .find_map(|(i, line)| {
            line.find("ScopeCheckbox(")
                .map(|c| (i as u32, (c + "ScopeCheckbox(".len() + 2) as u32))
        })
        .expect("ScopeCheckbox call in sidebar.iney");
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(8)),
        ("method", JsonValue::str("textDocument/signatureHelp")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(scope_line)),
                        ("character", JsonValue::u32(scope_col)),
                    ]),
                ),
            ]),
        ),
    ])));
    // 10. References to `PanelHeader`
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(9)),
        ("method", JsonValue::str("textDocument/references")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&sidebar_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(8)),
                        ("character", JsonValue::u32(8)),
                    ]),
                ),
            ]),
        ),
    ])));
    // 11. Shutdown + exit
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(99)),
        ("method", JsonValue::str("shutdown")),
    ])));
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("method", JsonValue::str("exit")),
    ])));

    let mut reader = Cursor::new(input);
    let mut output = Vec::new();
    let mut server = IneyLspServer::new(root);
    server.run_stdio(&mut reader, &mut output).expect("run lsp");

    let responses = read_all_responses(&output);

    // Verify capabilities
    let init = find_by_id(&responses, 1);
    let caps = init
        .get("result")
        .and_then(|r| r.get("capabilities"))
        .expect("caps");
    assert!(caps.get("semanticTokensProvider").is_some());
    assert!(caps.get("signatureHelpProvider").is_some());
    assert!(caps.get("inlayHintProvider").is_some());

    // Verify semantic tokens
    let sem_data = find_by_id(&responses, 2)
        .get("result")
        .and_then(|r| r.get("data"))
        .and_then(JsonValue::as_array)
        .expect("semantic token data");
    assert!(sem_data.len() > 200);
    assert!(sem_data.len().is_multiple_of(5));

    // Verify hover on `$surface`
    let hover_txt = find_by_id(&responses, 3).to_json_string();
    assert!(hover_txt.contains("$surface"), "hover was: {hover_txt}");
    assert!(hover_txt.contains("Color"), "hover was: {hover_txt}");

    // Verify definition for `PanelHeader` jumps to components.iney
    let def_comp = find_by_id(&responses, 4).to_json_string();
    assert!(def_comp.contains("components.iney"), "def was: {def_comp}");

    // Verify definition for `@t("actions.new_file")` jumps to locales/en.json
    let def_i18n = find_by_id(&responses, 5).to_json_string();
    assert!(def_i18n.contains("en.json"), "i18n def was: {def_i18n}");

    // Verify inlay hints show live translations & reactive kinds
    let hints = find_by_id(&responses, 6).to_json_string();
    assert!(
        hints.contains("EXPLORER") || hints.contains("New"),
        "hints: {hints}"
    );
    assert!(hints.contains(": Signal"), "hints: {hints}");
    assert!(hints.contains(": Computed"), "hints: {hints}");

    // Verify document symbols contain ActivityBtn, PanelTab, PanelHeader, ScopeCheckbox, QuickOpenPill
    let syms = find_by_id(&responses, 7).to_json_string();
    for expected in [
        "ActivityBtn",
        "PanelTab",
        "StatusCounter",
        "PanelHeader",
        "ScopeCheckbox",
        "QuickOpenPill",
    ] {
        assert!(
            syms.contains(expected),
            "missing symbol {expected} in {syms}"
        );
    }

    // Verify signatureHelp for ScopeCheckbox
    let sig = find_by_id(&responses, 8).to_json_string();
    assert!(sig.contains("label_key"), "sig help was: {sig}");
    assert!(sig.contains("checked: Signal<bool>"), "sig help was: {sig}");

    // Verify references to PanelHeader find both definition and usages
    let refs = find_by_id(&responses, 9)
        .get("result")
        .and_then(JsonValue::as_array)
        .expect("refs array");
    assert!(
        refs.len() >= 2,
        "expected >=2 references, got {}",
        refs.len()
    );
}

#[test]
fn context_aware_completions_diagnostics_quickfixes_colors_and_rename() {
    let ws = std::env::temp_dir().join(format!("iney_lsp_full_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(ws.join("locales")).expect("mkdir locales");
    std::fs::create_dir_all(ws.join("ui")).expect("mkdir ui");
    std::fs::write(
        ws.join("locales/en.json"),
        r#"{"app": {"title": "My App", "save": "Save"}}"#,
    )
    .expect("write en.json");
    std::fs::write(
        ws.join("locales/ru.json"),
        r#"{"app": {"title": "Моё приложение", "save": "Сохранить"}}"#,
    )
    .expect("write ru.json");

    let doc_path = ws.join("ui/test.iney");
    let doc_uri = path_to_uri(&doc_path);
    let doc_src = "\
state hovered = false
col(bg = $accnt, align = middle, centr, bg_bad = 1)
    row(bg = #3b82f6, bg = $, align = , @cl)
        icon(Se)
        text(@t(\"app.\"), color = @if hovered { $accent } else { $text })
";

    let mut input = Vec::new();
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(1)),
        ("method", JsonValue::str("initialize")),
        (
            "params",
            JsonValue::object([("rootUri", JsonValue::str(path_to_uri(&ws)))]),
        ),
    ])));
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("method", JsonValue::str("textDocument/didOpen")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([
                    ("uri", JsonValue::str(&doc_uri)),
                    ("text", JsonValue::str(doc_src)),
                ]),
            )]),
        ),
    ])));
    // Completion after `$` (line 2, col 28: `    row(bg = #3b82f6, bg = $, align = , @cl)`)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(10)),
        ("method", JsonValue::str("textDocument/completion")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(2)),
                        ("character", JsonValue::u32(28)),
                    ]),
                ),
            ]),
        ),
    ])));
    // Completion after `align = ` (line 2, col 38)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(11)),
        ("method", JsonValue::str("textDocument/completion")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(2)),
                        ("character", JsonValue::u32(38)),
                    ]),
                ),
            ]),
        ),
    ])));
    // Completion after `@cl` (line 2, col 43)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(12)),
        ("method", JsonValue::str("textDocument/completion")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(2)),
                        ("character", JsonValue::u32(43)),
                    ]),
                ),
            ]),
        ),
    ])));
    // Completion inside `icon(Se)` (line 3, col 15)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(13)),
        ("method", JsonValue::str("textDocument/completion")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(3)),
                        ("character", JsonValue::u32(15)),
                    ]),
                ),
            ]),
        ),
    ])));
    // Completion inside `@t("app.")` (line 4, col 21)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(14)),
        ("method", JsonValue::str("textDocument/completion")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(4)),
                        ("character", JsonValue::u32(21)),
                    ]),
                ),
            ]),
        ),
    ])));
    // Document colors -> should find `#3b82f6`
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(15)),
        ("method", JsonValue::str("textDocument/documentColor")),
        (
            "params",
            JsonValue::object([(
                "textDocument",
                JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
            )]),
        ),
    ])));
    // Code actions on line 1 (`$accnt`, `centr`)
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(16)),
        ("method", JsonValue::str("textDocument/codeAction")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "range",
                    JsonValue::object([
                        (
                            "start",
                            JsonValue::object([
                                ("line", JsonValue::u32(1)),
                                ("character", JsonValue::u32(0)),
                            ]),
                        ),
                        (
                            "end",
                            JsonValue::object([
                                ("line", JsonValue::u32(1)),
                                ("character", JsonValue::u32(55)),
                            ]),
                        ),
                    ]),
                ),
            ]),
        ),
    ])));
    // Rename `hovered` -> `is_hovered`
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(17)),
        ("method", JsonValue::str("textDocument/rename")),
        (
            "params",
            JsonValue::object([
                (
                    "textDocument",
                    JsonValue::object([("uri", JsonValue::str(&doc_uri))]),
                ),
                (
                    "position",
                    JsonValue::object([
                        ("line", JsonValue::u32(0)),
                        ("character", JsonValue::u32(8)),
                    ]),
                ),
                ("newName", JsonValue::str("is_hovered")),
            ]),
        ),
    ])));
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", JsonValue::u32(99)),
        ("method", JsonValue::str("shutdown")),
    ])));
    input.extend_from_slice(&frame(&JsonValue::object([
        ("jsonrpc", JsonValue::str("2.0")),
        ("method", JsonValue::str("exit")),
    ])));

    let mut reader = Cursor::new(input);
    let mut output = Vec::new();
    let mut server = IneyLspServer::new(ws.clone());
    server.run_stdio(&mut reader, &mut output).expect("run lsp");

    let responses = read_all_responses(&output);

    // Diagnostics notification checks
    let diag_msg = responses
        .iter()
        .find(|m| {
            m.get("method").and_then(JsonValue::as_str) == Some("textDocument/publishDiagnostics")
        })
        .expect("diagnostics notification")
        .to_json_string();
    assert!(
        diag_msg.contains("unknown theme token `$accnt` (did you mean `$accent`?)"),
        "diags: {diag_msg}"
    );
    assert!(
        diag_msg.contains("invalid `align = middle`"),
        "diags: {diag_msg}"
    );
    assert!(
        diag_msg.contains("unknown flag `centr`"),
        "diags: {diag_msg}"
    );
    assert!(
        diag_msg.contains("unknown property `bg_bad`"),
        "diags: {diag_msg}"
    );

    // Theme completion checks
    let c_theme = find_by_id(&responses, 10).to_json_string();
    assert!(c_theme.contains("$accent") && c_theme.contains("$surface_hover"));

    // Enum completion checks
    let c_align = find_by_id(&responses, 11).to_json_string();
    assert!(c_align.contains("\"label\":\"center\"") && c_align.contains("\"label\":\"stretch\""));

    // Event completion checks
    let c_event = find_by_id(&responses, 12).to_json_string();
    assert!(c_event.contains("\"@click\"") && c_event.contains("\"@click_async\""));

    // Icon completion checks
    let c_icon = find_by_id(&responses, 13).to_json_string();
    assert!(c_icon.contains("\"label\":\"Search\""));

    // i18n completion checks (with RU & EN docs!)
    let c_i18n = find_by_id(&responses, 14).to_json_string();
    assert!(c_i18n.contains("app.title") && c_i18n.contains("Моё приложение"));

    // Document color checks
    let colors = find_by_id(&responses, 15)
        .get("result")
        .and_then(JsonValue::as_array)
        .expect("colors");
    assert_eq!(colors.len(), 1);

    // Quick-fix code actions checks
    let actions = find_by_id(&responses, 16).to_json_string();
    assert!(
        actions.contains("Replace with `$accent`"),
        "actions: {actions}"
    );
    assert!(
        actions.contains("Replace with `center`"),
        "actions: {actions}"
    );

    // Rename checks
    let ren = find_by_id(&responses, 17).to_json_string();
    assert!(ren.contains("is_hovered"), "rename: {ren}");

    let _ = std::fs::remove_dir_all(&ws);
}
