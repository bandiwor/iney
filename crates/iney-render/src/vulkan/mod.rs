//! Direct zero-crate Vulkan 1.3+ GPU renderer (`dynamicRendering`, instanced SDF uber-shader,
//! Dual-Kawase backdrop blur, R8/RGBA8 atlas uploads, zero-copy `DMA-BUF` Wayland export, and
//! offscreen GPU readback for automated verification).

#![allow(clippy::wildcard_imports)]

mod backend;
mod encode;
mod frame;
mod init;
mod pipeline;
mod resources;
mod surface;
pub(crate) mod sys;
#[cfg(test)]
mod tests;
#[cfg(target_os = "windows")]
mod win32_swapchain;

use std::collections::HashMap;
use std::io;
use std::num::NonZeroU64;
#[cfg(target_os = "linux")]
use std::os::fd::{OwnedFd, RawFd};

use iney_math::{Corners, OptF32, Rect, Transform2D};

use sys::*;

pub(super) const SDF_VERT_SPV: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/sdf_uber.vert.spv"));
pub(super) const SDF_FRAG_SPV: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/sdf_uber.frag.spv"));
pub(super) const BLUR_VERT_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur.vert.spv"));
pub(super) const BLUR_FRAG_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur.frag.spv"));

pub(super) const INITIAL_INSTANCES: usize = 8_192;

/// 128-byte std430 instance record uploaded directly to the GPU SSBO.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GpuInstance {
    bounds: [f32; 4],
    corners: [f32; 4],
    clip_rect: [f32; 4],
    clip_corners: [f32; 4],
    color0: [f32; 4],
    color1: [f32; 4],
    uv_rect: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SdfPushConstants {
    viewport_size: [f32; 2],
    scale_factor: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct BlurPushConstants {
    texel_size: [f32; 2],
    radius: f32,
    pass_mode: i32,
}

const _: () = {
    assert!(size_of::<GpuInstance>() == 128);
};

/// Descriptor for a zero-copy Vulkan DMA-BUF render target exported to Wayland.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
pub struct ExportedDmabuf {
    pub fd: RawFd,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
}

pub(super) struct GpuImage {
    image: VkImage,
    memory: VkDeviceMemory,
    view: VkImageView,
    width: u32,
    height: u32,
    format: u32,
    layout: u32,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    stride: u32,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    offset: u32,
    #[cfg(target_os = "linux")]
    dmabuf_fd: Option<OwnedFd>,
}

/// Cached per-window render target ring so multiple windows share ONE `VkDevice` + glyph/image
/// atlases without reallocating render targets when switching between differently sized windows.
struct SavedWindowTargets {
    targets: Vec<GpuImage>,
    width: u32,
    height: u32,
    active_target: usize,
}

pub(super) struct GpuBuffer {
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    size: u64,
    mapped: *mut u8,
    coherent: bool,
}

pub(super) struct PendingAtlasUpload {
    is_r8: bool,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    data_offset: usize,
    data_len: usize,
}

/// Direct Vulkan 1.3+ GPU renderer supporting both zero-copy Wayland DMA-BUF presentation and
/// offscreen GPU rendering/readback.
pub struct VulkanRenderer {
    _lib: VkLib,
    instance: VkInstance,
    destroy_instance: unsafe extern "C" fn(VkInstance, *const std::ffi::c_void),
    #[cfg(target_os = "windows")]
    phys_device: VkPhysicalDevice,
    #[cfg(target_os = "windows")]
    graphics_family: u32,
    device: VkDevice,
    fns: VkDeviceFns,
    queue: VkQueue,
    mem_props: VkPhysicalDeviceMemoryProperties,
    dmabuf_export_supported: bool,

    cmd_pool: VkCommandPool,
    cmd_buf: VkCommandBuffer,
    fence: VkFence,
    /// Non-zero Vulkan query pool handle (`VK_NULL_HANDLE == 0`; 8 B instead of 16 B).
    timestamp_pool: Option<NonZeroU64>,
    timestamp_period_ns: f64,
    timestamp_valid_mask: u64,

    sampler: VkSampler,
    glyph_sampler: VkSampler,
    sdf_set_layout: VkDescriptorSetLayout,
    sdf_pipeline_layout: VkPipelineLayout,
    sdf_pipeline: VkPipeline,

    blur_set_layout: VkDescriptorSetLayout,
    blur_pipeline_layout: VkPipelineLayout,
    blur_pipeline: VkPipeline,

    desc_pool: VkDescriptorPool,
    sdf_desc_set: VkDescriptorSet,
    blur_desc_down: VkDescriptorSet,
    blur_desc_up: VkDescriptorSet,
    sdf_desc_dirty: bool,
    blur_up_desc_dirty: bool,
    blur_bound_target_view: VkImageView,

    instance_buf: GpuBuffer,
    staging_buf: GpuBuffer,

    r8_atlas_img: GpuImage,
    rgba_atlas_img: GpuImage,

    // Up to 3 swapchain render targets for the active window (allocated eagerly for `new`,
    // or on-demand 1->3 for `new_for_window`), plus per-window cached rings for multi-window apps.
    targets: Vec<GpuImage>,
    active_window_key: u32,
    extra_window_targets: HashMap<u32, SavedWindowTargets>,
    #[cfg(target_os = "windows")]
    win32_surface_fns: Option<win32_swapchain::Win32SurfaceFns>,
    #[cfg(target_os = "windows")]
    win32_swapchains: HashMap<u32, win32_swapchain::Win32Swapchain>,
    on_demand: bool,
    active_target: usize,
    export_dmabuf: bool,

    // Half-resolution Dual-Kawase blur targets.
    blur_ping: GpuImage,
    blur_pong: GpuImage,

    width: u32,
    height: u32,
    scale_factor: f32,
    staged_instances: Vec<GpuInstance>,
    clip_stack: Vec<(Rect, Corners)>,
    transform_stack: Vec<Transform2D>,
    opacity_stack: Vec<f32>,
    batches: Vec<(u32, u32, OptF32)>,
    blur_group_rects: Vec<Rect>,
    staged_uploads_scratch: Vec<(bool, u64, u32, u32, u32, u32)>,
    pending_uploads: Vec<PendingAtlasUpload>,
    pending_upload_data: Vec<u8>,
    #[cfg(test)]
    fail_next_atlas_alloc: bool,
}

impl std::fmt::Debug for VulkanRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VulkanRenderer")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("dmabuf_export_supported", &self.dmabuf_export_supported)
            .finish_non_exhaustive()
    }
}

fn vk_err(op: &str, code: VkResult) -> io::Error {
    io::Error::other(format!("Vulkan {op} failed with VkResult({code})"))
}

pub(super) fn check(op: &str, code: VkResult) -> io::Result<()> {
    if code == VK_SUCCESS {
        Ok(())
    } else {
        Err(vk_err(op, code))
    }
}

pub(super) fn spv_bytes_to_words(bytes: &[u8]) -> Vec<u32> {
    assert!(
        bytes.len().is_multiple_of(4),
        "SPIR-V must be 4-byte aligned"
    );
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect()
}

pub(super) fn find_memory_type(
    props: &VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: u32,
) -> Option<u32> {
    (0..props.memory_type_count).find(|&i| {
        (type_bits & (1 << i)) != 0
            && (props.memory_types[i as usize].property_flags & required) == required
    })
}

pub(super) type FnDestroyInstance = unsafe extern "C" fn(VkInstance, *const std::ffi::c_void);
pub(super) type FnEnumPhys =
    unsafe extern "C" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
pub(super) type FnQueueProps =
    unsafe extern "C" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
pub(super) type FnMemProps =
    unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties);
pub(super) type FnPhysProps =
    unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties);
pub(super) type FnEnumDevExt = unsafe extern "C" fn(
    VkPhysicalDevice,
    *const std::ffi::c_char,
    *mut u32,
    *mut VkExtensionProperties,
) -> VkResult;
pub(super) type FnCreateDevice = unsafe extern "C" fn(
    VkPhysicalDevice,
    *const VkDeviceCreateInfo,
    *const std::ffi::c_void,
    *mut VkDevice,
) -> VkResult;
