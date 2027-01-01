//! Center editor workspace compiled from `ui/editor_pane.iney`, `ui/find_bar.iney`, and
//! `ui/welcome.iney`.

use iney::prelude::*;

use crate::views::bottom_panel::build_bottom_panel;
use crate::workspace::{Workspace, WorkspacePane};

pub fn build_center_stack(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let find_bar = build_find_replace_bar(ws);
    let bottom_panel = build_bottom_panel(theme, ws, ctx);

    let active_sig = ws.active_id;
    let ws_editor = ws.clone();
    let ctx_editor = ctx.clone();
    let editor_slot = dynamic_view(
        move || active_sig.get(),
        move |active| {
            let ws_cleanup = ws_editor.clone();
            on_cleanup(move || ws_cleanup.drain_pending_buffer_disposals());
            let Some(buf) = active.and_then(|id| ws_editor.buffers.borrow().get(&id).cloned())
            else {
                return include_ui!("../../ui/welcome.iney");
            };
            let ed_ctx = buf.editor.clone();
            let ws_ctx = ws_editor.clone();
            let ws_foc = ws_editor.clone();
            let app_ctx = ctx_editor.clone();
            let view = ui! {
                code_editor(
                    &buf.editor,
                    minimap = ws_editor.show_minimap,
                    font_size = ws_editor.editor_font_size,
                    auto_close = ws_editor.auto_close_pairs,
                    tab_spaces = ws_editor.tab_spaces,
                    @context_menu(pos) = crate::context_menus::open_editor_context_menu(&ws_ctx, &app_ctx, &ed_ctx, pos),
                )
            };
            view.also_on_focus(move |_| ws_foc.active_pane.set(WorkspacePane::Editor))
        },
    )
    .w_full()
    .flex_grow(1.0)
    .min_h(0.0)
    .clip();

    include_ui!("../../ui/editor_pane.iney")
}

fn build_find_replace_bar(ws: &Workspace) -> View {
    let ws_sync = ws.clone();
    create_effect(move || {
        let q = ws_sync.find_query.get();
        let cs = ws_sync.find_case_sensitive.get();
        if ws_sync.find_open.get()
            && let Some(buf) = ws_sync.active_buffer()
        {
            buf.editor.update_search(q, cs);
        }
    });

    include_ui!("../../ui/find_bar.iney")
}
