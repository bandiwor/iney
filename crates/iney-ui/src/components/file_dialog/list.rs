//! Body pane for [`super::file_dialog`]: quick-access Places sidebar, sortable column header,
//! and `O(visible)` virtualized directory entry rows.

use std::rc::Rc;

use iney_core::{
    DisplayMode, Justify, Overflow, Role, View, col, row, text, text_reactive, virtual_list,
};
use iney_math::Color;
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_text::TextWrap;

use super::model::{FileDialogResult, FileSelectionMode, FileSortKey, SortOrder};
use super::state::FileDialogState;
use crate::theme::Theme;

const MAX_QUICK_PLACES: usize = 9;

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
        .min_h(84.0)
        .max_h(280.0)
        .gap(10.0)
        .child(sidebar)
        .child(file_pane)
}

fn build_places_sidebar(theme: Theme, state: &FileDialogState) -> View {
    let mut sidebar = col()
        .w(156.0)
        .h_full()
        .overflow(Overflow::ScrollY)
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
                        let cur_mode = st_key.config.get_untracked().mode;
                        let already_selected = st_key
                            .selected
                            .with_untracked(|s| s.iter().any(|p| p == &ent.path));
                        if cur_mode == FileSelectionMode::SaveFile || !already_selected {
                            st_key.toggle_path_selection(&ent);
                        }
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
