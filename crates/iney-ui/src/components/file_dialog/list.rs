//! Modern IDE body pane for [`super::file_dialog`]: icon-annotated Places sidebar,
//! clean sortable column header, and `O(visible)` virtualized directory entry rows.

use std::rc::Rc;

use iney_core::{
    DisplayMode, Justify, Overflow, Role, View, col, row, text, text_reactive, virtual_list,
};
use iney_math::{Color, Edges};
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_text::TextWrap;

use super::model::{FileDialogResult, FileEntry, FileSortKey, SortOrder};
use super::state::FileDialogState;
use crate::icons::{Icon, icon_colored, icon_reactive};
use crate::theme::Theme;

const MAX_QUICK_PLACES: usize = 9;

fn place_icon(label: &str) -> Icon {
    match label {
        "Workspace" => Icon::FolderOpen,
        "Home" => Icon::Home,
        "Downloads" => Icon::Download,
        "Pictures" => Icon::Image,
        "Root /" => Icon::HardDrive,
        _ => Icon::Folder,
    }
}

fn entry_icon(entry: &FileEntry) -> Icon {
    if entry.is_dir {
        return Icon::Folder;
    }
    match entry
        .extension
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("rs") => Icon::FileRust,
        Some("iney") => Icon::FileDiamond,
        Some("json" | "jsonc") => Icon::FileBraces,
        Some("toml" | "yaml" | "yml" | "ini" | "cfg") => Icon::FileSliders,
        Some("png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp") => Icon::Image,
        Some(
            "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cc" | "cpp" | "h" | "hpp" | "go" | "java"
            | "kt" | "swift" | "sh" | "bash" | "zsh" | "md" | "html" | "css" | "sql" | "xml"
            | "dsl",
        ) => Icon::FileCode,
        _ => Icon::File,
    }
}

pub(super) fn build_body(
    theme: Theme,
    state: &FileDialogState,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let sidebar = build_places_sidebar(theme, state);
    let file_pane = build_file_list_pane(theme, state, on_confirm);

    row()
        .w_full()
        .flex_grow(1.0)
        .h_full()
        .min_h(100.0)
        .max_h(340.0)
        .gap(10.0)
        .child(sidebar)
        .child(file_pane)
}

fn build_places_sidebar(theme: Theme, state: &FileDialogState) -> View {
    let mut sidebar = col()
        .w(162.0)
        .h_full()
        .overflow(Overflow::ScrollY)
        .p(6.0)
        .gap(2.0)
        .rounded(10.0)
        .container_query(|avail_w, s| {
            s.display = if avail_w < 560.0 {
                DisplayMode::None
            } else {
                DisplayMode::FlexColumn
            };
        })
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            text("PLACES")
                .font_size(10.5)
                .font_weight(650)
                .padding(Edges::new(4.0, 8.0, 5.0, 8.0))
                .trim_text_box()
                .bind_text_color(move || theme.get().text_muted.with_alpha(0.75)),
        );

    let places_sig = state.quick_places;
    let cur_dir = state.current_dir;

    for slot in 0..MAX_QUICK_PLACES {
        let st_click = state.clone();
        sidebar = sidebar.child(
            row()
                .w_full()
                .h(30.0)
                .padding(Edges::new(0.0, 8.0, 0.0, 4.0))
                .gap(7.0)
                .rounded(6.0)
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
                        t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                            0.14
                        } else {
                            0.11
                        })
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
                .child(row().w(2.0).h(14.0).rounded(1.0).bind_bg(move || {
                    let t = theme.get();
                    let active = places_sig
                        .get()
                        .get(slot)
                        .is_some_and(|p| p.path == cur_dir.get());
                    if active { t.accent } else { Color::TRANSPARENT }
                }))
                .child(icon_reactive(
                    14.5,
                    move || {
                        places_sig
                            .get()
                            .get(slot)
                            .map_or(Icon::Folder, |p| place_icon(&p.label))
                    },
                    move || {
                        let t = theme.get();
                        let active = places_sig
                            .get()
                            .get(slot)
                            .is_some_and(|p| p.path == cur_dir.get());
                        if active { t.accent } else { t.text_muted }
                    },
                ))
                .child(
                    row()
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .align_center()
                        .clip()
                        .child(
                            text_reactive(move || {
                                places_sig
                                    .get()
                                    .get(slot)
                                    .map_or_else(String::new, |p| p.label.clone())
                            })
                            .flex_grow(1.0)
                            .min_w(0.0)
                            .font_size(12.5)
                            .font_weight(520)
                            .text_wrap(TextWrap::Ellipsis)
                            .trim_text_box()
                            .bind_text_color(move || {
                                let t = theme.get();
                                let active = places_sig
                                    .get()
                                    .get(slot)
                                    .is_some_and(|p| p.path == cur_dir.get());
                                if active {
                                    t.text
                                } else {
                                    t.text.mix_oklab(t.text_muted, 0.14)
                                }
                            }),
                        ),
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
    let st_pane_key = state.clone();
    let emit_pane = Rc::clone(&on_confirm);

    let vlist = virtual_list(count_sig.get_untracked(), 32.0, false, move |idx| {
        build_entry_row(theme, &st_rows, idx, Rc::clone(&on_confirm))
    })
    .w_full()
    .flex_grow(1.0)
    .padding(Edges::new(4.0, 6.0, 6.0, 6.0))
    .gap(1.0)
    .visible_when(move || count_sig.get() > 0)
    .bind_virtual_count(count_sig.read_only())
    .bind_virtual_rebuild(rev_sig)
    .bind_virtual_scroll_to(state.scroll_to_index);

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
            .font_size(12.5)
            .trim_text_box()
            .bind_text_color(move || theme.get().text_muted),
        );

    col()
        .flex_grow(1.0)
        .min_w(0.0)
        .h_full()
        .rounded(10.0)
        .clip()
        .focus_handle(state.list_focus)
        .autofocus(true)
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().border_subtle)
        .on_key(move |key, mods| {
            if mods.ctrl || mods.alt {
                return false;
            }
            match key {
                Key::ArrowDown => st_pane_key.move_focus_by(1),
                Key::ArrowUp => st_pane_key.move_focus_by(-1),
                Key::PageDown => st_pane_key.move_focus_by(8),
                Key::PageUp => st_pane_key.move_focus_by(-8),
                Key::Home => st_pane_key.move_focus_to(0),
                Key::End => {
                    let count = st_pane_key.filtered_count.get_untracked();
                    count > 0 && st_pane_key.move_focus_to(count - 1)
                }
                Key::Space => st_pane_key.toggle_focused_selection(),
                Key::Enter => {
                    if let Some(res) = st_pane_key.activate_or_confirm_async() {
                        emit_pane(res);
                    }
                    true
                }
                Key::Backspace => {
                    st_pane_key.go_up_async();
                    true
                }
                _ => false,
            }
        })
        .child(sort_header)
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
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
            .h(22.0)
            .px(4.0)
            .rounded(5.0)
            .align_center()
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
                .font_size(10.5)
                .font_weight(650)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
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
            cell = cell.flex_grow(1.0).min_w(0.0);
        }
        cell
    };

    row()
        .w_full()
        .h(30.0)
        .padding(Edges::new(0.0, 12.0, 0.0, 12.0))
        .gap(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated.with_alpha(0.55))
        .child(
            row()
                .w(15.0)
                .h(15.0)
                .visible_when(move || cfg_sig.get().mode.allows_multiple()),
        )
        .child(row().w(15.0).h(15.0))
        .child(make_col("Name", FileSortKey::Name, None, false).padding(Edges::ZERO))
        .child(make_col("Type", FileSortKey::Kind, Some(44.0), true))
        .child(
            make_col("Size", FileSortKey::Size, Some(68.0), true).container_query(|avail_w, s| {
                s.display = if avail_w < 280.0 {
                    DisplayMode::None
                } else {
                    DisplayMode::FlexRow
                };
            }),
        )
        .child(
            make_col("Modified", FileSortKey::Modified, Some(80.0), true).container_query(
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

#[allow(clippy::too_many_lines)]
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
    let path_ico = entry.path.clone();
    let path_txt = entry.path.clone();
    let path_chk_bg = entry.path.clone();
    let path_chk_border = entry.path.clone();
    let path_chk_ico = entry.path.clone();
    let ico_kind = entry_icon(&entry);
    let type_tag = if is_dir {
        String::new()
    } else {
        entry.kind_badge()
    };
    let size_text = if is_dir {
        String::from("—")
    } else {
        entry.formatted_size()
    };
    let date_text = entry.formatted_date();
    let name_text = entry.name.clone();
    let aria_name = if is_dir {
        format!("Folder {}", entry.name)
    } else {
        format!("File {}", entry.name)
    };

    let sel_sig = state.selected;
    let focused_sig = state.focused_index;
    let kb_nav_sig = state.keyboard_nav_active;
    let st_click = state.clone();
    let st_key = state.clone();
    let cb_click = Rc::clone(&on_confirm);
    let cb_key = on_confirm;

    let mut row_view = row()
        .w_full()
        .h(32.0)
        .px(6.0)
        .gap(8.0)
        .rounded(6.0)
        .align_center()
        .cursor(CursorShape::Pointer)
        .role(Role::ListItem)
        .aria_label(aria_name)
        .clip()
        .bind_hover_bg(move || {
            let t = theme.get();
            if sel_sig.get().iter().any(|p| p == &path_sel) {
                t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.20
                } else {
                    0.16
                })
            } else {
                t.surface_hover
            }
        })
        .bind_active_bg(move || theme.get().surface_active)
        .bind_bg(move || {
            let t = theme.get();
            let is_sel = sel_sig.get().iter().any(|p| p == &path_bg);
            let is_kb_focused = kb_nav_sig.get() && focused_sig.get() == Some(index);
            if is_sel && is_kb_focused {
                t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.22
                } else {
                    0.18
                })
            } else if is_sel {
                t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.14
                } else {
                    0.11
                })
            } else if is_kb_focused {
                t.surface_hover
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_border(1.0, move || {
            let t = theme.get();
            if kb_nav_sig.get() && focused_sig.get() == Some(index) {
                t.accent.with_alpha(0.75)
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
        .on_key(move |key, mods| {
            if mods.ctrl || mods.alt {
                return false;
            }
            match key {
                Key::ArrowDown => st_key.move_focus_by(1),
                Key::ArrowUp => st_key.move_focus_by(-1),
                Key::PageDown => st_key.move_focus_by(8),
                Key::PageUp => st_key.move_focus_by(-8),
                Key::Home => st_key.move_focus_to(0),
                Key::End => {
                    let count = st_key.filtered_count.get_untracked();
                    count > 0 && st_key.move_focus_to(count - 1)
                }
                Key::Backspace => {
                    st_key.go_up_async();
                    true
                }
                Key::Space => {
                    st_key.focused_index.set(Some(index));
                    st_key.toggle_focused_selection()
                }
                Key::Enter => {
                    if let Some(res) = st_key.activate_or_confirm_async() {
                        cb_key(res);
                    }
                    true
                }
                _ => false,
            }
        });

    // Multi-select checkbox column using crisp vector Check icon.
    if is_multi {
        if selectable {
            row_view = row_view.child(
                row()
                    .w(15.0)
                    .h(15.0)
                    .rounded(4.0)
                    .align_center()
                    .justify_center()
                    .bind_bg(move || {
                        let t = theme.get();
                        if sel_sig.get().iter().any(|p| p == &path_chk_bg) {
                            t.accent
                        } else {
                            Color::TRANSPARENT
                        }
                    })
                    .bind_border(1.0, move || {
                        let t = theme.get();
                        if sel_sig.get().iter().any(|p| p == &path_chk_border) {
                            t.accent
                        } else {
                            t.border
                        }
                    })
                    .child(icon_colored(Icon::Check, 10.5, move || {
                        let t = theme.get();
                        if sel_sig.get().iter().any(|p| p == &path_chk_ico) {
                            t.accent_fg
                        } else {
                            Color::TRANSPARENT
                        }
                    })),
            );
        } else {
            row_view = row_view.child(row().w(15.0).h(15.0));
        }
    }

    // Semantic pure-vector file/folder icon + ellipsized name + subtle monospace metadata.
    row_view
        .child(icon_colored(ico_kind, 15.0, move || {
            let t = theme.get();
            if sel_sig.get().iter().any(|p| p == &path_ico) {
                t.accent
            } else if is_dir {
                t.text_muted
            } else {
                t.accent.mix_oklab(t.text_muted, 0.35)
            }
        }))
        .child(
            row()
                .flex_grow(1.0)
                .min_w(0.0)
                .h_full()
                .align_center()
                .clip()
                .child(
                    text(name_text)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .font_size(13.0)
                        .font_weight(if is_dir { 580 } else { 450 })
                        .text_wrap(TextWrap::Ellipsis)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            if is_dir || sel_sig.get().iter().any(|p| p == &path_txt) {
                                t.text
                            } else {
                                t.text.mix_oklab(t.text_muted, 0.14)
                            }
                        }),
                ),
        )
        .child(
            row().w(44.0).justify(Justify::End).child(
                text(type_tag)
                    .font_size(10.5)
                    .font_family("monospace")
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text_muted.with_alpha(0.68)),
            ),
        )
        .child(
            row()
                .w(68.0)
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
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted.with_alpha(0.78)),
                ),
        )
        .child(
            row()
                .w(80.0)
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
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted.with_alpha(0.72)),
                ),
        )
}
