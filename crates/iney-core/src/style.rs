//! Compact hot/cold layout, visual, overlay, and anchor-positioning style primitives for `iney-core`.

use std::fmt;
use std::rc::Rc;

use iney_math::{Color, Corners, Edges, OptColor, OptPoint, Point, Transform2D};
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
        anchor_point: OptPoint,
        placement: AnchorPlacement,
        offset: f32,
        light_dismiss: bool,
    },
}

const _: () = {
    assert!(size_of::<OverlayKind>() == 24);
};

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

/// Niche-optimized optional [`LinearGradient`] (`48 B` vs `52 B`, canonical `NaN` on `start.x`).
#[derive(Clone, Copy)]
pub struct OptLinearGradient(LinearGradient);

impl OptLinearGradient {
    pub const NONE: Self = Self(LinearGradient {
        start: Point::new(f32::NAN, 0.0),
        end: Point::ZERO,
        color_start: Color::TRANSPARENT,
        color_end: Color::TRANSPARENT,
    });

    #[inline]
    pub const fn some(mut g: LinearGradient) -> Self {
        if g.start.x.is_nan() {
            g.start.x = 0.0;
        }
        Self(g)
    }

    #[inline]
    pub const fn from_option(v: Option<LinearGradient>) -> Self {
        match v {
            Some(g) => Self::some(g),
            None => Self::NONE,
        }
    }

    #[inline]
    pub const fn is_some(self) -> bool {
        !self.0.start.x.is_nan()
    }

    #[inline]
    pub const fn get(self) -> Option<LinearGradient> {
        if self.is_some() { Some(self.0) } else { None }
    }
}

impl Default for OptLinearGradient {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptLinearGradient {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptLinearGradient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// Niche-optimized optional [`ShadowStyle`] (`32 B` vs `36 B`, canonical `NaN` on `blur_radius`).
#[derive(Clone, Copy)]
pub struct OptShadowStyle(ShadowStyle);

impl OptShadowStyle {
    pub const NONE: Self = Self(ShadowStyle {
        color: Color::TRANSPARENT,
        blur_radius: f32::NAN,
        spread: 0.0,
        offset: Point::ZERO,
    });

    #[inline]
    pub const fn some(mut s: ShadowStyle) -> Self {
        if s.blur_radius.is_nan() {
            s.blur_radius = 0.0;
        }
        Self(s)
    }

    #[inline]
    pub const fn from_option(v: Option<ShadowStyle>) -> Self {
        match v {
            Some(s) => Self::some(s),
            None => Self::NONE,
        }
    }

    #[inline]
    pub const fn is_some(self) -> bool {
        !self.0.blur_radius.is_nan()
    }

    #[inline]
    pub const fn get(self) -> Option<ShadowStyle> {
        if self.is_some() { Some(self.0) } else { None }
    }
}

impl Default for OptShadowStyle {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptShadowStyle {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptShadowStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// Niche-optimized optional [`BackdropBlurStyle`] (`20 B` vs `24 B`, canonical `NaN` on `radius`).
#[derive(Clone, Copy)]
pub struct OptBackdropBlurStyle(BackdropBlurStyle);

impl OptBackdropBlurStyle {
    pub const NONE: Self = Self(BackdropBlurStyle {
        radius: f32::NAN,
        tint: Color::TRANSPARENT,
    });

    #[inline]
    pub const fn some(mut b: BackdropBlurStyle) -> Self {
        if b.radius.is_nan() {
            b.radius = 0.0;
        }
        Self(b)
    }

    #[inline]
    pub const fn from_option(v: Option<BackdropBlurStyle>) -> Self {
        match v {
            Some(b) => Self::some(b),
            None => Self::NONE,
        }
    }

    #[inline]
    pub const fn is_some(self) -> bool {
        !self.0.radius.is_nan()
    }

    #[inline]
    pub const fn get(self) -> Option<BackdropBlurStyle> {
        if self.is_some() { Some(self.0) } else { None }
    }
}

impl Default for OptBackdropBlurStyle {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptBackdropBlurStyle {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptBackdropBlurStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// Cold/rare style properties allocated lazily via `Option<Rc<StyleExtras>>` only for nodes that
/// set bounds, margins, grids, overlays, gradients, shadows, backdrop blur, transforms, or hit-slop.
///
/// Compact `256 B` (exact 4 cache lines, down from `280 B` via `Opt*` niches).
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
    pub bg_gradient: OptLinearGradient,
    pub shadow: OptShadowStyle,
    pub backdrop_blur: OptBackdropBlurStyle,
    pub transform: Transform2D,
    pub focus_ring_color: OptColor,
}

const _: () = {
    assert!(size_of::<OptLinearGradient>() == 48);
    assert!(size_of::<OptShadowStyle>() == 32);
    assert!(size_of::<OptBackdropBlurStyle>() == 20);
    assert!(size_of::<StyleExtras>() == 256);
};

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
            bg_gradient: OptLinearGradient::NONE,
            shadow: OptShadowStyle::NONE,
            backdrop_blur: OptBackdropBlurStyle::NONE,
            transform: Transform2D::IDENTITY,
            focus_ring_color: OptColor::NONE,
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
            Rc::make_mut(ex).bg_gradient = OptLinearGradient::NONE;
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
                    Rc::make_mut(ex).bg_gradient = OptLinearGradient::NONE;
                }
            }
            Some(Brush::Solid(c)) => self.set_bg_color(c),
            Some(Brush::LinearGradient(g)) => {
                self.bg_color = Color::TRANSPARENT;
                self.flags |= STYLE_HAS_BG;
                self.extras_mut().bg_gradient = OptLinearGradient::some(*g);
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
        self.extras.as_ref().and_then(|e| e.bg_gradient.get())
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
        self.extras.as_ref().and_then(|e| e.shadow.get())
    }

    #[inline]
    pub fn set_shadow(&mut self, shadow: Option<ShadowStyle>) {
        if shadow.is_none() && self.extras.is_none() {
            return;
        }
        self.extras_mut().shadow = OptShadowStyle::from_option(shadow);
    }

    #[inline]
    pub fn backdrop_blur(&self) -> Option<BackdropBlurStyle> {
        self.extras.as_ref().and_then(|e| e.backdrop_blur.get())
    }

    #[inline]
    pub fn set_backdrop_blur(&mut self, blur: Option<BackdropBlurStyle>) {
        if blur.is_none() && self.extras.is_none() {
            return;
        }
        self.extras_mut().backdrop_blur = OptBackdropBlurStyle::from_option(blur);
    }

    #[inline]
    pub fn transform(&self) -> Transform2D {
        self.extras
            .as_ref()
            .map_or(Transform2D::IDENTITY, |e| e.transform)
    }

    #[inline]
    pub fn focus_ring_color(&self) -> Option<Color> {
        self.extras.as_ref().and_then(|e| e.focus_ring_color.get())
    }

    #[inline]
    pub fn set_focus_ring_color(&mut self, color: Option<Color>) {
        if color.is_none() && self.extras.is_none() {
            return;
        }
        self.extras_mut().focus_ring_color = OptColor::from_option(color);
    }
}
