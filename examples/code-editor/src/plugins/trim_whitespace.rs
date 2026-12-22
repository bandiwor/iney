//! Trim Trailing Whitespace on Save IDE plugin.

use iney::prelude::*;

use super::{IdePlugin, PluginMeta};

pub const PLUGIN_ID: &str = "trim-whitespace";

/// Strips trailing spaces and tabs from every line right before saving to disk.
pub struct TrimWhitespacePlugin;

impl IdePlugin for TrimWhitespacePlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: PLUGIN_ID,
            name_key: "plugins.trim_ws_name",
            desc_key: "plugins.trim_ws_desc",
            icon: Icon::Sliders,
            default_enabled: false,
        }
    }

    fn on_before_save(&self, editor: &CodeEditorState) {
        let _ = editor.trim_trailing_whitespace();
    }
}
