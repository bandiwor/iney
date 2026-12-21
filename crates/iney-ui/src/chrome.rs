//! Adaptive window chrome (CSD Titlebar with drag, pure-vector window controls, balanced
//! center slot, bottom hairline, and automatic SSD respect when compositor enforces server-side
//! decorations).

use iney_core::{Role, View, WindowCommand, WindowCommandQueue, col, row, text};
use iney_math::{Color, Edges};
use iney_platform::{CursorShape, DecorationMode};
use iney_reactive::create_signal;
use iney_text::TextWrap;

use crate::icons::{Icon, icon_colored};
use crate::theme::Theme;

/// Compact CSD titlebar (`42px` + `1px` bottom hairline, keeping header chrome well under 10%
/// of viewport height).
///
/// - Dragging the dedicated title/spacer region initiates a native window move
///   (`WindowCommand::StartDrag`) without intercepting right-side toolbar or window controls.
/// - Pure-vector ghost window controls (`Minimize`, `Maximize`, `Close`) automatically hide when
///   `decoration_mode == ServerSide`.
#[allow(clippy::too_many_arguments)]
pub fn titlebar(
    theme: Theme,
    title: impl Into<String>,
    subtitle: Option<String>,
    center_slot: Option<View>,
    right_slot: Option<View>,
    decoration_mode: DecorationMode,
    commands: WindowCommandQueue,
) -> View {
    let drag_cmds = commands.clone();
    let min_cmds = commands.clone();
    let max_cmds = commands.clone();
    let close_cmds = commands;

    let mut left = row().gap(8.0).align_center().child(
        text(title)
            .font_size(13.0)
            .font_weight(650)
            .text_wrap(TextWrap::NoWrap)
            .trim_text_box()
            .bind_text_color(move || theme.get().text),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            text(sub)
                .font_size(11.5)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .container_query(|avail_w, s| {
                    s.display = if avail_w < 240.0 {
                        iney_core::DisplayMode::None
                    } else {
                        iney_core::DisplayMode::FlexColumn
                    };
                })
                .bind_text_color(move || theme.get().text_muted),
        );
    }

    let mut drag_region = row()
        .flex_grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(12.0)
        .align_center()
        .on_pointer_down(move |_, _| {
            drag_cmds.push(WindowCommand::StartDrag);
        });
    if let Some(center) = center_slot {
        drag_region = drag_region
            .child(left)
            .child(row().flex_grow(1.0).min_w(10.0).h_full())
            .child(center)
            .child(row().flex_grow(1.0).min_w(10.0).h_full());
    } else {
        drag_region = drag_region.child(left.flex_grow(1.0).min_w(0.0));
    }

    let has_right = right_slot.is_some();
    let mut controls = row().gap(3.0).align_center();
    if let Some(extra) = right_slot {
        controls = controls.child(extra);
    }

    if decoration_mode == DecorationMode::ClientSide {
        if has_right {
            controls = controls.child(
                row()
                    .w(1.0)
                    .h(16.0)
                    .margin(Edges::horizontal(5.0))
                    .bind_bg(move || theme.get().border_subtle),
            );
        }
        controls = controls
            .child(window_ctrl_btn(
                theme,
                Icon::Minimize,
                "Minimize window",
                false,
                move || {
                    min_cmds.push(WindowCommand::Minimize);
                },
            ))
            .child(window_ctrl_btn(
                theme,
                Icon::Maximize,
                "Toggle maximize window",
                false,
                move || {
                    max_cmds.push(WindowCommand::ToggleMaximize);
                },
            ))
            .child(window_ctrl_btn(
                theme,
                Icon::Close,
                "Close window",
                true,
                move || {
                    close_cmds.push(WindowCommand::Close);
                },
            ));
    }

    col()
        .w_full()
        .role(Role::Header)
        .bind_bg(move || theme.get().surface)
        .child(
            row()
                .w_full()
                .h(41.0)
                .px(12.0)
                .gap(10.0)
                .align_center()
                .justify_between()
                .child(drag_region)
                .child(controls),
        )
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle),
        )
}

fn window_ctrl_btn(
    theme: Theme,
    kind: Icon,
    label: &'static str,
    is_close: bool,
    on_click: impl Fn() + 'static,
) -> View {
    let hovered = create_signal(false);
    row()
        .w(28.0)
        .h(28.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(label)
        .bind_bg(move || Color::TRANSPARENT)
        .bind_hover_bg(move || {
            let t = theme.get();
            if is_close { t.danger } else { t.surface_hover }
        })
        .bind_active_bg(move || {
            let t = theme.get();
            if is_close {
                t.danger.mix_oklab(Color::BLACK, 0.18)
            } else {
                t.surface_active
            }
        })
        .bind_style_from(
            move || {
                let t = theme.get();
                if t.high_contrast {
                    (1.0, t.border)
                } else {
                    (0.0, Color::TRANSPARENT)
                }
            },
            |(w, c), s| {
                s.border_width = w;
                s.border_color = c;
            },
        )
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| hovered.set(h))
        .on_click(on_click)
        .child(icon_colored(kind, 13.0, move || {
            let t = theme.get();
            if is_close && hovered.get() {
                t.danger_fg
            } else if hovered.get() {
                t.text
            } else {
                t.text_muted
            }
        }))
}
