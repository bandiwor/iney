use std::collections::HashMap;
use std::rc::Rc;

use iney_math::{Color, Rect};
use iney_platform::CursorShape;
use iney_render::DisplayList;
use iney_text::{RichText, RichTextPalette, TextEditor, TextStyle};

use super::View;
use crate::scene::{
    CanvasContext, CanvasNodeData, ImageFrame, ImageNodeData, NodeContent, RichTextNodeData,
    TextInputData, TextNodeData, VirtualItemBuilder, VirtualListData,
};
use crate::style::{AnchorPlacement, DisplayMode, Overflow, OverlayKind};
use crate::virtual_list::VirtualListState;
use crate::{NodeId, Role};

pub fn col() -> View {
    View::container(DisplayMode::FlexColumn)
}

pub fn row() -> View {
    View::container(DisplayMode::FlexRow)
}

pub fn grid() -> View {
    View::container(DisplayMode::Grid)
}

pub fn stack() -> View {
    View::container(DisplayMode::Stack)
}

pub fn scroll_y() -> View {
    col().overflow(Overflow::ScrollY)
}

pub fn scroll_x() -> View {
    row().overflow(Overflow::ScrollX)
}

/// Live RGBA8 image / video canvas node rendered directly via `iney-render` with rounded corners.
pub fn image_canvas(initial: ImageFrame) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.semantics.role = Role::Video;
    v.content = NodeContent::Image(Box::new(ImageNodeData {
        width: initial.width,
        height: initial.height,
        rgba: initial.rgba,
        dirty: true,
        atlas_slot: None,
    }));
    v
}

/// Programmable GPU & 2D vector canvas node (`NodeContent::Canvas`) with cached dirty-invalidation.
///
/// The `draw` callback runs ONLY on mount, resize, or reactive [`View::invalidate_canvas_when`]
/// triggers — never on idle frames (`0.0%` CPU/GPU idle invariant).
pub fn canvas(draw: impl FnMut(&mut CanvasContext<'_>) + 'static) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.semantics.role = Role::Image;
    v.content = NodeContent::Canvas(Box::new(CanvasNodeData {
        draw: Box::new(draw),
        dirty: true,
        last_bounds: Rect::ZERO,
        last_scale: 0.0,
        cached_commands: DisplayList::default(),
        vector_buf: None,
        vector_atlas_slot: None,
        has_vector_pixels: false,
        vector_dirty: false,
    }));
    v
}

pub fn text(content: impl Into<String>) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.content = NodeContent::Text(Box::new(TextNodeData {
        text: content.into(),
        style: TextStyle::default(),
        selectable: false,
        selection_anchor: 0,
        selection_head: 0,
        selection_color: Color::oklch(0.55, 0.18, 255.0).with_alpha(0.42),
        cached: None,
        cached_width: -1.0,
    }));
    v
}

/// Multi-style rich text node supporting bold/italic/code/strikethrough, clickable links,
/// interactive `||spoilers||`, and mouse selection + `Ctrl+C` copy.
pub fn rich_text(rich: RichText) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.content = NodeContent::RichText(Box::new(RichTextNodeData {
        rich,
        style: TextStyle::default(),
        palette: RichTextPalette::default(),
        selectable: true,
        selection_anchor: 0,
        selection_head: 0,
        revealed_spoilers: Vec::new(),
        hovered_link: None,
        on_link: None,
        cached: None,
        cached_width: -1.0,
    }));
    v
}

pub fn text_reactive(f: impl Fn() -> String + 'static) -> View {
    text("").bind_text(f)
}

pub fn text_input(placeholder: impl Into<String>) -> View {
    let mut v = View::container(DisplayMode::FlexRow);
    v.semantics.role = Role::TextInput;
    v.semantics.set_focusable(true);
    v.cursor = CursorShape::Text;
    v.content = NodeContent::TextInput(Box::new(TextInputData {
        editor: TextEditor::new(""),
        style: TextStyle::default(),
        placeholder: placeholder.into(),
        placeholder_color: Color::oklch(0.62, 0.015, 255.0),
        caret_color: Color::oklch(0.75, 0.17, 255.0),
        selection_color: Color::oklch(0.55, 0.18, 255.0).with_alpha(0.4),
        cached: None,
        cached_width: -1.0,
    }));
    v
}

pub fn virtual_list(
    initial_count: usize,
    estimated_item_height: f32,
    reverse_anchor: bool,
    item_builder: impl Fn(usize) -> View + 'static,
) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.style.overflow = Overflow::Clip;
    v.semantics.role = Role::List;
    v.content = NodeContent::VirtualList(Box::new(VirtualListData {
        state: VirtualListState::new(initial_count, estimated_item_height, reverse_anchor),
        builder: Rc::new(item_builder) as VirtualItemBuilder,
        visible_slots: HashMap::new(),
        last_positions: Vec::new(),
        last_reported_scroll_y: 0.0,
        on_scroll_bottom_distance: None,
    }));
    v
}

/// Top-layer modal dialog (dims backdrop, marks underlying tree `inert`, supports light-dismiss).
pub fn modal_dialog(light_dismiss: bool, scrim: Color) -> View {
    let mut v = col();
    v.semantics.role = Role::Dialog;
    v.style.set_overlay(OverlayKind::ModalDialog {
        light_dismiss,
        scrim,
    });
    v
}

/// Top-layer anchor-positioned popover / context menu (auto-flips at viewport boundaries).
pub fn popover(
    anchor: Option<NodeId>,
    placement: AnchorPlacement,
    offset: f32,
    light_dismiss: bool,
) -> View {
    let mut v = col();
    v.semantics.role = Role::Menu;
    v.style.set_overlay(OverlayKind::Popover {
        anchor,
        anchor_point: iney_math::OptPoint::NONE,
        placement,
        offset,
        light_dismiss,
    });
    v
}
