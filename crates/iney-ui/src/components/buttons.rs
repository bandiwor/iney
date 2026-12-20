//! Accessible buttons, async loading buttons, icon buttons, and semantic badges.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use iney_core::{Role, View, row, text, text_reactive};
use iney_math::{Color, Edges};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::{AsyncAction, Signal, create_signal};
use iney_runtime::{CancelHandle, spawn_local};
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

pub(crate) fn build_loading_button(
    theme: Theme,
    label_str: String,
    loading_str: String,
    variant: ButtonVariant,
    size: ButtonSize,
    is_loading: Rc<dyn Fn() -> bool>,
    on_click: impl Fn() + 'static,
) -> View {
    let (px, py, font_sz) = match size {
        ButtonSize::Sm => (10.0, 6.0, 12.0),
        ButtonSize::Md => (14.0, 8.0, 13.0),
        ButtonSize::Lg => (18.0, 11.0, 14.0),
    };
    let radius = theme.get_untracked().radius_md;
    let is_loading_dis = Rc::clone(&is_loading);
    let is_loading_cur = Rc::clone(&is_loading);
    let is_loading_op = Rc::clone(&is_loading);
    let is_loading_dot = Rc::clone(&is_loading);
    let is_loading_txt = is_loading;

    row()
        .px(px)
        .py(py)
        .gap(8.0)
        .rounded(radius)
        .align_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(label_str.clone())
        .bind_disabled(move || is_loading_dis())
        .bind_cursor(move || {
            if is_loading_cur() {
                CursorShape::Wait
            } else {
                CursorShape::Pointer
            }
        })
        .bind_opacity(move || if is_loading_op() { 0.76 } else { 1.0 })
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
            row()
                .w(6.0)
                .h(6.0)
                .rounded(3.0)
                .visible_when(move || is_loading_dot())
                .bind_bg(move || {
                    let t = theme.get();
                    match variant {
                        ButtonVariant::Primary => t.accent_fg,
                        ButtonVariant::Secondary | ButtonVariant::Ghost => t.accent,
                        ButtonVariant::Danger => t.danger_fg,
                    }
                }),
        )
        .child(
            text_reactive(move || {
                if is_loading_txt() {
                    loading_str.clone()
                } else {
                    label_str.clone()
                }
            })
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

/// Accessible push button with built-in async loading state, double-click prevention,
/// and automatic task cancellation when unmounted.
pub fn async_button<F, Fut>(
    theme: Theme,
    label: impl Into<String>,
    loading_label: Option<String>,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: F,
) -> View
where
    F: Fn() -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    struct ResetGuard {
        alive: Rc<Cell<bool>>,
        loading: Signal<bool>,
        in_flight: Rc<RefCell<Option<CancelHandle>>>,
    }

    impl Drop for ResetGuard {
        fn drop(&mut self) {
            self.in_flight.borrow_mut().take();
            if self.alive.get() {
                self.loading.set(false);
            }
        }
    }

    let label_str = label.into();
    let loading_str = loading_label.unwrap_or_else(|| format!("{label_str}…"));
    let loading = create_signal(false);
    let in_flight: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
    let alive = Rc::new(Cell::new(true));

    let in_flight_click = Rc::clone(&in_flight);
    let alive_click = Rc::clone(&alive);

    build_loading_button(
        theme,
        label_str,
        loading_str,
        variant,
        size,
        Rc::new(move || loading.get()),
        move || {
            if !alive_click.get() || loading.get_untracked() {
                return;
            }
            loading.set(true);
            let fut = on_click();
            let guard = ResetGuard {
                alive: Rc::clone(&alive_click),
                loading,
                in_flight: Rc::clone(&in_flight_click),
            };
            let handle = spawn_local(async move {
                let _guard = guard;
                fut.await;
            });
            *in_flight_click.borrow_mut() = Some(handle.cancel_handle());
        },
    )
    .on_unmount(move || {
        alive.set(false);
        if let Some(prev) = in_flight.borrow_mut().take() {
            prev.cancel();
        }
    })
}

/// Accessible push button bound directly to a reactive [`AsyncAction`] (e.g. from `create_async_action`).
///
/// Automatically reflects `action.is_pending()`, blocks duplicate submissions via
/// [`AsyncAction::dispatch_if_idle`], and updates its label while pending.
pub fn action_button<T, E>(
    theme: Theme,
    label: impl Into<String>,
    loading_label: Option<String>,
    variant: ButtonVariant,
    size: ButtonSize,
    action: AsyncAction<(), T, E>,
) -> View
where
    T: Clone + 'static,
    E: Clone + 'static,
{
    let label_str = label.into();
    let loading_str = loading_label.unwrap_or_else(|| format!("{label_str}…"));
    let action_state = action.clone();

    build_loading_button(
        theme,
        label_str,
        loading_str,
        variant,
        size,
        Rc::new(move || action_state.is_pending()),
        move || {
            let _ = action.dispatch_if_idle(());
        },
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
