//! Top-layer overlays: modal dialogs, anchor popovers, tooltips, hover cards, and nested menus.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use iney_core::{
    AnchorPlacement, Justify, NodeId, Role, SpringConfig, View, col, modal_dialog, popover, row,
    scroll_y, text, text_reactive, use_entry_spring,
};
use iney_math::{Color, Edges, Transform2D};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_runtime::{CancelHandle, spawn_local};
use iney_text::TextWrap;

use crate::components::buttons::{ButtonSize, ButtonVariant, build_loading_button, button};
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
            scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
        })
        .bind_opacity(move || 0.82 + 0.18 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * 6.0)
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
        .child(scroll_y().w_full().flex_grow(1.0).min_h(0.0).child(body))
        .child(footer)
}

/// Top-layer modal confirmation dialog whose confirm action runs asynchronously.
///
/// - While `on_confirm` is pending, both light-dismiss and the Cancel/Confirm buttons are disabled
///   and the Confirm button displays a loading state.
/// - On `Ok(())`, the dialog closes automatically (`open.set(false)`).
/// - On `Err(msg)`, the dialog stays open and displays an inline accessible error banner.
/// - Unmounting the dialog automatically cancels any in-flight confirm future.
#[allow(clippy::too_many_arguments)]
pub fn confirm_dialog_async<F, Fut>(
    theme: Theme,
    open: Signal<bool>,
    title: impl Into<String>,
    message: impl Into<String>,
    confirm_label: impl Into<String>,
    cancel_label: impl Into<String>,
    variant: ButtonVariant,
    on_confirm: F,
) -> View
where
    F: Fn() -> Fut + 'static,
    Fut: Future<Output = Result<(), String>> + 'static,
{
    struct PendingReset {
        alive: Rc<Cell<bool>>,
        pending: Signal<bool>,
        in_flight: Rc<RefCell<Option<CancelHandle>>>,
    }

    impl Drop for PendingReset {
        fn drop(&mut self) {
            if let Ok(mut slot) = self.in_flight.try_borrow_mut() {
                slot.take();
            }
            if self.alive.get() {
                self.pending.set(false);
            }
        }
    }

    let pending = create_signal(false);
    let error: Signal<Option<String>> = create_signal(None);
    let in_flight: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
    let alive = Rc::new(Cell::new(true));

    create_effect(move || {
        if !open.get() {
            error.set(None);
        }
    });

    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    let confirm_str = confirm_label.into();
    let confirm_loading = format!("{confirm_str}…");
    let in_flight_click = Rc::clone(&in_flight);
    let alive_click = Rc::clone(&alive);

    let confirm_btn = build_loading_button(
        theme,
        confirm_str,
        confirm_loading,
        variant,
        ButtonSize::Md,
        Rc::new(move || pending.get()),
        move || {
            if !alive_click.get() || pending.get_untracked() {
                return;
            }
            error.set(None);
            pending.set(true);
            let fut = on_confirm();
            let alive_inner = Rc::clone(&alive_click);
            let guard = PendingReset {
                alive: Rc::clone(&alive_click),
                pending,
                in_flight: Rc::clone(&in_flight_click),
            };
            let handle = spawn_local(async move {
                let _guard = guard;
                let res = fut.await;
                if !alive_inner.get() {
                    return;
                }
                match res {
                    Ok(()) => open.set(false),
                    Err(msg) => error.set(Some(msg)),
                }
            });
            *in_flight_click.borrow_mut() = Some(handle.cancel_handle());
        },
    );

    let cancel_btn = button(
        theme,
        cancel_label,
        ButtonVariant::Secondary,
        ButtonSize::Md,
        move || {
            if !pending.get_untracked() {
                open.set(false);
            }
        },
    )
    .bind_disabled(move || pending.get())
    .bind_opacity(move || if pending.get() { 0.55 } else { 1.0 });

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
                Transform2D::translate(0.0, (1.0 - p) * 6.0)
            }
        })
        .on_dismiss(move || {
            if !pending.get_untracked() {
                open.set(false);
            }
        })
        .on_unmount(move || {
            alive.set(false);
            let prev = in_flight.borrow_mut().take();
            if let Some(prev) = prev {
                prev.cancel();
            }
        })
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
        .child(
            col().gap(10.0).child(
                text(message)
                    .font_size(13.5)
                    .bind_text_color(move || theme.get().text_muted),
            ),
        )
        .child(
            row()
                .w_full()
                .px(12.0)
                .py(8.0)
                .rounded(8.0)
                .visible_when(move || error.get().is_some())
                .bind_bg(move || {
                    let t = theme.get();
                    t.danger.mix_oklab(t.surface_elevated, 0.84)
                })
                .bind_border(1.0, move || theme.get().danger.with_alpha(0.55))
                .child(
                    text_reactive(move || error.get().unwrap_or_default())
                        .font_size(12.5)
                        .bind_text_color(move || theme.get().danger),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify(Justify::End)
                .child(cancel_btn)
                .child(confirm_btn),
        )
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
        .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * -3.0)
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
                .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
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
                .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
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
        .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                if is_submenu {
                    Transform2D::translate((1.0 - p) * -3.0, 0.0)
                } else {
                    Transform2D::translate(0.0, (1.0 - p) * -3.0)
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
