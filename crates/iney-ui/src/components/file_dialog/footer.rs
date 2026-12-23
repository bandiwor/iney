//! Bottom action bars for [`super::file_dialog`]: save-filename bar with overwrite warning,
//! conditional filter preset pills, and crisp IDE summary / Cancel / Confirm footer.

use std::rc::Rc;

use iney_core::{Role, View, col, row, text, text_input, text_reactive};
use iney_math::Color;
use iney_platform::CursorShape;
use iney_text::TextWrap;

use super::model::{FileDialogResult, FileFilter, FileSelectionMode};
use super::state::FileDialogState;
use crate::components::buttons::{ButtonSize, ButtonVariant, button};
use crate::icons::{Icon, icon_colored};
use crate::theme::Theme;

const MAX_FILTER_PRESETS: usize = 6;

pub(super) fn build_save_bar(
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
        .visible_when(move || cfg_sig.with(|c| c.mode.is_save()))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .align_center()
                .child(
                    text("File name:")
                        .font_size(12.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted),
                )
                .child(
                    text_input("output.txt")
                        .focus_handle(state.save_focus)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .h(30.0)
                        .px(10.0)
                        .rounded(7.0)
                        .font_size(12.5)
                        .trim_text_box()
                        .clip()
                        .aria_label("Save file name")
                        .bind_text(move || fname_sig.get())
                        .bind_bg(move || theme.get().bg)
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
            row()
                .gap(6.0)
                .align_center()
                .visible_when(move || {
                    cfg_sig.with(|c| c.mode.is_save()) && st_warn.save_target_exists()
                })
                .child(icon_colored(Icon::WarningTriangle, 13.0, move || {
                    theme.get().warning
                }))
                .child(
                    text("A file with this name already exists and will be overwritten.")
                        .font_size(11.5)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().warning),
                ),
        )
}

/// Filter preset pills (auto-hidden when only the default catch-all filter is configured so
/// standard open dialogs stay uncluttered; `Ctrl+A` and `Esc` replace `Select All` / `Clear`).
pub(super) fn build_filter_bar(theme: Theme, state: &FileDialogState) -> View {
    let cfg_sig = state.config;
    let active_idx = state.active_filter_idx;

    let mut pills = row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .align_center()
        .visible_when(move || cfg_sig.with(|c| c.resolved_filters().len() > 1))
        .child(
            text("Filter:")
                .font_size(11.5)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .bind_text_color(move || theme.get().text_muted),
        );

    for slot in 0..MAX_FILTER_PRESETS {
        let st_click = state.clone();
        pills = pills.child(
            row()
                .px(9.0)
                .py(5.0)
                .rounded(999.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .visible_when(move || cfg_sig.with(|c| slot < c.resolved_filters().len()))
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
                        t.surface_elevated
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
                        cfg_sig.with(|c| {
                            c.resolved_filters()
                                .get(slot)
                                .map_or_else(String::new, FileFilter::display_label)
                        })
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

    pills
}

pub(super) fn build_footer(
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
        .align_center()
        .justify_between()
        .child(
            row()
                .flex_grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .align_center()
                .clip()
                .child(
                    text_reactive(move || {
                        let (mode, allow_empty) =
                            cfg_sig.with(|c| (c.mode, c.allow_empty_dir_confirm));
                        if mode.is_save() {
                            return st_summary.resolved_save_path().map_or_else(
                                || String::from("Enter a file name to save"),
                                |p| format!("Save to: {}", p.display()),
                            );
                        }
                        sel_sig.with(|sel| {
                            if sel.is_empty() {
                                if mode == FileSelectionMode::SingleFolder || allow_empty {
                                    let name = cur_dir.with(|d| {
                                        d.file_name().map_or_else(
                                            || String::from("/"),
                                            |n| n.to_string_lossy().into_owned(),
                                        )
                                    });
                                    format!("Current folder: {name}")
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
                    })
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .font_size(12.0)
                    .text_wrap(TextWrap::Ellipsis)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text_muted),
                ),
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
                        .min_h(34.0)
                        .px(16.0)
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
                            .font_size(12.5)
                            .font_weight(600)
                            .text_wrap(TextWrap::NoWrap)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().accent_fg),
                        ),
                ),
        )
}
