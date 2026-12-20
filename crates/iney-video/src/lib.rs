//! Hardware-accelerated zero-copy video decoding & presentation (`Vulkan Video` / `VA-API`
//! DMA-BUF -> `iney-render`, `dav1d` AV1 fallback, NV12 color conversion, and A/V synchronization).

pub mod color;
pub mod hw;
pub mod stream;
pub mod sync;

use iney_render::{ExternalVideoPlane, PixelFormat, RenderBackend, TextureId, YcbcrMatrix};

pub use color::{generate_animated_nv12_frame, nv12_to_rgba8};
pub use hw::{PlatformVideoContract, VideoCapabilities, probe_capabilities};
pub use stream::{
    Nv12GeneratorSource, StreamingVideoPlayer, VideoFrameQueue, VideoSource, VideoStreamConfig,
    VideoStreamStats,
};
pub use sync::{AvSyncClock, FrameDecision};

/// Supported modern video codecs (zero legacy MPEG-2/WMV).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Av1,
    H265,
    H264,
    Vp9,
}

impl VideoCodec {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Av1 => "AV1",
            Self::H265 => "H.265",
            Self::H264 => "H.264",
            Self::Vp9 => "VP9",
        }
    }
}

/// Zero-copy or CPU-fallback decoded video frame ready for presentation.
#[derive(Debug, Clone)]
pub enum DecodedFrame {
    /// Zero-copy Linux DMA-BUF / `Vulkan Video` / `VA-API` NV12 or P010 frame.
    DmaBuf {
        width: u32,
        height: u32,
        pts_ns: u64,
        matrix: YcbcrMatrix,
        planes: [ExternalVideoPlane; 2],
    },
    /// CPU-accessible planar NV12 fallback (e.g. `dav1d` software AV1 decode).
    CpuNv12 {
        width: u32,
        height: u32,
        pts_ns: u64,
        matrix: YcbcrMatrix,
        y_plane: Vec<u8>,
        uv_plane: Vec<u8>,
    },
}

impl DecodedFrame {
    pub const fn pts_ns(&self) -> u64 {
        match self {
            Self::DmaBuf { pts_ns, .. } | Self::CpuNv12 { pts_ns, .. } => *pts_ns,
        }
    }

    pub const fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::DmaBuf { width, height, .. } | Self::CpuNv12 { width, height, .. } => {
                (*width, *height)
            }
        }
    }
}

/// Stateful video presenter uploading decoded frames into `iney-render` with zero per-frame
/// scratch allocations.
#[derive(Debug, Default)]
pub struct VideoPresenter {
    rgba_scratch: Vec<u8>,
    texture_id: Option<TextureId>,
}

impl VideoPresenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uploads a `DecodedFrame::CpuNv12` to `backend` as an RGBA8 texture and returns its `TextureId`.
    pub fn upload_cpu_frame(
        &mut self,
        frame: &DecodedFrame,
        backend: &mut dyn RenderBackend,
    ) -> Option<TextureId> {
        let DecodedFrame::CpuNv12 {
            width,
            height,
            matrix,
            y_plane,
            uv_plane,
            ..
        } = frame
        else {
            return self.texture_id;
        };

        nv12_to_rgba8(
            *width,
            *height,
            y_plane,
            uv_plane,
            *matrix,
            &mut self.rgba_scratch,
        );
        let id = backend.upload_texture(
            self.texture_id,
            *width,
            *height,
            PixelFormat::Rgba8,
            &self.rgba_scratch,
        );
        self.texture_id = Some(id);
        Some(id)
    }

    /// Latest converted RGBA8 pixels (handy for headless inspection or custom GPU shaders).
    pub fn rgba_pixels(&self) -> &[u8] {
        &self.rgba_scratch
    }
}
