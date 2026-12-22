//! Extensible editing plugin trait ([`CodeEditorPlugin`]) and built-in editing plugins.

mod auto_close;

use iney_text::{CodeDocument, SyntaxLanguage};

pub use auto_close::AutoClosePairsPlugin;

/// Outcome returned by a [`CodeEditorPlugin`] hook when handling a keyboard editing event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginAction {
    /// Plugin did not intercept the event; continue to the next plugin or default editor behavior.
    Pass,
    /// Plugin mutated document text (triggers incremental line refresh, dirty state, and search sync).
    MutatedText,
    /// Plugin moved cursors/selections only without mutating text (zero line rebuilds).
    MovedCursor,
}

/// Pluggable editing hook attached to [`super::CodeEditorState`] for language-aware typing helpers
/// (auto-closing pairs, smart Enter, paired Backspace, snippets, or custom IDE extensions).
pub trait CodeEditorPlugin {
    /// Stable identifier used for inspection and dynamic removal (`state.remove_plugin(id)`).
    fn id(&self) -> &'static str;

    /// Runs before default single-character keyboard typing (not invoked for multi-char pastes).
    fn on_char_input(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _ch: char,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }

    /// Runs before default `Enter` auto-indent handling.
    fn on_enter(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }

    /// Runs before default plain `Backspace` handling (not invoked for `Ctrl+Backspace`).
    fn on_backspace(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }
}
