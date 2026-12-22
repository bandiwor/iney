//! Auto-Close Brackets & Quotes IDE plugin descriptor.

use iney::prelude::*;

use super::{IdePlugin, PluginMeta};

pub const PLUGIN_ID: &str = "auto-pairs";

/// Controls live bracket/quote auto-closing across all open editor buffers and detached windows.
pub struct AutoPairsIdePlugin;

impl IdePlugin for AutoPairsIdePlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: PLUGIN_ID,
            name_key: "plugins.auto_pairs_name",
            desc_key: "plugins.auto_pairs_desc",
            icon: Icon::Code,
            default_enabled: true,
        }
    }
}
