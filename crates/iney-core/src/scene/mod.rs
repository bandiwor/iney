//! Flat arena scene graph, single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`,
//! `TopLayer` + `AnchorPositioning`, `VirtualList`), hit-testing, focus, accessibility, and paint.

mod input;
mod layout;
mod paint;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use iney_math::{Color, Corners, Edges, Point, Rect, Size, Transform2D, Vec2};
use iney_platform::{CursorShape, DecorationMode, ImeEvent, Key, Modifiers, SystemPreferences};
use iney_reactive::{ScopeId, Signal, create_signal, dispose_scope, with_scope};
use iney_render::{
    AtlasAlloc, BackdropBlur, BoxShadow, Brush, CanvasBuffer, CustomShaderPass, DisplayList, Quad,
    StrokeStyle, TextureId, VectorPath,
};
use iney_text::{RichText, RichTextPalette, ShapedText, TextEditor, TextStyle};

use crate::style::{OverlayKind, ScrollDirection, Style};
use crate::virtual_list::VirtualListState;
use crate::{LivePoliteness, NodeId, Role, next_generation};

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

const SEM_FOCUSABLE: u8 = 1 << 0;
const SEM_DISABLED: u8 = 1 << 1;
const SEM_INVALID: u8 = 1 << 2;
const SEM_INERT: u8 = 1 << 3;

/// Cold accessibility strings allocated only for nodes with explicit `aria_label`/`aria_description`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct A11yText {
    pub label: Option<String>,
    pub description: Option<String>,
}

/// Compact 16-byte accessibility metadata per node (down from 56 B).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Semantics {
    pub text: Option<Box<A11yText>>,
    pub role: Role,
    pub live: LivePoliteness,
    flags: u8,
}

impl Semantics {
    #[inline]
    pub const fn focusable(&self) -> bool {
        (self.flags & SEM_FOCUSABLE) != 0
    }

    #[inline]
    pub fn set_focusable(&mut self, v: bool) {
        if v {
            self.flags |= SEM_FOCUSABLE;
        } else {
            self.flags &= !SEM_FOCUSABLE;
        }
    }

    #[inline]
    pub const fn disabled(&self) -> bool {
        (self.flags & SEM_DISABLED) != 0
    }

    #[inline]
    pub fn set_disabled(&mut self, v: bool) {
        if v {
            self.flags |= SEM_DISABLED;
        } else {
            self.flags &= !SEM_DISABLED;
        }
    }

    #[inline]
    pub const fn invalid(&self) -> bool {
        (self.flags & SEM_INVALID) != 0
    }

    #[inline]
    pub fn set_invalid(&mut self, v: bool) {
        if v {
            self.flags |= SEM_INVALID;
        } else {
            self.flags &= !SEM_INVALID;
        }
    }

    #[inline]
    pub const fn inert(&self) -> bool {
        (self.flags & SEM_INERT) != 0
    }

    #[inline]
    pub fn set_inert(&mut self, v: bool) {
        if v {
            self.flags |= SEM_INERT;
        } else {
            self.flags &= !SEM_INERT;
        }
    }

    #[inline]
    pub fn label(&self) -> Option<&str> {
        self.text.as_deref().and_then(|t| t.label.as_deref())
    }

    #[inline]
    pub fn set_label(&mut self, label: Option<String>) {
        if label.is_none() && self.text.is_none() {
            return;
        }
        self.text.get_or_insert_with(Box::default).label = label;
    }

    #[inline]
    pub fn description(&self) -> Option<&str> {
        self.text.as_deref().and_then(|t| t.description.as_deref())
    }

    #[inline]
    pub fn set_description(&mut self, desc: Option<String>) {
        if desc.is_none() && self.text.is_none() {
            return;
        }
        self.text.get_or_insert_with(Box::default).description = desc;
    }
}

const INT_HOVERED: u8 = 1 << 0;
const INT_PRESSED: u8 = 1 << 1;
const INT_FOCUSED: u8 = 1 << 2;
const INT_FOCUS_VISIBLE: u8 = 1 << 3;
const INT_DROP_HOVERED: u8 = 1 << 4;

/// Compact 1-byte bitfield of live interaction flags (down from 4 B).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InteractionState(u8);

impl InteractionState {
    #[inline]
    pub const fn hovered(self) -> bool {
        (self.0 & INT_HOVERED) != 0
    }

    #[inline]
    pub fn set_hovered(&mut self, v: bool) {
        if v {
            self.0 |= INT_HOVERED;
        } else {
            self.0 &= !INT_HOVERED;
        }
    }

    #[inline]
    pub const fn pressed(self) -> bool {
        (self.0 & INT_PRESSED) != 0
    }

    #[inline]
    pub fn set_pressed(&mut self, v: bool) {
        if v {
            self.0 |= INT_PRESSED;
        } else {
            self.0 &= !INT_PRESSED;
        }
    }

    #[inline]
    pub const fn focused(self) -> bool {
        (self.0 & INT_FOCUSED) != 0
    }

    #[inline]
    pub fn set_focused(&mut self, v: bool) {
        if v {
            self.0 |= INT_FOCUSED;
        } else {
            self.0 &= !INT_FOCUSED;
        }
    }

    #[inline]
    pub const fn focus_visible(self) -> bool {
        (self.0 & INT_FOCUS_VISIBLE) != 0
    }

    #[inline]
    pub fn set_focus_visible(&mut self, v: bool) {
        if v {
            self.0 |= INT_FOCUS_VISIBLE;
        } else {
            self.0 &= !INT_FOCUS_VISIBLE;
        }
    }

    #[inline]
    pub const fn drop_hovered(self) -> bool {
        (self.0 & INT_DROP_HOVERED) != 0
    }

    #[inline]
    pub fn set_drop_hovered(&mut self, v: bool) {
        if v {
            self.0 |= INT_DROP_HOVERED;
        } else {
            self.0 &= !INT_DROP_HOVERED;
        }
    }
}

/// Typed drag-and-drop payload carried during an internal UI drag operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragPayload {
    /// Semantic MIME/domain tag matched against drop targets (e.g. `"kanban/card"`, `"tree/item"`).
    pub kind: String,
    /// Application-defined item identifier or serialized value.
    pub data: String,
    /// Human-readable preview label rendered in the floating cursor drag ghost.
    pub label: String,
}

impl DragPayload {
    pub fn new(kind: impl Into<String>, data: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            data: data.into(),
            label: label.into(),
        }
    }
}

/// Rich keyboard input event delivered to [`crate::View::on_key_event`] handlers (including
/// OS-composed UTF-8 text and synchronous clipboard paste payloads for custom editors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub key: Key,
    pub modifiers: Modifiers,
    pub text: Option<&'a str>,
    pub clipboard_in: Option<&'a str>,
}

/// Mutable side-effect context passed alongside [`KeyEvent`] so custom editable widgets (such as
/// code editors or terminals) can write directly to the OS clipboard without touching `Scene`.
#[derive(Debug, Default)]
pub struct KeyContext {
    pending_clipboard: Option<String>,
}

impl KeyContext {
    #[inline]
    pub fn set_clipboard(&mut self, text: impl Into<String>) {
        self.pending_clipboard = Some(text.into());
    }

    #[inline]
    pub(super) fn take_clipboard(&mut self) -> Option<String> {
        self.pending_clipboard.take()
    }
}

/// Rich pointer-down event delivered to [`crate::View::on_pointer_event`] handlers,
/// carrying cursor position, target bounds, live modifiers, and single/double/triple click count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerDownEvent {
    pub pos: Point,
    pub rect: Rect,
    pub modifiers: Modifiers,
    /// Consecutive click count (`1` = single, `2` = double, `3` = triple) within 400ms / 8px.
    pub click_count: u8,
}

/// Callback signatures stored on interactive nodes (cloned out before invoking to prevent re-entrancy).
pub type ClickCallback = Rc<dyn Fn()>;
pub type HoverCallback = Rc<dyn Fn(bool)>;
pub type PointCallback = Rc<dyn Fn(Point)>;
pub type PointerRectCallback = Rc<dyn Fn(Point, Rect)>;
pub type PointerModsCallback = Rc<dyn Fn(Point, Rect, Modifiers)>;
pub type PointerDownEventCallback = Rc<dyn Fn(PointerDownEvent)>;
pub type TextCallback = Rc<dyn Fn(&str)>;
pub type KeyCallback = Rc<dyn Fn(Key, Modifiers) -> bool>;
pub type KeyEventCallback = Rc<dyn Fn(&KeyEvent<'_>, &mut KeyContext) -> bool>;
pub type PasteCallback = Rc<dyn Fn(&str) -> bool>;
pub type ImeCallback = Rc<dyn Fn(&ImeEvent)>;
pub type ScrollStateCallback = Rc<dyn Fn(ScrollDirection, f32)>;
pub type ContainerStyleFn = Rc<dyn Fn(f32, &mut Style)>;
pub type LayoutSizeCallback = Rc<dyn Fn(Size)>;
pub type VirtualItemBuilder = Rc<dyn Fn(usize) -> crate::builder::View>;
pub type DragPayloadFn = Rc<dyn Fn() -> DragPayload>;
pub type DropCallback = Rc<dyn Fn(&DragPayload, Point, Rect)>;
pub type FileDropCallback = Rc<dyn Fn(&[PathBuf], Point)>;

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

/// Out-of-line text node payload so `NodeContent::Container` never pays for text shaping fields.
#[derive(Debug)]
pub struct TextNodeData {
    pub text: String,
    pub style: TextStyle,
    pub selectable: bool,
    pub selection_anchor: usize,
    pub selection_head: usize,
    pub selection_color: Color,
    pub cached: Option<ShapedText>,
    pub cached_width: f32,
}

impl TextNodeData {
    #[inline]
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        if !self.selectable || self.selection_anchor == self.selection_head {
            return None;
        }
        let a = self.selection_anchor.min(self.text.len());
        let b = self.selection_head.min(self.text.len());
        Some((a.min(b), a.max(b)))
    }

    #[inline]
    pub fn clear_selection(&mut self) {
        self.selection_anchor = 0;
        self.selection_head = 0;
    }
}

/// Out-of-line multi-style rich text payload with clickable links, spoilers, and mouse selection.
pub struct RichTextNodeData {
    pub rich: RichText,
    pub style: TextStyle,
    pub palette: RichTextPalette,
    pub selectable: bool,
    pub selection_anchor: usize,
    pub selection_head: usize,
    pub revealed_spoilers: Vec<u32>,
    pub hovered_link: Option<String>,
    pub on_link: Option<TextCallback>,
    pub cached: Option<ShapedText>,
    pub cached_width: f32,
}

impl std::fmt::Debug for RichTextNodeData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RichTextNodeData")
            .field("len", &self.rich.text.len())
            .field("spans", &self.rich.spans.len())
            .field("selectable", &self.selectable)
            .finish_non_exhaustive()
    }
}

impl RichTextNodeData {
    #[inline]
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        if !self.selectable || self.selection_anchor == self.selection_head {
            return None;
        }
        let a = self.selection_anchor.min(self.rich.text.len());
        let b = self.selection_head.min(self.rich.text.len());
        Some((a.min(b), a.max(b)))
    }

    #[inline]
    pub fn clear_selection(&mut self) {
        self.selection_anchor = 0;
        self.selection_head = 0;
    }
}

/// Out-of-line editable text-input payload.
#[derive(Debug)]
pub struct TextInputData {
    pub editor: TextEditor,
    pub style: TextStyle,
    pub placeholder: String,
    pub placeholder_color: Color,
    pub caret_color: Color,
    pub selection_color: Color,
    pub cached: Option<ShapedText>,
    pub cached_width: f32,
}

/// Out-of-line virtualized list payload (`O(visible)` materialized items).
pub struct VirtualListData {
    pub state: VirtualListState,
    pub builder: VirtualItemBuilder,
    /// Materialized visible slice `(item_index -> NodeId)` — strictly `O(visible)` nodes!
    pub visible_slots: HashMap<usize, NodeId>,
    /// Exact `(item_index, y_in_viewport)` placements computed after lazy height measurement.
    pub last_positions: Vec<(usize, f32)>,
    pub on_scroll_bottom_distance: Option<Rc<dyn Fn(f32)>>,
}

impl std::fmt::Debug for VirtualListData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualListData")
            .field("items", &self.state.item_count())
            .field("visible_slots", &self.visible_slots.len())
            .finish_non_exhaustive()
    }
}

/// Out-of-line live RGBA8 image / video canvas payload.
pub struct ImageNodeData {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
    pub dirty: bool,
    pub atlas_slot: Option<(TextureId, u64, AtlasAlloc)>,
}

impl ImageNodeData {
    /// Returns `true` iff this image has non-zero dimensions and enough RGBA8 bytes to upload.
    #[inline]
    pub(crate) fn has_valid_pixels(&self) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let Some(needed) = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return false;
        };
        self.rgba.len() >= needed
    }
}

impl std::fmt::Debug for ImageNodeData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageNodeData")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("dirty", &self.dirty)
            .finish_non_exhaustive()
    }
}

/// Programmable draw callback invoked ONLY when a [`NodeContent::Canvas`] node is invalidated
/// or resized (`0.0%` work when idle).
pub type CanvasCallback = Box<dyn FnMut(&mut CanvasContext<'_>)>;

/// Safe, local-coordinate drawing context passed to [`crate::canvas`] callbacks.
///
/// Supports both zero-rasterization GPU SDF primitives (`fill_rect`, `stroke_rect`, `shadow`,
/// `backdrop_blur`, `custom_shader`) and anti-aliased 2D vector paths (`fill_path`, `stroke_path`,
/// `draw_line`) backed by a lazily allocated, atlas-cached [`CanvasBuffer`].
pub struct CanvasContext<'a> {
    bounds: Rect,
    scale_factor: f32,
    display_list: &'a mut DisplayList,
    vector_buf: &'a mut Option<CanvasBuffer>,
    has_vector_pixels: &'a mut bool,
}

impl std::fmt::Debug for CanvasContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasContext")
            .field("bounds", &self.bounds)
            .field("scale_factor", &self.scale_factor)
            .finish_non_exhaustive()
    }
}

impl<'a> CanvasContext<'a> {
    pub(crate) fn new(
        bounds: Rect,
        scale_factor: f32,
        display_list: &'a mut DisplayList,
        vector_buf: &'a mut Option<CanvasBuffer>,
        has_vector_pixels: &'a mut bool,
    ) -> Self {
        Self {
            bounds,
            scale_factor,
            display_list,
            vector_buf,
            has_vector_pixels,
        }
    }

    #[inline]
    pub const fn bounds(&self) -> Rect {
        self.bounds
    }

    #[inline]
    pub const fn size(&self) -> Size {
        self.bounds.size
    }

    #[inline]
    pub const fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    #[inline]
    fn to_scene_rect(&self, local: Rect) -> Rect {
        Rect::from_origin_size(
            Point::new(
                self.bounds.origin.x + local.origin.x,
                self.bounds.origin.y + local.origin.y,
            ),
            local.size,
        )
    }

    /// Draws a GPU-accelerated SDF rounded rectangle in canvas-local coordinates.
    pub fn fill_rect(&mut self, local_rect: Rect, corners: Corners, fill: Brush) {
        self.display_list.push_quad(Quad {
            bounds: self.to_scene_rect(local_rect),
            corners,
            fill,
            border_color: Color::TRANSPARENT,
            border_width: 0.0,
        });
    }

    /// Convenience helper for drawing a solid-color GPU SDF rounded rectangle in canvas-local coordinates.
    pub fn fill_solid_rect(&mut self, local_rect: Rect, corners: Corners, color: Color) {
        self.fill_rect(local_rect, corners, Brush::Solid(color));
    }

    /// Draws a GPU-accelerated stroked rounded rectangle border in canvas-local coordinates.
    pub fn stroke_rect(
        &mut self,
        local_rect: Rect,
        corners: Corners,
        border_width: f32,
        color: Color,
    ) {
        self.display_list.push_quad(Quad {
            bounds: self.to_scene_rect(local_rect),
            corners,
            fill: Brush::Solid(Color::TRANSPARENT),
            border_color: color,
            border_width,
        });
    }

    /// Draws a GPU SDF soft box shadow in canvas-local coordinates.
    pub fn shadow(&mut self, mut shadow: BoxShadow) {
        shadow.bounds = self.to_scene_rect(shadow.bounds);
        self.display_list.push_shadow(shadow);
    }

    /// Applies a GPU Dual-Kawase backdrop blur in canvas-local coordinates.
    pub fn backdrop_blur(&mut self, mut blur: BackdropBlur) {
        blur.bounds = self.to_scene_rect(blur.bounds);
        self.display_list.push_backdrop_blur(blur);
    }

    /// Records a validated custom SPIR-V shader pass covering `local_rect`.
    pub fn custom_shader(&mut self, mut pass: CustomShaderPass) -> std::io::Result<()> {
        pass.bounds = self.to_scene_rect(pass.bounds);
        let _ = self.display_list.push_custom_shader(pass)?;
        Ok(())
    }

    fn ensure_vector_buf(&mut self) -> &mut CanvasBuffer {
        let pw = (self.bounds.width() * self.scale_factor).round().max(1.0) as u32;
        let ph = (self.bounds.height() * self.scale_factor).round().max(1.0) as u32;
        let buf = self
            .vector_buf
            .get_or_insert_with(|| CanvasBuffer::new(pw, ph));
        if !*self.has_vector_pixels {
            buf.resize(pw, ph);
            *self.has_vector_pixels = true;
        }
        buf
    }

    /// Fills a 2D [`VectorPath`] (Bezier curves, polygons, circles) with 4x supersampled AA.
    pub fn fill_path(&mut self, path: &VectorPath, color: Color) {
        let scale = self.scale_factor;
        self.ensure_vector_buf().fill_path(path, scale, color);
    }

    /// Strokes a 2D [`VectorPath`] with anti-aliased caps and thickness.
    pub fn stroke_path(&mut self, path: &VectorPath, color: Color, style: StrokeStyle) {
        let scale = self.scale_factor;
        self.ensure_vector_buf()
            .stroke_path(path, scale, color, style);
    }

    /// Draws an anti-aliased line segment in canvas-local coordinates.
    pub fn draw_line(&mut self, a: Point, b: Point, width: f32, color: Color) {
        let scale = self.scale_factor;
        self.ensure_vector_buf()
            .draw_line(a, b, width, scale, color);
    }
}

/// Out-of-line programmable GPU/vector canvas payload with dirty-invalidation caching.
pub struct CanvasNodeData {
    pub draw: CanvasCallback,
    pub dirty: bool,
    pub last_bounds: Rect,
    pub last_scale: f32,
    pub cached_commands: DisplayList,
    pub vector_buf: Option<CanvasBuffer>,
    pub vector_atlas_slot: Option<(TextureId, u64, AtlasAlloc)>,
    pub has_vector_pixels: bool,
    pub vector_dirty: bool,
}

impl std::fmt::Debug for CanvasNodeData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasNodeData")
            .field("dirty", &self.dirty)
            .field("last_bounds", &self.last_bounds)
            .field("cached_cmds", &self.cached_commands.commands.len())
            .field("has_vector_pixels", &self.has_vector_pixels)
            .finish_non_exhaustive()
    }
}

/// Compact 16-byte node-specific payload (down from ~500 B via boxed heavy variants).
pub enum NodeContent {
    Container,
    Text(Box<TextNodeData>),
    RichText(Box<RichTextNodeData>),
    TextInput(Box<TextInputData>),
    VirtualList(Box<VirtualListData>),
    Image(Box<ImageNodeData>),
    Canvas(Box<CanvasNodeData>),
}

/// Shared immutable RGBA8 frame payload (`Send + Sync`) for reactive `image_canvas` / video nodes.
///
/// An empty frame (`width == 0`, `height == 0`, or insufficient `rgba` bytes for `width * height * 4`)
/// clears any previously uploaded atlas pixels and renders nothing.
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
            Self::Text(d) => f.debug_struct("Text").field("len", &d.text.len()).finish(),
            Self::RichText(d) => f
                .debug_struct("RichText")
                .field("len", &d.rich.text.len())
                .field("spans", &d.rich.spans.len())
                .finish(),
            Self::TextInput(d) => f
                .debug_struct("TextInput")
                .field("len", &d.editor.text().len())
                .finish(),
            Self::VirtualList(d) => f
                .debug_struct("VirtualList")
                .field("items", &d.state.item_count())
                .finish(),
            Self::Image(d) => f
                .debug_struct("Image")
                .field("width", &d.width)
                .field("height", &d.height)
                .finish(),
            Self::Canvas(d) => f
                .debug_struct("Canvas")
                .field("dirty", &d.dirty)
                .field("cached_cmds", &d.cached_commands.commands.len())
                .finish(),
        }
    }
}

/// Scroll state stored lazily inside `NodeRare` only for scrollable containers.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollState {
    pub offset: Vec2,
    pub content_size: Size,
    pub last_dir: ScrollDirection,
}

/// Cold per-node callbacks, interactive state backgrounds, and scroll state (`Option<Box<NodeRare>>` = 8 B).
#[derive(Default)]
pub struct NodeRare {
    pub scope: Option<ScopeId>,
    pub dynamic_children_scope: Option<ScopeId>,
    pub hover_bg: Option<Brush>,
    pub active_bg: Option<Brush>,
    pub drop_bg: Option<Brush>,
    pub scroll: Option<ScrollState>,
    pub on_click: Option<ClickCallback>,
    pub on_middle_click: Option<ClickCallback>,
    pub on_double_click: Option<ClickCallback>,
    pub on_hover: Option<HoverCallback>,
    pub on_pointer_down: Option<PointerRectCallback>,
    pub on_pointer_down_mods: Option<PointerModsCallback>,
    pub on_pointer_down_event: Option<PointerDownEventCallback>,
    pub on_pointer_move: Option<PointerRectCallback>,
    pub on_blur: Option<ClickCallback>,
    pub on_right_click: Option<PointCallback>,
    pub on_dismiss: Option<ClickCallback>,
    pub on_text_change: Option<TextCallback>,
    pub on_submit: Option<TextCallback>,
    pub on_key: Option<KeyCallback>,
    pub on_key_event: Option<KeyEventCallback>,
    pub on_shortcut: Option<KeyCallback>,
    pub on_paste: Option<PasteCallback>,
    pub on_ime: Option<ImeCallback>,
    pub on_scroll_state: Option<ScrollStateCallback>,
    pub container_query: Option<ContainerStyleFn>,
    pub on_layout_size: Option<LayoutSizeCallback>,
    pub drag_payload: Option<DragPayloadFn>,
    pub drop_accepts: Option<String>,
    pub on_drop: Option<DropCallback>,
    pub on_drop_hover: Option<HoverCallback>,
    pub on_file_drop: Option<FileDropCallback>,
    pub on_file_drag_over: Option<HoverCallback>,
}

impl std::fmt::Debug for NodeRare {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeRare")
            .field("has_click", &self.on_click.is_some())
            .field("has_scroll", &self.scroll.is_some())
            .finish_non_exhaustive()
    }
}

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
    SetModalScrim(NodeId, Color),
    SetVirtualCount(NodeId, usize),
    ScrollVirtualToBottom(NodeId),
    ScrollVirtualToIndex(NodeId, usize),
    ClearTextInput(NodeId),
    SetStyleFn(NodeId, Box<dyn FnOnce(&mut Style)>),
    SetAnchorPoint(NodeId, Point),
    SetAnchorNode(NodeId, Option<NodeId>),
    RebuildVirtualVisible(NodeId),
    RefreshVirtualVisible(NodeId),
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

/// Live-region screen-reader announcement emitted by `Scene`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveAnnouncement {
    pub politeness: LivePoliteness,
    pub message: String,
}

/// Live internal UI drag-and-drop session state.
#[derive(Debug, Clone)]
pub(super) struct ActiveUiDrag {
    pub source: NodeId,
    pub payload: DragPayload,
    pub pos: Point,
    pub hovered_target: Option<NodeId>,
}

/// Active primary touch contact tracked across `Started -> Moved -> Ended/Cancelled`.
#[derive(Debug, Clone, Copy)]
pub(super) struct ActiveTouch {
    pub id: i32,
    pub start_pos: Point,
    pub last_pos: Point,
    pub scrolling: bool,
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
    pub(super) active_ui_drag: Option<ActiveUiDrag>,
    active_touch: Option<ActiveTouch>,
    active_file_drag_target: Option<NodeId>,
    focused_node: Option<NodeId>,
    focus_return_stack: Vec<NodeId>,
    keyboard_navigation: bool,
    modifiers: Modifiers,
    pointer_pos: Point,
    cursor_shape: CursorShape,
    dirty_node_count: u32,
    pub(super) image_nodes: Vec<NodeId>,
    announcements: Vec<LiveAnnouncement>,
    needs_redraw: bool,
    pub(super) layout_dirty: bool,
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

    pub(super) fn node_scope(&self, id: NodeId) -> Option<ScopeId> {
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
    pub(super) fn run_in_node_scope<R>(&self, id: NodeId, f: impl FnOnce() -> R) -> R {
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
        let sig = create_signal(self.preferences);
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
    pub(super) fn rect_unchecked(&self, id: NodeId) -> Rect {
        self.rects
            .get(id.index as usize)
            .copied()
            .unwrap_or(Rect::ZERO)
    }

    #[inline]
    pub(super) fn set_node_rect(&mut self, id: NodeId, rect: Rect) {
        if let Some(slot) = self.rects.get_mut(id.index as usize) {
            *slot = rect;
        }
    }

    #[inline]
    pub(super) fn set_node_size(&mut self, id: NodeId, size: Size) {
        if let Some(slot) = self.rects.get_mut(id.index as usize) {
            slot.size = size;
        }
    }

    pub fn focused_rect(&self) -> Option<Rect> {
        self.focused_node
            .filter(|&id| self.node(id).is_some())
            .map(|id| self.rects[id.index as usize])
    }

    pub fn live_node_count(&self) -> usize {
        self.nodes.iter().filter(|n| n.is_alive()).count()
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
        let (children, virtual_slots, scope, dyn_scope) = {
            let Some(n) = self.node_mut(id) else {
                return;
            };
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
            (ch, vslots, scope, dyn_scope)
        };
        self.rects[id.index as usize] = Rect::ZERO;
        self.free_list.push(id.index);
        self.image_nodes.retain(|&n| n != id);
        self.hovered_chain.retain(|&n| n != id);
        self.pressed_chain.retain(|&n| n != id);
        if self.pressed_node == Some(id) {
            self.pressed_node = None;
        }
        if self.drag_capture_node == Some(id) {
            self.drag_capture_node = None;
        }
        if self.last_click.is_some_and(|(_, cid, _)| cid == id) {
            self.last_click = None;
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
        if self.active_ui_drag.as_ref().is_some_and(|d| d.source == id) {
            self.active_ui_drag = None;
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
                        matches!(n.style.overlay(), OverlayKind::ModalDialog { .. })
                    });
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
                            if let Some(fn_node) = self.node_mut(fid)
                                && let NodeContent::TextInput(data) = &mut fn_node.content
                            {
                                data.editor.set_preedit(None);
                            }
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
                            NodeContent::Text(data) => {
                                data.style.color = color;
                                n.dirty.insert(DirtyFlags::PAINT);
                            }
                            NodeContent::RichText(data) => {
                                data.style.color = color;
                                data.palette.text = color;
                                data.cached = None;
                                data.cached_width = -1.0;
                                n.dirty = DirtyFlags::ALL;
                                self.layout_dirty = true;
                            }
                            NodeContent::TextInput(data) => {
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
                    if let Some(n) = self.node_mut(id) {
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
                NodePatch::SetTransform(id, transform) => {
                    if let Some(n) = self.node_mut(id) {
                        n.style.extras_mut().transform = transform;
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
                    let mut scroll_y_val = 0.0_f32;
                    if let Some(n) = self.node_mut(id) {
                        if let NodeContent::VirtualList(vl) = &mut n.content {
                            vl.state.scroll_to_bottom(vh);
                            scroll_y_val = vl.state.estimated_scroll_y();
                            scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                            if let Some(cb) = vl.on_scroll_bottom_distance.clone() {
                                cb(0.0);
                            }
                        }
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                    if let Some(cb) = scroll_cb {
                        cb(ScrollDirection::Down, scroll_y_val);
                    }
                }
                NodePatch::ScrollVirtualToIndex(id, index) => {
                    let rect_h = self.node_rect(id).height();
                    let vh = if rect_h > 1.0 { rect_h } else { 400.0 };
                    let mut scroll_cb = None;
                    let mut scroll_y_val = 0.0_f32;
                    if let Some(n) = self.node_mut(id) {
                        if let NodeContent::VirtualList(vl) = &mut n.content {
                            vl.state.scroll_to_index(index, vh);
                            scroll_y_val = vl.state.estimated_scroll_y();
                            scroll_cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone());
                            if let Some(cb) = vl.on_scroll_bottom_distance.clone() {
                                cb(vl.state.distance_from_bottom(vh));
                            }
                        }
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                    if let Some(cb) = scroll_cb {
                        cb(ScrollDirection::Idle, scroll_y_val);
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
                    let (mutated, hidden_now) = if let Some(n) = self.node_mut(id) {
                        let was_displayed = n.is_displayed();
                        f(&mut n.style);
                        n.dirty = DirtyFlags::ALL;
                        (true, was_displayed && !n.is_displayed())
                    } else {
                        (false, false)
                    };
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
                        *anchor_point = Some(pt);
                        n.dirty = DirtyFlags::ALL;
                        self.layout_dirty = true;
                    }
                }
                NodePatch::SetAnchorNode(id, target) => {
                    if let Some(n) = self.node_mut(id)
                        && matches!(n.style.overlay(), OverlayKind::Popover { .. })
                        && let OverlayKind::Popover { anchor, .. } =
                            &mut n.style.extras_mut().overlay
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
        self.dirty_node_count = count;
        count
    }

    // =========================================================================
    // Single-Pass Layout Engine (Constraints -> Size + Top-Layer + VirtualList)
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
