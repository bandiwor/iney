//! `iney-plugins` — zero-C-dependency runtime plugin platform for `iney` applications and IDEs.
//!
//! # Architecture (Zero Per-Frame Scripting Overhead)
//! - **Pure-Rust Sandboxed Rhai** ([`RhaiScript`]): runs only on lifecycle hooks (`on_load`,
//!   `on_command`, `on_action`, `on_before_save`, `on_analyze`, `on_lsp_init`) with strict
//!   operation, depth, and memory limits — never inside frame layout or paint.
//! - **GPU-Backed `UiSkin` Themes** ([`manifest::parse_skin_toml`]): declarative TOML themes with
//!   OKLCH colors, translucent gradients, Dual-Kawase `backdrop_blur` (Liquid Glass), specular rims,
//!   and corner radii executed natively on Vulkan.
//! - **Custom SVG Vector Icon Packs** ([`manifest::parse_icons_toml`]): overrides built-in UI icons
//!   and adds file/extension vector icons cached directly in the GPU atlas.
//! - **Dynamic Locale Packs**: hot-loads JSON translation bundles into `iney_i18n::I18n` live.
//! - **Runtime `.iney` Templates & Widget Overrides** ([`RuntimeTemplate`]): parsed once on load
//!   and mounted into native `iney-core`/`iney-ui` scene nodes bound to fine-grained reactive
//!   `Signal<PluginValue>` slots.
//! - **Native Multi-Threaded Stdio LSP Client** ([`LspClient`], [`LspManager`]): connects any
//!   existing Language Server (`rust-analyzer`, `clangd`, `pyright`, `iney-lsp`) over `stdin`/`stdout`
//!   JSON-RPC 2.0 with off-UI-thread diagnostics, hover, and completions.
//! - **Extensions Backend** ([`PluginManager`]): discovery, hot-reload, enable/disable, install
//!   from folder, uninstall, starter scaffolding, and reactive settings schemas.

pub mod json_lite;
#[cfg(feature = "lsp")]
pub mod lsp_client;
pub mod manager;
pub mod manifest;
pub mod runtime_iney;
pub mod script;
pub mod toml_lite;
pub mod value;

#[cfg(test)]
mod tests;

pub use json_lite::{JsonValue, parse_json};
#[cfg(feature = "lsp")]
pub use lsp_client::{
    LspClient, LspCodeAction, LspCompletionItem, LspDiagnostic, LspLocation, LspManager, LspStatus,
    LspTextEdit, LspWorkspaceEdit, file_uri_to_path, path_to_file_uri,
};
pub use manager::{PluginInfo, PluginManager, PluginSource, StarterTemplate};
pub use manifest::{
    CommandContribution, ContextMenuContribution, ContextMenuTarget, LocaleContribution,
    LspServerSpec, PluginCategory, PluginManifest, PluginPermissions, SettingKind, SettingSchema,
    SidebarPanelContribution, StatusItemContribution, WidgetOverrideContribution, parse_color,
    parse_icons_toml, parse_skin_toml,
};
pub use runtime_iney::{ActionDispatcher, RtNode, RuntimeTemplate};
pub use script::{RhaiScript, ScriptContext, ScriptDiagnostic, ScriptEffects, ScriptToast};
pub use toml_lite::{TomlValue, parse_toml};
pub use value::{PluginStateStore, PluginValue};
