//! Hybrid 2D/UI/Video GPU renderer (Vulkan 1.3+) and deterministic CPU/headless fallback.

pub mod atlas;
pub mod cpu;
pub mod stubs;
pub mod vector;
#[cfg(target_os = "linux")]
pub mod vulkan;

use iney_math::{Color, Corners, Point, Rect, Size, Transform2D};

pub use atlas::{AtlasAlloc, ShelfAtlas};
pub use cpu::CpuRenderer;
pub use vector::{PathCmd, VectorPath};
#[cfg(target_os = "linux")]
pub use vulkan::{ExportedDmabuf, VulkanRenderer};

/// Identifier for a texture or glyph atlas page managed by `RenderBackend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureId(pub u32);

/// Identifier for a zero-copy external video surface (DMA-BUF / `AHardwareBuffer` / DXGI / `IOSurface`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalSurfaceId(pub u32);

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

/// Fill style for quads and vector paths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Brush {
    Solid(Color),
    LinearGradient {
        start: Point,
        end: Point,
        color_start: Color,
        color_end: Color,
    },
}

/// Instanced SDF rounded rectangle / border / shadow primitive.
#[derive(Debug, Clone, Copy, PartialEq)]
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

/// Textured quad (glyph, bitmap image, or rasterized vector).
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

/// Flat command stream recorded by `iney-core` and executed by any `RenderBackend`.
#[derive(Debug, Clone, PartialEq)]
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
    Shadow(BoxShadow),
    BackdropBlur(BackdropBlur),
    Quad(Quad),
    TexturedQuad(TexturedQuad),
    ExternalVideo {
        bounds: Rect,
        corners: Corners,
        surface: ExternalSurfaceId,
        matrix: YcbcrMatrix,
    },
}

/// Per-frame recorded command buffer.
#[derive(Debug, Clone, Default)]
pub struct DisplayList {
    pub clear_color: Color,
    pub commands: Vec<RenderCmd>,
}

impl DisplayList {
    pub fn clear(&mut self, color: Color) {
        self.clear_color = color;
        self.commands.clear();
    }

    pub fn push(&mut self, cmd: RenderCmd) {
        self.commands.push(cmd);
    }
}

/// Frame rendering statistics reported to the live performance HUD.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameStats {
    pub draw_calls: u32,
    pub instances: u32,
    pub cpu_time_us: u64,
    pub gpu_time_us: u64,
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
    fn render(&mut self, list: &DisplayList) -> std::io::Result<FrameStats>;
}
