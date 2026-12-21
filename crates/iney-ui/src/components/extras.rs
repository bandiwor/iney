//! Extended rich UI components: segmented controls, filter chips, search inputs, number steppers,
//! avatars with status badges, inline alert callouts, breadcrumbs, pagination, star ratings,
//! stat cards, dividers, keyboard keycaps, and a top-layer `Ctrl+K` command palette.

use std::rc::Rc;

use iney_core::{
    Align, FocusHandle, Justify, ReducedMotionBehavior, Role, SpringConfig, View, col,
    modal_dialog, row, stack, text, text_input, text_reactive, use_entry_spring,
    use_spring_with_reduced_motion,
};
use iney_math::{Color, Edges, Transform2D};
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_text::TextWrap;

use crate::components::buttons::icon_button;
use crate::components::feedback::ToastTone;
use crate::icons::{Icon, icon_muted};
use crate::theme::Theme;

/// Compact segmented control with spring-blended active pill and keyboard `ArrowLeft`/`ArrowRight`.
pub fn segmented_control(theme: Theme, options: &[&str], selected: Signal<usize>) -> View {
    let count = options.len().max(1);
    let mut container = row()
        .p(3.0)
        .gap(3.0)
        .rounded(10.0)
        .align_center()
        .role(Role::TabList)
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle);

    for (idx, opt) in options.iter().enumerate() {
        let label = (*opt).to_owned();
        let initial = if selected.get_untracked() == idx {
            1.0
        } else {
            0.0
        };
        let active_p = use_spring_with_reduced_motion(
            initial,
            SpringConfig::SNAPPY,
            ReducedMotionBehavior::GentleFade,
            move || theme.get().reduced_motion,
            move || if selected.get() == idx { 1.0 } else { 0.0 },
        );
        container = container.child(
            row()
                .px(12.0)
                .py(6.0)
                .rounded(7.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Tab)
                .aria_label(label.clone())
                .bind_hover_bg(move || {
                    let t = theme.get();
                    if selected.get() == idx {
                        t.accent_hover
                    } else {
                        t.surface_hover
                    }
                })
                .bind_active_bg(move || {
                    let t = theme.get();
                    if selected.get() == idx {
                        t.accent.mix_oklab(Color::BLACK, 0.14)
                    } else {
                        t.surface_active
                    }
                })
                .bind_bg(move || {
                    let t = theme.get();
                    let p = active_p.get().clamp(0.0, 1.0);
                    if p <= 0.01 {
                        Color::TRANSPARENT
                    } else {
                        t.surface.mix_oklab(t.accent, p)
                    }
                })
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || selected.set(idx))
                .on_key(move |key, _| match key {
                    Key::ArrowRight => {
                        selected.set((idx + 1) % count);
                        true
                    }
                    Key::ArrowLeft => {
                        selected.set((idx + count - 1) % count);
                        true
                    }
                    _ => false,
                })
                .child(
                    text(label)
                        .font_size(12.5)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            t.text_muted
                                .mix_oklab(t.accent_fg, active_p.get().clamp(0.0, 1.0))
                        }),
                ),
        );
    }

    row().child(container)
}

/// Interactive selectable filter chip / removable tag with smooth `OKLab` color spring.
pub fn chip(
    theme: Theme,
    label: impl Into<String>,
    selected: Signal<bool>,
    on_remove: Option<Rc<dyn Fn()>>,
) -> View {
    let label_str = label.into();
    let initial = if selected.get_untracked() { 1.0 } else { 0.0 };
    let sel_p = use_spring_with_reduced_motion(
        initial,
        SpringConfig::SNAPPY,
        ReducedMotionBehavior::GentleFade,
        move || theme.get().reduced_motion,
        move || if selected.get() { 1.0 } else { 0.0 },
    );

    let mut pill = row()
        .px(11.0)
        .py(5.0)
        .gap(6.0)
        .rounded(999.0)
        .align_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(label_str.clone())
        .bind_hover_bg(move || {
            let t = theme.get();
            if selected.get() {
                t.accent.mix_oklab(t.surface_hover, 0.62)
            } else {
                t.surface_hover
            }
        })
        .bind_active_bg(move || theme.get().surface_active)
        .bind_bg(move || {
            let t = theme.get();
            let active_tint = t.accent.mix_oklab(t.surface_elevated, 0.72);
            t.surface_elevated
                .mix_oklab(active_tint, sel_p.get().clamp(0.0, 1.0))
        })
        .bind_border(1.0, move || {
            let t = theme.get();
            t.border_subtle
                .mix_oklab(t.accent, sel_p.get().clamp(0.0, 1.0))
        })
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || selected.update(|v| *v = !*v))
        .child(
            text_reactive(move || {
                if selected.get() {
                    String::from("✓")
                } else {
                    String::new()
                }
            })
            .visible_when(move || selected.get())
            .font_size(11.5)
            .font_weight(700)
            .trim_text_box()
            .bind_text_color(move || theme.get().accent),
        )
        .child(
            text(label_str)
                .font_size(12.5)
                .font_weight(600)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .bind_text_color(move || {
                    let t = theme.get();
                    let sel_ink = if t.scheme == ColorScheme::Light {
                        t.accent
                    } else {
                        t.text
                    };
                    t.text.mix_oklab(sel_ink, sel_p.get().clamp(0.0, 1.0))
                }),
        );

    if let Some(remove_cb) = on_remove {
        pill = pill.child(
            row()
                .w(18.0)
                .h(18.0)
                .rounded(9.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Remove chip")
                .bind_hover_bg(move || theme.get().surface_active)
                .on_click(move || remove_cb())
                .child(
                    text("×")
                        .font_size(12.0)
                        .font_weight(700)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted),
                ),
        );
    }

    pill
}

/// Compact search input with crisp pure-vector search icon, controlled reactive value, and clear.
pub fn search_input(theme: Theme, placeholder: impl Into<String>, query: Signal<String>) -> View {
    let ph = placeholder.into();
    row()
        .w_full()
        .px(10.0)
        .py(6.5)
        .gap(8.0)
        .rounded(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(icon_muted(theme, Icon::Search, 14.0))
        .child(
            text_input(ph)
                .flex_grow(1.0)
                .font_size(13.0)
                .aria_label("Search")
                .bind_text(move || query.get())
                .bind_text_color(move || theme.get().text)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_text_change(move |txt| query.set(txt.to_owned())),
        )
        .child(
            row()
                .w(20.0)
                .h(20.0)
                .rounded(10.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Clear search")
                .visible_when(move || !query.get().is_empty())
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .on_click(move || query.set(String::new()))
                .child(icon_muted(theme, Icon::Close, 11.5)),
        )
}

/// Tactile numeric stepper (`−` / tabular value / `+`) with min/max clamping and keyboard stepping.
pub fn number_stepper(
    theme: Theme,
    label: impl Into<String>,
    value: Signal<i32>,
    min: i32,
    max: i32,
    step: i32,
) -> View {
    let step = step.max(1);
    let label_str = label.into();
    row()
        .w_full()
        .gap(12.0)
        .flex_wrap()
        .align_center()
        .justify_between()
        .child(
            text(label_str)
                .font_size(13.0)
                .font_weight(600)
                .bind_text_color(move || theme.get().text),
        )
        .child(
            row()
                .p(2.0)
                .gap(4.0)
                .rounded(10.0)
                .align_center()
                .bind_bg(move || theme.get().surface)
                .bind_border(1.0, move || theme.get().border_subtle)
                .child(
                    row()
                        .w(28.0)
                        .h(28.0)
                        .rounded(7.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Decrease value")
                        .bind_opacity(move || if value.get() <= min { 0.4 } else { 1.0 })
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_active_bg(move || theme.get().surface_active)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || value.update(|v| *v = (*v - step).clamp(min, max)))
                        .on_key(move |k, _| match k {
                            Key::ArrowDown | Key::ArrowLeft => {
                                value.update(|v| *v = (*v - step).clamp(min, max));
                                true
                            }
                            Key::ArrowUp | Key::ArrowRight => {
                                value.update(|v| *v = (*v + step).clamp(min, max));
                                true
                            }
                            _ => false,
                        })
                        .child(
                            text("−")
                                .font_size(14.0)
                                .font_weight(700)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text),
                        ),
                )
                .child(
                    row().min_w(42.0).justify_center().child(
                        text_reactive(move || format!("{}", value.get()))
                            .font_size(13.0)
                            .font_weight(700)
                            .font_family("monospace")
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text),
                    ),
                )
                .child(
                    row()
                        .w(28.0)
                        .h(28.0)
                        .rounded(7.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Increase value")
                        .bind_opacity(move || if value.get() >= max { 0.4 } else { 1.0 })
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_active_bg(move || theme.get().surface_active)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || value.update(|v| *v = (*v + step).clamp(min, max)))
                        .child(
                            text("+")
                                .font_size(14.0)
                                .font_weight(700)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text),
                        ),
                ),
        )
}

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
pub fn breadcrumb(theme: Theme, items: Vec<(String, Rc<dyn Fn()>)>) -> View {
    let last_idx = items.len().saturating_sub(1);
    let mut trail = row().gap(3.0).align_center().flex_wrap();
    for (idx, (label, on_click)) in items.into_iter().enumerate() {
        let is_current = idx == last_idx;
        if is_current {
            trail = trail.child(
                text(label)
                    .font_size(12.0)
                    .font_weight(600)
                    .px(5.0)
                    .py(2.0)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
            );
        } else {
            trail = trail
                .child(
                    row()
                        .px(5.0)
                        .py(2.0)
                        .rounded(5.0)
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
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text_muted),
                        ),
                )
                .child(icon_muted(theme, Icon::ChevronRight, 11.0));
        }
    }
    trail
}

/// Compact pagination control (`‹` / numbered pills / `›`) with spring-blended active highlight.
pub fn pagination(theme: Theme, page: Signal<usize>, total_pages: usize) -> View {
    let total = total_pages.max(1);
    let mut bar = row().gap(4.0).align_center();

    bar = bar.child(
        row()
            .w(30.0)
            .h(30.0)
            .rounded(8.0)
            .align_center()
            .justify_center()
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .aria_label("Previous page")
            .bind_opacity(move || if page.get() <= 1 { 0.4 } else { 1.0 })
            .bind_bg(move || theme.get().surface_elevated)
            .bind_hover_bg(move || theme.get().surface_hover)
            .bind_active_bg(move || theme.get().surface_active)
            .bind_border(1.0, move || theme.get().border_subtle)
            .bind_focus_ring(move || theme.get().focus_ring)
            .on_click(move || page.update(|p| *p = p.saturating_sub(1).max(1)))
            .child(
                text("‹")
                    .font_size(14.0)
                    .font_weight(700)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
            ),
    );

    for num in 1..=total {
        let initial = if page.get_untracked() == num {
            1.0
        } else {
            0.0
        };
        let active_p = use_spring_with_reduced_motion(
            initial,
            SpringConfig::SNAPPY,
            ReducedMotionBehavior::GentleFade,
            move || theme.get().reduced_motion,
            move || if page.get() == num { 1.0 } else { 0.0 },
        );
        bar = bar.child(
            row()
                .w(30.0)
                .h(30.0)
                .rounded(8.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Page {num}"))
                .bind_bg(move || {
                    let t = theme.get();
                    t.surface_elevated
                        .mix_oklab(t.accent, active_p.get().clamp(0.0, 1.0))
                })
                .bind_hover_bg(move || {
                    let t = theme.get();
                    if page.get() == num {
                        t.accent_hover
                    } else {
                        t.surface_hover
                    }
                })
                .bind_active_bg(move || theme.get().surface_active)
                .bind_border(1.0, move || {
                    let t = theme.get();
                    t.border_subtle
                        .mix_oklab(t.accent, active_p.get().clamp(0.0, 1.0))
                })
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || page.set(num))
                .child(
                    text(format!("{num}"))
                        .font_size(12.5)
                        .font_weight(650)
                        .font_family("monospace")
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            t.text
                                .mix_oklab(t.accent_fg, active_p.get().clamp(0.0, 1.0))
                        }),
                ),
        );
    }

    bar = bar.child(
        row()
            .w(30.0)
            .h(30.0)
            .rounded(8.0)
            .align_center()
            .justify_center()
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .aria_label("Next page")
            .bind_opacity(move || if page.get() >= total { 0.4 } else { 1.0 })
            .bind_bg(move || theme.get().surface_elevated)
            .bind_hover_bg(move || theme.get().surface_hover)
            .bind_active_bg(move || theme.get().surface_active)
            .bind_border(1.0, move || theme.get().border_subtle)
            .bind_focus_ring(move || theme.get().focus_ring)
            .on_click(move || page.update(|p| *p = (*p + 1).min(total)))
            .child(
                text("›")
                    .font_size(14.0)
                    .font_weight(700)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
            ),
    );

    bar
}

/// Interactive star rating bar (`★` / `☆`) with reactive hover states and keyboard navigation.
pub fn rating(theme: Theme, label: impl Into<String>, value: Signal<u8>, max: u8) -> View {
    let max_stars = max.max(1);
    let label_str = label.into();
    let mut stars = row().gap(4.0).align_center();
    for idx in 1..=max_stars {
        stars = stars.child(
            row()
                .w(28.0)
                .h(28.0)
                .rounded(7.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("{idx} of {max_stars} stars"))
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || value.set(idx))
                .on_key(move |k, _| match k {
                    Key::ArrowRight | Key::ArrowUp => {
                        value.update(|v| *v = (*v + 1).min(max_stars));
                        true
                    }
                    Key::ArrowLeft | Key::ArrowDown => {
                        value.update(|v| *v = v.saturating_sub(1).max(1));
                        true
                    }
                    _ => false,
                })
                .child(
                    text_reactive(move || {
                        if value.get() >= idx {
                            String::from("★")
                        } else {
                            String::from("☆")
                        }
                    })
                    .font_size(17.0)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if value.get() >= idx {
                            t.warning
                        } else {
                            t.border
                        }
                    }),
                ),
        );
    }

    row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .align_center()
        .child(
            text(label_str)
                .font_size(13.0)
                .font_weight(600)
                .bind_text_color(move || theme.get().text),
        )
        .child(stars)
        .child(
            text_reactive(move || format!("{}/{}", value.get(), max_stars))
                .font_size(12.0)
                .font_family("monospace")
                .bind_text_color(move || theme.get().text_muted),
        )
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
        .py(2.0)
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

/// Action entry displayed inside a [`command_palette`] or [`command_palette_dynamic`].
#[derive(Clone)]
pub struct CommandItem {
    pub title: String,
    pub category: String,
    pub shortcut: Option<String>,
    pub on_run: Rc<dyn Fn()>,
}

impl CommandItem {
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        category: impl Into<String>,
        shortcut: Option<&str>,
        on_run: impl Fn() + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            category: category.into(),
            shortcut: shortcut.map(str::to_owned),
            on_run: Rc::new(on_run),
        }
    }
}

impl std::fmt::Debug for CommandItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandItem")
            .field("title", &self.title)
            .field("category", &self.category)
            .field("shortcut", &self.shortcut)
            .finish_non_exhaustive()
    }
}

fn filter_command_indices(commands: &[CommandItem], raw_query: &str) -> Vec<usize> {
    let q = raw_query.trim().to_lowercase();
    if q.is_empty() {
        return (0..commands.len()).collect();
    }
    commands
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| {
            let t = c.title.to_lowercase();
            let cat = c.category.to_lowercase();
            (t.contains(&q) || cat.contains(&q)).then_some(idx)
        })
        .collect()
}

/// Top-layer `Ctrl+K`-style command palette with spring entry motion, live filtering,
/// keyboard `ArrowUp`/`ArrowDown`/`Enter` execution, auto-focusing search input,
/// shortcut keycaps, and automatic light-dismiss (`Escape` or backdrop click).
pub fn command_palette(theme: Theme, open: Signal<bool>, commands: Vec<CommandItem>) -> View {
    let cmds = create_signal(commands);
    command_palette_dynamic(theme, open, cmds)
}

/// Dynamic reactive variant of [`command_palette`] whose command list can update live as open
/// files, buffers, or workspace actions change.
pub fn command_palette_dynamic(
    theme: Theme,
    open: Signal<bool>,
    commands: Signal<Vec<CommandItem>>,
) -> View {
    let query = create_signal(String::new());
    let selected = create_signal(0_usize);
    let search_focus = FocusHandle::new();

    create_effect(move || {
        if open.get() {
            selected.set(0);
            search_focus.focus();
        } else {
            query.set(String::new());
            selected.set(0);
        }
    });
    create_effect(move || {
        let _ = query.get();
        selected.set(0);
    });

    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    let list = col()
        .w_full()
        .max_h(340.0)
        .overflow(iney_core::Overflow::ScrollY)
        .gap(4.0)
        .bind_children(
            move || (commands.get(), query.get()),
            move |(cmds, q)| {
                let matches = filter_command_indices(&cmds, &q);
                if matches.is_empty() {
                    return vec![
                        row().w_full().py(14.0).justify_center().child(
                            text("No matching commands")
                                .font_size(13.0)
                                .bind_text_color(move || theme.get().text_muted),
                        ),
                    ];
                }
                matches
                    .into_iter()
                    .enumerate()
                    .map(|(vis_idx, cmd_idx)| {
                        let item = cmds[cmd_idx].clone();
                        let on_run = Rc::clone(&item.on_run);
                        let mut row_view = row()
                            .w_full()
                            .px(11.0)
                            .py(8.0)
                            .gap(12.0)
                            .rounded(9.0)
                            .align_center()
                            .justify_between()
                            .cursor(CursorShape::Pointer)
                            .role(Role::MenuItem)
                            .aria_label(item.title.clone())
                            .bind_bg(move || {
                                let t = theme.get();
                                if selected.get() == vis_idx {
                                    t.accent.with_alpha(0.18)
                                } else {
                                    Color::TRANSPARENT
                                }
                            })
                            .bind_hover_bg(move || theme.get().surface_hover)
                            .bind_active_bg(move || theme.get().surface_active)
                            .bind_focus_ring(move || theme.get().focus_ring)
                            .on_click(move || {
                                open.set(false);
                                on_run();
                            })
                            .child(
                                row()
                                    .gap(8.0)
                                    .align_center()
                                    .child(
                                        text(item.title)
                                            .font_size(13.5)
                                            .font_weight(600)
                                            .bind_text_color(move || theme.get().text),
                                    )
                                    .child(
                                        text(item.category)
                                            .font_size(11.5)
                                            .bind_text_color(move || theme.get().text_muted),
                                    ),
                            );
                        if let Some(sc) = item.shortcut {
                            row_view = row_view.child(kbd(theme, sc));
                        }
                        row_view
                    })
                    .collect()
            },
        );

    let search_bar = row()
        .w_full()
        .px(11.0)
        .py(8.0)
        .gap(9.0)
        .rounded(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(icon_muted(theme, Icon::Search, 15.0))
        .child(
            text_input("Type a command, file, or category...")
                .focus_handle(search_focus)
                .flex_grow(1.0)
                .font_size(13.5)
                .aria_label("Command palette search")
                .bind_text(move || query.get())
                .bind_text_color(move || theme.get().text)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_text_change(move |txt| query.set(txt.to_owned()))
                .on_key(move |key, _| match key {
                    Key::ArrowDown => {
                        let count = commands.with_untracked(|cmds| {
                            filter_command_indices(cmds, &query.get_untracked()).len()
                        });
                        if count > 0 {
                            selected.update(|s| *s = (*s + 1) % count);
                        }
                        true
                    }
                    Key::ArrowUp => {
                        let count = commands.with_untracked(|cmds| {
                            filter_command_indices(cmds, &query.get_untracked()).len()
                        });
                        if count > 0 {
                            selected.update(|s| *s = (*s + count - 1) % count);
                        }
                        true
                    }
                    _ => false,
                })
                .on_submit(move |_| {
                    let runner = commands.with_untracked(|cmds| {
                        let matches = filter_command_indices(cmds, &query.get_untracked());
                        let idx = selected
                            .get_untracked()
                            .min(matches.len().saturating_sub(1));
                        matches.get(idx).map(|&ci| Rc::clone(&cmds[ci].on_run))
                    });
                    if let Some(cb) = runner {
                        open.set(false);
                        cb();
                    }
                }),
        );

    modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .bind_modal_scrim(move || {
            let scrim = theme.get().scrim;
            let p = entry.get().clamp(0.0, 1.0);
            scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
        })
        .bind_opacity(move || 0.82 + 0.18 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * -6.0)
            }
        })
        .on_dismiss(move || open.set(false))
        .w(520.0)
        .max_w(580.0)
        .p(14.0)
        .gap(10.0)
        .rounded(12.0)
        .shadow(30.0, 12.0, Color::BLACK.with_alpha(0.45))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            row()
                .w_full()
                .align_center()
                .justify_between()
                .child(
                    text("Command Palette")
                        .font_size(15.0)
                        .font_weight(700)
                        .text_wrap(TextWrap::Balance)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    row()
                        .gap(6.0)
                        .align_center()
                        .child(kbd(theme, "↑↓"))
                        .child(kbd(theme, "Enter"))
                        .child(kbd(theme, "Esc")),
                ),
        )
        .child(search_bar)
        .child(divider(theme, None))
        .child(list)
}
