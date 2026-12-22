//! Bottom panel (Problems / Output / Terminal / Metrics) powered by `ui/bottom_panel.iney`.

use iney::prelude::*;

use crate::components::PanelTab;
use crate::workspace::{BottomTab, Workspace};

pub fn build_bottom_panel(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let telemetry = ctx.telemetry();
    let terminal_body = crate::terminal::view::build_terminal_pane(theme, ws);
    include_ui!("../../ui/bottom_panel.iney")
}
