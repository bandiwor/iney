//! Compact hot/cold layout, visual, overlay, and anchor-positioning style primitives for `iney-core`.

use std::rc::Rc;

use iney_math::{Color, Corners, Edges, Point, Transform2D};
use iney_render::{Brush, LinearGradient};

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
    /// Centered horizontally below the anchor (auto-flips to `Top` near bottom edge).
    Bottom,
    #[default]
    BottomStart,
    BottomEnd,
    /// Centered horizontally above the anchor (auto-flips to `Bottom` near top edge).
    Top,
    TopStart,
    TopEnd,
    /// Centered vertically to the right of the anchor (auto-flips to `Left` near right edge).
    Right,
    RightStart,
    /// Centered vertically to the left of the anchor (auto-flips to `Right` near left edge).
    Left,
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

/// Cold/rare style properties allocated lazily via `Option<Rc<StyleExtras>>` only for nodes that
/// set bounds, margins, grids, overlays, gradients, shadows, backdrop blur, transforms, or hit-slop.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleExtras {
    pub min_width: f32,
    pub min_height: f32,
    pub max_width: f32,
    pub max_height: f32,
    pub margin: Edges,
    pub scroll_padding: Edges,
    pub hit_slop: Edges,
    pub grid_columns: Vec<GridTrack>,
    /// Minimum column width for responsive `auto-fit` grids (overrides `grid_columns` when > 0).
    pub grid_auto_fit_min: f32,
    pub overlay: OverlayKind,
    pub bg_gradient: Option<LinearGradient>,
    pub shadow: Option<ShadowStyle>,
    pub backdrop_blur: Option<BackdropBlurStyle>,
    pub transform: Transform2D,
    pub focus_ring_color: Option<Color>,
}

impl Default for StyleExtras {
    fn default() -> Self {
        Self {
            min_width: 0.0,
            min_height: 0.0,
            max_width: f32::INFINITY,
            max_height: f32::INFINITY,
            margin: Edges::ZERO,
            scroll_padding: Edges::ZERO,
            hit_slop: Edges::ZERO,
            grid_columns: Vec::new(),
            grid_auto_fit_min: 0.0,
            overlay: OverlayKind::None,
            bg_gradient: None,
            shadow: None,
            backdrop_blur: None,
            transform: Transform2D::IDENTITY,
            focus_ring_color: None,
        }
    }
}

const STYLE_FLEX_WRAP: u8 = 1 << 0;
const STYLE_HAS_BG: u8 = 1 << 1;

/// Compact 112-byte hot node style stored inline inside the flat scene arena (down from ~376 B).
///
/// Cold properties live in `extras: Option<Rc<StyleExtras>>` (8 bytes via `NonNull` niche; O(1)
/// zero-allocation `Clone` during layout/paint, copy-on-write via `Rc::make_mut` on mutation).
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub padding: Edges,
    pub corners: Corners,
    pub border_color: Color,
    pub bg_color: Color,
    pub width: Length,
    pub height: Length,
    pub extras: Option<Rc<StyleExtras>>,
    pub flex_grow: f32,
    pub gap: f32,
    pub border_width: f32,
    pub opacity: f32,
    pub display: DisplayMode,
    pub align: Align,
    pub justify: Justify,
    pub overflow: Overflow,
    flags: u8,
}

const _: () = {
    assert!(size_of::<Option<Rc<StyleExtras>>>() == 8);
    assert!(size_of::<Style>() == 112);
};

impl Default for Style {
    fn default() -> Self {
        Self {
            padding: Edges::ZERO,
            corners: Corners::ZERO,
            border_color: Color::TRANSPARENT,
            bg_color: Color::TRANSPARENT,
            width: Length::Auto,
            height: Length::Auto,
            extras: None,
            flex_grow: 0.0,
            gap: 0.0,
            border_width: 0.0,
            opacity: 1.0,
            display: DisplayMode::FlexColumn,
            align: Align::Stretch,
            justify: Justify::Start,
            overflow: Overflow::Visible,
            flags: 0,
        }
    }
}

impl Style {
    #[inline]
    pub fn with_display(display: DisplayMode) -> Self {
        Self {
            display,
            ..Self::default()
        }
    }

    #[inline]
    pub fn extras_mut(&mut self) -> &mut StyleExtras {
        let rc = self
            .extras
            .get_or_insert_with(|| Rc::new(StyleExtras::default()));
        Rc::make_mut(rc)
    }

    #[inline]
    pub const fn flex_wrap(&self) -> bool {
        (self.flags & STYLE_FLEX_WRAP) != 0
    }

    #[inline]
    pub fn set_flex_wrap(&mut self, wrap: bool) {
        if wrap {
            self.flags |= STYLE_FLEX_WRAP;
        } else {
            self.flags &= !STYLE_FLEX_WRAP;
        }
    }

    #[inline]
    pub const fn has_bg(&self) -> bool {
        (self.flags & STYLE_HAS_BG) != 0
    }

    #[inline]
    pub fn set_bg_color(&mut self, color: Color) {
        self.bg_color = color;
        self.flags |= STYLE_HAS_BG;
        if let Some(ex) = self.extras.as_mut()
            && ex.bg_gradient.is_some()
        {
            Rc::make_mut(ex).bg_gradient = None;
        }
    }

    #[inline]
    pub fn set_background(&mut self, bg: Option<Brush>) {
        match bg {
            None => {
                self.bg_color = Color::TRANSPARENT;
                self.flags &= !STYLE_HAS_BG;
                if let Some(ex) = self.extras.as_mut()
                    && ex.bg_gradient.is_some()
                {
                    Rc::make_mut(ex).bg_gradient = None;
                }
            }
            Some(Brush::Solid(c)) => self.set_bg_color(c),
            Some(Brush::LinearGradient(g)) => {
                self.bg_color = Color::TRANSPARENT;
                self.flags |= STYLE_HAS_BG;
                self.extras_mut().bg_gradient = Some(*g);
            }
        }
    }

    #[inline]
    pub fn background(&self) -> Option<Brush> {
        if !self.has_bg() {
            return None;
        }
        if let Some(g) = self.bg_gradient() {
            Some(Brush::LinearGradient(Box::new(g)))
        } else {
            Some(Brush::Solid(self.bg_color))
        }
    }

    #[inline]
    pub fn bg_gradient(&self) -> Option<LinearGradient> {
        self.extras.as_ref().and_then(|e| e.bg_gradient)
    }

    #[inline]
    pub fn min_width(&self) -> f32 {
        self.extras.as_ref().map_or(0.0, |e| e.min_width)
    }

    #[inline]
    pub fn min_height(&self) -> f32 {
        self.extras.as_ref().map_or(0.0, |e| e.min_height)
    }

    #[inline]
    pub fn max_width(&self) -> f32 {
        self.extras.as_ref().map_or(f32::INFINITY, |e| e.max_width)
    }

    #[inline]
    pub fn max_height(&self) -> f32 {
        self.extras.as_ref().map_or(f32::INFINITY, |e| e.max_height)
    }

    #[inline]
    pub fn margin(&self) -> Edges {
        self.extras.as_ref().map_or(Edges::ZERO, |e| e.margin)
    }

    #[inline]
    pub fn scroll_padding(&self) -> Edges {
        self.extras
            .as_ref()
            .map_or(Edges::ZERO, |e| e.scroll_padding)
    }

    #[inline]
    pub fn hit_slop(&self) -> Edges {
        self.extras.as_ref().map_or(Edges::ZERO, |e| e.hit_slop)
    }

    #[inline]
    pub fn grid_columns(&self) -> &[GridTrack] {
        self.extras.as_deref().map_or(&[], |e| &e.grid_columns)
    }

    #[inline]
    pub fn set_grid_columns(&mut self, tracks: Vec<GridTrack>) {
        self.extras_mut().grid_columns = tracks;
    }

    #[inline]
    pub fn grid_auto_fit_min(&self) -> f32 {
        self.extras.as_ref().map_or(0.0, |e| e.grid_auto_fit_min)
    }

    #[inline]
    pub fn overlay(&self) -> OverlayKind {
        self.extras
            .as_ref()
            .map_or(OverlayKind::None, |e| e.overlay)
    }

    #[inline]
    pub fn set_overlay(&mut self, overlay: OverlayKind) {
        if matches!(overlay, OverlayKind::None) && self.extras.is_none() {
            return;
        }
        self.extras_mut().overlay = overlay;
    }

    #[inline]
    pub fn shadow(&self) -> Option<ShadowStyle> {
        self.extras.as_ref().and_then(|e| e.shadow)
    }

    #[inline]
    pub fn backdrop_blur(&self) -> Option<BackdropBlurStyle> {
        self.extras.as_ref().and_then(|e| e.backdrop_blur)
    }

    #[inline]
    pub fn transform(&self) -> Transform2D {
        self.extras
            .as_ref()
            .map_or(Transform2D::IDENTITY, |e| e.transform)
    }

    #[inline]
    pub fn focus_ring_color(&self) -> Option<Color> {
        self.extras.as_ref().and_then(|e| e.focus_ring_color)
    }

    #[inline]
    pub fn set_focus_ring_color(&mut self, color: Option<Color>) {
        if color.is_none() && self.extras.is_none() {
            return;
        }
        self.extras_mut().focus_ring_color = color;
    }
}
