//! Left IDE sidebar (Explorer, Workspace Search, Document Outline) compiled from `ui/sidebar.iney`.

use iney::prelude::*;

use crate::components::{PanelHeader, ScopeCheckbox};
use crate::views::extensions::{build_active_plugin_panel, build_extensions_pane};
use crate::workspace::{SidebarMode, Workspace, WorkspacePane};

pub fn build_sidebar(ws: &Workspace, ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws_focus = ws.clone();
    create_effect(move || {
        let active = ws_focus.active_id.get();
        let cur_mode = ws_focus.sidebar_mode.get();
        let open = ws_focus.sidebar_open.get();
        let _root = ws_focus.root_dir.get();
        let has_tree = !ws_focus.tree_roots.with(Vec::is_empty);
        if active.is_none() && open && cur_mode == SidebarMode::Explorer && has_tree {
            ws_focus.focus_explorer_if_idle();
        }
    });

    let extensions_pane = build_extensions_pane(theme, ws, ctx);
    let plugin_panel_pane = build_active_plugin_panel(theme, ws, ctx);
    let ws_pane = ws.clone();
    let view = include_ui!("../../ui/sidebar.iney")
        .focus_handle(ws.sidebar_focus)
        .also_on_focus(move |_| ws_pane.active_pane.set(WorkspacePane::Sidebar));
    bind_skin_surface(
        view,
        theme,
        SurfaceRole::Panel,
        |t| t.surface,
        |_| (0.0, Color::TRANSPARENT),
        None,
        |_| None,
    )
}
