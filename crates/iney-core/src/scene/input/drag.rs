//! Internal UI drag-and-drop and external OS file drag-and-drop routing.

use std::path::PathBuf;

use iney_math::Point;

use super::super::{DirtyFlags, Scene};
use crate::NodeId;

impl Scene {
    pub(super) fn find_drop_target_for_kind(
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

    pub(in crate::scene) fn set_drop_hover_target(
        &mut self,
        prev: Option<NodeId>,
        next: Option<NodeId>,
        is_file: bool,
    ) {
        if prev == next {
            return;
        }
        let leave_cb = prev.and_then(|id| {
            let n = self.node_mut(id)?;
            n.interaction.set_drop_hovered(false);
            n.dirty.insert(DirtyFlags::PAINT);
            n.rare.as_deref().and_then(|r| {
                let cb = if is_file {
                    r.on_file_drag_over.clone()
                } else {
                    r.on_drop_hover.clone()
                };
                cb.map(|f| (id, f))
            })
        });
        let enter_cb = next.and_then(|id| {
            let n = self.node_mut(id)?;
            n.interaction.set_drop_hovered(true);
            n.dirty.insert(DirtyFlags::PAINT);
            n.rare.as_deref().and_then(|r| {
                let cb = if is_file {
                    r.on_file_drag_over.clone()
                } else {
                    r.on_drop_hover.clone()
                };
                cb.map(|f| (id, f))
            })
        });
        if let Some((id, cb)) = leave_cb {
            self.run_in_node_scope(id, || cb(false));
        }
        if let Some((id, cb)) = enter_cb {
            self.run_in_node_scope(id, || cb(true));
        }
        self.needs_redraw = true;
    }

    /// Cancels an in-flight internal UI drag-and-drop operation cleanly.
    pub fn cancel_ui_drag(&mut self) {
        self.pending_ui_drag = None;
        if let Some(drag) = self.active_ui_drag.take() {
            self.set_drop_hover_target(drag.hovered_target, None, false);
            for id in std::mem::take(&mut self.pressed_chain) {
                if let Some(n) = self.node_mut(id) {
                    n.interaction.set_pressed(false);
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            self.pressed_node = None;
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
}
