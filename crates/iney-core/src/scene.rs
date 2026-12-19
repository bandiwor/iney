//! Flat arena scene graph, single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`,
//! `TopLayer` + `AnchorPositioning`, `VirtualList`), hit-testing, focus, accessibility, and paint.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use iney_math::{Color, Corners, Edges, Point, Rect, Size, Vec2};
use iney_platform::{
    ColorScheme, CursorShape, DecorationMode, ImeEvent, Key, Modifiers, MouseButton, PointerKind,
    SystemPreferences,
};
use iney_render::{
    AtlasAlloc, BackdropBlur, BoxShadow, Brush, DisplayList, Quad, RenderCmd, TextureId,
    TexturedQuad,
};
use iney_text::{ShapedText, TextEditor, TextEngine, TextStyle};

use crate::style::{
    Align, AnchorPlacement, DisplayMode, GridTrack, Justify, Length, Overflow, OverlayKind,
    ScrollDirection, Style,
};
use crate::virtual_list::VirtualListState;
use crate::{BoxConstraints, LivePoliteness, NodeId, Role};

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

    hovered_node: Option<NodeId>,
    pressed_node: Option<NodeId>,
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
            hovered_node: None,
            pressed_node: None,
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
        if self.hovered_node == Some(id) {
            self.hovered_node = None;
        }
        if self.pressed_node == Some(id) {
            self.pressed_node = None;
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
            }
        }
        self.dirty_node_count = count;
        count
    }

    // =========================================================================
    // Single-Pass Layout Engine (Constraints -> Size + Top-Layer + VirtualList)
    // =========================================================================

    /// Runs full layout over the scene graph and top-layer overlays.
    pub fn layout(&mut self, text_engine: &mut TextEngine) {
        self.apply_patches();
        let Some(root) = self.root else {
            return;
        };
        let root_constraints = BoxConstraints::tight(self.viewport);
        let mut overlays = Vec::new();
        let size = self.layout_node(root, root_constraints, text_engine, &mut overlays);
        self.position_node(root, Point::ZERO, size);

        // Layout and position top-layer overlays (ModalDialog / Anchor-Positioned Popover) in viewport space.
        for overlay_id in overlays {
            self.layout_overlay(overlay_id, text_engine);
        }
    }

    fn resolve_length(len: Length, available: f32) -> Option<f32> {
        match len {
            Length::Px(px) => Some(px),
            Length::Percent(p) if available.is_finite() => Some(available * p),
            Length::Fill if available.is_finite() => Some(available),
            Length::Auto | Length::Percent(_) | Length::Fill => None,
        }
    }

    fn layout_node(
        &mut self,
        id: NodeId,
        constraints: BoxConstraints,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let Some((visible, overlay_kind, container_query)) = self
            .node(id)
            .map(|n| (n.visible, n.style.overlay, n.container_query.clone()))
        else {
            return Size::ZERO;
        };
        if !visible {
            if let Some(n) = self.node_mut(id) {
                n.computed_rect = Rect::ZERO;
            }
            return Size::ZERO;
        }

        // Top-layer overlays do not consume layout space inside their parent flow;
        // they are laid out in viewport space right after the base tree finishes.
        if !matches!(overlay_kind, OverlayKind::None) {
            overlays.push(id);
            return Size::ZERO;
        }

        // Container-query evaluation: adapt node style based on incoming inline constraint width.
        if let Some(cq) = container_query
            && constraints.max.width.is_finite()
            && let Some(n) = self.node_mut(id)
        {
            cq(constraints.max.width, &mut n.style);
        }

        let (style, children, is_text, is_input, is_virtual) = {
            let Some(n) = self.node(id) else {
                return Size::ZERO;
            };
            (
                n.style.clone(),
                n.children.clone(),
                matches!(n.content, NodeContent::Text { .. }),
                matches!(n.content, NodeContent::TextInput { .. }),
                matches!(n.content, NodeContent::VirtualList { .. }),
            )
        };

        if style.display == DisplayMode::None {
            return Size::ZERO;
        }

        // Enforce WCAG 2.5.8 / 2.5.5 pointer-aware minimum target size on interactive controls.
        let min_target = if self
            .node(id)
            .is_some_and(|n| n.on_click.is_some() || n.semantics.focusable)
        {
            match self.preferences.pointer_kind {
                PointerKind::Fine => 24.0_f32,
                PointerKind::Coarse => 44.0_f32,
            }
        } else {
            0.0
        };

        let explicit_w = Self::resolve_length(style.width, constraints.max.width);
        let explicit_h = Self::resolve_length(style.height, constraints.max.height);

        let min_w = style.min_width.max(min_target).max(constraints.min.width);
        let min_h = style.min_height.max(min_target).max(constraints.min.height);
        let max_w = explicit_w
            .unwrap_or(constraints.max.width)
            .min(style.max_width)
            .max(min_w);
        let max_h = explicit_h
            .unwrap_or(constraints.max.height)
            .min(style.max_height)
            .max(min_h);

        let pad_x = style.padding.horizontal_sum();
        let pad_y = style.padding.vertical_sum();
        let inner_max_w = (max_w - pad_x).max(0.0);
        let inner_max_h = (max_h - pad_y).max(0.0);
        let child_max_w = if matches!(style.overflow, Overflow::ScrollX | Overflow::ScrollBoth) {
            f32::INFINITY
        } else {
            inner_max_w
        };
        let child_max_h = if matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth) {
            f32::INFINITY
        } else {
            inner_max_h
        };

        let w_definite = explicit_w.is_some()
            || ((constraints.min.width - constraints.max.width).abs() < 0.5
                && constraints.max.width.is_finite());
        let h_definite = explicit_h.is_some()
            || ((constraints.min.height - constraints.max.height).abs() < 0.5
                && constraints.max.height.is_finite());

        let content_size = if is_text {
            self.measure_text_node(id, inner_max_w, text_engine)
        } else if is_input {
            self.measure_text_input_node(id, inner_max_w, text_engine)
        } else if is_virtual {
            let w = if inner_max_w.is_finite() {
                inner_max_w
            } else {
                400.0
            };
            let h = if inner_max_h.is_finite() {
                inner_max_h
            } else {
                400.0
            };
            Size::new(w, h)
        } else {
            match style.display {
                DisplayMode::FlexRow => {
                    if style.flex_wrap && child_max_w.is_finite() {
                        self.layout_flex_row_wrap(
                            &children,
                            style.gap,
                            Size::new(child_max_w, child_max_h),
                            text_engine,
                            overlays,
                        )
                    } else {
                        self.layout_flex(
                            &children,
                            true,
                            h_definite
                                && !matches!(
                                    style.overflow,
                                    Overflow::ScrollY | Overflow::ScrollBoth
                                ),
                            style.gap,
                            style.align,
                            Size::new(child_max_w, child_max_h),
                            text_engine,
                            overlays,
                        )
                    }
                }
                DisplayMode::FlexColumn => self.layout_flex(
                    &children,
                    false,
                    w_definite
                        && !matches!(style.overflow, Overflow::ScrollX | Overflow::ScrollBoth),
                    style.gap,
                    style.align,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::Grid => self.layout_grid(
                    &children,
                    &style.grid_columns,
                    style.grid_auto_fit_min,
                    style.gap,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::Stack => self.layout_stack(
                    &children,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::None => Size::ZERO,
            }
        };

        let out_w = explicit_w
            .unwrap_or(content_size.width + pad_x)
            .clamp(min_w, max_w);
        let out_h = explicit_h
            .unwrap_or(content_size.height + pad_y)
            .clamp(min_h, max_h);

        let final_size = constraints.constrain(Size::new(out_w, out_h));
        if let Some(n) = self.node_mut(id) {
            n.computed_rect.size = final_size;
            n.scroll_content_size =
                Size::new(content_size.width + pad_x, content_size.height + pad_y);
            n.dirty = DirtyFlags::NONE;
        }

        // Materialize ONLY the visible items of a VirtualList once its viewport height is known!
        if is_virtual {
            self.materialize_virtual_list(id, final_size, text_engine, overlays);
        }

        final_size
    }

    fn measure_text_node(
        &mut self,
        id: NodeId,
        max_width: f32,
        text_engine: &mut TextEngine,
    ) -> Size {
        let scale = self.scale_factor;
        let text_scale = self.preferences.text_scale;
        let Some(n) = self.node_mut(id) else {
            return Size::ZERO;
        };
        let NodeContent::Text {
            text,
            style,
            cached,
            cached_width,
        } = &mut n.content
        else {
            return Size::ZERO;
        };

        let needs_reshape = cached.is_none()
            || (*cached_width - max_width).abs() > 0.5
            || cached
                .as_ref()
                .is_some_and(|c| (c.scale_factor - scale).abs() > 1e-3);
        if needs_reshape {
            let mut effective = style.clone();
            effective.size *= text_scale;
            let opt_max = if max_width.is_finite() {
                Some(max_width)
            } else {
                None
            };
            let shaped = text_engine.shape(text, &effective, opt_max, scale);
            let sz = shaped.logical_size;
            *cached = Some(shaped);
            *cached_width = max_width;
            sz
        } else {
            cached.as_ref().map_or(Size::ZERO, |c| c.logical_size)
        }
    }

    fn measure_text_input_node(
        &mut self,
        id: NodeId,
        max_width: f32,
        text_engine: &mut TextEngine,
    ) -> Size {
        let scale = self.scale_factor;
        let text_scale = self.preferences.text_scale;
        let Some(n) = self.node_mut(id) else {
            return Size::ZERO;
        };
        let NodeContent::TextInput {
            editor,
            style,
            placeholder,
            placeholder_color,
            cached,
            ..
        } = &mut n.content
        else {
            return Size::ZERO;
        };

        let display = editor.display_text();
        let mut effective = style.clone();
        effective.size *= text_scale;
        let (content, color) = if display.is_empty() {
            (placeholder.as_str(), *placeholder_color)
        } else {
            (display.as_str(), effective.color)
        };
        effective.color = color;
        let opt_max = if max_width.is_finite() && editor.multiline {
            Some(max_width)
        } else {
            None
        };
        let shaped = text_engine.shape(content, &effective, opt_max, scale);
        let min_h = effective.size * effective.line_height;
        let sz = Size::new(
            shaped.logical_size.width.max(120.0),
            shaped.logical_size.height.max(min_h),
        );
        *cached = Some(shaped);
        sz
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_flex(
        &mut self,
        children: &[NodeId],
        is_row: bool,
        cross_definite: bool,
        gap: f32,
        align: Align,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut visible_children = Vec::with_capacity(children.len());
        let mut total_grow = 0.0_f32;
        for &cid in children {
            if let Some(c) = self.node(cid)
                && c.visible
                && c.style.display != DisplayMode::None
            {
                if !matches!(c.style.overlay, OverlayKind::None) {
                    overlays.push(cid);
                    continue;
                }
                total_grow += c.style.flex_grow.max(0.0);
                visible_children.push(cid);
            }
        }
        if visible_children.is_empty() {
            return Size::ZERO;
        }

        let total_gaps = gap * ((visible_children.len().saturating_sub(1)) as f32);
        let main_limit = if is_row {
            inner_max.width
        } else {
            inner_max.height
        };
        let cross_limit = if is_row {
            inner_max.height
        } else {
            inner_max.width
        };

        // Pass 1: measure non-growing children first so remaining space is distributed to `flex_grow`.
        let mut used_main = total_gaps;
        let mut max_cross = 0.0_f32;
        let mut sizes = vec![Size::ZERO; visible_children.len()];

        for (i, &cid) in visible_children.iter().enumerate() {
            let grow = self.node(cid).map_or(0.0, |c| c.style.flex_grow);
            if grow > 0.0 {
                continue;
            }
            let margin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin);
            let child_constraints = if is_row {
                BoxConstraints {
                    min: Size::new(
                        0.0,
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.vertical_sum()).max(0.0)
                        } else {
                            0.0
                        },
                    ),
                    max: Size::new(
                        (main_limit - used_main - margin.horizontal_sum()).max(0.0),
                        (cross_limit - margin.vertical_sum()).max(0.0),
                    ),
                }
            } else {
                BoxConstraints {
                    min: Size::new(
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.horizontal_sum()).max(0.0)
                        } else {
                            0.0
                        },
                        0.0,
                    ),
                    max: Size::new(
                        (cross_limit - margin.horizontal_sum()).max(0.0),
                        if main_limit.is_finite() {
                            (main_limit - used_main - margin.vertical_sum()).max(0.0)
                        } else {
                            f32::INFINITY
                        },
                    ),
                }
            };
            let sz = self.layout_node(cid, child_constraints, text_engine, overlays);
            sizes[i] = sz;
            if is_row {
                used_main += sz.width + margin.horizontal_sum();
                max_cross = max_cross.max(sz.height + margin.vertical_sum());
            } else {
                used_main += sz.height + margin.vertical_sum();
                max_cross = max_cross.max(sz.width + margin.horizontal_sum());
            }
        }

        // Pass 2: distribute remaining main-axis space to `flex_grow` children.
        if total_grow > 0.0 {
            let remaining = if main_limit.is_finite() {
                (main_limit - used_main).max(0.0)
            } else {
                0.0
            };
            for (i, &cid) in visible_children.iter().enumerate() {
                let grow = self.node(cid).map_or(0.0, |c| c.style.flex_grow);
                if grow <= 0.0 {
                    continue;
                }
                let margin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin);
                let share = remaining * (grow / total_grow);
                let child_constraints = if is_row {
                    let w = (share - margin.horizontal_sum()).max(0.0);
                    let h_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.vertical_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w, h_min),
                        max: Size::new(w, (cross_limit - margin.vertical_sum()).max(0.0)),
                    }
                } else {
                    let h = (share - margin.vertical_sum()).max(0.0);
                    let w_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.horizontal_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w_min, h),
                        max: Size::new((cross_limit - margin.horizontal_sum()).max(0.0), h),
                    }
                };
                let sz = self.layout_node(cid, child_constraints, text_engine, overlays);
                sizes[i] = sz;
                if is_row {
                    used_main += sz.width + margin.horizontal_sum();
                    max_cross = max_cross.max(sz.height + margin.vertical_sum());
                } else {
                    used_main += sz.height + margin.vertical_sum();
                    max_cross = max_cross.max(sz.width + margin.horizontal_sum());
                }
            }
        }

        if is_row {
            Size::new(used_main, max_cross)
        } else {
            Size::new(max_cross, used_main)
        }
    }

    fn layout_flex_row_wrap(
        &mut self,
        children: &[NodeId],
        gap: f32,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut cursor_x = 0.0_f32;
        let mut line_h = 0.0_f32;
        let mut total_h = 0.0_f32;
        let mut max_w = 0.0_f32;

        for &cid in children {
            let Some((vis, disp, overlay, margin)) = self
                .node(cid)
                .map(|c| (c.visible, c.style.display, c.style.overlay, c.style.margin))
            else {
                continue;
            };
            if !vis || disp == DisplayMode::None {
                continue;
            }
            if !matches!(overlay, OverlayKind::None) {
                overlays.push(cid);
                continue;
            }
            let sz = self.layout_node(
                cid,
                BoxConstraints {
                    min: Size::ZERO,
                    max: Size::new(
                        (inner_max.width - margin.horizontal_sum()).max(0.0),
                        (inner_max.height - margin.vertical_sum()).max(0.0),
                    ),
                },
                text_engine,
                overlays,
            );
            let item_w = sz.width + margin.horizontal_sum();
            let item_h = sz.height + margin.vertical_sum();
            if cursor_x > 0.0 && cursor_x + gap + item_w > inner_max.width + 0.5 {
                max_w = max_w.max(cursor_x);
                total_h += line_h + gap;
                cursor_x = item_w;
                line_h = item_h;
            } else {
                if cursor_x > 0.0 {
                    cursor_x += gap;
                }
                cursor_x += item_w;
                line_h = line_h.max(item_h);
            }
        }
        max_w = max_w.max(cursor_x);
        total_h += line_h;
        Size::new(max_w, total_h)
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_grid(
        &mut self,
        children: &[NodeId],
        columns: &[GridTrack],
        auto_fit_min: f32,
        gap: f32,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let avail_w = if inner_max.width.is_finite() {
            inner_max.width
        } else {
            800.0
        };
        let col_widths = resolve_grid_columns(columns, auto_fit_min, gap, avail_w);
        let col_count = col_widths.len().max(1);

        let mut total_h = 0.0_f32;
        let mut row_h = 0.0_f32;
        let mut col_idx = 0_usize;

        for &cid in children {
            let Some(c) = self.node(cid) else { continue };
            if !c.visible || c.style.display == DisplayMode::None {
                continue;
            }
            if !matches!(c.style.overlay, OverlayKind::None) {
                overlays.push(cid);
                continue;
            }
            let cw = col_widths[col_idx];
            let sz = self.layout_node(
                cid,
                BoxConstraints {
                    min: Size::new(cw, 0.0),
                    max: Size::new(cw, f32::INFINITY),
                },
                text_engine,
                overlays,
            );
            row_h = row_h.max(sz.height);
            col_idx += 1;
            if col_idx == col_count {
                total_h += row_h + gap;
                row_h = 0.0;
                col_idx = 0;
            }
        }
        if col_idx > 0 {
            total_h += row_h;
        } else if total_h > 0.0 {
            total_h -= gap;
        }
        Size::new(avail_w, total_h)
    }

    fn layout_stack(
        &mut self,
        children: &[NodeId],
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut max_w = 0.0_f32;
        let mut max_h = 0.0_f32;
        for &cid in children {
            let sz = self.layout_node(cid, BoxConstraints::loose(inner_max), text_engine, overlays);
            max_w = max_w.max(sz.width);
            max_h = max_h.max(sz.height);
        }
        Size::new(max_w, max_h)
    }

    fn materialize_virtual_list(
        &mut self,
        id: NodeId,
        viewport_size: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) {
        let (initial_positions, builder, pad) = {
            let Some(n) = self.node_mut(id) else {
                return;
            };
            let pad = n.style.padding;
            let vh = (viewport_size.height - pad.vertical_sum()).max(1.0);
            let NodeContent::VirtualList { state, builder, .. } = &mut n.content else {
                return;
            };
            let positions = state.layout_window(vh);
            (positions, Rc::clone(builder), pad)
        };

        // Pass 1: mount & measure every item in the initial window.
        let inner_w = (viewport_size.width - pad.horizontal_sum()).max(1.0);
        let mut needed: Vec<usize> = initial_positions.iter().map(|&(i, _)| i).collect();

        for &idx in &needed {
            let existing = self.node(id).and_then(|n| {
                if let NodeContent::VirtualList { visible_slots, .. } = &n.content {
                    visible_slots.get(&idx).copied()
                } else {
                    None
                }
            });
            let cid = if let Some(cid) = existing {
                cid
            } else {
                let view = builder(idx);
                let cid = view.mount(self);
                if let Some(c) = self.node_mut(cid) {
                    c.parent = Some(id);
                }
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList { visible_slots, .. } = &mut n.content
                {
                    visible_slots.insert(idx, cid);
                }
                cid
            };

            let sz = self.layout_node(
                cid,
                BoxConstraints {
                    min: Size::new(inner_w, 0.0),
                    max: Size::new(inner_w, f32::INFINITY),
                },
                text_engine,
                overlays,
            );
            if let Some(n) = self.node_mut(id)
                && let NodeContent::VirtualList { state, .. } = &mut n.content
            {
                state.record_measured_height(idx, sz.height);
            }
        }

        // Pass 2: recompute exact positions using true measured heights, and mount any newly exposed
        // item if real heights were shorter than `estimated_height` (guarantees 100% full viewport!).
        let final_positions = {
            let Some(n) = self.node_mut(id) else { return };
            let vh = (viewport_size.height - pad.vertical_sum()).max(1.0);
            if let NodeContent::VirtualList { state, .. } = &mut n.content {
                state.layout_window(vh)
            } else {
                Vec::new()
            }
        };

        let mut measured_new = false;
        for &(idx, _) in &final_positions {
            let has = self.node(id).is_some_and(|n| {
                if let NodeContent::VirtualList { visible_slots, .. } = &n.content {
                    visible_slots.contains_key(&idx)
                } else {
                    false
                }
            });
            if !has {
                let view = builder(idx);
                let cid = view.mount(self);
                if let Some(c) = self.node_mut(cid) {
                    c.parent = Some(id);
                }
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList { visible_slots, .. } = &mut n.content
                {
                    visible_slots.insert(idx, cid);
                }
                let sz = self.layout_node(
                    cid,
                    BoxConstraints {
                        min: Size::new(inner_w, 0.0),
                        max: Size::new(inner_w, f32::INFINITY),
                    },
                    text_engine,
                    overlays,
                );
                if let Some(n) = self.node_mut(id)
                    && let NodeContent::VirtualList { state, .. } = &mut n.content
                {
                    state.record_measured_height(idx, sz.height);
                }
                measured_new = true;
            }
        }

        let settled_positions = if measured_new {
            let vh = (viewport_size.height - pad.vertical_sum()).max(1.0);
            if let Some(n) = self.node_mut(id)
                && let NodeContent::VirtualList { state, .. } = &mut n.content
            {
                state.layout_window(vh)
            } else {
                final_positions
            }
        } else {
            final_positions
        };

        needed.clear();
        needed.extend(settled_positions.iter().map(|&(i, _)| i));

        // Recycle ALL items outside the settled visible + overscan window (including Pass-1 extras).
        let current_keys: Vec<usize> = self
            .node(id)
            .map(|n| {
                if let NodeContent::VirtualList { visible_slots, .. } = &n.content {
                    visible_slots.keys().copied().collect()
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
        let mut to_remove = Vec::new();
        for key in current_keys {
            if !needed.contains(&key)
                && let Some(n) = self.node_mut(id)
                && let NodeContent::VirtualList { visible_slots, .. } = &mut n.content
                && let Some(cid) = visible_slots.remove(&key)
            {
                to_remove.push(cid);
            }
        }
        for cid in to_remove {
            self.remove_subtree(cid);
        }

        if let Some(n) = self.node_mut(id)
            && let NodeContent::VirtualList { last_positions, .. } = &mut n.content
        {
            *last_positions = settled_positions;
        }
    }

    fn position_node(&mut self, id: NodeId, origin: Point, size: Size) {
        let Some((style, children, scroll_offset, is_virtual)) = self.node_mut(id).map(|n| {
            n.computed_rect = Rect::from_origin_size(origin, size);
            (
                n.style.clone(),
                n.children.clone(),
                n.scroll_offset,
                matches!(n.content, NodeContent::VirtualList { .. }),
            )
        }) else {
            return;
        };

        let content_origin = Point::new(
            origin.x + style.padding.left - scroll_offset.x,
            origin.y + style.padding.top - scroll_offset.y,
        );
        let inner_w = (size.width - style.padding.horizontal_sum()).max(0.0);
        let inner_h = (size.height - style.padding.vertical_sum()).max(0.0);

        if is_virtual {
            let placed: Vec<(NodeId, f32)> = {
                let Some(n) = self.node(id) else { return };
                let NodeContent::VirtualList {
                    visible_slots,
                    last_positions,
                    ..
                } = &n.content
                else {
                    return;
                };
                last_positions
                    .iter()
                    .filter_map(|&(idx, y)| visible_slots.get(&idx).map(|&cid| (cid, y)))
                    .collect()
            };
            for (cid, y) in placed {
                let csize = self.node(cid).map_or(Size::ZERO, |c| c.computed_rect.size);
                let item_origin = Point::new(
                    origin.x + style.padding.left,
                    origin.y + style.padding.top + y,
                );
                self.position_node(cid, item_origin, csize);
            }
            return;
        }

        let flow_children: Vec<NodeId> = children
            .into_iter()
            .filter(|&cid| {
                self.node(cid).is_some_and(|c| {
                    c.visible
                        && c.style.display != DisplayMode::None
                        && matches!(c.style.overlay, OverlayKind::None)
                })
            })
            .collect();

        match style.display {
            DisplayMode::FlexRow if style.flex_wrap => {
                let mut cursor_x = 0.0_f32;
                let mut cursor_y = 0.0_f32;
                let mut line_h = 0.0_f32;
                for cid in flow_children {
                    let (csize, cmargin) = self.node(cid).map_or((Size::ZERO, Edges::ZERO), |c| {
                        (c.computed_rect.size, c.style.margin)
                    });
                    let item_w = csize.width + cmargin.horizontal_sum();
                    let item_h = csize.height + cmargin.vertical_sum();
                    if cursor_x > 0.0 && cursor_x + style.gap + item_w > inner_w + 0.5 {
                        cursor_x = 0.0;
                        cursor_y += line_h + style.gap;
                        line_h = 0.0;
                    } else if cursor_x > 0.0 {
                        cursor_x += style.gap;
                    }
                    let pt = Point::new(
                        content_origin.x + cursor_x + cmargin.left,
                        content_origin.y + cursor_y + cmargin.top,
                    );
                    cursor_x += item_w;
                    line_h = line_h.max(item_h);
                    self.position_node(cid, pt, csize);
                }
            }
            DisplayMode::FlexRow | DisplayMode::FlexColumn => {
                let is_row = style.display == DisplayMode::FlexRow;
                let total_gaps = style.gap * ((flow_children.len().saturating_sub(1)) as f32);
                let total_main: f32 = flow_children
                    .iter()
                    .map(|&cid| {
                        let c = self.node(cid).expect("live child");
                        if is_row {
                            c.computed_rect.width() + c.style.margin.horizontal_sum()
                        } else {
                            c.computed_rect.height() + c.style.margin.vertical_sum()
                        }
                    })
                    .sum::<f32>()
                    + total_gaps;

                let avail_main = if is_row { inner_w } else { inner_h };
                let free = (avail_main - total_main).max(0.0);
                let (mut main_cursor, between_gap) = match style.justify {
                    Justify::Center => (free * 0.5, style.gap),
                    Justify::End => (free, style.gap),
                    Justify::SpaceBetween if flow_children.len() > 1 => {
                        (0.0, style.gap + free / ((flow_children.len() - 1) as f32))
                    }
                    Justify::Start | Justify::SpaceBetween => (0.0, style.gap),
                };

                for cid in flow_children {
                    let (csize, cmargin) = self.node(cid).map_or((Size::ZERO, Edges::ZERO), |c| {
                        (c.computed_rect.size, c.style.margin)
                    });
                    let child_origin = if is_row {
                        let cross_avail = (inner_h - cmargin.vertical_sum()).max(0.0);
                        let cy = match style.align {
                            Align::Start | Align::Stretch => cmargin.top,
                            Align::Center => {
                                cmargin.top + (cross_avail - csize.height).max(0.0) * 0.5
                            }
                            Align::End => cmargin.top + (cross_avail - csize.height).max(0.0),
                        };
                        let pt = Point::new(
                            content_origin.x + main_cursor + cmargin.left,
                            content_origin.y + cy,
                        );
                        main_cursor += csize.width + cmargin.horizontal_sum() + between_gap;
                        pt
                    } else {
                        let cross_avail = (inner_w - cmargin.horizontal_sum()).max(0.0);
                        let cx = match style.align {
                            Align::Start | Align::Stretch => cmargin.left,
                            Align::Center => {
                                cmargin.left + (cross_avail - csize.width).max(0.0) * 0.5
                            }
                            Align::End => cmargin.left + (cross_avail - csize.width).max(0.0),
                        };
                        let pt = Point::new(
                            content_origin.x + cx,
                            content_origin.y + main_cursor + cmargin.top,
                        );
                        main_cursor += csize.height + cmargin.vertical_sum() + between_gap;
                        pt
                    };
                    self.position_node(cid, child_origin, csize);
                }
            }
            DisplayMode::Grid => {
                let col_widths = resolve_grid_columns(
                    &style.grid_columns,
                    style.grid_auto_fit_min,
                    style.gap,
                    inner_w,
                );
                let col_count = col_widths.len().max(1);
                let mut col_x = vec![0.0_f32; col_count];
                let mut acc = 0.0_f32;
                for i in 0..col_count {
                    col_x[i] = acc;
                    acc += col_widths[i] + style.gap;
                }
                let mut col_idx = 0_usize;
                let mut y = 0.0_f32;
                let mut row_h = 0.0_f32;
                for cid in flow_children {
                    let csize = self.node(cid).map_or(Size::ZERO, |c| c.computed_rect.size);
                    let pt = Point::new(content_origin.x + col_x[col_idx], content_origin.y + y);
                    self.position_node(cid, pt, csize);
                    row_h = row_h.max(csize.height);
                    col_idx += 1;
                    if col_idx == col_count {
                        y += row_h + style.gap;
                        row_h = 0.0;
                        col_idx = 0;
                    }
                }
            }
            DisplayMode::Stack => {
                for cid in flow_children {
                    let csize = self.node(cid).map_or(Size::ZERO, |c| c.computed_rect.size);
                    let cx = match style.align {
                        Align::Start | Align::Stretch => 0.0,
                        Align::Center => (inner_w - csize.width).max(0.0) * 0.5,
                        Align::End => (inner_w - csize.width).max(0.0),
                    };
                    let cy = match style.justify {
                        Justify::Start | Justify::SpaceBetween => 0.0,
                        Justify::Center => (inner_h - csize.height).max(0.0) * 0.5,
                        Justify::End => (inner_h - csize.height).max(0.0),
                    };
                    self.position_node(
                        cid,
                        Point::new(content_origin.x + cx, content_origin.y + cy),
                        csize,
                    );
                }
            }
            DisplayMode::None => {}
        }
    }

    /// Top-layer overlay layout: `ModalDialog` (centered) & Popover (anchor-positioned + auto-flip).
    fn layout_overlay(&mut self, id: NodeId, text_engine: &mut TextEngine) {
        let Some(overlay_kind) = self.node(id).map(|n| n.style.overlay) else {
            return;
        };
        // Temporarily clear overlay flag while measuring its internal box.
        if let Some(n) = self.node_mut(id) {
            n.style.overlay = OverlayKind::None;
        }
        let mut nested = Vec::new();
        let max_size = Size::new(
            (self.viewport.width - 24.0).max(120.0),
            (self.viewport.height - 24.0).max(80.0),
        );
        let size = self.layout_node(
            id,
            BoxConstraints::loose(max_size),
            text_engine,
            &mut nested,
        );
        if let Some(n) = self.node_mut(id) {
            n.style.overlay = overlay_kind;
        }

        let origin = match overlay_kind {
            OverlayKind::ModalDialog { .. } => Point::new(
                ((self.viewport.width - size.width) * 0.5).max(12.0),
                ((self.viewport.height - size.height) * 0.5).max(12.0),
            ),
            OverlayKind::Popover {
                anchor,
                anchor_point,
                placement,
                offset,
                ..
            } => {
                let anchor_rect = if let Some(pt) = anchor_point {
                    Rect::new(pt.x, pt.y, 1.0, 1.0)
                } else if let Some(aid) = anchor
                    && let Some(an) = self.node(aid)
                {
                    an.computed_rect
                } else {
                    Rect::new(
                        self.viewport.width * 0.5,
                        self.viewport.height * 0.5,
                        1.0,
                        1.0,
                    )
                };
                compute_anchor_position(anchor_rect, size, placement, offset, self.viewport)
            }
            OverlayKind::None => Point::ZERO,
        };

        self.position_node(id, origin, size);
        for nested_id in nested {
            self.layout_overlay(nested_id, text_engine);
        }
    }

    // =========================================================================
    // Painting -> Flat DisplayList (with Frustum Culling & Top-Layer Stack)
    // =========================================================================

    pub fn paint(&mut self, text_engine: &mut TextEngine, list: &mut DisplayList) {
        let Some(root) = self.root else {
            return;
        };
        let viewport_clip = Rect::from_origin_size(Point::ZERO, self.viewport);
        let mut overlays = Vec::new();
        self.paint_node(root, viewport_clip, text_engine, list, &mut overlays);

        for overlay_id in overlays {
            if let Some(OverlayKind::ModalDialog { scrim, .. }) =
                self.node(overlay_id).map(|n| n.style.overlay)
                && scrim.a > 0.001
            {
                list.push(RenderCmd::Quad(Quad {
                    bounds: viewport_clip,
                    corners: Corners::ZERO,
                    fill: Brush::Solid(scrim),
                    border_color: Color::TRANSPARENT,
                    border_width: 0.0,
                }));
            }
            self.paint_node_unchecked(overlay_id, viewport_clip, text_engine, list);
        }
    }

    fn paint_node(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
        overlays: &mut Vec<NodeId>,
    ) {
        let Some((visible, overlay)) = self.node(id).map(|n| (n.visible, n.style.overlay)) else {
            return;
        };
        if !visible {
            return;
        }
        if !matches!(overlay, OverlayKind::None) {
            overlays.push(id);
            return;
        }
        self.paint_node_inner(id, parent_clip, text_engine, list, overlays);
    }

    fn paint_node_unchecked(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
    ) {
        let mut nested = Vec::new();
        self.paint_node_inner(id, parent_clip, text_engine, list, &mut nested);
    }

    fn paint_node_inner(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
        overlays: &mut Vec<NodeId>,
    ) {
        let Some((rect, style, interaction, hover_bg, active_bg, children)) =
            self.node(id).map(|n| {
                (
                    n.computed_rect,
                    n.style.clone(),
                    n.interaction,
                    n.hover_bg,
                    n.active_bg,
                    n.children.clone(),
                )
            })
        else {
            return;
        };

        if rect.is_empty() || style.opacity <= 0.001 {
            return;
        }
        if !rect.intersects(parent_clip) && style.shadow.is_none() {
            return;
        }

        let pushed_transform = !style.transform.is_identity();
        if pushed_transform {
            list.push(RenderCmd::PushTransform(style.transform));
        }
        let pushed_opacity = style.opacity < 0.999;
        if pushed_opacity {
            list.push(RenderCmd::PushOpacity(style.opacity));
        }

        // 1. Shadow (drawn outside element clip).
        if let Some(sh) = style.shadow
            && !self.preferences.high_contrast
        {
            list.push(RenderCmd::Shadow(BoxShadow {
                bounds: rect,
                corners: style.corners,
                color: sh.color,
                blur_radius: sh.blur_radius,
                spread: sh.spread,
                offset: sh.offset,
            }));
        }

        // 2. Bounded Dual-Kawase backdrop blur (glassmorphism).
        if let Some(blur) = style.backdrop_blur {
            list.push(RenderCmd::BackdropBlur(BackdropBlur {
                bounds: rect,
                corners: style.corners,
                radius: blur.radius,
                tint: blur.tint,
            }));
        }

        // 3. Background & border (compositing hover / active states cleanly).
        let effective_bg = if interaction.pressed && active_bg.is_some() {
            active_bg
        } else if interaction.hovered && hover_bg.is_some() {
            hover_bg
        } else {
            style.background
        };
        let effective_border_w = if self.preferences.high_contrast && style.shadow.is_some() {
            style.border_width.max(1.5)
        } else {
            style.border_width
        };

        if effective_bg.is_some() || effective_border_w > 0.01 {
            list.push(RenderCmd::Quad(Quad {
                bounds: rect,
                corners: style.corners,
                fill: effective_bg.unwrap_or(Brush::Solid(Color::TRANSPARENT)),
                border_color: style.border_color,
                border_width: effective_border_w,
            }));
        }

        // 4. Focus-visible ring (WCAG 2.4.7 / 1.4.11: distinct from click focus, outside clip!).
        if interaction.focus_visible {
            let ring_color =
                style
                    .focus_ring_color
                    .unwrap_or_else(|| match self.preferences.color_scheme {
                        ColorScheme::Dark => Color::oklch(0.78, 0.16, 235.0),
                        ColorScheme::Light => Color::oklch(0.45, 0.22, 255.0),
                    });
            let ring_rect = rect.outset(Edges::all(3.0));
            list.push(RenderCmd::Quad(Quad {
                bounds: ring_rect,
                corners: Corners::new(
                    style.corners.top_left + 3.0,
                    style.corners.top_right + 3.0,
                    style.corners.bottom_right + 3.0,
                    style.corners.bottom_left + 3.0,
                ),
                fill: Brush::Solid(Color::TRANSPARENT),
                border_color: ring_color,
                border_width: 2.0,
            }));
        }

        // 5. Clip overflow containers and paint content/children.
        let clips = style.overflow != Overflow::Visible;
        let child_clip = if clips {
            list.push(RenderCmd::PushClip {
                rect,
                corners: style.corners,
            });
            parent_clip.intersection(rect)
        } else {
            parent_clip
        };

        let text_origin = Point::new(
            rect.left() + style.padding.left,
            rect.top() + style.padding.top,
        );

        // Paint leaf content or virtual list items.
        let virtual_children: Option<Vec<NodeId>> = if let Some(n) = self.node_mut(id) {
            match &mut n.content {
                NodeContent::Container => None,
                NodeContent::Text { cached, .. } => {
                    if let Some(shaped) = cached {
                        text_engine.paint(shaped, text_origin, None, list);
                    }
                    None
                }
                NodeContent::TextInput {
                    editor,
                    style: tstyle,
                    caret_color,
                    selection_color,
                    cached,
                    ..
                } => {
                    if let Some(shaped) = cached {
                        if interaction.focused && editor.has_selection() {
                            let sel = editor.selection();
                            let r0 = shaped.caret_rect(sel.start, tstyle.size * tstyle.line_height);
                            let r1 = shaped.caret_rect(sel.end, tstyle.size * tstyle.line_height);
                            let sel_rect = Rect::new(
                                text_origin.x + r0.x().min(r1.x()),
                                text_origin.y + r0.y(),
                                (r1.x() - r0.x()).abs().max(4.0),
                                r0.height(),
                            );
                            list.push(RenderCmd::Quad(Quad {
                                bounds: sel_rect,
                                corners: Corners::all(3.0),
                                fill: Brush::Solid(*selection_color),
                                border_color: Color::TRANSPARENT,
                                border_width: 0.0,
                            }));
                        }
                        text_engine.paint(shaped, text_origin, None, list);
                        if interaction.focused {
                            let caret = if editor.display_text().is_empty() {
                                Rect::new(0.0, 0.0, 2.0, tstyle.size * tstyle.line_height)
                            } else {
                                shaped.caret_rect(editor.caret(), tstyle.size * tstyle.line_height)
                            };
                            list.push(RenderCmd::Quad(Quad {
                                bounds: Rect::new(
                                    text_origin.x + caret.x(),
                                    text_origin.y + caret.y(),
                                    2.0,
                                    caret.height(),
                                ),
                                corners: Corners::all(1.0),
                                fill: Brush::Solid(*caret_color),
                                border_color: Color::TRANSPARENT,
                                border_width: 0.0,
                            }));
                        }
                    }
                    None
                }
                NodeContent::VirtualList {
                    visible_slots,
                    last_positions,
                    ..
                } => Some(
                    last_positions
                        .iter()
                        .filter_map(|&(idx, _)| visible_slots.get(&idx).copied())
                        .collect(),
                ),
                NodeContent::Image {
                    width,
                    height,
                    rgba,
                    dirty,
                    atlas_slot,
                } => {
                    if (*dirty || atlas_slot.is_none()) && *width > 0 && *height > 0 {
                        let prev = atlas_slot.map(|(_, g, a)| (g, a));
                        *atlas_slot = text_engine.upsert_rgba_image(prev, *width, *height, rgba);
                        *dirty = false;
                    }
                    if let Some((tex_id, _, alloc)) = *atlas_slot {
                        list.push(RenderCmd::TexturedQuad(TexturedQuad {
                            bounds: rect,
                            uv: alloc.uv,
                            texture: tex_id,
                            tint: Color::WHITE,
                            corners: style.corners,
                            is_alpha_mask: false,
                        }));
                    }
                    None
                }
            }
        } else {
            None
        };

        if let Some(vchildren) = virtual_children {
            for cid in vchildren {
                self.paint_node(cid, child_clip, text_engine, list, overlays);
            }
        } else {
            for cid in children {
                self.paint_node(cid, child_clip, text_engine, list, overlays);
            }
        }

        // Scroll shadows + WCAG-contrast overlay scrollbar thumb for scrollable containers.
        if matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth)
            && let Some(n) = self.node(id)
        {
            let content_h = n.scroll_content_size.height;
            let view_h = rect.height();
            if content_h > view_h + 1.0 {
                let max_scroll = (content_h - view_h).max(1.0);
                let scroll_y = n.scroll_offset.y.clamp(0.0, max_scroll);
                let shadow_tint = match self.preferences.color_scheme {
                    ColorScheme::Dark => Color::BLACK.with_alpha(0.32),
                    ColorScheme::Light => Color::BLACK.with_alpha(0.14),
                };
                if scroll_y > 1.0 {
                    list.push(RenderCmd::Quad(Quad {
                        bounds: Rect::new(rect.left(), rect.top(), rect.width(), 12.0),
                        corners: Corners::ZERO,
                        fill: Brush::LinearGradient {
                            start: Point::new(rect.left(), rect.top()),
                            end: Point::new(rect.left(), rect.top() + 12.0),
                            color_start: shadow_tint,
                            color_end: Color::TRANSPARENT,
                        },
                        border_color: Color::TRANSPARENT,
                        border_width: 0.0,
                    }));
                }
                if scroll_y < max_scroll - 1.0 {
                    list.push(RenderCmd::Quad(Quad {
                        bounds: Rect::new(rect.left(), rect.bottom() - 12.0, rect.width(), 12.0),
                        corners: Corners::ZERO,
                        fill: Brush::LinearGradient {
                            start: Point::new(rect.left(), rect.bottom() - 12.0),
                            end: Point::new(rect.left(), rect.bottom()),
                            color_start: Color::TRANSPARENT,
                            color_end: shadow_tint,
                        },
                        border_color: Color::TRANSPARENT,
                        border_width: 0.0,
                    }));
                }
                let track_pad = 4.0;
                let track_h = (view_h - track_pad * 2.0).max(20.0);
                let thumb_h = ((view_h / content_h) * track_h).clamp(28.0, track_h);
                let thumb_y =
                    rect.top() + track_pad + (scroll_y / max_scroll) * (track_h - thumb_h);
                let thumb_w = if self.preferences.high_contrast {
                    8.0
                } else {
                    6.0
                };
                let thumb_color = match (
                    self.preferences.color_scheme,
                    self.preferences.high_contrast,
                ) {
                    (ColorScheme::Dark, true) => Color::oklch(0.82, 0.02, 255.0),
                    (ColorScheme::Dark, false) => Color::oklch(0.68, 0.02, 255.0).with_alpha(0.55),
                    (ColorScheme::Light, true) => Color::oklch(0.28, 0.02, 255.0),
                    (ColorScheme::Light, false) => Color::oklch(0.45, 0.02, 255.0).with_alpha(0.50),
                };
                list.push(RenderCmd::Quad(Quad {
                    bounds: Rect::new(rect.right() - thumb_w - 3.0, thumb_y, thumb_w, thumb_h),
                    corners: Corners::all(thumb_w * 0.5),
                    fill: Brush::Solid(thumb_color),
                    border_color: Color::TRANSPARENT,
                    border_width: 0.0,
                }));
            }
        }

        if clips {
            list.push(RenderCmd::PopClip);
        }
        if pushed_opacity {
            list.push(RenderCmd::PopOpacity);
        }
        if pushed_transform {
            list.push(RenderCmd::PopTransform);
        }
    }

    // =========================================================================
    // Hit-Testing, Pointer/Scroll/Keyboard/IME Routing & Focus Management
    // =========================================================================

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

    fn focus_first_inside(&mut self, container: NodeId) {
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

fn resolve_grid_columns(
    tracks: &[GridTrack],
    auto_fit_min: f32,
    gap: f32,
    avail_width: f32,
) -> Vec<f32> {
    if auto_fit_min > 0.0 {
        let count = (((avail_width + gap) / (auto_fit_min + gap)).floor() as usize).max(1);
        let col_w = ((avail_width - gap * ((count - 1) as f32)) / (count as f32)).max(1.0);
        return vec![col_w; count];
    }
    if tracks.is_empty() {
        return vec![avail_width];
    }
    let total_gaps = gap * ((tracks.len().saturating_sub(1)) as f32);
    let mut fixed = 0.0_f32;
    let mut fr_sum = 0.0_f32;
    for &t in tracks {
        match t {
            GridTrack::Px(px) => fixed += px,
            GridTrack::Fr(fr) => fr_sum += fr.max(0.0),
            GridTrack::Auto => fr_sum += 1.0,
            GridTrack::MinMax(min_w, _) => {
                fixed += min_w;
                fr_sum += 1.0;
            }
        }
    }
    let rem = (avail_width - total_gaps - fixed).max(0.0);
    tracks
        .iter()
        .map(|&t| match t {
            GridTrack::Px(px) => px,
            GridTrack::Fr(fr) if fr_sum > 0.0 => rem * (fr / fr_sum),
            GridTrack::Auto if fr_sum > 0.0 => rem / fr_sum,
            GridTrack::MinMax(min_w, max_w) => {
                let extra = if fr_sum > 0.0 { rem / fr_sum } else { 0.0 };
                (min_w + extra).clamp(min_w, max_w)
            }
            _ => 0.0,
        })
        .collect()
}

/// Computes viewport-aware anchor position with automatic axis flipping so dropdowns and
/// context menus never clip past window edges (Modern Web Guidance `viewport-aware-dropdowns`).
fn compute_anchor_position(
    anchor: Rect,
    popup_size: Size,
    placement: AnchorPlacement,
    offset: f32,
    viewport: Size,
) -> Point {
    let margin = 8.0_f32;
    let mut x = match placement {
        AnchorPlacement::BottomStart | AnchorPlacement::TopStart => anchor.left(),
        AnchorPlacement::BottomEnd | AnchorPlacement::TopEnd => anchor.right() - popup_size.width,
        AnchorPlacement::RightStart => anchor.right() + offset,
        AnchorPlacement::LeftStart => anchor.left() - popup_size.width - offset,
    };
    let mut y = match placement {
        AnchorPlacement::BottomStart | AnchorPlacement::BottomEnd => anchor.bottom() + offset,
        AnchorPlacement::TopStart | AnchorPlacement::TopEnd => {
            anchor.top() - popup_size.height - offset
        }
        AnchorPlacement::RightStart | AnchorPlacement::LeftStart => anchor.top(),
    };

    // Flip vertically if overflowing bottom/top.
    if y + popup_size.height + margin > viewport.height {
        let flipped = anchor.top() - popup_size.height - offset;
        if flipped >= margin {
            y = flipped;
        }
    } else if y < margin {
        let flipped = anchor.bottom() + offset;
        if flipped + popup_size.height + margin <= viewport.height {
            y = flipped;
        }
    }

    // Flip horizontally if overflowing right/left.
    if x + popup_size.width + margin > viewport.width {
        let flipped = anchor.left() - popup_size.width - offset;
        if flipped >= margin {
            x = flipped;
        }
    }

    Point::new(
        x.clamp(
            margin,
            (viewport.width - popup_size.width - margin).max(margin),
        ),
        y.clamp(
            margin,
            (viewport.height - popup_size.height - margin).max(margin),
        ),
    )
}
