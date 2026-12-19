//! Top-layer overlays: modal dialogs, anchor popovers, tooltips, hover cards, and nested menus.

use std::rc::Rc;

use iney_core::{
    AnchorPlacement, NodeId, Role, SpringConfig, View, modal_dialog, popover, row, text,
    use_entry_spring,
};
use iney_math::{Color, Edges, Transform2D};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_text::TextWrap;

use crate::theme::Theme;

pub fn dialog(
    theme: Theme,
    open: Signal<bool>,
    title: impl Into<String>,
    body: View,
    footer: View,
) -> View {
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );
    modal_dialog(true, theme.get_untracked().scrim)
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
                Transform2D::translate(0.0, (1.0 - p) * 14.0)
            }
        })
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
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );
    popover(None, placement, 6.0, true)
        .visible_when(move || open.get())
        .bind_anchor_node(anchor)
        .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * -6.0)
            }
        })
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
    let entry = use_entry_spring(
        SpringConfig::SNAPPY,
        move || hovered.get(),
        move || theme.get().reduced_motion,
    );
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
                .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
                .bind_transform(move || {
                    if theme.get().reduced_motion {
                        Transform2D::IDENTITY
                    } else {
                        let p = entry.get().clamp(0.0, 1.0);
                        Transform2D::translate(0.0, (1.0 - p) * 4.0)
                    }
                })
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
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || hovered.get(),
        move || theme.get().reduced_motion,
    );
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
                .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
                .bind_transform(move || {
                    if theme.get().reduced_motion {
                        Transform2D::IDENTITY
                    } else {
                        let p = entry.get().clamp(0.0, 1.0);
                        Transform2D::translate(0.0, (1.0 - p) * -6.0)
                    }
                })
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
    let close_root: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    build_menu_popover(
        theme,
        anchor,
        open,
        AnchorPlacement::BottomStart,
        6.0,
        Rc::clone(&close_root),
        &close_root,
        entries,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_menu_popover(
    theme: Theme,
    anchor: Signal<Option<NodeId>>,
    open: Signal<bool>,
    placement: AnchorPlacement,
    offset: f32,
    on_dismiss_self: Rc<dyn Fn()>,
    close_root: &Rc<dyn Fn()>,
    entries: Vec<MenuEntry>,
) -> View {
    let active_submenu: Signal<Option<usize>> = create_signal(None);
    create_effect(move || {
        if !open.get() {
            active_submenu.set(None);
        }
    });
    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );
    let is_submenu = matches!(
        placement,
        AnchorPlacement::RightStart | AnchorPlacement::LeftStart
    );

    let mut pop = popover(None, placement, offset, true)
        .visible_when(move || open.get())
        .bind_anchor_node(anchor)
        .bind_opacity(move || 0.15 + 0.85 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                if is_submenu {
                    Transform2D::translate((1.0 - p) * -8.0, 0.0)
                } else {
                    Transform2D::translate(0.0, (1.0 - p) * -6.0)
                }
            }
        })
        .on_dismiss(move || {
            active_submenu.set(None);
            on_dismiss_self();
        })
        .min_w(220.0)
        .max_w(320.0)
        .p(6.0)
        .gap(2.0)
        .rounded(12.0)
        .shadow(20.0, 8.0, Color::BLACK.with_alpha(0.38))
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border);

    for (idx, entry) in entries.into_iter().enumerate() {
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
                let close = Rc::clone(close_root);
                let mut item = row()
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .gap(18.0)
                    .rounded(8.0)
                    .justify_between()
                    .align_center()
                    .role(Role::MenuItem)
                    .bind_hover_bg(move || theme.get().surface_hover)
                    .bind_active_bg(move || theme.get().surface_active)
                    .on_hover(move |h| {
                        if h {
                            active_submenu.set(None);
                        }
                    })
                    .on_click(move || {
                        close();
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
                create_effect(move || {
                    sub_open.set(open.get() && active_submenu.get() == Some(idx));
                });
                let trigger = row()
                    .capture_id(move |id| sub_anchor.set(Some(id)))
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .gap(16.0)
                    .rounded(8.0)
                    .justify_between()
                    .align_center()
                    .role(Role::MenuItem)
                    .bind_hover_bg(move || theme.get().surface_hover)
                    .bind_active_bg(move || theme.get().surface_active)
                    .bind_bg(move || {
                        if active_submenu.get() == Some(idx) {
                            theme.get().surface_hover
                        } else {
                            Color::TRANSPARENT
                        }
                    })
                    .on_hover(move |h| {
                        if h {
                            active_submenu.set(Some(idx));
                        }
                    })
                    .on_click(move || {
                        active_submenu.set(Some(idx));
                    })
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
                let dismiss_sub: Rc<dyn Fn()> = Rc::new(move || {
                    if active_submenu.get_untracked() == Some(idx) {
                        active_submenu.set(None);
                    }
                });
                let sub_pop = build_menu_popover(
                    theme,
                    sub_anchor,
                    sub_open,
                    AnchorPlacement::RightStart,
                    10.0,
                    dismiss_sub,
                    close_root,
                    items,
                );
                pop = pop.child(trigger).child(sub_pop);
            }
        }
    }
    pop
}

// =========================================================================
