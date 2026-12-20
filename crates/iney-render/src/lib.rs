//! Hybrid 2D/UI/Video GPU renderer (Vulkan 1.3+) and deterministic CPU/headless fallback.

pub mod atlas;
pub mod cpu;
pub mod stubs;
pub mod vector;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod vulkan;

use std::num::NonZeroU32;

use iney_math::{Color, Corners, Point, Rect, Size, Transform2D};

pub use atlas::{AtlasAlloc, ShelfAtlas};
pub use cpu::CpuRenderer;
pub use vector::{PathCmd, VectorPath};
#[cfg(target_os = "linux")]
pub use vulkan::ExportedDmabuf;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use vulkan::VulkanRenderer;

/// Non-zero identifier for a texture or glyph atlas page (`Option<TextureId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureId(pub NonZeroU32);

impl TextureId {
    pub const R8_DEFAULT: Self = Self(NonZeroU32::MIN);
    pub const RGBA_DEFAULT: Self = Self(match NonZeroU32::new(2) {
        Some(v) => v,
        None => unreachable!(),
    });

    #[inline]
    pub const fn new(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Non-zero identifier for a zero-copy external video surface (`Option<ExternalSurfaceId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalSurfaceId(pub NonZeroU32);

impl ExternalSurfaceId {
    #[inline]
    pub const fn new(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Index into `DisplayList::gradients` (reused per frame with zero allocations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GradientId(pub u32);

/// Non-zero 1-based index into `DisplayList::borders` (`Option<BorderId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BorderId(pub NonZeroU32);

/// Index into `DisplayList::shadows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShadowId(pub u32);

/// Non-zero 1-based index into `DisplayList::corners` (`Option<CornersId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CornersId(pub NonZeroU32);

/// Pixel format of an uploaded texture or atlas region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Single-channel alpha coverage mask (grayscale antialiased glyphs).
    R8,
    /// Linear or sRGB RGBA8 image / color emoji.
    Rgba8,
    /// Planar 4:2:0 YCbCr (hardware video output).
    Nv12,
}

/// Color matrix for YCbCr hardware video conversion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum YcbcrMatrix {
    #[default]
    Bt709,
    Bt2020,
    Bt601,
}

/// Descriptor for importing a zero-copy external video frame into the GPU renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalVideoPlane {
    pub dmabuf_fd: i32,
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
}

/// Linear `OKLab` gradient endpoints and colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearGradient {
    pub start: Point,
    pub end: Point,
    pub color_start: Color,
    pub color_end: Color,
}

/// Out-of-line quad border stored in `DisplayList::borders` only when `width > 0.01`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadBorder {
    pub color: Color,
    pub width: f32,
}

/// Fill style for quads and styles (`Option<Brush>` is 24 bytes via boxed gradient).
#[derive(Debug, Clone, PartialEq)]
pub enum Brush {
    Solid(Color),
    LinearGradient(Box<LinearGradient>),
}

impl Brush {
    #[inline]
    pub fn linear_gradient(start: Point, end: Point, color_start: Color, color_end: Color) -> Self {
        Self::LinearGradient(Box::new(LinearGradient {
            start,
            end,
            color_start,
            color_end,
        }))
    }
}

/// Compact `Copy` fill stored inline inside `RenderCmd::Quad` (20 bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuadFill {
    Solid(Color),
    Gradient(GradientId),
}

/// High-level SDF rounded rectangle / border descriptor pushed into a `DisplayList`.
#[derive(Debug, Clone, PartialEq)]
pub struct Quad {
    pub bounds: Rect,
    pub corners: Corners,
    pub fill: Brush,
    pub border_color: Color,
    pub border_width: f32,
}

/// Analytical Gaussian shadow primitive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub bounds: Rect,
    pub corners: Corners,
    pub color: Color,
    pub blur_radius: f32,
    pub spread: f32,
    pub offset: Point,
}

/// High-level textured quad descriptor (glyph, bitmap image, or rasterized vector).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TexturedQuad {
    pub bounds: Rect,
    pub uv: Rect,
    pub texture: TextureId,
    pub tint: Color,
    pub corners: Corners,
    pub is_alpha_mask: bool,
}

/// Bounded Dual-Kawase backdrop blur command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropBlur {
    pub bounds: Rect,
    pub corners: Corners,
    pub radius: f32,
    pub tint: Color,
}

/// Compact 64-byte (single cache-line) command stream entry executed by any `RenderBackend`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RenderCmd {
    PushClip {
        rect: Rect,
        corners: Corners,
    },
    PopClip,
    PushTransform(Transform2D),
    PopTransform,
    PushOpacity(f32),
    PopOpacity,
    Shadow(ShadowId),
    BackdropBlur(BackdropBlur),
    Quad {
        bounds: Rect,
        corners: Corners,
        fill: QuadFill,
        border: Option<BorderId>,
    },
    TexturedQuad {
        bounds: Rect,
        uv: Rect,
        tint: Color,
        texture: TextureId,
        corners: Option<CornersId>,
        is_alpha_mask: bool,
    },
    ExternalVideo {
        bounds: Rect,
        corners: Corners,
        surface: ExternalSurfaceId,
        matrix: YcbcrMatrix,
    },
}

const _: () = {
    assert!(size_of::<TextureId>() == 4);
    assert!(size_of::<Option<TextureId>>() == 4);
    assert!(size_of::<ExternalSurfaceId>() == 4);
    assert!(size_of::<Option<ExternalSurfaceId>>() == 4);
    assert!(size_of::<Option<BorderId>>() == 4);
    assert!(size_of::<Option<CornersId>>() == 4);
    assert!(size_of::<Brush>() == 24);
    assert!(size_of::<Option<Brush>>() == 24);
    assert!(size_of::<RenderCmd>() <= 64);
};

/// Per-frame recorded command buffer with reusable side arenas (zero per-frame heap allocations).
#[derive(Debug, Clone, Default)]
pub struct DisplayList {
    pub clear_color: Color,
    pub commands: Vec<RenderCmd>,
    pub gradients: Vec<LinearGradient>,
    pub borders: Vec<QuadBorder>,
    pub shadows: Vec<BoxShadow>,
    pub corners: Vec<Corners>,
    has_textured_quads: bool,
}

impl DisplayList {
    pub fn clear(&mut self, color: Color) {
        self.clear_color = color;
        self.commands.clear();
        self.gradients.clear();
        self.borders.clear();
        self.shadows.clear();
        self.corners.clear();
        self.has_textured_quads = false;
    }

    #[inline]
    pub fn has_textured_quads(&self) -> bool {
        self.has_textured_quads
    }

    #[inline]
    pub fn push(&mut self, cmd: RenderCmd) {
        if matches!(cmd, RenderCmd::TexturedQuad { .. }) {
            self.has_textured_quads = true;
        }
        self.commands.push(cmd);
    }

    #[inline]
    pub fn push_clip(&mut self, rect: Rect, corners: Corners) {
        self.commands.push(RenderCmd::PushClip { rect, corners });
    }

    #[inline]
    pub fn pop_clip(&mut self) {
        self.commands.push(RenderCmd::PopClip);
    }

    #[inline]
    pub fn push_transform(&mut self, t: Transform2D) {
        self.commands.push(RenderCmd::PushTransform(t));
    }

    #[inline]
    pub fn pop_transform(&mut self) {
        self.commands.push(RenderCmd::PopTransform);
    }

    #[inline]
    pub fn push_opacity(&mut self, alpha: f32) {
        self.commands.push(RenderCmd::PushOpacity(alpha));
    }

    #[inline]
    pub fn pop_opacity(&mut self) {
        self.commands.push(RenderCmd::PopOpacity);
    }

    #[inline]
    pub fn push_backdrop_blur(&mut self, blur: BackdropBlur) {
        self.commands.push(RenderCmd::BackdropBlur(blur));
    }

    #[inline]
    pub fn push_shadow(&mut self, shadow: BoxShadow) {
        let id = ShadowId(self.shadows.len() as u32);
        self.shadows.push(shadow);
        self.commands.push(RenderCmd::Shadow(id));
    }

    #[inline]
    pub fn push_quad(&mut self, quad: Quad) {
        let fill = match quad.fill {
            Brush::Solid(c) => QuadFill::Solid(c),
            Brush::LinearGradient(g) => {
                let id = GradientId(self.gradients.len() as u32);
                self.gradients.push(*g);
                QuadFill::Gradient(id)
            }
        };
        let border = if quad.border_width > 0.01 {
            self.borders.push(QuadBorder {
                color: quad.border_color,
                width: quad.border_width,
            });
            NonZeroU32::new(self.borders.len() as u32).map(BorderId)
        } else {
            None
        };
        self.commands.push(RenderCmd::Quad {
            bounds: quad.bounds,
            corners: quad.corners,
            fill,
            border,
        });
    }

    #[inline]
    pub fn push_solid_quad(
        &mut self,
        bounds: Rect,
        corners: Corners,
        color: Color,
        border_color: Color,
        border_width: f32,
    ) {
        let border = if border_width > 0.01 {
            self.borders.push(QuadBorder {
                color: border_color,
                width: border_width,
            });
            NonZeroU32::new(self.borders.len() as u32).map(BorderId)
        } else {
            None
        };
        self.commands.push(RenderCmd::Quad {
            bounds,
            corners,
            fill: QuadFill::Solid(color),
            border,
        });
    }

    #[inline]
    pub fn push_gradient_quad(&mut self, bounds: Rect, corners: Corners, gradient: LinearGradient) {
        let id = GradientId(self.gradients.len() as u32);
        self.gradients.push(gradient);
        self.commands.push(RenderCmd::Quad {
            bounds,
            corners,
            fill: QuadFill::Gradient(id),
            border: None,
        });
    }

    #[inline]
    pub fn push_textured_quad(&mut self, quad: TexturedQuad) {
        self.has_textured_quads = true;
        let corners = if quad.corners.max_radius() > 0.01 {
            self.corners.push(quad.corners);
            NonZeroU32::new(self.corners.len() as u32).map(CornersId)
        } else {
            None
        };
        self.commands.push(RenderCmd::TexturedQuad {
            bounds: quad.bounds,
            uv: quad.uv,
            tint: quad.tint,
            texture: quad.texture,
            corners,
            is_alpha_mask: quad.is_alpha_mask,
        });
    }

    #[inline]
    pub fn gradient(&self, id: GradientId) -> Option<LinearGradient> {
        self.gradients.get(id.0 as usize).copied()
    }

    #[inline]
    pub fn border(&self, id: BorderId) -> Option<QuadBorder> {
        self.borders.get((id.0.get() - 1) as usize).copied()
    }

    #[inline]
    pub fn shadow(&self, id: ShadowId) -> Option<BoxShadow> {
        self.shadows.get(id.0 as usize).copied()
    }

    #[inline]
    pub fn corners(&self, id: CornersId) -> Corners {
        self.corners
            .get((id.0.get() - 1) as usize)
            .copied()
            .unwrap_or(Corners::ZERO)
    }
}

/// Frame rendering statistics reported to the live performance HUD.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameStats {
    pub draw_calls: u32,
    pub instances: u32,
    /// CPU time spent encoding commands, staging uploads, and submitting to the queue (excludes fence wait).
    pub cpu_time_us: u64,
    /// GPU execution duration measured via hardware timestamp queries (`0` when unsupported / CPU backend).
    pub gpu_time_us: u64,
    /// Wall-clock CPU time spent waiting on GPU fence completion (`0` on CPU backend).
    pub fence_wait_us: u64,
}

/// Render backend abstraction (Vulkan 1.3+, CPU Headless, and future Metal / DX12).
pub trait RenderBackend {
    fn resize(&mut self, physical_size: Size, scale_factor: f32);
    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> TextureId;

    /// Fallible texture upload propagating GPU allocation or submission failures to the caller
    /// while leaving any previously uploaded texture valid.
    fn try_upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> std::io::Result<TextureId> {
        Ok(self.upload_texture(id, width, height, format, pixels))
    }

    /// Uploads only the modified sub-rectangle `(x, y, width, height)` from a full-atlas buffer
    /// `(atlas_width, atlas_height)`. Defaults to a full upload if the backend doesn't specialize it.
    #[allow(clippy::too_many_arguments)]
    fn upload_texture_subrect(
        &mut self,
        id: TextureId,
        atlas_width: u32,
        atlas_height: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        format: PixelFormat,
        atlas_pixels: &[u8],
    ) {
        let _ = self.try_upload_texture_subrect(
            id,
            atlas_width,
            atlas_height,
            x,
            y,
            width,
            height,
            format,
            atlas_pixels,
        );
    }

    /// Fallible sub-rectangle texture upload propagating GPU allocation or submission failures.
    #[allow(clippy::too_many_arguments)]
    fn try_upload_texture_subrect(
        &mut self,
        id: TextureId,
        atlas_width: u32,
        atlas_height: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        format: PixelFormat,
        atlas_pixels: &[u8],
    ) -> std::io::Result<()> {
        let _ = (x, y, width, height);
        self.try_upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels)?;
        Ok(())
    }
    fn render(&mut self, list: &DisplayList) -> std::io::Result<FrameStats>;
}
