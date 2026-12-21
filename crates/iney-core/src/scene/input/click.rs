//! Mouse button press/release, overlay light-dismiss, click streaks, text selection, and link clicks.

use std::time::{Duration, Instant};

use iney_math::Point;
use iney_platform::{CursorShape, MouseButton};
use iney_text::word_bounds_at;

use super::super::{DirtyFlags, NodeContent, PointerDownEvent, Scene};
use crate::style::OverlayKind;
use crate::{NodeId, Role};

impl Scene {
    fn find_pointer_event_ancestor(&self, start: NodeId) -> Option<NodeId> {
        let mut cur = Some(start);
        while let Some(id) = cur {
            let n = self.node(id)?;
            if n.rare
                .as_deref()
                .is_some_and(|r| r.on_pointer_down_event.is_some())
            {
                return Some(id);
            }
            if !matches!(n.style.overlay(), OverlayKind::None) {
                break;
            }
            cur = n.parent;
        }
        None
    }

    fn find_clickable_ancestor(&self, start: Option<NodeId>) -> Option<NodeId> {
        let mut cur = start;
        while let Some(id) = cur {
            if let Some(n) = self.node(id) {
                if n.semantics.disabled() {
                    return None;
                }
                if n.has_click() {
                    return Some(id);
                }
                if !matches!(n.style.overlay(), OverlayKind::None) {
                    return None;
                }
                cur = n.parent;
            } else {
                break;
            }
        }
        None
    }

    pub fn handle_pointer_button(&mut self, button: MouseButton, pressed: bool, pos: Point) {
        self.pointer_pos = pos;
        self.keyboard_navigation = false;

        if pressed {
            if self.dismiss_overlays_on_press(pos) {
                return;
            }
            let target = self.hit_test(pos);
            match button {
                MouseButton::Right => self.dispatch_right_click(target, pos),
                MouseButton::Middle => self.dispatch_middle_click(target),
                MouseButton::Left => self.handle_left_press(target, pos),
                _ => {}
            }
        } else if button == MouseButton::Left {
            self.handle_left_release(pos);
        }
    }

    /// Light-dismiss check across the full visible top-layer stack (supports nested menus!).
    ///
    /// - Clicking completely outside all overlays dismisses every light-dismiss overlay and
    ///   returns `true` so the underlying press is consumed.
    /// - Clicking inside a parent overlay dismisses only child overlays stacked above it,
    ///   returning `false` so the click proceeds to the parent overlay's items.
    fn dismiss_overlays_on_press(&mut self, pos: Point) -> bool {
        let overlays = self.visible_overlays();
        if overlays.is_empty() {
            return false;
        }
        let hit_ov_idx = overlays
            .iter()
            .rposition(|&ov| self.hit_test_subtree(ov, pos).is_some());
        match hit_ov_idx {
            None => {
                let mut dismissed_any = false;
                for &ov in overlays.iter().rev() {
                    let Some((light_dismiss, is_modal)) =
                        self.node(ov).map(|n| match n.style.overlay() {
                            OverlayKind::ModalDialog { light_dismiss, .. } => (light_dismiss, true),
                            OverlayKind::Popover { light_dismiss, .. } => (light_dismiss, false),
                            OverlayKind::None => (false, false),
                        })
                    else {
                        continue;
                    };
                    if light_dismiss {
                        self.dismiss_overlay(ov);
                        dismissed_any = true;
                    }
                    if is_modal {
                        break;
                    }
                }
                if dismissed_any {
                    self.needs_redraw = true;
                    return true;
                }
            }
            Some(idx) => {
                for &ov in overlays[idx + 1..].iter().rev() {
                    let light_dismiss = self.node(ov).is_some_and(|n| match n.style.overlay() {
                        OverlayKind::ModalDialog { light_dismiss, .. }
                        | OverlayKind::Popover { light_dismiss, .. } => light_dismiss,
                        OverlayKind::None => false,
                    });
                    if light_dismiss {
                        self.dismiss_overlay(ov);
                        self.needs_redraw = true;
                    }
                }
            }
        }
        false
    }

    fn dispatch_right_click(&mut self, target: Option<NodeId>, pos: Point) {
        if let Some(mut cur) = target {
            loop {
                let cb = self
                    .node(cur)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_right_click.clone()));
                if let Some(cb) = cb {
                    self.run_in_node_scope(cur, || cb(pos));
                    self.needs_redraw = true;
                    return;
                }
                if self
                    .node(cur)
                    .is_some_and(|n| !matches!(n.style.overlay(), OverlayKind::None))
                {
                    break;
                }
                match self.node(cur).and_then(|n| n.parent) {
                    Some(p) => cur = p,
                    None => break,
                }
            }
        }
    }

    fn dispatch_middle_click(&mut self, target: Option<NodeId>) {
        if let Some(mut cur) = target {
            loop {
                let cb = self
                    .node(cur)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_middle_click.clone()));
                if let Some(cb) = cb {
                    self.run_in_node_scope(cur, || cb());
                    self.needs_redraw = true;
                    return;
                }
                if self
                    .node(cur)
                    .is_some_and(|n| !matches!(n.style.overlay(), OverlayKind::None))
                {
                    break;
                }
                match self.node(cur).and_then(|n| n.parent) {
                    Some(p) => cur = p,
                    None => break,
                }
            }
        }
    }

    fn handle_left_press(&mut self, target: Option<NodeId>, pos: Point) {
        self.pressed_node = target;
        let chain = self.ancestor_chain(target);
        for &id in &chain {
            if let Some(n) = self.node_mut(id) {
                n.interaction.set_pressed(true);
            }
        }
        self.pressed_chain = chain;

        let Some(tid) = target else {
            self.set_focus(None, false);
            self.last_click = None;
            self.click_streak = 0;
            self.needs_redraw = true;
            return;
        };

        // Track single / double / triple click streak on the hit target (time <= 400ms & dist <= 8px).
        // Also matches stable ancestor nodes carrying `on_pointer_down_event` so virtualized
        // editors that refresh child line rows on click still receive 2x / 3x click streaks!
        let now = Instant::now();
        let event_ancestor = self.find_pointer_event_ancestor(tid);
        let streak = if self.last_click.is_some_and(|(prev_t, prev_id, prev_pos)| {
            let same_target = prev_id == tid || event_ancestor == Some(prev_id);
            same_target
                && now.duration_since(prev_t) <= Duration::from_millis(400)
                && (pos.x - prev_pos.x).abs() <= 8.0
                && (pos.y - prev_pos.y).abs() <= 8.0
        }) {
            (self.click_streak % 3) + 1
        } else {
            1
        };
        self.click_streak = streak;
        self.last_click = Some((now, tid, pos));

        // Focus nearest focusable ancestor (or the selectable text node itself).
        let is_selectable_text = self.node(tid).is_some_and(|n| {
            matches!(&n.content, NodeContent::Text(d) if d.selectable)
                || matches!(
                    &n.content,
                    NodeContent::RichText(d) if d.selectable || d.on_link.is_some()
                )
        });
        let focus_target = if is_selectable_text {
            Some(tid)
        } else {
            self.find_focusable_ancestor(tid)
        };
        self.set_focus(focus_target, false);

        // Fire `on_double_click` on nearest ancestor when double-clicked (e.g. split handle reset).
        if streak == 2 {
            let mut dcur = Some(tid);
            while let Some(did) = dcur {
                if let Some(cb) = self
                    .node(did)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_double_click.clone()))
                {
                    self.run_in_node_scope(did, || cb());
                    self.last_click = None;
                    self.click_streak = 0;
                    self.needs_redraw = true;
                    return;
                }
                if self
                    .node(did)
                    .is_some_and(|n| !matches!(n.style.overlay(), OverlayKind::None))
                {
                    break;
                }
                dcur = self.node(did).and_then(|n| n.parent);
            }
        }

        // Click inside a TextInput places the caret & starts drag-select; double-click selects all.
        if let Some(fid) = focus_target
            && self
                .node(fid)
                .is_some_and(|n| matches!(n.content, NodeContent::TextInput(_)))
        {
            self.handle_text_input_press(fid, pos, streak);
        } else if is_selectable_text {
            self.handle_selectable_text_press(tid, pos, streak);
        }

        // Invoke nearest `on_pointer_down` / `on_pointer_move` capture handler OR arm
        // internal UI Drag & Drop (`draggable`), stopping at interactive buttons/inputs.
        if self.drag_capture_node.is_none() {
            self.dispatch_pointer_down_bubble(tid, pos, now, streak);
        }
        self.needs_redraw = true;
    }

    fn handle_text_input_press(&mut self, fid: NodeId, pos: Point, streak: u8) {
        let frect = self.rect_unchecked(fid);
        let local_fpos = self.world_to_local(fid, pos);
        if streak >= 2 {
            if let Some(n) = self.node_mut(fid)
                && let NodeContent::TextInput(data) = &mut n.content
            {
                data.editor.select_all();
                n.dirty.insert(DirtyFlags::PAINT);
            }
            self.last_click = None;
            self.click_streak = 0;
        } else {
            if let Some(n) = self.node_mut(fid)
                && let NodeContent::TextInput(data) = &mut n.content
            {
                let idx = if !data.editor.display_text().is_empty()
                    && let Some(shaped) = data.cached.as_ref()
                {
                    let inner_h = (frect.height() - n.style.padding.vertical_sum()).max(0.0);
                    let y_off = super::super::paint::text_input_y_offset(
                        inner_h,
                        data.editor.multiline,
                        shaped.logical_size.height,
                    );
                    let local = Point::new(
                        local_fpos.x - (frect.left() + n.style.padding.left),
                        local_fpos.y - (frect.top() + n.style.padding.top + y_off),
                    );
                    shaped.hit_byte_index(
                        data.editor.text(),
                        local,
                        data.style.size * data.style.line_height,
                    )
                } else {
                    0
                };
                data.editor.set_caret(idx, false);
                n.dirty.insert(DirtyFlags::PAINT);
            }
            self.drag_capture_node = Some(fid);
            self.cursor_shape = CursorShape::Text;
        }
    }

    fn handle_selectable_text_press(&mut self, tid: NodeId, pos: Point, streak: u8) {
        let trect = self.rect_unchecked(tid);
        let local_tpos = self.world_to_local(tid, pos);
        let mut capture = false;
        let mut reset_streak = false;
        let mut text_cursor = false;
        if let Some(n) = self.node_mut(tid) {
            match &mut n.content {
                NodeContent::Text(data) if data.selectable => {
                    let idx = data.cached.as_ref().map_or(0, |shaped| {
                        let local = Point::new(
                            local_tpos.x - (trect.left() + n.style.padding.left),
                            local_tpos.y - (trect.top() + n.style.padding.top),
                        );
                        shaped.hit_byte_index(
                            &data.text,
                            local,
                            data.style.size * data.style.line_height,
                        )
                    });
                    match streak {
                        2 => {
                            let (a, b) = word_bounds_at(&data.text, idx);
                            data.selection_anchor = a;
                            data.selection_head = b;
                        }
                        3 => {
                            data.selection_anchor = 0;
                            data.selection_head = data.text.len();
                            reset_streak = true;
                        }
                        _ => {
                            data.selection_anchor = idx;
                            data.selection_head = idx;
                            capture = true;
                        }
                    }
                    n.dirty.insert(DirtyFlags::PAINT);
                    text_cursor = true;
                }
                NodeContent::RichText(data) => {
                    let idx = data.cached.as_ref().map_or(0, |shaped| {
                        let local = Point::new(
                            local_tpos.x - (trect.left() + n.style.padding.left),
                            local_tpos.y - (trect.top() + n.style.padding.top),
                        );
                        shaped.hit_byte_index(
                            &data.rich.text,
                            local,
                            data.style.size * data.style.line_height,
                        )
                    });
                    if data.selectable {
                        match streak {
                            2 => {
                                let (a, b) = word_bounds_at(&data.rich.text, idx);
                                data.selection_anchor = a;
                                data.selection_head = b;
                            }
                            3 => {
                                data.selection_anchor = 0;
                                data.selection_head = data.rich.text.len();
                                reset_streak = true;
                            }
                            _ => {
                                data.selection_anchor = idx;
                                data.selection_head = idx;
                                capture = true;
                            }
                        }
                    } else {
                        capture = true;
                    }
                    n.dirty.insert(DirtyFlags::PAINT);
                }
                _ => {}
            }
        }
        if capture {
            self.drag_capture_node = Some(tid);
        }
        if reset_streak {
            self.last_click = None;
            self.click_streak = 0;
        }
        if text_cursor {
            self.cursor_shape = CursorShape::Text;
        }
    }

    fn dispatch_pointer_down_bubble(
        &mut self,
        start: NodeId,
        pos: Point,
        now: Instant,
        streak: u8,
    ) {
        let mut cur = start;
        loop {
            let rect = self.rect_unchecked(cur);
            let action = self.node(cur).map(|n| {
                let interactive = n.has_click()
                    || matches!(
                        n.semantics.role,
                        Role::Button
                            | Role::TextInput
                            | Role::Checkbox
                            | Role::Switch
                            | Role::Slider
                            | Role::Tab
                            | Role::MenuItem
                    );
                let (on_down, on_down_mods, on_down_event, has_drag, drag_fn) = n
                    .rare
                    .as_deref()
                    .map_or((None, None, None, false, None), |r| {
                        (
                            r.on_pointer_down.clone(),
                            r.on_pointer_down_mods.clone(),
                            r.on_pointer_down_event.clone(),
                            r.on_pointer_move.is_some(),
                            r.drag_payload.clone(),
                        )
                    });
                (
                    n.semantics.disabled(),
                    interactive,
                    on_down,
                    on_down_mods,
                    on_down_event,
                    has_drag,
                    drag_fn,
                    n.cursor,
                    n.parent,
                )
            });
            let Some((
                disabled,
                interactive,
                on_down,
                on_down_mods,
                on_down_event,
                has_drag,
                drag_fn,
                cursor,
                parent,
            )) = action
            else {
                break;
            };
            if disabled {
                break;
            }
            if has_drag {
                self.drag_capture_node = Some(cur);
                self.cursor_shape = match cursor {
                    CursorShape::EwResize
                    | CursorShape::NsResize
                    | CursorShape::NwseResize
                    | CursorShape::NeswResize
                    | CursorShape::Text => cursor,
                    _ => CursorShape::Grabbing,
                };
            }
            if let Some(cb) = on_down_event {
                self.last_click = Some((now, cur, pos));
                let ev = PointerDownEvent {
                    pos,
                    rect,
                    modifiers: self.modifiers,
                    click_count: streak,
                };
                self.run_in_node_scope(cur, || cb(ev));
                if let Some(cb2) = on_down_mods {
                    self.run_in_node_scope(cur, || cb2(pos, rect, self.modifiers));
                }
                if let Some(cb3) = on_down {
                    self.run_in_node_scope(cur, || cb3(pos, rect));
                }
                break;
            }
            if let Some(cb) = on_down_mods {
                self.run_in_node_scope(cur, || cb(pos, rect, self.modifiers));
                if let Some(cb2) = on_down {
                    self.run_in_node_scope(cur, || cb2(pos, rect));
                }
                break;
            }
            if let Some(cb) = on_down {
                self.run_in_node_scope(cur, || cb(pos, rect));
                break;
            }
            if has_drag {
                break;
            }
            if let Some(payload_fn) = drag_fn {
                let payload = self.run_in_node_scope(cur, || payload_fn());
                self.pending_ui_drag = Some((cur, pos, payload));
                break;
            }
            if interactive
                || self
                    .node(cur)
                    .is_some_and(|n| !matches!(n.style.overlay(), OverlayKind::None))
            {
                break;
            }
            match parent {
                Some(p) => cur = p,
                None => break,
            }
        }
    }

    fn handle_left_release(&mut self, pos: Point) {
        self.pending_ui_drag = None;
        if let Some(drag) = self.active_ui_drag.take() {
            let target = drag.hovered_target;
            self.set_drop_hover_target(target, None, false);
            let pressed_ids = std::mem::take(&mut self.pressed_chain);
            for id in pressed_ids {
                if let Some(n) = self.node_mut(id) {
                    n.interaction.set_pressed(false);
                }
            }
            self.pressed_node = None;
            if let Some(tid) = target {
                let trect = self.rect_unchecked(tid);
                if let Some(cb) = self
                    .node(tid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_drop.clone()))
                {
                    self.run_in_node_scope(tid, || cb(&drag.payload, pos, trect));
                }
            }
            let cur_chain = self.ancestor_chain(self.hit_test(pos));
            self.cursor_shape = self.resolve_cursor_for_chain(&cur_chain);
            self.needs_redraw = true;
            return;
        }

        let captured = self.drag_capture_node.take();
        let was_dragging = captured.is_some();
        let pressed_ids = std::mem::take(&mut self.pressed_chain);
        for id in pressed_ids {
            if let Some(n) = self.node_mut(id) {
                n.interaction.set_pressed(false);
            }
        }

        // Click-without-drag inside RichText toggles spoilers or activates links!
        if let Some(cap_id) = captured {
            let cap_rect = self.rect_unchecked(cap_id);
            let local_cap_pos = self.world_to_local(cap_id, pos);
            let rich_click = if let Some(n) = self.node_mut(cap_id)
                && let NodeContent::RichText(data) = &mut n.content
                && data.selection_range().is_none()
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
                if let Some(spoiler_id) = data.rich.spoiler_at_byte(idx) {
                    if let Some(pos_idx) = data
                        .revealed_spoilers
                        .iter()
                        .position(|&id| id == spoiler_id)
                    {
                        data.revealed_spoilers.remove(pos_idx);
                    } else {
                        data.revealed_spoilers.push(spoiler_id);
                    }
                    n.dirty.insert(DirtyFlags::PAINT);
                    None
                } else if let Some(url) = data.rich.link_at_byte(idx) {
                    data.on_link.clone().map(|cb| (cb, url.to_owned()))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((cb, url)) = rich_click {
                self.run_in_node_scope(cap_id, || cb(&url));
            }
        }

        if let Some(prev) = self.pressed_node.take()
            && !was_dragging
        {
            let release_hit = self.hit_test(pos);
            let press_btn = self.find_clickable_ancestor(Some(prev));
            let release_btn = self.find_clickable_ancestor(release_hit);
            if let Some(btn_id) = release_btn
                && press_btn == Some(btn_id)
                && let Some(cb) = self
                    .node(btn_id)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_click.clone()))
            {
                self.run_in_node_scope(btn_id, || cb());
            }
        }
        let cur_chain = self.ancestor_chain(self.hit_test(pos));
        self.cursor_shape = self.resolve_cursor_for_chain(&cur_chain);
        self.needs_redraw = true;
    }
}
