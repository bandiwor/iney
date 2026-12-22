//! Ensure Final Newline on Save IDE plugin.

use iney::prelude::*;

use super::{IdePlugin, PluginMeta};

pub const PLUGIN_ID: &str = "final-newline";

/// Ensures non-empty saved files end with a trailing `\n` (POSIX convention).
pub struct FinalNewlinePlugin;

impl IdePlugin for FinalNewlinePlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: PLUGIN_ID,
            name_key: "plugins.final_nl_name",
            desc_key: "plugins.final_nl_desc",
            icon: Icon::FileCode,
            default_enabled: false,
        }
    }

    fn on_before_save(&self, editor: &CodeEditorState) {
        let txt = editor.text();
        if !txt.is_empty() && !txt.ends_with('\n') {
            let end_byte = txt.len();
            editor.jump_to_byte(end_byte);
            editor.insert_text("\n");
        }
    }
}
