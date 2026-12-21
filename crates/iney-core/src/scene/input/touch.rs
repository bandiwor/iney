//! Touch gesture state machine (tap vs scroll slop vs cancellation).

use iney_math::Point;
use iney_platform::{MouseButton, TouchPhase};

use super::super::{ActiveTouch, DirtyFlags, Scene};

impl Scene {
    /// Routes touch contact gestures (`Started`, `Moved`, `Ended`, `Cancelled`) tracked by
    /// `touch_id`: short taps activate controls, drags scroll scrollable containers, and
    /// `Cancelled` aborts the active gesture without firing clicks.
    pub fn handle_touch(&mut self, touch_id: i32, phase: TouchPhase, pos: Point) {
        const SCROLL_SLOP_PX: f32 = 8.0;

        match phase {
            TouchPhase::Started => {
                if self.active_touch.is_some() {
                    return;
                }
                self.active_touch = Some(ActiveTouch {
                    id: touch_id,
                    start_pos: pos,
                    last_pos: pos,
                    scrolling: false,
                });
                self.handle_pointer_move(pos);
                self.handle_pointer_button(MouseButton::Left, true, pos);
            }
            TouchPhase::Moved => {
                let Some(mut active) = self.active_touch else {
                    return;
                };
                if active.id != touch_id {
                    return;
                }
                let prev = active.last_pos;
                active.last_pos = pos;
                let dist = ((pos.x - active.start_pos.x).powi(2)
                    + (pos.y - active.start_pos.y).powi(2))
                .sqrt();
                let dragging_capture = self.drag_capture_node.is_some();
                if !dragging_capture && (active.scrolling || dist > SCROLL_SLOP_PX) {
                    if !active.scrolling {
                        active.scrolling = true;
                        self.cancel_active_press();
                    }
                    self.active_touch = Some(active);
                    self.pointer_pos = pos;
                    let dx = (prev.x - pos.x) / 3.0;
                    let dy = (prev.y - pos.y) / 3.0;
                    if dx.abs() > 0.01 || dy.abs() > 0.01 {
                        self.handle_scroll(dx, dy);
                    }
                } else {
                    self.active_touch = Some(active);
                    self.handle_pointer_move(pos);
                }
            }
            TouchPhase::Ended => {
                let Some(active) = self.active_touch else {
                    return;
                };
                if active.id != touch_id {
                    return;
                }
                self.active_touch = None;
                if active.scrolling {
                    self.cancel_active_press();
                } else {
                    self.handle_pointer_move(pos);
                    self.handle_pointer_button(MouseButton::Left, false, pos);
                }
            }
            TouchPhase::Cancelled => {
                if self.active_touch.is_some_and(|t| t.id == touch_id) {
                    self.active_touch = None;
                }
                self.cancel_active_press();
            }
        }
    }

    fn cancel_active_press(&mut self) {
        self.pressed_node = None;
        self.drag_capture_node = None;
        self.pending_ui_drag = None;
        self.cancel_ui_drag();
        let pressed = std::mem::take(&mut self.pressed_chain);
        for id in pressed {
            if let Some(n) = self.node_mut(id) {
                n.interaction.set_pressed(false);
                n.dirty.insert(DirtyFlags::PAINT);
            }
        }
        self.needs_redraw = true;
    }
}
