//! Hybrid 2D/UI/Video GPU renderer (Vulkan 1.3+) and deterministic CPU/headless fallback.

pub mod atlas;
pub mod cpu;
pub mod stubs;
pub mod vector;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod vulkan;

use std::borrow::Cow;
use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;

use iney_math::{Color, Corners, Point, Rect, Size, Transform2D};

pub use atlas::{AtlasAlloc, ShelfAtlas};
pub use cpu::CpuRenderer;
pub use vector::{CanvasBuffer, LineCap, PathCmd, StrokeStyle, VectorPath};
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

/// Non-zero 1-based index into `DisplayList::gradients` (`Option<GradientId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GradientId(pub NonZeroU32);

/// Non-zero 1-based index into `DisplayList::borders` (`Option<BorderId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BorderId(pub NonZeroU32);

/// Non-zero 1-based index into `DisplayList::shadows` (`Option<ShadowId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShadowId(pub NonZeroU32);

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

/// Official Khronos SPIR-V binary magic number (`0x0723_0203`).
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

/// Compact 4-byte non-zero 1-based handle into [`DisplayList::custom_shaders`] (`Option<ShaderPassId>` is 4 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShaderPassId(pub NonZeroU32);

/// Validated user-defined SPIR-V shader / render-to-texture pass recorded in a [`DisplayList`].
#[derive(Debug, Clone, PartialEq)]
pub struct CustomShaderPass {
    pub bounds: Rect,
    pub spirv_words: Arc<[u32]>,
    pub entry_point: Cow<'static, str>,
    pub push_constants: [u8; 64],
    pub push_len: u8,
    pub target_size: (u32, u32),
}

impl CustomShaderPass {
    /// Creates a validated custom SPIR-V shader pass descriptor.
    pub fn new(
        bounds: Rect,
        spirv_words: Arc<[u32]>,
        entry_point: impl Into<Cow<'static, str>>,
        push_bytes: &[u8],
    ) -> io::Result<Self> {
        validate_spirv_words(&spirv_words)?;
        if push_bytes.len() > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "custom shader push constants exceed 64-byte inline budget",
            ));
        }
        let mut push_constants = [0_u8; 64];
        push_constants[..push_bytes.len()].copy_from_slice(push_bytes);
        let tw = bounds.width().round().max(1.0) as u32;
        let th = bounds.height().round().max(1.0) as u32;
        Ok(Self {
            bounds,
            spirv_words,
            entry_point: entry_point.into(),
            push_constants,
            push_len: push_bytes.len() as u8,
            target_size: (tw, th),
        })
    }

    #[must_use]
    pub fn push_slice(&self) -> &[u8] {
        &self.push_constants[..usize::from(self.push_len)]
    }
}

/// Validates a SPIR-V module header (Khronos magic, minimum 5-word header, non-zero ID bound).
pub fn validate_spirv_words(words: &[u32]) -> io::Result<()> {
    if words.len() < 5 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SPIR-V module truncated (fewer than 5 header words)",
        ));
    }
    if words[0] != SPIRV_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid SPIR-V magic: {:#010x}", words[0]),
        ));
    }
    if words[3] == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SPIR-V header: zero ID bound",
        ));
    }
    Ok(())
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
    CustomShader(ShaderPassId),
}

const _: () = {
    assert!(size_of::<TextureId>() == 4);
    assert!(size_of::<Option<TextureId>>() == 4);
    assert!(size_of::<ExternalSurfaceId>() == 4);
    assert!(size_of::<Option<ExternalSurfaceId>>() == 4);
    assert!(size_of::<Option<BorderId>>() == 4);
    assert!(size_of::<Option<CornersId>>() == 4);
    assert!(size_of::<Option<GradientId>>() == 4);
    assert!(size_of::<Option<ShadowId>>() == 4);
    assert!(size_of::<ShaderPassId>() == 4);
    assert!(size_of::<Option<ShaderPassId>>() == 4);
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
    pub custom_shaders: Vec<CustomShaderPass>,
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
        self.custom_shaders.clear();
        self.has_textured_quads = false;
    }

    /// Records a validated custom SPIR-V shader pass into the command stream.
    pub fn push_custom_shader(&mut self, pass: CustomShaderPass) -> io::Result<ShaderPassId> {
        validate_spirv_words(&pass.spirv_words)?;
        self.custom_shaders.push(pass);
        let id = ShaderPassId(
            NonZeroU32::new(self.custom_shaders.len() as u32).expect("non-zero shader pass id"),
        );
        self.commands.push(RenderCmd::CustomShader(id));
        Ok(id)
    }

    /// Appends all recorded commands and side-arena items from `other` into `self`, remapping
    /// arena indices in O(N) (used by cached `NodeContent::Canvas` replay for 0% idle redraw work).
    pub fn append_from(&mut self, other: &Self) {
        if other.commands.is_empty() {
            return;
        }
        let grad_off = self.gradients.len() as u32;
        let border_off = self.borders.len() as u32;
        let shadow_off = self.shadows.len() as u32;
        let corner_off = self.corners.len() as u32;
        let shader_off = self.custom_shaders.len() as u32;

        self.gradients.extend_from_slice(&other.gradients);
        self.borders.extend_from_slice(&other.borders);
        self.shadows.extend_from_slice(&other.shadows);
        self.corners.extend_from_slice(&other.corners);
        self.custom_shaders
            .extend(other.custom_shaders.iter().cloned());
        if other.has_textured_quads {
            self.has_textured_quads = true;
        }

        self.commands.reserve(other.commands.len());
        for &cmd in &other.commands {
            let remapped = match cmd {
                RenderCmd::Shadow(ShadowId(i)) => RenderCmd::Shadow(ShadowId(
                    NonZeroU32::new(i.get() + shadow_off).expect("non-zero shadow id"),
                )),
                RenderCmd::Quad {
                    bounds,
                    corners,
                    fill,
                    border,
                } => RenderCmd::Quad {
                    bounds,
                    corners,
                    fill: match fill {
                        QuadFill::Solid(c) => QuadFill::Solid(c),
                        QuadFill::Gradient(GradientId(i)) => QuadFill::Gradient(GradientId(
                            NonZeroU32::new(i.get() + grad_off).expect("non-zero gradient id"),
                        )),
                    },
                    border: border.map(|BorderId(i)| {
                        BorderId(NonZeroU32::new(i.get() + border_off).expect("non-zero border id"))
                    }),
                },
                RenderCmd::TexturedQuad {
                    bounds,
                    uv,
                    tint,
                    texture,
                    corners,
                    is_alpha_mask,
                } => RenderCmd::TexturedQuad {
                    bounds,
                    uv,
                    tint,
                    texture,
                    corners: corners.map(|CornersId(i)| {
                        CornersId(
                            NonZeroU32::new(i.get() + corner_off).expect("non-zero corners id"),
                        )
                    }),
                    is_alpha_mask,
                },
                RenderCmd::CustomShader(ShaderPassId(i)) => RenderCmd::CustomShader(ShaderPassId(
                    NonZeroU32::new(i.get() + shader_off).expect("non-zero shader id"),
                )),
                other_cmd => other_cmd,
            };
            self.commands.push(remapped);
        }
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
        self.shadows.push(shadow);
        let id = ShadowId(NonZeroU32::new(self.shadows.len() as u32).expect("non-zero shadow id"));
        self.commands.push(RenderCmd::Shadow(id));
    }

    #[inline]
    pub fn push_quad(&mut self, quad: Quad) {
        let fill = match quad.fill {
            Brush::Solid(c) => QuadFill::Solid(c),
            Brush::LinearGradient(g) => {
                self.gradients.push(*g);
                let id = GradientId(
                    NonZeroU32::new(self.gradients.len() as u32).expect("non-zero gradient id"),
                );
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
        self.gradients.push(gradient);
        let id =
            GradientId(NonZeroU32::new(self.gradients.len() as u32).expect("non-zero gradient id"));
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
        self.gradients.get((id.0.get() - 1) as usize).copied()
    }

    #[inline]
    pub fn border(&self, id: BorderId) -> Option<QuadBorder> {
        self.borders.get((id.0.get() - 1) as usize).copied()
    }

    #[inline]
    pub fn shadow(&self, id: ShadowId) -> Option<BoxShadow> {
        self.shadows.get((id.0.get() - 1) as usize).copied()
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
