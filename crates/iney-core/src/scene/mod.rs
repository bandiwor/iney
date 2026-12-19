//! Flat arena scene graph, single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`,
//! `TopLayer` + `AnchorPositioning`, `VirtualList`), hit-testing, focus, accessibility, and paint.

mod input;
mod layout;
mod paint;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use iney_math::{Color, Edges, Point, Rect, Size, Vec2};
use iney_platform::{CursorShape, DecorationMode, Key, Modifiers, SystemPreferences};
use iney_render::{AtlasAlloc, Brush, TextureId};
use iney_text::{ShapedText, TextEditor, TextStyle};

use crate::style::{OverlayKind, ScrollDirection, Style};
use crate::virtual_list::VirtualListState;
use crate::{LivePoliteness, NodeId, Role};

/// Bitflags tracking which pipeline phases need work for a node.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyFlags(u8);

impl DirtyFlags {
    pub const NONE: Self = Self(0);
    pub const LAYOUT: Self = Self(1 << 0);
    pub const PAINT: Self = Self(1 << 1);
    pub const TEXT: Self = Self(1 << 2);
    pub const ALL: Self = Self(0b111);

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Accessibility metadata stored per node for AT-SPI / AccessKit / Android Accessibility bridging.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Semantics {
    pub role: Role,
    pub label: Option<String>,
    pub description: Option<String>,
    pub focusable: bool,
    pub disabled: bool,
    pub invalid: bool,
    pub inert: bool,
    pub live: LivePoliteness,
}

/// Live interaction flags maintained by the hit-test & focus manager.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InteractionState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub focus_visible: bool,
}

/// Callback signatures stored on interactive nodes (cloned out before invoking to prevent re-entrancy).
pub type ClickCallback = Rc<dyn Fn()>;
pub type HoverCallback = Rc<dyn Fn(bool)>;
pub type PointCallback = Rc<dyn Fn(Point)>;
pub type PointerRectCallback = Rc<dyn Fn(Point, Rect)>;
pub type TextCallback = Rc<dyn Fn(&str)>;
pub type KeyCallback = Rc<dyn Fn(Key, Modifiers) -> bool>;
pub type ScrollStateCallback = Rc<dyn Fn(ScrollDirection, f32)>;
pub type ContainerStyleFn = Rc<dyn Fn(f32, &mut Style)>;
pub type VirtualItemBuilder = Rc<dyn Fn(usize) -> crate::builder::View>;

/// Cross-platform window management actions emitted by CSD chrome (e.g. `iney-ui::Titlebar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    StartDrag,
    StartResize(u32),
}

/// Shared single-thread queue for CSD window commands drained by the platform runner.
#[derive(Default, Clone)]
pub struct WindowCommandQueue {
    inner: Rc<RefCell<Vec<WindowCommand>>>,
}

impl std::fmt::Debug for WindowCommandQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowCommandQueue")
            .field("pending", &self.inner.borrow().len())
            .finish()
    }
}

impl WindowCommandQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, cmd: WindowCommand) {
        self.inner.borrow_mut().push(cmd);
    }

    pub fn drain(&self) -> Vec<WindowCommand> {
        std::mem::take(&mut *self.inner.borrow_mut())
    }
}

/// Node-specific payload.
pub enum NodeContent {
    Container,
    Text {
        text: String,
        style: TextStyle,
        cached: Option<ShapedText>,
        cached_width: f32,
    },
    TextInput {
        editor: TextEditor,
        style: TextStyle,
        placeholder: String,
        placeholder_color: Color,
        caret_color: Color,
        selection_color: Color,
        cached: Option<ShapedText>,
    },
    VirtualList {
        state: VirtualListState,
        builder: VirtualItemBuilder,
        /// Materialized visible slice `(item_index -> NodeId)` — strictly `O(visible)` nodes!
        visible_slots: HashMap<usize, NodeId>,
        /// Exact `(item_index, y_in_viewport)` placements computed after lazy height measurement.
        last_positions: Vec<(usize, f32)>,
        on_scroll_bottom_distance: Option<Rc<dyn Fn(f32)>>,
    },
    Image {
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
        dirty: bool,
        atlas_slot: Option<(TextureId, u64, AtlasAlloc)>,
    },
}

/// Shared immutable RGBA8 frame payload (`Send + Sync`) for reactive `image_canvas` / video nodes.
#[derive(Debug, Clone)]
pub struct ImageFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl std::fmt::Debug for NodeContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Container => f.write_str("Container"),
            Self::Text { text, .. } => f.debug_struct("Text").field("len", &text.len()).finish(),
            Self::TextInput { editor, .. } => f
                .debug_struct("TextInput")
                .field("len", &editor.text().len())
                .finish(),
            Self::VirtualList { state, .. } => f
                .debug_struct("VirtualList")
                .field("items", &state.item_count())
                .finish(),
            Self::Image { width, height, .. } => f
                .debug_struct("Image")
                .field("width", width)
                .field("height", height)
                .finish(),
        }
    }
}

/// A single node stored inside the contiguous scene arena.
pub struct SceneNode {
    pub generation: u32,
    pub alive: bool,
    pub visible: bool,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub style: Style,
    pub hover_bg: Option<Brush>,
    pub active_bg: Option<Brush>,
    pub content: NodeContent,
    pub semantics: Semantics,
    pub interaction: InteractionState,
    pub cursor: CursorShape,
    pub computed_rect: Rect,
    pub scroll_offset: Vec2,
    pub scroll_content_size: Size,
    pub last_scroll_dir: ScrollDirection,
    pub dirty: DirtyFlags,

    pub on_click: Option<ClickCallback>,
    pub on_hover: Option<HoverCallback>,
    pub on_pointer_down: Option<PointerRectCallback>,
    pub on_pointer_move: Option<PointerRectCallback>,
    pub on_blur: Option<ClickCallback>,
    pub on_right_click: Option<PointCallback>,
    pub on_dismiss: Option<ClickCallback>,
    pub on_text_change: Option<TextCallback>,
    pub on_submit: Option<TextCallback>,
    pub on_key: Option<KeyCallback>,
    pub on_scroll_state: Option<ScrollStateCallback>,
    pub container_query: Option<ContainerStyleFn>,
}

impl std::fmt::Debug for SceneNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneNode")
            .field("alive", &self.alive)
            .field("visible", &self.visible)
            .field("computed_rect", &self.computed_rect)
            .field("content", &self.content)
            .finish_non_exhaustive()
    }
}

/// Queued fine-grained reactive patch applied right before layout/paint without `RefCell` conflicts.
pub enum NodePatch {
    SetVisible(NodeId, bool),
    SetText(NodeId, String),
    SetTextColor(NodeId, Color),
    SetBg(NodeId, Option<Brush>),
    SetBorder(NodeId, Color, f32),
    SetOpacity(NodeId, f32),
    SetVirtualCount(NodeId, usize),
    ScrollVirtualToBottom(NodeId),
    ClearTextInput(NodeId),
    SetStyleFn(NodeId, Box<dyn FnOnce(&mut Style)>),
    SetAnchorPoint(NodeId, Point),
    SetAnchorNode(NodeId, Option<NodeId>),
    RebuildVirtualVisible(NodeId),
    SetImage(NodeId, ImageFrame),
    SetInvalid(NodeId, bool),
}

impl std::fmt::Debug for NodePatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SetVisible(id, v) => f.debug_tuple("SetVisible").field(id).field(v).finish(),
            Self::SetText(id, s) => f.debug_tuple("SetText").field(id).field(s).finish(),
            Self::SetTextColor(id, c) => f.debug_tuple("SetTextColor").field(id).field(c).finish(),
            Self::SetBg(id, b) => f.debug_tuple("SetBg").field(id).field(b).finish(),
            Self::SetBorder(id, c, w) => f
                .debug_tuple("SetBorder")
                .field(id)
                .field(c)
                .field(w)
                .finish(),
            Self::SetOpacity(id, a) => f.debug_tuple("SetOpacity").field(id).field(a).finish(),
            Self::SetVirtualCount(id, n) => {
                f.debug_tuple("SetVirtualCount").field(id).field(n).finish()
            }
            Self::ScrollVirtualToBottom(id) => {
                f.debug_tuple("ScrollVirtualToBottom").field(id).finish()
            }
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
            Self::SetImage(id, frame) => f
                .debug_struct("SetImage")
                .field("id", id)
                .field("w", &frame.width)
                .field("h", &frame.height)
                .finish(),
            Self::SetInvalid(id, inv) => f.debug_tuple("SetInvalid").field(id).field(inv).finish(),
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

/// Live-region screen-reader announcement emitted by `Scene`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveAnnouncement {
    pub politeness: LivePoliteness,
    pub message: String,
}

/// Flat arena UI scene graph owning all nodes, layout, input dispatch, focus, and painting.
pub struct Scene {
    nodes: Vec<SceneNode>,
    free_list: Vec<u32>,
    root: Option<NodeId>,
    viewport: Size,
    scale_factor: f32,
    safe_area: Edges,
    preferences: SystemPreferences,
    decoration_mode: DecorationMode,
    patches: PatchQueue,
    window_commands: WindowCommandQueue,

    hovered_chain: Vec<NodeId>,
    pressed_node: Option<NodeId>,
    pressed_chain: Vec<NodeId>,
    drag_capture_node: Option<NodeId>,
    last_click: Option<(Instant, NodeId)>,
    focused_node: Option<NodeId>,
    focus_return_stack: Vec<NodeId>,
    keyboard_navigation: bool,
    pointer_pos: Point,
    cursor_shape: CursorShape,
    dirty_node_count: u32,
    announcements: Vec<LiveAnnouncement>,
    needs_redraw: bool,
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
            free_list: Vec::new(),
            root: None,
            viewport,
            scale_factor: scale_factor.max(0.5),
            safe_area: Edges::ZERO,
            preferences: SystemPreferences::default(),
            decoration_mode: DecorationMode::ClientSide,
            patches: PatchQueue::new(),
            window_commands: WindowCommandQueue::new(),
            hovered_chain: Vec::new(),
            pressed_node: None,
            pressed_chain: Vec::new(),
            drag_capture_node: None,
            last_click: None,
            focused_node: None,
            focus_return_stack: Vec::new(),
            keyboard_navigation: false,
            pointer_pos: Point::ZERO,
            cursor_shape: CursorShape::Default,
            dirty_node_count: 0,
            announcements: Vec::new(),
            needs_redraw: true,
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

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn set_root(&mut self, root: NodeId) {
        self.root = Some(root);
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

    pub fn set_preferences(&mut self, prefs: SystemPreferences) {
        self.preferences = prefs;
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

    pub fn is_text_input_focused(&self) -> bool {
        self.focused_node
            .and_then(|id| self.node(id))
            .is_some_and(|n| matches!(n.content, NodeContent::TextInput { .. }))
    }

    pub fn focused_rect(&self) -> Option<Rect> {
        self.focused_node
            .and_then(|id| self.node(id))
            .map(|n| n.computed_rect)
    }

    pub fn live_node_count(&self) -> usize {
        self.nodes.iter().filter(|n| n.alive).count()
    }

    /// Iterates over all live `(NodeId, &SceneNode)` entries in the flat scene arena.
    pub fn iter_nodes(&self) -> impl Iterator<Item = (NodeId, &SceneNode)> {
        self.nodes.iter().enumerate().filter_map(|(i, n)| {
            n.alive.then_some((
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
        if let Some(index) = self.free_list.pop() {
            let slot = &mut self.nodes[index as usize];
            let generation = slot.generation;
            *slot = SceneNode {
                generation,
                alive: true,
                visible: true,
                parent: None,
                children: Vec::new(),
                style,
                hover_bg: None,
                active_bg: None,
                content,
                semantics: Semantics::default(),
                interaction: InteractionState::default(),
                cursor: CursorShape::Default,
                computed_rect: Rect::ZERO,
                scroll_offset: Vec2::ZERO,
                scroll_content_size: Size::ZERO,
                last_scroll_dir: ScrollDirection::Idle,
                dirty: DirtyFlags::ALL,
                on_click: None,
                on_hover: None,
                on_pointer_down: None,
                on_pointer_move: None,
                on_blur: None,
                on_right_click: None,
                on_dismiss: None,
                on_text_change: None,
                on_submit: None,
                on_key: None,
                on_scroll_state: None,
                container_query: None,
            };
            NodeId { index, generation }
        } else {
            let index = self.nodes.len() as u32;
            self.nodes.push(SceneNode {
                generation: 0,
                alive: true,
                visible: true,
                parent: None,
                children: Vec::new(),
                style,
                hover_bg: None,
                active_bg: None,
                content,
                semantics: Semantics::default(),
                interaction: InteractionState::default(),
                cursor: CursorShape::Default,
                computed_rect: Rect::ZERO,
                scroll_offset: Vec2::ZERO,
                scroll_content_size: Size::ZERO,
                last_scroll_dir: ScrollDirection::Idle,
                dirty: DirtyFlags::ALL,
                on_click: None,
                on_hover: None,
                on_pointer_down: None,
                on_pointer_move: None,
                on_blur: None,
                on_right_click: None,
                on_dismiss: None,
                on_text_change: None,
                on_submit: None,
                on_key: None,
                on_scroll_state: None,
                container_query: None,
            });
            NodeId {
                index,
                generation: 0,
            }
        }
    }

    pub fn node(&self, id: NodeId) -> Option<&SceneNode> {
        let n = self.nodes.get(id.index as usize)?;
        if n.alive && n.generation == id.generation {
            Some(n)
        } else {
            None
        }
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut SceneNode> {
        let n = self.nodes.get_mut(id.index as usize)?;
        if n.alive && n.generation == id.generation {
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
        self.needs_redraw = true;
    }

    /// Recursively frees `id` and all its descendants back into the arena freelist.
    pub fn remove_subtree(&mut self, id: NodeId) {
        let (children, virtual_slots) = {
            let Some(n) = self.node_mut(id) else {
                return;
            };
            n.alive = false;
            n.generation = n.generation.wrapping_add(1);
            let ch = std::mem::take(&mut n.children);
            let vslots = if let NodeContent::VirtualList { visible_slots, .. } = &mut n.content {
                visible_slots.drain().map(|(_, cid)| cid).collect()
            } else {
                Vec::new()
            };
            (ch, vslots)
        };
        self.free_list.push(id.index);
        self.hovered_chain.retain(|&n| n != id);
        self.pressed_chain.retain(|&n| n != id);
        if self.pressed_node == Some(id) {
            self.pressed_node = None;
        }
        if self.drag_capture_node == Some(id) {
            self.drag_capture_node = None;
        }
        if self.last_click.is_some_and(|(_, cid)| cid == id) {
            self.last_click = None;
        }
        if self.focused_node == Some(id) {
            self.focused_node = None;
        }
        for c in children {
            self.remove_subtree(c);
        }
        for vc in virtual_slots {
            self.remove_subtree(vc);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        for n in &mut self.nodes {
            if n.alive {
                n.dirty = DirtyFlags::ALL;
            }
        }
        self.needs_redraw = true;
    }

    /// Applies all queued reactive patches emitted by `iney_reactive::Effect`s.
    pub fn apply_patches(&mut self) -> u32 {
        let patches = self.patches.drain();
        let mut count = 0_u32;
        for patch in patches {
            count += 1;
            self.needs_redraw = true;
            match patch {
                NodePatch::SetVisible(id, vis) => {
                    let was_modal = self.node(id).is_some_and(|n| {
                        matches!(n.style.overlay, OverlayKind::ModalDialog { .. })
                    });
                    if let Some(n) = self.node_mut(id)
                        && n.visible != vis
                    {
                        n.visible = vis;
                        n.dirty = DirtyFlags::ALL;
                        if was_modal {
                            if vis {
                                if let Some(prev) = self.focused_node {
                                    self.focus_return_stack.push(prev);
                                }
                                self.focus_first_inside(id);
                            } else if let Some(prev) = self.focus_return_stack.pop() {
                                self.set_focus(Some(prev), self.keyboard_navigation);
                            }
                        }
                    }
                }
                NodePatch::SetText(id, next) => {
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::Text {
                            text,
                            cached,
                            cached_width,
                            ..
                        } = &mut n.content
                        && *text != next
                    {
                        *text = next;
                        *cached = None;
                        *cached_width = -1.0;
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::SetTextColor(id, color) => {
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::Text { style, cached, .. } = &mut n.content
                    {
                        style.color = color;
                        *cached = None;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                NodePatch::SetBg(id, bg) => {
                    if let Some(n) = self.node_mut(id) {
                        n.style.background = bg;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                NodePatch::SetBorder(id, color, width) => {
                    if let Some(n) = self.node_mut(id) {
                        n.style.border_color = color;
                        n.style.border_width = width;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                NodePatch::SetOpacity(id, opacity) => {
                    if let Some(n) = self.node_mut(id) {
                        n.style.opacity = opacity;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                NodePatch::SetVirtualCount(id, item_count) => {
                    if let Some(n) = self.node_mut(id) {
                        let vh = n.computed_rect.height().max(400.0);
                        if let NodeContent::VirtualList { state, .. } = &mut n.content {
                            state.set_item_count(item_count, vh);
                        }
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::ScrollVirtualToBottom(id) => {
                    if let Some(n) = self.node_mut(id) {
                        let vh = n.computed_rect.height().max(400.0);
                        if let NodeContent::VirtualList {
                            state,
                            on_scroll_bottom_distance,
                            ..
                        } = &mut n.content
                        {
                            state.scroll_to_bottom(vh);
                            if let Some(cb) = on_scroll_bottom_distance.clone() {
                                cb(0.0);
                            }
                        }
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::ClearTextInput(id) => {
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::TextInput { editor, cached, .. } = &mut n.content
                    {
                        editor.clear();
                        *cached = None;
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::SetStyleFn(id, f) => {
                    if let Some(n) = self.node_mut(id) {
                        f(&mut n.style);
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::SetAnchorPoint(id, pt) => {
                    if let Some(n) = self.node_mut(id)
                        && let OverlayKind::Popover { anchor_point, .. } = &mut n.style.overlay
                    {
                        *anchor_point = Some(pt);
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::SetAnchorNode(id, target) => {
                    if let Some(n) = self.node_mut(id)
                        && let OverlayKind::Popover { anchor, .. } = &mut n.style.overlay
                    {
                        *anchor = target;
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::RebuildVirtualVisible(id) => {
                    let old_slots: Vec<NodeId> = if let Some(n) = self.node_mut(id)
                        && let NodeContent::VirtualList { visible_slots, .. } = &mut n.content
                    {
                        visible_slots.drain().map(|(_, cid)| cid).collect()
                    } else {
                        Vec::new()
                    };
                    for cid in old_slots {
                        self.remove_subtree(cid);
                    }
                    if let Some(n) = self.node_mut(id) {
                        n.dirty = DirtyFlags::ALL;
                    }
                }
                NodePatch::SetImage(id, frame) => {
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::Image {
                            width,
                            height,
                            rgba,
                            dirty,
                            ..
                        } = &mut n.content
                    {
                        *width = frame.width;
                        *height = frame.height;
                        *rgba = frame.rgba;
                        *dirty = true;
                        n.dirty.insert(DirtyFlags::PAINT);
                    }
                }
                NodePatch::SetInvalid(id, inv) => {
                    if let Some(n) = self.node_mut(id) {
                        n.semantics.invalid = inv;
                    }
                }
            }
        }
        self.dirty_node_count = count;
        count
    }

    // =========================================================================
    // Single-Pass Layout Engine (Constraints -> Size + Top-Layer + VirtualList)
}
