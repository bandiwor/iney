//! Pointer motion, hover tracking, drag-capture movement, and wheel scrolling.

use iney_math::Point;
use iney_platform::CursorShape;

use super::super::{ActiveUiDrag, DirtyFlags, NodeContent, Scene, WheelEvent};
use crate::NodeId;
use crate::style::{Overflow, OverlayKind, ScrollDirection};

impl Scene {
    pub fn handle_pointer_move(&mut self, pos: Point) {
        self.pointer_pos = pos;

        // Promote a pending UI drag once the pointer moves past the 5px click threshold.
        if let Some((_, start_pos, _)) = &self.pending_ui_drag {
            let dx = pos.x - start_pos.x;
            let dy = pos.y - start_pos.y;
            if dx * dx + dy * dy >= 25.0 {
                let (src, _, payload) = self.pending_ui_drag.take().expect("pending drag");
                self.pressed_node = None;
                self.active_ui_drag = Some(ActiveUiDrag {
                    source: src,
                    payload,
                    pos,
                    hovered_target: None,
                });
            }
        }

        // Live internal UI drag-and-drop tracking.
        if self.active_ui_drag.is_some() {
            let hit = self.hit_test(pos);
            let (source, kind, prev_target) = {
                let drag = self.active_ui_drag.as_ref().expect("active drag");
                (drag.source, drag.payload.kind.clone(), drag.hovered_target)
            };
            let next_target = self.find_drop_target_for_kind(hit, &kind, source);
            if let Some(drag) = self.active_ui_drag.as_mut() {
                drag.pos = pos;
                drag.hovered_target = next_target;
            }
            self.set_drop_hover_target(prev_target, next_target, false);
            self.cursor_shape = if next_target.is_some() {
                CursorShape::Grabbing
            } else {
                CursorShape::NotAllowed
            };
            self.needs_redraw = true;
            return;
        }

        // Active pointer capture (Slider/Splitter drag or TextInput/RichText mouse-drag selection).
        if let Some(cap_id) = self.drag_capture_node {
            if self.handle_drag_capture_move(cap_id, pos) {
                return;
            }
            self.drag_capture_node = None;
        }

        let next = self.hit_test(pos);
        if next != self.hovered_chain.first().copied() {
            let next_chain = self.ancestor_chain(next);
            if next_chain != self.hovered_chain {
                let old_chain = std::mem::replace(&mut self.hovered_chain, next_chain);
                let mut visual_change = false;
                let mut leave_cbs = Vec::new();
                for &old_id in &old_chain {
                    if !self.hovered_chain.contains(&old_id)
                        && let Some(n) = self.node_mut(old_id)
                    {
                        n.interaction.set_hovered(false);
                        if n.rare.as_deref().is_some_and(|r| r.hover_bg.is_some()) {
                            n.dirty.insert(DirtyFlags::PAINT);
                            visual_change = true;
                        }
                        if let NodeContent::RichText(data) = &mut n.content
                            && data.hovered_link.take().is_some()
                        {
                            n.dirty.insert(DirtyFlags::PAINT);
                            visual_change = true;
                        }
                        if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_hover.clone()) {
                            leave_cbs.push((old_id, cb));
                        }
                    }
                }
                let entered: Vec<NodeId> = self
                    .hovered_chain
                    .iter()
                    .copied()
                    .filter(|id| !old_chain.contains(id))
                    .collect();
                let mut enter_cbs = Vec::new();
                for new_id in entered {
                    if let Some(n) = self.node_mut(new_id) {
                        n.interaction.set_hovered(true);
                        if n.rare.as_deref().is_some_and(|r| r.hover_bg.is_some()) {
                            n.dirty.insert(DirtyFlags::PAINT);
                            visual_change = true;
                        }
                        if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_hover.clone()) {
                            enter_cbs.push((new_id, cb));
                        }
                    }
                }
                for (id, cb) in leave_cbs {
                    self.run_in_node_scope(id, || cb(false));
                }
                for (id, cb) in enter_cbs {
                    self.run_in_node_scope(id, || cb(true));
                }
                self.cursor_shape = self.resolve_cursor_for_chain(&self.hovered_chain);
                if visual_change {
                    self.needs_redraw = true;
                }
            }
        }

        // Update hovered link & cursor dynamically ONLY when moving within a RichText containing links.
        if let Some(hit_id) = next {
            let needs_link_check = self.node(hit_id).is_some_and(|n| {
                if let NodeContent::RichText(data) = &n.content {
                    data.hovered_link.is_some() || data.rich.has_links()
                } else {
                    false
                }
            });
            if needs_link_check {
                let rect = self.rect_unchecked(hit_id);
                let local_hit_pos = self.world_to_local(hit_id, pos);
                let link_changed = if let Some(n) = self.node_mut(hit_id)
                    && let NodeContent::RichText(data) = &mut n.content
                {
                    let next_link = data.cached.as_ref().and_then(|shaped| {
                        let local = Point::new(
                            local_hit_pos.x - (rect.left() + n.style.padding.left),
                            local_hit_pos.y - (rect.top() + n.style.padding.top),
                        );
                        let idx = shaped.hit_byte_index(
                            &data.rich.text,
                            local,
                            data.style.size * data.style.line_height,
                        );
                        data.rich.link_at_byte(idx).map(str::to_owned)
                    });
                    if data.hovered_link == next_link {
                        false
                    } else {
                        data.hovered_link = next_link;
                        n.dirty.insert(DirtyFlags::PAINT);
                        true
                    }
                } else {
                    false
                };
                if link_changed {
                    self.cursor_shape = self.resolve_cursor_for_chain(&self.hovered_chain);
                    self.needs_redraw = true;
                }
            }
        }

        // Dispatch idle hover-move listeners on hovered nodes (zero alloc when none registered).
        let has_hover_move = self.hovered_chain.iter().any(|&id| {
            self.node(id)
                .and_then(|n| n.rare.as_deref())
                .is_some_and(|r| r.on_hover_move.is_some())
        });
        if has_hover_move {
            let listeners: Vec<(NodeId, crate::scene::PointerRectCallback, iney_math::Rect)> = self
                .hovered_chain
                .iter()
                .filter_map(|&id| {
                    let cb = self.node(id)?.rare.as_deref()?.on_hover_move.clone()?;
                    Some((id, cb, self.rect_unchecked(id)))
                })
                .collect();
            for (id, cb, rect) in listeners {
                self.run_in_node_scope(id, || cb(pos, rect));
            }
        }
    }

    /// Clears hover state, rich-text hovered links, and idle cursor when the pointer leaves the
    /// window without disturbing active pointer capture or drag-and-drop gestures.
    pub fn handle_pointer_leave(&mut self) {
        if self.hovered_chain.is_empty() {
            return;
        }
        let old_chain = std::mem::take(&mut self.hovered_chain);
        let mut visual_change = false;
        let mut leave_cbs = Vec::new();
        for old_id in old_chain {
            if let Some(n) = self.node_mut(old_id) {
                n.interaction.set_hovered(false);
                if n.rare.as_deref().is_some_and(|r| r.hover_bg.is_some()) {
                    n.dirty.insert(DirtyFlags::PAINT);
                    visual_change = true;
                }
                if let NodeContent::RichText(data) = &mut n.content
                    && data.hovered_link.take().is_some()
                {
                    n.dirty.insert(DirtyFlags::PAINT);
                    visual_change = true;
                }
                if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_hover.clone()) {
                    leave_cbs.push((old_id, cb));
                }
            }
        }
        for (id, cb) in leave_cbs {
            self.run_in_node_scope(id, || cb(false));
        }
        if self.drag_capture_node.is_none() && self.active_ui_drag.is_none() {
            self.cursor_shape = CursorShape::Default;
        }
        if visual_change {
            self.needs_redraw = true;
        }
    }

    fn handle_drag_capture_move(&mut self, cap_id: NodeId, pos: Point) -> bool {
        let cap_rect = self.rect_unchecked(cap_id);
        let drag = self.node(cap_id).and_then(|n| {
            n.rare
                .as_deref()
                .and_then(|r| r.on_pointer_move.clone())
                .map(|cb| (cb, cap_rect, n.cursor))
        });
        if let Some((cb, rect, cursor)) = drag {
            self.run_in_node_scope(cap_id, || cb(pos, rect));
            self.cursor_shape = match cursor {
                CursorShape::EwResize
                | CursorShape::NsResize
                | CursorShape::NwseResize
                | CursorShape::NeswResize
                | CursorShape::Text => cursor,
                _ => CursorShape::Grabbing,
            };
            self.needs_redraw = true;
            return true;
        }
        let local_cap_pos = self.world_to_local(cap_id, pos);
        let text_dragged = if let Some(n) = self.node_mut(cap_id) {
            match &mut n.content {
                NodeContent::TextInput(data) => {
                    if !data.editor.is_display_empty()
                        && let Some(shaped) = data.cached.as_ref()
                    {
                        let inner_h = (cap_rect.height() - n.style.padding.vertical_sum()).max(0.0);
                        let y_off = super::super::paint::text_input_y_offset(
                            inner_h,
                            data.editor.multiline,
                            shaped.logical_size.height,
                        );
                        let local = Point::new(
                            local_cap_pos.x - (cap_rect.left() + n.style.padding.left),
                            local_cap_pos.y - (cap_rect.top() + n.style.padding.top + y_off),
                        );
                        let idx = shaped.hit_byte_index(
                            data.editor.text(),
                            local,
                            data.style.size * data.style.line_height,
                        );
                        data.editor.set_caret(idx, true);
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                    true
                }
                NodeContent::Text(data) if data.selectable => {
                    if !data.text.is_empty()
                        && let Some(shaped) = data.cached.as_ref()
                    {
                        let local = Point::new(
                            local_cap_pos.x - (cap_rect.left() + n.style.padding.left),
                            local_cap_pos.y - (cap_rect.top() + n.style.padding.top),
                        );
                        let idx = shaped.hit_byte_index(
                            &data.text,
                            local,
                            data.style.size * data.style.line_height,
                        );
                        data.selection_head = idx;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                    true
                }
                NodeContent::RichText(data) if data.selectable => {
                    if !data.rich.text.is_empty()
                        && let Some(shaped) = data.cached.as_ref()
                    {
                        let local = Point::new(
                            local_cap_pos.x - (cap_rect.left() + n.style.padding.left),
                            local_cap_pos.y - (cap_rect.top() + n.style.padding.top),
                        );
                        let idx = shaped.hit_byte_index(
                            &data.rich.text,
                            local,
                            data.style.size * data.style.line_height,
                        );
                        data.selection_head = idx;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                    true
                }
                _ => false,
            }
        } else {
            false
        };
        if text_dragged {
            self.cursor_shape = CursorShape::Text;
            self.needs_redraw = true;
            return true;
        }
        false
    }

    pub fn handle_scroll(&mut self, delta_x: f32, delta_y: f32) {
        let Some(mut cur) = self.hit_test(self.pointer_pos) else {
            return;
        };
        let dir = if delta_y > 0.5 {
            ScrollDirection::Down
        } else if delta_y < -0.5 {
            ScrollDirection::Up
        } else {
            ScrollDirection::Idle
        };

        let wheel_ev = WheelEvent {
            delta_x,
            delta_y,
            modifiers: self.modifiers,
        };

        loop {
            let wheel_cb = self
                .node(cur)
                .and_then(|n| n.rare.as_deref().and_then(|r| r.on_wheel.clone()));
            if let Some(cb) = wheel_cb
                && self.run_in_node_scope(cur, || cb(wheel_ev))
            {
                self.needs_redraw = true;
                return;
            }

            let cur_rect = self.rect_unchecked(cur);
            let mut handled = false;
            let mut is_virtual_scroll = false;
            let mut scroll_cb = None;
            let mut dist_cb = None;
            let mut dist_val = 0.0_f32;
            let mut scroll_y_val = 0.0_f32;

            if let Some(n) = self.node_mut(cur) {
                let vh = (cur_rect.height() - n.style.padding.vertical_sum()).max(1.0);
                if let NodeContent::VirtualList(vl) = &mut n.content {
                    vl.state.scroll_by(delta_y * 3.0, vh);
                    dist_val = vl.state.distance_from_bottom(vh);
                    scroll_y_val = vl.state.estimated_scroll_y();
                    vl.last_reported_scroll_y = scroll_y_val;
                    dist_cb.clone_from(&vl.on_scroll_bottom_distance);
                    scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                    n.scroll_mut().last_dir = dir;
                    n.dirty = DirtyFlags::ALL;
                    handled = true;
                    is_virtual_scroll = true;
                } else if matches!(
                    n.style.overflow,
                    Overflow::ScrollY | Overflow::ScrollX | Overflow::ScrollBoth
                ) {
                    let overflow = n.style.overflow;
                    scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                    let sc = n.scroll_mut();
                    let max_y = (sc.content_size.height - cur_rect.height()).max(0.0);
                    let max_x = (sc.content_size.width - cur_rect.width()).max(0.0);
                    if matches!(overflow, Overflow::ScrollY | Overflow::ScrollBoth) {
                        sc.offset.y = (sc.offset.y + delta_y * 3.0).clamp(0.0, max_y);
                    }
                    if matches!(overflow, Overflow::ScrollX | Overflow::ScrollBoth) {
                        sc.offset.x = (sc.offset.x + delta_x * 3.0).clamp(0.0, max_x);
                    }
                    scroll_y_val = sc.offset.y;
                    sc.last_dir = dir;
                    n.dirty.insert(DirtyFlags::PAINT);
                    handled = true;
                }
            }

            if handled {
                if is_virtual_scroll {
                    self.layout_dirty = true;
                } else if !self.layout_dirty {
                    // Regular scroll container: child sizes did not change — only reposition this
                    // scrolled subtree instead of running a full-tree layout measure pass!
                    self.position_node(cur, cur_rect.origin, cur_rect.size);
                }
                self.needs_redraw = true;
            }
            if let Some(cb) = dist_cb {
                self.run_in_node_scope(cur, || cb(dist_val));
            }
            if let Some(cb) = scroll_cb {
                self.run_in_node_scope(cur, || cb(dir, scroll_y_val));
            }
            if handled {
                return;
            }
            // Modern Web Guidance `prevent-page-scroll-under-modal-dialog`:
            // contain scroll gestures inside modal dialogs so the background page never scrolls.
            if self
                .node(cur)
                .is_some_and(|n| matches!(n.style.overlay(), OverlayKind::ModalDialog { .. }))
            {
                return;
            }
            match self.node(cur).and_then(|n| n.parent) {
                Some(p) => cur = p,
                None => break,
            }
        }
    }
}
