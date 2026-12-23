//! Hit-testing, top-layer overlay queries/dismissal, coordinate transforms, and cursor resolution.

mod click;
mod drag;
mod focus;
mod keyboard;
mod pointer;
mod touch;

use iney_math::Point;
use iney_platform::CursorShape;

use super::paint::effective_node_transform;
use super::{DirtyFlags, NodeContent, Scene};
use crate::style::{Overflow, OverlayKind};
use crate::{NodeId, Role};

impl Scene {
    #[inline]
    fn has_any_displayed_overlay(&self) -> bool {
        self.overlay_nodes
            .iter()
            .any(|&id| self.node(id).is_some_and(super::SceneNode::is_displayed))
    }

    /// Returns the topmost open modal dialog (if any) — when present, the base tree is `inert`.
    pub fn active_modal(&self) -> Option<NodeId> {
        if !self.has_any_displayed_overlay() {
            return None;
        }
        if !self.layout_dirty {
            for &id in self.displayed_overlays.iter().rev() {
                if let Some(n) = self.node(id)
                    && n.is_displayed()
                    && matches!(n.style.overlay(), OverlayKind::ModalDialog { .. })
                {
                    return Some(id);
                }
            }
            return None;
        }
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
    pub(super) fn visible_overlays(&self) -> Vec<NodeId> {
        if !self.has_any_displayed_overlay() {
            return Vec::new();
        }
        if !self.layout_dirty {
            return self
                .displayed_overlays
                .iter()
                .copied()
                .filter(|&id| self.node(id).is_some_and(super::SceneNode::is_displayed))
                .collect();
        }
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
        if let NodeContent::VirtualList(vl) = &n.content {
            for &(idx, _) in &vl.last_positions {
                if let Some(&cid) = vl.visible_slots.get(&idx) {
                    self.find_overlays(cid, cb);
                }
            }
        } else {
            for &cid in &n.children {
                self.find_overlays(cid, cb);
            }
        }
    }

    /// Dismisses a top-layer overlay via its `on_dismiss` callback, or hides it directly
    /// while updating layout dirtiness and cleaning up/restoring focus.
    pub(super) fn dismiss_overlay(&mut self, ov: NodeId) {
        let info = self.node(ov).map(|n| {
            (
                matches!(n.style.overlay(), OverlayKind::ModalDialog { .. }),
                n.rare.as_deref().and_then(|r| r.on_dismiss.clone()),
            )
        });
        let Some((is_modal, cb)) = info else {
            return;
        };
        if let Some(cb) = cb {
            self.run_in_node_scope(ov, || cb());
            return;
        }
        let changed = if let Some(n) = self.node_mut(ov)
            && n.is_visible()
        {
            n.set_visible(false);
            n.dirty = DirtyFlags::ALL;
            self.layout_dirty = true;
            true
        } else {
            false
        };
        if changed {
            if let Some(fid) = self.focused_node
                && self.is_descendant_or_eq(fid, ov)
            {
                self.set_focus(None, false);
            }
            if is_modal {
                while let Some(prev) = self.focus_return_stack.pop() {
                    if self.is_node_interactive_in_tree(prev) {
                        self.set_focus(Some(prev), self.keyboard_navigation);
                        break;
                    }
                }
            }
        }
    }

    /// Hit-tests `point` respecting top-layer overlays, modal `inert` trapping, and `hit_slop`.
    pub fn hit_test(&self, point: Point) -> Option<NodeId> {
        if self.has_any_displayed_overlay() {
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
        }
        let root = self.root?;
        self.hit_test_subtree(root, point)
    }

    /// Returns `true` if `candidate` equals `ancestor` or descends from it.
    pub(in crate::scene) fn is_descendant_or_eq(
        &self,
        mut candidate: NodeId,
        ancestor: NodeId,
    ) -> bool {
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

    /// Returns `true` iff `id` is alive, not disabled, and every ancestor up to root is alive,
    /// displayed, non-inert, non-transparent, and not blocked behind an active modal dialog.
    pub(in crate::scene) fn is_node_interactive_in_tree(&self, id: NodeId) -> bool {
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
            if !n.is_displayed()
                || n.semantics.inert()
                || n.style.opacity <= 0.005
                || (cid == id && n.semantics.disabled())
            {
                return false;
            }
            cur = n.parent;
        }
        true
    }

    /// Maps a viewport/world point into the untransformed layout coordinate space of `id`.
    ///
    /// Stops walking at top-layer overlay roots because overlays are painted and hit-tested
    /// directly in viewport coordinates, detached from outer ancestor transforms.
    pub(super) fn world_to_local(&self, id: NodeId, mut point: Point) -> Point {
        // Stack-allocated fast path: collect ONLY ancestors carrying a non-identity 2D transform
        // (99%+ of nodes have zero transformed ancestors -> zero heap allocation!).
        let mut stack_buf = [id; 32];
        let mut stack_len = 0_usize;
        let mut overflow: Option<Vec<NodeId>> = None;
        let mut cur = Some(id);
        while let Some(cid) = cur {
            let Some(n) = self.node(cid) else {
                break;
            };
            if !n.style.transform().is_identity() {
                if let Some(ref mut vec) = overflow {
                    vec.push(cid);
                } else if stack_len < stack_buf.len() {
                    stack_buf[stack_len] = cid;
                    stack_len += 1;
                } else {
                    let mut v = Vec::with_capacity(64);
                    v.extend_from_slice(&stack_buf);
                    v.push(cid);
                    overflow = Some(v);
                }
            }
            if !matches!(n.style.overlay(), OverlayKind::None) {
                break;
            }
            cur = n.parent;
        }
        let slice: &[NodeId] = match &overflow {
            Some(v) => v.as_slice(),
            None => &stack_buf[..stack_len],
        };
        for &cid in slice.iter().rev() {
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

    pub(super) fn hit_test_subtree(&self, id: NodeId, point: Point) -> Option<NodeId> {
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
            for &(idx, _) in vl.last_positions.iter().rev() {
                if let Some(&cid) = vl.visible_slots.get(&idx)
                    && let Some(hit) = self.hit_test_subtree(cid, local_point)
                {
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

    pub(super) fn ancestor_chain(&self, start: Option<NodeId>) -> Vec<NodeId> {
        let mut chain = Vec::new();
        let mut cur = start;
        while let Some(id) = cur {
            chain.push(id);
            cur = self.node(id).and_then(|n| n.parent);
        }
        chain
    }

    pub(super) fn resolve_cursor_for_chain(&self, chain: &[NodeId]) -> CursorShape {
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
}
