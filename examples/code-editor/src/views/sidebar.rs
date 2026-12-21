//! Left IDE sidebar (Explorer, Workspace Search, Document Outline) using reusable `PanelHeader`.

use iney::prelude::*;

use crate::components::PanelHeader;
use crate::workspace::{SidebarMode, Workspace};

pub fn build_sidebar(theme: Theme, ws: &Workspace) -> View {
    let mode = ws.sidebar_mode;
    let ws_tree = ws.clone();
    let ws_search = ws.clone();
    let ws_outline = ws.clone();

    let header = PanelHeader::builder()
        .title(move || match mode.get() {
            SidebarMode::Explorer => t("sidebar.explorer"),
            SidebarMode::Search => t("sidebar.search"),
            SidebarMode::Outline => t("sidebar.outline"),
        })
        .render();

    let explorer_pane = col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .visible_when(move || mode.get() == SidebarMode::Explorer)
        .child(tree_view_flat(
            theme,
            ws.tree_roots,
            ws.tree_state.clone(),
            move |id| {
                let _ = ws_tree.open_buffer(id);
            },
            None,
        ));

    let search_q = ws.global_search_query;
    let search_pane = col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(8.0)
        .visible_when(move || mode.get() == SidebarMode::Search)
        .child(search_input(
            theme,
            "Search across open buffers...",
            search_q,
        ))
        .child(
            scroll_y()
                .w_full()
                .flex_grow(1.0)
                .min_h(0.0)
                .gap(4.0)
                .bind_children(
                    move || (search_q.get(), ws_search.tabs_revision.get()),
                    move |(q, _)| {
                        let hits = ws_search.search_workspace(&q);
                        if hits.is_empty() {
                            return vec![
                                text_reactive(move || t("sidebar.no_matches"))
                                    .font_size(12.0)
                                    .p(6.0)
                                    .bind_text_color(move || theme.get().text_muted),
                            ];
                        }
                        hits.into_iter()
                            .map(|hit| {
                                let ws_jump = ws_search.clone();
                                let bid = hit.buffer_id.clone();
                                let byte_off = hit.byte_offset;
                                let loc = format!("L{}:{}", hit.line + 1, hit.col + 1);
                                let aria = format!("{}:{}", hit.buffer_title, hit.line + 1);
                                let title = hit.buffer_title;
                                let preview = hit.preview;
                                ui! {
                                    col(
                                        w = 100%,
                                        px = 8px,
                                        py = 6px,
                                        gap = 2px,
                                        rounded = 7px,
                                        cursor = pointer,
                                        role = button,
                                        aria_label = aria,
                                        hover_bg = @theme.get().surface_hover,
                                        @click = {
                                            if ws_jump.open_buffer(&bid)
                                                && let Some(buf) = ws_jump.active_buffer()
                                            {
                                                buf.editor.jump_to_byte(byte_off);
                                            }
                                        },
                                    )
                                        row(w = 100%, justify = between)
                                            text(title, font_size = 11.5px, font_weight = 650, color = @theme.get().accent)
                                            text(loc, font_size = 10.5px, font_family = "monospace", color = @theme.get().text_muted)
                                        text(preview, font_size = 11.5px, font_family = "monospace", text_wrap = nowrap, color = @theme.get().text)
                                }
                            })
                            .collect()
                    },
                ),
        );

    let outline_pane = scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(4.0)
        .visible_when(move || mode.get() == SidebarMode::Outline)
        .bind_children(
            move || (ws_outline.active_id.get(), ws_outline.tabs_revision.get()),
            move |(active, _)| {
                let Some(buf) = active.and_then(|id| ws_outline.buffers.borrow().get(&id).cloned())
                else {
                    return vec![
                        text_reactive(move || t("sidebar.no_symbols"))
                            .font_size(12.0)
                            .p(6.0)
                            .bind_text_color(move || theme.get().text_muted),
                    ];
                };
                let syms = buf.symbols.get_untracked();
                if syms.is_empty() {
                    return vec![
                        text_reactive(move || t("sidebar.no_symbols"))
                            .font_size(12.0)
                            .p(6.0)
                            .bind_text_color(move || theme.get().text_muted),
                    ];
                }
                syms.into_iter()
                    .map(|sym| {
                        let ed = buf.editor.clone();
                        let target_line = sym.line;
                        let line_lbl = format!(":{}", sym.line + 1);
                        let aria = format!("Jump to {}", sym.name);
                        let name = sym.name;
                        let kind = sym.kind;
                        ui! {
                            row(
                                w = 100%,
                                px = 8px,
                                py = 6px,
                                gap = 8px,
                                rounded = 7px,
                                align = center,
                                justify = between,
                                cursor = pointer,
                                role = button,
                                aria_label = aria,
                                hover_bg = @theme.get().surface_hover,
                                @click = ed.jump_to_line(target_line),
                            )
                                row(gap = 7px, align = center)
                                    badge(kind, accent = true)
                                    text(name, font_size = 12.5px, font_family = "monospace", text_wrap = nowrap, color = @theme.get().text)
                                text(line_lbl, font_size = 11px, font_family = "monospace", color = @theme.get().text_muted)
                        }
                    })
                    .collect()
            },
        );

    col()
        .w_full()
        .h_full()
        .bind_bg(move || theme.get().surface)
        .child(header)
        .child(explorer_pane)
        .child(search_pane)
        .child(outline_pane)
}
