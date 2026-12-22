//! Keyboard focus management, focus-visible ring state, and sequential Tab traversal.

use super::super::{DirtyFlags, NodeContent, Scene};
use crate::NodeId;
use crate::style::OverlayKind;

impl Scene {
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
        let focus_cb = if let Some(next) = target
            && let Some(n) = self.node_mut(next)
        {
            n.interaction.set_focused(true);
            n.interaction.set_focus_visible(focus_visible);
            n.rare.as_deref().and_then(|r| r.on_focus.clone())
        } else {
            None
        };
        if let Some(cb) = blur_cb {
            if let Some(prev) = prev_focused {
                self.run_in_node_scope(prev, || cb());
            } else {
                cb();
            }
        }
        if let Some(cb) = focus_cb {
            if let Some(next) = target {
                self.run_in_node_scope(next, || cb(focus_visible));
            } else {
                cb(focus_visible);
            }
        }
        self.needs_redraw = true;
    }

    pub(super) fn find_focusable_ancestor(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let n = self.node(id)?;
            if n.semantics.focusable() && !n.semantics.disabled() {
                return Some(id);
            }
            if !matches!(n.style.overlay(), OverlayKind::None) {
                return None;
            }
            id = n.parent?;
        }
    }

    pub(in crate::scene) fn focus_first_inside(&mut self, container: NodeId) -> bool {
        let mut list = Vec::new();
        self.collect_focusables(container, &mut list, true);
        let preferred = list
            .iter()
            .copied()
            .find(|&id| self.node(id).is_some_and(|n| n.semantics.autofocus()))
            .or_else(|| list.first().copied());
        if let Some(target) = preferred {
            self.set_focus(Some(target), self.keyboard_navigation);
            true
        } else {
            false
        }
    }

    pub(super) fn move_focus_tab(&mut self, reverse: bool) {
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
