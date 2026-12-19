//! Hit-testing, pointer/scroll/keyboard/IME routing, top-layer modal trapping, and focus management.

use std::time::{Duration, Instant};

use iney_math::Point;
use iney_platform::{CursorShape, ImeEvent, Key, Modifiers, MouseButton};

use super::{DirtyFlags, NodeContent, Scene};
use crate::style::{DisplayMode, Overflow, OverlayKind, ScrollDirection};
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
        if !n.is_visible() {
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

    fn hit_test_subtree(&self, id: NodeId, point: Point) -> Option<NodeId> {
        let n = self.node(id)?;
        if !n.is_visible() || n.semantics.inert() || n.style.display == DisplayMode::None {
            return None;
        }
        let hit_rect = self.rect_unchecked(id).outset(n.style.hit_slop());
        if n.style.overflow != Overflow::Visible && !hit_rect.contains(point) {
            return None;
        }

        if let NodeContent::VirtualList(vl) = &n.content {
            let mut ids: Vec<NodeId> = vl.visible_slots.values().copied().collect();
            ids.reverse();
            for cid in ids {
                if let Some(hit) = self.hit_test_subtree(cid, point) {
                    return Some(hit);
                }
            }
        } else {
            for &cid in n.children.iter().rev() {
                if let Some(c) = self.node(cid)
                    && matches!(c.style.overlay(), OverlayKind::None)
                    && let Some(hit) = self.hit_test_subtree(cid, point)
                {
                    return Some(hit);
                }
            }
        }

        if hit_rect.contains(point) {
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

    fn resolve_cursor_for_chain(&self, chain: &[NodeId]) -> CursorShape {
        for &id in chain {
            let Some(n) = self.node(id) else { continue };
            if n.semantics.disabled() {
                return CursorShape::NotAllowed;
            }
            if n.cursor != CursorShape::Default {
                return n.cursor;
            }
            if matches!(n.content, NodeContent::TextInput(_)) {
                return CursorShape::Text;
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
        }
        CursorShape::Default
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

        // Active pointer capture (Slider thumb drag or TextInput mouse-drag selection).
        if let Some(cap_id) = self.drag_capture_node {
            let cap_rect = self.rect_unchecked(cap_id);
            let drag = self.node(cap_id).and_then(|n| {
                n.rare
                    .as_deref()
                    .and_then(|r| r.on_pointer_move.clone())
                    .map(|cb| (cb, cap_rect))
            });
            if let Some((cb, rect)) = drag {
                cb(pos, rect);
                self.cursor_shape = CursorShape::Grabbing;
                self.needs_redraw = true;
                return;
            }
            let text_dragged = if let Some(n) = self.node_mut(cap_id)
                && let NodeContent::TextInput(data) = &mut n.content
            {
                if !data.editor.display_text().is_empty()
                    && let Some(shaped) = data.cached.as_ref()
                {
                    let local = Point::new(
                        pos.x - (cap_rect.left() + n.style.padding.left),
                        pos.y - (cap_rect.top() + n.style.padding.top),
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
                                        cb();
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
                                        cb();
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
                            cb(pos);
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
                    // Focus nearest focusable ancestor (or clear focus).
                    let focus_target = self.find_focusable_ancestor(tid);
                    self.set_focus(focus_target, false);

                    // Click inside a TextInput places the caret & starts drag-select; double-click selects all.
                    if let Some(fid) = focus_target
                        && self
                            .node(fid)
                            .is_some_and(|n| matches!(n.content, NodeContent::TextInput(_)))
                    {
                        let frect = self.rect_unchecked(fid);
                        let now = Instant::now();
                        let is_double = self.last_click.is_some_and(|(prev_t, prev_id)| {
                            prev_id == fid
                                && now.duration_since(prev_t) <= Duration::from_millis(400)
                        });
                        if is_double {
                            if let Some(n) = self.node_mut(fid)
                                && let NodeContent::TextInput(data) = &mut n.content
                            {
                                data.editor.select_all();
                                n.dirty.insert(DirtyFlags::PAINT);
                            }
                            self.last_click = None;
                        } else {
                            if let Some(n) = self.node_mut(fid)
                                && let NodeContent::TextInput(data) = &mut n.content
                            {
                                let idx = if !data.editor.display_text().is_empty()
                                    && let Some(shaped) = data.cached.as_ref()
                                {
                                    let local = Point::new(
                                        pos.x - (frect.left() + n.style.padding.left),
                                        pos.y - (frect.top() + n.style.padding.top),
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
                            self.last_click = Some((now, fid));
                        }
                    } else {
                        self.last_click = None;
                    }

                    // Invoke nearest `on_pointer_down` / `on_pointer_move` capture handler
                    // (e.g. Slider scrub or titlebar drag). STOP bubbling past any interactive
                    // control (e.g. `×` close button inside a draggable titlebar) so buttons are
                    // NEVER hijacked by outer drag containers!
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
                            let (on_down, has_drag) =
                                n.rare.as_deref().map_or((None, false), |r| {
                                    (r.on_pointer_down.clone(), r.on_pointer_move.is_some())
                                });
                            (
                                n.semantics.disabled(),
                                interactive,
                                on_down,
                                has_drag,
                                n.parent,
                            )
                        });
                        let Some((disabled, interactive, on_down, has_drag, parent)) = action
                        else {
                            break;
                        };
                        if disabled {
                            break;
                        }
                        if has_drag {
                            self.drag_capture_node = Some(cur);
                            self.cursor_shape = CursorShape::Grabbing;
                        }
                        if let Some(cb) = on_down {
                            cb(pos, rect);
                            break;
                        }
                        if interactive || has_drag {
                            break;
                        }
                        match parent {
                            Some(p) => cur = p,
                            None => break,
                        }
                    }
                } else {
                    self.set_focus(None, false);
                    self.last_click = None;
                }
                self.needs_redraw = true;
            }
        } else if button == MouseButton::Left {
            let was_dragging = self.drag_capture_node.take().is_some();
            let pressed_ids = std::mem::take(&mut self.pressed_chain);
            for id in pressed_ids {
                if let Some(n) = self.node_mut(id) {
                    n.interaction.set_pressed(false);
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
                    cb();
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
                    scroll_y_val = (vl.state.anchor_index as f32) * 74.0 + vl.state.anchor_offset;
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
        if !pressed {
            return;
        }
        self.needs_redraw = true;

        // Escape dismisses topmost visible light-dismiss overlay (Dialog / Popover).
        if key == Key::Escape {
            let overlays = self.visible_overlays();
            if let Some(&top_ov) = overlays.last() {
                let cb = self
                    .node(top_ov)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_dismiss.clone()));
                if let Some(cb) = cb {
                    cb();
                } else if let Some(n) = self.node_mut(top_ov) {
                    n.set_visible(false);
                }
                return;
            }
        }

        // Tab / Shift+Tab sequential keyboard navigation (respects active modal focus scope!).
        if key == Key::Tab {
            self.keyboard_navigation = true;
            self.move_focus_tab(modifiers.shift);
            return;
        }

        // Route into focused node.
        let Some(fid) = self.focused_node else {
            return;
        };

        if let Some(on_key) = self
            .node(fid)
            .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key.clone()))
            && on_key(key, modifiers)
        {
            return;
        }

        // Handle TextInput editing shortcuts + text insertion.
        let is_text_input = self
            .node(fid)
            .is_some_and(|n| matches!(n.content, NodeContent::TextInput(_)));
        if is_text_input {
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
                        data.editor.backspace(modifiers.ctrl);
                        mutated = true;
                    }
                    Key::Delete => {
                        data.editor.delete_forward(modifiers.ctrl);
                        mutated = true;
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
                        if let Some(clip) = clipboard_in {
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
                cb(&txt);
            }
            if let Some(txt) = submitted_text
                && let Some(cb) = self
                    .node(fid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_submit.clone()))
            {
                cb(&txt);
            }
            return;
        }

        // Activate focused button/control on Enter or Space (WCAG keyboard operability).
        if matches!(key, Key::Enter | Key::Space)
            && let Some(cb) = self.node(fid).and_then(|n| {
                if n.semantics.disabled() {
                    None
                } else {
                    n.rare.as_deref().and_then(|r| r.on_click.clone())
                }
            })
        {
            cb();
        }
    }

    pub fn handle_ime(&mut self, event: ImeEvent) {
        let Some(fid) = self.focused_node else {
            return;
        };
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

    pub fn set_focus(&mut self, target: Option<NodeId>, focus_visible: bool) {
        if self.focused_node == target {
            if let Some(fid) = target
                && let Some(n) = self.node_mut(fid)
            {
                n.interaction.set_focus_visible(focus_visible);
            }
            return;
        }
        let blur_cb = if let Some(prev) = self.focused_node
            && let Some(n) = self.node_mut(prev)
        {
            n.interaction.set_focused(false);
            n.interaction.set_focus_visible(false);
            n.rare.as_deref().and_then(|r| r.on_blur.clone())
        } else {
            None
        };
        self.focused_node = target;
        if let Some(next) = target
            && let Some(n) = self.node_mut(next)
        {
            n.interaction.set_focused(true);
            n.interaction.set_focus_visible(focus_visible);
        }
        if let Some(cb) = blur_cb {
            cb();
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

    pub(super) fn focus_first_inside(&mut self, container: NodeId) {
        let mut list = Vec::new();
        self.collect_focusables(container, &mut list, true);
        if let Some(&first) = list.first() {
            self.set_focus(Some(first), self.keyboard_navigation);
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
        if !n.is_visible() || n.semantics.inert() || n.style.display == DisplayMode::None {
            return;
        }
        if !allow_root_overlay && !matches!(n.style.overlay(), OverlayKind::None) {
            return;
        }
        if n.semantics.focusable() && !n.semantics.disabled() {
            out.push(id);
        }
        for &cid in &n.children {
            self.collect_focusables(cid, out, false);
        }
    }
}
