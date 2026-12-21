//! Programmable GPU SDF and 2D vector canvas drawing context with dirty-invalidation caching.

use iney_math::{Color, Corners, Point, Rect, Size};
use iney_render::{
    AtlasAlloc, BackdropBlur, BoxShadow, Brush, CanvasBuffer, CustomShaderPass, DisplayList, Quad,
    StrokeStyle, TextureId, VectorPath,
};

/// Programmable draw callback invoked ONLY when a [`super::NodeContent::Canvas`] node is invalidated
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
