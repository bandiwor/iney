//! **Iney Studio** — Advanced native Rust code editor & IDE built 100% atop `iney::prelude::*`
//! and `iney`'s built-in UI component library (`code_editor`, `tab_bar`, `tree_view`,
//! `resizable_split_collapsible`, `command_palette_dynamic`, `DockTree`, `Shell::desktop()`,
//! `I18n`, `KvStore`, and Multi-Window tab detaching).
//!
//! Run live: `cargo run --release -p iney-code-editor`

mod analyzer;
mod workspace;

use std::rc::Rc;

use iney::include_locales;
use iney::prelude::*;
use iney::storage::KvStore;

use crate::workspace::{BottomTab, SidebarMode, Workspace};

fn build_app(include_disk_files: bool, in_memory_storage: bool) -> App {
    let locales = include_locales!("locales/");
    let app = App::new("dev.iney.code-editor")
        .title("Iney Studio")
        .subtitle("Native Rust IDE")
        .size(1340.0, 840.0)
        .min_size(840.0, 560.0)
        .theme(ThemeMode::System);
    let app = if in_memory_storage {
        app.storage_in_memory()
    } else {
        app.storage_auto()
    };
    app.i18n(move |i| i.catalog(locales).default_locale("en"))
        .provide_with(move |ctx| {
            let ws = Workspace::new(include_disk_files);
            if let Some(store) = ctx.storage() {
                hydrate_preferences(&ws, store);
                persist_preferences(&ws, store.clone());
            }
            ws
        })
        .shell(
            Shell::desktop()
                .with_titlebar_center(build_titlebar_center)
                .with_titlebar_right(build_titlebar_right)
                .with_footer(build_status_bar),
        )
}

fn main() -> iney::Result<()> {
    build_app(true, false).run_view(build_ide_workspace)?;
    Ok(())
}

fn hydrate_preferences(ws: &Workspace, store: &KvStore) {
    if let Some(w) = store.get::<f64>("sidebar_width") {
        ws.sidebar_width.set((w as f32).clamp(180.0, 460.0));
    }
    if let Some(h) = store.get::<f64>("bottom_height") {
        ws.bottom_height.set((h as f32).clamp(110.0, 380.0));
    }
    if let Some(m) = store.get::<bool>("show_minimap") {
        ws.show_minimap.set(m);
    }
}

fn persist_preferences(ws: &Workspace, store: KvStore) {
    let sw = ws.sidebar_width;
    let bh = ws.bottom_height;
    let mm = ws.show_minimap;
    let first_sw = std::cell::Cell::new(true);
    let store_sw = store.clone();
    create_effect(move || {
        let v = f64::from(sw.get());
        if !first_sw.replace(false) {
            store_sw.set_deferred("sidebar_width", &v);
        }
    });
    let first_bh = std::cell::Cell::new(true);
    let store_bh = store.clone();
    create_effect(move || {
        let v = f64::from(bh.get());
        if !first_bh.replace(false) {
            store_bh.set_deferred("bottom_height", &v);
        }
    });
    let first_mm = std::cell::Cell::new(true);
    create_effect(move || {
        let v = mm.get();
        if !first_mm.replace(false) {
            store.set_deferred("show_minimap", &v);
        }
    });
}

fn cycle_theme(ctx: &AppContext) {
    let theme = ctx.theme();
    let cur = theme.get_untracked();
    if cur.high_contrast {
        theme.set(ThemeTokens::dark(false).with_reduced_motion(cur.reduced_motion));
    } else if cur.scheme == ColorScheme::Dark {
        theme.set(ThemeTokens::light(false).with_reduced_motion(cur.reduced_motion));
    } else {
        theme.set(ThemeTokens::dark(true).with_reduced_motion(cur.reduced_motion));
    }
}

fn toggle_locale(ctx: &AppContext) {
    if let Some(i18n) = ctx.i18n() {
        let next = if i18n.locale().as_str().starts_with("ru") {
            "en"
        } else {
            "ru"
        };
        i18n.set_locale(next);
    }
}

fn trigger_save(ws: &Workspace, ctx: &AppContext) {
    if let Some((title, to_disk)) = ws.save_active()
        && let Some(toasts) = ctx.toasts()
    {
        let label = if to_disk {
            t("toast.saved_disk")
        } else {
            t("toast.saved_memory")
        };
        toasts.success(format!("{label}: {title}"));
    }
}

fn build_titlebar_center(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();
    let ws_click = ws.clone();
    row()
        .w(310.0)
        .h(26.0)
        .px(9.0)
        .gap(8.0)
        .rounded(7.0)
        .align_center()
        .justify_between()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label("Open Command Palette")
        .bind_bg(move || theme.get().bg)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_border(1.0, move || theme.get().border_subtle)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || ws_click.palette_open.set(true))
        .child(
            row()
                .flex_grow(1.0)
                .min_w(0.0)
                .gap(7.0)
                .align_center()
                .child(icon_muted(theme, Icon::Search, 13.0))
                .child(
                    text_reactive(move || {
                        if let Some(id) = ws.active_id.get() {
                            id
                        } else {
                            t("app.quick_open")
                        }
                    })
                    .font_size(12.0)
                    .text_wrap(iney::text::TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(kbd(theme, "Ctrl+P"))
}

fn build_titlebar_right(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();
    let ctx_theme = ctx.clone();
    let ctx_loc = ctx.clone();
    let i18n_badge = ctx.i18n().cloned();
    let side_open = ws.sidebar_open;
    let bot_open = ws.bottom_open;
    let mini_open = ws.show_minimap;
    let theme_hovered = create_signal(false);

    let theme_btn = row()
        .w(28.0)
        .h(28.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label("Cycle theme")
        .bind_bg(move || Color::TRANSPARENT)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| theme_hovered.set(h))
        .on_click(move || cycle_theme(&ctx_theme))
        .child(icon_reactive(
            15.0,
            move || {
                let t = theme.get();
                if t.high_contrast {
                    Icon::Contrast
                } else if t.scheme == ColorScheme::Dark {
                    Icon::Sun
                } else {
                    Icon::Moon
                }
            },
            move || {
                let t = theme.get();
                if theme_hovered.get() {
                    t.text
                } else {
                    t.text_muted
                }
            },
        ));

    let loc_btn = row()
        .h(28.0)
        .px(7.0)
        .gap(5.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label("Switch interface language")
        .bind_bg(move || Color::TRANSPARENT)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || toggle_locale(&ctx_loc))
        .child(icon_muted(theme, Icon::Globe, 13.5))
        .child(
            text_reactive(move || {
                i18n_badge.as_ref().map_or_else(
                    || String::from("EN"),
                    |i| i.locale().as_str().to_uppercase(),
                )
            })
            .font_size(11.0)
            .font_weight(600)
            .font_family("monospace")
            .text_wrap(iney::text::TextWrap::NoWrap)
            .trim_text_box()
            .bind_text_color(move || theme.get().text_muted),
        );

    row()
        .gap(2.0)
        .align_center()
        .child(tool_button_toggle(
            theme,
            Icon::SidebarLeft,
            "Toggle sidebar (Ctrl+B)",
            move || side_open.get(),
            move || side_open.update(|v| *v = !*v),
        ))
        .child(tool_button_toggle(
            theme,
            Icon::PanelBottom,
            "Toggle bottom panel (Ctrl+J)",
            move || bot_open.get(),
            move || bot_open.update(|v| *v = !*v),
        ))
        .child(tool_button_toggle(
            theme,
            Icon::Minimap,
            "Toggle minimap (Ctrl+M)",
            move || mini_open.get(),
            move || mini_open.update(|v| *v = !*v),
        ))
        .child(theme_btn)
        .child(loc_btn)
}

fn build_ide_workspace(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();

    let activity_bar = build_activity_bar(theme, &ws, ctx);
    let sidebar = build_sidebar(theme, &ws);
    let editor_and_bottom = build_center_stack(theme, &ws, ctx);

    let always_open = create_signal(true);
    let split = resizable_split_collapsible(
        theme,
        SplitOrientation::Horizontal,
        ws.sidebar_width,
        ws.sidebar_open,
        always_open,
        SplitConfig {
            min_first: 185.0,
            max_first: 440.0,
            min_second: 380.0,
            default_first: 248.0,
            handle_size: 1.0,
            size_second: false,
        },
        sidebar,
        editor_and_bottom,
    );

    // Dynamic Command Palette combining IDE commands + all workspace buffers!
    let commands_sig = create_signal(Vec::<CommandItem>::new());
    let ws_cmds = ws.clone();
    let ctx_cmds = ctx.clone();
    create_effect(move || {
        let _ = ws_cmds.tabs_revision.get();
        let _ = ws_cmds.active_id.get();
        commands_sig.set(build_command_items(&ws_cmds, &ctx_cmds));
    });
    let palette = command_palette_dynamic(theme, ws.palette_open, commands_sig);

    let ws_sc = ws.clone();
    let ctx_sc = ctx.clone();

    row()
        .w_full()
        .h_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .clip()
        .on_shortcut(move |key, mods| handle_global_shortcut(&ws_sc, &ctx_sc, key, mods))
        .child(activity_bar)
        .child(col().flex_grow(1.0).min_w(0.0).h_full().clip().child(split))
        .child(palette)
}

fn handle_global_shortcut(ws: &Workspace, ctx: &AppContext, key: Key, mods: Modifiers) -> bool {
    if key == Key::Escape && ws.find_open.get_untracked() {
        ws.close_find();
        return true;
    }
    if !mods.ctrl || mods.alt {
        return false;
    }
    match key {
        Key::Character('p' | 'P' | 'k' | 'K') => {
            ws.palette_open.update(|o| *o = !*o);
            true
        }
        Key::Character('f' | 'F') => {
            ws.open_find(false);
            true
        }
        Key::Character('h' | 'H') => {
            ws.open_find(true);
            true
        }
        Key::Character('s' | 'S') => {
            trigger_save(ws, ctx);
            true
        }
        Key::Character('n' | 'N') => {
            let _ = ws.create_new_file();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(t("toast.new_buffer"));
            }
            true
        }
        Key::Character('w' | 'W') => {
            if let Some(id) = ws.active_id.get_untracked() {
                ws.close_tab(&id);
            }
            true
        }
        Key::Character('b' | 'B') => {
            ws.sidebar_open.update(|v| *v = !*v);
            true
        }
        Key::Character('j' | 'J') => {
            ws.bottom_open.update(|v| *v = !*v);
            true
        }
        Key::Character('m' | 'M') => {
            ws.show_minimap.update(|v| *v = !*v);
            true
        }
        Key::Character('\\') => {
            if let Some(id) = ws.active_id.get_untracked()
                && ws.detach_tab_to_window(&id, ctx).is_some()
                && let Some(toasts) = ctx.toasts()
            {
                toasts.info(t("toast.detached"));
            }
            true
        }
        _ => false,
    }
}

fn build_activity_bar(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let make_btn = |kind: Icon, label: &'static str, target: SidebarMode| {
        let mode_sig = ws.sidebar_mode;
        let open_sig = ws.sidebar_open;
        let hovered = create_signal(false);
        row()
            .w(43.0)
            .h(38.0)
            .align_center()
            .justify_between()
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .aria_label(label)
            .bind_focus_ring(move || theme.get().focus_ring)
            .on_hover(move |h| hovered.set(h))
            .on_click(move || {
                if open_sig.get_untracked() && mode_sig.get_untracked() == target {
                    open_sig.set(false);
                } else {
                    mode_sig.set(target);
                    open_sig.set(true);
                }
            })
            .child(row().w(2.0).h(20.0).rounded(1.0).bind_bg(move || {
                let t = theme.get();
                if open_sig.get() && mode_sig.get() == target {
                    t.accent
                } else {
                    Color::TRANSPARENT
                }
            }))
            .child(
                row()
                    .w(32.0)
                    .h(32.0)
                    .rounded(7.0)
                    .align_center()
                    .justify_center()
                    .bind_bg(move || {
                        let t = theme.get();
                        if open_sig.get() && mode_sig.get() == target {
                            t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                                0.16
                            } else {
                                0.12
                            })
                        } else if hovered.get() {
                            t.surface_hover
                        } else {
                            Color::TRANSPARENT
                        }
                    })
                    .child(icon_colored(kind, 17.0, move || {
                        let t = theme.get();
                        if open_sig.get() && mode_sig.get() == target {
                            t.accent
                        } else if hovered.get() {
                            t.text
                        } else {
                            t.text_muted
                        }
                    })),
            )
            .child(row().w(4.0).h(1.0))
    };

    let ws_new = ws.clone();
    let ctx_new = ctx.clone();
    let ws_save = ws.clone();
    let ctx_save = ctx.clone();

    row()
        .w(44.0)
        .h_full()
        .bind_bg(move || theme.get().surface)
        .child(
            col()
                .flex_grow(1.0)
                .h_full()
                .py(8.0)
                .gap(4.0)
                .align_center()
                .justify_between()
                .child(
                    col()
                        .gap(4.0)
                        .align_center()
                        .child(make_btn(Icon::Files, "Explorer", SidebarMode::Explorer))
                        .child(make_btn(
                            Icon::Search,
                            "Workspace Search",
                            SidebarMode::Search,
                        ))
                        .child(make_btn(
                            Icon::Symbols,
                            "Document Outline",
                            SidebarMode::Outline,
                        )),
                )
                .child(
                    col()
                        .gap(4.0)
                        .align_center()
                        .child(tool_button(
                            theme,
                            Icon::Plus,
                            "New file (Ctrl+N)",
                            move || {
                                let _ = ws_new.create_new_file();
                                if let Some(toasts) = ctx_new.toasts() {
                                    toasts.info(t("toast.new_buffer"));
                                }
                            },
                        ))
                        .child(tool_button(
                            theme,
                            Icon::Save,
                            "Save file (Ctrl+S)",
                            move || {
                                trigger_save(&ws_save, &ctx_save);
                            },
                        )),
                ),
        )
        .child(
            col()
                .w(1.0)
                .h_full()
                .bind_bg(move || theme.get().border_subtle),
        )
}

fn build_sidebar(theme: Theme, ws: &Workspace) -> View {
    let mode = ws.sidebar_mode;
    let ws_tree = ws.clone();
    let ws_search = ws.clone();
    let ws_outline = ws.clone();

    let header = col()
        .w_full()
        .bind_bg(move || theme.get().surface)
        .child(
            row()
                .w_full()
                .h(35.0)
                .px(12.0)
                .align_center()
                .justify_between()
                .child(
                    text_reactive(move || match mode.get() {
                        SidebarMode::Explorer => t("sidebar.explorer"),
                        SidebarMode::Search => t("sidebar.search"),
                        SidebarMode::Outline => t("sidebar.outline"),
                    })
                    .font_size(11.0)
                    .font_weight(650)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        );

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
                                col()
                                    .w_full()
                                    .px(8.0)
                                    .py(6.0)
                                    .gap(2.0)
                                    .rounded(7.0)
                                    .cursor(CursorShape::Pointer)
                                    .role(Role::Button)
                                    .aria_label(format!("{}:{}", hit.buffer_title, hit.line + 1))
                                    .bind_hover_bg(move || theme.get().surface_hover)
                                    .on_click(move || {
                                        if ws_jump.open_buffer(&bid)
                                            && let Some(buf) = ws_jump.active_buffer()
                                        {
                                            buf.editor.jump_to_byte(byte_off);
                                        }
                                    })
                                    .child(
                                        row()
                                            .w_full()
                                            .justify_between()
                                            .child(
                                                text(hit.buffer_title)
                                                    .font_size(11.5)
                                                    .font_weight(650)
                                                    .bind_text_color(move || theme.get().accent),
                                            )
                                            .child(
                                                text(format!("L{}:{}", hit.line + 1, hit.col + 1))
                                                    .font_size(10.5)
                                                    .font_family("monospace")
                                                    .bind_text_color(move || {
                                                        theme.get().text_muted
                                                    }),
                                            ),
                                    )
                                    .child(
                                        text(hit.preview)
                                            .font_size(11.5)
                                            .font_family("monospace")
                                            .text_wrap(iney::text::TextWrap::NoWrap)
                                            .bind_text_color(move || theme.get().text),
                                    )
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
            move || {
                let id = ws_outline.active_id.get();
                let rev = ws_outline.tabs_revision.get();
                (id, rev)
            },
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
                        row()
                            .w_full()
                            .px(8.0)
                            .py(6.0)
                            .gap(8.0)
                            .rounded(7.0)
                            .align_center()
                            .justify_between()
                            .cursor(CursorShape::Pointer)
                            .role(Role::Button)
                            .aria_label(format!("Jump to {}", sym.name))
                            .bind_hover_bg(move || theme.get().surface_hover)
                            .on_click(move || ed.jump_to_line(target_line))
                            .child(
                                row()
                                    .gap(7.0)
                                    .align_center()
                                    .child(badge(theme, sym.kind, true))
                                    .child(
                                        text(sym.name)
                                            .font_size(12.5)
                                            .font_family("monospace")
                                            .text_wrap(iney::text::TextWrap::NoWrap)
                                            .bind_text_color(move || theme.get().text),
                                    ),
                            )
                            .child(
                                text(format!(":{}", sym.line + 1))
                                    .font_size(11.0)
                                    .font_family("monospace")
                                    .bind_text_color(move || theme.get().text_muted),
                            )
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

fn build_center_stack(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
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
    let breadcrumb_bar = col()
        .w_full()
        .bind_bg(move || theme.get().bg)
        .child(
            row()
                .w_full()
                .h(27.0)
                .px(12.0)
                .align_center()
                .justify_between()
                .bind_children(
                    move || ws_bc.active_id.get(),
                    move |active| {
                        let Some(id) = active else {
                            return vec![
                                text("workspace")
                                    .font_size(11.5)
                                    .trim_text_box()
                                    .bind_text_color(move || theme.get().text_muted),
                            ];
                        };
                        let parts: Vec<(String, Rc<dyn Fn()>)> = id
                            .split('/')
                            .map(|seg| (seg.to_owned(), Rc::new(|| {}) as Rc<dyn Fn()>))
                            .collect();
                        let lang = ws_bc
                            .buffers
                            .borrow()
                            .get(&id)
                            .map_or(SyntaxLanguage::Plain, |b| b.language);
                        vec![breadcrumb(theme, parts), badge(theme, lang.label(), true)]
                    },
                ),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        );

    let find_bar = build_find_replace_bar(theme, ws);

    let ws_editor = ws.clone();
    let editor_slot = dynamic_view(
        move || ws_editor.active_id.get(),
        move |active| {
            let Some(buf) = active.and_then(|id| ws_editor.buffers.borrow().get(&id).cloned())
            else {
                return build_welcome_view(theme, &ws_editor);
            };
            let cfg = CodeEditorConfig {
                minimap_visible: Some(ws_editor.show_minimap),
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
            max_first: 380.0,
            min_second: 180.0,
            default_first: 168.0,
            handle_size: 1.0,
            size_second: true,
        },
        editor_area,
        bottom_panel,
    )
}

fn build_find_replace_bar(theme: Theme, ws: &Workspace) -> View {
    let find_open = ws.find_open;
    let replace_open = ws.replace_open;
    let find_q = ws.find_query;
    let replace_q = ws.replace_query;
    let case_s = ws.find_case_sensitive;

    let ws_sync = ws.clone();
    create_effect(move || {
        let q = find_q.get();
        let cs = case_s.get();
        if find_open.get()
            && let Some(buf) = ws_sync.active_buffer()
        {
            buf.editor.update_search(q, cs);
        }
    });

    let ws_prev = ws.clone();
    let ws_next = ws.clone();
    let ws_next_enter = ws.clone();
    let ws_rep = ws.clone();
    let ws_rep_all = ws.clone();
    let ws_close = ws.clone();
    let ws_count = ws.clone();

    col()
        .w_full()
        .visible_when(move || find_open.get())
        .bind_bg(move || theme.get().surface)
        .child(
            col()
                .w_full()
                .px(12.0)
                .py(7.0)
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .align_center()
                        .child(
                            text_input("Find in file...")
                                .focus_handle(ws.find_focus)
                                .w(240.0)
                                .px(9.0)
                                .py(5.0)
                                .rounded(6.0)
                                .font_size(12.5)
                                .aria_label("Find query")
                                .bind_text(move || find_q.get())
                                .bind_bg(move || theme.get().bg)
                                .bind_text_color(move || theme.get().text)
                                .bind_border(1.0, move || theme.get().border_subtle)
                                .bind_focus_ring(move || theme.get().focus_ring)
                                .on_text_change(move |txt| find_q.set(txt.to_owned()))
                                .on_submit(move |_| {
                                    if let Some(buf) = ws_next_enter.active_buffer() {
                                        buf.editor.next_match();
                                    }
                                }),
                        )
                        .child(
                            row()
                                .px(7.0)
                                .h(26.0)
                                .rounded(6.0)
                                .align_center()
                                .justify_center()
                                .cursor(CursorShape::Pointer)
                                .role(Role::Button)
                                .aria_label("Toggle match case")
                                .bind_bg(move || {
                                    let t = theme.get();
                                    if case_s.get() {
                                        t.accent.with_alpha(0.20)
                                    } else {
                                        Color::TRANSPARENT
                                    }
                                })
                                .bind_hover_bg(move || theme.get().surface_hover)
                                .on_click(move || case_s.update(|c| *c = !*c))
                                .child(
                                    text("Aa")
                                        .font_size(11.5)
                                        .font_weight(650)
                                        .font_family("monospace")
                                        .trim_text_box()
                                        .bind_text_color(move || {
                                            let t = theme.get();
                                            if case_s.get() { t.accent } else { t.text_muted }
                                        }),
                                ),
                        )
                        .child(
                            text_reactive(move || {
                                let _ = find_q.get();
                                let _ = ws_count.active_id.get();
                                let Some(buf) = ws_count.active_buffer() else {
                                    return t("find.no_results");
                                };
                                let total = buf.editor.search_matches.with(Vec::len);
                                if total == 0 {
                                    t("find.no_results")
                                } else {
                                    let cur = buf.editor.active_match.get() + 1;
                                    format!("{cur} / {total}")
                                }
                            })
                            .font_size(11.5)
                            .font_family("monospace")
                            .px(4.0)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text_muted),
                        )
                        .child(tool_button(
                            theme,
                            Icon::ArrowUp,
                            "Previous match",
                            move || {
                                if let Some(buf) = ws_prev.active_buffer() {
                                    buf.editor.prev_match();
                                }
                            },
                        ))
                        .child(tool_button(
                            theme,
                            Icon::ArrowDown,
                            "Next match",
                            move || {
                                if let Some(buf) = ws_next.active_buffer() {
                                    buf.editor.next_match();
                                }
                            },
                        ))
                        .child(tool_button_toggle(
                            theme,
                            Icon::Replace,
                            "Toggle replace",
                            move || replace_open.get(),
                            move || replace_open.update(|v| *v = !*v),
                        ))
                        .child(tool_button(
                            theme,
                            Icon::Close,
                            "Close find bar",
                            move || {
                                ws_close.close_find();
                            },
                        )),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .align_center()
                        .visible_when(move || replace_open.get())
                        .child(
                            text_input("Replace with...")
                                .w(240.0)
                                .px(9.0)
                                .py(5.0)
                                .rounded(6.0)
                                .font_size(12.5)
                                .aria_label("Replace value")
                                .bind_text(move || replace_q.get())
                                .bind_bg(move || theme.get().bg)
                                .bind_text_color(move || theme.get().text)
                                .bind_border(1.0, move || theme.get().border_subtle)
                                .bind_focus_ring(move || theme.get().focus_ring)
                                .on_text_change(move |txt| replace_q.set(txt.to_owned())),
                        )
                        .child(button(
                            theme,
                            "Replace",
                            ButtonVariant::Secondary,
                            ButtonSize::Sm,
                            move || {
                                if let Some(buf) = ws_rep.active_buffer() {
                                    let rep = replace_q.get_untracked();
                                    let _ = buf.editor.replace_active_match(&rep);
                                }
                            },
                        ))
                        .child(button(
                            theme,
                            "Replace All",
                            ButtonVariant::Primary,
                            ButtonSize::Sm,
                            move || {
                                if let Some(buf) = ws_rep_all.active_buffer() {
                                    let rep = replace_q.get_untracked();
                                    let n = buf.editor.replace_all_matches(&rep);
                                    ws_rep_all.log(format!(
                                        "Replaced {n} occurrence(s) in {}",
                                        buf.title
                                    ));
                                }
                            },
                        )),
                ),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
}

fn build_bottom_panel(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let tab = ws.bottom_tab;
    let bottom_open = ws.bottom_open;
    let telemetry = ctx.telemetry();

    let tab_btn = |target: BottomTab, label_key: &'static str| {
        col()
            .h(33.0)
            .align(Align::Stretch)
            .justify_between()
            .cursor(CursorShape::Pointer)
            .role(Role::Tab)
            .aria_label(label_key)
            .bind_hover_bg(move || theme.get().surface_hover)
            .on_click(move || tab.set(target))
            .child(
                row()
                    .flex_grow(1.0)
                    .px(11.0)
                    .align_center()
                    .justify_center()
                    .child(
                        text_reactive(move || t(label_key))
                            .font_size(12.0)
                            .font_weight(580)
                            .trim_text_box()
                            .bind_text_color(move || {
                                let t = theme.get();
                                if tab.get() == target {
                                    t.text
                                } else {
                                    t.text_muted
                                }
                            }),
                    ),
            )
            .child(row().w_full().h(2.0).bind_bg(move || {
                let t = theme.get();
                if tab.get() == target {
                    t.accent
                } else {
                    Color::TRANSPARENT
                }
            }))
    };

    let ws_prob = ws.clone();
    let problems_body = scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(4.0)
        .visible_when(move || tab.get() == BottomTab::Problems)
        .bind_children(
            move || {
                let id = ws_prob.active_id.get();
                let rev = ws_prob.tabs_revision.get();
                (id, rev)
            },
            move |(active, _)| {
                let Some(buf) = active.and_then(|id| ws_prob.buffers.borrow().get(&id).cloned())
                else {
                    return vec![
                        text_reactive(move || t("panel.no_problems"))
                            .font_size(12.0)
                            .bind_text_color(move || theme.get().text_muted),
                    ];
                };
                let diags = buf.editor.diagnostics();
                if diags.is_empty() {
                    return vec![
                        row()
                            .gap(7.0)
                            .px(6.0)
                            .py(4.0)
                            .align_center()
                            .child(icon_colored(Icon::Check, 13.5, move || theme.get().success))
                            .child(
                                text_reactive(move || t("panel.no_problems"))
                                    .font_size(12.0)
                                    .trim_text_box()
                                    .bind_text_color(move || theme.get().text_muted),
                            ),
                    ];
                }
                diags
                    .into_iter()
                    .map(|d| {
                        let (line, col) = buf
                            .editor
                            .with_doc(|doc| doc.byte_to_line_col(d.range.start));
                        let ed = buf.editor.clone();
                        let byte_start = d.range.start;
                        let sev = d.severity;
                        let sev_icon = match sev {
                            DiagnosticSeverity::Error => Icon::ErrorCircle,
                            DiagnosticSeverity::Warning => Icon::WarningTriangle,
                            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => Icon::InfoCircle,
                        };
                        row()
                            .w_full()
                            .px(10.0)
                            .py(6.0)
                            .gap(10.0)
                            .rounded(6.0)
                            .align_center()
                            .justify_between()
                            .cursor(CursorShape::Pointer)
                            .role(Role::Button)
                            .aria_label(format!("Jump to diagnostic line {}", line + 1))
                            .bind_hover_bg(move || theme.get().surface_hover)
                            .on_click(move || ed.jump_to_byte(byte_start))
                            .child(
                                row()
                                    .gap(8.0)
                                    .align_center()
                                    .child(icon_colored(sev_icon, 14.0, move || {
                                        let t = theme.get();
                                        match sev {
                                            DiagnosticSeverity::Error => t.danger,
                                            DiagnosticSeverity::Warning => t.warning,
                                            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                                t.accent
                                            }
                                        }
                                    }))
                                    .child(
                                        text(d.message)
                                            .font_size(12.5)
                                            .trim_text_box()
                                            .bind_text_color(move || theme.get().text),
                                    ),
                            )
                            .child(
                                text(format!("Ln {}, Col {}", line + 1, col + 1))
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .trim_text_box()
                                    .bind_text_color(move || theme.get().text_muted),
                            )
                    })
                    .collect()
            },
        );

    let log_sig = ws.output_log;
    let output_body = scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(10.0)
        .gap(4.0)
        .visible_when(move || tab.get() == BottomTab::Output)
        .bind_children(
            move || log_sig.get(),
            move |lines| {
                lines
                    .into_iter()
                    .rev()
                    .map(|line| {
                        text(line)
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted)
                    })
                    .collect()
            },
        );

    let metrics_body = row()
        .w_full()
        .flex_grow(1.0)
        .p(12.0)
        .gap(16.0)
        .flex_wrap()
        .align_center()
        .visible_when(move || tab.get() == BottomTab::Metrics)
        .child(
            text_reactive(move || {
                let m = telemetry.get();
                format!(
                    "Backend: {}   |   FPS: {:.0}   |   Frame: {:.2} ms   |   Draw calls: {}   |   Instances: {}   |   Nodes: {}   |   RSS: {:.1} MiB",
                    m.backend, m.fps, m.frame_ms, m.draw_calls, m.instances, m.live_nodes, m.rss_mb
                )
            })
            .font_size(12.5)
            .font_family("monospace")
            .bind_text_color(move || theme.get().text),
        );

    col()
        .w_full()
        .h_full()
        .bind_bg(move || theme.get().surface)
        .child(
            row()
                .w_full()
                .h(33.0)
                .px(8.0)
                .align_center()
                .justify_between()
                .child(
                    row()
                        .gap(2.0)
                        .align_center()
                        .child(tab_btn(BottomTab::Problems, "panel.problems"))
                        .child(tab_btn(BottomTab::Output, "panel.output"))
                        .child(tab_btn(BottomTab::Metrics, "panel.metrics")),
                )
                .child(tool_button(theme, Icon::Close, "Close panel", move || {
                    bottom_open.set(false);
                })),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
        .child(problems_body)
        .child(output_body)
        .child(metrics_body)
}

fn build_welcome_view(theme: Theme, ws: &Workspace) -> View {
    let ws_new = ws.clone();
    let ws_pal = ws.clone();
    col()
        .w_full()
        .h_full()
        .align_center()
        .justify_center()
        .gap(14.0)
        .p(24.0)
        .bind_bg(move || theme.get().bg)
        .child(
            text_reactive(move || t("app.welcome_title"))
                .font_size(24.0)
                .font_weight(750)
                .bind_text_color(move || theme.get().text),
        )
        .child(
            text_reactive(move || t("app.welcome_hint"))
                .font_size(13.5)
                .bind_text_color(move || theme.get().text_muted),
        )
        .child(
            row()
                .gap(10.0)
                .child(button(
                    theme,
                    "New File (Ctrl+N)",
                    ButtonVariant::Primary,
                    ButtonSize::Md,
                    move || {
                        let _ = ws_new.create_new_file();
                    },
                ))
                .child(button(
                    theme,
                    "Command Palette (Ctrl+P)",
                    ButtonVariant::Secondary,
                    ButtonSize::Md,
                    move || ws_pal.palette_open.set(true),
                )),
        )
}

fn build_status_bar(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();
    let telemetry = ctx.telemetry();
    let i18n = ctx.i18n().cloned();
    let ws_err_ico = ws.clone();
    let ws_err_txt = ws.clone();
    let ws_warn_ico = ws.clone();
    let ws_warn_txt = ws.clone();
    let ws_diag_click = ws.clone();
    let ws_cursor = ws.clone();
    let ws_lang = ws;

    col()
        .w_full()
        .role(Role::Footer)
        .bind_bg(move || theme.get().surface)
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
        .child(
            row()
                .w_full()
                .h(25.0)
                .px(12.0)
                .gap(16.0)
                .align_center()
                .justify_between()
                .child(
                    row()
                        .gap(14.0)
                        .align_center()
                        .child(
                            row()
                                .px(6.0)
                                .h(20.0)
                                .gap(8.0)
                                .rounded(5.0)
                                .align_center()
                                .cursor(CursorShape::Pointer)
                                .role(Role::Button)
                                .aria_label("Toggle problems panel")
                                .bind_hover_bg(move || theme.get().surface_hover)
                                .on_click(move || {
                                    ws_diag_click.bottom_tab.set(BottomTab::Problems);
                                    ws_diag_click.bottom_open.update(|v| *v = !*v);
                                })
                                .child(
                                    row()
                                        .gap(4.0)
                                        .align_center()
                                        .child(icon_colored(Icon::ErrorCircle, 12.0, move || {
                                            let _ = ws_err_ico.tabs_revision.get();
                                            let _ = ws_err_ico.active_id.get();
                                            let errs = ws_err_ico
                                                .active_buffer()
                                                .map_or(0, |b| b.editor.error_count.get());
                                            let t = theme.get();
                                            if errs > 0 { t.danger } else { t.text_muted }
                                        }))
                                        .child(
                                            text_reactive(move || {
                                                let _ = ws_err_txt.tabs_revision.get();
                                                let _ = ws_err_txt.active_id.get();
                                                let errs = ws_err_txt
                                                    .active_buffer()
                                                    .map_or(0, |b| b.editor.error_count.get());
                                                format!("{errs}")
                                            })
                                            .font_size(11.0)
                                            .font_family("monospace")
                                            .trim_text_box()
                                            .bind_text_color(move || theme.get().text_muted),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(4.0)
                                        .align_center()
                                        .child(icon_colored(
                                            Icon::WarningTriangle,
                                            12.0,
                                            move || {
                                                let _ = ws_warn_ico.tabs_revision.get();
                                                let _ = ws_warn_ico.active_id.get();
                                                let warns = ws_warn_ico
                                                    .active_buffer()
                                                    .map_or(0, |b| b.editor.warning_count.get());
                                                let t = theme.get();
                                                if warns > 0 { t.warning } else { t.text_muted }
                                            },
                                        ))
                                        .child(
                                            text_reactive(move || {
                                                let _ = ws_warn_txt.tabs_revision.get();
                                                let _ = ws_warn_txt.active_id.get();
                                                let warns = ws_warn_txt
                                                    .active_buffer()
                                                    .map_or(0, |b| b.editor.warning_count.get());
                                                format!("{warns}")
                                            })
                                            .font_size(11.0)
                                            .font_family("monospace")
                                            .trim_text_box()
                                            .bind_text_color(move || theme.get().text_muted),
                                        ),
                                ),
                        )
                        .child(
                            text_reactive(move || {
                                let m = telemetry.get();
                                format!(
                                    "{} · {:.1} ms · {:.1} MiB",
                                    m.backend, m.frame_ms, m.rss_mb
                                )
                            })
                            .font_size(11.0)
                            .font_family("monospace")
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text_muted),
                        ),
                )
                .child(
                    row()
                        .gap(16.0)
                        .align_center()
                        .child(
                            text_reactive(move || {
                                let _ = ws_cursor.active_id.get();
                                let Some(buf) = ws_cursor.active_buffer() else {
                                    return String::from("Ln —, Col —");
                                };
                                let (ln, col) = buf.editor.cursor_line_col.get();
                                let curs = buf.editor.cursor_count.get();
                                if curs > 1 {
                                    format!("Ln {ln}, Col {col}  ({curs} cursors)")
                                } else {
                                    format!("Ln {ln}, Col {col}")
                                }
                            })
                            .font_size(11.0)
                            .font_family("monospace")
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text),
                        )
                        .child(
                            text_reactive(move || {
                                let _ = ws_lang.active_id.get();
                                let lang = ws_lang
                                    .active_buffer()
                                    .map_or("Plain", |b| b.language.label());
                                let loc = i18n.as_ref().map_or_else(
                                    || String::from("en"),
                                    |i| i.locale().as_str().to_owned(),
                                );
                                format!("Spaces: 4   UTF-8   {lang}   {}", loc.to_uppercase())
                            })
                            .font_size(11.0)
                            .font_family("monospace")
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text_muted),
                        ),
                ),
        )
}

fn build_command_items(ws: &Workspace, ctx: &AppContext) -> Vec<CommandItem> {
    let mut cmds = Vec::new();

    // 1. Dynamic quick-open entries for every workspace buffer.
    let mut ids: Vec<String> = ws.buffers.borrow().keys().cloned().collect();
    ids.sort();
    for id in ids {
        let ws_open = ws.clone();
        let target = id.clone();
        cmds.push(CommandItem::new(
            format!("Open {id}"),
            "File",
            None,
            move || {
                let _ = ws_open.open_buffer(&target);
            },
        ));
    }

    // 2. Core IDE actions.
    let ws_new = ws.clone();
    let ctx_new = ctx.clone();
    cmds.push(CommandItem::new(
        "New Untitled File",
        "File",
        Some("Ctrl+N"),
        move || {
            let _ = ws_new.create_new_file();
            if let Some(toasts) = ctx_new.toasts() {
                toasts.info(t("toast.new_buffer"));
            }
        },
    ));

    let ws_save = ws.clone();
    let ctx_save = ctx.clone();
    cmds.push(CommandItem::new(
        "Save Active Buffer",
        "File",
        Some("Ctrl+S"),
        move || trigger_save(&ws_save, &ctx_save),
    ));

    let ws_find = ws.clone();
    cmds.push(CommandItem::new(
        "Find & Replace in File",
        "Edit",
        Some("Ctrl+H"),
        move || ws_find.open_find(true),
    ));

    let ws_cmt = ws.clone();
    cmds.push(CommandItem::new(
        "Toggle Line Comment",
        "Edit",
        Some("Ctrl+/"),
        move || {
            if let Some(buf) = ws_cmt.active_buffer() {
                buf.editor.toggle_comment();
            }
        },
    ));

    let ws_add = ws.clone();
    cmds.push(CommandItem::new(
        "Add Cursor to Next Occurrence",
        "Multi-Cursor",
        Some("Ctrl+D"),
        move || {
            if let Some(buf) = ws_add.active_buffer() {
                let _ = buf.editor.add_next_occurrence();
            }
        },
    ));

    let ws_det = ws.clone();
    let ctx_det = ctx.clone();
    cmds.push(CommandItem::new(
        "Detach Active Tab to Floating Window",
        "Window",
        Some("Ctrl+\\"),
        move || {
            if let Some(id) = ws_det.active_id.get_untracked()
                && ws_det.detach_tab_to_window(&id, &ctx_det).is_some()
                && let Some(toasts) = ctx_det.toasts()
            {
                toasts.info(t("toast.detached"));
            }
        },
    ));

    let ws_side = ws.clone();
    cmds.push(CommandItem::new(
        "Toggle Left Sidebar",
        "View",
        Some("Ctrl+B"),
        move || ws_side.sidebar_open.update(|v| *v = !*v),
    ));

    let ws_bot = ws.clone();
    cmds.push(CommandItem::new(
        "Toggle Bottom Panel",
        "View",
        Some("Ctrl+J"),
        move || ws_bot.bottom_open.update(|v| *v = !*v),
    ));

    let ws_mini = ws.clone();
    cmds.push(CommandItem::new(
        "Toggle Code Minimap",
        "View",
        Some("Ctrl+M"),
        move || ws_mini.show_minimap.update(|v| *v = !*v),
    ));

    let ctx_theme = ctx.clone();
    cmds.push(CommandItem::new(
        "Cycle Theme (Dark / Light / High Contrast)",
        "Appearance",
        None,
        move || cycle_theme(&ctx_theme),
    ));

    let ctx_loc = ctx.clone();
    cmds.push(CommandItem::new(
        "Switch Interface Language (EN / RU)",
        "Appearance",
        None,
        move || toggle_locale(&ctx_loc),
    ));

    cmds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ide_end_to_end_tabs_multicursor_diagnostics_find_replace_palette_and_detach() {
        let mut test_app = build_app(false, true)
            .into_headless_view(1280, 780, build_ide_workspace)
            .expect("boot headless Iney Studio");

        test_app.render_frame().expect("frame 1");
        let ws = test_app.use_context::<Workspace>();
        assert_eq!(ws.active_id.get().as_deref(), Some("src/main.rs"));
        assert_eq!(ws.tabs.get().len(), 3);

        // 1. Multi-cursor Ctrl+D editing on `title` inside `src/main.rs`!
        let main_buf = ws.active_buffer().expect("main.rs open");
        let title_pos = main_buf
            .editor
            .text()
            .find("title: &str")
            .expect("title param");
        main_buf.editor.jump_to_byte(title_pos + 1);
        test_app.render_frame().expect("frame 2");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        test_app.press_key(Key::Character('d'), ctrl, None); // select `title`
        test_app.press_key(Key::Character('d'), ctrl, None); // add next `title`
        test_app.press_key(Key::Character('d'), ctrl, None); // add third `title`
        assert!(main_buf.editor.cursor_count.get() >= 3);
        test_app.press_key(Key::Character('l'), Modifiers::default(), Some("label"));
        test_app.render_frame().expect("frame 3");
        assert!(
            main_buf
                .editor
                .text()
                .contains("fn render_workspace(label: &str)")
        );
        assert!(main_buf.editor.dirty.get());

        // Ctrl+S saves scratch buffer cleanly!
        test_app.press_key(Key::Character('s'), ctrl, None);
        test_app.render_frame().expect("frame 4");
        assert!(!main_buf.editor.dirty.get());

        // 2. Switch to `.iney` buffer & verify LIVE inline diagnostics appear on invalid syntax!
        assert!(ws.open_buffer("ui/studio.iney"));
        test_app.render_frame().expect("frame 5");
        let iney_buf = ws.active_buffer().expect("studio.iney open");
        assert_eq!(iney_buf.editor.error_count.get(), 0);
        iney_buf
            .editor
            .insert_text("  bad_prop: 99\n  text \"unterminated\n");
        test_app.render_frame().expect("frame 6");
        assert!(
            iney_buf.editor.error_count.get() >= 1,
            "unterminated string must produce live error"
        );
        assert!(
            iney_buf.editor.warning_count.get() >= 1,
            "unknown `.iney` property must produce live warning"
        );

        // 3. Global Ctrl+H opens Find & Replace, searches, and replaces all matches!
        test_app.press_key(Key::Character('h'), ctrl, None);
        test_app.render_frame().expect("frame 7");
        assert!(ws.find_open.get());
        assert!(ws.replace_open.get());
        ws.find_query.set(String::from("bad_prop"));
        test_app.render_frame().expect("frame 8");
        assert_eq!(iney_buf.editor.search_matches.with(Vec::len), 1);
        assert_eq!(iney_buf.editor.replace_all_matches("gap"), 1);
        assert!(iney_buf.editor.text().contains("gap: 99"));

        // 4. Global Ctrl+P toggles Command Palette, Ctrl+B collapses Sidebar, Ctrl+M toggles Minimap!
        test_app.press_key(Key::Character('p'), ctrl, None);
        test_app.render_frame().expect("frame 9");
        assert!(ws.palette_open.get());
        test_app.press_key(Key::Escape, Modifiers::default(), None);
        test_app.render_frame().expect("frame 10");
        assert!(!ws.palette_open.get());

        test_app.press_key(Key::Character('b'), ctrl, None);
        test_app.press_key(Key::Character('m'), ctrl, None);
        test_app.render_frame().expect("frame 11");
        assert!(!ws.sidebar_open.get());
        assert!(!ws.show_minimap.get());

        // 5. Global Ctrl+N creates a new scratch buffer & adds a dynamic tab!
        let before_tabs = ws.tabs.get().len();
        test_app.press_key(Key::Character('n'), ctrl, None);
        test_app.render_frame().expect("frame 12");
        assert_eq!(ws.tabs.get().len(), before_tabs + 1);

        // 6. Detach active tab into a second OS window via Ctrl+\ and render BOTH live windows!
        let detached_id = ws.active_id.get().expect("active scratch tab");
        test_app.press_key(Key::Character('\\'), ctrl, None);
        test_app
            .render_all_windows()
            .expect("render primary + detached");
        assert_eq!(ws.detached_count.get(), 1);
        assert!(
            !ws.tabs.get().iter().any(|tab| tab.id == detached_id),
            "detached tab leaves primary tab bar"
        );
        assert_eq!(
            test_app.window_count(),
            2,
            "detached tab spawned and rendered a real secondary OS utility window"
        );
        let child_win = test_app.window_ids()[1];
        assert!(
            test_app
                .window_title(child_win)
                .is_some_and(|title| title.contains("Detached")),
            "detached window carries buffer title"
        );
        assert!(
            test_app.has_text_in(child_win, "Live Sync"),
            "detached window renders live status bar & shared editor"
        );

        // 7. Verify i18n EN <-> RU switching + audit completeness!
        let audit = test_app
            .audit_translations("en")
            .expect("i18n catalog configured");
        assert!(
            audit.is_clean(),
            "en.json and ru.json must have 100% key parity: {audit:?}"
        );
        test_app.i18n().expect("i18n").set_locale("ru");
        test_app.render_frame().expect("frame ru");
        assert!(test_app.has_text("Проблемы"));
    }

    #[test]
    fn ide_workspace_search_outline_theme_switch_and_pixel_rendering() {
        let mut test_app = build_app(false, true)
            .into_headless_view(1280, 780, build_ide_workspace)
            .expect("boot headless Iney Studio");
        test_app.render_frame().expect("dark frame");

        // Verify non-blank rich UI rendering (multiple distinct pixel colors across chrome, code, minimap).
        let dark_pixels = test_app.renderer().pixels_rgba8().to_vec();
        if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = test_app.save_png(format!("{dir}/studio_dark.png"));
        }
        let unique_dark: std::collections::HashSet<[u8; 3]> = dark_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .step_by(17)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        assert!(
            unique_dark.len() > 20,
            "dark IDE must render rich multi-color syntax + chrome, got {} unique colors",
            unique_dark.len()
        );

        // Test real mouse-drag multi-line selection right inside the full IDE workspace!
        let ws = test_app.use_context::<Workspace>();
        let editor_id = test_app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::TextInput
                    && n.semantics.label() == Some("Code editor")
            })
            .map(|(id, _)| id)
            .expect("visible code editor");
        let ed_rect = test_app.scene().node_rect(editor_id);
        let drag_start = Point::new(ed_rect.left() + 100.0, ed_rect.top() + 21.0 * 4.5);
        let drag_end = Point::new(ed_rect.left() + 220.0, ed_rect.top() + 21.0 * 8.5);
        test_app.scene_mut().handle_pointer_button(
            iney::platform::MouseButton::Left,
            true,
            drag_start,
        );
        test_app.scene_mut().handle_pointer_move(drag_end);
        test_app.scene_mut().handle_pointer_button(
            iney::platform::MouseButton::Left,
            false,
            drag_end,
        );
        test_app.render_frame().expect("selection frame");
        let selected = ws.active_buffer().expect("active").editor.selected_text();
        assert!(
            selected.contains('\n') && selected.contains("contrast"),
            "mouse drag in full IDE must select across multiple lines, got: {selected:?}"
        );
        if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
            let _ = test_app.save_png(format!("{dir}/studio_selection.png"));
        }

        // Switch sidebar to Outline and verify extracted Rust symbols (`ThemeMetrics`, `evaluate`, `render_workspace`, `main`).
        ws.sidebar_mode.set(SidebarMode::Outline);
        test_app.render_frame().expect("outline frame");
        assert!(test_app.has_text("ThemeMetrics"));
        assert!(test_app.has_text("render_workspace"));

        // Switch sidebar to Workspace Search and find matches across multiple buffers!
        ws.sidebar_mode.set(SidebarMode::Search);
        ws.global_search_query.set(String::from("iney"));
        test_app.render_frame().expect("search frame");
        let hits = ws.search_workspace("iney");
        assert!(hits.len() >= 3, "expected matches across multiple buffers");

        // Switch back to Explorer and toggle Dark -> Light to capture clean Light preview!
        ws.sidebar_mode.set(SidebarMode::Explorer);
        let theme = test_app.theme().expect("theme");
        theme.set(ThemeTokens::light(false));
        test_app.render_frame().expect("light frame");
        if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
            let _ = test_app.save_png(format!("{dir}/studio_light.png"));
        }
        assert_ne!(
            dark_pixels,
            test_app.renderer().pixels_rgba8(),
            "switching Dark -> Light must repaint syntax and chrome cleanly"
        );
    }
}
