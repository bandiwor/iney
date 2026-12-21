//! Titlebar center quick-open pill & right toolbar compiled directly from `.iney` templates.

use iney::prelude::*;

use crate::components::QuickOpenPill;
use crate::workspace::Workspace;

pub fn build_titlebar_center(_ctx: &AppContext) -> View {
    let ws = use_context::<Workspace>();
    QuickOpenPill(ws)
}

pub fn build_titlebar_right(ctx: &AppContext) -> View {
    include_ui!("../../ui/titlebar_right.iney")
}
