//! Navigation, disclosure, and container-query adaptive layout containers.

use std::rc::Rc;

use iney_core::{
    Length, ReducedMotionBehavior, Role, SpringConfig, View, col, modal_dialog, row, text,
    text_reactive, use_entry_spring, use_spring_with_reduced_motion,
};
use iney_math::{Color, Edges, Transform2D};
use iney_platform::Key;
use iney_reactive::{Signal, create_signal};
use iney_text::TextWrap;

use crate::components::buttons::icon_button;
use crate::theme::Theme;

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
        let initial = if active.get_untracked() == idx {
            1.0
        } else {
            0.0
        };
        let indicator = use_spring_with_reduced_motion(
            initial,
            SpringConfig::SNAPPY,
            ReducedMotionBehavior::InstantFinalState,
            move || theme.get().reduced_motion,
            move || if active.get() == idx { 1.0 } else { 0.0 },
        );
        tab_bar = tab_bar.child(
            col()
                .px(12.0)
                .py(7.0)
                .gap(4.0)
                .rounded(8.0)
                .align_center()
                .role(Role::Tab)
                .aria_label(lbl_str.clone())
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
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
                .child(
                    row()
                        .h(2.5)
                        .rounded(2.0)
                        .bind_width(move || Length::Px(26.0 * indicator.get().clamp(0.0, 1.0)))
                        .bind_bg(move || {
                            let t = theme.get();
                            if indicator.get() > 0.02 {
                                t.accent
                            } else {
                                Color::TRANSPARENT
                            }
                        }),
                ),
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

    col()
        .w_full()
        .gap(14.0)
        .child(row().w_full().child(tab_bar))
        .child(content_stack)
}

/// Collapsible disclosure section (accordion item).
pub fn accordion_item(
    theme: Theme,
    title: impl Into<String>,
    initially_open: bool,
    body: View,
) -> View {
    let open = create_signal(initially_open);
    let entry = use_entry_spring(
        SpringConfig::GENTLE,
        move || open.get(),
        move || theme.get().reduced_motion,
    );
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
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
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
                .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
                .bind_transform(move || {
                    if theme.get().reduced_motion {
                        Transform2D::IDENTITY
                    } else {
                        let p = entry.get().clamp(0.0, 1.0);
                        Transform2D::translate(0.0, (1.0 - p) * -6.0)
                    }
                })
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
            s.set_grid_columns(if avail_w < 540.0 {
                vec![iney_core::GridTrack::Fr(1.0)]
            } else {
                vec![iney_core::GridTrack::Fr(1.0), iney_core::GridTrack::Fr(1.0)]
            });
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
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );
    let mut drawer = modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .bind_modal_scrim(move || {
            let scrim = theme.get().scrim;
            let p = entry.get().clamp(0.0, 1.0);
            scrim.with_alpha(scrim.a * (0.25 + 0.75 * p))
        })
        .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate((1.0 - p) * -28.0, 0.0)
            }
        })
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
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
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
