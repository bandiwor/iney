//! Flat arena scene graph, single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`,
//! `TopLayer` + `AnchorPositioning`, `VirtualList`), hit-testing, focus, accessibility, and paint.

mod canvas;
mod content;
mod input;
mod layout;
mod paint;
mod patch;
mod types;

use std::cell::Cell;
use std::num::NonZeroU32;
use std::time::Instant;

use iney_math::{Edges, Point, Rect, Size, Vec2};
use iney_platform::{CursorShape, DecorationMode, Modifiers, SystemPreferences};
use iney_reactive::{ScopeId, Signal, create_signal, dispose_scope, with_scope};

use crate::style::Style;
use crate::{LivePoliteness, NodeId, next_generation};

pub use canvas::{CanvasCallback, CanvasContext, CanvasNodeData};
pub use content::{
    ImageFrame, ImageNodeData, NodeContent, NodeRare, RichTextNodeData, ScrollState, TextInputData,
    TextNodeData, VirtualListData,
};
pub use patch::{NodePatch, PatchQueue};
pub use types::{
    A11yText, ClickCallback, ContainerStyleFn, DirtyFlags, DragPayload, DragPayloadFn,
    DropCallback, FileDropCallback, FocusCallback, HoverCallback, ImeCallback, InteractionState,
    KeyCallback, KeyContext, KeyEvent, KeyEventCallback, LayoutSizeCallback, LiveAnnouncement,
    PasteCallback, PointCallback, PointerDownEvent, PointerDownEventCallback, PointerModsCallback,
    PointerRectCallback, ScrollStateCallback, Semantics, TextCallback, VirtualItemBuilder,
    WheelCallback, WheelEvent, WindowCommand, WindowCommandQueue,
};

use types::{ActiveTouch, ActiveUiDrag};

const NODE_ALIVE: u8 = 1 << 0;
const NODE_VISIBLE: u8 = 1 << 1;

/// Compact 192-byte (exact 3 cache-line) node stored inside the contiguous scene arena
/// (down from ~1,300 B). Bounding boxes live in parallel `SoA` `Scene::rects` (4 rects/cache line).
pub struct SceneNode {
    pub style: Style,
    pub children: Vec<NodeId>,
    pub content: NodeContent,
    pub semantics: Semantics,
    pub parent: Option<NodeId>,
    pub rare: Option<Box<NodeRare>>,
    pub generation: NonZeroU32,
    flags: u8,
    pub interaction: InteractionState,
    pub cursor: CursorShape,
    pub dirty: DirtyFlags,
}

const _: () = {
    assert!(size_of::<InteractionState>() == 1);
    assert!(size_of::<Semantics>() == 16);
    assert!(size_of::<NodeContent>() == 16);
    assert!(size_of::<Option<Box<NodeRare>>>() == 8);
    assert!(size_of::<SceneNode>() == 192);
};

impl SceneNode {
    #[inline]
    pub const fn is_alive(&self) -> bool {
        (self.flags & NODE_ALIVE) != 0
    }

    #[inline]
    pub fn set_alive(&mut self, v: bool) {
        if v {
            self.flags |= NODE_ALIVE;
        } else {
            self.flags &= !NODE_ALIVE;
        }
    }

    #[inline]
    pub const fn is_visible(&self) -> bool {
        (self.flags & NODE_VISIBLE) != 0
    }

    #[inline]
    pub fn set_visible(&mut self, v: bool) {
        if v {
            self.flags |= NODE_VISIBLE;
        } else {
            self.flags &= !NODE_VISIBLE;
        }
    }

    #[inline]
    pub fn rare_mut(&mut self) -> &mut NodeRare {
        self.rare.get_or_insert_with(Box::default)
    }

    #[inline]
    pub fn scroll_offset(&self) -> Vec2 {
        self.rare
            .as_deref()
            .and_then(|r| r.scroll)
            .map_or(Vec2::ZERO, |s| s.offset)
    }

    #[inline]
    pub fn scroll_content_size(&self) -> Size {
        self.rare
            .as_deref()
            .and_then(|r| r.scroll)
            .map_or(Size::ZERO, |s| s.content_size)
    }

    #[inline]
    pub fn scroll_mut(&mut self) -> &mut ScrollState {
        self.rare_mut()
            .scroll
            .get_or_insert_with(ScrollState::default)
    }

    #[inline]
    pub fn has_click(&self) -> bool {
        self.rare.as_deref().is_some_and(|r| r.on_click.is_some())
    }

    /// Unified display check honored by layout, paint, modal trapping, hit-testing, and focus.
    #[inline]
    pub const fn is_displayed(&self) -> bool {
        self.is_visible() && !matches!(self.style.display, crate::style::DisplayMode::None)
    }

    #[inline]
    pub fn has_pointer_move(&self) -> bool {
        self.rare
            .as_deref()
            .is_some_and(|r| r.on_pointer_move.is_some())
    }
}

impl std::fmt::Debug for SceneNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneNode")
            .field("alive", &self.is_alive())
            .field("visible", &self.is_visible())
            .field("content", &self.content)
            .finish_non_exhaustive()
    }
}

/// Flat arena UI scene graph owning all nodes, parallel `SoA` rects, layout, input, focus, and paint.
pub struct Scene {
    nodes: Vec<SceneNode>,
    /// Parallel `SoA` bounding boxes (`16 B` each = 4 nodes per 64-byte L1 cache line for hit-test/culling).
    rects: Vec<Rect>,
    free_list: Vec<u32>,
    root: Option<NodeId>,
    viewport: Size,
    scale_factor: f32,
    safe_area: Edges,
    preferences: SystemPreferences,
    preferences_sig: Cell<Option<Signal<SystemPreferences>>>,
    decoration_mode: DecorationMode,
    event_scope: Option<ScopeId>,
    patches: PatchQueue,
    window_commands: WindowCommandQueue,

    hovered_chain: Vec<NodeId>,
    pressed_node: Option<NodeId>,
    pressed_chain: Vec<NodeId>,
    drag_capture_node: Option<NodeId>,
    last_click: Option<(Instant, NodeId, Point)>,
    click_streak: u8,
    pending_ui_drag: Option<(NodeId, Point, DragPayload)>,
    active_ui_drag: Option<ActiveUiDrag>,
    active_touch: Option<ActiveTouch>,
    active_file_drag_target: Option<NodeId>,
    focused_node: Option<NodeId>,
    focus_return_stack: Vec<NodeId>,
    keyboard_navigation: bool,
    modifiers: Modifiers,
    pointer_pos: Point,
    cursor_shape: CursorShape,
    dirty_node_count: u32,
    image_nodes: Vec<NodeId>,
    overlay_nodes: Vec<NodeId>,
    /// Cached visible top-layer overlays in exact paint order (updated in `Scene::layout`).
    displayed_overlays: Vec<NodeId>,
    announcements: Vec<LiveAnnouncement>,
    needs_redraw: bool,
    layout_dirty: bool,
    pending_clipboard_write: Option<String>,
}

impl std::fmt::Debug for Scene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scene")
            .field("live_nodes", &self.live_node_count())
            .field("viewport", &self.viewport)
            .finish_non_exhaustive()
    }
}

impl Scene {
    pub fn new(viewport: Size, scale_factor: f32) -> Self {
        Self {
            nodes: Vec::with_capacity(256),
            rects: Vec::with_capacity(256),
            free_list: Vec::new(),
            root: None,
            viewport,
            scale_factor: scale_factor.max(0.5),
            safe_area: Edges::ZERO,
            preferences: SystemPreferences::default(),
            preferences_sig: Cell::new(None),
            decoration_mode: DecorationMode::ClientSide,
            event_scope: None,
            patches: PatchQueue::new(),
            window_commands: WindowCommandQueue::new(),
            hovered_chain: Vec::new(),
            pressed_node: None,
            pressed_chain: Vec::new(),
            drag_capture_node: None,
            last_click: None,
            click_streak: 0,
            pending_ui_drag: None,
            active_ui_drag: None,
            active_touch: None,
            active_file_drag_target: None,
            focused_node: None,
            focus_return_stack: Vec::new(),
            keyboard_navigation: false,
            modifiers: Modifiers::default(),
            pointer_pos: Point::ZERO,
            cursor_shape: CursorShape::Default,
            dirty_node_count: 0,
            image_nodes: Vec::new(),
            overlay_nodes: Vec::new(),
            displayed_overlays: Vec::new(),
            announcements: Vec::new(),
            needs_redraw: true,
            layout_dirty: true,
            pending_clipboard_write: None,
        }
    }

    pub fn patches(&self) -> PatchQueue {
        self.patches.clone()
    }

    pub fn window_commands(&self) -> WindowCommandQueue {
        self.window_commands.clone()
    }

    pub fn take_window_commands(&self) -> Vec<WindowCommand> {
        self.window_commands.drain()
    }

    pub fn decoration_mode(&self) -> DecorationMode {
        self.decoration_mode
    }

    pub fn set_decoration_mode(&mut self, mode: DecorationMode) {
        if self.decoration_mode != mode {
            self.decoration_mode = mode;
            self.needs_redraw = true;
        }
    }

    /// Associates a fallback reactive [`ScopeId`] with this `Scene` so UI event callbacks
    /// (`on_click`, `on_key`, `on_shortcut`, etc.) always execute inside the window's scope
    /// (inheriting `use_context`, `t(...)`, and leak-free signal/effect ownership).
    pub fn set_event_scope(&mut self, scope: ScopeId) {
        self.event_scope = Some(scope);
    }

    fn node_scope(&self, id: NodeId) -> Option<ScopeId> {
        let mut cur = Some(id);
        while let Some(cid) = cur {
            let n = self.node(cid)?;
            if let Some(sc) = n.rare.as_deref().and_then(|r| r.scope) {
                return Some(sc);
            }
            cur = n.parent;
        }
        self.event_scope
    }

    #[inline]
    fn run_in_node_scope<R>(&self, id: NodeId, f: impl FnOnce() -> R) -> R {
        if let Some(sc) = self.node_scope(id) {
            with_scope(sc, f)
        } else {
            f()
        }
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn set_root(&mut self, root: NodeId) {
        self.root = Some(root);
        self.layout_dirty = true;
        self.needs_redraw = true;
    }

    pub fn viewport(&self) -> Size {
        self.viewport
    }

    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    pub fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    /// Lazily creates and returns a reactive `Signal<SystemPreferences>` synchronized with
    /// [`Scene::set_preferences`] (0 reactive allocations if never queried).
    pub fn preferences_signal(&self) -> Signal<SystemPreferences> {
        if let Some(sig) = self.preferences_sig.get() {
            return sig;
        }
        let sig = if let Some(sc) = self.event_scope {
            with_scope(sc, || create_signal(self.preferences))
        } else {
            create_signal(self.preferences)
        };
        self.preferences_sig.set(Some(sig));
        sig
    }

    pub fn set_preferences(&mut self, prefs: SystemPreferences) {
        let scale_changed = (self.preferences.text_scale - prefs.text_scale).abs() > 1e-4;
        self.preferences = prefs;
        if let Some(sig) = self.preferences_sig.get() {
            sig.set(prefs);
        }
        if scale_changed {
            for n in &mut self.nodes {
                if !n.is_alive() {
                    continue;
                }
                match &mut n.content {
                    NodeContent::Text(d) => {
                        d.cached = None;
                        d.cached_width = -1.0;
                    }
                    NodeContent::RichText(d) => {
                        d.cached = None;
                        d.cached_width = -1.0;
                    }
                    NodeContent::TextInput(d) => {
                        d.cached = None;
                        d.cached_width = -1.0;
                    }
                    _ => {}
                }
            }
        }
        self.mark_all_dirty();
    }

    pub fn set_viewport(&mut self, size: Size, scale_factor: f32) {
        self.viewport = size;
        self.scale_factor = scale_factor.max(0.5);
        self.mark_all_dirty();
    }

    pub fn set_safe_area(&mut self, insets: Edges) {
        self.safe_area = insets;
        self.mark_all_dirty();
    }

    pub fn safe_area(&self) -> Edges {
        self.safe_area
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape
    }

    pub fn take_needs_redraw(&mut self) -> bool {
        let dirty = self.needs_redraw || !self.patches.is_empty();
        self.needs_redraw = false;
        dirty
    }

    pub fn request_redraw(&mut self) {
        self.needs_redraw = true;
    }

    pub fn take_clipboard_write(&mut self) -> Option<String> {
        self.pending_clipboard_write.take()
    }

    pub fn focused_node(&self) -> Option<NodeId> {
        self.focused_node
    }

    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    pub fn is_text_input_focused(&self) -> bool {
        self.focused_node
            .and_then(|id| self.node(id))
            .is_some_and(|n| {
                matches!(n.content, NodeContent::TextInput(_))
                    || n.rare.as_deref().is_some_and(|r| {
                        r.on_key_event.is_some() || r.on_paste.is_some() || r.on_ime.is_some()
                    })
            })
    }

    /// Returns the computed layout rectangle for `id` from the dense `SoA` `rects` array.
    #[inline]
    pub fn node_rect(&self, id: NodeId) -> Rect {
        if self.node(id).is_some() {
            self.rects[id.index as usize]
        } else {
            Rect::ZERO
        }
    }

    #[inline]
    fn rect_unchecked(&self, id: NodeId) -> Rect {
        self.rects
            .get(id.index as usize)
            .copied()
            .unwrap_or(Rect::ZERO)
    }

    #[inline]
    fn set_node_rect(&mut self, id: NodeId, rect: Rect) {
        if let Some(slot) = self.rects.get_mut(id.index as usize) {
            *slot = rect;
        }
    }

    #[inline]
    fn set_node_size(&mut self, id: NodeId, size: Size) {
        if let Some(slot) = self.rects.get_mut(id.index as usize) {
            slot.size = size;
        }
    }

    pub fn focused_rect(&self) -> Option<Rect> {
        self.focused_node
            .filter(|&id| self.node(id).is_some())
            .map(|id| self.rects[id.index as usize])
    }

    #[inline]
    pub fn live_node_count(&self) -> usize {
        self.nodes.len().saturating_sub(self.free_list.len())
    }

    /// Iterates over all live `(NodeId, &SceneNode)` entries in the flat scene arena.
    pub fn iter_nodes(&self) -> impl Iterator<Item = (NodeId, &SceneNode)> {
        self.nodes.iter().enumerate().filter_map(|(i, n)| {
            n.is_alive().then_some((
                NodeId {
                    index: i as u32,
                    generation: n.generation,
                },
                n,
            ))
        })
    }

    pub fn last_dirty_node_count(&self) -> u32 {
        self.dirty_node_count
    }

    pub fn announce(&mut self, politeness: LivePoliteness, message: impl Into<String>) {
        if politeness != LivePoliteness::Off {
            self.announcements.push(LiveAnnouncement {
                politeness,
                message: message.into(),
            });
        }
    }

    pub fn drain_announcements(&mut self) -> Vec<LiveAnnouncement> {
        std::mem::take(&mut self.announcements)
    }

    /// Allocates a new node in the flat arena.
    pub fn alloc_node(&mut self, style: Style, content: NodeContent) -> NodeId {
        self.needs_redraw = true;
        let is_image = matches!(content, NodeContent::Image(_) | NodeContent::Canvas(_));
        let is_overlay = !matches!(style.overlay(), crate::style::OverlayKind::None);
        let id = if let Some(index) = self.free_list.pop() {
            let slot = &mut self.nodes[index as usize];
            let generation = slot.generation;
            *slot = SceneNode {
                style,
                children: Vec::new(),
                content,
                semantics: Semantics::default(),
                parent: None,
                rare: None,
                generation,
                flags: NODE_ALIVE | NODE_VISIBLE,
                interaction: InteractionState::default(),
                cursor: CursorShape::Default,
                dirty: DirtyFlags::ALL,
            };
            self.rects[index as usize] = Rect::ZERO;
            NodeId { index, generation }
        } else {
            let index = self.nodes.len() as u32;
            self.nodes.push(SceneNode {
                style,
                children: Vec::new(),
                content,
                semantics: Semantics::default(),
                parent: None,
                rare: None,
                generation: NonZeroU32::MIN,
                flags: NODE_ALIVE | NODE_VISIBLE,
                interaction: InteractionState::default(),
                cursor: CursorShape::Default,
                dirty: DirtyFlags::ALL,
            });
            self.rects.push(Rect::ZERO);
            NodeId {
                index,
                generation: NonZeroU32::MIN,
            }
        };
        if is_image {
            self.image_nodes.push(id);
        }
        if is_overlay {
            self.overlay_nodes.push(id);
        }
        id
    }

    pub fn node(&self, id: NodeId) -> Option<&SceneNode> {
        let n = self.nodes.get(id.index as usize)?;
        if n.is_alive() && n.generation == id.generation {
            Some(n)
        } else {
            None
        }
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut SceneNode> {
        let n = self.nodes.get_mut(id.index as usize)?;
        if n.is_alive() && n.generation == id.generation {
            Some(n)
        } else {
            None
        }
    }

    pub fn add_child(&mut self, parent: NodeId, child: NodeId) {
        if let Some(c) = self.node_mut(child) {
            c.parent = Some(parent);
        }
        if let Some(p) = self.node_mut(parent) {
            p.children.push(child);
            p.dirty.insert(DirtyFlags::LAYOUT);
        }
        self.layout_dirty = true;
        self.needs_redraw = true;
    }

    /// Detaches `id` from its parent (or clears `root`), requests a redraw, and recursively frees
    /// `id` and all its descendants back into the arena freelist, disposing owned reactive scopes.
    pub fn remove_subtree(&mut self, id: NodeId) {
        let Some(parent) = self.node(id).map(|n| n.parent) else {
            return;
        };
        if let Some(pid) = parent
            && let Some(p) = self.node_mut(pid)
        {
            p.children.retain(|&c| c != id);
            if let NodeContent::VirtualList(vl) = &mut p.content {
                vl.visible_slots.retain(|_, &mut cid| cid != id);
            }
            p.dirty.insert(DirtyFlags::LAYOUT);
            p.dirty.insert(DirtyFlags::PAINT);
        }
        if self.root == Some(id) {
            self.root = None;
        }
        self.needs_redraw = true;
        self.remove_subtree_detached(id);
    }

    fn remove_subtree_detached(&mut self, id: NodeId) {
        self.layout_dirty = true;
        let (children, virtual_slots, scope, dyn_scope, was_image, was_overlay) = {
            let Some(n) = self.node_mut(id) else {
                return;
            };
            let was_image = matches!(n.content, NodeContent::Image(_) | NodeContent::Canvas(_));
            let was_overlay = !matches!(n.style.overlay(), crate::OverlayKind::None);
            n.set_alive(false);
            n.generation = next_generation(n.generation);
            let scope = n.rare.as_mut().and_then(|r| r.scope.take());
            let dyn_scope = n
                .rare
                .as_mut()
                .and_then(|r| r.dynamic_children_scope.take());
            let ch = std::mem::take(&mut n.children);
            let vslots = if let NodeContent::VirtualList(vl) = &mut n.content {
                vl.visible_slots.drain().map(|(_, cid)| cid).collect()
            } else {
                Vec::new()
            };
            (ch, vslots, scope, dyn_scope, was_image, was_overlay)
        };
        self.rects[id.index as usize] = Rect::ZERO;
        self.free_list.push(id.index);
        if was_image && let Some(pos) = self.image_nodes.iter().position(|&n| n == id) {
            self.image_nodes.swap_remove(pos);
        }
        if was_overlay {
            if let Some(pos) = self.overlay_nodes.iter().position(|&n| n == id) {
                self.overlay_nodes.swap_remove(pos);
            }
            if let Some(pos) = self.displayed_overlays.iter().position(|&n| n == id) {
                self.displayed_overlays.remove(pos);
            }
        }
        if !self.hovered_chain.is_empty() {
            self.hovered_chain.retain(|&n| n != id);
        }
        if !self.pressed_chain.is_empty() {
            self.pressed_chain.retain(|&n| n != id);
        }
        if !self.focus_return_stack.is_empty() {
            self.focus_return_stack.retain(|&n| n != id);
        }
        if self.pressed_node == Some(id) {
            self.pressed_node = None;
        }
        if self.drag_capture_node == Some(id) {
            self.drag_capture_node = None;
        }
        if self.last_click.is_some_and(|(_, cid, _)| cid == id) {
            self.last_click = None;
            self.click_streak = 0;
        }
        if self.focused_node == Some(id) {
            self.focused_node = None;
        }
        if self
            .pending_ui_drag
            .as_ref()
            .is_some_and(|(sid, _, _)| *sid == id)
        {
            self.pending_ui_drag = None;
        }
        if let Some(drag) = self.active_ui_drag.take_if(|d| d.source == id) {
            self.set_drop_hover_target(drag.hovered_target, None, false);
        } else if let Some(d) = self.active_ui_drag.as_mut()
            && d.hovered_target == Some(id)
        {
            d.hovered_target = None;
        }
        if self.active_file_drag_target == Some(id) {
            self.active_file_drag_target = None;
        }
        for c in children {
            self.remove_subtree_detached(c);
        }
        for vc in virtual_slots {
            self.remove_subtree_detached(vc);
        }
        if let Some(sc) = dyn_scope {
            dispose_scope(sc);
        }
        if let Some(sc) = scope {
            dispose_scope(sc);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        for n in &mut self.nodes {
            if n.is_alive() {
                n.dirty = DirtyFlags::ALL;
            }
        }
        self.layout_dirty = true;
        self.needs_redraw = true;
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let mut scopes = Vec::new();
        for n in &mut self.nodes {
            if n.is_alive() {
                if let Some(sc) = n
                    .rare
                    .as_mut()
                    .and_then(|r| r.dynamic_children_scope.take())
                {
                    scopes.push(sc);
                }
                if let Some(sc) = n.rare.as_mut().and_then(|r| r.scope.take()) {
                    scopes.push(sc);
                }
            }
        }
        for sc in scopes {
            dispose_scope(sc);
        }
    }
}
