//! Fine-grained reactive node patches, patch queue, and patch application pass on [`Scene`].

use std::cell::RefCell;
use std::rc::Rc;

use iney_math::{Color, Point, Transform2D};
use iney_platform::CursorShape;
use iney_reactive::{ScopeId, dispose_scope, with_scope};
use iney_render::Brush;
use iney_text::{RichText, RichTextPalette};

use super::{DirtyFlags, ImageFrame, NodeContent, Scene};
use crate::NodeId;
use crate::style::{OverlayKind, ScrollDirection, Style};

/// Queued fine-grained reactive patch applied right before layout/paint without `RefCell` conflicts.
pub enum NodePatch {
    SetVisible(NodeId, bool),
    SetText(NodeId, String),
    SetRichText(NodeId, RichText),
    SetRichPalette(NodeId, RichTextPalette),
    SetTextColor(NodeId, Color),
    SetSelectionColor(NodeId, Color),
    SetBg(NodeId, Option<Brush>),
    SetHoverBg(NodeId, Option<Brush>),
    SetActiveBg(NodeId, Option<Brush>),
    SetDropBg(NodeId, Option<Brush>),
    SetBorder(NodeId, Color, f32),
    SetOpacity(NodeId, f32),
    SetTransform(NodeId, Transform2D),
    SetFocusRing(NodeId, Color),
    SetModalScrim(NodeId, Color),
    SetVirtualCount(NodeId, usize),
    ScrollVirtualToBottom(NodeId),
    ScrollVirtualToIndex(NodeId, usize),
    ScrollVirtualToOffset(NodeId, f32),
    SetVirtualEstimatedHeight(NodeId, f32),
    ScrollChildIntoView(NodeId, usize),
    ClearTextInput(NodeId),
    SetStyleFn(NodeId, Box<dyn FnOnce(&mut Style)>),
    SetAnchorPoint(NodeId, Point),
    SetAnchorNode(NodeId, Option<NodeId>),
    RebuildVirtualVisible(NodeId),
    RefreshVirtualVisible(NodeId),
    RefreshVirtualIndices(NodeId, Vec<usize>),
    SetImage(NodeId, ImageFrame),
    InvalidateCanvas(NodeId),
    SetInvalid(NodeId, bool),
    SetDisabled(NodeId, bool),
    SetCursor(NodeId, CursorShape),
    Focus(NodeId),
    Blur(NodeId),
    ReplaceChildren(NodeId, ScopeId, Vec<crate::builder::View>),
}

impl std::fmt::Debug for NodePatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SetVisible(id, v) => f.debug_tuple("SetVisible").field(id).field(v).finish(),
            Self::SetText(id, s) => f.debug_tuple("SetText").field(id).field(s).finish(),
            Self::SetRichText(id, r) => f
                .debug_tuple("SetRichText")
                .field(id)
                .field(&r.text.len())
                .finish(),
            Self::SetRichPalette(id, _) => f.debug_tuple("SetRichPalette").field(id).finish(),
            Self::SetTextColor(id, c) => f.debug_tuple("SetTextColor").field(id).field(c).finish(),
            Self::SetSelectionColor(id, c) => f
                .debug_tuple("SetSelectionColor")
                .field(id)
                .field(c)
                .finish(),
            Self::SetBg(id, b) => f.debug_tuple("SetBg").field(id).field(b).finish(),
            Self::SetHoverBg(id, b) => f.debug_tuple("SetHoverBg").field(id).field(b).finish(),
            Self::SetActiveBg(id, b) => f.debug_tuple("SetActiveBg").field(id).field(b).finish(),
            Self::SetDropBg(id, b) => f.debug_tuple("SetDropBg").field(id).field(b).finish(),
            Self::SetBorder(id, c, w) => f
                .debug_tuple("SetBorder")
                .field(id)
                .field(c)
                .field(w)
                .finish(),
            Self::SetOpacity(id, a) => f.debug_tuple("SetOpacity").field(id).field(a).finish(),
            Self::SetTransform(id, t) => f.debug_tuple("SetTransform").field(id).field(t).finish(),
            Self::SetFocusRing(id, c) => f.debug_tuple("SetFocusRing").field(id).field(c).finish(),
            Self::SetModalScrim(id, c) => {
                f.debug_tuple("SetModalScrim").field(id).field(c).finish()
            }
            Self::SetVirtualCount(id, n) => {
                f.debug_tuple("SetVirtualCount").field(id).field(n).finish()
            }
            Self::ScrollVirtualToBottom(id) => {
                f.debug_tuple("ScrollVirtualToBottom").field(id).finish()
            }
            Self::ScrollVirtualToIndex(id, idx) => f
                .debug_tuple("ScrollVirtualToIndex")
                .field(id)
                .field(idx)
                .finish(),
            Self::ScrollVirtualToOffset(id, y) => f
                .debug_tuple("ScrollVirtualToOffset")
                .field(id)
                .field(y)
                .finish(),
            Self::SetVirtualEstimatedHeight(id, h) => f
                .debug_tuple("SetVirtualEstimatedHeight")
                .field(id)
                .field(h)
                .finish(),
            Self::ScrollChildIntoView(id, idx) => f
                .debug_tuple("ScrollChildIntoView")
                .field(id)
                .field(idx)
                .finish(),
            Self::ClearTextInput(id) => f.debug_tuple("ClearTextInput").field(id).finish(),
            Self::SetStyleFn(id, _) => f.debug_tuple("SetStyleFn").field(id).finish(),
            Self::SetAnchorPoint(id, p) => {
                f.debug_tuple("SetAnchorPoint").field(id).field(p).finish()
            }
            Self::SetAnchorNode(id, a) => {
                f.debug_tuple("SetAnchorNode").field(id).field(a).finish()
            }
            Self::RebuildVirtualVisible(id) => {
                f.debug_tuple("RebuildVirtualVisible").field(id).finish()
            }
            Self::RefreshVirtualVisible(id) => {
                f.debug_tuple("RefreshVirtualVisible").field(id).finish()
            }
            Self::RefreshVirtualIndices(id, indices) => f
                .debug_tuple("RefreshVirtualIndices")
                .field(id)
                .field(&indices.len())
                .finish(),
            Self::SetImage(id, frame) => f
                .debug_struct("SetImage")
                .field("id", id)
                .field("w", &frame.width)
                .field("h", &frame.height)
                .finish(),
            Self::InvalidateCanvas(id) => f.debug_tuple("InvalidateCanvas").field(id).finish(),
            Self::SetInvalid(id, inv) => f.debug_tuple("SetInvalid").field(id).field(inv).finish(),
            Self::SetDisabled(id, dis) => {
                f.debug_tuple("SetDisabled").field(id).field(dis).finish()
            }
            Self::SetCursor(id, cur) => f.debug_tuple("SetCursor").field(id).field(cur).finish(),
            Self::Focus(id) => f.debug_tuple("Focus").field(id).finish(),
            Self::Blur(id) => f.debug_tuple("Blur").field(id).finish(),
            Self::ReplaceChildren(id, _, children) => f
                .debug_struct("ReplaceChildren")
                .field("id", id)
                .field("children", &children.len())
                .finish(),
        }
    }
}

/// Thread-safe-free single-thread patch queue fed by `iney_reactive::Effect`s.
#[derive(Default, Clone)]
pub struct PatchQueue {
    inner: Rc<RefCell<Vec<NodePatch>>>,
}

impl std::fmt::Debug for PatchQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatchQueue")
            .field("pending", &self.inner.borrow().len())
            .finish()
    }
}

impl PatchQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, patch: NodePatch) {
        self.inner.borrow_mut().push(patch);
    }

    pub fn is_empty(&self) -> bool {
        self.inner.borrow().is_empty()
    }

    pub fn drain(&self) -> Vec<NodePatch> {
        std::mem::take(&mut *self.inner.borrow_mut())
    }
}

impl Scene {
    /// Applies all queued reactive patches emitted by `iney_reactive::Effect`s, looping up to
    /// 8 passes so patches emitted by `post_mount` inside `ReplaceChildren` settle in the same frame.
    pub fn apply_patches(&mut self) -> u32 {
        let mut count = 0_u32;
        for _ in 0..8 {
            let mut patches = self.patches.drain();
            if patches.is_empty() {
                break;
            }
            // Coalesce superseded `ReplaceChildren(id, ..)` patches for the same container in one
            // pass so intermediate unmounted subtrees are never mounted only to be destroyed.
            let replace_count = patches
                .iter()
                .filter(|p| matches!(p, NodePatch::ReplaceChildren(..)))
                .count();
            if replace_count > 1 {
                let mut seen_replace: Vec<NodeId> = Vec::with_capacity(replace_count);
                let mut keep = vec![true; patches.len()];
                for idx in (0..patches.len()).rev() {
                    if let NodePatch::ReplaceChildren(id, _, _) = &patches[idx] {
                        if seen_replace.contains(id) {
                            keep[idx] = false;
                        } else {
                            seen_replace.push(*id);
                        }
                    }
                }
                for (idx, patch) in patches.drain(..).enumerate() {
                    if keep[idx] {
                        count += 1;
                        self.needs_redraw = true;
                        self.apply_single_patch(patch);
                    } else if let NodePatch::ReplaceChildren(_, child_scope, views) = patch {
                        drop(views);
                        iney_reactive::dispose_scope(child_scope);
                    }
                }
            } else {
                for patch in patches {
                    count += 1;
                    self.needs_redraw = true;
                    self.apply_single_patch(patch);
                }
            }
        }
        self.dirty_node_count = count;
        count
    }

    fn apply_single_patch(&mut self, patch: NodePatch) {
        match patch {
            NodePatch::SetVisible(id, vis) => {
                let was_modal = self
                    .node(id)
                    .is_some_and(|n| matches!(n.style.overlay(), OverlayKind::ModalDialog { .. }));
                let changed = if let Some(n) = self.node_mut(id)
                    && n.is_visible() != vis
                {
                    n.set_visible(vis);
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                    true
                } else {
                    false
                };
                if changed {
                    if !vis
                        && let Some(fid) = self.focused_node
                        && self.is_descendant_or_eq(fid, id)
                    {
                        self.set_focus(None, false);
                    }
                    if was_modal {
                        if vis {
                            if let Some(prev) = self.focused_node {
                                self.focus_return_stack.push(prev);
                            }
                            if !self.focus_first_inside(id) {
                                self.set_focus(None, false);
                            }
                        } else {
                            while let Some(prev) = self.focus_return_stack.pop() {
                                if self.is_node_interactive_in_tree(prev) {
                                    self.set_focus(Some(prev), self.keyboard_navigation);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            NodePatch::SetText(id, next) => {
                if let Some(n) = self.node_mut(id) {
                    match &mut n.content {
                        NodeContent::Text(data) if data.text != next => {
                            data.text = next;
                            data.clear_selection();
                            data.cached = None;
                            data.cached_width = -1.0;
                            n.dirty = DirtyFlags::ALL;
                            self.layout_dirty = true;
                        }
                        NodeContent::TextInput(data) if data.editor.text() != next => {
                            data.editor.set_text(next);
                            data.cached = None;
                            data.cached_width = -1.0;
                            n.dirty = DirtyFlags::ALL;
                            self.layout_dirty = true;
                        }
                        _ => {}
                    }
                }
            }
            NodePatch::SetRichText(id, next) => {
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::RichText(data) = &mut n.content
                    && data.rich != next
                {
                    data.rich = next;
                    data.clear_selection();
                    data.revealed_spoilers.clear();
                    data.hovered_link = None;
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::SetRichPalette(id, palette) => {
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::RichText(data) = &mut n.content
                    && data.palette != palette
                {
                    data.palette = palette;
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::SetTextColor(id, color) => {
                if let Some(n) = self.node_mut(id) {
                    match &mut n.content {
                        NodeContent::Text(data) if data.style.color != color => {
                            data.style.color = color;
                            n.dirty.insert(DirtyFlags::PAINT);
                        }
                        NodeContent::RichText(data)
                            if data.style.color != color || data.palette.text != color =>
                        {
                            data.style.color = color;
                            data.palette.text = color;
                            data.cached = None;
                            data.cached_width = -1.0;
                            n.dirty = DirtyFlags::ALL;
                            self.layout_dirty = true;
                        }
                        NodeContent::TextInput(data) if data.style.color != color => {
                            data.style.color = color;
                            n.dirty.insert(DirtyFlags::PAINT);
                        }
                        _ => {}
                    }
                }
            }
            NodePatch::SetSelectionColor(id, color) => {
                if let Some(n) = self.node_mut(id) {
                    match &mut n.content {
                        NodeContent::Text(data) => {
                            data.selection_color = color;
                            n.dirty.insert(DirtyFlags::PAINT);
                        }
                        NodeContent::RichText(data) => {
                            data.palette.selection = color;
                            n.dirty.insert(DirtyFlags::PAINT);
                        }
                        NodeContent::TextInput(data) => {
                            data.selection_color = color;
                            n.dirty.insert(DirtyFlags::PAINT);
                        }
                        _ => {}
                    }
                }
            }
            NodePatch::SetBg(id, bg) => {
                if let Some(n) = self.node_mut(id)
                    && n.style.background() != bg
                {
                    n.style.set_background(bg);
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetHoverBg(id, bg) => {
                if let Some(n) = self.node_mut(id) {
                    n.rare_mut().hover_bg = bg;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetActiveBg(id, bg) => {
                if let Some(n) = self.node_mut(id) {
                    n.rare_mut().active_bg = bg;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetDropBg(id, bg) => {
                if let Some(n) = self.node_mut(id) {
                    n.rare_mut().drop_bg = bg;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetBorder(id, color, width) => {
                if let Some(n) = self.node_mut(id)
                    && (n.style.border_color != color
                        || (n.style.border_width - width).abs() > 1e-4)
                {
                    n.style.border_color = color;
                    n.style.border_width = width;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetOpacity(id, opacity) => {
                if let Some(n) = self.node_mut(id)
                    && (n.style.opacity - opacity).abs() > 1e-5
                {
                    n.style.opacity = opacity;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetTransform(id, transform) => {
                if let Some(n) = self.node_mut(id)
                    && n.style.transform() != transform
                {
                    n.style.extras_mut().transform = transform;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetFocusRing(id, color) => {
                if let Some(n) = self.node_mut(id)
                    && n.style.focus_ring_color() != Some(color)
                {
                    n.style.set_focus_ring_color(Some(color));
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetModalScrim(id, next_scrim) => {
                if let Some(n) = self.node_mut(id)
                    && matches!(n.style.overlay(), OverlayKind::ModalDialog { .. })
                    && let OverlayKind::ModalDialog { scrim, .. } =
                        &mut n.style.extras_mut().overlay
                {
                    *scrim = next_scrim;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetVirtualCount(id, item_count) => {
                let rect_h = self.node_rect(id).height();
                let vh = if rect_h > 1.0 { rect_h } else { 400.0 };
                if let Some(n) = self.node_mut(id) {
                    if let NodeContent::VirtualList(vl) = &mut n.content {
                        vl.state.set_item_count(item_count, vh);
                    }
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::ScrollVirtualToBottom(id) => {
                let rect_h = self.node_rect(id).height();
                let vh = if rect_h > 1.0 { rect_h } else { 400.0 };
                let mut scroll_cb = None;
                let mut dist_cb = None;
                let mut scroll_y_val = 0.0_f32;
                if let Some(n) = self.node_mut(id) {
                    if let NodeContent::VirtualList(vl) = &mut n.content {
                        vl.state.scroll_to_bottom(vh);
                        scroll_y_val = vl.state.estimated_scroll_y();
                        vl.last_reported_scroll_y = scroll_y_val;
                        scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                        dist_cb.clone_from(&vl.on_scroll_bottom_distance);
                    }
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
                if let Some(cb) = dist_cb {
                    self.run_in_node_scope(id, || cb(0.0));
                }
                if let Some(cb) = scroll_cb {
                    self.run_in_node_scope(id, || cb(ScrollDirection::Down, scroll_y_val));
                }
            }
            NodePatch::ScrollVirtualToIndex(id, index) => {
                let rect_h = self.node_rect(id).height();
                let vh = if rect_h > 1.0 { rect_h } else { 400.0 };
                let mut scroll_cb = None;
                let mut dist_cb = None;
                let mut dist_val = 0.0_f32;
                let mut scroll_y_val = 0.0_f32;
                let mut moved = false;
                if let Some(n) = self.node_mut(id) {
                    if let NodeContent::VirtualList(vl) = &mut n.content {
                        let prev_anchor = vl.state.anchor_index;
                        let prev_offset = vl.state.anchor_offset;
                        vl.state.scroll_to_index(index, vh);
                        moved = vl.state.anchor_index != prev_anchor
                            || (vl.state.anchor_offset - prev_offset).abs() > 0.01;
                        if moved {
                            scroll_y_val = vl.state.estimated_scroll_y();
                            vl.last_reported_scroll_y = scroll_y_val;
                            scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                            if vl.on_scroll_bottom_distance.is_some() {
                                dist_val = vl.state.distance_from_bottom(vh);
                                dist_cb.clone_from(&vl.on_scroll_bottom_distance);
                            }
                        }
                    }
                    if moved {
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                }
                if let Some(cb) = dist_cb {
                    self.run_in_node_scope(id, || cb(dist_val));
                }
                if let Some(cb) = scroll_cb {
                    self.run_in_node_scope(id, || cb(ScrollDirection::Idle, scroll_y_val));
                }
            }
            NodePatch::ScrollVirtualToOffset(id, offset_y) => {
                let rect_h = self.node_rect(id).height();
                let vh = if rect_h > 1.0 { rect_h } else { 400.0 };
                let mut scroll_cb = None;
                let mut dist_cb = None;
                let mut dist_val = 0.0_f32;
                let mut scroll_y_val = 0.0_f32;
                let mut moved = false;
                if let Some(n) = self.node_mut(id) {
                    if let NodeContent::VirtualList(vl) = &mut n.content {
                        let prev_anchor = vl.state.anchor_index;
                        let prev_offset = vl.state.anchor_offset;
                        vl.state.scroll_to_offset(offset_y, vh);
                        moved = vl.state.anchor_index != prev_anchor
                            || (vl.state.anchor_offset - prev_offset).abs() > 0.01;
                        if moved {
                            scroll_y_val = vl.state.estimated_scroll_y();
                            vl.last_reported_scroll_y = scroll_y_val;
                            scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                            if vl.on_scroll_bottom_distance.is_some() {
                                dist_val = vl.state.distance_from_bottom(vh);
                                dist_cb.clone_from(&vl.on_scroll_bottom_distance);
                            }
                        }
                    }
                    if moved {
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                }
                if let Some(cb) = dist_cb {
                    self.run_in_node_scope(id, || cb(dist_val));
                }
                if let Some(cb) = scroll_cb {
                    self.run_in_node_scope(id, || cb(ScrollDirection::Idle, scroll_y_val));
                }
            }
            NodePatch::SetVirtualEstimatedHeight(id, item_h) => {
                let mut scroll_cb = None;
                let mut scroll_y_val = 0.0_f32;
                let old_slots: Vec<NodeId> = if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList(vl) = &mut n.content
                {
                    vl.state.set_estimated_height(item_h);
                    scroll_y_val = vl.state.estimated_scroll_y();
                    vl.last_reported_scroll_y = scroll_y_val;
                    scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                    vl.visible_slots.drain().map(|(_, cid)| cid).collect()
                } else {
                    Vec::new()
                };
                for cid in old_slots {
                    self.remove_subtree_detached(cid);
                }
                if let Some(n) = self.node_mut(id) {
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
                if let Some(cb) = scroll_cb {
                    self.run_in_node_scope(id, || cb(ScrollDirection::Idle, scroll_y_val));
                }
            }
            NodePatch::ScrollChildIntoView(id, child_idx) => {
                if let Some(n) = self.node_mut(id) {
                    n.scroll_mut().set_pending_scroll_child(Some(child_idx));
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::ClearTextInput(id) => {
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::TextInput(data) = &mut n.content
                {
                    data.editor.clear();
                    data.cached = None;
                    data.cached_width = -1.0;
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::SetStyleFn(id, f) => {
                let (mutated, hidden_now, is_overlay) = if let Some(n) = self.node_mut(id) {
                    let was_displayed = n.is_displayed();
                    f(&mut n.style);
                    n.dirty = DirtyFlags::ALL;
                    (
                        true,
                        was_displayed && !n.is_displayed(),
                        !matches!(n.style.overlay(), OverlayKind::None),
                    )
                } else {
                    (false, false, false)
                };
                if is_overlay && !self.overlay_nodes.contains(&id) {
                    self.overlay_nodes.push(id);
                }
                if mutated {
                    self.layout_dirty = true;
                }
                if hidden_now
                    && let Some(fid) = self.focused_node
                    && self.is_descendant_or_eq(fid, id)
                {
                    self.set_focus(None, false);
                }
            }
            NodePatch::SetAnchorPoint(id, pt) => {
                if let Some(n) = self.node_mut(id)
                    && matches!(n.style.overlay(), OverlayKind::Popover { .. })
                    && let OverlayKind::Popover { anchor_point, .. } =
                        &mut n.style.extras_mut().overlay
                {
                    *anchor_point = iney_math::OptPoint::some(pt);
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::SetAnchorNode(id, target) => {
                if let Some(n) = self.node_mut(id)
                    && matches!(n.style.overlay(), OverlayKind::Popover { .. })
                    && let OverlayKind::Popover { anchor, .. } = &mut n.style.extras_mut().overlay
                {
                    *anchor = target;
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::RebuildVirtualVisible(id) => {
                let old_slots: Vec<NodeId> = if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList(vl) = &mut n.content
                {
                    if !vl.state.reverse_anchor {
                        vl.state.anchor_index = 0;
                        vl.state.anchor_offset = 0.0;
                        vl.state.pinned_to_bottom = false;
                    }
                    vl.visible_slots.drain().map(|(_, cid)| cid).collect()
                } else {
                    Vec::new()
                };
                for cid in old_slots {
                    self.remove_subtree_detached(cid);
                }
                if let Some(n) = self.node_mut(id) {
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::RefreshVirtualVisible(id) => {
                let old_slots: Vec<NodeId> = if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList(vl) = &mut n.content
                {
                    vl.visible_slots.drain().map(|(_, cid)| cid).collect()
                } else {
                    Vec::new()
                };
                for cid in old_slots {
                    self.remove_subtree_detached(cid);
                }
                if let Some(n) = self.node_mut(id) {
                    n.dirty = DirtyFlags::ALL;
                    self.layout_dirty = true;
                }
            }
            NodePatch::RefreshVirtualIndices(id, indices) => {
                let removed: Vec<NodeId> = if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList(vl) = &mut n.content
                {
                    indices
                        .into_iter()
                        .filter_map(|idx| vl.visible_slots.remove(&idx))
                        .collect()
                } else {
                    Vec::new()
                };
                if !removed.is_empty() {
                    for cid in removed {
                        self.remove_subtree_detached(cid);
                    }
                    if let Some(n) = self.node_mut(id) {
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                }
            }
            NodePatch::SetImage(id, frame) => {
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::Image(img) = &mut n.content
                {
                    img.width = frame.width;
                    img.height = frame.height;
                    img.rgba = frame.rgba;
                    if img.has_valid_pixels() {
                        img.dirty = true;
                    } else {
                        img.atlas_slot = None;
                        img.dirty = false;
                    }
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::InvalidateCanvas(id) => {
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::Canvas(c) = &mut n.content
                {
                    c.dirty = true;
                    n.dirty.insert(DirtyFlags::PAINT);
                }
            }
            NodePatch::SetInvalid(id, inv) => {
                if let Some(n) = self.node_mut(id) {
                    n.semantics.set_invalid(inv);
                }
            }
            NodePatch::SetDisabled(id, disabled) => {
                let clear_focus = if let Some(n) = self.node_mut(id) {
                    n.semantics.set_disabled(disabled);
                    n.dirty.insert(DirtyFlags::PAINT);
                    disabled && self.focused_node == Some(id)
                } else {
                    false
                };
                if clear_focus {
                    self.set_focus(None, false);
                }
            }
            NodePatch::SetCursor(id, cursor) => {
                if let Some(n) = self.node_mut(id) {
                    n.cursor = cursor;
                }
            }
            NodePatch::Focus(id) => {
                if self.is_node_interactive_in_tree(id) {
                    self.set_focus(Some(id), false);
                }
            }
            NodePatch::Blur(id) => {
                if self.focused_node == Some(id) {
                    self.set_focus(None, false);
                }
            }
            NodePatch::ReplaceChildren(id, next_scope, views) => {
                let existing = self.node_mut(id).map(|n| {
                    let old_children = std::mem::take(&mut n.children);
                    let old_scope = n.rare_mut().dynamic_children_scope.replace(next_scope);
                    n.dirty = DirtyFlags::ALL;
                    (old_children, old_scope)
                });
                if let Some((old_children, old_scope)) = existing {
                    for cid in old_children {
                        self.remove_subtree_detached(cid);
                    }
                    if let Some(prev_sc) = old_scope {
                        dispose_scope(prev_sc);
                    }
                    with_scope(next_scope, || {
                        for view in views {
                            let cid = view.mount(self);
                            self.add_child(id, cid);
                        }
                    });
                    self.layout_dirty = true;
                } else {
                    dispose_scope(next_scope);
                }
            }
        }
    }
}
