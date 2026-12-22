//! Multi-language static diagnostics IDE plugin with one focused analyzer per language.

mod c;
mod data;
mod iney_dsl;
mod rust;

use iney::prelude::*;

use super::{IdePlugin, PluginMeta};

pub const PLUGIN_ID: &str = "diagnostics";

/// Live background static diagnostics plugin covering Rust, C/C++, `.iney`, JSON, and TOML.
pub struct DiagnosticsPlugin;

impl IdePlugin for DiagnosticsPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: PLUGIN_ID,
            name_key: "plugins.diagnostics_name",
            desc_key: "plugins.diagnostics_desc",
            icon: Icon::WarningTriangle,
            default_enabled: true,
        }
    }

    fn analyze(&self, text: &str, lang: SyntaxLanguage) -> Vec<Diagnostic> {
        analyze_buffer(text, lang)
    }
}

/// Runs fast incremental syntax & style diagnostics on `text` for `lang`.
pub fn analyze_buffer(text: &str, lang: SyntaxLanguage) -> Vec<Diagnostic> {
    match lang {
        SyntaxLanguage::Rust => rust::analyze(text),
        SyntaxLanguage::C => c::analyze(text),
        SyntaxLanguage::Iney => iney_dsl::analyze(text),
        SyntaxLanguage::Json => data::analyze_json(text),
        SyntaxLanguage::Toml => data::analyze_toml(text),
        SyntaxLanguage::Plain => Vec::new(),
    }
}
