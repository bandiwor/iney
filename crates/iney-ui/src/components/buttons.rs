//! Accessible buttons, async loading buttons, icon buttons, and semantic badges.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use iney_core::{Role, View, row, text, text_reactive};
use iney_math::{Color, Corners, Edges};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::{AsyncAction, Signal, create_signal};
use iney_runtime::{CancelHandle, spawn_local};
use iney_text::TextWrap;

use crate::icons::{Icon, icon_colored, icon_reactive};
use crate::skin::SurfaceRole;
use crate::theme::{Theme, ThemeTokens};
use crate::widgets::WidgetSlotProps;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Ghost,
    Danger,
}

impl ButtonVariant {
    #[inline]
    pub const fn bg(self, t: &ThemeTokens) -> Color {
        match self {
            Self::Primary => t.accent,
            Self::Secondary => t.surface_elevated,
            Self::Ghost => Color::TRANSPARENT,
            Self::Danger => t.danger,
        }
    }

    #[inline]
    pub fn hover_bg(self, t: &ThemeTokens) -> Color {
        match self {
            Self::Primary => t.accent_hover,
            Self::Secondary | Self::Ghost => t.surface_hover,
            Self::Danger => {
                let target = if t.scheme == ColorScheme::Light {
                    Color::BLACK
                } else {
                    Color::WHITE
                };
                t.danger.mix_oklab(target, 0.12)
            }
        }
    }

    #[inline]
    pub fn active_bg(self, t: &ThemeTokens) -> Color {
        match self {
            Self::Primary => t.accent.mix_oklab(Color::BLACK, 0.16),
            Self::Secondary | Self::Ghost => t.surface_active,
            Self::Danger => t.danger.mix_oklab(Color::BLACK, 0.22),
        }
    }

    #[inline]
    pub const fn text_color(self, t: &ThemeTokens) -> Color {
        match self {
            Self::Primary => t.accent_fg,
            Self::Secondary | Self::Ghost => t.text,
            Self::Danger => t.danger_fg,
        }
    }

    #[inline]
    pub fn border(self, t: &ThemeTokens) -> (f32, Color) {
        match self {
            Self::Secondary => (t.border_width(), t.border),
            _ if t.high_contrast => (1.5, t.border),
            _ => (0.0, Color::TRANSPARENT),
        }
    }

    #[inline]
    pub const fn indicator_color(self, t: &ThemeTokens) -> Color {
        match self {
            Self::Primary => t.accent_fg,
            Self::Secondary | Self::Ghost => t.accent,
            Self::Danger => t.danger_fg,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    #[default]
    Md,
    Lg,
}

impl ButtonSize {
    /// Returns `(px, py, font_size)` metrics for this button size.
    #[inline]
    pub const fn metrics(self) -> (f32, f32, f32) {
        match self {
            Self::Sm => (10.0, 6.0, 12.0),
            Self::Md => (14.0, 8.0, 13.0),
            Self::Lg => (18.0, 11.0, 14.0),
        }
    }

    /// Minimum accessible target height in logical pixels for this button size.
    #[inline]
    pub const fn min_height(self) -> f32 {
        match self {
            Self::Sm => 28.0,
            Self::Md => 34.0,
            Self::Lg => 42.0,
        }
    }
}

/// Accessible push button with distinct hover/active/focus-visible states, WCAG AA colors,
/// live [`crate::UiSkin`] surface recipes (including Liquid Glass), and optional plugin widget overrides.
pub fn button(
    theme: Theme,
    label: impl Into<String>,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: impl Fn() + 'static,
) -> View {
    let (px, py, font_sz) = size.metrics();
    let label_str = label.into();
    let initial_radius = theme.get_untracked().radius_md;
    let role_skin = match variant {
        ButtonVariant::Primary => SurfaceRole::ButtonPrimary,
        ButtonVariant::Secondary => SurfaceRole::ButtonSecondary,
        ButtonVariant::Ghost => SurfaceRole::ButtonGhost,
        ButtonVariant::Danger => SurfaceRole::ButtonDanger,
    };

    let lbl_for_content = label_str.clone();
    let orig_corners = Cell::new(None::<Corners>);

    row()
        .min_h(size.min_height())
        .px(px)
        .py(py)
        .rounded(initial_radius)
        .align_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(label_str)
        .bind_hover_bg(move || {
            if let Some(r) = theme.surface_recipe(role_skin)
                && let Some(hb) = r.hover_bg
            {
                return hb;
            }
            variant.hover_bg(&theme.get())
        })
        .bind_active_bg(move || {
            if let Some(r) = theme.surface_recipe(role_skin)
                && let Some(ab) = r.active_bg
            {
                return ab;
            }
            variant.active_bg(&theme.get())
        })
        .bind_style_from(
            move || {
                let t = theme.get();
                (
                    theme.surface_recipe(role_skin),
                    variant.bg(&t),
                    variant.border(&t),
                )
            },
            move |(recipe, bg, border), s| {
                if let Some(r) = recipe {
                    if r.radius.is_some() && orig_corners.get().is_none() {
                        orig_corners.set(Some(s.corners));
                    }
                    r.apply_to_style(s, bg, border, None, None);
                } else {
                    s.set_bg_color(bg);
                    s.set_backdrop_blur(None);
                    s.border_width = border.0;
                    s.border_color = border.1;
                    if let Some(orig) = orig_corners.take() {
                        s.corners = orig;
                    }
                    s.set_shadow(None);
                }
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .bind_children_eq(
            move || {
                let reg = theme.widgets_signal().get();
                (reg.revision(), reg.has("button"))
            },
            move |(_, has_override)| {
                if has_override
                    && let Some(custom) = theme.render_widget_override(
                        "button",
                        WidgetSlotProps::Button {
                            label: lbl_for_content.clone(),
                            variant,
                            size,
                        },
                    )
                {
                    return vec![custom];
                }
                vec![
                    text(lbl_for_content.clone())
                        .font_size(font_sz)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || variant.text_color(&theme.get())),
                ]
            },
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
    let (px, py, font_sz) = size.metrics();
    let radius = theme.get_untracked().radius_md;
    let is_loading_dis = Rc::clone(&is_loading);
    let is_loading_cur = Rc::clone(&is_loading);
    let is_loading_op = Rc::clone(&is_loading);
    let is_loading_dot = Rc::clone(&is_loading);
    let is_loading_txt = is_loading;

    row()
        .min_h(size.min_height())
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
        .bind_hover_bg(move || variant.hover_bg(&theme.get()))
        .bind_active_bg(move || variant.active_bg(&theme.get()))
        .bind_bg(move || variant.bg(&theme.get()))
        .bind_style_from(
            move || variant.border(&theme.get()),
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
                .bind_bg(move || variant.indicator_color(&theme.get())),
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
            .trim_text_box()
            .bind_text_color(move || variant.text_color(&theme.get())),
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
            if let Ok(mut slot) = self.in_flight.try_borrow_mut() {
                slot.take();
            }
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
        let prev = in_flight.borrow_mut().take();
        if let Some(prev) = prev {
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

/// Compact borderless ghost toolbar button rendering a crisp pure-vector [`Icon`].
///
/// Designed for titlebars, toolbars, and panel headers (no heavy borders at rest; border appears
/// automatically in High Contrast mode; `28×28` visual target + `4px` `hit_slop` for ergonomic hits).
pub fn tool_button(
    theme: Theme,
    kind: Icon,
    accessible_label: impl Into<String>,
    on_click: impl Fn() + 'static,
) -> View {
    let hovered = create_signal(false);
    row()
        .w(28.0)
        .h(28.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(accessible_label)
        .bind_bg(move || Color::TRANSPARENT)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_style_from(
            move || {
                let t = theme.get();
                if t.high_contrast {
                    (1.0, t.border)
                } else {
                    (0.0, Color::TRANSPARENT)
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| hovered.set(h))
        .on_click(on_click)
        .child(icon_colored(kind, 15.0, move || {
            let t = theme.get();
            if hovered.get() { t.text } else { t.text_muted }
        }))
}

/// Compact borderless ghost toolbar button whose vector [`Icon`] updates reactively
/// (e.g. a Dark/Light/High-Contrast theme toggle button).
pub fn tool_button_reactive(
    theme: Theme,
    kind: impl Fn() -> Icon + 'static,
    accessible_label: impl Into<String>,
    on_click: impl Fn() + 'static,
) -> View {
    let hovered = create_signal(false);
    row()
        .w(28.0)
        .h(28.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(accessible_label)
        .bind_bg(move || Color::TRANSPARENT)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_style_from(
            move || {
                let t = theme.get();
                if t.high_contrast {
                    (1.0, t.border)
                } else {
                    (0.0, Color::TRANSPARENT)
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| hovered.set(h))
        .on_click(on_click)
        .child(icon_reactive(15.0, kind, move || {
            let t = theme.get();
            if hovered.get() { t.text } else { t.text_muted }
        }))
}

/// Toggleable ghost toolbar button rendering a pure-vector [`Icon`] with subtle active tint.
pub fn tool_button_toggle(
    theme: Theme,
    kind: Icon,
    accessible_label: impl Into<String>,
    active: impl Fn() -> bool + 'static,
    on_click: impl Fn() + 'static,
) -> View {
    let active_rc: Rc<dyn Fn() -> bool> = Rc::new(active);
    let act_bg = Rc::clone(&active_rc);
    let act_icon = active_rc;
    let hovered = create_signal(false);
    row()
        .w(28.0)
        .h(28.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(accessible_label)
        .bind_bg(move || {
            let t = theme.get();
            if act_bg() {
                t.surface_elevated
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_active_bg(move || theme.get().surface_active)
        .bind_style_from(
            move || {
                let t = theme.get();
                if t.high_contrast {
                    (1.0, t.border)
                } else {
                    (0.0, Color::TRANSPARENT)
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| hovered.set(h))
        .on_click(on_click)
        .child(icon_colored(kind, 15.0, move || {
            let t = theme.get();
            if act_icon() || hovered.get() {
                t.text
            } else {
                t.text_muted.with_alpha(0.75)
            }
        }))
}

/// Compact semantic status pill / badge with [`crate::UiSkin`] and widget override support.
pub fn badge(theme: Theme, label: impl Into<String>, accent: bool) -> View {
    let lbl_for_content = label.into();
    row()
        .px(7.0)
        .py(4.5)
        .rounded(999.0)
        .align_center()
        .justify_center()
        .bind_style_from(
            move || {
                let t = theme.get();
                let bg = if accent {
                    t.accent.mix_oklab(t.surface_elevated, 0.80)
                } else {
                    t.surface_elevated
                };
                let border = if t.high_contrast {
                    (1.0, if accent { t.accent } else { t.border })
                } else {
                    (0.0, Color::TRANSPARENT)
                };
                (theme.surface_recipe(SurfaceRole::Badge), bg, border)
            },
            |(recipe, bg, border), s| {
                if let Some(r) = recipe {
                    r.apply_to_style(s, bg, border, Some(999.0), None);
                } else {
                    s.set_bg_color(bg);
                    s.set_backdrop_blur(None);
                    s.border_width = border.0;
                    s.border_color = border.1;
                    s.corners = Corners::all(999.0);
                    s.set_shadow(None);
                }
            },
        )
        .bind_children_eq(
            move || {
                let reg = theme.widgets_signal().get();
                (reg.revision(), reg.has("badge"))
            },
            move |(_, has_override)| {
                if has_override {
                    let t = theme.get_untracked();
                    let tone = if accent { t.accent } else { t.text_muted };
                    if let Some(custom) = theme.render_widget_override(
                        "badge",
                        WidgetSlotProps::Badge {
                            label: lbl_for_content.clone(),
                            tone_color: tone,
                        },
                    ) {
                        return vec![custom];
                    }
                }
                vec![
                    text(lbl_for_content.clone())
                        .font_size(11.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            if accent { t.accent } else { t.text_muted }
                        }),
                ]
            },
        )
}

// =========================================================================
// Form Controls (Persistent Label, Hint Above Input, :user-invalid Validation)
