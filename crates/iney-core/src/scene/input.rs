//! Hit-testing, pointer/scroll/keyboard/IME routing, top-layer modal trapping, and focus management.

use iney_math::Point;
use iney_platform::{CursorShape, ImeEvent, Key, Modifiers, MouseButton};

use super::{DirtyFlags, NodeContent, Scene};
use crate::NodeId;
use crate::style::{DisplayMode, Overflow, OverlayKind, ScrollDirection};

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
        if !n.visible {
            return;
        }
        if !matches!(n.style.overlay, OverlayKind::None) {
            cb(id, n.style.overlay);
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
                && matches!(n.style.overlay, OverlayKind::ModalDialog { .. })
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
        if !n.visible || n.semantics.inert || n.style.display == DisplayMode::None {
            return None;
        }
        let hit_rect = n.computed_rect.outset(n.style.hit_slop);
        if n.style.overflow != Overflow::Visible && !hit_rect.contains(point) {
            return None;
        }

        if let NodeContent::VirtualList { visible_slots, .. } = &n.content {
            let mut ids: Vec<NodeId> = visible_slots.values().copied().collect();
            ids.reverse();
            for cid in ids {
                if let Some(hit) = self.hit_test_subtree(cid, point) {
                    return Some(hit);
                }
            }
        } else {
            for &cid in n.children.iter().rev() {
                if let Some(c) = self.node(cid)
                    && matches!(c.style.overlay, OverlayKind::None)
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

    pub fn handle_pointer_move(&mut self, pos: Point) {
        self.pointer_pos = pos;
        let next = self.hit_test(pos);
        if next != self.hovered_node {
            let leave_cb = if let Some(prev) = self.hovered_node
                && let Some(n) = self.node_mut(prev)
            {
                n.interaction.hovered = false;
                n.on_hover.clone()
            } else {
                None
            };
            let enter_cb = if let Some(cur) = next
                && let Some(n) = self.node_mut(cur)
            {
                n.interaction.hovered = true;
                n.on_hover.clone()
            } else {
                None
            };
            self.hovered_node = next;
            if let Some(cb) = leave_cb {
                cb(false);
            }
            if let Some(cb) = enter_cb {
                cb(true);
            }
            self.cursor_shape =
                next.and_then(|id| self.node(id))
                    .map_or(CursorShape::Default, |n| {
                        if n.cursor != CursorShape::Default {
                            n.cursor
                        } else if matches!(n.content, NodeContent::TextInput { .. }) {
                            CursorShape::Text
                        } else if n.on_click.is_some() || n.on_pointer_down.is_some() {
                            CursorShape::Pointer
                        } else {
                            CursorShape::Default
                        }
                    });
            self.needs_redraw = true;
        }
    }

    pub fn handle_pointer_button(&mut self, button: MouseButton, pressed: bool, pos: Point) {
        self.pointer_pos = pos;
        self.keyboard_navigation = false;

        if pressed {
            // Light-dismiss check on top-layer overlays when clicking outside them.
            let overlays = self.visible_overlays();
            if let Some(&top_ov) = overlays.last() {
                let inside_ov = self.hit_test_subtree(top_ov, pos).is_some();
                if !inside_ov && let Some(n) = self.node(top_ov) {
                    let light_dismiss = match n.style.overlay {
                        OverlayKind::ModalDialog { light_dismiss, .. }
                        | OverlayKind::Popover { light_dismiss, .. } => light_dismiss,
                        OverlayKind::None => false,
                    };
                    if light_dismiss {
                        let cb = n.on_dismiss.clone();
                        if let Some(cb) = cb {
                            cb();
                        } else if let Some(nm) = self.node_mut(top_ov) {
                            nm.visible = false;
                        }
                        self.needs_redraw = true;
                        return;
                    }
                }
            }

            let target = self.hit_test(pos);
            if button == MouseButton::Right {
                if let Some(mut cur) = target {
                    loop {
                        let cb = self.node(cur).and_then(|n| n.on_right_click.clone());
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
                if let Some(tid) = target {
                    if let Some(n) = self.node_mut(tid) {
                        n.interaction.pressed = true;
                    }
                    // Focus nearest focusable ancestor (or clear focus).
                    let focus_target = self.find_focusable_ancestor(tid);
                    self.set_focus(focus_target, false);
                    // Invoke nearest `on_pointer_down` handler (e.g. Slider scrub, CSD titlebar drag).
                    let mut cur = tid;
                    loop {
                        let down = self.node(cur).and_then(|n| {
                            if n.semantics.disabled {
                                None
                            } else {
                                n.on_pointer_down.clone().map(|cb| (cb, n.computed_rect))
                            }
                        });
                        if let Some((cb, rect)) = down {
                            cb(pos, rect);
                            break;
                        }
                        match self.node(cur).and_then(|n| n.parent) {
                            Some(p) => cur = p,
                            None => break,
                        }
                    }
                } else {
                    self.set_focus(None, false);
                }
                self.needs_redraw = true;
            }
        } else if button == MouseButton::Left
            && let Some(prev) = self.pressed_node.take()
        {
            if let Some(n) = self.node_mut(prev) {
                n.interaction.pressed = false;
            }
            let release_hit = self.hit_test(pos);
            if let Some(mut cur) = release_hit {
                // Bubble click up to nearest clickable ancestor that also contains `prev` or matches.
                loop {
                    let cb = self.node(cur).and_then(|n| {
                        if n.semantics.disabled {
                            None
                        } else {
                            n.on_click.clone()
                        }
                    });
                    if let Some(cb) = cb {
                        cb();
                        break;
                    }
                    match self.node(cur).and_then(|n| n.parent) {
                        Some(p) => cur = p,
                        None => break,
                    }
                }
            }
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
            let mut handled = false;
            let mut scroll_cb = None;
            let mut dist_cb = None;
            let mut dist_val = 0.0_f32;
            let mut scroll_y_val = 0.0_f32;

            if let Some(n) = self.node_mut(cur) {
                let vh = (n.computed_rect.height() - n.style.padding.vertical_sum()).max(1.0);
                if let NodeContent::VirtualList {
                    state,
                    on_scroll_bottom_distance,
                    ..
                } = &mut n.content
                {
                    state.scroll_by(delta_y * 3.0, vh);
                    dist_val = state.distance_from_bottom(vh);
                    scroll_y_val = (state.anchor_index as f32) * 74.0 + state.anchor_offset;
                    dist_cb.clone_from(on_scroll_bottom_distance);
                    scroll_cb.clone_from(&n.on_scroll_state);
                    n.last_scroll_dir = dir;
                    n.dirty = DirtyFlags::ALL;
                    handled = true;
                } else if matches!(
                    n.style.overflow,
                    Overflow::ScrollY | Overflow::ScrollX | Overflow::ScrollBoth
                ) {
                    let max_y = (n.scroll_content_size.height - n.computed_rect.height()).max(0.0);
                    let max_x = (n.scroll_content_size.width - n.computed_rect.width()).max(0.0);
                    if matches!(n.style.overflow, Overflow::ScrollY | Overflow::ScrollBoth) {
                        n.scroll_offset.y = (n.scroll_offset.y + delta_y * 3.0).clamp(0.0, max_y);
                    }
                    if matches!(n.style.overflow, Overflow::ScrollX | Overflow::ScrollBoth) {
                        n.scroll_offset.x = (n.scroll_offset.x + delta_x * 3.0).clamp(0.0, max_x);
                    }
                    scroll_y_val = n.scroll_offset.y;
                    scroll_cb.clone_from(&n.on_scroll_state);
                    n.last_scroll_dir = dir;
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
                self.needs_redraw = true;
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
                let cb = self.node(top_ov).and_then(|n| n.on_dismiss.clone());
                if let Some(cb) = cb {
                    cb();
                } else if let Some(n) = self.node_mut(top_ov) {
                    n.visible = false;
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

        if let Some(on_key) = self.node(fid).and_then(|n| n.on_key.clone())
            && on_key(key, modifiers)
        {
            return;
        }

        // Handle TextInput editing shortcuts + text insertion.
        let is_text_input = self
            .node(fid)
            .is_some_and(|n| matches!(n.content, NodeContent::TextInput { .. }));
        if is_text_input {
            let mut changed_text: Option<String> = None;
            let mut submitted_text: Option<String> = None;
            let mut copy_out: Option<String> = None;

            if let Some(n) = self.node_mut(fid)
                && let NodeContent::TextInput { editor, cached, .. } = &mut n.content
            {
                let mut mutated = false;
                match key {
                    Key::Enter if !modifiers.shift && !editor.multiline => {
                        submitted_text = Some(editor.text().to_owned());
                    }
                    Key::Enter => {
                        editor.insert_text("\n");
                        mutated = true;
                    }
                    Key::Backspace => {
                        editor.backspace(modifiers.ctrl);
                        mutated = true;
                    }
                    Key::Delete => {
                        editor.delete_forward(modifiers.ctrl);
                        mutated = true;
                    }
                    Key::ArrowLeft => editor.move_left(modifiers.shift, modifiers.ctrl),
                    Key::ArrowRight => editor.move_right(modifiers.shift, modifiers.ctrl),
                    Key::Home => editor.move_home(modifiers.shift),
                    Key::End => editor.move_end(modifiers.shift),
                    Key::Character('a' | 'A') if modifiers.ctrl => editor.select_all(),
                    Key::Character('c' | 'C') if modifiers.ctrl => {
                        if editor.has_selection() {
                            copy_out = Some(editor.selected_text().to_owned());
                        }
                    }
                    Key::Character('x' | 'X') if modifiers.ctrl => {
                        if editor.has_selection() {
                            copy_out = Some(editor.delete_selection());
                            mutated = true;
                        }
                    }
                    Key::Character('v' | 'V') if modifiers.ctrl => {
                        if let Some(clip) = clipboard_in {
                            editor.insert_text(&clip);
                            mutated = true;
                        }
                    }
                    Key::Character('z' | 'Z') if modifiers.ctrl => {
                        mutated = if modifiers.shift {
                            editor.redo()
                        } else {
                            editor.undo()
                        };
                    }
                    Key::Character('y' | 'Y') if modifiers.ctrl => {
                        mutated = editor.redo();
                    }
                    Key::Space => {
                        editor.insert_text(" ");
                        mutated = true;
                    }
                    _ => {
                        if !modifiers.ctrl
                            && !modifiers.alt
                            && let Some(t) = text
                        {
                            editor.insert_text(t);
                            mutated = true;
                        }
                    }
                }
                if mutated {
                    *cached = None;
                    n.dirty = DirtyFlags::ALL;
                    changed_text = Some(editor.text().to_owned());
                }
            }

            if let Some(clip) = copy_out {
                self.pending_clipboard_write = Some(clip);
            }
            if let Some(txt) = changed_text
                && let Some(cb) = self.node(fid).and_then(|n| n.on_text_change.clone())
            {
                cb(&txt);
            }
            if let Some(txt) = submitted_text
                && let Some(cb) = self.node(fid).and_then(|n| n.on_submit.clone())
            {
                cb(&txt);
            }
            return;
        }

        // Activate focused button/control on Enter or Space (WCAG keyboard operability).
        if matches!(key, Key::Enter | Key::Space)
            && let Some(cb) = self.node(fid).and_then(|n| {
                if n.semantics.disabled {
                    None
                } else {
                    n.on_click.clone()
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
        if let Some(n) = self.node_mut(fid)
            && let NodeContent::TextInput { editor, cached, .. } = &mut n.content
        {
            match event {
                ImeEvent::Preedit { text, .. } => {
                    editor.set_preedit(Some(text));
                    *cached = None;
                    n.dirty = DirtyFlags::ALL;
                }
                ImeEvent::Commit(text) => {
                    editor.commit_ime(&text);
                    *cached = None;
                    n.dirty = DirtyFlags::ALL;
                    changed_text = Some(editor.text().to_owned());
                }
                ImeEvent::Disabled => {
                    editor.set_preedit(None);
                    *cached = None;
                }
                ImeEvent::Enabled => {}
            }
            self.needs_redraw = true;
        }
        if let Some(txt) = changed_text
            && let Some(cb) = self.node(fid).and_then(|n| n.on_text_change.clone())
        {
            cb(&txt);
        }
    }

    pub fn set_focus(&mut self, target: Option<NodeId>, focus_visible: bool) {
        if self.focused_node == target {
            if let Some(fid) = target
                && let Some(n) = self.node_mut(fid)
            {
                n.interaction.focus_visible = focus_visible;
            }
            return;
        }
        if let Some(prev) = self.focused_node
            && let Some(n) = self.node_mut(prev)
        {
            n.interaction.focused = false;
            n.interaction.focus_visible = false;
        }
        self.focused_node = target;
        if let Some(next) = target
            && let Some(n) = self.node_mut(next)
        {
            n.interaction.focused = true;
            n.interaction.focus_visible = focus_visible;
        }
        self.needs_redraw = true;
    }

    fn find_focusable_ancestor(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let n = self.node(id)?;
            if n.semantics.focusable && !n.semantics.disabled {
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
        if !n.visible || n.semantics.inert || n.style.display == DisplayMode::None {
            return;
        }
        if !allow_root_overlay && !matches!(n.style.overlay, OverlayKind::None) {
            return;
        }
        if n.semantics.focusable && !n.semantics.disabled {
            out.push(id);
        }
        for &cid in &n.children {
            self.collect_focusables(cid, out, false);
        }
    }
}
