//! Hardware-accelerated zero-copy video decoding & presentation (`Vulkan Video` / `VA-API`
//! DMA-BUF -> `iney-render`, `dav1d` fallback, and A/V clock synchronization).

use iney_render::{ExternalVideoPlane, YcbcrMatrix};

/// Supported modern video codecs (zero legacy MPEG-2/WMV).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Av1,
    H265,
    H264,
    Vp9,
}

/// Zero-copy or CPU-fallback decoded video frame ready for presentation.
#[derive(Debug, Clone)]
pub enum DecodedFrame {
    /// Zero-copy Linux DMA-BUF / Vulkan Video / VA-API NV12 or P010 frame.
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
