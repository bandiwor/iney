//! Interactive input and selection controls: segmented controls, filter chips, search inputs,
//! number steppers, pagination bars, and star ratings.

use std::rc::Rc;

use iney_core::{
    ReducedMotionBehavior, Role, SpringConfig, View, row, text, text_input, text_reactive,
    use_spring_with_reduced_motion,
};
use iney_math::Color;
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_reactive::Signal;
use iney_text::TextWrap;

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
                        selected.update(|cur| *cur = ((*cur).min(count - 1) + 1) % count);
                        true
                    }
                    Key::ArrowLeft => {
                        selected.update(|cur| *cur = ((*cur).min(count - 1) + count - 1) % count);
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
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .rounded(8.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(icon_muted(theme, Icon::Search, 14.0))
        .child(
            text_input(ph)
                .flex_grow(1.0)
                .min_w(0.0)
                .h_full()
                .font_size(13.0)
                .trim_text_box()
                .clip()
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
    let (min, max) = if min <= max { (min, max) } else { (max, min) };
    let step = step.max(1);
    let label_str = label.into();
    let handle_step_key = move |k: Key| match k {
        Key::ArrowDown | Key::ArrowLeft => {
            value.update(|v| *v = v.saturating_sub(step).clamp(min, max));
            true
        }
        Key::ArrowUp | Key::ArrowRight => {
            value.update(|v| *v = v.saturating_add(step).clamp(min, max));
            true
        }
        _ => false,
    };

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
                        .on_click(move || {
                            value.update(|v| *v = v.saturating_sub(step).clamp(min, max));
                        })
                        .on_key(move |k, _| handle_step_key(k))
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
                        .on_click(move || {
                            value.update(|v| *v = v.saturating_add(step).clamp(min, max));
                        })
                        .on_key(move |k, _| handle_step_key(k))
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
            .on_click(move || page.update(|p| *p = p.saturating_add(1).min(total)))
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
                        value.update(|v| *v = v.saturating_add(1).min(max_stars));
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
