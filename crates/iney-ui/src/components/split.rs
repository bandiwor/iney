//! Draggable desktop split pane (`resizable_split`) for Telegram-style sidebars and IDE layouts.

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{Length, Role, View, col, row};
use iney_math::Edges;
use iney_platform::{CursorShape, Key};
use iney_reactive::{Signal, create_signal};

use crate::theme::Theme;

/// Orientation of a [`resizable_split`] container.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SplitOrientation {
    /// Side-by-side panes separated by a vertical draggable divider (`EwResize`).
    #[default]
    Horizontal,
    /// Stacked panes separated by a horizontal draggable divider (`NsResize`).
    Vertical,
}

/// Sizing constraints and interaction policy for [`resizable_split`] and [`resizable_split_collapsible`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitConfig {
    pub min_first: f32,
    pub max_first: f32,
    pub min_second: f32,
    pub default_first: f32,
    pub handle_size: f32,
    /// When `true`, the controlled pixel `Signal<f32>` sizes the **second** pane (e.g. a bottom
    /// terminal/problems panel or right inspector) while the first pane grows to fill remaining space.
    pub size_second: bool,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            min_first: 160.0,
            max_first: 640.0,
            min_second: 200.0,
            default_first: 240.0,
            handle_size: 8.0,
            size_second: false,
        }
    }
}

/// Desktop draggable split pane with mouse-drag handle, double-click reset, keyboard arrow
/// resizing (`ArrowLeft`/`Right` or `ArrowUp`/`Down`, `Shift` for 48px steps, `Home`/`End`),
/// and reactive `Signal<f32>` binding for effortless persistence in `iney-storage`.
pub fn resizable_split(
    theme: Theme,
    orientation: SplitOrientation,
    first_size: Signal<f32>,
    config: SplitConfig,
    first: View,
    second: View,
) -> View {
    let always_open = create_signal(true);
    resizable_split_collapsible(
        theme,
        orientation,
        first_size,
        always_open,
        always_open,
        config,
        first,
        second,
    )
}

/// Like [`resizable_split`], with reactive collapse signals for each pane (preserving pane size
/// and DOM state without rebuilding subtrees when toggling IDE sidebars or bottom panels).
#[allow(clippy::too_many_arguments)]
pub fn resizable_split_collapsible(
    theme: Theme,
    orientation: SplitOrientation,
    pane_size: Signal<f32>,
    first_visible: Signal<bool>,
    second_visible: Signal<bool>,
    config: SplitConfig,
    first: View,
    second: View,
) -> View {
    let container_extent = Rc::new(Cell::new(0.0_f32));
    let drag_start = Rc::new(Cell::new((0.0_f32, config.default_first)));
    let hovered = create_signal(false);
    let size_second = config.size_second;
    let first_size = pane_size;

    let clamp_size = {
        let ext = Rc::clone(&container_extent);
        move |raw: f32| -> f32 {
            let total = ext.get();
            if total <= 0.0 {
                return raw.clamp(config.min_first, config.max_first.max(config.min_first));
            }
            let avail = (total - config.handle_size).max(0.0);
            if avail >= config.min_first + config.min_second {
                let upper = (avail - config.min_second)
                    .min(config.max_first)
                    .max(config.min_first);
                raw.clamp(config.min_first, upper)
            } else {
                // Container is narrower than min_first + min_second + handle: preserve handle & both panes.
                let upper = (avail - config.min_second)
                    .max(avail * 0.5)
                    .min(config.max_first)
                    .clamp(0.0, avail);
                let lower = config.min_first.min(upper);
                raw.clamp(lower, upper)
            }
        }
    };

    let clamp_down = clamp_size.clone();
    let clamp_move = clamp_size.clone();
    let clamp_key = clamp_size.clone();
    let clamp_dbl = clamp_size.clone();
    let clamp_layout = clamp_size;

    let ds_down = Rc::clone(&drag_start);
    let ds_move = Rc::clone(&drag_start);

    let hairline = match orientation {
        SplitOrientation::Horizontal => col()
            .h_full()
            .bind_width(move || {
                if hovered.get() {
                    Length::Px(2.0)
                } else {
                    Length::Px(1.0)
                }
            })
            .bind_bg(move || {
                let t = theme.get();
                if hovered.get() {
                    t.accent
                } else {
                    t.border_subtle
                }
            }),
        SplitOrientation::Vertical => row()
            .w_full()
            .bind_height(move || {
                if hovered.get() {
                    Length::Px(2.0)
                } else {
                    Length::Px(1.0)
                }
            })
            .bind_bg(move || {
                let t = theme.get();
                if hovered.get() {
                    t.accent
                } else {
                    t.border_subtle
                }
            }),
    };

    let mut handle = match orientation {
        SplitOrientation::Horizontal => col()
            .w(config.handle_size.max(1.0))
            .h_full()
            .align_center()
            .justify_center()
            .cursor(CursorShape::EwResize)
            .hit_slop(Edges::symmetric(5.0, 0.0)),
        SplitOrientation::Vertical => row()
            .w_full()
            .h(config.handle_size.max(1.0))
            .align_center()
            .justify_center()
            .cursor(CursorShape::NsResize)
            .hit_slop(Edges::symmetric(0.0, 5.0)),
    };

    handle = handle
        .role(Role::Separator)
        .aria_label("Resize split pane")
        .focusable(true)
        .visible_when(move || first_visible.get() && second_visible.get())
        .bind_bg(move || iney_math::Color::TRANSPARENT)
        .on_hover(move |h| hovered.set(h))
        .on_pointer_down(move |pos, _| {
            let axis = match orientation {
                SplitOrientation::Horizontal => pos.x,
                SplitOrientation::Vertical => pos.y,
            };
            let cur = clamp_down(first_size.get_untracked());
            ds_down.set((axis, cur));
        })
        .on_pointer_move(move |pos, _| {
            let axis = match orientation {
                SplitOrientation::Horizontal => pos.x,
                SplitOrientation::Vertical => pos.y,
            };
            let (start_axis, start_size) = ds_move.get();
            let delta = if size_second {
                start_axis - axis
            } else {
                axis - start_axis
            };
            first_size.set(clamp_move(start_size + delta));
        })
        .on_double_click(move || {
            first_size.set(clamp_dbl(config.default_first));
        })
        .on_key(move |key, mods| {
            let step = if mods.shift { 48.0 } else { 16.0 };
            let cur = first_size.get_untracked();
            let sign = if size_second { -1.0 } else { 1.0 };
            match (orientation, key) {
                (SplitOrientation::Horizontal, Key::ArrowLeft)
                | (SplitOrientation::Vertical, Key::ArrowUp) => {
                    first_size.set(clamp_key(cur - step * sign));
                    true
                }
                (SplitOrientation::Horizontal, Key::ArrowRight)
                | (SplitOrientation::Vertical, Key::ArrowDown) => {
                    first_size.set(clamp_key(cur + step * sign));
                    true
                }
                (_, Key::Home) => {
                    first_size.set(clamp_key(config.min_first));
                    true
                }
                (_, Key::End) => {
                    first_size.set(clamp_key(config.max_first));
                    true
                }
                _ => false,
            }
        })
        .child(hairline);

    let ext_layout = Rc::clone(&container_extent);
    let update_extent = move |size: iney_math::Size| {
        let extent = match orientation {
            SplitOrientation::Horizontal => size.width,
            SplitOrientation::Vertical => size.height,
        };
        if extent.is_finite() && extent > 0.0 {
            ext_layout.set(extent);
            if first_visible.get_untracked() && second_visible.get_untracked() {
                let cur = first_size.get_untracked();
                let clamped = clamp_layout(cur);
                if (clamped - cur).abs() > 0.25 {
                    first_size.set(clamped);
                }
            }
        }
    };

    match orientation {
        SplitOrientation::Horizontal => {
            let first_pane = if size_second {
                col()
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .visible_when(move || first_visible.get())
                    .clip()
                    .child(first)
            } else {
                col()
                    .h_full()
                    .visible_when(move || first_visible.get())
                    .bind_width(move || {
                        if second_visible.get() {
                            Length::Px(first_size.get().max(0.0))
                        } else {
                            Length::Fill
                        }
                    })
                    .clip()
                    .child(first)
            };
            let second_pane = if size_second {
                col()
                    .h_full()
                    .visible_when(move || second_visible.get())
                    .bind_width(move || {
                        if first_visible.get() {
                            Length::Px(first_size.get().max(0.0))
                        } else {
                            Length::Fill
                        }
                    })
                    .clip()
                    .child(second)
            } else {
                col()
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .visible_when(move || second_visible.get())
                    .clip()
                    .child(second)
            };
            row()
                .w_full()
                .h_full()
                .clip()
                .on_layout_size(update_extent)
                .child(first_pane)
                .child(handle)
                .child(second_pane)
        }
        SplitOrientation::Vertical => {
            let first_pane = if size_second {
                col()
                    .w_full()
                    .flex_grow(1.0)
                    .min_h(0.0)
                    .visible_when(move || first_visible.get())
                    .clip()
                    .child(first)
            } else {
                col()
                    .w_full()
                    .visible_when(move || first_visible.get())
                    .bind_height(move || {
                        if second_visible.get() {
                            Length::Px(first_size.get().max(0.0))
                        } else {
                            Length::Fill
                        }
                    })
                    .clip()
                    .child(first)
            };
            let second_pane = if size_second {
                col()
                    .w_full()
                    .visible_when(move || second_visible.get())
                    .bind_height(move || {
                        if first_visible.get() {
                            Length::Px(first_size.get().max(0.0))
                        } else {
                            Length::Fill
                        }
                    })
                    .clip()
                    .child(second)
            } else {
                col()
                    .w_full()
                    .flex_grow(1.0)
                    .min_h(0.0)
                    .visible_when(move || second_visible.get())
                    .clip()
                    .child(second)
            };
            col()
                .w_full()
                .h_full()
                .clip()
                .on_layout_size(update_extent)
                .child(first_pane)
                .child(handle)
                .child(second_pane)
        }
    }
}
