//! Accessible form controls: validated fields, text areas, checkboxes, switches, radios, sliders, selects.

use std::rc::Rc;

use iney_core::{
    AnchorPlacement, Length, LivePoliteness, NodeId, ReducedMotionBehavior, Role, SpringConfig,
    View, col, dynamic_view, popover, row, stack, text, text_input, text_reactive,
    use_entry_spring, use_spring_with_reduced_motion,
};
use iney_math::{Color, Edges, Point, Rect, Transform2D};
use iney_platform::{CursorShape, Key};
use iney_reactive::{Signal, create_effect, create_signal};

use crate::skin::SurfaceRole;
use crate::theme::Theme;
use crate::widgets::WidgetSlotProps;

/// Validated text field following Modern Web Guidance (`:user-invalid` / `:user-valid`):
/// shows validation errors only after the user blurs or submits a modified field, clears
/// immediately once corrected, syncs `aria-invalid`, and pairs color with a `⚠` cue.
pub fn field_input(
    theme: Theme,
    label: impl Into<String>,
    hint: Option<&str>,
    placeholder: impl Into<String>,
    value: Signal<String>,
    validator: impl Fn(&str) -> Option<String> + 'static,
) -> View {
    let touched = create_signal(false);
    let committed = create_signal(false);
    let validator = Rc::new(validator);
    let validator_err = Rc::clone(&validator);
    let validator_border = Rc::clone(&validator);
    let validator_vis = Rc::clone(&validator);
    let validator_invalid = Rc::clone(&validator);
    let label_str = label.into();

    let mut wrapper = col().w_full().gap(5.0).child(
        text(label_str.clone())
            .font_size(13.0)
            .font_weight(600)
            .bind_text_color(move || theme.get().text),
    );

    if let Some(hint_text) = hint {
        wrapper = wrapper.child(
            text(hint_text)
                .font_size(12.0)
                .bind_text_color(move || theme.get().text_muted),
        );
    }

    let input = text_input(placeholder)
        .w_full()
        .px(12.0)
        .py(9.0)
        .rounded(10.0)
        .font_size(14.0)
        .aria_label(label_str)
        .bind_text(move || value.get())
        .bind_invalid(move || committed.get() && validator_invalid(&value.get()).is_some())
        .bind_bg(move || theme.get().surface_elevated)
        .bind_text_color(move || theme.get().text)
        .bind_focus_ring(move || theme.get().focus_ring)
        .bind_style_from(
            move || {
                let t = theme.get();
                let is_committed = committed.get();
                let is_touched = touched.get();
                let has_err = validator_border(&value.get()).is_some();
                if is_committed && has_err {
                    (1.5, t.danger)
                } else if is_committed && is_touched && !has_err {
                    (1.5, t.success)
                } else {
                    (t.border_width(), t.border_subtle)
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .on_text_change(move |txt| {
            touched.set(true);
            value.set(txt.to_owned());
        })
        .on_blur(move || {
            if touched.get_untracked() {
                committed.set(true);
            }
        })
        .on_submit(move |_| {
            touched.set(true);
            committed.set(true);
        });

    let err_view = text_reactive(move || {
        if !committed.get() {
            return String::new();
        }
        validator_err(&value.get())
            .map(|msg| format!("⚠ {msg}"))
            .unwrap_or_default()
    })
    .visible_when(move || committed.get() && validator_vis(&value.get()).is_some())
    .font_size(12.0)
    .live(LivePoliteness::Polite)
    .bind_text_color(move || theme.get().danger);

    wrapper.child(input).child(err_view)
}

/// Multi-line text area built with persistent label, hint above input, and generous vertical space.
pub fn text_area(
    theme: Theme,
    label: impl Into<String>,
    hint: Option<&str>,
    placeholder: impl Into<String>,
    value: Signal<String>,
) -> View {
    let label_str = label.into();
    let mut wrapper = col().w_full().gap(5.0).child(
        text(label_str.clone())
            .font_size(13.0)
            .font_weight(600)
            .bind_text_color(move || theme.get().text),
    );
    if let Some(hint_text) = hint {
        wrapper = wrapper.child(
            text(hint_text)
                .font_size(12.0)
                .bind_text_color(move || theme.get().text_muted),
        );
    }
    wrapper.child(
        text_input(placeholder)
            .multiline(true)
            .w_full()
            .min_h(82.0)
            .px(12.0)
            .py(10.0)
            .rounded(10.0)
            .font_size(14.0)
            .aria_label(label_str)
            .bind_text(move || value.get())
            .bind_bg(move || theme.get().surface_elevated)
            .bind_text_color(move || theme.get().text)
            .bind_border(1.0, move || theme.get().border_subtle)
            .bind_focus_ring(move || theme.get().focus_ring)
            .on_text_change(move |txt| value.set(txt.to_owned())),
    )
}

/// Accessible checkbox with keyboard (`Space`/`Enter`), pointer toggling, and smooth `OKLab` fill transition.
pub fn checkbox(theme: Theme, label: impl Into<String>, checked: Signal<bool>) -> View {
    let label_str = label.into();
    let initial = if checked.get_untracked() { 1.0 } else { 0.0 };
    let progress = use_spring_with_reduced_motion(
        initial,
        SpringConfig::SNAPPY,
        ReducedMotionBehavior::GentleFade,
        move || theme.get().reduced_motion,
        move || if checked.get() { 1.0 } else { 0.0 },
    );
    row()
        .gap(10.0)
        .align_center()
        .py(4.0)
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Checkbox)
        .aria_label(label_str.clone())
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || checked.update(|v| *v = !*v))
        .on_key(move |key, _| {
            if matches!(key, Key::Space | Key::Character(' ') | Key::Enter) {
                checked.update(|v| *v = !*v);
                true
            } else {
                false
            }
        })
        .child(
            row()
                .w(20.0)
                .h(20.0)
                .rounded(5.0)
                .align_center()
                .justify_center()
                .bind_bg(move || {
                    let t = theme.get();
                    t.surface_elevated
                        .mix_oklab(t.accent, progress.get().clamp(0.0, 1.0))
                })
                .bind_border(1.2, move || {
                    let t = theme.get();
                    t.border.mix_oklab(t.accent, progress.get().clamp(0.0, 1.0))
                })
                .child(
                    text_reactive(move || {
                        if checked.get() || progress.get() > 0.25 {
                            String::from("✓")
                        } else {
                            String::new()
                        }
                    })
                    .font_size(12.5)
                    .font_weight(700)
                    .trim_text_box()
                    .bind_opacity(move || progress.get().clamp(0.0, 1.0))
                    .bind_text_color(move || theme.get().accent_fg),
                ),
        )
        .child(
            text(label_str)
                .font_size(14.0)
                .bind_text_color(move || theme.get().text),
        )
}

/// Accessible toggle switch with spring-animated thumb sliding and perceptual `OKLab` color blend.
pub fn switch(theme: Theme, label: impl Into<String>, on: Signal<bool>) -> View {
    let label_str = label.into();
    let initial = if on.get_untracked() { 1.0 } else { 0.0 };
    let pos = use_spring_with_reduced_motion(
        initial,
        SpringConfig::SNAPPY,
        ReducedMotionBehavior::InstantFinalState,
        move || theme.get().reduced_motion,
        move || if on.get() { 1.0 } else { 0.0 },
    );
    let lbl_for_vis = label_str.clone();
    let visual = dynamic_view(
        move || {
            let reg = theme.widgets_signal().get();
            (reg.revision(), reg.has("switch"))
        },
        move |(_, has_override)| {
            if has_override
                && let Some(custom) = theme.render_widget_override(
                    "switch",
                    WidgetSlotProps::Switch {
                        label: lbl_for_vis.clone(),
                        checked: on,
                    },
                )
            {
                return custom;
            }
            let track = row()
                .w(44.0)
                .h(24.0)
                .px(4.0)
                .rounded(12.0)
                .align_center()
                .bind_style_from(
                    move || {
                        let t = theme.get();
                        let p = pos.get().clamp(0.0, 1.0);
                        (
                            theme.surface_recipe(SurfaceRole::SwitchTrack),
                            t.surface_elevated.mix_oklab(t.accent, p),
                            (1.0, t.border.mix_oklab(t.accent, p)),
                        )
                    },
                    |(recipe, bg, border), s| {
                        if let Some(r) = recipe {
                            r.apply_to_style(s, bg, border, Some(12.0), None);
                        } else {
                            s.set_bg_color(bg);
                            s.set_backdrop_blur(None);
                            s.border_width = border.0;
                            s.border_color = border.1;
                        }
                    },
                )
                .child(
                    row()
                        .w(16.0)
                        .h(16.0)
                        .rounded(8.0)
                        .bind_bg(move || {
                            let t = theme.get();
                            t.text.mix_oklab(t.accent_fg, pos.get().clamp(0.0, 1.0))
                        })
                        .bind_transform(move || {
                            Transform2D::translate(pos.get().clamp(0.0, 1.0) * 20.0, 0.0)
                        }),
                );
            if lbl_for_vis.is_empty() {
                track
            } else {
                row().gap(10.0).align_center().child(track).child(
                    text(lbl_for_vis.clone())
                        .font_size(14.0)
                        .bind_text_color(move || theme.get().text),
                )
            }
        },
    );
    row()
        .align_center()
        .py(4.0)
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Switch)
        .aria_label(label_str)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || on.update(|v| *v = !*v))
        .on_key(move |key, _| {
            if matches!(key, Key::Space | Key::Character(' ') | Key::Enter) {
                on.update(|v| *v = !*v);
                true
            } else {
                false
            }
        })
        .child(visual)
}

/// Accessible single-selection radio group.
pub fn radio_group(theme: Theme, options: &[&str], selected: Signal<usize>) -> View {
    let mut group = col().gap(6.0);
    for (idx, opt) in options.iter().enumerate() {
        let label_str = (*opt).to_owned();
        group = group.child(
            row()
                .gap(10.0)
                .align_center()
                .py(4.0)
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(label_str.clone())
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || selected.set(idx))
                .child(
                    row()
                        .w(20.0)
                        .h(20.0)
                        .rounded(10.0)
                        .align_center()
                        .justify_center()
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_style_from(
                            move || {
                                let t = theme.get();
                                if selected.get() == idx {
                                    (2.0, t.accent)
                                } else {
                                    (t.border_width().max(1.2), t.border)
                                }
                            },
                            |(w, c), s| {
                                s.border_width = w;
                                s.border_color = c;
                            },
                        )
                        .child(
                            row()
                                .w(10.0)
                                .h(10.0)
                                .rounded(5.0)
                                .visible_when(move || selected.get() == idx)
                                .bind_bg(move || theme.get().accent),
                        ),
                )
                .child(
                    text(label_str)
                        .font_size(14.0)
                        .bind_text_color(move || theme.get().text),
                ),
        );
    }
    group
}

fn decimal_places_for_step(step: f32) -> usize {
    if !step.is_finite() || step <= 0.0 {
        return 2;
    }
    if (step - step.round()).abs() < 1e-6 {
        return 0;
    }
    let formatted = format!("{step:.4}");
    formatted
        .split_once('.')
        .map_or(0, |(_, frac)| frac.trim_end_matches('0').len())
}

/// Interactive range slider supporting click, continuous hold-and-drag scrubbing (even when the
/// pointer drifts off-track), visible high-contrast thumb, step-aware value formatting, and full
/// keyboard navigation (`Arrow*`, `PageUp`/`PageDown`, `Home`/`End`).
pub fn slider(
    theme: Theme,
    label: impl Into<String>,
    min: f32,
    max: f32,
    step: f32,
    value: Signal<f32>,
) -> View {
    let decimals = decimal_places_for_step(step);
    slider_with_format(theme, label, min, max, step, value, move |v| {
        if decimals == 0 {
            format!("{v:.0}")
        } else {
            format!("{v:.decimals$}")
        }
    })
}

/// Like [`slider`], with a custom reactive value formatter (e.g. `|v| format!("{v:.0}%")`).
pub fn slider_with_format(
    theme: Theme,
    label: impl Into<String>,
    min: f32,
    max: f32,
    step: f32,
    value: Signal<f32>,
    format_value: impl Fn(f32) -> String + 'static,
) -> View {
    let span = (max - min).max(f32::EPSILON);
    let step_val = if step > 0.0 { step } else { span * 0.01 };
    let thumb_sz = 20.0_f32;
    let label_str = label.into();

    let scrub = Rc::new(move |pos: Point, rect: Rect| {
        let track_span = (rect.width() - thumb_sz).max(1.0);
        let ratio = ((pos.x - (rect.left() + thumb_sz * 0.5)) / track_span).clamp(0.0, 1.0);
        let raw = min + ratio * span;
        let snapped = if step > 0.0 {
            let grid = (min + ((raw - min) / step).round() * step).clamp(min, max);
            if ratio >= 1.0 - 1e-4 || (max - raw).abs() <= (raw - grid).abs() {
                max
            } else {
                grid
            }
        } else {
            raw
        };
        value.set(snapped.clamp(min, max));
    });
    let scrub_down = Rc::clone(&scrub);
    let scrub_move = scrub;

    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .align_center()
                .child(
                    text(label_str.clone())
                        .font_size(13.0)
                        .font_weight(600)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    text_reactive(move || format_value(value.get()))
                        .font_size(12.0)
                        .font_family("monospace")
                        .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(
            stack()
                .w_full()
                .h(36.0)
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Slider)
                .aria_label(label_str)
                .focusable(true)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_pointer_down(move |pos, rect| scrub_down(pos, rect))
                .on_pointer_move(move |pos, rect| scrub_move(pos, rect))
                .on_key(move |key, _| match key {
                    Key::ArrowLeft | Key::ArrowDown => {
                        value.update(|v| *v = (*v - step_val).clamp(min, max));
                        true
                    }
                    Key::ArrowRight | Key::ArrowUp => {
                        value.update(|v| *v = (*v + step_val).clamp(min, max));
                        true
                    }
                    Key::PageDown => {
                        value.update(|v| *v = (*v - step_val * 10.0).clamp(min, max));
                        true
                    }
                    Key::PageUp => {
                        value.update(|v| *v = (*v + step_val * 10.0).clamp(min, max));
                        true
                    }
                    Key::Home => {
                        value.set(min);
                        true
                    }
                    Key::End => {
                        value.set(max);
                        true
                    }
                    _ => false,
                })
                .child(
                    row()
                        .w_full()
                        .h(8.0)
                        .rounded(4.0)
                        .clip()
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_border(1.0, move || theme.get().border)
                        .child(
                            row()
                                .h_full()
                                .rounded(4.0)
                                .bind_width(move || {
                                    let pct = ((value.get() - min) / span).clamp(0.0, 1.0);
                                    Length::Percent(pct)
                                })
                                .bind_bg(move || theme.get().accent),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .h(thumb_sz)
                        .align_center()
                        .child(row().h(1.0).bind_style_from(
                            move || ((value.get() - min) / span).clamp(0.0, 1.0),
                            |pct, s| s.flex_grow = pct.max(0.0001),
                        ))
                        .child(
                            row()
                                .w(thumb_sz)
                                .h(thumb_sz)
                                .rounded(thumb_sz * 0.5)
                                .shadow(6.0, 2.0, Color::BLACK.with_alpha(0.32))
                                .bg(Color::WHITE)
                                .bind_border(2.5, move || theme.get().accent),
                        )
                        .child(row().h(1.0).bind_style_from(
                            move || 1.0 - ((value.get() - min) / span).clamp(0.0, 1.0),
                            |rem, s| s.flex_grow = rem.max(0.0001),
                        )),
                ),
        )
}

/// Accessible Select dropdown with an anchor-positioned auto-flipping, scrollable popover menu
/// and full keyboard navigation (`ArrowUp`/`ArrowDown`/`Home`/`End`/`Enter`/`Escape`).
pub fn select(
    theme: Theme,
    label: impl Into<String>,
    options: Vec<String>,
    selected: Signal<usize>,
) -> View {
    let open = create_signal(false);
    let trigger_id: Signal<Option<NodeId>> = create_signal(None);
    let count = options.len();
    let highlighted = create_signal(selected.get_untracked().min(count.saturating_sub(1)));
    let scroll_target: Signal<Option<usize>> = create_signal(None);
    let label_str = label.into();
    let opts_display = options.clone();
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    create_effect(move || {
        if open.get() {
            let idx = highlighted.get();
            scroll_target.set(Some(idx));
        }
    });

    let mut options_scroll = iney_core::scroll_y()
        .w_full()
        .max_h(260.0)
        .gap(2.0)
        .bind_scroll_child_into_view(scroll_target);

    for (idx, opt) in options.into_iter().enumerate() {
        options_scroll = options_scroll.child(
            row()
                .w_full()
                .px(10.0)
                .py(7.0)
                .gap(14.0)
                .rounded(8.0)
                .justify_between()
                .align_center()
                .role(Role::MenuItem)
                .bind_bg(move || {
                    let t = theme.get();
                    if open.get() && highlighted.get() == idx {
                        t.accent.with_alpha(0.14)
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .on_hover(move |h| {
                    if h {
                        highlighted.set(idx);
                    }
                })
                .on_click(move || {
                    selected.set(idx);
                    highlighted.set(idx);
                    open.set(false);
                })
                .child(
                    text(opt)
                        .font_size(13.0)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    text_reactive(move || {
                        if selected.get() == idx {
                            String::from("✓")
                        } else {
                            String::new()
                        }
                    })
                    .font_size(13.0)
                    .font_weight(700)
                    .bind_text_color(move || theme.get().accent),
                ),
        );
    }

    let menu_box = popover(None, AnchorPlacement::BottomStart, 6.0, true)
        .visible_when(move || open.get())
        .bind_anchor_node(trigger_id)
        .on_dismiss(move || open.set(false))
        .min_w(220.0)
        .max_w(360.0)
        .p(6.0)
        .rounded(12.0)
        .shadow(18.0, 6.0, Color::BLACK.with_alpha(0.35))
        .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * -3.0)
            }
        })
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border)
        .child(options_scroll);

    col()
        .w_full()
        .gap(5.0)
        .child(
            text(label_str.clone())
                .font_size(13.0)
                .font_weight(600)
                .bind_text_color(move || theme.get().text),
        )
        .child(
            row()
                .capture_id(move |id| trigger_id.set(Some(id)))
                .w_full()
                .px(12.0)
                .py(9.0)
                .rounded(10.0)
                .align_center()
                .justify_between()
                .role(Role::Button)
                .aria_label(label_str)
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .bind_bg(move || theme.get().surface_elevated)
                .bind_border(1.0, move || theme.get().border_subtle)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || {
                    let next = !open.get_untracked();
                    if next && count > 0 {
                        let cur = selected.get_untracked().min(count - 1);
                        highlighted.set(cur);
                    }
                    open.set(next);
                })
                .on_key(move |key, _| {
                    if count == 0 {
                        return false;
                    }
                    let is_open = open.get_untracked();
                    match key {
                        Key::ArrowDown => {
                            if is_open {
                                highlighted.update(|i| *i = (*i + 1).min(count - 1));
                            } else {
                                let cur = selected.get_untracked().min(count - 1);
                                highlighted.set(cur);
                                open.set(true);
                            }
                            true
                        }
                        Key::ArrowUp => {
                            if is_open {
                                highlighted.update(|i| *i = i.saturating_sub(1));
                            } else {
                                let cur = selected.get_untracked().min(count - 1);
                                highlighted.set(cur);
                                open.set(true);
                            }
                            true
                        }
                        Key::Home if is_open => {
                            highlighted.set(0);
                            true
                        }
                        Key::End if is_open => {
                            highlighted.set(count - 1);
                            true
                        }
                        Key::Enter | Key::Space if is_open => {
                            let idx = highlighted.get_untracked().min(count - 1);
                            selected.set(idx);
                            open.set(false);
                            true
                        }
                        Key::Escape if is_open => {
                            open.set(false);
                            true
                        }
                        _ => false,
                    }
                })
                .child(
                    text_reactive(move || {
                        opts_display
                            .get(selected.get())
                            .cloned()
                            .unwrap_or_default()
                    })
                    .font_size(14.0)
                    .bind_text_color(move || theme.get().text),
                )
                .child(
                    text("▾")
                        .font_size(14.0)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(menu_box)
}

// =========================================================================
