//! Presentational and navigation display widgets: avatars with status badges, inline alert
//! callouts, breadcrumbs, dividers, keyboard keycaps, and KPI stat cards.

use std::rc::Rc;

use iney_core::{
    Align, Justify, Role, SpringConfig, View, col, row, stack, text, text_reactive,
    use_entry_spring,
};
use iney_math::{Color, Edges, Transform2D};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::TextWrap;

use crate::components::buttons::icon_button;
use crate::components::feedback::ToastTone;
use crate::icons::{Icon, icon_muted};
use crate::theme::Theme;

/// Presence indicator state for [`avatar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarStatus {
    Online,
    Away,
    Busy,
    Offline,
}

/// Circular OKLCH-tinted user avatar with optional bottom-right presence status dot.
pub fn avatar(
    theme: Theme,
    initials: impl Into<String>,
    hue: f32,
    size: f32,
    status: Option<AvatarStatus>,
) -> View {
    let sz = size.max(24.0);
    let dot_sz = (sz * 0.28).clamp(8.0, 14.0);
    let mut wrapper = stack()
        .w(sz)
        .h(sz)
        .align(Align::End)
        .justify(Justify::End)
        .child(
            row()
                .w(sz)
                .h(sz)
                .rounded(sz * 0.5)
                .align_center()
                .justify_center()
                .bind_bg(move || {
                    let t = theme.get();
                    if t.scheme == ColorScheme::Light {
                        Color::oklch(0.48, 0.14, hue)
                    } else {
                        Color::oklch(0.62, 0.15, hue)
                    }
                })
                .bind_border(1.5, move || theme.get().border_subtle)
                .child(
                    text(initials)
                        .font_size((sz * 0.36).clamp(10.0, 20.0))
                        .font_weight(700)
                        .trim_text_box()
                        .bind_text_color(move || {
                            if theme.get().scheme == ColorScheme::Light {
                                Color::WHITE
                            } else {
                                Color::oklch(0.12, 0.01, hue)
                            }
                        }),
                ),
        );

    if let Some(st) = status {
        wrapper = wrapper.child(
            row()
                .w(dot_sz)
                .h(dot_sz)
                .rounded(dot_sz * 0.5)
                .transform(Transform2D::translate(-1.5, -1.5))
                .bind_bg(move || {
                    let t = theme.get();
                    match st {
                        AvatarStatus::Online => t.success,
                        AvatarStatus::Away => t.warning,
                        AvatarStatus::Busy => t.danger,
                        AvatarStatus::Offline => t.text_muted,
                    }
                })
                .bind_border(2.0, move || theme.get().surface),
        );
    }

    wrapper
}

/// Inline semantic alert banner pairing accessible color with a clear non-color-only symbol.
pub fn alert_banner(
    theme: Theme,
    tone: ToastTone,
    title: impl Into<String>,
    message: impl Into<String>,
    open: Option<Signal<bool>>,
) -> View {
    let icon = match tone {
        ToastTone::Info => "ℹ",
        ToastTone::Success => "✓",
        ToastTone::Warning => "⚠",
        ToastTone::Danger => "✕",
    };

    let mut banner = row()
        .w_full()
        .px(14.0)
        .py(11.0)
        .gap(12.0)
        .rounded(12.0)
        .align_center()
        .justify_between()
        .bind_bg(move || {
            let t = theme.get();
            let base = match tone {
                ToastTone::Info => t.accent,
                ToastTone::Success => t.success,
                ToastTone::Warning => t.warning,
                ToastTone::Danger => t.danger,
            };
            let mix = if t.scheme == ColorScheme::Light {
                0.88
            } else {
                0.84
            };
            base.mix_oklab(t.surface_elevated, mix)
        })
        .bind_border(1.25, move || {
            let t = theme.get();
            match tone {
                ToastTone::Info => t.accent,
                ToastTone::Success => t.success,
                ToastTone::Warning => t.warning,
                ToastTone::Danger => t.danger,
            }
        })
        .child(
            row()
                .flex_grow(1.0)
                .gap(10.0)
                .align_center()
                .child(
                    row()
                        .w(24.0)
                        .h(24.0)
                        .rounded(12.0)
                        .align_center()
                        .justify_center()
                        .bind_bg(move || {
                            let t = theme.get();
                            match tone {
                                ToastTone::Info => t.accent,
                                ToastTone::Success => t.success,
                                ToastTone::Warning => t.warning,
                                ToastTone::Danger => t.danger,
                            }
                        })
                        .child(
                            text(icon)
                                .font_size(12.5)
                                .font_weight(700)
                                .trim_text_box()
                                .bind_text_color(move || {
                                    let t = theme.get();
                                    match tone {
                                        ToastTone::Info => t.accent_fg,
                                        ToastTone::Success => t.success_fg,
                                        ToastTone::Warning => Color::oklch(0.14, 0.01, 75.0),
                                        ToastTone::Danger => t.danger_fg,
                                    }
                                }),
                        ),
                )
                .child(
                    col()
                        .flex_grow(1.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font_size(13.5)
                                .font_weight(700)
                                .bind_text_color(move || theme.get().text),
                        )
                        .child(
                            text(message)
                                .font_size(12.5)
                                .bind_text_color(move || theme.get().text_muted),
                        ),
                ),
        );

    if let Some(open_sig) = open {
        let entry = use_entry_spring(
            SpringConfig::GENTLE,
            move || open_sig.get(),
            move || theme.get().reduced_motion,
        );
        banner = banner
            .visible_when(move || open_sig.get())
            .bind_opacity(move || 0.85 + 0.15 * entry.get().clamp(0.0, 1.0))
            .child(icon_button(theme, "×", "Dismiss alert", move || {
                open_sig.set(false);
            }));
    }

    banner
}

/// Clickable breadcrumb navigation trail separated by crisp vector chevrons.
///
/// Every segment and chevron shares a uniform `24px` centered row height so links,
/// separators, and the active leaf sit level on the exact same horizontal midline.
pub fn breadcrumb(theme: Theme, items: Vec<(String, Rc<dyn Fn()>)>) -> View {
    let last_idx = items.len().saturating_sub(1);
    let mut trail = row().gap(2.0).align_center();
    for (idx, (label, on_click)) in items.into_iter().enumerate() {
        let is_current = idx == last_idx;
        if is_current {
            trail = trail.child(
                row().h(24.0).px(6.0).align_center().justify_center().child(
                    text(label)
                        .font_size(12.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text),
                ),
            );
        } else {
            trail = trail
                .child(
                    row()
                        .h(24.0)
                        .px(6.0)
                        .rounded(5.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Link)
                        .aria_label(label.clone())
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_active_bg(move || theme.get().surface_active)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || on_click())
                        .child(
                            text(label)
                                .font_size(12.0)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text_muted),
                        ),
                )
                .child(
                    row()
                        .h(24.0)
                        .align_center()
                        .justify_center()
                        .child(icon_muted(theme, Icon::ChevronRight, 11.5)),
                );
        }
    }
    trail
}

/// Crisp horizontal hairline divider with optional centered caption.
pub fn divider(theme: Theme, label: Option<&str>) -> View {
    match label {
        None => row()
            .w_full()
            .h(1.0)
            .margin(Edges::new(4.0, 0.0, 4.0, 0.0))
            .bind_bg(move || theme.get().border_subtle),
        Some(lbl) => row()
            .w_full()
            .gap(10.0)
            .align_center()
            .margin(Edges::new(4.0, 0.0, 4.0, 0.0))
            .child(
                row()
                    .flex_grow(1.0)
                    .h(1.0)
                    .bind_bg(move || theme.get().border_subtle),
            )
            .child(
                text(lbl)
                    .font_size(11.5)
                    .font_weight(600)
                    .bind_text_color(move || theme.get().text_muted),
            )
            .child(
                row()
                    .flex_grow(1.0)
                    .h(1.0)
                    .bind_bg(move || theme.get().border_subtle),
            ),
    }
}

/// Tactile keyboard shortcut keycap (`Ctrl+K`, `Esc`, etc.).
pub fn kbd(theme: Theme, keys: impl Into<String>) -> View {
    row()
        .px(5.5)
        .py(4.0)
        .rounded(5.0)
        .align_center()
        .justify_center()
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            text(keys)
                .font_size(10.5)
                .font_weight(600)
                .font_family("monospace")
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .bind_text_color(move || theme.get().text_muted),
        )
}

/// Compact KPI stat card with muted caption, tabular metric readout, and optional trend badge.
pub fn stat_card(
    theme: Theme,
    label: impl Into<String>,
    value: Signal<String>,
    delta: Option<String>,
    positive: bool,
) -> View {
    let mut footer = row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .align_center()
        .justify_between()
        .child(
            text_reactive(move || value.get())
                .font_size(22.0)
                .font_weight(750)
                .font_family("monospace")
                .bind_text_color(move || theme.get().text),
        );
    if let Some(d) = delta {
        let prefix = if positive { "▲ " } else { "▼ " };
        footer = footer.child(
            row()
                .px(7.0)
                .py(3.0)
                .rounded(999.0)
                .bind_bg(move || {
                    let t = theme.get();
                    let tone = if positive { t.success } else { t.danger };
                    tone.mix_oklab(t.surface_elevated, 0.80)
                })
                .child(
                    text(format!("{prefix}{d}"))
                        .font_size(11.0)
                        .font_weight(700)
                        .font_family("monospace")
                        .text_wrap(TextWrap::NoWrap)
                        .bind_text_color(move || {
                            let t = theme.get();
                            if positive { t.success } else { t.danger }
                        }),
                ),
        );
    }

    col()
        .flex_grow(1.0)
        .min_w(160.0)
        .p(14.0)
        .gap(8.0)
        .rounded(12.0)
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            text(label)
                .font_size(12.0)
                .font_weight(600)
                .bind_text_color(move || theme.get().text_muted),
        )
        .child(footer)
}
