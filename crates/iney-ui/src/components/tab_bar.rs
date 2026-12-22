//! Dynamic, closable IDE / browser tab bar (`tab_bar`) powered by reactive `View::bind_children`.
//!
//! Styled with flush connected tabs (active tab merges directly into the editor canvas with a
//! crisp 2px top accent bar and zero bottom seam, separated by subtle vertical hairlines).

use std::rc::Rc;

use iney_core::{Align, Justify, Role, View, col, row, scroll_x, stack, text};
use iney_math::{Color, Edges, Point};
use iney_platform::CursorShape;
use iney_reactive::Signal;
use iney_text::TextWrap;

use crate::icons::{Icon, icon_colored, icon_muted};
use crate::theme::Theme;

/// Single entry displayed inside a dynamic [`tab_bar`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabItem {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub vector_icon: Option<Icon>,
    pub dirty: bool,
    pub closable: bool,
    pub pinned: bool,
    pub badge: Option<String>,
}

impl TabItem {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: None,
            vector_icon: None,
            dirty: false,
            closable: true,
            pinned: false,
            badge: None,
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    #[must_use]
    pub const fn with_vector_icon(mut self, icon: Icon) -> Self {
        self.vector_icon = Some(icon);
        self
    }

    #[must_use]
    pub const fn with_dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    #[must_use]
    pub const fn with_closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    #[must_use]
    pub const fn with_pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    #[must_use]
    pub fn with_badge(mut self, badge: Option<String>) -> Self {
        self.badge = badge;
        self
    }
}

/// Callback invoked when the user clicks the detach button on the active tab.
pub type TabDetachHandler = Rc<dyn Fn(&str)>;

/// Callback invoked when the user right-clicks a tab `(tab_id, cursor_pos)`.
pub type TabContextHandler = Rc<dyn Fn(&str, Point)>;

/// Dynamic reactive closable tab bar for multi-document editors and workspaces.
///
/// - Rebuilds strictly when `tabs` changes (`View::bind_children`), while active-tab selection
///   and theme switches patch colors in `O(1)` without rebuilding child nodes!
/// - Supports click to select, crisp vector close button, **middle-click** to close, pinned tabs,
///   and optional tab detachment into a floating OS window via `on_detach`.
pub fn tab_bar(
    theme: Theme,
    tabs: Signal<Vec<TabItem>>,
    active_id: Signal<Option<String>>,
    on_select: impl Fn(&str) + 'static,
    on_close: impl Fn(&str) + 'static,
    on_detach: Option<TabDetachHandler>,
) -> View {
    tab_bar_with_context(theme, tabs, active_id, on_select, on_close, on_detach, None)
}

/// Dynamic reactive [`tab_bar`] variant supporting per-tab right-click context menus.
#[allow(clippy::too_many_lines)]
pub fn tab_bar_with_context(
    theme: Theme,
    tabs: Signal<Vec<TabItem>>,
    active_id: Signal<Option<String>>,
    on_select: impl Fn(&str) + 'static,
    on_close: impl Fn(&str) + 'static,
    on_detach: Option<TabDetachHandler>,
    on_context_menu: Option<TabContextHandler>,
) -> View {
    let on_select: Rc<dyn Fn(&str)> = Rc::new(on_select);
    let on_close: Rc<dyn Fn(&str)> = Rc::new(on_close);

    let strip = scroll_x()
        .flex_grow(1.0)
        .min_w(0.0)
        .h(36.0)
        .gap(0.0)
        .align_center()
        .role(Role::TabList)
        .bind_children(
            move || tabs.get(),
            move |items| {
                items
                    .into_iter()
                    .map(|item| {
                        let id_bg = item.id.clone();
                        let id_hover = item.id.clone();
                        let id_bar = item.id.clone();
                        let id_bot = item.id.clone();
                        let id_txt = item.id.clone();
                        let id_ico = item.id.clone();
                        let id_sel = item.id.clone();
                        let id_mid = item.id.clone();
                        let id_close = item.id.clone();
                        let id_rc = item.id.clone();
                        let id_pin = item.id.clone();
                        let select_cb = Rc::clone(&on_select);
                        let close_cb = Rc::clone(&on_close);
                        let close_mid_cb = Rc::clone(&on_close);
                        let ctx_cb = on_context_menu.clone();
                        let pinned = item.pinned;
                        let closable = item.closable && !pinned;

                        let mut inner = row().px(12.0).flex_grow(1.0).gap(7.0).align_center();
                        if let Some(vico) = item.vector_icon {
                            inner = inner.child(icon_colored(vico, 13.5, move || {
                                let t = theme.get();
                                if active_id.get().as_deref() == Some(id_ico.as_str()) {
                                    t.accent
                                } else {
                                    t.text_muted
                                }
                            }));
                        } else if let Some(icon) = item.icon {
                            inner = inner.child(
                                text(icon)
                                    .font_size(12.0)
                                    .text_wrap(TextWrap::NoWrap)
                                    .trim_text_box()
                                    .bind_text_color(move || theme.get().accent),
                            );
                        }
                        inner = inner.child(
                            text(item.title.clone())
                                .font_size(12.5)
                                .font_weight(550)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box()
                                .bind_text_color(move || {
                                    let t = theme.get();
                                    if active_id.get().as_deref() == Some(id_txt.as_str()) {
                                        t.text
                                    } else {
                                        t.text_muted
                                    }
                                }),
                        );
                        if item.dirty {
                            inner = inner.child(
                                row()
                                    .w(6.5)
                                    .h(6.5)
                                    .rounded(3.25)
                                    .bind_bg(move || theme.get().warning),
                            );
                        }
                        if let Some(badge_txt) = item.badge {
                            inner = inner.child(
                                row()
                                    .px(5.0)
                                    .py(1.5)
                                    .rounded(999.0)
                                    .bind_bg(move || theme.get().danger.with_alpha(0.20))
                                    .child(
                                        text(badge_txt)
                                            .font_size(10.0)
                                            .font_weight(700)
                                            .font_family("monospace")
                                            .text_wrap(TextWrap::NoWrap)
                                            .trim_text_box()
                                            .bind_text_color(move || theme.get().danger),
                                    ),
                            );
                        }
                        if pinned {
                            inner = inner.child(
                                row().w(16.0).h(16.0).align_center().justify_center().child(
                                    icon_colored(Icon::Pin, 11.5, move || {
                                        let t = theme.get();
                                        if active_id.get().as_deref() == Some(id_pin.as_str()) {
                                            t.accent
                                        } else {
                                            t.text_muted
                                        }
                                    }),
                                ),
                            );
                        } else if closable {
                            inner = inner.child(
                                row()
                                    .w(18.0)
                                    .h(18.0)
                                    .rounded(4.0)
                                    .align_center()
                                    .justify_center()
                                    .hit_slop(Edges::all(3.0))
                                    .cursor(CursorShape::Pointer)
                                    .role(Role::Button)
                                    .aria_label(format!("Close {}", item.title))
                                    .bind_hover_bg(move || theme.get().surface_active)
                                    .on_click(move || close_cb(&id_close))
                                    .child(icon_muted(theme, Icon::Close, 10.5)),
                            );
                        }

                        // Flush connected IDE tab: active tab merges seamlessly into `bg` below
                        // (bottom seam hidden on active tab, 2px top accent bar active).
                        let mut tab = row()
                            .h(36.0)
                            .align(Align::Stretch)
                            .cursor(CursorShape::Pointer)
                            .role(Role::Tab)
                            .aria_label(item.title)
                            .bind_bg(move || {
                                let t = theme.get();
                                if active_id.get().as_deref() == Some(id_bg.as_str()) {
                                    t.bg
                                } else {
                                    Color::TRANSPARENT
                                }
                            })
                            .bind_hover_bg(move || {
                                let t = theme.get();
                                if active_id.get().as_deref() == Some(id_hover.as_str()) {
                                    t.bg
                                } else {
                                    t.surface_hover
                                }
                            })
                            .bind_focus_ring(move || theme.get().focus_ring)
                            .on_click(move || select_cb(&id_sel))
                            .child(
                                col()
                                    .h_full()
                                    .align(Align::Stretch)
                                    .child(row().w_full().h(2.0).bind_bg(move || {
                                        let t = theme.get();
                                        if active_id.get().as_deref() == Some(id_bar.as_str()) {
                                            t.accent
                                        } else {
                                            Color::TRANSPARENT
                                        }
                                    }))
                                    .child(inner)
                                    .child(row().w_full().h(1.0).bind_bg(move || {
                                        let t = theme.get();
                                        if active_id.get().as_deref() == Some(id_bot.as_str()) {
                                            Color::TRANSPARENT
                                        } else {
                                            t.border_subtle
                                        }
                                    })),
                            )
                            .child(
                                row()
                                    .w(1.0)
                                    .h_full()
                                    .bind_bg(move || theme.get().border_subtle),
                            );

                        if closable {
                            tab = tab.on_middle_click(move || close_mid_cb(&id_mid));
                        }
                        if let Some(cb) = ctx_cb {
                            tab = tab.on_right_click(move |pos| cb(&id_rc, pos));
                        }
                        tab
                    })
                    .collect()
            },
        );

    let mut right_actions = row()
        .h(36.0)
        .padding(Edges::new(0.0, 6.0, 0.0, 4.0))
        .align_center();

    if let Some(detach_cb) = on_detach {
        right_actions = right_actions.child(
            row()
                .w(26.0)
                .h(26.0)
                .rounded(6.0)
                .align_center()
                .justify_center()
                .hit_slop(Edges::all(4.0))
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Detach active tab into a new window")
                .visible_when(move || active_id.get().is_some())
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_active_bg(move || theme.get().surface_active)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || {
                    if let Some(id) = active_id.get_untracked() {
                        detach_cb(&id);
                    }
                })
                .child(icon_muted(theme, Icon::PopOut, 13.5)),
        );
    }

    // Full-width bottom hairline underneath the tab strip; the active tab paints `t.bg` across
    // the full 36px height so the hairline breaks cleanly right beneath the active tab!
    stack()
        .w_full()
        .h(36.0)
        .align(Align::Stretch)
        .justify(Justify::End)
        .bind_bg(move || theme.get().surface)
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
        .child(
            row()
                .w_full()
                .h(36.0)
                .align(Align::Stretch)
                .child(strip)
                .child(right_actions),
        )
}
