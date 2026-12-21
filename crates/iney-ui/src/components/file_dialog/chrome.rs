//! Top chrome bars for [`super::file_dialog`]: title header, navigation & search toolbar,
//! clickable breadcrumb bar, inline new-folder bar, and error banner.

use std::rc::Rc;

use iney_core::{DisplayMode, Role, View, row, text, text_input, text_reactive};
use iney_platform::{ColorScheme, CursorShape};
use iney_text::TextWrap;

use super::model::FileSelectionMode;
use super::state::FileDialogState;
use crate::components::buttons::{ButtonSize, ButtonVariant, button, icon_button};
use crate::components::extras::{kbd, search_input};
use crate::theme::Theme;

const MAX_BREADCRUMBS: usize = 5;

pub(super) fn build_header(theme: Theme, state: &FileDialogState, on_cancel: Rc<dyn Fn()>) -> View {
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

pub(super) fn build_nav_bar(theme: Theme, state: &FileDialogState) -> View {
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

pub(super) fn build_breadcrumb_bar(theme: Theme, state: &FileDialogState) -> View {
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
                    .h(24.0)
                    .px(6.0)
                    .rounded(6.0)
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
                        .font_weight(600)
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
                    .child(
                        text("›")
                            .font_size(12.0)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().border),
                    ),
            );
    }

    trail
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

pub(super) fn build_error_bar(theme: Theme, state: &FileDialogState) -> View {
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
