//! Top-layer overlays: modal dialogs, anchor popovers, tooltips, hover cards, and nested menus.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iney_core::{
    AnchorPlacement, Justify, NodeId, Role, ShadowStyle, SpringConfig, View, col, modal_dialog,
    popover, row, scroll_y, text, text_reactive, use_entry_spring,
};
use iney_math::{Color, Edges, Point, Transform2D};
use iney_platform::ColorScheme;
use iney_reactive::{Signal, create_effect, create_signal};
use iney_runtime::{CancelHandle, sleep, spawn_local};
use iney_text::TextWrap;

use crate::components::buttons::{ButtonSize, ButtonVariant, build_loading_button, button};
use crate::skin::{SurfaceRole, bind_skin_surface};
use crate::theme::{Theme, ThemeTokens};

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
    let modal = modal_dialog(true, theme.get_untracked().scrim)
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
        .rounded(16.0);
    bind_skin_surface(
        modal,
        theme,
        SurfaceRole::Modal,
        |t| t.surface_elevated,
        |t| (1.0, t.border),
        Some(16.0),
        |_| {
            Some(ShadowStyle {
                color: Color::BLACK.with_alpha(0.42),
                blur_radius: 26.0,
                spread: 0.0,
                offset: Point::new(0.0, 10.0),
            })
        },
    )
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

/// Configuration for accessible, viewport-aware hover & focus tooltips (`popover="hint"` semantics).
#[derive(Debug, Clone)]
pub struct TooltipConfig {
    /// Preferred side relative to the trigger (auto-flips at viewport edges).
    pub placement: AnchorPlacement,
    /// Optional keyboard shortcut badge displayed inline beside the tooltip text (e.g. `"Ctrl+S"`).
    pub shortcut: Option<String>,
    /// Hover open delay in milliseconds (`0` opens immediately; warm-group transitions always open in `0ms`).
    pub delay_ms: u64,
    /// Gap in logical pixels between the trigger edge and the tooltip pill.
    pub offset: f32,
    /// Maximum width in logical pixels before wrapping longer descriptions.
    pub max_width: f32,
}

impl Default for TooltipConfig {
    fn default() -> Self {
        Self {
            placement: AnchorPlacement::Top,
            shortcut: None,
            delay_ms: 380,
            offset: 7.0,
            max_width: 260.0,
        }
    }
}

impl TooltipConfig {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn placement(mut self, placement: AnchorPlacement) -> Self {
        self.placement = placement;
        self
    }

    #[must_use]
    pub const fn top(mut self) -> Self {
        self.placement = AnchorPlacement::Top;
        self
    }

    #[must_use]
    pub const fn bottom(mut self) -> Self {
        self.placement = AnchorPlacement::Bottom;
        self
    }

    #[must_use]
    pub const fn right(mut self) -> Self {
        self.placement = AnchorPlacement::Right;
        self
    }

    #[must_use]
    pub const fn left(mut self) -> Self {
        self.placement = AnchorPlacement::Left;
        self
    }

    #[must_use]
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        let s = shortcut.into();
        self.shortcut = if s.is_empty() { None } else { Some(s) };
        self
    }

    #[must_use]
    pub const fn delay_ms(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    #[must_use]
    pub const fn offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    #[must_use]
    pub const fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = max_width;
        self
    }
}

struct TooltipGroupState {
    active: Option<(u64, Rc<dyn Fn()>)>,
    last_closed_at: Option<Instant>,
    next_id: u64,
}

impl TooltipGroupState {
    const fn new() -> Self {
        Self {
            active: None,
            last_closed_at: None,
            next_id: 1,
        }
    }
}

thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]
    static TOOLTIP_GROUP: RefCell<TooltipGroupState> = const { RefCell::new(TooltipGroupState::new()) };
}

fn next_tooltip_id() -> u64 {
    TOOLTIP_GROUP.with(|g| {
        let mut st = g.borrow_mut();
        let id = st.next_id;
        st.next_id = st.next_id.wrapping_add(1).max(1);
        id
    })
}

fn tooltip_group_is_warm() -> bool {
    TOOLTIP_GROUP.with(|g| {
        let st = g.borrow();
        st.active.is_some()
            || st
                .last_closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(350))
    })
}

fn tooltip_group_activate(id: u64, close_fn: Rc<dyn Fn()>) {
    let prev_close = TOOLTIP_GROUP.with(|g| {
        let mut st = g.borrow_mut();
        let prev = match st.active.take() {
            Some((prev_id, prev_fn)) if prev_id != id => Some(prev_fn),
            _ => None,
        };
        st.active = Some((id, close_fn));
        prev
    });
    if let Some(prev) = prev_close {
        prev();
    }
}

fn tooltip_group_deactivate(id: u64, record_warm: bool) {
    TOOLTIP_GROUP.with(|g| {
        let mut st = g.borrow_mut();
        if st.active.as_ref().is_some_and(|(cur, _)| *cur == id) {
            st.active = None;
            if record_warm {
                st.last_closed_at = Some(Instant::now());
            }
        }
    });
}

fn tooltip_palette(t: &ThemeTokens) -> (Color, Color, Color, Color, Color, Color) {
    if t.high_contrast {
        return (
            t.surface_elevated,
            t.border,
            t.text,
            t.surface,
            t.border,
            t.text,
        );
    }
    if t.scheme == ColorScheme::Light {
        (
            t.surface_elevated,
            t.border,
            t.text,
            t.surface,
            t.border_subtle,
            t.text_muted,
        )
    } else {
        (
            t.surface_elevated.mix_oklab(Color::WHITE, 0.05),
            t.border,
            t.text,
            Color::WHITE.with_alpha(0.08),
            Color::WHITE.with_alpha(0.16),
            t.text_muted.mix_oklab(t.text, 0.35),
        )
    }
}

fn tooltip_entry_offset(placement: AnchorPlacement, remain: f32) -> (f32, f32) {
    let shift = remain * 3.0;
    match placement {
        AnchorPlacement::Top | AnchorPlacement::TopStart | AnchorPlacement::TopEnd => (0.0, shift),
        AnchorPlacement::Bottom | AnchorPlacement::BottomStart | AnchorPlacement::BottomEnd => {
            (0.0, -shift)
        }
        AnchorPlacement::Right | AnchorPlacement::RightStart => (-shift, 0.0),
        AnchorPlacement::Left | AnchorPlacement::LeftStart => (shift, 0.0),
    }
}

/// Lightweight, WCAG 1.4.13 accessible hover & keyboard-focus tooltip anchored cleanly to `trigger`.
///
/// Implements Modern Web Guidance `popover="hint"` semantics:
/// - Single active tooltip globally (opening a new tooltip dismisses any previous tooltip without
///   closing unrelated menus/dialogs).
/// - Cold hover delay (`380ms`) with instant (`0ms`) warm transitions when moving across toolbar controls.
/// - Hoverable (`110ms` grace period when moving pointer onto tooltip content), dismissible via `Escape`
///   or click, and immediately shown on keyboard `Tab` focus without stealing focus.
/// - Preserves all existing event handlers and layout properties (`flex_grow`, sizing) on `trigger`.
pub fn with_tooltip(theme: Theme, trigger: View, tip_text: impl Into<String>) -> View {
    with_tooltip_config(theme, trigger, tip_text, TooltipConfig::default())
}

/// Hover & focus tooltip displaying an action label alongside an inline monospace shortcut badge.
pub fn with_tooltip_shortcut(
    theme: Theme,
    trigger: View,
    tip_text: impl Into<String>,
    shortcut: impl Into<String>,
) -> View {
    with_tooltip_config(
        theme,
        trigger,
        tip_text,
        TooltipConfig::default().shortcut(shortcut),
    )
}

/// Configurable hover & focus tooltip with custom placement, shortcut badge, delay, or max width.
pub fn with_tooltip_config(
    theme: Theme,
    trigger: View,
    tip_text: impl Into<String>,
    config: TooltipConfig,
) -> View {
    let label = tip_text.into();
    build_tooltip_view(
        theme,
        trigger,
        text(label)
            .font_size(12.0)
            .font_weight(520)
            .text_wrap(TextWrap::Normal)
            .trim_text_box()
            .bind_text_color(move || tooltip_palette(&theme.get()).2),
        config,
    )
}

/// Reactive hover & focus tooltip (ideal for live-localized `@t(...)` labels).
pub fn with_tooltip_reactive(
    theme: Theme,
    trigger: View,
    tip_fn: impl Fn() -> String + 'static,
    config: TooltipConfig,
) -> View {
    build_tooltip_view(
        theme,
        trigger,
        text_reactive(tip_fn)
            .font_size(12.0)
            .font_weight(520)
            .text_wrap(TextWrap::Normal)
            .trim_text_box()
            .bind_text_color(move || tooltip_palette(&theme.get()).2),
        config,
    )
}

#[allow(clippy::too_many_lines)]
fn build_tooltip_view(
    theme: Theme,
    trigger: View,
    label_view: View,
    config: TooltipConfig,
) -> View {
    let tip_id = next_tooltip_id();
    let open = create_signal(false);
    let anchor_id: Signal<Option<NodeId>> = create_signal(None);
    let alive = Rc::new(Cell::new(true));
    let trigger_hovered = Rc::new(Cell::new(false));
    let tip_hovered = Rc::new(Cell::new(false));
    let kb_focused = Rc::new(Cell::new(false));
    let show_timer: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
    let hide_timer: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));

    let cancel_timers = {
        let st = Rc::clone(&show_timer);
        let ht = Rc::clone(&hide_timer);
        move || {
            if let Some(h) = st.borrow_mut().take() {
                h.cancel();
            }
            if let Some(h) = ht.borrow_mut().take() {
                h.cancel();
            }
        }
    };

    let close_now: Rc<dyn Fn()> = {
        let alive = Rc::clone(&alive);
        let st = Rc::clone(&show_timer);
        let ht = Rc::clone(&hide_timer);
        Rc::new(move || {
            if let Some(h) = st.borrow_mut().take() {
                h.cancel();
            }
            if let Some(h) = ht.borrow_mut().take() {
                h.cancel();
            }
            if alive.get() && open.get_untracked() {
                open.set(false);
                tooltip_group_deactivate(tip_id, true);
            } else {
                tooltip_group_deactivate(tip_id, false);
            }
        })
    };

    let open_now: Rc<dyn Fn()> = {
        let alive = Rc::clone(&alive);
        let close_ref = Rc::clone(&close_now);
        let st = Rc::clone(&show_timer);
        let ht = Rc::clone(&hide_timer);
        Rc::new(move || {
            if !alive.get() {
                return;
            }
            if let Some(h) = st.borrow_mut().take() {
                h.cancel();
            }
            if let Some(h) = ht.borrow_mut().take() {
                h.cancel();
            }
            if !open.get_untracked() {
                tooltip_group_activate(tip_id, Rc::clone(&close_ref));
                open.set(true);
            }
        })
    };

    let delay_ms = config.delay_ms;
    let schedule_hide: Rc<dyn Fn()> = {
        let alive = Rc::clone(&alive);
        let trig_h = Rc::clone(&trigger_hovered);
        let tip_h = Rc::clone(&tip_hovered);
        let kb_f = Rc::clone(&kb_focused);
        let ht = Rc::clone(&hide_timer);
        let close_ref = Rc::clone(&close_now);
        Rc::new(move || {
            if !alive.get() || !open.get_untracked() {
                return;
            }
            if trig_h.get() || tip_h.get() || kb_f.get() {
                return;
            }
            if delay_ms == 0 {
                close_ref();
                return;
            }
            if let Some(prev) = ht.borrow_mut().take() {
                prev.cancel();
            }
            let alive_t = Rc::clone(&alive);
            let trig_t = Rc::clone(&trig_h);
            let tip_t = Rc::clone(&tip_h);
            let kb_t = Rc::clone(&kb_f);
            let close_t = Rc::clone(&close_ref);
            let ht_clear = Rc::clone(&ht);
            let handle = spawn_local(async move {
                sleep(Duration::from_millis(110)).await;
                let _ = ht_clear.borrow_mut().take();
                if alive_t.get() && !trig_t.get() && !tip_t.get() && !kb_t.get() {
                    close_t();
                }
            });
            *ht.borrow_mut() = Some(handle.cancel_handle());
        })
    };

    let entry = use_entry_spring(
        SpringConfig::SNAPPY,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    let placement = config.placement;
    let tip_h_cb = Rc::clone(&tip_hovered);
    let ht_tip = Rc::clone(&hide_timer);
    let sched_hide_tip = Rc::clone(&schedule_hide);
    let close_dismiss = Rc::clone(&close_now);

    let mut tip_pop = popover(None, placement, config.offset, false)
        .visible_when(move || open.get())
        .bind_anchor_node(anchor_id)
        .bind_opacity(move || {
            if open.get() {
                if theme.get().reduced_motion {
                    1.0
                } else {
                    0.95 + 0.05 * entry.get().clamp(0.0, 1.0)
                }
            } else {
                0.0
            }
        })
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let remain = 1.0 - entry.get().clamp(0.0, 1.0);
                let (dx, dy) = tooltip_entry_offset(placement, remain);
                Transform2D::translate(dx, dy)
            }
        })
        .on_hover(move |h| {
            tip_h_cb.set(h);
            if h {
                if let Some(prev) = ht_tip.borrow_mut().take() {
                    prev.cancel();
                }
            } else {
                sched_hide_tip();
            }
        })
        .on_dismiss(move || close_dismiss())
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .max_w(config.max_width)
        .align_center()
        .rounded(7.0)
        .role(Role::Tooltip)
        .bind_bg(move || tooltip_palette(&theme.get()).0)
        .bind_style_from(
            move || {
                let t = theme.get();
                let (_, border, ..) = tooltip_palette(&t);
                let shadow = if t.scheme == ColorScheme::Light {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.14),
                        blur_radius: 14.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 4.0),
                    }
                } else {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.36),
                        blur_radius: 16.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 6.0),
                    }
                };
                (if t.high_contrast { 1.5 } else { 1.0 }, border, shadow)
            },
            |(w, c, shadow), s| {
                s.border_width = w;
                s.border_color = c;
                s.set_shadow(Some(shadow));
            },
        )
        .child(label_view);

    if let Some(shortcut) = config.shortcut {
        tip_pop = tip_pop.child(
            row()
                .px(5.0)
                .py(3.5)
                .rounded(4.0)
                .align_center()
                .justify_center()
                .bind_bg(move || tooltip_palette(&theme.get()).3)
                .bind_border(1.0, move || tooltip_palette(&theme.get()).4)
                .child(
                    text(shortcut)
                        .font_size(10.5)
                        .font_weight(600)
                        .font_family("monospace")
                        .text_wrap(TextWrap::NoWrap)
                        .trim_text_box()
                        .bind_text_color(move || tooltip_palette(&theme.get()).5),
                ),
        );
    }

    let trig_hover_cb = {
        let alive = Rc::clone(&alive);
        let trig_h = Rc::clone(&trigger_hovered);
        let tip_h = Rc::clone(&tip_hovered);
        let kb_f = Rc::clone(&kb_focused);
        let st = Rc::clone(&show_timer);
        let ht = Rc::clone(&hide_timer);
        let open_ref = Rc::clone(&open_now);
        let hide_ref = Rc::clone(&schedule_hide);
        move |hovered: bool| {
            if !alive.get() {
                return;
            }
            trig_h.set(hovered);
            if hovered {
                if let Some(h) = ht.borrow_mut().take() {
                    h.cancel();
                }
                if open.get_untracked() {
                    return;
                }
                if delay_ms == 0 || tooltip_group_is_warm() {
                    open_ref();
                } else {
                    if let Some(prev) = st.borrow_mut().take() {
                        prev.cancel();
                    }
                    let alive_s = Rc::clone(&alive);
                    let trig_s = Rc::clone(&trig_h);
                    let tip_s = Rc::clone(&tip_h);
                    let kb_s = Rc::clone(&kb_f);
                    let open_s = Rc::clone(&open_ref);
                    let st_clear = Rc::clone(&st);
                    let handle = spawn_local(async move {
                        sleep(Duration::from_millis(delay_ms)).await;
                        let _ = st_clear.borrow_mut().take();
                        if alive_s.get() && (trig_s.get() || tip_s.get() || kb_s.get()) {
                            open_s();
                        }
                    });
                    *st.borrow_mut() = Some(handle.cancel_handle());
                }
            } else {
                if let Some(prev) = st.borrow_mut().take() {
                    prev.cancel();
                }
                hide_ref();
            }
        }
    };

    let kb_focus_cb = {
        let kb_f = Rc::clone(&kb_focused);
        let open_ref = Rc::clone(&open_now);
        move |focus_visible: bool| {
            if focus_visible {
                kb_f.set(true);
                open_ref();
            }
        }
    };

    let kb_blur_cb = {
        let kb_f = Rc::clone(&kb_focused);
        let trig_h = Rc::clone(&trigger_hovered);
        let tip_h = Rc::clone(&tip_hovered);
        let close_ref = Rc::clone(&close_now);
        move || {
            kb_f.set(false);
            if !trig_h.get() && !tip_h.get() {
                close_ref();
            }
        }
    };

    let press_dismiss_cb = {
        let close_ref = Rc::clone(&close_now);
        move |_, _| {
            close_ref();
        }
    };

    let unmount_cb = {
        let alive = Rc::clone(&alive);
        move || {
            alive.set(false);
            cancel_timers();
            tooltip_group_deactivate(tip_id, false);
        }
    };

    let wired = trigger
        .capture_id(move |id| anchor_id.set(Some(id)))
        .also_on_hover(trig_hover_cb)
        .also_on_focus(kb_focus_cb)
        .also_on_blur(kb_blur_cb)
        .also_on_pointer_down(press_dismiss_cb)
        .on_unmount(unmount_cb);

    if wired.is_container() {
        wired.child(tip_pop)
    } else {
        row().align_center().child(wired).child(tip_pop)
    }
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
