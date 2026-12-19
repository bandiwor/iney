//! Accessible buttons, icon buttons, and semantic badges.

use iney_core::{Role, View, row, text};
use iney_math::{Color, Edges};
use iney_platform::ColorScheme;
use iney_text::TextWrap;

use crate::theme::Theme;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    #[default]
    Md,
    Lg,
}

/// Accessible push button with distinct hover/active/focus-visible states and WCAG AA colors.
pub fn button(
    theme: Theme,
    label: impl Into<String>,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: impl Fn() + 'static,
) -> View {
    let (px, py, font_sz) = match size {
        ButtonSize::Sm => (10.0, 6.0, 12.0),
        ButtonSize::Md => (14.0, 8.0, 13.0),
        ButtonSize::Lg => (18.0, 11.0, 14.0),
    };
    let label_str = label.into();
    let radius = theme.get_untracked().radius_md;

    row()
        .px(px)
        .py(py)
        .rounded(radius)
        .align_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(label_str.clone())
        .bind_hover_bg(move || {
            let t = theme.get();
            match variant {
                ButtonVariant::Primary => t.accent_hover,
                ButtonVariant::Secondary | ButtonVariant::Ghost => t.surface_hover,
                ButtonVariant::Danger => {
                    let target = if t.scheme == ColorScheme::Light {
                        Color::BLACK
                    } else {
                        Color::WHITE
                    };
                    t.danger.mix_oklab(target, 0.12)
                }
            }
        })
        .bind_active_bg(move || {
            let t = theme.get();
            match variant {
                ButtonVariant::Primary => t.accent.mix_oklab(Color::BLACK, 0.16),
                ButtonVariant::Secondary | ButtonVariant::Ghost => t.surface_active,
                ButtonVariant::Danger => t.danger.mix_oklab(Color::BLACK, 0.22),
            }
        })
        .bind_bg(move || {
            let t = theme.get();
            match variant {
                ButtonVariant::Primary => t.accent,
                ButtonVariant::Secondary => t.surface_elevated,
                ButtonVariant::Ghost => Color::TRANSPARENT,
                ButtonVariant::Danger => t.danger,
            }
        })
        .bind_style_from(
            move || {
                let t = theme.get();
                match variant {
                    ButtonVariant::Secondary => (t.border_width(), t.border),
                    _ if t.high_contrast => (1.5, t.border),
                    _ => (0.0, Color::TRANSPARENT),
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .child(
            text(label_str)
                .font_size(font_sz)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .bind_text_color(move || {
                    let t = theme.get();
                    match variant {
                        ButtonVariant::Primary => t.accent_fg,
                        ButtonVariant::Secondary | ButtonVariant::Ghost => t.text,
                        ButtonVariant::Danger => t.danger_fg,
                    }
                }),
        )
}

/// Icon-only button requiring an explicit accessible label (`aria_label`) and generous `hit_slop`.
pub fn icon_button(
    theme: Theme,
    icon_glyph: impl Into<String>,
    accessible_label: impl Into<String>,
    on_click: impl Fn() + 'static,
) -> View {
    let radius = theme.get_untracked().radius_md;
    row()
        .w(34.0)
        .h(34.0)
        .rounded(radius)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(5.0))
        .role(Role::Button)
        .aria_label(accessible_label)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_bg(move || theme.get().surface_elevated)
        .bind_style_from(
            move || {
                let t = theme.get();
                (t.border_width(), t.border_subtle)
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .child(
            text(icon_glyph)
                .font_size(14.0)
                .font_weight(600)
                .trim_text_box()
                .bind_text_color(move || theme.get().text),
        )
}

/// Compact semantic status pill / badge.
pub fn badge(theme: Theme, label: impl Into<String>, accent: bool) -> View {
    row()
        .px(8.0)
        .py(3.0)
        .rounded(999.0)
        .align_center()
        .bind_bg(move || {
            let t = theme.get();
            if accent {
                t.accent.mix_oklab(t.surface_elevated, 0.72)
            } else {
                t.surface_elevated
            }
        })
        .bind_border(1.0, move || {
            let t = theme.get();
            if accent {
                t.accent.with_alpha(0.5)
            } else {
                t.border_subtle
            }
        })
        .child(
            text(label)
                .font_size(11.0)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .bind_text_color(move || {
                    let t = theme.get();
                    if accent { t.accent } else { t.text_muted }
                }),
        )
}

// =========================================================================
// Form Controls (Persistent Label, Hint Above Input, :user-invalid Validation)
