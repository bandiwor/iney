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

/// Sizing constraints and interaction policy for [`resizable_split`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitConfig {
    pub min_first: f32,
    pub max_first: f32,
    pub min_second: f32,
    pub default_first: f32,
    pub handle_size: f32,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            min_first: 160.0,
            max_first: 640.0,
            min_second: 200.0,
            default_first: 240.0,
            handle_size: 8.0,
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
    let container_extent = Rc::new(Cell::new(0.0_f32));
    let drag_start = Rc::new(Cell::new((0.0_f32, config.default_first)));
    let hovered = create_signal(false);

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

    let grip = match orientation {
        SplitOrientation::Horizontal => col().w(2.0).h(32.0).rounded(1.0).bind_bg(move || {
            let t = theme.get();
            if hovered.get() { t.accent } else { t.border }
        }),
        SplitOrientation::Vertical => col().w(32.0).h(2.0).rounded(1.0).bind_bg(move || {
            let t = theme.get();
            if hovered.get() { t.accent } else { t.border }
        }),
    };

    let mut handle = match orientation {
        SplitOrientation::Horizontal => col()
            .w(config.handle_size)
            .h_full()
            .align_center()
            .justify_center()
            .cursor(CursorShape::EwResize)
            .hit_slop(Edges::symmetric(4.0, 0.0)),
        SplitOrientation::Vertical => row()
            .w_full()
            .h(config.handle_size)
            .align_center()
            .justify_center()
            .cursor(CursorShape::NsResize)
            .hit_slop(Edges::symmetric(0.0, 4.0)),
    };

    handle = handle
        .role(Role::Separator)
        .aria_label("Resize split pane")
        .focusable(true)
        .bind_bg(move || {
            let t = theme.get();
            if hovered.get() {
                t.accent.with_alpha(0.16)
            } else {
                t.border_subtle.with_alpha(0.25)
            }
        })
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
            first_size.set(clamp_move(start_size + (axis - start_axis)));
        })
        .on_double_click(move || {
            first_size.set(clamp_dbl(config.default_first));
        })
        .on_key(move |key, mods| {
            let step = if mods.shift { 48.0 } else { 16.0 };
            let cur = first_size.get_untracked();
            match (orientation, key) {
                (SplitOrientation::Horizontal, Key::ArrowLeft)
                | (SplitOrientation::Vertical, Key::ArrowUp) => {
                    first_size.set(clamp_key(cur - step));
                    true
                }
                (SplitOrientation::Horizontal, Key::ArrowRight)
                | (SplitOrientation::Vertical, Key::ArrowDown) => {
                    first_size.set(clamp_key(cur + step));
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
        .child(grip);

    let ext_layout = Rc::clone(&container_extent);
    let update_extent = move |size: iney_math::Size| {
        let extent = match orientation {
            SplitOrientation::Horizontal => size.width,
            SplitOrientation::Vertical => size.height,
        };
        if extent.is_finite() && extent > 0.0 {
            ext_layout.set(extent);
            let cur = first_size.get_untracked();
            let clamped = clamp_layout(cur);
            if (clamped - cur).abs() > 0.25 {
                first_size.set(clamped);
            }
        }
    };

    match orientation {
        SplitOrientation::Horizontal => row()
            .w_full()
            .h_full()
            .clip()
            .on_layout_size(update_extent)
            .child(
                col()
                    .h_full()
                    .bind_width(move || Length::Px(first_size.get().max(0.0)))
                    .clip()
                    .child(first),
            )
            .child(handle)
            .child(
                col()
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .clip()
                    .child(second),
            ),
        SplitOrientation::Vertical => col()
            .w_full()
            .h_full()
            .clip()
            .on_layout_size(update_extent)
            .child(
                col()
                    .w_full()
                    .bind_height(move || Length::Px(first_size.get().max(0.0)))
                    .clip()
                    .child(first),
            )
            .child(handle)
            .child(
                col()
                    .w_full()
                    .flex_grow(1.0)
                    .min_h(0.0)
                    .clip()
                    .child(second),
            ),
    }
}
