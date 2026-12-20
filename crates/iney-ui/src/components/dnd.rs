//! Ready-to-use OS File Drop Zone component wired to Wayland `wl_data_device` (`text/uri-list`).

use std::path::PathBuf;

use iney_core::{View, col, text};
use iney_platform::ColorScheme;
use iney_reactive::create_signal;

use crate::theme::Theme;

/// Stylized OS file drop zone reacting smoothly when files are dragged over the window
/// from the desktop file manager (`wl_data_device`) and emitting dropped [`PathBuf`] lists.
pub fn file_drop_zone(
    theme: Theme,
    title: impl Into<String>,
    subtitle: impl Into<String>,
    on_files: impl Fn(&[PathBuf]) + 'static,
) -> View {
    let dragging_over = create_signal(false);
    let title_str = title.into();
    let sub_str = subtitle.into();

    col()
        .w_full()
        .p(16.0)
        .gap(6.0)
        .align_center()
        .justify_center()
        .rounded(theme.get_untracked().radius_md)
        .bind_bg(move || {
            let t = theme.get();
            if dragging_over.get() {
                t.accent.with_alpha(match t.scheme {
                    ColorScheme::Dark => 0.18,
                    ColorScheme::Light => 0.14,
                })
            } else {
                t.surface_elevated
            }
        })
        .bind_drop_bg(move || theme.get().accent.with_alpha(0.20))
        .bind_border(1.5, move || {
            let t = theme.get();
            if dragging_over.get() {
                t.accent
            } else {
                t.border
            }
        })
        .on_file_drag_over(move |over| dragging_over.set(over))
        .on_file_drop(move |paths, _| {
            dragging_over.set(false);
            on_files(paths);
        })
        .child(
            text("")
                .font_size(14.0)
                .font_weight(650)
                .bind_text(move || {
                    if dragging_over.get() {
                        String::from("Drop files to attach")
                    } else {
                        title_str.clone()
                    }
                })
                .bind_text_color(move || {
                    let t = theme.get();
                    if dragging_over.get() {
                        t.accent
                    } else {
                        t.text
                    }
                }),
        )
        .child(
            text(sub_str)
                .font_size(12.0)
                .bind_text_color(move || theme.get().text_muted),
        )
}
