//! Hit-testing, pointer/scroll/keyboard/IME routing, top-layer modal trapping, and focus management.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use iney_math::Point;
use iney_platform::{CursorShape, ImeEvent, Key, Modifiers, MouseButton, TouchPhase};
use iney_text::word_bounds_at;

use super::paint::effective_node_transform;
use super::{ActiveTouch, ActiveUiDrag, DirtyFlags, KeyContext, KeyEvent, NodeContent, Scene};
use crate::style::{Overflow, OverlayKind, ScrollDirection};
use crate::{NodeId, Role};

impl Scene {
    /// Returns the topmost open modal dialog (if any) — when present, the base tree is `inert`.
    pub fn active_modal(&self) -> Option<NodeId> {
        let root = self.root?;
        let mut found = None;
        self.find_overlays(root, &mut |id, overlay| {
            if matches!(overlay, OverlayKind::ModalDialog { .. }) {
                found = Some(id);
            }
        });
        found
    }

    /// Returns all currently visible top-layer overlays in paint order.
    fn visible_overlays(&self) -> Vec<NodeId> {
        let Some(root) = self.root else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.find_overlays(root, &mut |id, _| out.push(id));
        out
    }

    fn find_overlays(&self, id: NodeId, cb: &mut impl FnMut(NodeId, OverlayKind)) {
        let Some(n) = self.node(id) else { return };
        if !n.is_displayed() {
            return;
        }
        let ov = n.style.overlay();
        if !matches!(ov, OverlayKind::None) {
            cb(id, ov);
        }
        for &cid in &n.children {
            self.find_overlays(cid, cb);
        }
    }

    /// Hit-tests `point` respecting top-layer overlays, modal `inert` trapping, and `hit_slop`.
    pub fn hit_test(&self, point: Point) -> Option<NodeId> {
        let overlays = self.visible_overlays();
        for &ov in overlays.iter().rev() {
            if let Some(hit) = self.hit_test_subtree(ov, point) {
                return Some(hit);
            }
            if let Some(n) = self.node(ov)
                && matches!(n.style.overlay(), OverlayKind::ModalDialog { .. })
            {
                // Underlying tree is inert behind modal scrim!
                return None;
            }
        }
        let root = self.root?;
        self.hit_test_subtree(root, point)
    }

    /// Returns `true` if `candidate` equals `ancestor` or descends from it.
    pub(super) fn is_descendant_or_eq(&self, mut candidate: NodeId, ancestor: NodeId) -> bool {
        loop {
            if candidate == ancestor {
                return true;
            }
            let Some(parent) = self.node(candidate).and_then(|n| n.parent) else {
                return false;
            };
            candidate = parent;
        }
    }

    /// Returns `true` iff `id` and every ancestor up to root is alive, visible, non-inert,
    /// non-transparent, and not blocked behind an active top-layer modal dialog.
    pub(super) fn is_node_interactive_in_tree(&self, id: NodeId) -> bool {
        if let Some(modal) = self.active_modal()
            && !self.is_descendant_or_eq(id, modal)
        {
            return false;
        }
        let mut cur = Some(id);
        while let Some(cid) = cur {
            let Some(n) = self.node(cid) else {
                return false;
            };
            if !n.is_displayed() || n.semantics.inert() || n.style.opacity <= 0.005 {
                return false;
            }
            cur = n.parent;
        }
        true
    }

    /// Maps a viewport/world point into the untransformed layout coordinate space of `id`.
    fn world_to_local(&self, id: NodeId, mut point: Point) -> Point {
        let mut chain = self.ancestor_chain(Some(id));
        chain.reverse();
        for cid in chain {
            if let Some(n) = self.node(cid) {
                let eff = effective_node_transform(self.rect_unchecked(cid), n.style.transform());
                if !eff.is_identity()
                    && let Some(inv) = eff.inverse()
                {
                    point = inv.transform_point(point);
                }
            }
        }
        point
    }

    fn hit_test_subtree(&self, id: NodeId, point: Point) -> Option<NodeId> {
        let n = self.node(id)?;
        if !n.is_displayed() || n.semantics.inert() || n.style.opacity <= 0.005 {
            return None;
        }
        let rect = self.rect_unchecked(id);
        let eff = effective_node_transform(rect, n.style.transform());
        let local_point = if eff.is_identity() {
            point
        } else {
            eff.inverse()?.transform_point(point)
        };
        let hit_rect = rect.outset(n.style.hit_slop());
        if n.style.overflow != Overflow::Visible && !hit_rect.contains(local_point) {
            return None;
        }

        if let NodeContent::VirtualList(vl) = &n.content {
            let mut ids: Vec<NodeId> = vl.visible_slots.values().copied().collect();
            ids.reverse();
            for cid in ids {
                if let Some(hit) = self.hit_test_subtree(cid, local_point) {
                    return Some(hit);
                }
            }
        } else {
            for &cid in n.children.iter().rev() {
                if let Some(c) = self.node(cid)
                    && matches!(c.style.overlay(), OverlayKind::None)
                    && let Some(hit) = self.hit_test_subtree(cid, local_point)
                {
                    return Some(hit);
                }
            }
        }

        if hit_rect.contains(local_point) {
            Some(id)
        } else {
            None
        }
    }

    fn ancestor_chain(&self, start: Option<NodeId>) -> Vec<NodeId> {
        let mut chain = Vec::new();
        let mut cur = start;
        while let Some(id) = cur {
            chain.push(id);
            cur = self.node(id).and_then(|n| n.parent);
        }
        chain
    }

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
            cur = n.parent;
        }
        None
    }

    fn resolve_cursor_for_chain(&self, chain: &[NodeId]) -> CursorShape {
        for &id in chain {
            let Some(n) = self.node(id) else { continue };
            if n.semantics.disabled() {
                return CursorShape::NotAllowed;
            }
            if n.cursor != CursorShape::Default {
                return n.cursor;
            }
            match &n.content {
                NodeContent::TextInput(_) => return CursorShape::Text,
                NodeContent::Text(data) if data.selectable => return CursorShape::Text,
                NodeContent::RichText(data) => {
                    if let Some(shaped) = data.cached.as_ref() {
                        let rect = self.rect_unchecked(id);
                        let local_pt = self.world_to_local(id, self.pointer_pos);
                        let local = Point::new(
                            local_pt.x - (rect.left() + n.style.padding.left),
                            local_pt.y - (rect.top() + n.style.padding.top),
                        );
                        let idx = shaped.hit_byte_index(
                            &data.rich.text,
                            local,
                            data.style.size * data.style.line_height,
                        );
                        let over_unrevealed_spoiler = data
                            .rich
                            .spoiler_at_byte(idx)
                            .is_some_and(|sid| !data.revealed_spoilers.contains(&sid));
                        if over_unrevealed_spoiler || data.rich.link_at_byte(idx).is_some() {
                            return CursorShape::Pointer;
                        }
                    }
                    if data.selectable {
                        return CursorShape::Text;
                    }
                }
                _ => {}
            }
            if n.has_click()
                || n.has_pointer_move()
                || matches!(
                    n.semantics.role,
                    Role::Button
                        | Role::Link
                        | Role::Checkbox
                        | Role::Switch
                        | Role::Slider
                        | Role::Tab
                        | Role::MenuItem
                )
            {
                return CursorShape::Pointer;
            }
            if n.rare.as_deref().is_some_and(|r| r.drag_payload.is_some()) {
                return CursorShape::Grab;
            }
        }
        CursorShape::Default
    }

    fn find_drop_target_for_kind(
        &self,
        start: Option<NodeId>,
        kind: &str,
        source: NodeId,
    ) -> Option<NodeId> {
        let mut cur = start;
        while let Some(id) = cur {
            if let Some(n) = self.node(id) {
                if id != source
                    && !n.semantics.disabled()
                    && let Some(r) = n.rare.as_deref()
                    && r.on_drop.is_some()
                {
                    let matches = r
                        .drop_accepts
                        .as_deref()
                        .is_none_or(|a| a.is_empty() || a == "*" || a == kind);
                    if matches {
                        return Some(id);
                    }
                }
                cur = n.parent;
            } else {
                break;
            }
        }
        None
    }

    fn find_file_drop_target(&self, start: Option<NodeId>) -> Option<NodeId> {
        let mut cur = start;
        while let Some(id) = cur {
            if let Some(n) = self.node(id) {
                if !n.semantics.disabled()
                    && n.rare.as_deref().is_some_and(|r| r.on_file_drop.is_some())
                {
                    return Some(id);
                }
                cur = n.parent;
            } else {
                break;
            }
        }
        None
    }

    fn set_drop_hover_target(&mut self, prev: Option<NodeId>, next: Option<NodeId>, is_file: bool) {
        if prev == next {
            return;
        }
        let leave_cb = prev.and_then(|id| {
            let n = self.node_mut(id)?;
            n.interaction.set_drop_hovered(false);
            n.dirty.insert(DirtyFlags::PAINT);
            n.rare.as_deref().and_then(|r| {
                if is_file {
                    r.on_file_drag_over.clone()
                } else {
                    r.on_drop_hover.clone()
                }
            })
        });
        let enter_cb = next.and_then(|id| {
            let n = self.node_mut(id)?;
            n.interaction.set_drop_hovered(true);
            n.dirty.insert(DirtyFlags::PAINT);
            n.rare.as_deref().and_then(|r| {
                if is_file {
                    r.on_file_drag_over.clone()
                } else {
                    r.on_drop_hover.clone()
                }
            })
        });
        if let Some(cb) = leave_cb {
            cb(false);
        }
        if let Some(cb) = enter_cb {
            cb(true);
        }
        self.needs_redraw = true;
    }

    /// Cancels an in-flight internal UI drag-and-drop operation cleanly.
    pub fn cancel_ui_drag(&mut self) {
        self.pending_ui_drag = None;
        if let Some(drag) = self.active_ui_drag.take() {
            self.set_drop_hover_target(drag.hovered_target, None, false);
            let chain = self.ancestor_chain(self.hit_test(self.pointer_pos));
            self.cursor_shape = self.resolve_cursor_for_chain(&chain);
            self.needs_redraw = true;
        }
    }

    /// Routes OS external file drag movement (e.g. Wayland `wl_data_device::enter` / `motion`).
    pub fn handle_file_drag_move(&mut self, pos: Point) {
        self.pointer_pos = pos;
        let hit = self.hit_test(pos);
        let next = self.find_file_drop_target(hit);
        let prev = self.active_file_drag_target;
        self.active_file_drag_target = next;
        self.set_drop_hover_target(prev, next, true);
    }

    /// Clears OS external file drag hover when the pointer leaves the window (`wl_data_device::leave`).
    pub fn handle_file_drag_leave(&mut self) {
        let prev = self.active_file_drag_target.take();
        self.set_drop_hover_target(prev, None, true);
    }

    /// Routes dropped OS file paths (`wl_data_device::drop`) to the matching drop zone under `pos`.
    pub fn handle_file_drop(&mut self, pos: Point, paths: &[PathBuf]) {
        self.pointer_pos = pos;
        let hit = self.hit_test(pos);
        let target = self
            .find_file_drop_target(hit)
            .or(self.active_file_drag_target);
        let prev = self.active_file_drag_target.take();
        self.set_drop_hover_target(prev, None, true);
        if paths.is_empty() {
            return;
        }
        if let Some(tid) = target
            && let Some(cb) = self
                .node(tid)
                .and_then(|n| n.rare.as_deref().and_then(|r| r.on_file_drop.clone()))
        {
            self.run_in_node_scope(tid, || cb(paths, pos));
            self.needs_redraw = true;
        }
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
                cur = n.parent;
            } else {
                break;
            }
        }
        None
    }

    pub fn handle_pointer_move(&mut self, pos: Point) {
        self.pointer_pos = pos;

        // Promote a pending UI drag once the pointer moves past the 5px click threshold.
        if let Some((source, start_pos, _)) = &self.pending_ui_drag {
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
            } else {
                let _ = source;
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
                return;
            }
            let local_cap_pos = self.world_to_local(cap_id, pos);
            let text_dragged = if let Some(n) = self.node_mut(cap_id) {
                match &mut n.content {
                    NodeContent::TextInput(data) => {
                        if !data.editor.display_text().is_empty()
                            && let Some(shaped) = data.cached.as_ref()
                        {
                            let local = Point::new(
                                local_cap_pos.x - (cap_rect.left() + n.style.padding.left),
                                local_cap_pos.y - (cap_rect.top() + n.style.padding.top),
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
                return;
            }
            self.drag_capture_node = None;
        }

        let next = self.hit_test(pos);
        let next_chain = self.ancestor_chain(next);

        if next_chain != self.hovered_chain {
            let old_chain = std::mem::replace(&mut self.hovered_chain, next_chain);
            let mut leave_cbs = Vec::new();
            for &old_id in &old_chain {
                if !self.hovered_chain.contains(&old_id)
                    && let Some(n) = self.node_mut(old_id)
                {
                    n.interaction.set_hovered(false);
                    if let NodeContent::RichText(data) = &mut n.content
                        && data.hovered_link.take().is_some()
                    {
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                    if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_hover.clone()) {
                        leave_cbs.push(cb);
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
                    if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_hover.clone()) {
                        enter_cbs.push(cb);
                    }
                }
            }
            for cb in leave_cbs {
                cb(false);
            }
            for cb in enter_cbs {
                cb(true);
            }
            self.cursor_shape = self.resolve_cursor_for_chain(&self.hovered_chain);
            self.needs_redraw = true;
        }

        // Update hovered link & cursor dynamically while moving within a RichText paragraph.
        if let Some(hit_id) = next {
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
            let resolved = self.resolve_cursor_for_chain(&self.hovered_chain);
            if link_changed || resolved != self.cursor_shape {
                self.cursor_shape = resolved;
                self.needs_redraw = true;
            }
        }
    }

    pub fn handle_pointer_button(&mut self, button: MouseButton, pressed: bool, pos: Point) {
        self.pointer_pos = pos;
        self.keyboard_navigation = false;

        if pressed {
            // Light-dismiss check across the full visible top-layer stack (supports nested menus!):
            // - Clicking completely outside all overlays dismisses every light-dismiss overlay.
            // - Clicking inside a parent overlay dismisses only child overlays stacked above it,
            //   allowing the click to proceed to the parent overlay's menu items.
            let overlays = self.visible_overlays();
            if !overlays.is_empty() {
                let hit_ov_idx = overlays
                    .iter()
                    .rposition(|&ov| self.hit_test_subtree(ov, pos).is_some());
                match hit_ov_idx {
                    None => {
                        let mut dismissed_any = false;
                        for &ov in overlays.iter().rev() {
                            if let Some(n) = self.node(ov) {
                                let (light_dismiss, is_modal) = match n.style.overlay() {
                                    OverlayKind::ModalDialog { light_dismiss, .. } => {
                                        (light_dismiss, true)
                                    }
                                    OverlayKind::Popover { light_dismiss, .. } => {
                                        (light_dismiss, false)
                                    }
                                    OverlayKind::None => (false, false),
                                };
                                if light_dismiss {
                                    let cb = n.rare.as_deref().and_then(|r| r.on_dismiss.clone());
                                    if let Some(cb) = cb {
                                        self.run_in_node_scope(ov, || cb());
                                    } else if let Some(nm) = self.node_mut(ov) {
                                        nm.set_visible(false);
                                    }
                                    dismissed_any = true;
                                }
                                if is_modal {
                                    break;
                                }
                            }
                        }
                        if dismissed_any {
                            self.needs_redraw = true;
                            return;
                        }
                    }
                    Some(idx) => {
                        for &ov in overlays[idx + 1..].iter().rev() {
                            if let Some(n) = self.node(ov) {
                                let light_dismiss = match n.style.overlay() {
                                    OverlayKind::ModalDialog { light_dismiss, .. }
                                    | OverlayKind::Popover { light_dismiss, .. } => light_dismiss,
                                    OverlayKind::None => false,
                                };
                                if light_dismiss {
                                    let cb = n.rare.as_deref().and_then(|r| r.on_dismiss.clone());
                                    if let Some(cb) = cb {
                                        self.run_in_node_scope(ov, || cb());
                                    } else if let Some(nm) = self.node_mut(ov) {
                                        nm.set_visible(false);
                                    }
                                    self.needs_redraw = true;
                                }
                            }
                        }
                    }
                }
            }

            let target = self.hit_test(pos);
            if button == MouseButton::Right {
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
                        match self.node(cur).and_then(|n| n.parent) {
                            Some(p) => cur = p,
                            None => break,
                        }
                    }
                }
                return;
            }

            if button == MouseButton::Middle {
                if let Some(mut cur) = target {
                    loop {
                        let cb = self.node(cur).and_then(|n| {
                            n.rare.as_deref().and_then(|r| r.on_middle_click.clone())
                        });
                        if let Some(cb) = cb {
                            self.run_in_node_scope(cur, || cb());
                            self.needs_redraw = true;
                            return;
                        }
                        match self.node(cur).and_then(|n| n.parent) {
                            Some(p) => cur = p,
                            None => break,
                        }
                    }
                }
                return;
            }

            if button == MouseButton::Left {
                self.pressed_node = target;
                let chain = self.ancestor_chain(target);
                for &id in &chain {
                    if let Some(n) = self.node_mut(id) {
                        n.interaction.set_pressed(true);
                    }
                }
                self.pressed_chain = chain;

                if let Some(tid) = target {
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
                            if let Some(cb) = self.node(did).and_then(|n| {
                                n.rare.as_deref().and_then(|r| r.on_double_click.clone())
                            }) {
                                self.run_in_node_scope(did, || cb());
                                self.last_click = None;
                                self.click_streak = 0;
                                self.needs_redraw = true;
                                return;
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
                                    let local = Point::new(
                                        local_fpos.x - (frect.left() + n.style.padding.left),
                                        local_fpos.y - (frect.top() + n.style.padding.top),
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
                    } else if is_selectable_text {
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

                    // Invoke nearest `on_pointer_down` / `on_pointer_move` capture handler OR arm
                    // internal UI Drag & Drop (`draggable`), stopping at interactive buttons/inputs.
                    if self.drag_capture_node.is_none() {
                        let mut cur = tid;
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
                                let ev = super::PointerDownEvent {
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
                                self.pending_ui_drag = Some((cur, pos, payload_fn()));
                                break;
                            }
                            if interactive {
                                break;
                            }
                            match parent {
                                Some(p) => cur = p,
                                None => break,
                            }
                        }
                    }
                } else {
                    self.set_focus(None, false);
                    self.last_click = None;
                    self.click_streak = 0;
                }
                self.needs_redraw = true;
            }
        } else if button == MouseButton::Left {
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

        loop {
            let cur_rect = self.rect_unchecked(cur);
            let mut handled = false;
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
                    dist_cb.clone_from(&vl.on_scroll_bottom_distance);
                    scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                    n.scroll_mut().last_dir = dir;
                    n.dirty = DirtyFlags::ALL;
                    handled = true;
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
                    n.dirty = DirtyFlags::ALL;
                    handled = true;
                }
            }

            if let Some(cb) = dist_cb {
                cb(dist_val);
            }
            if let Some(cb) = scroll_cb {
                cb(dir, scroll_y_val);
            }
            if handled {
                self.layout_dirty = true;
                self.needs_redraw = true;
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

    pub fn handle_key(
        &mut self,
        key: Key,
        pressed: bool,
        modifiers: Modifiers,
        text: Option<&str>,
        clipboard_in: Option<String>,
    ) {
        self.modifiers = modifiers;
        if !pressed {
            return;
        }
        self.needs_redraw = true;

        // Escape cancels an active UI drag or dismisses topmost visible light-dismiss overlay.
        if key == Key::Escape {
            if self.active_ui_drag.is_some() {
                self.cancel_ui_drag();
                return;
            }
            let overlays = self.visible_overlays();
            if let Some(&top_ov) = overlays.last() {
                let cb = self
                    .node(top_ov)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_dismiss.clone()));
                if let Some(cb) = cb {
                    self.run_in_node_scope(top_ov, || cb());
                } else if let Some(n) = self.node_mut(top_ov) {
                    n.set_visible(false);
                }
                return;
            }
        }

        // Validate current focus target (if any).
        let focused = if let Some(fid) = self.focused_node {
            if self.is_node_interactive_in_tree(fid) {
                Some(fid)
            } else {
                self.set_focus(None, false);
                None
            }
        } else {
            None
        };

        let key_event = KeyEvent {
            key,
            modifiers,
            text,
            clipboard_in: clipboard_in.as_deref(),
        };

        if let Some(fid) = focused {
            let is_text_input = self
                .node(fid)
                .is_some_and(|n| matches!(n.content, NodeContent::TextInput(_)));

            // 1. Dispatch `on_key_event` then `on_key` to focused node first (allows custom editors
            //    to handle Tab/Shift+Tab, UTF-8 text, and Ctrl+C/X/V cleanly!).
            if is_text_input {
                if let Some(on_ke) = self
                    .node(fid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key_event.clone()))
                {
                    let mut kctx = KeyContext::default();
                    let handled = self.run_in_node_scope(fid, || on_ke(&key_event, &mut kctx));
                    if let Some(clip) = kctx.take_clipboard() {
                        self.pending_clipboard_write = Some(clip);
                    }
                    if handled {
                        return;
                    }
                }
                if let Some(on_key) = self
                    .node(fid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key.clone()))
                    && self.run_in_node_scope(fid, || on_key(key, modifiers))
                {
                    return;
                }
            } else {
                let modal_root = self.active_modal();
                for cid in self.ancestor_chain(Some(fid)) {
                    if let Some(on_ke) = self
                        .node(cid)
                        .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key_event.clone()))
                    {
                        let mut kctx = KeyContext::default();
                        let handled = self.run_in_node_scope(cid, || on_ke(&key_event, &mut kctx));
                        if let Some(clip) = kctx.take_clipboard() {
                            self.pending_clipboard_write = Some(clip);
                        }
                        if handled {
                            return;
                        }
                    }
                    if let Some(on_key) = self
                        .node(cid)
                        .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key.clone()))
                        && self.run_in_node_scope(cid, || on_key(key, modifiers))
                    {
                        return;
                    }
                    if modal_root == Some(cid) {
                        break;
                    }
                }
            }

            // 2. Tab / Shift+Tab sequential keyboard navigation (only if focused widget did not consume Tab!).
            if key == Key::Tab {
                self.keyboard_navigation = true;
                self.move_focus_tab(modifiers.shift);
                return;
            }

            // 3. Handle Ctrl+C / Ctrl+A on focused selectable read-only Text or RichText nodes.
            if modifiers.ctrl && matches!(key, Key::Character('c' | 'C' | 'a' | 'A')) {
                let mut handled_selectable = false;
                let mut copy_out: Option<String> = None;
                if let Some(n) = self.node_mut(fid) {
                    match &mut n.content {
                        NodeContent::Text(data) if data.selectable => {
                            handled_selectable = true;
                            match key {
                                Key::Character('a' | 'A') => {
                                    data.selection_anchor = 0;
                                    data.selection_head = data.text.len();
                                    n.dirty.insert(DirtyFlags::PAINT);
                                }
                                Key::Character('c' | 'C') => {
                                    if let Some((lo, hi)) = data.selection_range()
                                        && let Some(slice) = data.text.get(lo..hi)
                                    {
                                        copy_out = Some(slice.to_owned());
                                    }
                                }
                                _ => {}
                            }
                        }
                        NodeContent::RichText(data) if data.selectable => {
                            handled_selectable = true;
                            match key {
                                Key::Character('a' | 'A') => {
                                    data.selection_anchor = 0;
                                    data.selection_head = data.rich.text.len();
                                    n.dirty.insert(DirtyFlags::PAINT);
                                }
                                Key::Character('c' | 'C') => {
                                    if let Some((lo, hi)) = data.selection_range() {
                                        copy_out = Some(data.rich.copy_range(
                                            lo,
                                            hi,
                                            &data.revealed_spoilers,
                                        ));
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(clip) = copy_out {
                    self.pending_clipboard_write = Some(clip);
                }
                if handled_selectable {
                    return;
                }
            }

            // 4. Handle built-in TextInput editing shortcuts + text insertion.
            if is_text_input {
                let is_builtin_text_shortcut = matches!(
                    key,
                    Key::Character(
                        'a' | 'A' | 'c' | 'C' | 'x' | 'X' | 'v' | 'V' | 'z' | 'Z' | 'y' | 'Y'
                    ) | Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::Backspace
                        | Key::Delete
                        | Key::Home
                        | Key::End
                );
                let is_unclaimed_global_combo = (modifiers.ctrl && !is_builtin_text_shortcut)
                    || modifiers.alt
                    || modifiers.super_key
                    || matches!(key, Key::F(_) | Key::Escape);
                if is_unclaimed_global_combo {
                    let _ = self.dispatch_shortcut(Some(fid), key, modifiers);
                    return;
                }

                let mut changed_text: Option<String> = None;
                let mut submitted_text: Option<String> = None;
                let mut copy_out: Option<String> = None;

                if let Some(n) = self.node_mut(fid)
                    && let NodeContent::TextInput(data) = &mut n.content
                {
                    let mut mutated = false;
                    match key {
                        // IME-safe Enter-to-submit (Modern Web Guidance `ime-safe-enter-submit`):
                        // never submit while an IME composition string is active.
                        Key::Enter if !modifiers.shift && !data.editor.multiline => {
                            if !data.editor.is_composing() {
                                submitted_text = Some(data.editor.text().to_owned());
                            }
                        }
                        Key::Enter => {
                            if !data.editor.is_composing() {
                                data.editor.insert_text("\n");
                                mutated = true;
                            }
                        }
                        Key::Backspace => {
                            let before_len = data.editor.text().len();
                            data.editor.backspace(modifiers.ctrl);
                            mutated = data.editor.text().len() != before_len;
                        }
                        Key::Delete => {
                            let before_len = data.editor.text().len();
                            data.editor.delete_forward(modifiers.ctrl);
                            mutated = data.editor.text().len() != before_len;
                        }
                        Key::ArrowLeft => data.editor.move_left(modifiers.shift, modifiers.ctrl),
                        Key::ArrowRight => data.editor.move_right(modifiers.shift, modifiers.ctrl),
                        Key::Home => data.editor.move_home(modifiers.shift),
                        Key::End => data.editor.move_end(modifiers.shift),
                        Key::Character('a' | 'A') if modifiers.ctrl => data.editor.select_all(),
                        Key::Character('c' | 'C') if modifiers.ctrl => {
                            if data.editor.has_selection() {
                                copy_out = Some(data.editor.selected_text().to_owned());
                            }
                        }
                        Key::Character('x' | 'X') if modifiers.ctrl => {
                            if data.editor.has_selection() {
                                copy_out = Some(data.editor.delete_selection());
                                mutated = true;
                            }
                        }
                        Key::Character('v' | 'V') if modifiers.ctrl => {
                            if let Some(clip) = clipboard_in
                                && !clip.is_empty()
                            {
                                data.editor.insert_text(&clip);
                                mutated = true;
                            }
                        }
                        Key::Character('z' | 'Z') if modifiers.ctrl => {
                            mutated = if modifiers.shift {
                                data.editor.redo()
                            } else {
                                data.editor.undo()
                            };
                        }
                        Key::Character('y' | 'Y') if modifiers.ctrl => {
                            mutated = data.editor.redo();
                        }
                        Key::Space => {
                            data.editor.insert_text(" ");
                            mutated = true;
                        }
                        _ => {
                            if !modifiers.ctrl
                                && !modifiers.alt
                                && let Some(t) = text
                                && !t.is_empty()
                            {
                                data.editor.insert_text(t);
                                mutated = true;
                            }
                        }
                    }
                    if mutated {
                        data.cached = None;
                        data.cached_width = -1.0;
                        n.dirty = DirtyFlags::ALL;
                        changed_text = Some(data.editor.text().to_owned());
                    } else {
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                if changed_text.is_some() {
                    self.layout_dirty = true;
                }

                if let Some(clip) = copy_out {
                    self.pending_clipboard_write = Some(clip);
                }
                if let Some(txt) = changed_text
                    && let Some(cb) = self
                        .node(fid)
                        .and_then(|n| n.rare.as_deref().and_then(|r| r.on_text_change.clone()))
                {
                    self.run_in_node_scope(fid, || cb(&txt));
                }
                if let Some(txt) = submitted_text
                    && let Some(cb) = self
                        .node(fid)
                        .and_then(|n| n.rare.as_deref().and_then(|r| r.on_submit.clone()))
                {
                    self.run_in_node_scope(fid, || cb(&txt));
                }
                return;
            }

            // 5. Activate focused button/control on Enter or Space (WCAG keyboard operability).
            if matches!(key, Key::Enter | Key::Space)
                && let Some(cb) = self.node(fid).and_then(|n| {
                    if n.semantics.disabled() {
                        None
                    } else {
                        n.rare.as_deref().and_then(|r| r.on_click.clone())
                    }
                })
            {
                self.run_in_node_scope(fid, || cb());
                return;
            }
        } else if key == Key::Tab {
            self.keyboard_navigation = true;
            self.move_focus_tab(modifiers.shift);
            return;
        }

        // 6. Window/subtree-level shortcut fallback (`View::on_shortcut`).
        let _ = self.dispatch_shortcut(focused, key, modifiers);
    }

    fn dispatch_shortcut(&self, focused: Option<NodeId>, key: Key, modifiers: Modifiers) -> bool {
        let modal_root = self.active_modal();
        if let Some(fid) = focused {
            for cid in self.ancestor_chain(Some(fid)) {
                if let Some(cb) = self
                    .node(cid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_shortcut.clone()))
                    && self.run_in_node_scope(cid, || cb(key, modifiers))
                {
                    return true;
                }
                if modal_root == Some(cid) {
                    return false;
                }
            }
        }
        let Some(scope_root) = modal_root.or(self.root) else {
            return false;
        };
        let mut handlers = Vec::new();
        self.collect_shortcut_handlers(scope_root, modal_root.is_some(), &mut handlers);
        for (nid, cb) in handlers {
            if self.run_in_node_scope(nid, || cb(key, modifiers)) {
                return true;
            }
        }
        false
    }

    fn collect_shortcut_handlers(
        &self,
        id: NodeId,
        allow_root_overlay: bool,
        out: &mut Vec<(NodeId, super::KeyCallback)>,
    ) {
        let Some(n) = self.node(id) else { return };
        if !n.is_displayed() || n.semantics.inert() || n.style.opacity <= 0.005 {
            return;
        }
        if !allow_root_overlay && !matches!(n.style.overlay(), OverlayKind::None) {
            return;
        }
        if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_shortcut.clone()) {
            out.push((id, cb));
        }
        for &cid in &n.children {
            self.collect_shortcut_handlers(cid, false, out);
        }
    }

    pub fn handle_ime(&mut self, event: ImeEvent) {
        let Some(fid) = self.focused_node else {
            return;
        };
        if !self.is_node_interactive_in_tree(fid) {
            self.set_focus(None, false);
            return;
        }
        if let Some(cb) = self
            .node(fid)
            .and_then(|n| n.rare.as_deref().and_then(|r| r.on_ime.clone()))
        {
            self.run_in_node_scope(fid, || cb(&event));
            self.needs_redraw = true;
            return;
        }
        let mut changed_text = None;
        let mut needs_layout = false;
        if let Some(n) = self.node_mut(fid)
            && let NodeContent::TextInput(data) = &mut n.content
        {
            match event {
                ImeEvent::Preedit { text, .. } => {
                    data.editor.set_preedit(Some(text));
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    needs_layout = true;
                }
                ImeEvent::Commit(text) => {
                    data.editor.commit_ime(&text);
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    needs_layout = true;
                    changed_text = Some(data.editor.text().to_owned());
                }
                ImeEvent::Disabled => {
                    data.editor.set_preedit(None);
                    data.cached = None;
                    data.cached_width = -1.0;
                    needs_layout = true;
                }
                ImeEvent::Enabled => {}
            }
            self.needs_redraw = true;
        }
        if needs_layout {
            self.layout_dirty = true;
        }
        if let Some(txt) = changed_text
            && let Some(cb) = self
                .node(fid)
                .and_then(|n| n.rare.as_deref().and_then(|r| r.on_text_change.clone()))
        {
            cb(&txt);
        }
    }

    /// Pastes `text` asynchronously into the currently focused `TextInput` iff focus still
    /// matches `expected_target` (prevents late async clipboard arrivals from pasting into the
    /// wrong field after focus moved).
    pub fn handle_paste_text(&mut self, expected_target: Option<NodeId>, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let Some(fid) = self.focused_node else {
            return false;
        };
        if let Some(expected) = expected_target
            && fid != expected
        {
            return false;
        }
        if !self.is_node_interactive_in_tree(fid) {
            self.set_focus(None, false);
            return false;
        }
        if let Some(cb) = self
            .node(fid)
            .and_then(|n| n.rare.as_deref().and_then(|r| r.on_paste.clone()))
        {
            let handled = self.run_in_node_scope(fid, || cb(text));
            if handled {
                self.needs_redraw = true;
            }
            return handled;
        }
        let mut changed_text = None;
        if let Some(n) = self.node_mut(fid)
            && let NodeContent::TextInput(data) = &mut n.content
        {
            data.editor.insert_text(text);
            data.cached = None;
            data.cached_width = -1.0;
            n.dirty = DirtyFlags::ALL;
            changed_text = Some(data.editor.text().to_owned());
        }
        let Some(updated) = changed_text else {
            return false;
        };
        self.layout_dirty = true;
        self.needs_redraw = true;
        if let Some(cb) = self
            .node(fid)
            .and_then(|n| n.rare.as_deref().and_then(|r| r.on_text_change.clone()))
        {
            cb(&updated);
        }
        true
    }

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

    pub fn set_focus(&mut self, target: Option<NodeId>, focus_visible: bool) {
        if self.focused_node == target {
            if let Some(fid) = target
                && let Some(n) = self.node_mut(fid)
            {
                n.interaction.set_focus_visible(focus_visible);
            }
            return;
        }
        let mut ime_layout_dirty = false;
        let prev_focused = self.focused_node;
        let blur_cb = if let Some(prev) = prev_focused
            && let Some(n) = self.node_mut(prev)
        {
            n.interaction.set_focused(false);
            n.interaction.set_focus_visible(false);
            match &mut n.content {
                NodeContent::TextInput(data) if data.editor.is_composing() => {
                    data.editor.set_preedit(None);
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    ime_layout_dirty = true;
                }
                NodeContent::Text(data) if data.selection_range().is_some() => {
                    data.clear_selection();
                    n.dirty.insert(DirtyFlags::PAINT);
                }
                NodeContent::RichText(data) if data.selection_range().is_some() => {
                    data.clear_selection();
                    n.dirty.insert(DirtyFlags::PAINT);
                }
                _ => {}
            }
            n.rare.as_deref().and_then(|r| r.on_blur.clone())
        } else {
            None
        };
        if ime_layout_dirty {
            self.layout_dirty = true;
        }
        self.focused_node = target;
        if let Some(next) = target
            && let Some(n) = self.node_mut(next)
        {
            n.interaction.set_focused(true);
            n.interaction.set_focus_visible(focus_visible);
        }
        if let Some(cb) = blur_cb {
            if let Some(prev) = prev_focused {
                self.run_in_node_scope(prev, || cb());
            } else {
                cb();
            }
        }
        self.needs_redraw = true;
    }

    fn find_focusable_ancestor(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let n = self.node(id)?;
            if n.semantics.focusable() && !n.semantics.disabled() {
                return Some(id);
            }
            id = n.parent?;
        }
    }

    pub(super) fn focus_first_inside(&mut self, container: NodeId) -> bool {
        let mut list = Vec::new();
        self.collect_focusables(container, &mut list, true);
        if let Some(&first) = list.first() {
            self.set_focus(Some(first), self.keyboard_navigation);
            true
        } else {
            false
        }
    }

    fn move_focus_tab(&mut self, reverse: bool) {
        let scope_root = self.active_modal().or(self.root);
        let Some(scope) = scope_root else {
            return;
        };
        let mut focusables = Vec::new();
        self.collect_focusables(scope, &mut focusables, self.active_modal().is_some());
        if focusables.is_empty() {
            return;
        }
        let next = match self
            .focused_node
            .and_then(|cur| focusables.iter().position(|&id| id == cur))
        {
            Some(idx) if reverse => focusables[(idx + focusables.len() - 1) % focusables.len()],
            Some(idx) => focusables[(idx + 1) % focusables.len()],
            None if reverse => *focusables.last().expect("non-empty"),
            None => focusables[0],
        };
        self.set_focus(Some(next), true);
    }

    fn collect_focusables(&self, id: NodeId, out: &mut Vec<NodeId>, allow_root_overlay: bool) {
        let Some(n) = self.node(id) else { return };
        if !n.is_displayed() || n.semantics.inert() || n.style.opacity <= 0.005 {
            return;
        }
        if !allow_root_overlay && !matches!(n.style.overlay(), OverlayKind::None) {
            return;
        }
        if n.semantics.focusable() && !n.semantics.disabled() {
            out.push(id);
        }
        if let NodeContent::VirtualList(vl) = &n.content {
            for &(idx, _) in &vl.last_positions {
                if let Some(&cid) = vl.visible_slots.get(&idx) {
                    self.collect_focusables(cid, out, false);
                }
            }
        } else {
            for &cid in &n.children {
                self.collect_focusables(cid, out, false);
            }
        }
    }
}
