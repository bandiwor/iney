//! IDE commands, global keyboard shortcuts, font zoom, file actions, theme cycling, and i18n.

use iney::prelude::*;

use crate::workspace::{SaveOutcome, Workspace, WorkspacePane};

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
    // `Alt+V` (layout-independent: Latin `v`/`V` or Cyrillic `м`/`М`) toggles Vim mode anywhere!
    if mods.alt && !mods.ctrl && !mods.shift && matches!(key, Key::Character('v' | 'V' | 'м' | 'М'))
    {
        let next = ws.vim_mode.toggle();
        if let Some(toasts) = ctx.toasts() {
            toasts.info(if next {
                "Vim mode enabled (Normal · Alt+V to toggle · : for commands)"
            } else {
                "Vim mode disabled"
            });
        }
        ws.focus_editor();
        return true;
    }
    // `Alt+Shift+F` (layout-independent: `f`/`F`/`а`/`А`) formats the active buffer via LSP.
    if mods.alt && mods.shift && !mods.ctrl && matches!(key, Key::Character('f' | 'F' | 'а' | 'А'))
    {
        ws.trigger_lsp_format(false);
        return true;
    }
    if key == Key::F(12) && !mods.ctrl && !mods.alt && !mods.shift {
        ws.trigger_lsp_definition();
        return true;
    }
    if key == Key::F(2) && !mods.ctrl && !mods.alt && !mods.shift {
        // Inside the editor: trigger LSP Rename Symbol; in Explorer: rename selected file/folder.
        if ws.active_pane.get_untracked() == WorkspacePane::Editor && ws.active_buffer().is_some() {
            let _ = ws.trigger_lsp_rename_prompt();
            return true;
        }
        if let Some(sel) = ws.tree_state.selected.get_untracked() {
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
    }
    if !mods.ctrl || mods.alt {
        return false;
    }
    // `Ctrl+Arrows` pane switching is active ONLY in Vim Normal mode (and from non-editor panes
    // while Vim mode is enabled so the user can smoothly return to the editor).
    let allow_ctrl_arrow_pane_switch = ws.vim_mode.get_untracked()
        && (ws.active_pane.get_untracked() != WorkspacePane::Editor
            || ws
                .active_buffer()
                .is_none_or(|b| b.editor.vim_mode.get_untracked() == VimMode::Normal));
    match key {
        Key::ArrowLeft if !mods.shift && allow_ctrl_arrow_pane_switch => {
            ws.focus_pane_direction(VimPaneDir::Left);
            true
        }
        Key::ArrowRight if !mods.shift && allow_ctrl_arrow_pane_switch => {
            ws.focus_pane_direction(VimPaneDir::Right);
            true
        }
        Key::ArrowUp if !mods.shift && allow_ctrl_arrow_pane_switch => {
            ws.focus_pane_direction(VimPaneDir::Up);
            true
        }
        Key::ArrowDown if !mods.shift && allow_ctrl_arrow_pane_switch => {
            ws.focus_pane_direction(VimPaneDir::Down);
            true
        }
        Key::Character('.' | 'ю' | 'Ю') if !mods.shift => {
            ws.trigger_lsp_code_actions();
            true
        }
        Key::Character(',' | 'б' | 'Б') => {
            if ws.settings_open.get_untracked() {
                ws.close_settings();
            } else {
                ws.open_settings();
            }
            true
        }
        Key::Character('p' | 'P' | 'k' | 'K' | 'з' | 'З' | 'л' | 'Л') => {
            if !ws.palette_open.get_untracked() {
                ws.palette_query.set(String::new());
            }
            ws.palette_open.toggle();
            true
        }
        Key::Character('o' | 'O' | 'щ' | 'Щ') => {
            if mods.shift {
                ws.open_folder_picker();
            } else {
                ws.open_file_picker();
            }
            true
        }
        Key::Character('f' | 'F' | 'а' | 'А') => {
            ws.open_find(false);
            true
        }
        Key::Character('h' | 'H' | 'р' | 'Р') => {
            ws.open_find(true);
            true
        }
        Key::Character('s' | 'S' | 'ы' | 'Ы') => {
            if mods.shift {
                trigger_save_as(ws);
            } else {
                trigger_save(ws, ctx);
            }
            true
        }
        Key::Character('n' | 'N' | 'т' | 'Т') => {
            let _ = ws.create_new_file();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(t("toast.new_buffer"));
            }
            true
        }
        Key::Character('w' | 'W' | 'ц' | 'Ц') => {
            if let Some(id) = ws.active_id.get() {
                let _ = ws.request_close_tab(&id, false);
            }
            true
        }
        Key::Character('b' | 'B' | 'и' | 'И') => {
            ws.sidebar_open.toggle();
            true
        }
        Key::Character('j' | 'J' | 'о' | 'О') => {
            ws.bottom_open.toggle();
            true
        }
        Key::Character('`' | 'ё' | 'Ё') => {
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
        Key::Character('m' | 'M' | 'ь' | 'Ь') => {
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
        Key::Character('x' | 'X' | 'ч' | 'Ч') if mods.shift => {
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
        String::from("LSP: Trigger Completion"),
        &cat_edit,
        Some("Ctrl+Space"),
        |ws, _| {
            ws.trigger_lsp_completion();
        },
    );
    push_cmd(
        &mut cmds,
        String::from("LSP: Go to Definition"),
        &cat_edit,
        Some("F12"),
        |ws, _| {
            ws.trigger_lsp_definition();
        },
    );
    push_cmd(
        &mut cmds,
        String::from("LSP: Show Hover"),
        &cat_edit,
        Some("K"),
        |ws, _| {
            ws.trigger_lsp_hover();
        },
    );
    push_cmd(
        &mut cmds,
        String::from("LSP: Rename Symbol"),
        &cat_edit,
        Some("F2"),
        |ws, _| {
            let _ = ws.trigger_lsp_rename_prompt();
        },
    );
    push_cmd(
        &mut cmds,
        String::from("LSP: Code Actions / Quick Fix"),
        &cat_edit,
        Some("Ctrl+."),
        |ws, _| {
            ws.trigger_lsp_code_actions();
        },
    );
    push_cmd(
        &mut cmds,
        String::from("LSP: Format Document"),
        &cat_edit,
        Some("Alt+Shift+F"),
        |ws, _| {
            ws.trigger_lsp_format(false);
        },
    );
    push_cmd(
        &mut cmds,
        String::from("Toggle Format on Save"),
        &cat_edit,
        None,
        |ws, ctx| {
            let next = ws.format_on_save.toggle();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(if next {
                    "Format on Save enabled"
                } else {
                    "Format on Save disabled"
                });
            }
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

    push_cmd(
        &mut cmds,
        String::from("Toggle Vim Mode"),
        &cat_edit,
        Some("Alt+V"),
        |ws, ctx| {
            let next = ws.vim_mode.toggle();
            if let Some(toasts) = ctx.toasts() {
                toasts.info(if next {
                    "Vim mode enabled (Normal · Alt+V to toggle · : for commands)"
                } else {
                    "Vim mode disabled"
                });
            }
            ws.focus_editor();
        },
    );

    // 3b. Vim Ex command shortcuts (filterable immediately when opening palette with `:`).
    for (title, cmd_str) in [
        (":w — Write (Save active file)", ":w"),
        (":wa — Write All (Save all open files)", ":wa"),
        (":wq — Write & Quit (Save and close tab)", ":wq"),
        (":wqa — Write All & Quit window", ":wqa"),
        (":q — Quit (Close active tab or window)", ":q"),
        (":q! — Force Quit tab without saving", ":q!"),
        (":qa — Quit All (Close window)", ":qa"),
        (":qa! — Force Quit All without saving", ":qa!"),
        (":x — Save if modified & close tab", ":x"),
        (":bn — Next tab / buffer", ":bn"),
        (":bp — Previous tab / buffer", ":bp"),
        (":bd — Close current buffer", ":bd"),
        (":enew — New untitled buffer", ":enew"),
        (":fmt — Format active document via LSP", ":fmt"),
        (":rn — Rename symbol under cursor via LSP", ":rn"),
        (":ca — Show LSP code actions / quick fixes", ":ca"),
        (":noh — Clear search highlights", ":noh"),
        (":term — Open integrated terminal", ":term"),
        (":ext — Open Extensions Manager", ":ext"),
        (":set vim — Enable Vim mode", ":set vim"),
        (":set novim — Disable Vim mode", ":set novim"),
        (":set format — Enable Format on Save", ":set format"),
        (":set noformat — Disable Format on Save", ":set noformat"),
    ] {
        let ws_v = ws.clone();
        let ctx_v = ctx.clone();
        cmds.push(CommandItem::new(
            String::from(title),
            String::from("Vim"),
            None,
            move || {
                let _ = execute_vim_ex_command(&ws_v, &ctx_v, cmd_str);
            },
        ));
    }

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

/// Executes a Vim Ex command line entered in the Command Palette (e.g. `:w`, `:wa`, `:q`, `:q!`,
/// `:qa`, `:qa!`, `:wq`, `:wqa`, `:x`, `:e path.rs`, `:bn`, `:bp`, `:bd`, `:42`, `:noh`, `:set ...`).
pub fn execute_vim_ex_command(ws: &Workspace, ctx: &AppContext, raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(body) = trimmed.strip_prefix(':') else {
        return false;
    };
    let body = body.trim();
    if body.is_empty() {
        ws.focus_editor();
        return true;
    }

    // Pure numeric line jump (`:42` -> line 42, 1-based).
    if let Ok(line_num) = body.parse::<usize>() {
        if let Some(buf) = ws.active_buffer() {
            buf.editor.jump_to_line(line_num.saturating_sub(1));
        }
        return true;
    }

    let (raw_cmd, arg) = match body.split_once(char::is_whitespace) {
        Some((c, rest)) => (c, rest.trim()),
        None => (body, ""),
    };
    let normalized_cmd = normalize_cyrillic_ex_cmd(raw_cmd);
    let cmd = normalized_cmd.as_str();

    let notify_info = |msg: String| {
        if let Some(toasts) = ctx.toasts() {
            toasts.info(msg);
        }
    };
    let notify_warn = |msg: String| {
        if let Some(toasts) = ctx.toasts() {
            toasts.danger(msg);
        }
    };

    match cmd {
        "w" | "write" => {
            if arg.is_empty() {
                trigger_save(ws, ctx);
            } else if let Some(buf) = ws.active_buffer() {
                let target = resolve_ex_path(ws, arg);
                match ws.save_buffer_as(&buf.id, &target) {
                    Ok(p) => notify_info(format!("{}: {}", t("toast.saved_disk"), p.display())),
                    Err(e) => notify_warn(format!("{}: {e}", t("toast.save_failed"))),
                }
            }
            ws.focus_editor();
            true
        }
        "wa" | "wall" => {
            let (saved, errs, untitled) = ws.save_all();
            if errs > 0 {
                notify_warn(format!("Saved {saved} file(s), {errs} failed"));
            } else if untitled > 0 {
                notify_info(format!(
                    "Saved {saved} file(s) ({untitled} untitled buffer(s) need :w <path>)"
                ));
            } else {
                notify_info(format!("Saved {saved} file(s)"));
            }
            ws.focus_editor();
            true
        }
        "q" | "quit" => {
            if let Some(buf) = ws.active_buffer() {
                if buf.editor.dirty.get_untracked() {
                    let _ = ws.request_close_tab(&buf.id, true);
                    return true;
                }
                ws.close_tab(&buf.id);
                if ws.active_id.get_untracked().is_none() {
                    ctx.close_self();
                } else {
                    ws.focus_editor();
                }
            } else {
                ctx.close_self();
            }
            true
        }
        "q!" | "quit!" => {
            if let Some(id) = ws.active_id.get_untracked() {
                ws.close_tab(&id);
                if ws.active_id.get_untracked().is_none() {
                    ctx.close_self();
                } else {
                    ws.focus_editor();
                }
            } else {
                ctx.close_self();
            }
            true
        }
        "wq" | "wq!" | "x" | "x!" | "xit" => {
            let force = cmd.ends_with('!');
            if let Some(buf) = ws.active_buffer() {
                if !arg.is_empty() {
                    let target = resolve_ex_path(ws, arg);
                    if let Err(e) = ws.save_buffer_as(&buf.id, &target) {
                        notify_warn(format!("{}: {e}", t("toast.save_failed")));
                        if !force {
                            ws.focus_editor();
                            return true;
                        }
                    }
                } else if buf.editor.dirty.get_untracked() || cmd.starts_with("wq") {
                    match ws.save_active() {
                        SaveOutcome::SavedDisk { .. } | SaveOutcome::NoActiveBuffer => {}
                        SaveOutcome::NeedsSaveAs {
                            buffer_id,
                            suggested_name,
                        } => {
                            if !force {
                                ws.open_save_as_picker(buffer_id, suggested_name);
                                return true;
                            }
                        }
                        SaveOutcome::Error { error, .. } => {
                            notify_warn(format!("{}: {error}", t("toast.save_failed")));
                            if !force {
                                ws.focus_editor();
                                return true;
                            }
                        }
                    }
                }
                if let Some(active_id) = ws.active_id.get_untracked() {
                    ws.close_tab(&active_id);
                }
                if ws.active_id.get_untracked().is_none() {
                    ctx.close_self();
                } else {
                    ws.focus_editor();
                }
            } else {
                ctx.close_self();
            }
            true
        }
        "qa" | "qall" => {
            if ws.has_dirty_buffers() {
                notify_warn(String::from(
                    "Unsaved changes in open buffers (use :qa! to discard or :wqa to save all)",
                ));
                ws.focus_editor();
                return true;
            }
            ctx.close_self();
            true
        }
        "qa!" | "qall!" => {
            ctx.close_self();
            true
        }
        "wqa" | "wqa!" | "wqall" | "wqall!" | "xa" | "xa!" | "xall" => {
            let force = cmd.ends_with('!');
            let (_, errs, untitled) = ws.save_all();
            if !force && (errs > 0 || untitled > 0) {
                notify_warn(format!(
                    "Cannot quit: {errs} save error(s), {untitled} untitled dirty buffer(s) (use :wqa! to force)"
                ));
                ws.focus_editor();
                return true;
            }
            ctx.close_self();
            true
        }
        "e" | "edit" => {
            if arg.is_empty() {
                ws.open_file_picker();
            } else {
                let target = resolve_ex_path(ws, arg);
                if target.is_file() {
                    match ws.open_path(&target) {
                        Ok(_) => ws.focus_editor(),
                        Err(e) => notify_warn(format!("{}: {e}", t("toast.open_failed"))),
                    }
                } else {
                    let title = target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(arg)
                        .to_owned();
                    let id = target.to_string_lossy().into_owned();
                    ws.register_buffer(&id, &title, Some(target), "");
                    let _ = ws.open_buffer(&id);
                    ws.focus_editor();
                }
            }
            true
        }
        "enew" => {
            let _ = ws.create_new_file();
            ws.focus_editor();
            true
        }
        "bn" | "bnext" | "tabn" | "tabnext" => {
            ws.switch_tab_relative(1);
            ws.focus_editor();
            true
        }
        "bp" | "bprev" | "bprevious" | "tabp" | "tabprev" => {
            ws.switch_tab_relative(-1);
            ws.focus_editor();
            true
        }
        "bd" | "bdelete" | "bd!" | "bdelete!" => {
            if let Some(buf) = ws.active_buffer() {
                if cmd.ends_with('!') {
                    ws.close_tab(&buf.id);
                    ws.focus_editor();
                } else if ws.request_close_tab(&buf.id, false) {
                    ws.focus_editor();
                }
            } else {
                ws.focus_editor();
            }
            true
        }
        "fmt" | "format" => {
            ws.trigger_lsp_format(false);
            ws.focus_editor();
            true
        }
        "rn" | "rename" => {
            let _ = ws.trigger_lsp_rename_prompt();
            true
        }
        "ca" | "codeaction" | "codeactions" => {
            ws.trigger_lsp_code_actions();
            true
        }
        "noh" | "nohlsearch" => {
            ws.close_find();
            if let Some(buf) = ws.active_buffer() {
                buf.editor.update_search("", false);
            }
            ws.focus_editor();
            true
        }
        "vim" => {
            ws.vim_mode.set(true);
            notify_info(String::from("Vim mode enabled"));
            ws.focus_editor();
            true
        }
        "novim" => {
            ws.vim_mode.set(false);
            notify_info(String::from("Vim mode disabled"));
            ws.focus_editor();
            true
        }
        "set" => {
            match arg {
                "vim" => {
                    ws.vim_mode.set(true);
                    notify_info(String::from("Vim mode enabled"));
                }
                "novim" => {
                    ws.vim_mode.set(false);
                    notify_info(String::from("Vim mode disabled"));
                }
                "minimap" => ws.show_minimap.set(true),
                "nominimap" | "nomini" => ws.show_minimap.set(false),
                "format" | "fmt" => {
                    ws.format_on_save.set(true);
                    notify_info(String::from("Format on Save enabled"));
                }
                "noformat" | "nofmt" => {
                    ws.format_on_save.set(false);
                    notify_info(String::from("Format on Save disabled"));
                }
                other => {
                    if let Some(val) = other
                        .strip_prefix("ts=")
                        .or_else(|| other.strip_prefix("tabstop="))
                        .or_else(|| other.strip_prefix("sw="))
                        .or_else(|| other.strip_prefix("shiftwidth="))
                        && let Ok(n) = val.parse::<usize>()
                    {
                        ws.tab_spaces.set(n.clamp(2, 8));
                        notify_info(format!("Tab width set to {}", n.clamp(2, 8)));
                    } else {
                        notify_warn(format!("Unknown :set option `{other}`"));
                    }
                }
            }
            ws.focus_editor();
            true
        }
        "term" | "terminal" => {
            ws.bottom_tab.set(crate::workspace::BottomTab::Terminal);
            ws.focus_bottom();
            true
        }
        "ext" | "extensions" => {
            ws.open_extensions();
            true
        }
        "settings" => {
            ws.open_settings();
            true
        }
        _ => {
            notify_warn(format!("Not an editor command: :{body}"));
            ws.focus_editor();
            true
        }
    }
}

fn normalize_cyrillic_ex_cmd(cmd: &str) -> String {
    if cmd.is_ascii() {
        return cmd.to_owned();
    }
    cmd.chars()
        .map(|ch| match ch {
            'й' | 'Й' => 'q',
            'ц' | 'Ц' => 'w',
            'у' | 'У' => 'e',
            'к' | 'К' => 'r',
            'е' | 'Е' => 't',
            'н' | 'Н' => 'y',
            'г' | 'Г' => 'u',
            'ш' | 'Ш' => 'i',
            'щ' | 'Щ' => 'o',
            'з' | 'З' => 'p',
            'ф' | 'Ф' => 'a',
            'ы' | 'Ы' => 's',
            'в' | 'В' => 'd',
            'а' | 'А' => 'f',
            'п' | 'П' => 'g',
            'р' | 'Р' => 'h',
            'о' | 'О' => 'j',
            'л' | 'Л' => 'k',
            'д' | 'Д' => 'l',
            'я' | 'Я' => 'z',
            'ч' | 'Ч' => 'x',
            'с' | 'С' => 'c',
            'м' | 'М' => 'v',
            'и' | 'И' => 'b',
            'т' | 'Т' => 'n',
            'ь' | 'Ь' => 'm',
            other => other,
        })
        .collect()
}

fn resolve_ex_path(ws: &Workspace, arg: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(arg);
    if p.is_absolute() {
        p
    } else if let Some(root) = ws.root_dir.get_untracked() {
        root.join(p)
    } else {
        p
    }
}
