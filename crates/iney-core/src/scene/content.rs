//! Out-of-line node content payloads (`Text`, `RichText`, `TextInput`, `VirtualList`, `Image`, `Canvas`)
//! and cold per-node rare state (`NodeRare`, `ScrollState`).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;

use iney_math::{Color, Size, Vec2};
use iney_reactive::ScopeId;
use iney_render::{AtlasAlloc, Brush, TextureId};
use iney_text::{RichText, RichTextPalette, ShapedText, TextEditor, TextStyle};

use super::canvas::CanvasNodeData;
use super::types::{
    ClickCallback, ContainerStyleFn, DragPayloadFn, DropCallback, FileDropCallback, FocusCallback,
    HoverCallback, ImeCallback, KeyCallback, KeyEventCallback, LayoutSizeCallback, PasteCallback,
    PointCallback, PointerDownEventCallback, PointerModsCallback, PointerRectCallback,
    ScrollStateCallback, TextCallback, VirtualItemBuilder, WheelCallback,
};
use crate::NodeId;
use crate::style::ScrollDirection;
use crate::virtual_list::VirtualListState;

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
        if a == b {
            return None;
        }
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
        if a == b {
            return None;
        }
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
    /// Last `estimated_scroll_y()` value delivered to `on_scroll_state` so layout-driven scroll
    /// adjustments (e.g. viewport resize or clamping) keep external scroll overlays synchronized.
    pub last_reported_scroll_y: f32,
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

/// Scroll state stored lazily inside `NodeRare` only for scrollable containers (`24 B`, and
/// `Option<ScrollState>` is also `24 B` via `ScrollDirection` enum niche).
#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollState {
    pub offset: Vec2,
    pub content_size: Size,
    /// Optional 0-based visible flow child index stored as `idx + 1` in `Option<NonZeroU32>`
    /// (4 B instead of `Option<usize>`'s 16 B).
    pending_scroll_child: Option<NonZeroU32>,
    pub last_dir: ScrollDirection,
}

impl ScrollState {
    #[inline]
    pub const fn pending_scroll_child(&self) -> Option<usize> {
        match self.pending_scroll_child {
            Some(nz) => Some((nz.get() - 1) as usize),
            None => None,
        }
    }

    #[inline]
    pub fn set_pending_scroll_child(&mut self, child_idx: Option<usize>) {
        self.pending_scroll_child = child_idx.and_then(|idx| {
            u32::try_from(idx)
                .ok()
                .and_then(|v| v.checked_add(1))
                .and_then(NonZeroU32::new)
        });
    }

    #[inline]
    pub fn take_pending_scroll_child(&mut self) -> Option<usize> {
        self.pending_scroll_child
            .take()
            .map(|nz| (nz.get() - 1) as usize)
    }
}

const _: () = {
    assert!(size_of::<ScrollState>() == 24);
    assert!(size_of::<Option<ScrollState>>() == 24);
};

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
    pub on_hover_move: Option<PointerRectCallback>,
    pub on_focus: Option<FocusCallback>,
    pub on_blur: Option<ClickCallback>,
    pub on_wheel: Option<WheelCallback>,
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
