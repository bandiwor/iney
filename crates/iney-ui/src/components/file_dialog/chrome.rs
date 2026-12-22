//! Modern IDE top toolbar for [`super::file_dialog`]: segmented navigation cluster,
//! integrated clickable breadcrumb track, collapsible inline search (`Ctrl+F`), accent-tinted
//! hidden-files icon toggle (`Ctrl+H`), inline new-folder bar, and error banner.

use std::rc::Rc;

use iney_core::{DisplayMode, Role, View, row, text_input, text_reactive};
use iney_math::Color;
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_text::TextWrap;

use super::model::FileDialogResult;
use super::state::FileDialogState;
use crate::components::buttons::{ButtonSize, ButtonVariant, button};
use crate::components::overlays::{TooltipConfig, with_tooltip_config};
use crate::icons::{Icon, icon_colored, icon_muted, icon_reactive};
use crate::theme::Theme;

const MAX_BREADCRUMBS: usize = 5;

fn toolbar_icon_btn(
    theme: Theme,
    kind: Icon,
    aria: &'static str,
    tooltip: &'static str,
    shortcut: Option<&'static str>,
    on_click: impl Fn() + 'static,
) -> View {
    let btn = row()
        .w(26.0)
        .h(26.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(aria)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .child(icon_muted(theme, kind, 14.0));

    let mut cfg = TooltipConfig::new().bottom();
    if let Some(sc) = shortcut {
        cfg = cfg.shortcut(sc);
    }
    with_tooltip_config(theme, btn, tooltip, cfg)
}

/// Unified single-row modern IDE top toolbar combining navigation history, clickable breadcrumbs,
/// collapsible inline search (`Ctrl+F`), hidden-files icon toggle (`Ctrl+H`), and New Folder.
#[allow(clippy::too_many_lines)]
pub(super) fn build_top_bar(
    theme: Theme,
    state: &FileDialogState,
    on_confirm: Rc<dyn Fn(FileDialogResult)>,
) -> View {
    let st_back = state.clone();
    let st_fwd = state.clone();
    let st_up = state.clone();
    let st_ref = state.clone();
    let st_search_open = state.clone();
    let st_search_close = state.clone();
    let st_search_key = state.clone();
    let st_search_submit = state.clone();
    let st_hid = state.clone();
    let st_new = state.clone();

    let back_len = state.history_back_len;
    let fwd_len = state.history_fwd_len;
    let cfg_sig = state.config;
    let show_hidden = state.show_hidden;
    let search_open = state.search_open;
    let search_q = state.search_query;

    // 1. Left segmented navigation cluster (`←  →  ↑  ↻`).
    let nav_cluster = row()
        .h(32.0)
        .px(3.0)
        .gap(2.0)
        .rounded(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            toolbar_icon_btn(
                theme,
                Icon::ArrowLeft,
                "Back folder",
                "Back",
                None,
                move || st_back.go_back_async(),
            )
            .bind_disabled(move || back_len.get() == 0)
            .bind_opacity(move || if back_len.get() == 0 { 0.36 } else { 1.0 }),
        )
        .child(
            toolbar_icon_btn(
                theme,
                Icon::ArrowRight,
                "Forward folder",
                "Forward",
                None,
                move || st_fwd.go_forward_async(),
            )
            .bind_disabled(move || fwd_len.get() == 0)
            .bind_opacity(move || if fwd_len.get() == 0 { 0.36 } else { 1.0 }),
        )
        .child(toolbar_icon_btn(
            theme,
            Icon::ArrowUp,
            "Parent folder",
            "Parent folder",
            Some("Backspace"),
            move || st_up.go_up_async(),
        ))
        .child(toolbar_icon_btn(
            theme,
            Icon::Refresh,
            "Refresh folder",
            "Refresh",
            None,
            move || st_ref.reload_current_dir_async(),
        ));

    // 2. Center integrated clickable breadcrumb path track.
    let mut breadcrumb_track = row()
        .flex_grow(1.0)
        .min_w(120.0)
        .h(32.0)
        .px(8.0)
        .gap(2.0)
        .rounded(8.0)
        .align_center()
        .clip()
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().border_subtle);

    for slot in 0..MAX_BREADCRUMBS {
        let st_vis = state.clone();
        let st_lbl = state.clone();
        let st_click = state.clone();
        let st_sep = state.clone();
        let st_bold = state.clone();

        breadcrumb_track = breadcrumb_track
            .child(
                row()
                    .h(24.0)
                    .px(6.0)
                    .rounded(5.0)
                    .align_center()
                    .justify_center()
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
                        .font_weight(580)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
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
                row()
                    .h(24.0)
                    .align_center()
                    .justify_center()
                    .visible_when(move || slot + 1 < st_sep.breadcrumb_segments().len())
                    .child(icon_colored(Icon::ChevronRight, 11.0, move || {
                        theme.get().text_muted.with_alpha(0.55)
                    })),
            );
    }

    // 3. Expanded inline search input (opens on Search button click or `Ctrl+F`).
    let expanded_search = row()
        .w(212.0)
        .h(32.0)
        .px(8.0)
        .gap(6.0)
        .rounded(8.0)
        .align_center()
        .visible_when(move || search_open.get())
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().accent.with_alpha(0.65))
        .child(icon_colored(Icon::Search, 13.5, move || theme.get().accent))
        .child(
            text_input("Filter (*.rs)...")
                .focus_handle(state.search_focus)
                .flex_grow(1.0)
                .min_w(0.0)
                .h_full()
                .font_size(12.5)
                .trim_text_box()
                .clip()
                .aria_label("Search")
                .bind_text(move || search_q.get())
                .bind_text_color(move || theme.get().text)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_key(move |key, mods| {
                    if mods.ctrl || mods.alt {
                        return false;
                    }
                    match key {
                        Key::ArrowDown => st_search_key.move_focus_by(1),
                        Key::ArrowUp => st_search_key.move_focus_by(-1),
                        _ => false,
                    }
                })
                .on_text_change(move |txt| search_q.set(txt.to_owned()))
                .on_submit(move |_| {
                    if !st_search_submit.selected.with_untracked(Vec::is_empty) {
                        if let Some(res) = st_search_submit.try_confirm() {
                            on_confirm(res);
                        }
                        return;
                    }
                    let single = st_search_submit
                        .filtered_entries
                        .with_untracked(|v| (v.len() == 1).then(|| v[0].clone()));
                    if let Some(ent) = single {
                        if ent.is_dir {
                            st_search_submit.navigate_to_async(ent.path);
                            return;
                        }
                        if st_search_submit.is_selectable(&ent) {
                            st_search_submit.toggle_path_selection(&ent);
                            if let Some(res) = st_search_submit.try_confirm() {
                                on_confirm(res);
                            }
                            return;
                        }
                    }
                    if let Some(res) = st_search_submit.try_confirm() {
                        on_confirm(res);
                    }
                }),
        )
        .child(
            row()
                .w(20.0)
                .h(20.0)
                .rounded(5.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Close search")
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .on_click(move || st_search_close.close_search())
                .child(icon_muted(theme, Icon::Close, 11.0)),
        );

    // 4. Right action cluster: collapsed Search toggle, accent Hidden-files toggle (`Ctrl+H`), New Folder.
    let search_toggle = toolbar_icon_btn(
        theme,
        Icon::Search,
        "Open search",
        "Search files",
        Some("Ctrl+F"),
        move || st_search_open.open_search(),
    )
    .visible_when(move || !search_open.get());

    let hidden_toggle_btn = row()
        .w(26.0)
        .h(26.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label("Toggle hidden files")
        .bind_hover_bg(move || {
            let t = theme.get();
            if show_hidden.get() {
                t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.26
                } else {
                    0.18
                })
            } else {
                t.surface_hover
            }
        })
        .bind_active_bg(move || theme.get().surface_active)
        .bind_bg(move || {
            let t = theme.get();
            if show_hidden.get() {
                t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                    0.18
                } else {
                    0.13
                })
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || st_hid.toggle_hidden())
        .child(icon_reactive(
            14.5,
            move || {
                if show_hidden.get() {
                    Icon::Eye
                } else {
                    Icon::EyeOff
                }
            },
            move || {
                let t = theme.get();
                if show_hidden.get() {
                    t.accent
                } else {
                    t.text_muted
                }
            },
        ));
    let hidden_toggle = with_tooltip_config(
        theme,
        hidden_toggle_btn,
        "Toggle hidden files",
        TooltipConfig::new().bottom().shortcut("Ctrl+H"),
    );

    let new_folder_toggle = toolbar_icon_btn(
        theme,
        Icon::FolderPlus,
        "+ Folder",
        "New folder",
        None,
        move || {
            let next = !st_new.new_folder_open.get_untracked();
            st_new.new_folder_open.set(next);
            if next {
                st_new.new_folder_focus.focus();
            }
        },
    )
    .visible_when(move || cfg_sig.get().allow_create_folder);

    let action_cluster = row()
        .h(32.0)
        .px(3.0)
        .gap(2.0)
        .rounded(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(search_toggle)
        .child(hidden_toggle)
        .child(new_folder_toggle);

    row()
        .w_full()
        .gap(8.0)
        .align_center()
        .container_query(|avail_w, s| {
            if avail_w < 540.0 {
                s.display = DisplayMode::FlexColumn;
                s.align = iney_core::Align::Stretch;
            } else {
                s.display = DisplayMode::FlexRow;
                s.align = iney_core::Align::Center;
            }
        })
        .child(nav_cluster)
        .child(breadcrumb_track)
        .child(expanded_search)
        .child(action_cluster)
}

pub(super) fn build_new_folder_bar(theme: Theme, state: &FileDialogState) -> View {
    let st_create = state.clone();
    let st_submit = state.clone();
    let st_cancel = state.clone();
    let open_sig = state.new_folder_open;
    let name_sig = state.new_folder_name;

    row()
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .rounded(8.0)
        .align_center()
        .visible_when(move || open_sig.get())
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().accent.with_alpha(0.55))
        .child(icon_colored(Icon::FolderPlus, 14.5, move || {
            theme.get().accent
        }))
        .child(
            text_input("New folder name...")
                .focus_handle(state.new_folder_focus)
                .flex_grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .px(9.0)
                .rounded(6.0)
                .font_size(12.5)
                .trim_text_box()
                .clip()
                .aria_label("New folder name")
                .bind_text(move || name_sig.get())
                .bind_bg(move || theme.get().bg)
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

pub(super) fn build_error_bar(theme: Theme, state: &FileDialogState) -> View {
    let err_sig = state.error_message;
    row()
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .rounded(8.0)
        .align_center()
        .visible_when(move || err_sig.get().is_some())
        .bind_bg(move || {
            let t = theme.get();
            t.danger.mix_oklab(t.surface_elevated, 0.84)
        })
        .bind_border(1.0, move || theme.get().danger)
        .child(icon_colored(Icon::WarningTriangle, 14.0, move || {
            theme.get().danger
        }))
        .child(
            text_reactive(move || err_sig.get().unwrap_or_default())
                .flex_grow(1.0)
                .font_size(12.0)
                .trim_text_box()
                .bind_text_color(move || theme.get().text),
        )
}
