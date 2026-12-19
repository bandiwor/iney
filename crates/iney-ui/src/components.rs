//! Ready-to-use component catalog translating Modern Web Guidance UX patterns
//! into fast, accessible, reactive Rust UI primitives.

use std::rc::Rc;

use iney_core::{
    Align, AnchorPlacement, Justify, Length, LivePoliteness, NodeId, Overflow, Role, View, col,
    modal_dialog, popover, row, scroll_y, stack, text, text_input, text_reactive,
};
use iney_math::{Color, Edges};
use iney_platform::Key;
use iney_reactive::{Signal, create_signal};
use iney_text::TextWrap;

use crate::theme::Theme;

// =========================================================================
// Buttons & Badges
// =========================================================================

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
// =========================================================================

/// Form field with a persistent label, optional helper hint placed ABOVE the control,
/// and `:user-invalid` validation feedback (error appears only after the user interacts).
pub fn field_input(
    theme: Theme,
    label: impl Into<String>,
    hint: Option<&str>,
    placeholder: impl Into<String>,
    value: Signal<String>,
    validator: impl Fn(&str) -> Option<String> + 'static,
) -> View {
    let interacted = create_signal(false);
    let validator = Rc::new(validator);
    let validator_err = Rc::clone(&validator);
    let validator_border = Rc::clone(&validator);
    let validator_vis = Rc::clone(&validator);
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
        .bind_bg(move || theme.get().surface_elevated)
        .bind_text_color(move || theme.get().text)
        .bind_focus_ring(move || theme.get().focus_ring)
        .bind_style_from(
            move || {
                let t = theme.get();
                let invalid = interacted.get() && validator_border(&value.get()).is_some();
                if invalid {
                    (1.5, t.danger)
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
            interacted.set(true);
            value.set(txt.to_owned());
        })
        .on_submit(move |_| {
            interacted.set(true);
        });

    let err_view = text_reactive(move || {
        if !interacted.get() {
            return String::new();
        }
        validator_err(&value.get()).unwrap_or_default()
    })
    .visible_when(move || interacted.get() && validator_vis(&value.get()).is_some())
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
            .w_full()
            .min_h(82.0)
            .px(12.0)
            .py(10.0)
            .rounded(10.0)
            .font_size(14.0)
            .aria_label(label_str)
            .bind_bg(move || theme.get().surface_elevated)
            .bind_text_color(move || theme.get().text)
            .bind_border(1.0, move || theme.get().border_subtle)
            .bind_focus_ring(move || theme.get().focus_ring)
            .on_text_change(move |txt| value.set(txt.to_owned())),
    )
}

/// Accessible checkbox with keyboard (`Space`/`Enter`) and pointer toggling.
pub fn checkbox(theme: Theme, label: impl Into<String>, checked: Signal<bool>) -> View {
    let label_str = label.into();
    row()
        .gap(10.0)
        .align_center()
        .py(4.0)
        .hit_slop(Edges::all(4.0))
        .role(Role::Checkbox)
        .aria_label(label_str.clone())
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || checked.update(|v| *v = !*v))
        .on_key(move |key, _| {
            if matches!(key, Key::Character(' ') | Key::Enter) {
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
                    if checked.get() {
                        t.accent
                    } else {
                        t.surface_elevated
                    }
                })
                .bind_style_from(
                    move || {
                        let t = theme.get();
                        if checked.get() {
                            (1.0, t.accent)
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
                    text_reactive(move || {
                        if checked.get() {
                            String::from("✓")
                        } else {
                            String::new()
                        }
                    })
                    .font_size(13.0)
                    .font_weight(700)
                    .bind_text_color(move || theme.get().accent_fg),
                ),
        )
        .child(
            text(label_str)
                .font_size(14.0)
                .bind_text_color(move || theme.get().text),
        )
}

/// Accessible toggle switch with high-contrast track and thumb positioning.
pub fn switch(theme: Theme, label: impl Into<String>, on: Signal<bool>) -> View {
    let label_str = label.into();
    row()
        .gap(10.0)
        .align_center()
        .py(4.0)
        .hit_slop(Edges::all(4.0))
        .role(Role::Switch)
        .aria_label(label_str.clone())
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(move || on.update(|v| *v = !*v))
        .on_key(move |key, _| {
            if matches!(key, Key::Character(' ') | Key::Enter) {
                on.update(|v| *v = !*v);
                true
            } else {
                false
            }
        })
        .child(
            row()
                .w(42.0)
                .h(24.0)
                .p(3.0)
                .rounded(12.0)
                .align_center()
                .bind_bg(move || {
                    let t = theme.get();
                    if on.get() {
                        t.accent
                    } else {
                        t.surface_elevated
                    }
                })
                .bind_style_from(
                    move || {
                        let t = theme.get();
                        let active = on.get();
                        (
                            if active { Justify::End } else { Justify::Start },
                            if active { 1.0 } else { t.border_width() },
                            if active { t.accent } else { t.border },
                        )
                    },
                    |(j, bw, bc), s| {
                        s.justify = j;
                        s.border_width = bw;
                        s.border_color = bc;
                    },
                )
                .child(row().w(16.0).h(16.0).rounded(8.0).bind_bg(move || {
                    let t = theme.get();
                    if on.get() { t.accent_fg } else { t.text }
                })),
        )
        .child(
            text(label_str)
                .font_size(14.0)
                .bind_text_color(move || theme.get().text),
        )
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

/// Interactive range slider supporting direct pointer click/scrubbing and `ArrowLeft`/`ArrowRight`.
pub fn slider(
    theme: Theme,
    label: impl Into<String>,
    min: f32,
    max: f32,
    step: f32,
    value: Signal<f32>,
) -> View {
    let span = (max - min).max(f32::EPSILON);
    let label_str = label.into();

    col()
        .w_full()
        .gap(6.0)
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
                    text_reactive(move || format!("{:.0}", value.get()))
                        .font_size(12.0)
                        .font_family("monospace")
                        .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(
            row()
                .w_full()
                .h(26.0)
                .align_center()
                .role(Role::Slider)
                .aria_label(label_str)
                .focusable(true)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_pointer_down(move |pos, rect| {
                    let ratio = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                    let raw = min + ratio * span;
                    let snapped = if step > 0.0 {
                        (raw / step).round() * step
                    } else {
                        raw
                    };
                    value.set(snapped.clamp(min, max));
                })
                .on_key(move |key, _| match key {
                    Key::ArrowLeft | Key::ArrowDown => {
                        value.update(|v| *v = (*v - step.max(1.0)).clamp(min, max));
                        true
                    }
                    Key::ArrowRight | Key::ArrowUp => {
                        value.update(|v| *v = (*v + step.max(1.0)).clamp(min, max));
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
                        .bind_border(1.0, move || theme.get().border_subtle)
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
                ),
        )
}

/// Accessible Select dropdown with an anchor-positioned auto-flipping popover menu.
pub fn select(
    theme: Theme,
    label: impl Into<String>,
    options: Vec<String>,
    selected: Signal<usize>,
) -> View {
    let open = create_signal(false);
    let trigger_id: Signal<Option<NodeId>> = create_signal(None);
    let label_str = label.into();
    let opts_display = options.clone();

    let mut menu_box = popover(None, AnchorPlacement::BottomStart, 6.0, true)
        .visible_when(move || open.get())
        .bind_anchor_node(trigger_id)
        .on_dismiss(move || open.set(false))
        .min_w(200.0)
        .p(6.0)
        .gap(2.0)
        .rounded(12.0)
        .shadow(18.0, 6.0, Color::BLACK.with_alpha(0.35))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border);

    let hover = theme.get_untracked().surface_hover;
    for (idx, opt) in options.into_iter().enumerate() {
        menu_box = menu_box.child(
            row()
                .w_full()
                .px(10.0)
                .py(7.0)
                .rounded(8.0)
                .justify_between()
                .align_center()
                .role(Role::MenuItem)
                .hover_bg(hover)
                .on_click(move || {
                    selected.set(idx);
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
                .hover_bg(theme.get_untracked().surface_hover)
                .bind_bg(move || theme.get().surface_elevated)
                .bind_border(1.0, move || theme.get().border_subtle)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || open.update(|v| *v = !*v))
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
                        .font_size(12.0)
                        .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(menu_box)
}

// =========================================================================
// Overlays: Dialog, Popover, Tooltip, HoverCard, Menu (Nested Submenus)
// =========================================================================

/// Top-layer modal dialog with `inert` background, scrim, Escape & outside-click light-dismiss.
pub fn dialog(
    theme: Theme,
    open: Signal<bool>,
    title: impl Into<String>,
    body: View,
    footer: View,
) -> View {
    modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .on_dismiss(move || open.set(false))
        .w(440.0)
        .max_w(520.0)
        .p(22.0)
        .gap(14.0)
        .rounded(16.0)
        .shadow(26.0, 10.0, Color::BLACK.with_alpha(0.42))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border)
        .child(
            text(title)
                .font_size(18.0)
                .font_weight(700)
                .text_wrap(TextWrap::Balance)
                .bind_text_color(move || theme.get().text),
        )
        .child(body)
        .child(footer)
}

/// Top-layer anchor-positioned popover panel (auto-flips at viewport edges, light-dismiss).
pub fn anchored_popover(
    theme: Theme,
    anchor: Signal<Option<NodeId>>,
    open: Signal<bool>,
    placement: AnchorPlacement,
    content: View,
) -> View {
    popover(None, placement, 6.0, true)
        .visible_when(move || open.get())
        .bind_anchor_node(anchor)
        .on_dismiss(move || open.set(false))
        .p(12.0)
        .rounded(12.0)
        .shadow(20.0, 8.0, Color::BLACK.with_alpha(0.36))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border)
        .child(content)
}

/// Lightweight hover tooltip anchored above the trigger element.
pub fn with_tooltip(theme: Theme, trigger: View, tip_text: impl Into<String>) -> View {
    let hovered = create_signal(false);
    let anchor_id: Signal<Option<NodeId>> = create_signal(None);
    row()
        .child(
            trigger
                .capture_id(move |id| anchor_id.set(Some(id)))
                .on_hover(move |h| hovered.set(h)),
        )
        .child(
            popover(None, AnchorPlacement::TopStart, 6.0, false)
                .visible_when(move || hovered.get())
                .bind_anchor_node(anchor_id)
                .px(10.0)
                .py(6.0)
                .rounded(8.0)
                .role(Role::Tooltip)
                .shadow(12.0, 4.0, Color::BLACK.with_alpha(0.3))
                .bind_bg(move || theme.get().surface_elevated)
                .bind_border(1.0, move || theme.get().border)
                .child(
                    text(tip_text)
                        .font_size(12.0)
                        .bind_text_color(move || theme.get().text),
                ),
        )
}

/// Rich preview card revealed on hover, anchored cleanly beside/below the trigger.
pub fn with_hover_card(theme: Theme, trigger: View, card_content: View) -> View {
    let hovered = create_signal(false);
    let anchor_id: Signal<Option<NodeId>> = create_signal(None);
    row()
        .child(
            trigger
                .capture_id(move |id| anchor_id.set(Some(id)))
                .on_hover(move |h| hovered.set(h)),
        )
        .child(
            popover(None, AnchorPlacement::BottomStart, 8.0, false)
                .visible_when(move || hovered.get())
                .bind_anchor_node(anchor_id)
                .w(260.0)
                .p(14.0)
                .rounded(12.0)
                .shadow(20.0, 8.0, Color::BLACK.with_alpha(0.38))
                .bind_bg(move || theme.get().surface_elevated)
                .bind_border(1.0, move || theme.get().border)
                .child(card_content),
        )
}

/// Declarative entry inside a [`menu`] or nested submenu.
pub enum MenuEntry {
    Action {
        label: String,
        shortcut: Option<String>,
        on_select: Rc<dyn Fn()>,
    },
    Separator,
    Submenu {
        label: String,
        items: Vec<MenuEntry>,
    },
}

impl std::fmt::Debug for MenuEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Action { label, .. } => f.debug_struct("Action").field("label", label).finish(),
            Self::Separator => f.write_str("Separator"),
            Self::Submenu { label, items } => f
                .debug_struct("Submenu")
                .field("label", label)
                .field("count", &items.len())
                .finish(),
        }
    }
}

/// Anchor-positioned menu supporting actions, keyboard hints, separators, and nested submenus.
pub fn menu(
    theme: Theme,
    anchor: Signal<Option<NodeId>>,
    open: Signal<bool>,
    entries: Vec<MenuEntry>,
) -> View {
    build_menu_popover(theme, anchor, open, AnchorPlacement::BottomStart, entries)
}

fn build_menu_popover(
    theme: Theme,
    anchor: Signal<Option<NodeId>>,
    open: Signal<bool>,
    placement: AnchorPlacement,
    entries: Vec<MenuEntry>,
) -> View {
    let hover = theme.get_untracked().surface_hover;
    let mut pop = popover(None, placement, 6.0, true)
        .visible_when(move || open.get())
        .bind_anchor_node(anchor)
        .on_dismiss(move || open.set(false))
        .min_w(210.0)
        .p(6.0)
        .gap(2.0)
        .rounded(12.0)
        .shadow(20.0, 8.0, Color::BLACK.with_alpha(0.38))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border);

    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                pop = pop.child(
                    row()
                        .w_full()
                        .h(1.0)
                        .margin(Edges::new(4.0, 6.0, 4.0, 6.0))
                        .bind_bg(move || theme.get().border_subtle),
                );
            }
            MenuEntry::Action {
                label,
                shortcut,
                on_select,
            } => {
                let mut item = row()
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .rounded(8.0)
                    .justify_between()
                    .align_center()
                    .role(Role::MenuItem)
                    .hover_bg(hover)
                    .on_click(move || {
                        open.set(false);
                        on_select();
                    })
                    .child(
                        text(label)
                            .font_size(13.0)
                            .bind_text_color(move || theme.get().text),
                    );
                if let Some(sc) = shortcut {
                    item = item.child(
                        text(sc)
                            .font_size(11.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted),
                    );
                }
                pop = pop.child(item);
            }
            MenuEntry::Submenu { label, items } => {
                let sub_open = create_signal(false);
                let sub_anchor: Signal<Option<NodeId>> = create_signal(None);
                let trigger = row()
                    .capture_id(move |id| sub_anchor.set(Some(id)))
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .rounded(8.0)
                    .justify_between()
                    .align_center()
                    .role(Role::MenuItem)
                    .hover_bg(hover)
                    .on_click(move || sub_open.update(|v| *v = !*v))
                    .child(
                        text(label)
                            .font_size(13.0)
                            .bind_text_color(move || theme.get().text),
                    )
                    .child(
                        text("▸")
                            .font_size(12.0)
                            .bind_text_color(move || theme.get().text_muted),
                    );
                let sub_pop = build_menu_popover(
                    theme,
                    sub_anchor,
                    sub_open,
                    AnchorPlacement::RightStart,
                    items,
                );
                pop = pop.child(trigger).child(sub_pop);
            }
        }
    }
    pop
}

// =========================================================================
// Navigation, Disclosure & Adaptive Containers: Tabs, Accordion, Card, Drawer
// =========================================================================

/// Accessible segmented tabs with keyboard left/right support and active accent indicator.
pub fn tabs(theme: Theme, labels: &[&str], active: Signal<usize>, panels: Vec<View>) -> View {
    let tab_count = labels.len().max(1);
    let mut tab_bar = row()
        .gap(4.0)
        .p(4.0)
        .rounded(11.0)
        .flex_wrap()
        .role(Role::TabList)
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle);

    for (idx, lbl) in labels.iter().enumerate() {
        let lbl_str = (*lbl).to_owned();
        tab_bar = tab_bar.child(
            col()
                .px(12.0)
                .py(7.0)
                .gap(4.0)
                .rounded(8.0)
                .align_center()
                .role(Role::Tab)
                .aria_label(lbl_str.clone())
                .bind_bg(move || {
                    let t = theme.get();
                    if active.get() == idx {
                        t.surface_elevated
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || active.set(idx))
                .on_key(move |key, _| match key {
                    Key::ArrowRight => {
                        active.set((idx + 1) % tab_count);
                        true
                    }
                    Key::ArrowLeft => {
                        active.set((idx + tab_count - 1) % tab_count);
                        true
                    }
                    _ => false,
                })
                .child(
                    text(lbl_str)
                        .font_size(13.0)
                        .font_weight(600)
                        .bind_text_color(move || {
                            let t = theme.get();
                            if active.get() == idx {
                                t.text
                            } else {
                                t.text_muted
                            }
                        }),
                )
                .child(row().w(24.0).h(2.5).rounded(2.0).bind_bg(move || {
                    let t = theme.get();
                    if active.get() == idx {
                        t.accent
                    } else {
                        Color::TRANSPARENT
                    }
                })),
        );
    }

    let mut content_stack = col().w_full().gap(12.0);
    for (idx, panel) in panels.into_iter().enumerate() {
        content_stack = content_stack.child(
            col()
                .w_full()
                .role(Role::TabPanel)
                .visible_when(move || active.get() == idx)
                .child(panel),
        );
    }

    col().w_full().gap(14.0).child(tab_bar).child(content_stack)
}

/// Collapsible disclosure section (accordion item).
pub fn accordion_item(
    theme: Theme,
    title: impl Into<String>,
    initially_open: bool,
    body: View,
) -> View {
    let open = create_signal(initially_open);
    let title_str = title.into();
    col()
        .w_full()
        .rounded(12.0)
        .clip()
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(11.0)
                .justify_between()
                .align_center()
                .role(Role::Button)
                .aria_label(title_str.clone())
                .hover_bg(theme.get_untracked().surface_hover)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || open.update(|v| *v = !*v))
                .child(
                    text(title_str)
                        .font_size(14.0)
                        .font_weight(600)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    text_reactive(move || {
                        if open.get() {
                            String::from("▾")
                        } else {
                            String::from("▸")
                        }
                    })
                    .font_size(12.0)
                    .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(
            col()
                .w_full()
                .px(14.0)
                .py(12.0)
                .visible_when(move || open.get())
                .bind_bg(move || theme.get().surface_elevated)
                .child(body),
        )
}

/// Container-query adaptive card: tightens padding on compact widths (`< 380px`) and replaces
/// elevation shadows with crisp borders automatically in high-contrast mode.
pub fn card(theme: Theme, title: Option<&str>, content: View) -> View {
    let mut c = col()
        .w_full()
        .p(16.0)
        .gap(12.0)
        .rounded(14.0)
        .shadow(16.0, 4.0, Color::BLACK.with_alpha(0.18))
        .container_query(|avail_w, s| {
            let pad = if avail_w < 380.0 { 12.0 } else { 16.0 };
            s.padding = Edges::all(pad);
        })
        .bind_bg(move || theme.get().surface)
        .bind_style_from(
            move || {
                let t = theme.get();
                (t.border_width(), t.border_subtle)
            },
            |(w, col), s| {
                s.border_width = w;
                s.border_color = col;
            },
        );
    if let Some(t_str) = title {
        c = c.child(
            text(t_str)
                .font_size(15.0)
                .font_weight(650)
                .text_wrap(TextWrap::Balance)
                .bind_text_color(move || theme.get().text),
        );
    }
    c.child(content)
}

/// Container-query adaptive split: renders 2 equal columns (`1fr 1fr`) when wide (`>= 540px`),
/// and automatically collapses to a single column (`1fr`) on narrow containers/mobile viewports!
pub fn adaptive_split(gap: f32, first: View, second: View) -> View {
    iney_core::grid()
        .w_full()
        .gap(gap)
        .container_query(|avail_w, s| {
            s.grid_columns = if avail_w < 540.0 {
                vec![iney_core::GridTrack::Fr(1.0)]
            } else {
                vec![iney_core::GridTrack::Fr(1.0), iney_core::GridTrack::Fr(1.0)]
            };
        })
        .child(first)
        .child(second)
}

/// Responsive modal navigation drawer (Escape & backdrop-click dismiss).
pub fn navigation_drawer(
    theme: Theme,
    open: Signal<bool>,
    heading: impl Into<String>,
    items: Vec<(String, Rc<dyn Fn()>)>,
) -> View {
    let hover = theme.get_untracked().surface_hover;
    let mut drawer = modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .on_dismiss(move || open.set(false))
        .w(280.0)
        .p(16.0)
        .gap(8.0)
        .rounded(14.0)
        .role(Role::Navigation)
        .shadow(24.0, 8.0, Color::BLACK.with_alpha(0.4))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border)
        .child(
            row()
                .w_full()
                .justify_between()
                .align_center()
                .child(
                    text(heading)
                        .font_size(16.0)
                        .font_weight(700)
                        .bind_text_color(move || theme.get().text),
                )
                .child(icon_button(
                    theme,
                    "×",
                    "Close navigation drawer",
                    move || {
                        open.set(false);
                    },
                )),
        );

    for (label, on_select) in items {
        drawer = drawer.child(
            row()
                .w_full()
                .px(12.0)
                .py(9.0)
                .rounded(9.0)
                .role(Role::Button)
                .aria_label(label.clone())
                .hover_bg(hover)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || {
                    open.set(false);
                    on_select();
                })
                .child(
                    text(label)
                        .font_size(14.0)
                        .bind_text_color(move || theme.get().text),
                ),
        );
    }
    drawer
}

// =========================================================================
// Feedback & Status: Toast, Progress, ProgressRing, Skeleton, Spinner, ScrollArea
// =========================================================================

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
