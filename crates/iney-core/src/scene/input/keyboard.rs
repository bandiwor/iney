//! Keyboard dispatch, shortcuts, built-in `TextInput` editing, IME composition, and async paste.

use iney_platform::{ImeEvent, Key, Modifiers};

use super::super::{DirtyFlags, KeyCallback, KeyContext, KeyEvent, NodeContent, Scene};
use crate::NodeId;
use crate::style::OverlayKind;

impl Scene {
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

        // Escape cancels an active UI drag or dismisses topmost visible overlay (letting the
        // overlay's own `on_shortcut` intercept Escape first, e.g. to clear selection or collapse
        // an inline search input before closing the dialog).
        if key == Key::Escape {
            if self.active_ui_drag.is_some() {
                self.cancel_ui_drag();
                return;
            }
            let overlays = self.visible_overlays();
            if let Some(&top_ov) = overlays.last() {
                let mut handlers = Vec::new();
                self.collect_shortcut_handlers(top_ov, true, &mut handlers);
                for (nid, cb) in handlers {
                    if self.run_in_node_scope(nid, || cb(key, modifiers)) {
                        return;
                    }
                }
                self.dismiss_overlay(top_ov);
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
            if self.dispatch_focused_key_handlers(fid, is_text_input, &key_event) {
                return;
            }

            // 2. Tab / Shift+Tab sequential keyboard navigation (only if focused widget did not consume Tab!).
            if key == Key::Tab {
                self.keyboard_navigation = true;
                self.move_focus_tab(modifiers.shift);
                return;
            }

            // 3. Handle Ctrl+C / Ctrl+A on focused selectable read-only Text or RichText nodes.
            if modifiers.ctrl
                && matches!(key, Key::Character('c' | 'C' | 'a' | 'A'))
                && self.handle_selectable_text_key(fid, key)
            {
                return;
            }

            // 4. Handle built-in TextInput editing shortcuts + text insertion.
            if is_text_input {
                self.handle_text_input_key(fid, key, modifiers, text, clipboard_in);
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

    fn dispatch_focused_key_handlers(
        &mut self,
        fid: NodeId,
        is_text_input: bool,
        key_event: &KeyEvent<'_>,
    ) -> bool {
        if is_text_input {
            if let Some(on_ke) = self
                .node(fid)
                .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key_event.clone()))
            {
                let mut kctx = KeyContext::default();
                let handled = self.run_in_node_scope(fid, || on_ke(key_event, &mut kctx));
                if let Some(clip) = kctx.take_clipboard() {
                    self.pending_clipboard_write = Some(clip);
                }
                if handled {
                    return true;
                }
            }
            if let Some(on_key) = self
                .node(fid)
                .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key.clone()))
                && self.run_in_node_scope(fid, || on_key(key_event.key, key_event.modifiers))
            {
                return true;
            }
        } else {
            let modal_root = self.active_modal();
            for cid in self.ancestor_chain(Some(fid)) {
                if let Some(on_ke) = self
                    .node(cid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key_event.clone()))
                {
                    let mut kctx = KeyContext::default();
                    let handled = self.run_in_node_scope(cid, || on_ke(key_event, &mut kctx));
                    if let Some(clip) = kctx.take_clipboard() {
                        self.pending_clipboard_write = Some(clip);
                    }
                    if handled {
                        return true;
                    }
                }
                if let Some(on_key) = self
                    .node(cid)
                    .and_then(|n| n.rare.as_deref().and_then(|r| r.on_key.clone()))
                    && self.run_in_node_scope(cid, || on_key(key_event.key, key_event.modifiers))
                {
                    return true;
                }
                if modal_root == Some(cid) {
                    break;
                }
            }
        }
        false
    }

    fn handle_selectable_text_key(&mut self, fid: NodeId, key: Key) -> bool {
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
                                copy_out =
                                    Some(data.rich.copy_range(lo, hi, &data.revealed_spoilers));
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
        handled_selectable
    }

    fn handle_text_input_key(
        &mut self,
        fid: NodeId,
        key: Key,
        modifiers: Modifiers,
        text: Option<&str>,
        clipboard_in: Option<String>,
    ) {
        let is_builtin_text_shortcut = match key {
            Key::Character('a' | 'A' | 'c' | 'C' | 'x' | 'X' | 'v' | 'V' | 'y' | 'Y') => {
                !modifiers.shift
            }
            Key::Character('z' | 'Z')
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Backspace
            | Key::Delete
            | Key::Home
            | Key::End => true,
            _ => false,
        };
        let is_unclaimed_global_combo = (modifiers.ctrl && !is_builtin_text_shortcut)
            || modifiers.alt
            || modifiers.super_key
            || matches!(key, Key::F(_) | Key::Escape);
        if is_unclaimed_global_combo {
            let _ = self.dispatch_shortcut(Some(fid), key, modifiers);
            return;
        }

        let mut text_mutated = false;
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
                text_mutated = true;
                data.cached = None;
                data.cached_width = -1.0;
                n.dirty = DirtyFlags::ALL;
                if n.rare
                    .as_deref()
                    .is_some_and(|r| r.on_text_change.is_some())
                {
                    changed_text = Some(data.editor.text().to_owned());
                }
            } else {
                n.dirty.insert(DirtyFlags::PAINT);
            }
        }
        if text_mutated {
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
    }

    fn dispatch_shortcut(&self, focused: Option<NodeId>, key: Key, modifiers: Modifiers) -> bool {
        let modal_root = self.active_modal();
        let mut cur = focused;
        while let Some(cid) = cur {
            let Some(n) = self.node(cid) else { break };
            if let Some(cb) = n.rare.as_deref().and_then(|r| r.on_shortcut.clone())
                && self.run_in_node_scope(cid, || cb(key, modifiers))
            {
                return true;
            }
            if modal_root == Some(cid) {
                return false;
            }
            cur = n.parent;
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
        out: &mut Vec<(NodeId, KeyCallback)>,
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
        if let NodeContent::VirtualList(vl) = &n.content {
            for &(idx, _) in &vl.last_positions {
                if let Some(&cid) = vl.visible_slots.get(&idx) {
                    self.collect_shortcut_handlers(cid, false, out);
                }
            }
        } else {
            for &cid in &n.children {
                self.collect_shortcut_handlers(cid, false, out);
            }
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
            self.run_in_node_scope(fid, || cb(&txt));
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
            self.run_in_node_scope(fid, || cb(&updated));
        }
        true
    }
}
