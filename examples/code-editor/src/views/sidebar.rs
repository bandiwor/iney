//! Left IDE sidebar (Explorer, Workspace Search, Document Outline) using reusable `PanelHeader`.

use iney::prelude::*;
use iney::text::TextWrap;

use crate::components::PanelHeader;
use crate::workspace::{SidebarMode, Workspace};

pub fn build_sidebar(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let mode = ws.sidebar_mode;
    let ws_tree = ws.clone();
    let ctx_tree = ctx.clone();
    let ws_open_file = ws.clone();
    let ws_open_dir = ws.clone();
    let ws_new = ws.clone();
    let ws_search = ws.clone();
    let ws_outline = ws.clone();

    let ws_empty_folder = ws.clone();
    let ws_empty_file = ws.clone();
    let ws_has_items = ws.clone();
    let ws_has_items_tree = ws.clone();
    let ws_has_items_open_file = ws.clone();
    let ws_has_items_open_dir = ws.clone();

    let header = PanelHeader::builder()
        .title(move || match mode.get() {
            SidebarMode::Explorer => t("sidebar.explorer"),
            SidebarMode::Search => t("sidebar.search"),
            SidebarMode::Outline => t("sidebar.outline"),
        })
        .child(
            with_tooltip_reactive(
                theme,
                tool_button(theme, Icon::Plus, "New file (Ctrl+N)", move || {
                    let _ = ws_new.create_new_file();
                }),
                || t("actions.new_file"),
                TooltipConfig::new().bottom().shortcut("Ctrl+N"),
            )
            .visible_when(move || mode.get() == SidebarMode::Explorer),
        )
        .child(
            with_tooltip_reactive(
                theme,
                tool_button(theme, Icon::FolderOpen, "Open file (Ctrl+O)", move || {
                    ws_open_file.open_file_picker();
                }),
                || t("actions.open_file"),
                TooltipConfig::new().bottom().shortcut("Ctrl+O"),
            )
            .visible_when(move || {
                mode.get() == SidebarMode::Explorer
                    && (ws_has_items_open_file.root_dir.get().is_some()
                        || !ws_has_items_open_file.tree_roots.with(Vec::is_empty))
            }),
        )
        .child(
            with_tooltip_reactive(
                theme,
                tool_button(
                    theme,
                    Icon::Folder,
                    "Open folder (Ctrl+Shift+O)",
                    move || ws_open_dir.open_folder_picker(),
                ),
                || t("actions.open_folder"),
                TooltipConfig::new().bottom().shortcut("Ctrl+Shift+O"),
            )
            .visible_when(move || {
                mode.get() == SidebarMode::Explorer
                    && (ws_has_items_open_dir.root_dir.get().is_some()
                        || !ws_has_items_open_dir.tree_roots.with(Vec::is_empty))
            }),
        )
        .render();

    let empty_explorer = col()
        .w_full()
        .flex_grow(1.0)
        .p(16.0)
        .gap(10.0)
        .align(Align::Start)
        .visible_when(move || {
            ws_has_items.root_dir.get().is_none() && ws_has_items.tree_roots.with(Vec::is_empty)
        })
        .child(
            text_reactive(|| t("sidebar.no_folder"))
                .font_size(12.5)
                .font_weight(600)
                .bind_text_color(move || theme.get().text),
        )
        .child(
            text_reactive(|| t("sidebar.no_folder_hint"))
                .font_size(12.0)
                .bind_text_color(move || theme.get().text_muted),
        )
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(Edges::new(4.0, 0.0, 0.0, 0.0))
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(10.0)
                        .rounded(8.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Open folder")
                        .bind_bg(move || theme.get().accent)
                        .bind_hover_bg(move || theme.get().accent_hover)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || ws_empty_folder.open_folder_picker())
                        .child(
                            text_reactive(|| t("actions.open_folder"))
                                .font_size(12.5)
                                .font_weight(600)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().accent_fg),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(10.0)
                        .rounded(8.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Open file")
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_border(1.0, move || theme.get().border_subtle)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || ws_empty_file.open_file_picker())
                        .child(
                            text_reactive(|| t("actions.open_file"))
                                .font_size(12.5)
                                .font_weight(600)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text),
                        ),
                ),
        );

    let ws_focus_watch = ws.clone();
    create_effect(move || {
        let active = ws_focus_watch.active_id.get();
        let cur_mode = ws_focus_watch.sidebar_mode.get();
        let open = ws_focus_watch.sidebar_open.get();
        let _root = ws_focus_watch.root_dir.get();
        let has_tree = !ws_focus_watch.tree_roots.with(Vec::is_empty);
        if active.is_none() && open && cur_mode == SidebarMode::Explorer && has_tree {
            ws_focus_watch.focus_explorer_if_idle();
        }
    });

    let explorer_pane = col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .visible_when(move || mode.get() == SidebarMode::Explorer)
        .child(empty_explorer)
        .child(
            tree_view_flat(
                theme,
                ws.tree_roots,
                ws.tree_state.clone(),
                move |id| {
                    if let Err(err) = ws_tree.open_tree_item(id)
                        && let Some(toasts) = ctx_tree.toasts()
                    {
                        toasts.danger(format!("{}: {err}", t("toast.open_failed")));
                    }
                },
                None,
            )
            .focus_handle(ws.tree_focus)
            .visible_when(move || {
                ws_has_items_tree.root_dir.get().is_some()
                    || !ws_has_items_tree.tree_roots.with(Vec::is_empty)
            }),
        );

    let search_q = ws.global_search_query;
    let search_open_bufs = ws.search_in_open_buffers;
    let search_in_ws = ws.search_in_project;
    let tabs_rev = ws.tabs_revision;
    let root_dir = ws.root_dir;
    let scope_row = row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .align_center()
        .child(build_scope_checkbox(
            theme,
            "sidebar.search_open_buffers",
            "Search open buffers",
            search_open_bufs,
        ))
        .child(build_scope_checkbox(
            theme,
            "sidebar.search_workspace",
            "Search workspace files",
            search_in_ws,
        ));

    let search_pane = col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(8.0)
        .visible_when(move || mode.get() == SidebarMode::Search)
        .child(search_input(
            theme,
            t("sidebar.search_placeholder"),
            search_q,
        ))
        .child(scope_row)
        .child(
            scroll_y()
                .w_full()
                .flex_grow(1.0)
                .min_h(0.0)
                .gap(4.0)
                .bind_children(
                    move || {
                        if mode.get() != SidebarMode::Search {
                            return None;
                        }
                        Some((
                            search_q.get(),
                            tabs_rev.get(),
                            search_open_bufs.get(),
                            search_in_ws.get(),
                            root_dir.get(),
                        ))
                    },
                    move |state| {
                        let Some((q, _, in_open, in_ws, _)) = state else {
                            return Vec::new();
                        };
                        if !in_open && !in_ws {
                            return vec![
                                text_reactive(move || t("sidebar.search_select_scope"))
                                    .font_size(12.0)
                                    .p(6.0)
                                    .bind_text_color(move || theme.get().text_muted),
                            ];
                        }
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
                                let hit_path = hit.path.clone();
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
                                            let opened = if ws_jump.open_buffer(&bid) {
                                                true
                                            } else if let Some(ref p) = hit_path {
                                                ws_jump.open_path(p).is_ok()
                                            } else {
                                                false
                                            };
                                            if opened && let Some(buf) = ws_jump.active_buffer() {
                                                buf.editor.jump_to_byte(byte_off);
                                            }
                                        },
                                    )
                                        row(w = 100%, gap = 6px, align = center)
                                            row(grow = 1, min_w = 0px, clip = true)
                                                text(title, grow = 1, min_w = 0px, font_size = 11.5px, font_weight = 650, text_wrap = ellipsis, color = @theme.get().accent)
                                            text(loc, font_size = 10.5px, font_family = "monospace", text_wrap = nowrap, color = @theme.get().text_muted)
                                        row(w = 100%, clip = true)
                                            text(preview, grow = 1, min_w = 0px, font_size = 11.5px, font_family = "monospace", text_wrap = ellipsis, color = @theme.get().text)
                                }
                            })
                            .collect()
                    },
                ),
        );

    let ws_outline_key = ws_outline.clone();
    let outline_pane = scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(4.0)
        .visible_when(move || mode.get() == SidebarMode::Outline)
        .bind_children(
            move || {
                if mode.get() != SidebarMode::Outline {
                    return None;
                }
                let active = ws_outline_key.active_id.get();
                let content_ver = active
                    .as_deref()
                    .and_then(|id| {
                        ws_outline_key
                            .buffers
                            .borrow()
                            .get(id)
                            .map(|b| b.editor.content_version.get())
                    })
                    .unwrap_or(0);
                Some((active, content_ver, ws_outline_key.tabs_revision.get()))
            },
            move |state| {
                let Some((active, _, _)) = state else {
                    return Vec::new();
                };
                let Some(buf) = active.and_then(|id| ws_outline.buffers.borrow().get(&id).cloned())
                else {
                    return vec![
                        text_reactive(move || t("sidebar.no_symbols"))
                            .font_size(12.0)
                            .p(6.0)
                            .bind_text_color(move || theme.get().text_muted),
                    ];
                };
                let syms = buf.editor.with_doc(|doc| {
                    crate::analyzer::extract_symbols(doc.text(), buf.language)
                });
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
                                row(grow = 1, min_w = 0px, gap = 7px, align = center, clip = true)
                                    badge(kind, accent = true)
                                    row(grow = 1, min_w = 0px, clip = true)
                                        text(name, grow = 1, min_w = 0px, font_size = 12.5px, font_family = "monospace", text_wrap = ellipsis, color = @theme.get().text)
                                text(line_lbl, font_size = 11px, font_family = "monospace", text_wrap = nowrap, color = @theme.get().text_muted)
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

fn build_scope_checkbox(
    theme: Theme,
    label_key: &'static str,
    aria: &'static str,
    checked: Signal<bool>,
) -> View {
    row()
        .gap(6.0)
        .px(4.0)
        .py(3.0)
        .rounded(5.0)
        .align_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Checkbox)
        .aria_label(aria)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || checked.update(|v| *v = !*v))
        .on_key(move |key, _| {
            if matches!(key, Key::Space | Key::Enter) {
                checked.update(|v| *v = !*v);
                true
            } else {
                false
            }
        })
        .child(
            row()
                .w(14.0)
                .h(14.0)
                .rounded(4.0)
                .align_center()
                .justify_center()
                .bind_bg(move || {
                    let t = theme.get();
                    if checked.get() {
                        t.accent
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_border(1.0, move || {
                    let t = theme.get();
                    if checked.get() { t.accent } else { t.border }
                })
                .child(icon_colored(Icon::Check, 9.5, move || {
                    let t = theme.get();
                    if checked.get() {
                        t.accent_fg
                    } else {
                        Color::TRANSPARENT
                    }
                })),
        )
        .child(
            text_reactive(move || t(label_key))
                .font_size(11.5)
                .font_weight(500)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .bind_text_color(move || {
                    let t = theme.get();
                    if checked.get() { t.text } else { t.text_muted }
                }),
        )
}
