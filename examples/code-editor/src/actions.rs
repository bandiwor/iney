//! IDE commands, global keyboard shortcuts, font zoom, file actions, theme cycling, and i18n.

use iney::prelude::*;

use crate::workspace::{SaveOutcome, Workspace};

pub fn cycle_theme(ctx: &AppContext) {
    let theme = ctx.theme();
    let cur = theme.get();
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
    if key == Key::Escape && ws.find_open.get() {
        ws.close_find();
        return true;
    }
    if key == Key::F(2)
        && !mods.ctrl
        && !mods.alt
        && let Some(sel) = ws.tree_state.selected.get_untracked()
    {
        let raw = sel.strip_prefix("dir:").unwrap_or(&sel);
        let p = std::path::PathBuf::from(raw);
        if p.exists() {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(raw)
                .to_owned();
            ws.open_prompt(crate::workspace::FilePromptKind::Rename(p), &name);
            return true;
        }
    }
    if !mods.ctrl || mods.alt {
        return false;
    }
    match key {
        Key::Character(',') => {
            if ws.settings_open.get_untracked() {
                ws.close_settings();
            } else {
                ws.open_settings();
            }
            true
        }
        Key::Character('p' | 'P' | 'k' | 'K') => {
            ws.palette_open.toggle();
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
            if let Some(id) = ws.active_id.get() {
                ws.close_tab(&id);
            }
            true
        }
        Key::Character('b' | 'B') => {
            ws.sidebar_open.toggle();
            true
        }
        Key::Character('j' | 'J') => {
            ws.bottom_open.toggle();
            true
        }
        Key::Character('`') => {
            ws.toggle_terminal();
            true
        }
        Key::Character(c @ '1'..='9') if !mods.shift => {
            let idx = (c as usize) - ('1' as usize);
            if let Some(id) = ws.tabs.with(|tabs| tabs.get(idx).map(|tab| tab.id.clone())) {
                let _ = ws.open_buffer(&id);
                true
            } else {
                false
            }
        }
        Key::Character('m' | 'M') => {
            ws.show_minimap.toggle();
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
        Key::Character('x' | 'X') if mods.shift => {
            ws.open_extensions();
            true
        }
        Key::Character('\\') => {
            if let Some(id) = ws.active_id.get()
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

    let push_cmd = |cmds: &mut Vec<CommandItem>,
                    label: String,
                    cat: &str,
                    shortcut: Option<&'static str>,
                    action: fn(&Workspace, &AppContext)| {
        let ws = ws.clone();
        let ctx = ctx.clone();
        cmds.push(CommandItem::new(
            label,
            cat.to_owned(),
            shortcut,
            move || {
                action(&ws, &ctx);
            },
        ));
    };

    // 1. Dynamic quick-open entries for currently open workspace buffers.
    let mut ids = ws.open_buffer_ids();
    ids.sort();
    for id in ids {
        let ws_open = ws.clone();
        let display = ws.display_path(&id);
        cmds.push(CommandItem::new(
            format!("{open_prefix} {display}"),
            cat_file.clone(),
            None,
            move || {
                let _ = ws_open.open_buffer(&id);
            },
        ));
    }

    // 2. Real filesystem actions.
    push_cmd(
        &mut cmds,
        t("actions.open_file"),
        &cat_file,
        Some("Ctrl+O"),
        |ws, _| {
            ws.open_file_picker();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.open_folder"),
        &cat_file,
        Some("Ctrl+Shift+O"),
        |ws, _| {
            ws.open_folder_picker();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.new_file"),
        &cat_file,
        Some("Ctrl+N"),
        |ws, ctx| {
            let _ = ws.create_new_file();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(t("toast.new_buffer"));
            }
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.save"),
        &cat_file,
        Some("Ctrl+S"),
        trigger_save,
    );
    push_cmd(
        &mut cmds,
        t("actions.save_as"),
        &cat_file,
        Some("Ctrl+Shift+S"),
        |ws, _| {
            trigger_save_as(ws);
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.refresh_folder"),
        &cat_file,
        None,
        |ws, _| {
            ws.refresh_folder();
        },
    );

    // 3. Editing & Multi-Cursor actions.
    push_cmd(
        &mut cmds,
        t("actions.find_replace"),
        &cat_edit,
        Some("Ctrl+H"),
        |ws, _| {
            ws.open_find(true);
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_comment"),
        &cat_edit,
        Some("Ctrl+/"),
        |ws, _| {
            if let Some(buf) = ws.active_buffer() {
                buf.editor.toggle_comment();
            }
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.add_cursor"),
        &cat_cursor,
        Some("Ctrl+D"),
        |ws, _| {
            if let Some(buf) = ws.active_buffer() {
                let _ = buf.editor.add_next_occurrence();
            }
        },
    );

    // 4. Window & View controls (including font zoom).
    push_cmd(
        &mut cmds,
        t("actions.detach"),
        &cat_window,
        Some("Ctrl+\\"),
        |ws, ctx| {
            if let Some(id) = ws.active_id.get()
                && ws.detach_tab_to_window(&id, ctx).is_some()
                && let Some(toasts) = ctx.toasts()
            {
                toasts.info(t("toast.detached"));
            }
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.zoom_in"),
        &cat_view,
        Some("Ctrl+="),
        |ws, _| ws.zoom_in(),
    );
    push_cmd(
        &mut cmds,
        t("actions.zoom_out"),
        &cat_view,
        Some("Ctrl+-"),
        |ws, _| ws.zoom_out(),
    );
    push_cmd(
        &mut cmds,
        t("actions.zoom_reset"),
        &cat_view,
        Some("Ctrl+0"),
        |ws, _| ws.zoom_reset(),
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_sidebar"),
        &cat_view,
        Some("Ctrl+B"),
        |ws, _| {
            ws.sidebar_open.toggle();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_panel"),
        &cat_view,
        Some("Ctrl+J"),
        |ws, _| {
            ws.bottom_open.toggle();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_terminal"),
        &cat_view,
        Some("Ctrl+`"),
        |ws, _| {
            ws.toggle_terminal();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_minimap"),
        &cat_view,
        Some("Ctrl+M"),
        |ws, _| {
            ws.show_minimap.toggle();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_auto_close"),
        &cat_view,
        None,
        |ws, _| {
            ws.auto_close_pairs.toggle();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_theme"),
        &cat_appearance,
        None,
        |_, ctx| {
            cycle_theme(ctx);
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.toggle_locale"),
        &cat_appearance,
        None,
        |_, ctx| {
            toggle_locale(ctx);
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.open_settings"),
        &cat_appearance,
        Some("Ctrl+,"),
        |ws, _| {
            ws.open_settings();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.open_extensions"),
        &cat_view,
        Some("Ctrl+Shift+X"),
        |ws, _| {
            ws.open_extensions();
        },
    );
    push_cmd(
        &mut cmds,
        t("actions.reload_plugins"),
        &cat_view,
        None,
        |ws, ctx| {
            ws.ext_plugins.reload_all();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(t("ext.reloaded"));
            }
        },
    );

    // 4. Dynamic commands contributed by enabled runtime plugins (Rhai).
    for (plugin_id, cmd) in ws.ext_plugins.active_commands() {
        let ws_p = ws.clone();
        let ctx_p = ctx.clone();
        let handler = cmd.handler;
        cmds.push(CommandItem::new(cmd.title, cmd.category, None, move || {
            ws_p.invoke_plugin_command(&plugin_id, &handler, None, &ctx_p);
        }));
    }

    cmds
}
