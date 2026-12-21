//! IDE commands, global keyboard shortcuts, theme cycling, locale switching, and save actions.

use iney::prelude::*;

use crate::workspace::Workspace;

pub fn cycle_theme(ctx: &AppContext) {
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

pub fn toggle_locale(ctx: &AppContext) {
    if let Some(i18n) = ctx.i18n() {
        let next = if i18n.locale().as_str().starts_with("ru") {
            "en"
        } else {
            "ru"
        };
        i18n.set_locale(next);
    }
}

pub fn trigger_save(ws: &Workspace, ctx: &AppContext) {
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

pub fn handle_global_shortcut(ws: &Workspace, ctx: &AppContext, key: Key, mods: Modifiers) -> bool {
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

pub fn build_command_items(ws: &Workspace, ctx: &AppContext) -> Vec<CommandItem> {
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
