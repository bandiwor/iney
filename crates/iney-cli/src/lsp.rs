//! Re-export of the standalone zero-dependency [`iney_lsp`] `.iney` Language Server
//! for `iney lsp` subcommand compatibility.

pub use iney_lsp::{
    IneyDiagnostic, IneyLspServer, analyze_iney_document, find_component_definition,
    load_workspace_i18n_keys, read_lsp_message, write_lsp_message,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn lsp_server_handles_initialize_diagnostics_completion_hover_and_definition() {
        let ws = std::env::temp_dir().join(format!("iney_cli_lsp_ws_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("locales")).expect("mkdir locales");
        std::fs::create_dir_all(ws.join("src")).expect("mkdir src");
        std::fs::write(
            ws.join("locales/en-US.json"),
            r#"{"home.title": "Home Screen"}"#,
        )
        .expect("write locale");
        std::fs::write(
            ws.join("src/components.rs"),
            "#[iney::component]\nfn StatusBadge() -> View { row() }\n",
        )
        .expect("write component");

        let doc_uri = format!("file://{}/ui/home.iney", ws.display());
        let mut input = Vec::new();
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        input.extend_from_slice(&frame(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{doc_uri}","text":"col\n  p: 16px\n  StatusBadge\n  text(@t(\"missing.key\"))\n  unknown_tag\n"}}}}}}"#
        )));
        input.extend_from_slice(&frame(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{{"textDocument":{{"uri":"{doc_uri}"}},"position":{{"line":3,"character":11}}}}}}"#
        )));
        input.extend_from_slice(&frame(&format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{doc_uri}"}},"position":{{"line":0,"character":1}}}}}}"#
        )));
        input.extend_from_slice(&frame(&format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{doc_uri}"}},"position":{{"line":2,"character":5}}}}}}"#
        )));
        input.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown"}"#));
        input.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","method":"exit"}"#));

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut server = IneyLspServer::new(ws.clone());
        server.run_stdio(&mut reader, &mut output).expect("run lsp");

        let out_str = String::from_utf8(output).expect("utf-8 lsp output");
        assert!(out_str.contains("iney-lsp"));
        assert!(out_str.contains("missing i18n translation key 'missing.key'"));
        assert!(out_str.contains("unknown .iney tag 'unknown_tag'"));
        assert!(out_str.contains("\"label\":\"home.title\""));
        assert!(out_str.contains("Vertical flex column container"));
        assert!(out_str.contains("components.rs"));

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn lsp_understands_iney_components_let_children_and_urls() {
        let ws = std::env::temp_dir().join(format!("iney_cli_lsp_comp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("ui")).expect("mkdir ui");
        let comp_src = "\
component pub PanelHeader(
  title: &str,
  #[prop(default = true)]
  compact: bool,
  #[prop(default)]
  children: Vec<View>,
)
  let url = \"https://iney.dev\"
  row
    px: 8px
    icon(Icon::Search, 14.0)
    hairline(vertical)
    text(title)
    @children children
";
        std::fs::write(ws.join("ui/components.iney"), comp_src).expect("write components.iney");

        let diags = analyze_iney_document(comp_src, None);
        assert!(
            diags.is_empty(),
            "expected zero diagnostics, got: {diags:?}"
        );

        let def = find_component_definition(&ws, "PanelHeader").expect("find .iney component");
        assert!(def.0.ends_with("ui/components.iney"));
        assert_eq!(def.1, 0);

        let _ = std::fs::remove_dir_all(&ws);
    }
}
