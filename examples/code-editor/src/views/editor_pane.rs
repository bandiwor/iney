//! Center editor workspace (tab bar, breadcrumb, inline Find/Replace `.iney`, code editor,
//! welcome screen `.iney`, and vertical split with the bottom panel).

use std::rc::Rc;

use iney::prelude::*;

use crate::views::bottom_panel::build_bottom_panel;
use crate::workspace::Workspace;

pub fn build_center_stack(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let ws_sel = ws.clone();
    let ws_close = ws.clone();
    let ws_detach = ws.clone();
    let ctx_detach = ctx.clone();

    let tabs_strip = tab_bar(
        theme,
        ws.tabs,
        ws.active_id,
        move |id| {
            let _ = ws_sel.open_buffer(id);
        },
        move |id| ws_close.close_tab(id),
        Some(Rc::new(move |id| {
            if ws_detach.detach_tab_to_window(id, &ctx_detach).is_some()
                && let Some(toasts) = ctx_detach.toasts()
            {
                toasts.info(t("toast.detached"));
            }
        })),
    );

    let ws_bc = ws.clone();
    let active_sig = ws.active_id;
    let root_sig = ws.root_dir;
    let breadcrumb_bar = col()
        .w_full()
        .visible_when(move || active_sig.get().is_some())
        .bind_bg(move || theme.get().bg)
        .child(
            row()
                .w_full()
                .h(30.0)
                .px(12.0)
                .gap(10.0)
                .align_center()
                .justify_between()
                .bind_children(
                    move || (active_sig.get(), root_sig.get()),
                    move |(active, _root)| {
                        let Some(id) = active else {
                            return Vec::new();
                        };
                        let rel = ws_bc.display_path(&id);
                        let parts: Vec<(String, Rc<dyn Fn()>)> = rel
                            .split(['/', '\\'])
                            .filter(|seg| !seg.is_empty())
                            .map(|seg| (seg.to_owned(), Rc::new(|| {}) as Rc<dyn Fn()>))
                            .collect();
                        let lang = ws_bc
                            .buffers
                            .borrow()
                            .get(&id)
                            .map_or(SyntaxLanguage::Plain, |b| b.language);
                        vec![
                            row()
                                .flex_grow(1.0)
                                .min_w(0.0)
                                .h_full()
                                .align_center()
                                .clip()
                                .child(breadcrumb(theme, parts)),
                            badge(theme, lang.label(), true),
                        ]
                    },
                ),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        );

    let find_bar = build_find_replace_bar(ws);

    let ws_editor = ws.clone();
    let editor_slot = dynamic_view(
        move || active_sig.get(),
        move |active| {
            let Some(buf) = active.and_then(|id| ws_editor.buffers.borrow().get(&id).cloned())
            else {
                return build_welcome_view(&ws_editor);
            };
            let cfg = CodeEditorConfig {
                minimap_visible: Some(ws_editor.show_minimap),
                font_size_signal: Some(ws_editor.editor_font_size),
                auto_close_signal: Some(ws_editor.auto_close_pairs),
                ..CodeEditorConfig::default()
            };
            code_editor(theme, &buf.editor, cfg)
        },
    )
    .w_full()
    .flex_grow(1.0)
    .min_h(0.0)
    .clip();

    let editor_area = col()
        .w_full()
        .h_full()
        .clip()
        .child(tabs_strip)
        .child(breadcrumb_bar)
        .child(find_bar)
        .child(editor_slot);

    let bottom_panel = build_bottom_panel(theme, ws, ctx);
    let always_open = create_signal(true);

    resizable_split_collapsible(
        theme,
        SplitOrientation::Vertical,
        ws.bottom_height,
        always_open,
        ws.bottom_open,
        SplitConfig {
            min_first: 110.0,
            max_first: 560.0,
            min_second: 180.0,
            default_first: 210.0,
            handle_size: 1.0,
            size_second: true,
        },
        editor_area,
        bottom_panel,
    )
}

fn build_find_replace_bar(ws: &Workspace) -> View {
    let find_open = ws.find_open;
    let find_q = ws.find_query;
    let case_s = ws.find_case_sensitive;

    // Track `active_id` as well as query/case/open so closing or switching tabs keeps
    // search highlights, match counters, and Replace synchronized immediately.
    let ws_sync = ws.clone();
    create_effect(move || {
        let q = find_q.get();
        let cs = case_s.get();
        let active = ws_sync.active_id.get();
        if find_open.get()
            && let Some(id) = active
            && let Some(buf) = ws_sync.buffers.borrow().get(&id).cloned()
        {
            buf.editor.update_search(q, cs);
        }
    });

    include_ui!("../../ui/find_bar.iney")
}

fn build_welcome_view(ws: &Workspace) -> View {
    include_ui!("../../ui/welcome.iney")
}
