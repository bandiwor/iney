//! Adaptive window chrome (CSD Titlebar with drag, window controls, center slot,
//! and automatic SSD respect when compositor enforces server-side decorations).

use iney_core::{Role, View, WindowCommand, WindowCommandQueue, row, text};
use iney_math::{Color, Edges};
use iney_platform::{CursorShape, DecorationMode};
use iney_reactive::create_signal;
use iney_text::TextWrap;

use crate::theme::Theme;

/// Compact CSD titlebar (`44px`, keeping header chrome well under 12% of viewport height).
///
/// - Dragging the dedicated title/spacer region initiates a native window move
///   (`WindowCommand::StartDrag`) without intercepting right-side window controls.
/// - Window controls (`—`, `□`, `×`) automatically hide when `decoration_mode == ServerSide`.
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

    let mut left = row().gap(10.0).align_center().child(
        text(title)
            .font_size(14.0)
            .font_weight(650)
            .text_wrap(TextWrap::NoWrap)
            .bind_text_color(move || theme.get().text),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            text(sub)
                .font_size(12.0)
                .container_query(|avail_w, s| {
                    s.display = if avail_w < 260.0 {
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
        .h_full()
        .gap(12.0)
        .align_center()
        .justify_between()
        .on_pointer_down(move |_, _| {
            drag_cmds.push(WindowCommand::StartDrag);
        })
        .child(left);
    if let Some(center) = center_slot {
        drag_region = drag_region.child(center);
    }

    let mut controls = row().gap(6.0).align_center();
    if let Some(extra) = right_slot {
        controls = controls.child(extra);
    }

    if decoration_mode == DecorationMode::ClientSide {
        controls = controls
            .child(window_ctrl_btn(
                theme,
                "—",
                "Minimize window",
                false,
                move || {
                    min_cmds.push(WindowCommand::Minimize);
                },
            ))
            .child(window_ctrl_btn(
                theme,
                "□",
                "Toggle maximize window",
                false,
                move || {
                    max_cmds.push(WindowCommand::ToggleMaximize);
                },
            ))
            .child(window_ctrl_btn(
                theme,
                "×",
                "Close window",
                true,
                move || {
                    close_cmds.push(WindowCommand::Close);
                },
            ));
    }

    row()
        .w_full()
        .h(44.0)
        .px(14.0)
        .gap(12.0)
        .align_center()
        .justify_between()
        .role(Role::Header)
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(drag_region)
        .child(controls)
}

fn window_ctrl_btn(
    theme: Theme,
    glyph: &'static str,
    label: &'static str,
    is_close: bool,
    on_click: impl Fn() + 'static,
) -> View {
    let hovered = create_signal(false);
    row()
        .w(28.0)
        .h(28.0)
        .rounded(7.0)
        .align_center()
        .justify_center()
        .hit_slop(Edges::all(4.0))
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(label)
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
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_hover(move |h| hovered.set(h))
        .on_click(on_click)
        .child(
            text(glyph)
                .font_size(13.0)
                .font_weight(600)
                .trim_text_box()
                .bind_text_color(move || {
                    let t = theme.get();
                    if is_close && hovered.get() {
                        t.danger_fg
                    } else {
                        t.text
                    }
                }),
        )
}
