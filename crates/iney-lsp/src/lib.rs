//! Standalone zero-dependency Language Server Protocol (LSP) engine for `.iney` UI DSL files.
//!
//! Capabilities:
//! - Full semantic highlighting (`textDocument/semanticTokens/full`);
//! - Context-aware autocomplete (`textDocument/completion`) for tags, props, enum values,
//!   bare flags, short `@events`, Sass `$theme` tokens, `Icon` variants, local bindings,
//!   workspace custom components & their props, and `locales/*.json` keys;
//! - Real-time diagnostics (`textDocument/publishDiagnostics`) & quick-fix code actions;
//! - Rich Markdown hover (`textDocument/hover`), signature help (`textDocument/signatureHelp`),
//!   and inlay hints (`textDocument/inlayHint`) with live i18n previews;
//! - Go-to-definition (`textDocument/definition`), references, local rename, document/workspace
//!   symbols, inline hex color swatches (`textDocument/documentColor`), and folding ranges.

pub mod analyzer;
pub mod catalog;
pub mod features;
pub mod json;
pub mod lexer;
pub mod protocol;
pub mod semantic_tokens;
pub mod server;
pub mod workspace;

pub use analyzer::{
    Diagnostic, DocumentAnalysis, IneyDiagnostic, Severity, analyze_document, analyze_iney_document,
};
pub use protocol::{read_lsp_message, write_lsp_message};
pub use server::IneyLspServer;
pub use workspace::{
    ComponentParam, ComponentSymbol, LocaleIndex, WorkspaceIndex, find_component_definition,
    index_workspace, load_workspace_i18n_keys,
};
