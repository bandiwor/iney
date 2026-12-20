//! Flexible, virtualized, cross-platform native File & Folder Picker modal dialog.
//!
//! Supports:
//! - Single file, multiple files, single folder, multiple folders, mixed files+folders, and save-file mode
//! - Composable filters: extensions, exact filenames, wildcard globs (`*`, `?`), and custom Rust predicates
//! - Live search (substring or glob), show/hide hidden dotfiles, sorting (Name / Kind / Size / Date)
//! - Quick-access places sidebar, clickable breadcrumb path bar, Back / Forward / Up history, inline `+ Folder`
//! - `O(visible)` virtualized directory listing (`virtual_list`) so 10,000+ file directories stay instant

pub mod model;
pub mod state;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{
    DisplayMode, Justify, Role, SpringConfig, View, col, modal_dialog, row, text, text_input,
    text_reactive, use_entry_spring, virtual_list,
};
use iney_math::{Color, Transform2D};
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_reactive::{Signal, create_effect};
use iney_text::TextWrap;

use crate::components::buttons::{ButtonSize, ButtonVariant, button, icon_button};
use crate::components::extras::{divider, kbd, search_input};
use crate::theme::Theme;

pub use model::{
    FileDialogConfig, FileDialogResult, FileEntry, FileFilter, FilePredicate, FileSelectionMode,
    FileSortKey, QuickPlace, SortOrder, discover_quick_places, format_bytes, glob_matches,
    scan_directory, sort_entries,
};
pub use state::FileDialogState;

const MAX_QUICK_PLACES: usize = 9;
const MAX_BREADCRUMBS: usize = 5;
const MAX_FILTER_PRESETS: usize = 6;

/// Flexible top-layer File & Folder Picker modal dialog.
///
/// Pass a reactive `Signal<FileDialogConfig>` so a single mounted dialog can dynamically switch
/// modes (Single/Multiple Files, Single/Multiple Folders, Mixed, Save) and filters each time `open`
/// transitions to `true`.
pub fn file_dialog(
    theme: Theme,
    config: Signal<FileDialogConfig>,
    open: Signal<bool>,
    on_result: impl Fn(FileDialogResult) + 'static,
) -> View {
    let state = if open.get_untracked() {
        FileDialogState::new(config)
    } else {
        FileDialogState::new_deferred(config)
    };
    let on_result: Rc<dyn Fn(FileDialogResult)> = Rc::new(on_result);

    // Refresh directory and reset state each time the dialog opens.
    let was_open = Rc::new(Cell::new(open.get_untracked()));
    {
        let st = state.clone();
        let prev = Rc::clone(&was_open);
        create_effect(move || {
            let is_open = open.get();
            if is_open && !prev.get() {
                st.reset_from_config();
            }
            prev.set(is_open);
        });
    }

    // Re-filter in-memory listing live whenever the search box query changes.
    {
        let st = state.clone();
        let initial_seen = Rc::new(Cell::new(false));
        create_effect(move || {
            let _ = st.search_query.get();
            if initial_seen.get() {
                st.recompute_filtered();
            } else {
                initial_seen.set(true);
            }
        });
    }

    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    let emit_cancel: Rc<dyn Fn()> = {
        let cb = Rc::clone(&on_result);
        Rc::new(move || {
            open.set(false);
            cb(FileDialogResult::Cancelled);
        })
    };
    let emit_result: Rc<dyn Fn(FileDialogResult)> = {
        let cb = Rc::clone(&on_result);
        Rc::new(move |res: FileDialogResult| {
            open.set(false);
            cb(res);
        })
    };

    let header = build_header(theme, &state, Rc::clone(&emit_cancel));
    let nav_bar = build_nav_bar(theme, &state);
    let breadcrumb_bar = build_breadcrumb_bar(theme, &state);
    let new_folder_bar = build_new_folder_bar(theme, &state);
    let error_bar = build_error_bar(theme, &state);
    let body = build_body(theme, &state, Rc::clone(&emit_result));
    let save_bar = build_save_bar(theme, &state, Rc::clone(&emit_result));
    let filter_bar = build_filter_bar(theme, &state);
    let footer = build_footer(
        theme,
        &state,
        Rc::clone(&emit_cancel),
        Rc::clone(&emit_result),
    );

    modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .bind_modal_scrim(move || {
            let scrim = theme.get().scrim;
            let p = entry.get().clamp(0.0, 1.0);
            scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
        })
        .bind_opacity(move || 0.85 + 0.15 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * 6.0)
            }
        })
        .on_dismiss(move || emit_cancel())
        .w(820.0)
        .max_w(900.0)
        .p(16.0)
        .gap(10.0)
        .rounded(16.0)
        .shadow(28.0, 10.0, Color::BLACK.with_alpha(0.45))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border)
        .child(header)
        .child(nav_bar)
        .child(breadcrumb_bar)
        .child(new_folder_bar)
        .child(error_bar)
        .child(body)
        .child(save_bar)
        .child(filter_bar)
        .child(divider(theme, None))
        .child(footer)
}

fn build_header(theme: Theme, state: &FileDialogState, on_cancel: Rc<dyn Fn()>) -> View {
    let cfg_sig = state.config;
    row()
        .w_full()
        .gap(10.0)
        .align_center()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .align_center()
                .child(
                    text_reactive(move || cfg_sig.get().resolved_title().to_owned())
                        .font_size(16.0)
                        .font_weight(700)
                        .text_wrap(TextWrap::NoWrap)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    row()
                        .px(8.0)
                        .py(3.0)
                        .rounded(999.0)
                        .bind_bg(move || {
                            let t = theme.get();
                            t.accent.mix_oklab(t.surface, 0.76)
                        })
                        .bind_border(1.0, move || theme.get().accent.with_alpha(0.45))
                        .child(
                            text_reactive(move || match cfg_sig.get().mode {
                                FileSelectionMode::SingleFile => String::from("1 File"),
                                FileSelectionMode::MultipleFiles => String::from("Multi Files"),
                                FileSelectionMode::SingleFolder => String::from("1 Folder"),
                                FileSelectionMode::MultipleFolders => String::from("Multi Folders"),
                                FileSelectionMode::FilesAndFolders => {
                                    String::from("Files + Folders")
                                }
                                FileSelectionMode::SaveFile => String::from("Save As"),
                            })
                            .font_size(11.0)
                            .font_weight(650)
                            .text_wrap(TextWrap::NoWrap)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().accent),
                        ),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .align_center()
                .child(kbd(theme, "Esc"))
                .child(icon_button(theme, "×", "Cancel file dialog", move || {
                    on_cancel();
                })),
        )
}

fn build_nav_bar(theme: Theme, state: &FileDialogState) -> View {
    let st_back = state.clone();
    let st_fwd = state.clone();
    let st_up = state.clone();
    let st_ref = state.clone();
    let st_new = state.clone();
    let st_hid = state.clone();
    let back_len = state.history_back_len;
    let fwd_len = state.history_fwd_len;
    let cfg_sig = state.config;
    let show_hidden = state.show_hidden;

    row()
        .w_full()
        .gap(8.0)
        .align_center()
        .container_query(|avail_w, s| {
            s.display = if avail_w < 580.0 {
                DisplayMode::FlexColumn
            } else {
                DisplayMode::FlexRow
            };
        })
        .child(
            row()
                .gap(5.0)
                .flex_wrap()
                .align_center()
                .child(
                    icon_button(theme, "←", "Back folder", move || st_back.go_back_async())
                        .bind_opacity(move || if back_len.get() == 0 { 0.42 } else { 1.0 }),
                )
                .child(
                    icon_button(theme, "→", "Forward folder", move || {
                        st_fwd.go_forward_async();
                    })
                    .bind_opacity(move || if fwd_len.get() == 0 { 0.42 } else { 1.0 }),
                )
                .child(icon_button(theme, "↑", "Parent folder", move || {
                    st_up.go_up_async();
                }))
                .child(icon_button(theme, "↻", "Refresh folder", move || {
                    st_ref.reload_current_dir_async();
                }))
                .child(
                    row()
                        .visible_when(move || cfg_sig.get().allow_create_folder)
                        .child(button(
                            theme,
                            "+ Folder",
                            ButtonVariant::Secondary,
                            ButtonSize::Sm,
                            move || st_new.new_folder_open.update(|v| *v = !*v),
                        )),
                )
                .child(
                    row()
                        .px(9.0)
                        .py(6.0)
                        .rounded(8.0)
                        .align_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Toggle hidden files")
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_active_bg(move || theme.get().surface_active)
                        .bind_bg(move || {
                            let t = theme.get();
                            if show_hidden.get() {
                                t.accent.mix_oklab(t.surface_elevated, 0.74)
                            } else {
                                t.surface
                            }
                        })
                        .bind_border(1.0, move || {
                            let t = theme.get();
                            if show_hidden.get() {
                                t.accent
                            } else {
                                t.border_subtle
                            }
                        })
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || st_hid.toggle_hidden())
                        .child(
                            text(".* Hidden")
                                .font_size(11.5)
                                .font_weight(600)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box()
                                .bind_text_color(move || {
                                    let t = theme.get();
                                    if show_hidden.get() {
                                        if t.scheme == ColorScheme::Light {
                                            t.accent
                                        } else {
                                            t.text
                                        }
                                    } else {
                                        t.text_muted
                                    }
                                }),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .flex_grow(1.0)
                .min_w(180.0)
                .max_h(36.0)
                .child(search_input(
                    theme,
                    "Search name or glob (*.rs, test_*)...",
                    state.search_query,
                )),
        )
}

fn build_breadcrumb_bar(theme: Theme, state: &FileDialogState) -> View {
    let mut trail = row()
        .w_full()
        .px(10.0)
        .py(5.0)
        .gap(4.0)
        .rounded(9.0)
        .align_center()
        .flex_wrap()
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle);

    for slot in 0..MAX_BREADCRUMBS {
        let st_vis = state.clone();
        let st_lbl = state.clone();
        let st_click = state.clone();
        let st_sep = state.clone();
        let st_bold = state.clone();

        trail = trail
            .child(
                row()
                    .px(6.0)
                    .py(3.0)
                    .rounded(6.0)
                    .cursor(CursorShape::Pointer)
                    .role(Role::Link)
                    .visible_when(move || slot < st_vis.breadcrumb_segments().len())
                    .bind_hover_bg(move || theme.get().surface_hover)
                    .bind_active_bg(move || theme.get().surface_active)
                    .on_click(move || {
                        let segs = st_click.breadcrumb_segments();
                        if let Some((_, path)) = segs.get(slot) {
                            st_click.navigate_to_async(path.clone());
                        }
                    })
                    .child(
                        text_reactive(move || {
                            let segs = st_lbl.breadcrumb_segments();
                            segs.get(slot).map_or_else(String::new, |(l, _)| l.clone())
                        })
                        .font_size(12.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .bind_text_color(move || {
                            let t = theme.get();
                            let len = st_bold.breadcrumb_segments().len();
                            if slot + 1 == len {
                                t.text
                            } else {
                                t.text_muted
                            }
                        }),
                    ),
            )
            .child(
                text("›")
                    .font_size(12.0)
                    .visible_when(move || slot + 1 < st_sep.breadcrumb_segments().len())
                    .bind_text_color(move || theme.get().border),
            );
    }

    trail
}

fn build_new_folder_bar(theme: Theme, state: &FileDialogState) -> View {
    let st_create = state.clone();
    let st_submit = state.clone();
    let st_cancel = state.clone();
    let open_sig = state.new_folder_open;
    let name_sig = state.new_folder_name;

    row()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .rounded(10.0)
        .align_center()
        .visible_when(move || open_sig.get())
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().accent.with_alpha(0.55))
        .child(
            text("New folder:")
                .font_size(12.5)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .bind_text_color(move || theme.get().text),
        )
        .child(
            text_input("folder-name")
                .flex_grow(1.0)
                .px(9.0)
                .py(5.0)
                .rounded(7.0)
                .font_size(13.0)
                .aria_label("New folder name")
                .bind_text(move || name_sig.get())
                .bind_bg(move || theme.get().surface_elevated)
                .bind_text_color(move || theme.get().text)
                .bind_border(1.0, move || theme.get().border_subtle)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_text_change(move |txt| name_sig.set(txt.to_owned()))
                .on_submit(move |_| {
                    let _ = st_submit.create_new_folder();
                }),
        )
        .child(button(
            theme,
            "Create",
            ButtonVariant::Primary,
            ButtonSize::Sm,
            move || {
                let _ = st_create.create_new_folder();
            },
        ))
        .child(button(
            theme,
            "Cancel",
            ButtonVariant::Ghost,
            ButtonSize::Sm,
            move || {
                st_cancel.new_folder_open.set(false);
                st_cancel.new_folder_name.set(String::new());
            },
        ))
}

fn build_error_bar(theme: Theme, state: &FileDialogState) -> View {
    let err_sig = state.error_message;
    row()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .rounded(9.0)
        .align_center()
        .visible_when(move || err_sig.get().is_some())
        .bind_bg(move || {
            let t = theme.get();
            t.danger.mix_oklab(t.surface_elevated, 0.84)
        })
        .bind_border(1.0, move || theme.get().danger)
        .child(
            text("⚠")
                .font_size(13.0)
                .font_weight(700)
                .bind_text_color(move || theme.get().danger),
        )
        .child(
            text_reactive(move || err_sig.get().unwrap_or_default())
                .flex_grow(1.0)
                .font_size(12.0)
                .bind_text_color(move || theme.get().text),
        )
}

fn build_body(
    theme: Theme,
    state: &FileDialogState,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let sidebar = build_places_sidebar(theme, state);
    let file_pane = build_file_list_pane(theme, state, on_confirm);

    row()
        .w_full()
        .h(268.0)
        .gap(10.0)
        .child(sidebar)
        .child(file_pane)
}

fn build_places_sidebar(theme: Theme, state: &FileDialogState) -> View {
    let mut sidebar = col()
        .w(156.0)
        .h_full()
        .p(8.0)
        .gap(3.0)
        .rounded(11.0)
        .container_query(|avail_w, s| {
            s.display = if avail_w < 560.0 {
                DisplayMode::None
            } else {
                DisplayMode::FlexColumn
            };
        })
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            text("Places")
                .font_size(11.0)
                .font_weight(700)
                .px(8.0)
                .py(3.0)
                .bind_text_color(move || theme.get().text_muted),
        );

    let places_sig = state.quick_places;
    let cur_dir = state.current_dir;

    for slot in 0..MAX_QUICK_PLACES {
        let st_click = state.clone();
        sidebar = sidebar.child(
            row()
                .w_full()
                .px(8.0)
                .py(6.0)
                .rounded(7.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .visible_when(move || slot < places_sig.get().len())
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .bind_bg(move || {
                    let t = theme.get();
                    let active = places_sig
                        .get()
                        .get(slot)
                        .is_some_and(|p| p.path == cur_dir.get());
                    if active {
                        t.accent.mix_oklab(t.surface_elevated, 0.78)
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || {
                    if let Some(place) = places_sig.get_untracked().get(slot) {
                        st_click.navigate_to_async(place.path.clone());
                    }
                })
                .child(
                    text_reactive(move || {
                        places_sig
                            .get()
                            .get(slot)
                            .map_or_else(String::new, |p| p.label.clone())
                    })
                    .font_size(12.5)
                    .font_weight(550)
                    .text_wrap(TextWrap::NoWrap)
                    .bind_text_color(move || {
                        let t = theme.get();
                        let active = places_sig
                            .get()
                            .get(slot)
                            .is_some_and(|p| p.path == cur_dir.get());
                        if active {
                            if t.scheme == ColorScheme::Light {
                                t.accent
                            } else {
                                t.text
                            }
                        } else {
                            t.text
                        }
                    }),
                ),
        );
    }

    sidebar
}

fn build_file_list_pane(
    theme: Theme,
    state: &FileDialogState,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let sort_header = build_sort_header(theme, state);
    let count_sig = state.filtered_count;
    let rev_sig = state.list_revision;
    let st_rows = state.clone();

    let vlist = virtual_list(count_sig.get_untracked(), 34.0, false, move |idx| {
        build_entry_row(theme, &st_rows, idx, Rc::clone(&on_confirm))
    })
    .w_full()
    .flex_grow(1.0)
    .px(4.0)
    .py(4.0)
    .visible_when(move || count_sig.get() > 0)
    .bind_virtual_count(count_sig.read_only())
    .bind_virtual_rebuild(rev_sig);

    let loading_sig = state.is_loading;
    let empty_state = row()
        .w_full()
        .flex_grow(1.0)
        .align_center()
        .justify_center()
        .visible_when(move || count_sig.get() == 0)
        .child(
            text_reactive(move || {
                if loading_sig.get() {
                    String::from("Loading folder…")
                } else {
                    String::from("No matching items in this folder")
                }
            })
            .font_size(13.0)
            .bind_text_color(move || theme.get().text_muted),
        );

    col()
        .flex_grow(1.0)
        .h_full()
        .rounded(11.0)
        .clip()
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(sort_header)
        .child(vlist)
        .child(empty_state)
}

fn build_sort_header(theme: Theme, state: &FileDialogState) -> View {
    let cfg_sig = state.config;
    let make_col = |label: &'static str, key: FileSortKey, width: Option<f32>, align_end: bool| {
        let st = state.clone();
        let sk = state.sort_key;
        let so = state.sort_order;
        let mut cell = row()
            .px(4.0)
            .py(5.0)
            .rounded(6.0)
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .aria_label(format!("Sort by {label}"))
            .bind_hover_bg(move || theme.get().surface_hover)
            .on_click(move || st.set_sort(key))
            .child(
                text_reactive(move || {
                    if sk.get() == key {
                        let arrow = match so.get() {
                            SortOrder::Asc => "▴",
                            SortOrder::Desc => "▾",
                        };
                        format!("{label} {arrow}")
                    } else {
                        label.to_owned()
                    }
                })
                .font_size(11.0)
                .font_weight(700)
                .text_wrap(TextWrap::NoWrap)
                .bind_text_color(move || {
                    let t = theme.get();
                    if sk.get() == key {
                        t.text
                    } else {
                        t.text_muted
                    }
                }),
            );
        if align_end {
            cell = cell.justify(Justify::End);
        }
        if let Some(w) = width {
            cell = cell.w(w);
        } else {
            cell = cell.flex_grow(1.0);
        }
        cell
    };

    row()
        .w_full()
        .px(12.0)
        .py(3.0)
        .gap(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            row()
                .w(16.0)
                .h(16.0)
                .visible_when(move || cfg_sig.get().mode.allows_multiple()),
        )
        .child(make_col("Type", FileSortKey::Kind, Some(52.0), false))
        .child(make_col("Name", FileSortKey::Name, None, false))
        .child(
            make_col("Size", FileSortKey::Size, Some(72.0), true).container_query(|avail_w, s| {
                s.display = if avail_w < 280.0 {
                    DisplayMode::None
                } else {
                    DisplayMode::FlexRow
                };
            }),
        )
        .child(
            make_col("Modified", FileSortKey::Modified, Some(84.0), true).container_query(
                |avail_w, s| {
                    s.display = if avail_w < 360.0 {
                        DisplayMode::None
                    } else {
                        DisplayMode::FlexRow
                    };
                },
            ),
        )
}

fn build_entry_row(
    theme: Theme,
    state: &FileDialogState,
    index: usize,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let Some(entry) = state
        .filtered_entries
        .with_untracked(|v| v.get(index).cloned())
    else {
        return row().h(32.0);
    };

    let mode = state.config.get_untracked().mode;
    let is_multi = mode.allows_multiple();
    let selectable = state.is_selectable(&entry);
    let is_dir = entry.is_dir;
    let path_sel = entry.path.clone();
    let path_bg = entry.path.clone();
    let path_border = entry.path.clone();
    let path_chk_bg = entry.path.clone();
    let path_chk_txt = entry.path.clone();
    let path_open = entry.path.clone();
    let badge_text = entry.kind_badge();
    let size_text = entry.formatted_size();
    let date_text = entry.formatted_date();
    let name_text = entry.name.clone();
    let aria_name = if is_dir {
        format!("Folder {}", entry.name)
    } else {
        format!("File {}", entry.name)
    };

    let sel_sig = state.selected;
    let st_click = state.clone();
    let st_key = state.clone();
    let st_open = state.clone();
    let cb_click = Rc::clone(&on_confirm);
    let cb_key = on_confirm;

    let mut row_view = row()
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .rounded(8.0)
        .align_center()
        .cursor(CursorShape::Pointer)
        .role(Role::ListItem)
        .aria_label(aria_name)
        .bind_hover_bg(move || {
            let t = theme.get();
            if sel_sig.get().iter().any(|p| p == &path_sel) {
                let mix = if t.scheme == ColorScheme::Light {
                    0.82
                } else {
                    0.70
                };
                t.accent.mix_oklab(t.surface_hover, mix)
            } else {
                t.surface_hover
            }
        })
        .bind_active_bg(move || theme.get().surface_active)
        .bind_bg(move || {
            let t = theme.get();
            if sel_sig.get().iter().any(|p| p == &path_bg) {
                let mix = if t.scheme == ColorScheme::Light {
                    0.86
                } else {
                    0.78
                };
                t.accent.mix_oklab(t.surface_elevated, mix)
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_border(1.0, move || {
            let t = theme.get();
            if sel_sig.get().iter().any(|p| p == &path_border) {
                t.accent.with_alpha(0.55)
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || {
            if let Some(res) = st_click.handle_row_click_async(index) {
                cb_click(res);
            }
        })
        .on_key(move |key, _| match key {
            Key::Backspace => {
                st_key.go_up_async();
                true
            }
            Key::Space => {
                if let Some(ent) = st_key
                    .filtered_entries
                    .with_untracked(|v| v.get(index).cloned())
                {
                    st_key.toggle_path_selection(&ent);
                }
                true
            }
            Key::Enter => {
                if let Some(ent) = st_key
                    .filtered_entries
                    .with_untracked(|v| v.get(index).cloned())
                {
                    if ent.is_dir {
                        st_key.navigate_to_async(ent.path);
                    } else {
                        st_key.toggle_path_selection(&ent);
                        if let Some(res) = st_key.try_confirm() {
                            cb_key(res);
                        }
                    }
                }
                true
            }
            _ => false,
        });

    // Multi-select checkbox column.
    if is_multi {
        if selectable {
            row_view = row_view.child(
                row()
                    .w(16.0)
                    .h(16.0)
                    .rounded(4.0)
                    .align_center()
                    .justify_center()
                    .bind_bg(move || {
                        let t = theme.get();
                        if sel_sig.get().iter().any(|p| p == &path_chk_bg) {
                            t.accent
                        } else {
                            t.surface_elevated
                        }
                    })
                    .bind_border(1.0, move || theme.get().border)
                    .child(
                        text_reactive(move || {
                            if sel_sig.get().iter().any(|p| p == &path_chk_txt) {
                                String::from("✓")
                            } else {
                                String::new()
                            }
                        })
                        .font_size(10.5)
                        .font_weight(700)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().accent_fg),
                    ),
            );
        } else {
            row_view = row_view.child(row().w(16.0).h(16.0));
        }
    }

    // Type badge (`DIR`, `RS`, `PNG`, `FILE`).
    row_view = row_view
        .child(
            row()
                .w(52.0)
                .py(2.0)
                .rounded(5.0)
                .align_center()
                .justify_center()
                .bind_bg(move || {
                    let t = theme.get();
                    if is_dir {
                        t.accent.mix_oklab(t.surface_elevated, 0.72)
                    } else {
                        t.surface_elevated
                    }
                })
                .bind_border(1.0, move || {
                    let t = theme.get();
                    if is_dir {
                        t.accent.with_alpha(0.45)
                    } else {
                        t.border_subtle
                    }
                })
                .child(
                    text(badge_text)
                        .font_size(9.5)
                        .font_weight(700)
                        .font_family("monospace")
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            if is_dir { t.accent } else { t.text_muted }
                        }),
                ),
        )
        .child(
            row().flex_grow(1.0).clip().align_center().child(
                text(name_text)
                    .font_size(13.0)
                    .font_weight(if is_dir { 650 } else { 450 })
                    .text_wrap(TextWrap::NoWrap)
                    .bind_text_color(move || theme.get().text),
            ),
        );

    // Explicit "Open ▸" button on folders when folders are also selectable (so selecting a folder
    // and entering a subfolder never conflict!).
    if is_dir && mode.allows_folders() {
        row_view = row_view.child(
            row()
                .px(7.0)
                .py(3.0)
                .rounded(6.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Open folder {}", entry.name))
                .bind_bg(move || theme.get().surface_elevated)
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .bind_border(1.0, move || theme.get().border_subtle)
                .on_click(move || st_open.navigate_to_async(path_open.clone()))
                .child(
                    text("Open ▸")
                        .font_size(11.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted),
                ),
        );
    }

    row().w_full().py(1.0).child(
        row_view
            .child(
                row()
                    .w(72.0)
                    .justify(Justify::End)
                    .container_query(|avail_w, s| {
                        s.display = if avail_w < 280.0 {
                            DisplayMode::None
                        } else {
                            DisplayMode::FlexRow
                        };
                    })
                    .child(
                        text(size_text)
                            .font_size(11.5)
                            .font_family("monospace")
                            .text_wrap(TextWrap::NoWrap)
                            .bind_text_color(move || theme.get().text_muted),
                    ),
            )
            .child(
                row()
                    .w(84.0)
                    .justify(Justify::End)
                    .container_query(|avail_w, s| {
                        s.display = if avail_w < 360.0 {
                            DisplayMode::None
                        } else {
                            DisplayMode::FlexRow
                        };
                    })
                    .child(
                        text(date_text)
                            .font_size(11.5)
                            .font_family("monospace")
                            .text_wrap(TextWrap::NoWrap)
                            .bind_text_color(move || theme.get().text_muted),
                    ),
            ),
    )
}

fn build_save_bar(
    theme: Theme,
    state: &FileDialogState,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let cfg_sig = state.config;
    let fname_sig = state.save_filename;
    let st_warn = state.clone();
    let st_submit = state.clone();

    col()
        .w_full()
        .gap(5.0)
        .visible_when(move || cfg_sig.get().mode.is_save())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .align_center()
                .child(
                    text("File name:")
                        .font_size(12.5)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    text_input("output.txt")
                        .flex_grow(1.0)
                        .px(10.0)
                        .py(6.0)
                        .rounded(8.0)
                        .font_size(13.0)
                        .aria_label("Save file name")
                        .bind_text(move || fname_sig.get())
                        .bind_bg(move || theme.get().surface)
                        .bind_text_color(move || theme.get().text)
                        .bind_border(1.0, move || theme.get().border_subtle)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_text_change(move |txt| fname_sig.set(txt.to_owned()))
                        .on_submit(move |_| {
                            if let Some(res) = st_submit.try_confirm() {
                                on_confirm(res);
                            }
                        }),
                ),
        )
        .child(
            text("⚠ A file with this name already exists and will be overwritten.")
                .font_size(11.5)
                .visible_when(move || {
                    cfg_sig.get().mode.is_save()
                        && st_warn.resolved_save_path().is_some_and(|p| p.is_file())
                })
                .bind_text_color(move || theme.get().warning),
        )
}

fn build_filter_bar(theme: Theme, state: &FileDialogState) -> View {
    let cfg_sig = state.config;
    let active_idx = state.active_filter_idx;
    let st_all = state.clone();
    let st_clr = state.clone();

    let mut pills = row()
        .flex_grow(1.0)
        .gap(6.0)
        .flex_wrap()
        .align_center()
        .child(
            text("Filter:")
                .font_size(12.0)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .bind_text_color(move || theme.get().text_muted),
        );

    for slot in 0..MAX_FILTER_PRESETS {
        let st_click = state.clone();
        pills = pills.child(
            row()
                .px(9.0)
                .py(4.0)
                .rounded(999.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .visible_when(move || slot < cfg_sig.get().resolved_filters().len())
                .bind_hover_bg(move || {
                    let t = theme.get();
                    if active_idx.get() == slot {
                        t.accent_hover
                    } else {
                        t.surface_hover
                    }
                })
                .bind_active_bg(move || theme.get().surface_active)
                .bind_bg(move || {
                    let t = theme.get();
                    if active_idx.get() == slot {
                        t.accent
                    } else {
                        t.surface
                    }
                })
                .bind_border(1.0, move || {
                    let t = theme.get();
                    if active_idx.get() == slot {
                        t.accent
                    } else {
                        t.border_subtle
                    }
                })
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || st_click.set_filter_index(slot))
                .child(
                    text_reactive(move || {
                        cfg_sig
                            .get()
                            .resolved_filters()
                            .get(slot)
                            .map_or_else(String::new, FileFilter::display_label)
                    })
                    .font_size(11.5)
                    .font_weight(600)
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if active_idx.get() == slot {
                            t.accent_fg
                        } else {
                            t.text
                        }
                    }),
                ),
        );
    }

    row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .align_center()
        .justify_between()
        .child(pills)
        .child(
            row()
                .gap(6.0)
                .align_center()
                .visible_when(move || cfg_sig.get().mode.allows_multiple())
                .child(button(
                    theme,
                    "Select All",
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    move || st_all.select_all_visible(),
                ))
                .child(button(
                    theme,
                    "Clear",
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    move || st_clr.clear_selection(),
                )),
        )
}

fn build_footer(
    theme: Theme,
    state: &FileDialogState,
    on_cancel: Rc<dyn Fn()>,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let cfg_sig = state.config;
    let sel_sig = state.selected;
    let cur_dir = state.current_dir;
    let st_can = state.clone();
    let st_confirm = state.clone();
    let st_summary = state.clone();

    row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .align_center()
        .justify_between()
        .child(
            text_reactive(move || {
                let mode = cfg_sig.get().mode;
                if mode.is_save() {
                    return st_summary.resolved_save_path().map_or_else(
                        || String::from("Enter a file name to save"),
                        |p| format!("Save to: {}", p.display()),
                    );
                }
                let sel = sel_sig.get();
                if sel.is_empty() {
                    if mode == FileSelectionMode::SingleFolder {
                        let name = cur_dir.get().file_name().map_or_else(
                            || String::from("/"),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        format!("Will select current folder: {name}")
                    } else {
                        String::from("No items selected")
                    }
                } else if sel.len() == 1 {
                    let name = sel[0].file_name().map_or_else(
                        || sel[0].display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    format!("Selected: {name}")
                } else {
                    let preview: Vec<String> = sel
                        .iter()
                        .take(3)
                        .map(|p| {
                            p.file_name().map_or_else(
                                || p.display().to_string(),
                                |n| n.to_string_lossy().into_owned(),
                            )
                        })
                        .collect();
                    let suffix = if sel.len() > 3 { ", …" } else { "" };
                    format!("{} selected: {}{suffix}", sel.len(), preview.join(", "))
                }
            })
            .flex_grow(1.0)
            .font_size(12.0)
            .bind_text_color(move || theme.get().text_muted),
        )
        .child(
            row()
                .gap(8.0)
                .align_center()
                .child(button(
                    theme,
                    "Cancel",
                    ButtonVariant::Secondary,
                    ButtonSize::Md,
                    move || on_cancel(),
                ))
                .child(
                    row()
                        .px(14.0)
                        .py(8.0)
                        .rounded(theme.get_untracked().radius_md)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Confirm file selection")
                        .bind_opacity(move || if st_can.can_confirm() { 1.0 } else { 0.45 })
                        .bind_bg(move || theme.get().accent)
                        .bind_hover_bg(move || theme.get().accent_hover)
                        .bind_active_bg(move || theme.get().accent.mix_oklab(Color::BLACK, 0.16))
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || {
                            if let Some(res) = st_confirm.try_confirm() {
                                on_confirm(res);
                            }
                        })
                        .child(
                            text_reactive(move || {
                                let cfg = cfg_sig.get();
                                let base = cfg.resolved_confirm_label().to_owned();
                                let count = sel_sig.get().len();
                                if cfg.mode.allows_multiple() && count > 0 {
                                    format!("{base} ({count})")
                                } else {
                                    base
                                }
                            })
                            .font_size(13.0)
                            .font_weight(600)
                            .text_wrap(TextWrap::NoWrap)
                            .bind_text_color(move || theme.get().accent_fg),
                        ),
                ),
        )
}
