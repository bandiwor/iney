//! Cursor-anchored right-click [`context_menu`] and rich hierarchical [`ContextMenuItem`] builder.
//!
//! Translates Modern Web Guidance (`context-menu`, `menu`, `viewport-aware-dropdowns`) into native
//! `iney-core` primitives:
//! - Cursor-anchored top-layer popover with automatic viewport edge flipping and clamping;
//! - Fixed leading icon/check slot alignment, muted monospace shortcuts, section headers, dividers,
//!   danger-tinted destructive actions, disabled rows, and nested submenus;
//! - Full WAI-ARIA keyboard navigation (`ArrowUp`/`ArrowDown`, `Home`/`End`, `ArrowRight` to enter
//!   submenu, `ArrowLeft`/`Escape` to close one level at a time, `Enter`/`Space` to activate);
//! - Diagonal pointer travel grace period into open submenus so moving toward a submenu never
//!   accidentally collapses it;
//! - Fast `<150ms` entry spring animation honoring `reduced_motion`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use iney_core::{
    AnchorPlacement, FocusHandle, NodeId, Role, ShadowStyle, SpringConfig, View, col, dynamic_view,
    popover, row, scoped_view, text, use_entry_spring,
};
use iney_math::{Color, Edges, Point, Transform2D};
use iney_platform::{ColorScheme, CursorShape, Key};
use iney_reactive::{Signal, batch, create_effect, create_signal, on_cleanup};
use iney_runtime::{CancelHandle, sleep, spawn_local};
use iney_text::TextWrap;

use crate::icons::{Icon, icon_colored};
use crate::skin::SurfaceRole;
use crate::theme::Theme;

/// Declarative entry inside a [`context_menu`] (or nested submenu).
#[derive(Clone)]
pub enum ContextMenuItem {
    /// Executable command row with optional vector icon, shortcut hint, checkmark, and danger/disabled state.
    Action {
        label: String,
        icon: Option<Icon>,
        shortcut: Option<String>,
        disabled: bool,
        danger: bool,
        checked: Option<bool>,
        keep_open: bool,
        on_select: Rc<dyn Fn()>,
    },
    /// Visual horizontal divider separating logical action groups.
    Separator,
    /// Non-interactive muted section label.
    Header(String),
    /// Nested submenu revealed beside its parent row (auto-flips at viewport edges).
    Submenu {
        label: String,
        icon: Option<Icon>,
        disabled: bool,
        items: Vec<Self>,
    },
}

impl std::fmt::Debug for ContextMenuItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Action {
                label,
                icon,
                shortcut,
                disabled,
                danger,
                checked,
                keep_open,
                ..
            } => f
                .debug_struct("Action")
                .field("label", label)
                .field("icon", icon)
                .field("shortcut", shortcut)
                .field("disabled", disabled)
                .field("danger", danger)
                .field("checked", checked)
                .field("keep_open", keep_open)
                .finish_non_exhaustive(),
            Self::Separator => f.write_str("Separator"),
            Self::Header(title) => f.debug_tuple("Header").field(title).finish(),
            Self::Submenu {
                label,
                icon,
                disabled,
                items,
            } => f
                .debug_struct("Submenu")
                .field("label", label)
                .field("icon", icon)
                .field("disabled", disabled)
                .field("count", &items.len())
                .finish(),
        }
    }
}

impl ContextMenuItem {
    /// Creates an actionable context menu item.
    #[must_use]
    pub fn action(label: impl Into<String>, on_select: impl Fn() + 'static) -> Self {
        Self::Action {
            label: label.into(),
            icon: None,
            shortcut: None,
            disabled: false,
            danger: false,
            checked: None,
            keep_open: false,
            on_select: Rc::new(on_select),
        }
    }

    /// Creates a horizontal group divider.
    #[must_use]
    pub const fn separator() -> Self {
        Self::Separator
    }

    /// Creates a non-interactive section heading.
    #[must_use]
    pub fn header(label: impl Into<String>) -> Self {
        Self::Header(label.into())
    }

    /// Creates a nested submenu entry.
    #[must_use]
    pub fn submenu(label: impl Into<String>, items: Vec<Self>) -> Self {
        Self::Submenu {
            label: label.into(),
            icon: None,
            disabled: false,
            items,
        }
    }

    /// Attaches a leading crisp vector [`Icon`] to an action or submenu item.
    #[must_use]
    pub fn icon(mut self, kind: Icon) -> Self {
        match &mut self {
            Self::Action { icon, .. } | Self::Submenu { icon, .. } => *icon = Some(kind),
            Self::Separator | Self::Header(_) => {}
        }
        self
    }

    /// Attaches a right-aligned monospace keyboard shortcut hint (e.g. `"Ctrl+C"`).
    #[must_use]
    pub fn shortcut(mut self, text: impl Into<String>) -> Self {
        if let Self::Action { shortcut, .. } = &mut self {
            *shortcut = Some(text.into());
        }
        self
    }

    /// Marks the item as disabled (dimmed, non-interactive, skipped by keyboard focus).
    #[must_use]
    pub fn disabled(mut self, yes: bool) -> Self {
        match &mut self {
            Self::Action { disabled, .. } | Self::Submenu { disabled, .. } => *disabled = yes,
            Self::Separator | Self::Header(_) => {}
        }
        self
    }

    /// Styles the action as destructive (`theme.danger` ink and hover tint).
    #[must_use]
    pub fn danger(mut self, yes: bool) -> Self {
        if let Self::Action { danger, .. } = &mut self {
            *danger = yes;
        }
        self
    }

    /// Renders a checkable menu item with leading check slot state.
    #[must_use]
    pub fn checked(mut self, is_checked: bool) -> Self {
        if let Self::Action { checked, .. } = &mut self {
            *checked = Some(is_checked);
        }
        self
    }

    /// Keeps the menu open after activating this item (recommended for toggleable check items).
    #[must_use]
    pub fn keep_open(mut self, yes: bool) -> Self {
        if let Self::Action { keep_open, .. } = &mut self {
            *keep_open = yes;
        }
        self
    }

    const fn is_interactive(&self) -> bool {
        match self {
            Self::Action { disabled, .. } | Self::Submenu { disabled, .. } => !*disabled,
            Self::Separator | Self::Header(_) => false,
        }
    }

    const fn has_leading_visual(&self) -> bool {
        match self {
            Self::Action { icon, checked, .. } => icon.is_some() || checked.is_some(),
            Self::Submenu { icon, .. } => icon.is_some(),
            Self::Separator | Self::Header(_) => false,
        }
    }
}

/// Reactive controller shared between right-click triggers and a mounted [`context_menu`].
#[derive(Clone, Copy)]
pub struct ContextMenuState {
    pub open: Signal<bool>,
    pub position: Signal<Point>,
    pub items: Signal<Vec<ContextMenuItem>>,
    pub revision: Signal<u64>,
}

impl std::fmt::Debug for ContextMenuState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextMenuState")
            .field("open", &self.open.get_untracked())
            .field("position", &self.position.get_untracked())
            .field("item_count", &self.items.with_untracked(Vec::len))
            .field("revision", &self.revision.get_untracked())
            .finish()
    }
}

impl Default for ContextMenuState {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextMenuState {
    /// Creates a closed [`ContextMenuState`] ready to bind to [`context_menu`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            open: create_signal(false),
            position: create_signal(Point::ZERO),
            items: create_signal(Vec::new()),
            revision: create_signal(0_u64),
        }
    }

    /// Returns `true` while the context menu is currently open (reactively tracked).
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// Opens the context menu anchored at cursor position `pos` with `items`.
    pub fn open_at(&self, pos: Point, items: Vec<ContextMenuItem>) {
        if items.is_empty() {
            self.close();
            return;
        }
        batch(|| {
            self.position.set(pos);
            self.items.set(items);
            self.revision.update(|r| *r = r.wrapping_add(1));
            self.open.set(true);
        });
    }

    /// Closes the context menu and any nested submenus.
    pub fn close(&self) {
        if self.open.get_untracked() {
            self.open.set(false);
        }
    }
}

/// Mounts a top-layer cursor-anchored right-click context menu driven by [`ContextMenuState`].
pub fn context_menu(theme: Theme, state: ContextMenuState) -> View {
    scoped_view(move |_| {
        let open = state.open;
        let pos = state.position;
        let items_sig = state.items;
        let rev_sig = state.revision;

        let entry = use_entry_spring(
            SpringConfig::SNAPPY,
            move || open.get(),
            move || theme.get().reduced_motion,
        );

        let close_root: Rc<dyn Fn()> = Rc::new(move || open.set(false));
        let close_for_panel = Rc::clone(&close_root);

        let body = dynamic_view(
            move || {
                if open.get() {
                    Some(rev_sig.get())
                } else {
                    None
                }
            },
            move |active_rev| {
                if active_rev.is_none() {
                    return col().w_full();
                }
                let items = items_sig.get_untracked();
                let (view, _focus_first) = build_menu_level_content(
                    theme,
                    open,
                    &close_for_panel,
                    &close_for_panel,
                    items,
                    None,
                    true,
                );
                view
            },
        )
        .w_full();

        popover(None, AnchorPlacement::BottomStart, 2.0, true)
            .visible_when(move || open.get())
            .bind_anchor_point(pos)
            .bind_opacity(move || {
                if open.get() {
                    if theme.get().reduced_motion {
                        1.0
                    } else {
                        0.90 + 0.10 * entry.get().clamp(0.0, 1.0)
                    }
                } else {
                    0.0
                }
            })
            .bind_transform(move || {
                if theme.get().reduced_motion {
                    Transform2D::IDENTITY
                } else {
                    let p = entry.get().clamp(0.0, 1.0);
                    Transform2D::translate(0.0, (1.0 - p) * -3.0)
                }
            })
            .on_dismiss(move || close_root())
            .min_w(212.0)
            .max_w(320.0)
            .p(5.0)
            .rounded(10.0)
            .role(Role::Menu)
            .aria_label("Context menu")
            .bind_style_from(
                move || {
                    let t = theme.get();
                    let shadow = if t.scheme == ColorScheme::Light {
                        ShadowStyle {
                            color: Color::BLACK.with_alpha(0.16),
                            blur_radius: 18.0,
                            spread: 0.0,
                            offset: Point::new(0.0, 6.0),
                        }
                    } else {
                        ShadowStyle {
                            color: Color::BLACK.with_alpha(0.46),
                            blur_radius: 22.0,
                            spread: 0.0,
                            offset: Point::new(0.0, 8.0),
                        }
                    };
                    (
                        theme.surface_recipe(SurfaceRole::Menu),
                        t.surface_elevated,
                        if t.high_contrast { 1.5 } else { 1.0 },
                        t.border,
                        shadow,
                    )
                },
                |(recipe, bg, w, border_col, shadow), s| {
                    if let Some(r) = recipe {
                        r.apply_to_style(s, bg, (w, border_col), Some(10.0), Some(shadow));
                    } else {
                        s.set_bg_color(bg);
                        s.set_backdrop_blur(None);
                        s.border_width = w;
                        s.border_color = border_col;
                        s.corners = iney_math::Corners::all(10.0);
                        s.set_shadow(Some(shadow));
                    }
                },
            )
            .child(body)
    })
}

fn find_next_enabled(
    items: &[ContextMenuItem],
    current: Option<usize>,
    delta: isize,
) -> Option<usize> {
    let enabled: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| item.is_interactive().then_some(i))
        .collect();
    if enabled.is_empty() {
        return None;
    }
    let pos = current.and_then(|cur| enabled.iter().position(|&i| i == cur));
    let next_pos = match pos {
        Some(p) => {
            if delta >= 0 {
                (p + delta.unsigned_abs()) % enabled.len()
            } else {
                (p + enabled.len() - (delta.unsigned_abs() % enabled.len())) % enabled.len()
            }
        }
        None if delta < 0 => enabled.len() - 1,
        None => 0,
    };
    Some(enabled[next_pos])
}

type SubmenuFocuserList = Rc<RefCell<Vec<(usize, Rc<dyn Fn()>)>>>;

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_menu_level_content(
    theme: Theme,
    level_open: Signal<bool>,
    on_close_level: &Rc<dyn Fn()>,
    close_root: &Rc<dyn Fn()>,
    items: Vec<ContextMenuItem>,
    parent_focus_restore: Option<FocusHandle>,
    is_root: bool,
) -> (View, Rc<dyn Fn()>) {
    let active_submenu: Signal<Option<usize>> = create_signal(None);
    let focused_idx: Signal<Option<usize>> = create_signal(None);
    let level_focus = FocusHandle::new();
    let submenu_hovered = Rc::new(Cell::new(false));
    let alive = Rc::new(Cell::new(true));
    let close_timer: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));

    {
        let alive_drop = Rc::clone(&alive);
        let timer_drop = Rc::clone(&close_timer);
        on_cleanup(move || {
            alive_drop.set(false);
            if let Some(prev) = timer_drop.borrow_mut().take() {
                prev.cancel();
            }
        });
    }

    create_effect(move || {
        if !level_open.get() {
            active_submenu.set(None);
            focused_idx.set(None);
        }
    });

    let reserve_icon_slot = items.iter().any(ContextMenuItem::has_leading_visual);
    let item_handles: Vec<FocusHandle> = (0..items.len()).map(|_| FocusHandle::new()).collect();
    let submenu_focusers: SubmenuFocuserList = Rc::new(RefCell::new(Vec::new()));

    let items_for_keys = Rc::new(items.clone());
    let handles_for_keys = Rc::new(item_handles.clone());
    let sub_handles_for_keys = Rc::clone(&submenu_focusers);
    let close_level_keys = Rc::clone(on_close_level);
    let close_root_keys = Rc::clone(close_root);

    let focus_first: Rc<dyn Fn()> = {
        let items_ff = Rc::clone(&items_for_keys);
        let handles_ff = Rc::clone(&handles_for_keys);
        Rc::new(move || {
            if let Some(first) = find_next_enabled(&items_ff, None, 1) {
                focused_idx.set(Some(first));
                handles_ff[first].focus();
            } else {
                level_focus.focus();
            }
        })
    };

    let mut container =
        col()
            .w_full()
            .gap(2.0)
            .focus_handle(level_focus)
            .on_key(move |key, mods| {
                if mods.ctrl || mods.alt {
                    return false;
                }
                match key {
                    Key::ArrowDown => {
                        if let Some(next) =
                            find_next_enabled(&items_for_keys, focused_idx.get_untracked(), 1)
                        {
                            focused_idx.set(Some(next));
                            handles_for_keys[next].focus();
                            if !matches!(
                                items_for_keys.get(next),
                                Some(ContextMenuItem::Submenu { .. })
                            ) {
                                active_submenu.set(None);
                            }
                            return true;
                        }
                        false
                    }
                    Key::ArrowUp => {
                        if let Some(next) =
                            find_next_enabled(&items_for_keys, focused_idx.get_untracked(), -1)
                        {
                            focused_idx.set(Some(next));
                            handles_for_keys[next].focus();
                            if !matches!(
                                items_for_keys.get(next),
                                Some(ContextMenuItem::Submenu { .. })
                            ) {
                                active_submenu.set(None);
                            }
                            return true;
                        }
                        false
                    }
                    Key::Home => {
                        if let Some(first) = find_next_enabled(&items_for_keys, None, 1) {
                            focused_idx.set(Some(first));
                            handles_for_keys[first].focus();
                            return true;
                        }
                        false
                    }
                    Key::End => {
                        if let Some(last) = find_next_enabled(&items_for_keys, None, -1) {
                            focused_idx.set(Some(last));
                            handles_for_keys[last].focus();
                            return true;
                        }
                        false
                    }
                    Key::ArrowRight => {
                        if let Some(cur) = focused_idx.get_untracked()
                            && matches!(
                                items_for_keys.get(cur),
                                Some(ContextMenuItem::Submenu {
                                    disabled: false,
                                    ..
                                })
                            )
                        {
                            active_submenu.set(Some(cur));
                            if let Some((_, focus_sub)) = sub_handles_for_keys
                                .borrow()
                                .iter()
                                .find(|(idx, _)| *idx == cur)
                            {
                                focus_sub();
                            }
                            return true;
                        }
                        false
                    }
                    Key::ArrowLeft if !is_root => {
                        active_submenu.set(None);
                        close_level_keys();
                        if let Some(restore) = parent_focus_restore {
                            restore.focus();
                        }
                        true
                    }
                    Key::Escape => {
                        if active_submenu.get_untracked().is_some() {
                            active_submenu.set(None);
                            if let Some(cur) = focused_idx.get_untracked() {
                                handles_for_keys[cur].focus();
                            }
                        } else {
                            close_level_keys();
                            if let Some(restore) = parent_focus_restore {
                                restore.focus();
                            }
                        }
                        true
                    }
                    Key::Enter | Key::Space => {
                        if let Some(cur) = focused_idx.get_untracked()
                            && let Some(item) = items_for_keys.get(cur)
                        {
                            match item {
                                ContextMenuItem::Action {
                                    disabled: false,
                                    keep_open,
                                    on_select,
                                    ..
                                } => {
                                    if !*keep_open {
                                        close_root_keys();
                                    }
                                    on_select();
                                    return true;
                                }
                                ContextMenuItem::Submenu {
                                    disabled: false, ..
                                } => {
                                    active_submenu.set(Some(cur));
                                    if let Some((_, focus_sub)) = sub_handles_for_keys
                                        .borrow()
                                        .iter()
                                        .find(|(idx, _)| *idx == cur)
                                    {
                                        focus_sub();
                                    }
                                    return true;
                                }
                                _ => {}
                            }
                        }
                        false
                    }
                    _ => false,
                }
            });

    let schedule_close_submenu = {
        let alive_s = Rc::clone(&alive);
        let sub_hov = Rc::clone(&submenu_hovered);
        let timer_s = Rc::clone(&close_timer);
        Rc::new(move || {
            if active_submenu.get_untracked().is_none() {
                return;
            }
            if let Some(prev) = timer_s.borrow_mut().take() {
                prev.cancel();
            }
            let alive_t = Rc::clone(&alive_s);
            let sub_hov_t = Rc::clone(&sub_hov);
            let timer_clear = Rc::clone(&timer_s);
            let handle = spawn_local(async move {
                sleep(Duration::from_millis(160)).await;
                let _ = timer_clear.borrow_mut().take();
                if alive_t.get() && !sub_hov_t.get() {
                    active_submenu.set(None);
                }
            });
            *timer_s.borrow_mut() = Some(handle.cancel_handle());
        })
    };

    for (idx, item) in items.into_iter().enumerate() {
        let fh = item_handles[idx];
        match item {
            ContextMenuItem::Separator => {
                container = container.child(
                    row()
                        .w_full()
                        .h(1.0)
                        .margin(Edges::new(3.0, 6.0, 3.0, 6.0))
                        .bind_bg(move || theme.get().border_subtle),
                );
            }
            ContextMenuItem::Header(title) => {
                container = container.child(
                    text(title)
                        .font_size(10.5)
                        .font_weight(650)
                        .padding(Edges::new(4.0, 9.0, 2.0, 9.0))
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text_muted.with_alpha(0.75)),
                );
            }
            ContextMenuItem::Action {
                label,
                icon,
                shortcut,
                disabled,
                danger,
                checked,
                keep_open,
                on_select,
            } => {
                let close = Rc::clone(close_root);
                let sched_close = Rc::clone(&schedule_close_submenu);
                let mut item_row = row()
                    .w_full()
                    .min_h(28.0)
                    .px(8.0)
                    .py(5.0)
                    .gap(8.0)
                    .rounded(6.0)
                    .align_center()
                    .justify_between()
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .cursor(if disabled {
                        CursorShape::Default
                    } else {
                        CursorShape::Pointer
                    })
                    .disabled(disabled)
                    .focusable(!disabled)
                    .focus_handle(fh)
                    .opacity(if disabled { 0.42 } else { 1.0 })
                    .bind_focus_ring(move || theme.get().focus_ring);

                if !disabled {
                    item_row = item_row
                        .bind_hover_bg(move || {
                            let t = theme.get();
                            if danger {
                                t.danger.with_alpha(0.14)
                            } else {
                                t.surface_hover
                            }
                        })
                        .bind_active_bg(move || {
                            let t = theme.get();
                            if danger {
                                t.danger.with_alpha(0.22)
                            } else {
                                t.surface_active
                            }
                        })
                        .bind_bg(move || {
                            let t = theme.get();
                            if focused_idx.get() == Some(idx) {
                                if danger {
                                    t.danger.with_alpha(0.14)
                                } else {
                                    t.surface_hover
                                }
                            } else {
                                Color::TRANSPARENT
                            }
                        })
                        .on_hover(move |h| {
                            if h {
                                focused_idx.set(Some(idx));
                                sched_close();
                            }
                        })
                        .on_focus(move |_| {
                            focused_idx.set(Some(idx));
                        })
                        .on_click(move || {
                            if !keep_open {
                                close();
                            }
                            on_select();
                        });
                }

                let mut left_group = row().flex_grow(1.0).min_w(0.0).gap(8.0).align_center();

                if reserve_icon_slot {
                    let mut slot = row().w(15.0).h(15.0).align_center().justify_center();
                    if let Some(is_checked) = checked {
                        if is_checked {
                            slot = slot.child(icon_colored(Icon::Check, 13.0, move || {
                                let t = theme.get();
                                if danger { t.danger } else { t.accent }
                            }));
                        }
                    } else if let Some(ico) = icon {
                        slot = slot.child(icon_colored(ico, 14.0, move || {
                            let t = theme.get();
                            if danger { t.danger } else { t.text_muted }
                        }));
                    }
                    left_group = left_group.child(slot);
                }

                left_group = left_group.child(
                    text(label)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .font_size(12.5)
                        .font_weight(500)
                        .text_wrap(TextWrap::Ellipsis)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            if danger { t.danger } else { t.text }
                        }),
                );

                item_row = item_row.child(left_group);

                if let Some(sc) = shortcut {
                    item_row = item_row.child(
                        text(sc)
                            .font_size(10.5)
                            .font_family("monospace")
                            .text_wrap(TextWrap::NoWrap)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text_muted.with_alpha(0.75)),
                    );
                }

                container = container.child(item_row);
            }
            ContextMenuItem::Submenu {
                label,
                icon,
                disabled,
                items: sub_items,
            } => {
                let sub_open = create_signal(false);
                let sub_anchor: Signal<Option<NodeId>> = create_signal(None);
                create_effect(move || {
                    sub_open.set(level_open.get() && active_submenu.get() == Some(idx));
                });

                let timer_cancel = Rc::clone(&close_timer);
                let mut trigger = row()
                    .capture_id(move |id| sub_anchor.set(Some(id)))
                    .w_full()
                    .min_h(28.0)
                    .px(8.0)
                    .py(5.0)
                    .gap(8.0)
                    .rounded(6.0)
                    .align_center()
                    .justify_between()
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .cursor(if disabled {
                        CursorShape::Default
                    } else {
                        CursorShape::Pointer
                    })
                    .disabled(disabled)
                    .focusable(!disabled)
                    .focus_handle(fh)
                    .opacity(if disabled { 0.42 } else { 1.0 })
                    .bind_focus_ring(move || theme.get().focus_ring);

                if !disabled {
                    trigger = trigger
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_active_bg(move || theme.get().surface_active)
                        .bind_bg(move || {
                            if active_submenu.get() == Some(idx) || focused_idx.get() == Some(idx) {
                                theme.get().surface_hover
                            } else {
                                Color::TRANSPARENT
                            }
                        })
                        .on_hover(move |h| {
                            if h {
                                if let Some(prev) = timer_cancel.borrow_mut().take() {
                                    prev.cancel();
                                }
                                focused_idx.set(Some(idx));
                                active_submenu.set(Some(idx));
                            }
                        })
                        .on_focus(move |_| {
                            focused_idx.set(Some(idx));
                            active_submenu.set(Some(idx));
                        })
                        .on_click(move || {
                            active_submenu.set(Some(idx));
                        });
                }

                let mut left_group = row().flex_grow(1.0).min_w(0.0).gap(8.0).align_center();

                if reserve_icon_slot {
                    let mut slot = row().w(15.0).h(15.0).align_center().justify_center();
                    if let Some(ico) = icon {
                        slot = slot.child(icon_colored(ico, 14.0, move || theme.get().text_muted));
                    }
                    left_group = left_group.child(slot);
                }

                left_group = left_group.child(
                    text(label)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .font_size(12.5)
                        .font_weight(500)
                        .text_wrap(TextWrap::Ellipsis)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().text),
                );

                trigger = trigger.child(left_group).child(icon_colored(
                    Icon::ChevronRight,
                    12.0,
                    move || theme.get().text_muted,
                ));

                let dismiss_sub: Rc<dyn Fn()> = Rc::new(move || {
                    if active_submenu.get_untracked() == Some(idx) {
                        active_submenu.set(None);
                    }
                });

                let sub_entry = use_entry_spring(
                    SpringConfig::SNAPPY,
                    move || sub_open.get(),
                    move || theme.get().reduced_motion,
                );
                let sub_hov_pop = Rc::clone(&submenu_hovered);
                let timer_sub = Rc::clone(&close_timer);

                let (sub_content, sub_focus_first) = build_menu_level_content(
                    theme,
                    sub_open,
                    &dismiss_sub,
                    close_root,
                    sub_items,
                    Some(fh),
                    false,
                );
                submenu_focusers.borrow_mut().push((idx, sub_focus_first));

                let sub_pop = popover(None, AnchorPlacement::RightStart, 4.0, true)
                    .visible_when(move || sub_open.get())
                    .bind_anchor_node(sub_anchor)
                    .bind_opacity(move || {
                        if sub_open.get() {
                            if theme.get().reduced_motion {
                                1.0
                            } else {
                                0.90 + 0.10 * sub_entry.get().clamp(0.0, 1.0)
                            }
                        } else {
                            0.0
                        }
                    })
                    .bind_transform(move || {
                        if theme.get().reduced_motion {
                            Transform2D::IDENTITY
                        } else {
                            let p = sub_entry.get().clamp(0.0, 1.0);
                            Transform2D::translate((1.0 - p) * -3.0, 0.0)
                        }
                    })
                    .on_hover(move |h| {
                        sub_hov_pop.set(h);
                        if h && let Some(prev) = timer_sub.borrow_mut().take() {
                            prev.cancel();
                        }
                    })
                    .on_dismiss(move || dismiss_sub())
                    .min_w(190.0)
                    .max_w(300.0)
                    .p(5.0)
                    .rounded(10.0)
                    .role(Role::Menu)
                    .bind_style_from(
                        move || {
                            let t = theme.get();
                            let shadow = if t.scheme == ColorScheme::Light {
                                ShadowStyle {
                                    color: Color::BLACK.with_alpha(0.16),
                                    blur_radius: 18.0,
                                    spread: 0.0,
                                    offset: Point::new(0.0, 6.0),
                                }
                            } else {
                                ShadowStyle {
                                    color: Color::BLACK.with_alpha(0.46),
                                    blur_radius: 22.0,
                                    spread: 0.0,
                                    offset: Point::new(0.0, 8.0),
                                }
                            };
                            (
                                theme.surface_recipe(SurfaceRole::Menu),
                                t.surface_elevated,
                                if t.high_contrast { 1.5 } else { 1.0 },
                                t.border,
                                shadow,
                            )
                        },
                        |(recipe, bg, w, border_col, shadow), s| {
                            if let Some(r) = recipe {
                                r.apply_to_style(s, bg, (w, border_col), Some(10.0), Some(shadow));
                            } else {
                                s.set_bg_color(bg);
                                s.set_backdrop_blur(None);
                                s.border_width = w;
                                s.border_color = border_col;
                                s.corners = iney_math::Corners::all(10.0);
                                s.set_shadow(Some(shadow));
                            }
                        },
                    )
                    .child(sub_content);

                container = container.child(trigger).child(sub_pop);
            }
        }
    }

    if is_root {
        level_focus.focus();
    }

    (container, focus_first)
}
