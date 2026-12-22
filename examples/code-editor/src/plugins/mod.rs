//! Modular IDE plugin system (`IdePlugin`, `PluginRegistry`) replacing ad-hoc monolithic logic.
//!
//! Each built-in IDE capability lives in its own focused module under `plugins/`:
//! - [`auto_pairs`] — smart brackets & string quotes auto-closing
//! - [`diagnostics`] — language-specific static analyzers (Rust, C/C++, `.iney`, JSON, TOML)
//! - [`outline`] — live document symbol extraction
//! - [`trim_whitespace`] — automatic trailing whitespace cleanup on save
//! - [`final_newline`] — automatic trailing newline normalization on save

pub mod auto_pairs;
pub mod diagnostics;
pub mod final_newline;
pub mod outline;
pub mod trim_whitespace;

use std::rc::Rc;
use std::sync::Arc;

use iney::prelude::*;

pub use auto_pairs::AutoPairsIdePlugin;
pub use diagnostics::DiagnosticsPlugin;
pub use final_newline::FinalNewlinePlugin;
pub use outline::{OutlinePlugin, OutlineSymbol};
pub use trim_whitespace::TrimWhitespacePlugin;

/// Static metadata describing a registered IDE plugin (rendered in Settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginMeta {
    pub id: &'static str,
    pub name_key: &'static str,
    pub desc_key: &'static str,
    pub icon: Icon,
    pub default_enabled: bool,
}

/// Extensible IDE plugin contract participating in buffer lifecycle, diagnostics, outline, and save hooks.
pub trait IdePlugin: Send + Sync + 'static {
    fn meta(&self) -> PluginMeta;

    /// Invoked right before saving a buffer to disk (when this plugin is enabled).
    fn on_before_save(&self, _editor: &CodeEditorState) {}

    /// Runs language diagnostics for a buffer snapshot off the UI thread (when this plugin is enabled).
    fn analyze(&self, _text: &str, _lang: SyntaxLanguage) -> Vec<Diagnostic> {
        Vec::new()
    }

    /// Extracts navigable outline symbols for a buffer snapshot (when this plugin is enabled).
    fn outline(&self, _text: &str, _lang: SyntaxLanguage) -> Vec<OutlineSymbol> {
        Vec::new()
    }
}

/// Live descriptor pairing a registered [`IdePlugin`] with its reactive enable/disable signal.
#[derive(Clone)]
pub struct PluginEntry {
    pub meta: PluginMeta,
    pub enabled: Signal<bool>,
    plugin: Arc<dyn IdePlugin>,
}

impl std::fmt::Debug for PluginEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginEntry")
            .field("id", &self.meta.id)
            .field("enabled", &self.enabled.get_untracked())
            .finish_non_exhaustive()
    }
}

/// Central registry managing all active IDE plugins and their reactive Settings toggles.
#[derive(Clone)]
pub struct PluginRegistry {
    entries: Rc<Vec<PluginEntry>>,
}

impl std::fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginRegistry")
            .field("count", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl PluginRegistry {
    /// Builds the default Iney Studio plugin set, wiring `auto_close_pairs` to the shared signal.
    #[must_use]
    pub fn with_defaults(auto_close_pairs: Signal<bool>) -> Self {
        let mut entries = Vec::new();
        Self::push_with_signal(&mut entries, AutoPairsIdePlugin, auto_close_pairs);
        Self::push(&mut entries, DiagnosticsPlugin);
        Self::push(&mut entries, OutlinePlugin);
        Self::push(&mut entries, TrimWhitespacePlugin);
        Self::push(&mut entries, FinalNewlinePlugin);
        Self {
            entries: Rc::new(entries),
        }
    }

    fn push(entries: &mut Vec<PluginEntry>, plugin: impl IdePlugin) {
        let meta = plugin.meta();
        let enabled = create_signal(meta.default_enabled);
        Self::push_with_signal(entries, plugin, enabled);
    }

    fn push_with_signal(
        entries: &mut Vec<PluginEntry>,
        plugin: impl IdePlugin,
        enabled: Signal<bool>,
    ) {
        let meta = plugin.meta();
        entries.push(PluginEntry {
            meta,
            enabled,
            plugin: Arc::new(plugin),
        });
    }

    /// Returns all registered plugins in display order.
    #[must_use]
    pub fn entries(&self) -> &[PluginEntry] {
        &self.entries
    }

    /// Looks up a plugin's reactive enable signal by stable `id`.
    #[must_use]
    #[allow(dead_code)]
    pub fn enabled_signal(&self, id: &str) -> Option<Signal<bool>> {
        self.entries
            .iter()
            .find(|e| e.meta.id == id)
            .map(|e| e.enabled)
    }

    /// Returns a bitmask of currently enabled plugins while subscribing reactively to all toggles.
    #[must_use]
    pub fn enabled_mask(&self) -> u64 {
        let mut mask = 0_u64;
        for (i, entry) in self.entries.iter().enumerate() {
            if entry.enabled.get() && i < 64 {
                mask |= 1_u64 << i;
            }
        }
        mask
    }

    /// Captures all currently enabled plugins as `Arc<dyn IdePlugin>` for off-UI-thread execution.
    #[must_use]
    pub fn enabled_plugins_snapshot(&self) -> Vec<Arc<dyn IdePlugin>> {
        self.entries
            .iter()
            .filter(|e| e.enabled.get_untracked())
            .map(|e| Arc::clone(&e.plugin))
            .collect()
    }

    /// Runs diagnostics synchronously across all currently enabled plugins (untracked).
    #[must_use]
    pub fn run_diagnostics(&self, text: &str, lang: SyntaxLanguage) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        for entry in self.entries.iter() {
            if entry.enabled.get_untracked() {
                out.extend(entry.plugin.analyze(text, lang));
            }
        }
        out
    }

    /// Runs `on_before_save` hooks across all enabled plugins in registration order.
    pub fn run_before_save(&self, editor: &CodeEditorState) {
        for entry in self.entries.iter() {
            if entry.enabled.get_untracked() {
                entry.plugin.on_before_save(editor);
            }
        }
    }

    /// Extracts symbols from all enabled outline plugins (reactively tracking enable flags).
    #[must_use]
    pub fn run_outline(&self, text: &str, lang: SyntaxLanguage) -> Vec<OutlineSymbol> {
        let mut out = Vec::new();
        for entry in self.entries.iter() {
            if entry.enabled.get() {
                out.extend(entry.plugin.outline(text, lang));
            }
        }
        out
    }
}
