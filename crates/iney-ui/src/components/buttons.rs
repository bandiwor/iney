//! Accessible buttons, icon buttons, and semantic badges.

use iney_core::{Role, View, row, text};
use iney_math::{Color, Edges};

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
    let t0 = theme.get_untracked();
    let hover = match variant {
        ButtonVariant::Primary => t0.accent_hover,
        ButtonVariant::Secondary | ButtonVariant::Ghost => t0.surface_hover,
        ButtonVariant::Danger => t0.danger.mix_oklab(Color::BLACK, 0.14),
    };
    let active = match variant {
        ButtonVariant::Primary => t0.accent.mix_oklab(Color::BLACK, 0.16),
        ButtonVariant::Secondary | ButtonVariant::Ghost => t0.surface_active,
        ButtonVariant::Danger => t0.danger.mix_oklab(Color::BLACK, 0.24),
    };

    row()
        .px(px)
        .py(py)
        .rounded(t0.radius_md)
        .align_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(label_str.clone())
        .hover_bg(hover)
        .active_bg(active)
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
    let t0 = theme.get_untracked();
    row()
        .w(34.0)
        .h(34.0)
        .rounded(t0.radius_md)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(5.0))
        .role(Role::Button)
        .aria_label(accessible_label)
        .hover_bg(t0.surface_hover)
        .active_bg(t0.surface_active)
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
                .bind_text_color(move || {
                    let t = theme.get();
                    if accent { t.accent } else { t.text_muted }
                }),
        )
}

// =========================================================================
// Form Controls (Persistent Label, Hint Above Input, :user-invalid Validation)
