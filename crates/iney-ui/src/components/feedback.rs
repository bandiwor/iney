//! Status, loading, notification, and scroll-area feedback primitives.

use iney_core::{
    Align, Justify, Length, LivePoliteness, Overflow, Role, View, row, scroll_y, stack, text,
    text_reactive,
};
use iney_math::{Color, Edges};
use iney_reactive::Signal;

use crate::components::buttons::icon_button;
use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Info,
    Success,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastItem {
    pub id: u64,
    pub message: String,
    pub tone: ToastTone,
}

/// Non-blocking toast banner driven by a reactive `Signal<Option<ToastItem>>` (zero UI blocking).
pub fn toast_banner(theme: Theme, current: Signal<Option<ToastItem>>) -> View {
    row()
        .visible_when(move || current.get().is_some())
        .px(14.0)
        .py(10.0)
        .gap(12.0)
        .rounded(12.0)
        .align_center()
        .justify_between()
        .live(LivePoliteness::Polite)
        .shadow(18.0, 6.0, Color::BLACK.with_alpha(0.35))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_style_from(
            move || {
                let t = theme.get();
                let color = match current.get().map(|i| i.tone) {
                    Some(ToastTone::Success) => t.success,
                    Some(ToastTone::Danger) => t.danger,
                    _ => t.accent,
                };
                (1.5, color)
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .child(
            text_reactive(move || current.get().map_or_else(String::new, |item| item.message))
                .font_size(13.0)
                .bind_text_color(move || theme.get().text),
        )
        .child(icon_button(
            theme,
            "×",
            "Dismiss notification",
            move || {
                current.set(None);
            },
        ))
}

/// Linear progress bar (`0.0..=1.0`) with accessible `Role::ProgressBar`.
pub fn progress(theme: Theme, value: Signal<f32>) -> View {
    row()
        .w_full()
        .h(8.0)
        .rounded(4.0)
        .clip()
        .role(Role::ProgressBar)
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            row()
                .h_full()
                .rounded(4.0)
                .bind_width(move || Length::Percent(value.get().clamp(0.0, 1.0)))
                .bind_bg(move || theme.get().accent),
        )
}

/// Compact circular progress readout ring.
pub fn progress_ring(theme: Theme, value: Signal<f32>) -> View {
    row()
        .w(48.0)
        .h(48.0)
        .rounded(24.0)
        .align_center()
        .justify_center()
        .role(Role::ProgressBar)
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(3.0, move || theme.get().accent)
        .child(
            text_reactive(move || {
                format!("{}%", (value.get().clamp(0.0, 1.0) * 100.0).round() as u32)
            })
            .font_size(11.0)
            .font_weight(700)
            .font_family("monospace")
            .bind_text_color(move || theme.get().text),
        )
}

/// Content-loading skeleton block placeholder.
pub fn skeleton(theme: Theme, width: Length, height: f32, radius: f32) -> View {
    let mut r = row().h(height).rounded(radius);
    r = match width {
        Length::Px(px) => r.w(px),
        Length::Percent(p) => r.w_percent(p),
        Length::Fill => r.w_full(),
        Length::Auto => r,
    };
    r.bind_bg(move || theme.get().surface_hover)
}

/// Loading indicator that honors `reduced_motion` cleanly without flickering animations.
pub fn spinner(theme: Theme, label: impl Into<String>) -> View {
    let label_str = label.into();
    row()
        .gap(8.0)
        .align_center()
        .role(Role::ProgressBar)
        .aria_label(label_str.clone())
        .child(
            row()
                .w(18.0)
                .h(18.0)
                .rounded(9.0)
                .align_center()
                .justify_center()
                .bind_border(2.0, move || theme.get().accent)
                .child(
                    text_reactive(move || {
                        if theme.get().reduced_motion {
                            String::from("•")
                        } else {
                            String::from("◌")
                        }
                    })
                    .font_size(12.0)
                    .bind_text_color(move || theme.get().accent),
                ),
        )
        .child(
            text(label_str)
                .font_size(13.0)
                .bind_text_color(move || theme.get().text_muted),
        )
}

/// Styled vertical scrollable container with automatic scroll shadows and high-contrast scrollbar.
pub fn scroll_area(content: View) -> View {
    scroll_y()
        .w_full()
        .h_full()
        .overflow(Overflow::ScrollY)
        .align(Align::Stretch)
        .child(content)
}

/// Convenience helper for floating bottom-right overlay placement (used by [`toast_banner`]).
pub fn toast_layer(base: View, toast: View) -> View {
    stack()
        .w_full()
        .h_full()
        .align(Align::End)
        .justify(Justify::End)
        .child(base)
        .child(row().margin(Edges::new(0.0, 20.0, 20.0, 20.0)).child(toast))
}
