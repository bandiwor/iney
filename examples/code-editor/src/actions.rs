//! IDE commands, global keyboard shortcuts, font zoom, file actions, theme cycling, and i18n.

use iney::prelude::*;

use crate::workspace::{SaveOutcome, Workspace};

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
    match ws.save_active() {
        SaveOutcome::NoActiveBuffer => {}
        SaveOutcome::NeedsSaveAs {
            buffer_id,
            suggested_name,
        } => {
            ws.open_save_as_picker(buffer_id, suggested_name);
        }
        SaveOutcome::SavedDisk { title, .. } => {
            if let Some(toasts) = ctx.toasts() {
                toasts.success(format!("{}: {title}", t("toast.saved_disk")));
            }
        }
        SaveOutcome::Error { error, .. } => {
            if let Some(toasts) = ctx.toasts() {
                toasts.danger(format!("{}: {error}", t("toast.save_failed")));
            }
        }
    }
}

pub fn trigger_save_as(ws: &Workspace) {
    if let Some(buf) = ws.active_buffer() {
        ws.open_save_as_picker(buf.id, buf.title);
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
        Key::Character('o' | 'O') => {
            if mods.shift {
                ws.open_folder_picker();
            } else {
                ws.open_file_picker();
            }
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
            if mods.shift {
                trigger_save_as(ws);
            } else {
                trigger_save(ws, ctx);
            }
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
        Key::Character('`') => {
            ws.toggle_terminal();
            true
        }
        Key::Character(c @ '1'..='9') if !mods.shift => {
            let idx = (c as usize) - ('1' as usize);
            if let Some(id) = ws
                .tabs
                .with_untracked(|tabs| tabs.get(idx).map(|tab| tab.id.clone()))
            {
                let _ = ws.open_buffer(&id);
                true
            } else {
                false
            }
        }
        Key::Character('m' | 'M') => {
            ws.show_minimap.update(|v| *v = !*v);
            true
        }
        Key::Character('=' | '+') => {
            ws.zoom_in();
            true
        }
        Key::Character('-' | '_') => {
            ws.zoom_out();
            true
        }
        Key::Character('0') => {
            ws.zoom_reset();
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
    let cat_file = t("palette.cat_file");
    let cat_edit = t("palette.cat_edit");
    let cat_cursor = t("palette.cat_cursor");
    let cat_window = t("palette.cat_window");
    let cat_view = t("palette.cat_view");
    let cat_appearance = t("palette.cat_appearance");
    let open_prefix = t("palette.open_buffer");

    // 1. Dynamic quick-open entries for currently open workspace buffers.
    let mut ids = ws.open_buffer_ids();
    ids.sort();
    for id in ids {
        let ws_open = ws.clone();
        let display = ws.display_path(&id);
        let target = id;
        cmds.push(CommandItem::new(
            format!("{open_prefix} {display}"),
            cat_file.clone(),
            None,
            move || {
                let _ = ws_open.open_buffer(&target);
            },
        ));
    }

    // 2. Real filesystem actions.
    let ws_open_f = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.open_file"),
        cat_file.clone(),
        Some("Ctrl+O"),
        move || ws_open_f.open_file_picker(),
    ));

    let ws_open_dir = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.open_folder"),
        cat_file.clone(),
        Some("Ctrl+Shift+O"),
        move || ws_open_dir.open_folder_picker(),
    ));

    let ws_new = ws.clone();
    let ctx_new = ctx.clone();
    cmds.push(CommandItem::new(
        t("actions.new_file"),
        cat_file.clone(),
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
        t("actions.save"),
        cat_file.clone(),
        Some("Ctrl+S"),
        move || trigger_save(&ws_save, &ctx_save),
    ));

    let ws_save_as = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.save_as"),
        cat_file.clone(),
        Some("Ctrl+Shift+S"),
        move || trigger_save_as(&ws_save_as),
    ));

    let ws_ref = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.refresh_folder"),
        cat_file,
        None,
        move || ws_ref.refresh_folder(),
    ));

    // 3. Editing & Multi-Cursor actions.
    let ws_find = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.find_replace"),
        cat_edit.clone(),
        Some("Ctrl+H"),
        move || ws_find.open_find(true),
    ));

    let ws_cmt = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_comment"),
        cat_edit,
        Some("Ctrl+/"),
        move || {
            if let Some(buf) = ws_cmt.active_buffer() {
                buf.editor.toggle_comment();
            }
        },
    ));

    let ws_add = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.add_cursor"),
        cat_cursor,
        Some("Ctrl+D"),
        move || {
            if let Some(buf) = ws_add.active_buffer() {
                let _ = buf.editor.add_next_occurrence();
            }
        },
    ));

    // 4. Window & View controls (including font zoom!).
    let ws_det = ws.clone();
    let ctx_det = ctx.clone();
    cmds.push(CommandItem::new(
        t("actions.detach"),
        cat_window,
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

    let ws_zoom_in = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.zoom_in"),
        cat_view.clone(),
        Some("Ctrl+="),
        move || ws_zoom_in.zoom_in(),
    ));

    let ws_zoom_out = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.zoom_out"),
        cat_view.clone(),
        Some("Ctrl+-"),
        move || ws_zoom_out.zoom_out(),
    ));

    let ws_zoom_reset = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.zoom_reset"),
        cat_view.clone(),
        Some("Ctrl+0"),
        move || ws_zoom_reset.zoom_reset(),
    ));

    let ws_side = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_sidebar"),
        cat_view.clone(),
        Some("Ctrl+B"),
        move || ws_side.sidebar_open.update(|v| *v = !*v),
    ));

    let ws_bot = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_panel"),
        cat_view.clone(),
        Some("Ctrl+J"),
        move || ws_bot.bottom_open.update(|v| *v = !*v),
    ));

    let ws_term = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_terminal"),
        cat_view.clone(),
        Some("Ctrl+`"),
        move || ws_term.toggle_terminal(),
    ));

    let ws_mini = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_minimap"),
        cat_view.clone(),
        Some("Ctrl+M"),
        move || ws_mini.show_minimap.update(|v| *v = !*v),
    ));

    let ws_ac = ws.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_auto_close"),
        cat_view,
        None,
        move || ws_ac.auto_close_pairs.update(|v| *v = !*v),
    ));

    let ctx_theme = ctx.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_theme"),
        cat_appearance.clone(),
        None,
        move || cycle_theme(&ctx_theme),
    ));

    let ctx_loc = ctx.clone();
    cmds.push(CommandItem::new(
        t("actions.toggle_locale"),
        cat_appearance,
        None,
        move || toggle_locale(&ctx_loc),
    ));

    cmds
}
