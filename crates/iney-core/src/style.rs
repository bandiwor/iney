//! Compact layout, visual, overlay, and anchor-positioning style primitives for `iney-core`.

use iney_math::{Color, Corners, Edges, Point, Transform2D};
use iney_render::Brush;

use crate::NodeId;

/// Sizing rule along a single axis.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
    Fill,
}

/// Layout algorithm used to arrange a node's children.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisplayMode {
    #[default]
    FlexColumn,
    FlexRow,
    Grid,
    Stack,
    None,
}

/// Cross-axis alignment inside Flex / Stack / Grid containers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Stretch,
    Start,
    Center,
    End,
}

/// Main-axis distribution inside Flex containers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// Track sizing rule for CSS-inspired Grid layouts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrack {
    Px(f32),
    Fr(f32),
    Auto,
    MinMax(f32, f32),
}

/// Overflow & scroll behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Overflow {
    #[default]
    Visible,
    Clip,
    ScrollY,
    ScrollX,
    ScrollBoth,
}

/// Scroll direction reported to scroll-state queries (e.g. auto-hiding top bars).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScrollDirection {
    #[default]
    Idle,
    Up,
    Down,
}

/// Preferred placement of a tethered popover/menu/tooltip relative to its anchor node.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AnchorPlacement {
    #[default]
    BottomStart,
    BottomEnd,
    TopStart,
    TopEnd,
    RightStart,
    LeftStart,
}

/// Top-layer overlay classification (zero z-index conflicts; mirrors HTML `<dialog>` / `[popover]`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum OverlayKind {
    #[default]
    None,
    /// Modal dialog rendered in the top layer with a backdrop scrim; marks underlying scene `inert`.
    ModalDialog { light_dismiss: bool, scrim: Color },
    /// Non-modal top-layer popover tethered to an optional anchor node or explicit screen point.
    Popover {
        anchor: Option<NodeId>,
        anchor_point: Option<Point>,
        placement: AnchorPlacement,
        offset: f32,
        light_dismiss: bool,
    },
}

/// Drop shadow visual specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowStyle {
    pub color: Color,
    pub blur_radius: f32,
    pub spread: f32,
    pub offset: Point,
}

/// Frosted-glass backdrop blur specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropBlurStyle {
    pub radius: f32,
    pub tint: Color,
}

/// Compact node style stored inline inside the flat scene arena.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub display: DisplayMode,
    pub width: Length,
    pub height: Length,
    pub min_width: f32,
    pub min_height: f32,
    pub max_width: f32,
    pub max_height: f32,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_wrap: bool,
    pub align: Align,
    pub justify: Justify,
    pub gap: f32,
    pub padding: Edges,
    pub margin: Edges,
    pub grid_columns: Vec<GridTrack>,
    /// Minimum column width for responsive `auto-fit` grids (overrides `grid_columns` when > 0).
    pub grid_auto_fit_min: f32,
    pub overflow: Overflow,
    pub scroll_padding: Edges,
    pub hit_slop: Edges,
    pub overlay: OverlayKind,

    // Visual properties
    pub background: Option<Brush>,
    pub border_color: Color,
    pub border_width: f32,
    pub corners: Corners,
    pub shadow: Option<ShadowStyle>,
    pub backdrop_blur: Option<BackdropBlurStyle>,
    pub opacity: f32,
    pub transform: Transform2D,
    pub focus_ring_color: Option<Color>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: DisplayMode::FlexColumn,
            width: Length::Auto,
            height: Length::Auto,
            min_width: 0.0,
            min_height: 0.0,
            max_width: f32::INFINITY,
            max_height: f32::INFINITY,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_wrap: false,
            align: Align::Stretch,
            justify: Justify::Start,
            gap: 0.0,
            padding: Edges::ZERO,
            margin: Edges::ZERO,
            grid_columns: Vec::new(),
            grid_auto_fit_min: 0.0,
            overflow: Overflow::Visible,
            scroll_padding: Edges::ZERO,
            hit_slop: Edges::ZERO,
            overlay: OverlayKind::None,
            background: None,
            border_color: Color::TRANSPARENT,
            border_width: 0.0,
            corners: Corners::ZERO,
            shadow: None,
            backdrop_blur: None,
            opacity: 1.0,
            transform: Transform2D::IDENTITY,
            focus_ring_color: None,
        }
    }
}
