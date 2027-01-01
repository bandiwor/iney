//! Right-click context menus for Explorer items (files & folders), Code Editor (with/without
//! selection), and Editor Tabs (pinning, bulk close, detaching, path copy, reveal).

use std::path::{Path, PathBuf};

use iney::prelude::*;

use crate::actions::trigger_save;
use crate::fs_io::display_rel_path;
use crate::workspace::{FilePromptKind, Workspace};

fn copy_path_submenu(ws: &Workspace, ctx: &AppContext, path: &Path) -> ContextMenuItem {
    let full = path.display().to_string();
    let rel = ws
        .root_dir
        .get_untracked()
        .map_or_else(|| full.clone(), |root| display_rel_path(&root, path));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&full)
        .to_owned();

    let ctx_full = ctx.clone();
    let ctx_rel = ctx.clone();
    let ctx_name = ctx.clone();

    ContextMenuItem::submenu(
        t("ctx.copy_menu"),
        vec![
            ContextMenuItem::action(t("ctx.copy_path"), move || {
                ctx_full.copy_to_clipboard(full.clone());
                if let Some(toasts) = ctx_full.toasts() {
                    toasts.info(t("toast.copied"));
                }
            })
            .icon(Icon::Copy),
            ContextMenuItem::action(t("ctx.copy_rel_path"), move || {
                ctx_rel.copy_to_clipboard(rel.clone());
                if let Some(toasts) = ctx_rel.toasts() {
                    toasts.info(t("toast.copied"));
                }
            })
            .icon(Icon::Copy),
            ContextMenuItem::action(t("ctx.copy_name"), move || {
                ctx_name.copy_to_clipboard(name.clone());
                if let Some(toasts) = ctx_name.toasts() {
                    toasts.info(t("toast.copied"));
                }
            })
            .icon(Icon::File),
        ],
    )
    .icon(Icon::Copy)
}

fn new_in_dir_submenu(ws: &Workspace, target_dir: PathBuf) -> ContextMenuItem {
    let ws_file = ws.clone();
    let dir_file = target_dir.clone();
    let ws_dir = ws.clone();
    ContextMenuItem::submenu(
        t("ctx.new_menu"),
        vec![
            ContextMenuItem::action(t("ctx.new_file"), move || {
                ws_file.open_prompt(FilePromptKind::NewFile(dir_file.clone()), "");
            })
            .icon(Icon::FilePlus),
            ContextMenuItem::action(t("ctx.new_folder"), move || {
                ws_dir.open_prompt(FilePromptKind::NewFolder(target_dir.clone()), "");
            })
            .icon(Icon::FolderPlus),
        ],
    )
    .icon(Icon::Plus)
}

/// Opens the right-click context menu for an Explorer tree node (`dir:<path>` or file path).
pub fn open_tree_context_menu(ws: &Workspace, ctx: &AppContext, item_id: &str, pos: Point) {
    let is_dir = item_id.starts_with("dir:");
    let raw_path = item_id.strip_prefix("dir:").unwrap_or(item_id);
    let path = PathBuf::from(raw_path);
    let current_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(raw_path)
        .to_owned();

    let items = if is_dir {
        let ws_proj = ws.clone();
        let p_proj = path.clone();
        let ctx_proj = ctx.clone();

        let ws_win = ws.clone();
        let p_win = path.clone();
        let ctx_win = ctx.clone();

        let ws_ren = ws.clone();
        let p_ren = path.clone();
        let name_ren = current_name.clone();

        let ws_remove = ws.clone();
        let p_remove = path.clone();

        let ws_refresh = ws.clone();

        vec![
            ContextMenuItem::action(t("ctx.open_as_project"), move || {
                match ws_proj.open_folder(&p_proj) {
                    Ok(()) => {
                        if let Some(toasts) = ctx_proj.toasts() {
                            let label = p_proj
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or_default();
                            toasts.info(format!("{}: {label}", t("toast.folder_opened")));
                        }
                    }
                    Err(err) => {
                        if let Some(toasts) = ctx_proj.toasts() {
                            toasts.danger(err);
                        }
                    }
                }
            })
            .icon(Icon::FolderOpen),
            ContextMenuItem::action(t("ctx.open_in_new_window"), move || {
                ws_win.open_folder_in_new_window(&p_win, &ctx_win);
                if let Some(toasts) = ctx_win.toasts() {
                    toasts.info(t("toast.opened_new_window"));
                }
            })
            .icon(Icon::ExternalLink),
            ContextMenuItem::separator(),
            new_in_dir_submenu(ws, path.clone()),
            ContextMenuItem::separator(),
            ContextMenuItem::action(t("ctx.rename"), move || {
                ws_ren.open_prompt(FilePromptKind::Rename(p_ren.clone()), &name_ren);
            })
            .icon(Icon::Edit)
            .shortcut("F2"),
            ContextMenuItem::action(t("ctx.delete"), move || {
                ws_remove.open_prompt(FilePromptKind::Delete(p_remove.clone()), "");
            })
            .icon(Icon::Trash)
            .danger(true),
            ContextMenuItem::separator(),
            copy_path_submenu(ws, ctx, &path),
            ContextMenuItem::action(t("ctx.refresh"), move || {
                ws_refresh.refresh_folder();
            })
            .icon(Icon::Refresh),
        ]
    } else {
        let on_disk = path.is_file();
        let parent_dir = path
            .parent()
            .filter(|p| p.is_dir())
            .map(Path::to_path_buf)
            .or_else(|| ws.root_dir.get_untracked());

        let ws_open = ws.clone();
        let id_open = item_id.to_owned();
        let ctx_open = ctx.clone();

        let ws_det = ws.clone();
        let id_det = item_id.to_owned();
        let ctx_det = ctx.clone();

        let ws_ren = ws.clone();
        let p_ren = path.clone();
        let name_ren = current_name.clone();

        let ws_dup = ws.clone();
        let p_dup = path.clone();
        let ctx_dup = ctx.clone();

        let ws_remove = ws.clone();
        let p_remove = path.clone();

        let mut list = vec![
            ContextMenuItem::action(t("ctx.open"), move || {
                if let Err(err) = ws_open.open_tree_item(&id_open)
                    && let Some(toasts) = ctx_open.toasts()
                {
                    toasts.danger(format!("{}: {err}", t("toast.open_failed")));
                }
            })
            .icon(Icon::FileCode),
            ContextMenuItem::action(t("ctx.open_detached"), move || {
                if ws_det.open_tree_item(&id_det).is_ok()
                    && ws_det.detach_tab_to_window(&id_det, &ctx_det).is_some()
                    && let Some(toasts) = ctx_det.toasts()
                {
                    toasts.info(t("toast.detached"));
                }
            })
            .icon(Icon::PopOut),
        ];

        if let Some(dir) = parent_dir {
            list.push(ContextMenuItem::separator());
            list.push(new_in_dir_submenu(ws, dir));
        }

        if on_disk {
            list.push(ContextMenuItem::separator());
            list.push(
                ContextMenuItem::action(t("ctx.rename"), move || {
                    ws_ren.open_prompt(FilePromptKind::Rename(p_ren.clone()), &name_ren);
                })
                .icon(Icon::Edit)
                .shortcut("F2"),
            );
            list.push(
                ContextMenuItem::action(t("ctx.duplicate"), move || {
                    match ws_dup.duplicate_disk_file(&p_dup) {
                        Ok(copied) => {
                            if let Some(toasts) = ctx_dup.toasts() {
                                let name = copied
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or_default();
                                toasts.success(format!("{}: {name}", t("toast.duplicated")));
                            }
                        }
                        Err(err) => {
                            if let Some(toasts) = ctx_dup.toasts() {
                                toasts.danger(format!("{}: {err}", t("toast.op_failed")));
                            }
                        }
                    }
                })
                .icon(Icon::Copy),
            );
            list.push(
                ContextMenuItem::action(t("ctx.delete"), move || {
                    ws_remove.open_prompt(FilePromptKind::Delete(p_remove.clone()), "");
                })
                .icon(Icon::Trash)
                .danger(true),
            );
            list.push(ContextMenuItem::separator());
            list.push(copy_path_submenu(ws, ctx, &path));
        }
        list
    };

    let mut items = items;
    append_plugin_menu_items(
        &mut items,
        ws,
        ctx,
        if is_dir {
            ContextMenuTarget::Folder
        } else {
            ContextMenuTarget::File
        },
        Some(&path),
    );
    ws.context_menu.open_at(pos, items);
}

/// Opens the right-click context menu inside the active [`CodeEditorState`] (preserving selection!).
pub fn open_editor_context_menu(
    ws: &Workspace,
    ctx: &AppContext,
    editor: &CodeEditorState,
    pos: Point,
) {
    let has_sel = editor.has_selection();

    let ed_cut = editor.clone();
    let ctx_cut = ctx.clone();

    let ed_copy = editor.clone();
    let ctx_copy = ctx.clone();

    let ed_paste = editor.clone();
    let ctx_paste = ctx.clone();

    let ed_sel_all = editor.clone();
    let ed_next_occ = editor.clone();
    let ed_comment = editor.clone();

    let ws_find = ws.clone();
    let ws_repl = ws.clone();

    let ed_upper = editor.clone();
    let ed_lower = editor.clone();
    let ed_dup_line = editor.clone();
    let ed_del_line = editor.clone();
    let ed_trim = editor.clone();

    let ws_save = ws.clone();
    let ctx_save = ctx.clone();

    let ws_det = ws.clone();
    let ctx_det = ctx.clone();

    let ws_goto_def = ws.clone();
    let ws_hov = ws.clone();
    let ws_ren = ws.clone();
    let ws_ca = ws.clone();
    let ws_fmt = ws.clone();
    let ws_comp = ws.clone();
    let ed_comp = editor.clone();

    let mut items = vec![
        ContextMenuItem::action("Go to Definition", move || {
            ws_goto_def.trigger_lsp_definition();
        })
        .icon(Icon::Code)
        .shortcut("F12"),
        ContextMenuItem::action("Show Hover", move || {
            ws_hov.trigger_lsp_hover();
        })
        .shortcut("K"),
        ContextMenuItem::action("Rename Symbol...", move || {
            let _ = ws_ren.trigger_lsp_rename_prompt();
        })
        .icon(Icon::Edit)
        .shortcut("F2"),
        ContextMenuItem::action("Code Actions...", move || {
            ws_ca.trigger_lsp_code_actions();
        })
        .icon(Icon::Sliders)
        .shortcut("Ctrl+."),
        ContextMenuItem::action("Format Document", move || {
            ws_fmt.trigger_lsp_format(false);
        })
        .shortcut("Alt+Shift+F"),
        ContextMenuItem::action("Trigger Suggestions", move || {
            ed_comp.focus.focus();
            ws_comp.trigger_lsp_completion();
        })
        .shortcut("Ctrl+Space"),
        ContextMenuItem::separator(),
        ContextMenuItem::action(t("ctx.cut"), move || {
            if let Some(text) = ed_cut.cut_selection_or_line() {
                ctx_cut.copy_to_clipboard(text);
            }
            ed_cut.focus.focus();
        })
        .icon(Icon::Cut)
        .shortcut("Ctrl+X"),
        ContextMenuItem::action(t("ctx.copy"), move || {
            if let Some(text) = ed_copy.copy_selection_or_line() {
                ctx_copy.copy_to_clipboard(text);
                if let Some(toasts) = ctx_copy.toasts() {
                    toasts.info(t("toast.copied"));
                }
            }
            ed_copy.focus.focus();
        })
        .icon(Icon::Copy)
        .shortcut("Ctrl+C"),
        ContextMenuItem::action(t("ctx.paste"), move || {
            ed_paste.focus.focus();
            ctx_paste.request_paste();
        })
        .icon(Icon::Paste)
        .shortcut("Ctrl+V"),
        ContextMenuItem::separator(),
        ContextMenuItem::action(t("ctx.select_all"), move || {
            ed_sel_all.select_all();
            ed_sel_all.focus.focus();
        })
        .shortcut("Ctrl+A"),
        ContextMenuItem::action(t("ctx.add_cursor"), move || {
            let _ = ed_next_occ.add_next_occurrence();
            ed_next_occ.focus.focus();
        })
        .shortcut("Ctrl+D"),
        ContextMenuItem::action(t("ctx.toggle_comment"), move || {
            ed_comment.toggle_comment();
            ed_comment.focus.focus();
        })
        .icon(Icon::Code)
        .shortcut("Ctrl+/"),
        ContextMenuItem::separator(),
        ContextMenuItem::action(t("ctx.find"), move || {
            ws_find.open_find(false);
        })
        .icon(Icon::Search)
        .shortcut("Ctrl+F"),
        ContextMenuItem::action(t("ctx.replace"), move || {
            ws_repl.open_find(true);
        })
        .icon(Icon::Replace)
        .shortcut("Ctrl+H"),
        ContextMenuItem::submenu(
            t("ctx.transform_menu"),
            vec![
                ContextMenuItem::action(t("ctx.uppercase"), move || {
                    let _ = ed_upper.transform_selection(str::to_uppercase);
                    ed_upper.focus.focus();
                })
                .disabled(!has_sel),
                ContextMenuItem::action(t("ctx.lowercase"), move || {
                    let _ = ed_lower.transform_selection(str::to_lowercase);
                    ed_lower.focus.focus();
                })
                .disabled(!has_sel),
                ContextMenuItem::separator(),
                ContextMenuItem::action(t("ctx.duplicate_line"), move || {
                    ed_dup_line.duplicate_lines();
                    ed_dup_line.focus.focus();
                })
                .icon(Icon::Copy)
                .shortcut("Ctrl+Shift+D"),
                ContextMenuItem::action(t("ctx.delete_line"), move || {
                    ed_del_line.delete_lines();
                    ed_del_line.focus.focus();
                })
                .icon(Icon::Trash)
                .danger(true),
                ContextMenuItem::action(t("ctx.trim_whitespace"), move || {
                    let _ = ed_trim.trim_trailing_whitespace();
                    ed_trim.focus.focus();
                })
                .icon(Icon::Sliders),
            ],
        )
        .icon(Icon::Sliders),
        ContextMenuItem::separator(),
        ContextMenuItem::action(t("ctx.save"), move || {
            trigger_save(&ws_save, &ctx_save);
        })
        .icon(Icon::Save)
        .shortcut("Ctrl+S"),
        ContextMenuItem::action(t("ctx.detach_tab"), move || {
            if let Some(id) = ws_det.active_id.get_untracked()
                && ws_det.detach_tab_to_window(&id, &ctx_det).is_some()
                && let Some(toasts) = ctx_det.toasts()
            {
                toasts.info(t("toast.detached"));
            }
        })
        .icon(Icon::PopOut)
        .shortcut("Ctrl+\\"),
    ];

    let active_path = ws.active_buffer().and_then(|b| b.path);
    append_plugin_menu_items(
        &mut items,
        ws,
        ctx,
        ContextMenuTarget::Editor,
        active_path.as_deref(),
    );
    ws.context_menu.open_at(pos, items);
}

/// Opens the right-click context menu on an editor tab (pin/unpin, detach, bulk close, copy path, reveal).
pub fn open_tab_context_menu(ws: &Workspace, ctx: &AppContext, tab_id: &str, pos: Point) {
    let is_pinned = ws.is_pinned(tab_id);
    let file_path = ws.buffers.borrow().get(tab_id).and_then(|b| b.path.clone());

    let ws_pin = ws.clone();
    let id_pin = tab_id.to_owned();
    let ctx_pin = ctx.clone();

    let ws_det = ws.clone();
    let id_det = tab_id.to_owned();
    let ctx_det = ctx.clone();

    let ws_close = ws.clone();
    let id_close = tab_id.to_owned();

    let ws_others = ws.clone();
    let id_others = tab_id.to_owned();

    let ws_right = ws.clone();
    let id_right = tab_id.to_owned();

    let ws_unpinned = ws.clone();
    let ws_all = ws.clone();

    let mut items = vec![
        ContextMenuItem::action(
            if is_pinned {
                t("ctx.unpin_tab")
            } else {
                t("ctx.pin_tab")
            },
            move || {
                let now_pinned = ws_pin.toggle_pin_tab(&id_pin);
                if let Some(toasts) = ctx_pin.toasts() {
                    toasts.info(if now_pinned {
                        t("toast.pinned")
                    } else {
                        t("toast.unpinned")
                    });
                }
            },
        )
        .icon(if is_pinned { Icon::PinOff } else { Icon::Pin }),
        ContextMenuItem::action(t("ctx.detach_tab"), move || {
            if ws_det.detach_tab_to_window(&id_det, &ctx_det).is_some()
                && let Some(toasts) = ctx_det.toasts()
            {
                toasts.info(t("toast.detached"));
            }
        })
        .icon(Icon::PopOut)
        .shortcut("Ctrl+\\"),
        ContextMenuItem::separator(),
        ContextMenuItem::action(t("ctx.close_tab"), move || {
            let _ = ws_close.request_close_tab(&id_close, false);
        })
        .icon(Icon::Close)
        .shortcut("Ctrl+W")
        .disabled(is_pinned),
        ContextMenuItem::action(t("ctx.close_others"), move || {
            ws_others.close_other_tabs(&id_others);
        }),
        ContextMenuItem::action(t("ctx.close_right"), move || {
            ws_right.close_tabs_to_right(&id_right);
        }),
        ContextMenuItem::action(t("ctx.close_unpinned"), move || {
            ws_unpinned.close_unpinned_tabs();
        }),
        ContextMenuItem::action(t("ctx.close_all"), move || {
            ws_all.close_all_tabs();
        })
        .icon(Icon::Trash)
        .danger(true),
    ];

    if let Some(ref path) = file_path {
        let ws_rev = ws.clone();
        let path_rev = path.clone();
        items.push(ContextMenuItem::separator());
        items.push(copy_path_submenu(ws, ctx, path));
        items.push(
            ContextMenuItem::action(t("ctx.reveal_in_explorer"), move || {
                ws_rev.reveal_in_explorer(&path_rev);
            })
            .icon(Icon::FolderOpen),
        );
    }

    append_plugin_menu_items(
        &mut items,
        ws,
        ctx,
        ContextMenuTarget::Tab,
        file_path.as_deref(),
    );
    ws.context_menu.open_at(pos, items);
}

fn append_plugin_menu_items(
    items: &mut Vec<ContextMenuItem>,
    ws: &Workspace,
    ctx: &AppContext,
    target: ContextMenuTarget,
    target_path: Option<&Path>,
) {
    let extras = ws.ext_plugins.active_context_menus(target);
    if extras.is_empty() {
        return;
    }
    items.push(ContextMenuItem::separator());
    for (plugin_id, contrib) in extras {
        let ws_p = ws.clone();
        let ctx_p = ctx.clone();
        let handler = contrib.handler;
        let path_owned = target_path.map(Path::to_path_buf);
        let mut entry = ContextMenuItem::action(contrib.label, move || {
            ws_p.invoke_plugin_command(&plugin_id, &handler, path_owned.as_deref(), &ctx_p);
        });
        if let Some(ico_name) = contrib.icon
            && let Some(ico) = Icon::from_name(&ico_name)
        {
            entry = entry.icon(ico);
        }
        items.push(entry);
    }
}
