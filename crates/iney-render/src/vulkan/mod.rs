//! Direct zero-crate Vulkan 1.3+ GPU renderer (`dynamicRendering`, instanced SDF uber-shader,
//! Dual-Kawase backdrop blur, R8/RGBA8 atlas uploads, zero-copy `DMA-BUF` Wayland export, and
//! offscreen GPU readback for automated verification).

#![allow(clippy::wildcard_imports)]

mod encode;
mod init;
mod pipeline;
mod resources;
pub(crate) mod sys;
#[cfg(target_os = "windows")]
mod win32_swapchain;

use std::collections::HashMap;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::ptr;
use std::time::Instant;

use iney_math::Size;

use crate::{DisplayList, FrameStats, PixelFormat, RenderBackend, TextureId};
use resources::{
    begin_dynamic_render, cmd_transition, create_gpu_image, create_host_buffer,
    create_render_target, destroy_gpu_buffer, destroy_gpu_image,
};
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
    bytes: Vec<u8>,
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
    timestamp_pool: Option<VkQueryPool>,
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
    pending_uploads: Vec<PendingAtlasUpload>,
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

impl VulkanRenderer {
    /// Returns `true` when DMA-BUF zero-copy export is active.
    pub fn supports_dmabuf_export(&self) -> bool {
        self.export_dmabuf
    }

    /// Returns the exported DMA-BUF descriptor of swapchain `slot`, if allocated.
    #[cfg(target_os = "linux")]
    pub fn dmabuf_target(&self, slot: usize) -> Option<ExportedDmabuf> {
        let img = self.targets.get(slot)?;
        let fd = img.dmabuf_fd.as_ref()?.as_raw_fd();
        Some(ExportedDmabuf {
            fd,
            width: img.width,
            height: img.height,
            stride: img.stride,
            offset: img.offset,
            modifier: 0, // DRM_FORMAT_MOD_LINEAR
        })
    }

    /// Binds `window_key`'s render-target ring as active (swapping in O(1) without reallocating
    /// targets for other open windows) and ensures its dimensions match `(physical_width, physical_height)`.
    pub fn select_window_surface(
        &mut self,
        window_key: u32,
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
    ) -> io::Result<()> {
        let w = physical_width.max(1);
        let h = physical_height.max(1);
        if self.active_window_key != window_key {
            let target_format = self.targets[0].format;
            if let Some(saved) = self.extra_window_targets.remove(&window_key) {
                let prev = SavedWindowTargets {
                    targets: std::mem::replace(&mut self.targets, saved.targets),
                    width: self.width,
                    height: self.height,
                    active_target: self.active_target,
                };
                self.extra_window_targets
                    .insert(self.active_window_key, prev);
                self.active_window_key = window_key;
                self.width = saved.width;
                self.height = saved.height;
                self.active_target = saved.active_target;
                self.update_descriptors();
            } else {
                let count = if self.on_demand { 1 } else { 3 };
                let mut next = Vec::with_capacity(3);
                for _ in 0..count {
                    match create_render_target(
                        self.device,
                        &self.fns,
                        &self.mem_props,
                        w,
                        h,
                        target_format,
                        self.export_dmabuf,
                    ) {
                        Ok(img) => next.push(img),
                        Err(err) => {
                            for img in &next {
                                destroy_gpu_image(self.device, &self.fns, img);
                            }
                            return Err(err);
                        }
                    }
                }
                let prev = SavedWindowTargets {
                    targets: std::mem::replace(&mut self.targets, next),
                    width: self.width,
                    height: self.height,
                    active_target: self.active_target,
                };
                self.extra_window_targets
                    .insert(self.active_window_key, prev);
                self.active_window_key = window_key;
                self.width = w;
                self.height = h;
                self.active_target = 0;
                self.update_descriptors();
            }
        }
        self.try_resize(Size::new(w as f32, h as f32), scale_factor)
    }

    /// Destroys cached render targets owned by `window_key` when a secondary window closes.
    pub fn release_window_surface(&mut self, window_key: u32) {
        #[cfg(target_os = "windows")]
        self.detach_win32_surface(window_key);

        if window_key == self.active_window_key {
            if let Some((&other_key, _)) = self.extra_window_targets.iter().next()
                && let Some(saved) = self.extra_window_targets.remove(&other_key)
            {
                // SAFETY: wait idle before destroying retired window targets.
                let _ = unsafe { (self.fns.device_wait_idle)(self.device) };
                let old_targets = std::mem::replace(&mut self.targets, saved.targets);
                for img in &old_targets {
                    destroy_gpu_image(self.device, &self.fns, img);
                }
                self.active_window_key = other_key;
                self.width = saved.width;
                self.height = saved.height;
                self.active_target = saved.active_target;
                self.update_descriptors();
            }
        } else if let Some(saved) = self.extra_window_targets.remove(&window_key) {
            // SAFETY: wait idle before destroying closed window's cached targets.
            let _ = unsafe { (self.fns.device_wait_idle)(self.device) };
            for img in &saved.targets {
                destroy_gpu_image(self.device, &self.fns, img);
            }
        }
    }

    /// Selects an already-allocated swapchain slot. For [`Self::new_for_window`], call
    /// [`Self::prepare_target`] to grow the swapchain ring on demand.
    pub fn set_active_target(&mut self, slot: usize) {
        self.active_target = slot % self.targets.len();
    }

    /// Ensures swapchain target `slot` (`0..3`) is allocated and makes it active.
    pub fn prepare_target(&mut self, slot: usize) -> io::Result<()> {
        if slot >= 3 {
            return Err(io::Error::other("invalid Vulkan swapchain slot"));
        }
        while self.targets.len() <= slot {
            let image = create_render_target(
                self.device,
                &self.fns,
                &self.mem_props,
                self.width,
                self.height,
                self.targets[0].format,
                self.export_dmabuf,
            )?;
            self.targets.push(image);
        }
        self.active_target = slot;
        Ok(())
    }

    /// Resizes swapchain targets, allocating the replacement ring before destroying old images.
    /// Keeps existing glyph/image atlases intact and defers blur target allocation until needed.
    pub fn try_resize(&mut self, physical_size: Size, scale_factor: f32) -> io::Result<()> {
        let w = (physical_size.width.round() as u32).max(1);
        let h = (physical_size.height.round() as u32).max(1);
        if w != self.width || h != self.height {
            // SAFETY: waiting idle so no in-flight commands reference old render targets.
            check("vkDeviceWaitIdle", unsafe {
                (self.fns.device_wait_idle)(self.device)
            })?;
            let count = if self.on_demand { 1 } else { 3 };
            let target_format = self.targets[0].format;
            let mut next = Vec::with_capacity(3);
            for _ in 0..count {
                match create_render_target(
                    self.device,
                    &self.fns,
                    &self.mem_props,
                    w,
                    h,
                    target_format,
                    self.export_dmabuf,
                ) {
                    Ok(img) => next.push(img),
                    Err(err) => {
                        for img in &next {
                            destroy_gpu_image(self.device, &self.fns, img);
                        }
                        return Err(err);
                    }
                }
            }
            for old in &self.targets {
                destroy_gpu_image(self.device, &self.fns, old);
            }
            self.targets = next;
            if self.on_demand || self.active_target >= self.targets.len() {
                self.active_target = 0;
            }
            self.width = w;
            self.height = h;
            self.update_descriptors();
        }
        self.scale_factor = scale_factor.max(0.5);
        Ok(())
    }

    fn ensure_blur(&mut self) -> io::Result<()> {
        let bw = (self.width / 2).max(1);
        let bh = (self.height / 2).max(1);
        if (self.blur_ping.width, self.blur_ping.height) == (bw, bh)
            && self.blur_ping.layout == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
        {
            return Ok(());
        }
        let make = || {
            create_gpu_image(
                self.device,
                &self.fns,
                &self.mem_props,
                bw,
                bh,
                VK_FORMAT_R8G8B8A8_SRGB,
                VK_IMAGE_TILING_OPTIMAL,
                VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
                false,
            )
        };
        let down_img = make()?;
        let up_img = match make() {
            Ok(img) => img,
            Err(err) => {
                destroy_gpu_image(self.device, &self.fns, &down_img);
                return Err(err);
            }
        };
        // Previous submission already completed on its fence; transition only the new blur images
        // so existing glyph/image atlases remain untouched.
        destroy_gpu_image(self.device, &self.fns, &self.blur_ping);
        destroy_gpu_image(self.device, &self.fns, &self.blur_pong);
        self.blur_ping = down_img;
        self.blur_pong = up_img;
        self.record_and_submit(|fns, cmd| {
            for img in [&self.blur_ping, &self.blur_pong] {
                cmd_transition(
                    fns,
                    cmd,
                    img.image,
                    VK_IMAGE_LAYOUT_UNDEFINED,
                    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                );
            }
        })?;
        self.blur_ping.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        self.blur_pong.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        Ok(())
    }

    fn flush_staging(&self) -> io::Result<()> {
        if self.staging_buf.coherent {
            return Ok(());
        }
        let range = VkMappedMemoryRange {
            s_type: VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,
            p_next: ptr::null(),
            memory: self.staging_buf.memory,
            offset: 0,
            size: VK_WHOLE_SIZE,
        };
        // SAFETY: flushing non-coherent mapped staging memory before GPU transfer read.
        check("vkFlushMappedMemoryRanges", unsafe {
            (self.fns.flush_mapped_memory_ranges)(self.device, 1, &raw const range)
        })
    }

    fn invalidate_staging(&self) -> io::Result<()> {
        if self.staging_buf.coherent {
            return Ok(());
        }
        let range = VkMappedMemoryRange {
            s_type: VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,
            p_next: ptr::null(),
            memory: self.staging_buf.memory,
            offset: 0,
            size: VK_WHOLE_SIZE,
        };
        // SAFETY: invalidating non-coherent mapped staging memory before CPU readback.
        check("vkInvalidateMappedMemoryRanges", unsafe {
            (self.fns.invalidate_mapped_memory_ranges)(self.device, 1, &raw const range)
        })
    }

    fn copy_active_target_to_staging(&mut self) -> io::Result<(usize, u32)> {
        let byte_len = u64::from(self.width) * u64::from(self.height) * 4;
        if byte_len > self.staging_buf.size {
            self.recreate_staging_buffer(byte_len)?;
        }

        let target = &mut self.targets[self.active_target];
        let old_layout = target.layout;
        let image = target.image;
        let fmt = target.format;

        self.record_and_submit(|fns, cmd| {
            cmd_transition(
                fns,
                cmd,
                image,
                old_layout,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            );
            let copy = VkBufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: VkImageSubresourceLayers {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: VkOffset3D::default(),
                image_extent: VkExtent3D {
                    width: self.width,
                    height: self.height,
                    depth: 1,
                },
            };
            // SAFETY: recording valid image-to-buffer transfer.
            unsafe {
                (fns.cmd_copy_image_to_buffer)(
                    cmd,
                    image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    self.staging_buf.buffer,
                    1,
                    &raw const copy,
                );
            }
            cmd_transition(
                fns,
                cmd,
                image,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                VK_IMAGE_LAYOUT_GENERAL,
            );
        })?;
        self.targets[self.active_target].layout = VK_IMAGE_LAYOUT_GENERAL;
        self.invalidate_staging()?;
        Ok((byte_len as usize, fmt))
    }

    /// Copies the last rendered target back to CPU RGBA8 bytes (used in GPU tests & screenshots).
    pub fn readback_rgba8(&mut self) -> io::Result<Vec<u8>> {
        let (byte_len, fmt) = self.copy_active_target_to_staging()?;
        // SAFETY: staging_buf is persistently mapped and invalidated with size >= byte_len.
        let src = unsafe { std::slice::from_raw_parts(self.staging_buf.mapped, byte_len) };
        let mut out = src.to_vec();
        if fmt == VK_FORMAT_B8G8R8A8_SRGB {
            for px in out.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Ok(out)
    }

    /// Copies the last rendered target directly into a caller-owned BGRA8 buffer (e.g. `wl_shm`),
    /// avoiding temporary heap allocations and redundant channel swaps.
    pub fn readback_bgra8_into(&mut self, dst: &mut [u8]) -> io::Result<()> {
        let (byte_len, fmt) = self.copy_active_target_to_staging()?;
        let copy_len = byte_len.min(dst.len());
        // SAFETY: staging_buf is persistently mapped and invalidated with size >= copy_len.
        let src = unsafe { std::slice::from_raw_parts(self.staging_buf.mapped, copy_len) };
        if fmt == VK_FORMAT_B8G8R8A8_SRGB {
            dst[..copy_len].copy_from_slice(src);
        } else {
            let src_px = src.as_chunks::<4>().0;
            let dst_px = dst[..copy_len].as_chunks_mut::<4>().0;
            for (d, s) in dst_px.iter_mut().zip(src_px.iter()) {
                *d = [s[2], s[1], s[0], s[3]];
            }
        }
        Ok(())
    }

    fn recreate_staging_buffer(&mut self, min_size: u64) -> io::Result<()> {
        // SAFETY: waiting idle before replacing staging buffer.
        check("vkDeviceWaitIdle", unsafe {
            (self.fns.device_wait_idle)(self.device)
        })?;
        let next = create_host_buffer(
            self.device,
            &self.fns,
            &self.mem_props,
            min_size.next_power_of_two(),
            VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            true,
        )?;
        destroy_gpu_buffer(self.device, &self.fns, &self.staging_buf);
        self.staging_buf = next;
        Ok(())
    }

    fn recreate_instance_buffer(&mut self, min_size: u64) -> io::Result<()> {
        // SAFETY: waiting idle before replacing instance SSBO.
        check("vkDeviceWaitIdle", unsafe {
            (self.fns.device_wait_idle)(self.device)
        })?;
        let next = create_host_buffer(
            self.device,
            &self.fns,
            &self.mem_props,
            min_size.next_power_of_two(),
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            false,
        )?;
        destroy_gpu_buffer(self.device, &self.fns, &self.instance_buf);
        self.instance_buf = next;
        Ok(())
    }

    fn transition_initial_textures(&mut self) -> io::Result<()> {
        let r8 = self.r8_atlas_img.image;
        let rgba = self.rgba_atlas_img.image;
        let down_img = self.blur_ping.image;
        let up_img = self.blur_pong.image;
        self.record_and_submit(|fns, cmd| {
            cmd_transition(
                fns,
                cmd,
                r8,
                VK_IMAGE_LAYOUT_UNDEFINED,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
            cmd_transition(
                fns,
                cmd,
                rgba,
                VK_IMAGE_LAYOUT_UNDEFINED,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
            cmd_transition(
                fns,
                cmd,
                down_img,
                VK_IMAGE_LAYOUT_UNDEFINED,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
            cmd_transition(
                fns,
                cmd,
                up_img,
                VK_IMAGE_LAYOUT_UNDEFINED,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
        })?;
        self.r8_atlas_img.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        self.rgba_atlas_img.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        self.blur_ping.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        self.blur_pong.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        Ok(())
    }

    fn update_descriptors(&self) {
        let ssbo = VkDescriptorBufferInfo {
            buffer: self.instance_buf.buffer,
            offset: 0,
            range: self.instance_buf.size,
        };
        let r8_info = VkDescriptorImageInfo {
            sampler: self.glyph_sampler,
            image_view: self.r8_atlas_img.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let rgba_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: self.rgba_atlas_img.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let blur_up_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: self.blur_pong.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let target_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: self.targets[self.active_target].view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let blur_down_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: self.blur_ping.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };

        let writes = [
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.sdf_desc_set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                p_image_info: ptr::null(),
                p_buffer_info: &raw const ssbo,
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.sdf_desc_set,
                dst_binding: 1,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const r8_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.sdf_desc_set,
                dst_binding: 2,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const rgba_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.sdf_desc_set,
                dst_binding: 3,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const blur_up_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.blur_desc_down,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const target_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.blur_desc_up,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const blur_down_info,
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
        ];

        // SAFETY: updating live descriptor sets with live buffer/image handles.
        unsafe {
            (self.fns.update_descriptor_sets)(
                self.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }
    }

    fn record_and_submit(
        &self,
        record: impl FnOnce(&VkDeviceFns, VkCommandBuffer),
    ) -> io::Result<()> {
        let _ = self.record_and_submit_timed(record)?;
        Ok(())
    }

    /// Records `record` into the reusable command buffer, submits to the graphics queue,
    /// waits for the fence, and returns `(submit_done_instant, fence_wait_us)`.
    fn record_and_submit_timed(
        &self,
        record: impl FnOnce(&VkDeviceFns, VkCommandBuffer),
    ) -> io::Result<(Instant, u64)> {
        // SAFETY: resetting reusable command buffer and fence.
        check("vkResetCommandBuffer", unsafe {
            (self.fns.reset_command_buffer)(self.cmd_buf, 0)
        })?;
        check("vkResetFences", unsafe {
            (self.fns.reset_fences)(self.device, 1, &raw const self.fence)
        })?;

        let begin = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            p_inheritance_info: ptr::null(),
        };
        // SAFETY: beginning primary command buffer recording.
        check("vkBeginCommandBuffer", unsafe {
            (self.fns.begin_command_buffer)(self.cmd_buf, &raw const begin)
        })?;

        record(&self.fns, self.cmd_buf);

        // SAFETY: ending primary command buffer recording.
        check("vkEndCommandBuffer", unsafe {
            (self.fns.end_command_buffer)(self.cmd_buf)
        })?;

        let submit = VkSubmitInfo {
            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: 0,
            p_wait_semaphores: ptr::null(),
            p_wait_dst_stage_mask: ptr::null(),
            command_buffer_count: 1,
            p_command_buffers: &raw const self.cmd_buf,
            signal_semaphore_count: 0,
            p_signal_semaphores: ptr::null(),
        };
        // SAFETY: submitting recorded commands to graphics queue and waiting on fence.
        check("vkQueueSubmit", unsafe {
            (self.fns.queue_submit)(self.queue, 1, &raw const submit, self.fence)
        })?;
        let submit_done = Instant::now();
        check("vkWaitForFences", unsafe {
            (self.fns.wait_for_fences)(self.device, 1, &raw const self.fence, VK_TRUE, u64::MAX)
        })?;
        let fence_wait_us = submit_done.elapsed().as_micros() as u64;
        Ok((submit_done, fence_wait_us))
    }

    fn read_gpu_timestamp_us(&self) -> u64 {
        let Some(pool) = self.timestamp_pool else {
            return 0;
        };
        let mut timestamps = [0_u64; 2];
        // SAFETY: fence has already signaled; reading 2 64-bit timestamps from valid query pool.
        let res = unsafe {
            (self.fns.get_query_pool_results)(
                self.device,
                pool,
                0,
                2,
                size_of::<[u64; 2]>(),
                timestamps.as_mut_ptr().cast(),
                size_of::<u64>() as VkDeviceSize,
                VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT,
            )
        };
        if res != VK_SUCCESS {
            return 0;
        }
        let delta_ticks = timestamps[1].wrapping_sub(timestamps[0]) & self.timestamp_valid_mask;
        if delta_ticks == 0 {
            return 0;
        }
        let ns = (delta_ticks as f64) * self.timestamp_period_ns;
        (ns / 1_000.0).ceil().max(1.0) as u64
    }
}

impl RenderBackend for VulkanRenderer {
    fn resize(&mut self, physical_size: Size, scale_factor: f32) {
        let _ = self.try_resize(physical_size, scale_factor);
    }

    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> TextureId {
        let fallback = id.unwrap_or(if format == PixelFormat::R8 {
            TextureId::R8_DEFAULT
        } else {
            TextureId::RGBA_DEFAULT
        });
        self.try_upload_texture(id, width, height, format, pixels)
            .unwrap_or(fallback)
    }

    fn try_upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> io::Result<TextureId> {
        let w = width.max(1);
        let h = height.max(1);
        let is_r8 = format == PixelFormat::R8;
        let bpp: usize = if is_r8 { 1 } else { 4 };
        let expected_bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(bpp))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "atlas dimensions overflow")
            })?;
        if pixels.len() < expected_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "atlas pixel buffer smaller than width * height * bpp",
            ));
        }

        let vk_fmt = if is_r8 {
            VK_FORMAT_R8_UNORM
        } else {
            VK_FORMAT_R8G8B8A8_SRGB
        };
        let tid = id.unwrap_or(if is_r8 {
            TextureId::R8_DEFAULT
        } else {
            TextureId::RGBA_DEFAULT
        });

        let needs_resize = {
            let cur = if is_r8 {
                &self.r8_atlas_img
            } else {
                &self.rgba_atlas_img
            };
            cur.width != w || cur.height != h
        };

        // Ensure staging buffer is large enough before allocating or replacing the GPU image.
        if (expected_bytes as u64) > self.staging_buf.size {
            self.recreate_staging_buffer(expected_bytes as u64)?;
        }

        // Transactional atlas resize: create replacement image FIRST; only destroy the old image
        // after the new allocation succeeds so failures never leave a dangling or double-freed handle.
        if needs_resize {
            #[cfg(test)]
            if self.fail_next_atlas_alloc {
                self.fail_next_atlas_alloc = false;
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "injected Vulkan atlas allocation failure",
                ));
            }
            let new_img = create_gpu_image(
                self.device,
                &self.fns,
                &self.mem_props,
                w,
                h,
                vk_fmt,
                VK_IMAGE_TILING_OPTIMAL,
                VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
                false,
            )?;
            // SAFETY: waiting device idle before destroying the old atlas image and updating descriptors.
            if let Err(err) = check("vkDeviceWaitIdle", unsafe {
                (self.fns.device_wait_idle)(self.device)
            }) {
                destroy_gpu_image(self.device, &self.fns, &new_img);
                return Err(err);
            }
            let old_img = if is_r8 {
                std::mem::replace(&mut self.r8_atlas_img, new_img)
            } else {
                std::mem::replace(&mut self.rgba_atlas_img, new_img)
            };
            destroy_gpu_image(self.device, &self.fns, &old_img);
            self.update_descriptors();
        }

        // Stage full atlas upload so it executes in the same single command-buffer submit as
        // the upcoming frame render pass (avoiding separate per-atlas fence stalls).
        self.pending_uploads.retain(|u| u.is_r8 != is_r8);
        self.pending_uploads.push(PendingAtlasUpload {
            is_r8,
            x: 0,
            y: 0,
            width: w,
            height: h,
            bytes: pixels[..expected_bytes].to_vec(),
        });
        Ok(tid)
    }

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
    ) -> io::Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        let is_r8 = format == PixelFormat::R8;
        let cur = if is_r8 {
            &self.r8_atlas_img
        } else {
            &self.rgba_atlas_img
        };
        if cur.width != atlas_width
            || cur.height != atlas_height
            || x.saturating_add(width) > atlas_width
            || y.saturating_add(height) > atlas_height
        {
            let _ =
                self.try_upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels)?;
            return Ok(());
        }

        let bpp: usize = if is_r8 { 1 } else { 4 };
        let sub_row_bytes = (width as usize) * bpp;
        let sub_total = sub_row_bytes * (height as usize);
        let atlas_stride = (atlas_width as usize) * bpp;
        let mut packed = vec![0_u8; sub_total];
        for row in 0..(height as usize) {
            let src_off = ((y as usize) + row) * atlas_stride + (x as usize) * bpp;
            if src_off + sub_row_bytes <= atlas_pixels.len() {
                let dst_off = row * sub_row_bytes;
                packed[dst_off..dst_off + sub_row_bytes]
                    .copy_from_slice(&atlas_pixels[src_off..src_off + sub_row_bytes]);
            }
        }
        self.pending_uploads.push(PendingAtlasUpload {
            is_r8,
            x,
            y,
            width,
            height,
            bytes: packed,
        });
        Ok(())
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        let start = Instant::now();
        let batches = self.encode_display_list(list);
        let total_instances = self.staged_instances.len() as u32;

        if batches.iter().any(|batch| batch.2.is_some()) {
            self.ensure_blur()?;
        }

        // Upload staged instances into persistent host-coherent SSBO, growing dynamically if needed.
        if !self.staged_instances.is_empty() {
            let bytes = self.staged_instances.len() * size_of::<GpuInstance>();
            if (bytes as u64) > self.instance_buf.size {
                self.recreate_instance_buffer(bytes as u64)?;
            }
            // SAFETY: `instance_buf.mapped` is valid for at least `bytes` bytes.
            unsafe {
                ptr::copy_nonoverlapping(
                    self.staged_instances.as_ptr().cast::<u8>(),
                    self.instance_buf.mapped,
                    bytes,
                );
            }
        }

        // Pack any pending atlas uploads into `staging_buf` once so atlas transfers and frame
        // rendering execute inside a single `vkQueueSubmit` without extra fence stalls.
        let mut staged_uploads: Vec<(bool, u64, u32, u32, u32, u32)> = Vec::new();
        if !self.pending_uploads.is_empty() {
            let mut total_bytes = 0_u64;
            for u in &self.pending_uploads {
                total_bytes = (total_bytes + 3) & !3;
                staged_uploads.push((u.is_r8, total_bytes, u.x, u.y, u.width, u.height));
                total_bytes += u.bytes.len() as u64;
            }
            if total_bytes > self.staging_buf.size {
                self.recreate_staging_buffer(total_bytes)?;
            }
            for (u, &(_, offset, _, _, _, _)) in
                self.pending_uploads.iter().zip(staged_uploads.iter())
            {
                if !u.bytes.is_empty() {
                    // SAFETY: `staging_buf.mapped` is valid for at least `total_bytes`.
                    unsafe {
                        ptr::copy_nonoverlapping(
                            u.bytes.as_ptr(),
                            self.staging_buf.mapped.add(offset as usize),
                            u.bytes.len(),
                        );
                    }
                }
            }
            self.flush_staging()?;
        }

        // Update blur descriptor to sample the active target image.
        self.update_descriptors();

        let target_image = self.targets[self.active_target].image;
        let target_view = self.targets[self.active_target].view;
        let target_old_layout = self.targets[self.active_target].layout;
        let clear_rgba = list.clear_color.to_linear_array();
        let w = self.width;
        let h = self.height;
        let scale = self.scale_factor;
        let down_img = self.blur_ping.image;
        let down_view = self.blur_ping.view;
        let up_img = self.blur_pong.image;
        let up_view = self.blur_pong.view;
        let blur_w = self.blur_ping.width;
        let blur_h = self.blur_ping.height;
        let r8_img = self.r8_atlas_img.image;
        let mut r8_layout = self.r8_atlas_img.layout;
        let rgba_img = self.rgba_atlas_img.image;
        let mut rgba_layout = self.rgba_atlas_img.layout;
        let staging_buffer = self.staging_buf.buffer;
        let ts_pool = self.timestamp_pool;

        let mut draw_calls = 0_u32;

        let (submit_done, fence_wait_us) = self.record_and_submit_timed(|fns, cmd| {
            if let Some(pool) = ts_pool {
                // SAFETY: resetting and writing start timestamp on valid query pool.
                unsafe {
                    (fns.cmd_reset_query_pool)(cmd, pool, 0, 2);
                    (fns.cmd_write_timestamp)(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, pool, 0);
                }
            }

            // Record batched atlas transfers before any fragment shader samples the atlases.
            let mut touched_r8 = false;
            let mut touched_rgba = false;
            for &(is_r8, buf_offset, ux, uy, uw, uh) in &staged_uploads {
                let (img, layout_ref, touched) = if is_r8 {
                    (r8_img, &mut r8_layout, &mut touched_r8)
                } else {
                    (rgba_img, &mut rgba_layout, &mut touched_rgba)
                };
                if *layout_ref != VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL {
                    cmd_transition(
                        fns,
                        cmd,
                        img,
                        *layout_ref,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    );
                    *layout_ref = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
                }
                let copy = VkBufferImageCopy {
                    buffer_offset: buf_offset,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: VkImageSubresourceLayers {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: VkOffset3D {
                        x: ux as i32,
                        y: uy as i32,
                        z: 0,
                    },
                    image_extent: VkExtent3D {
                        width: uw,
                        height: uh,
                        depth: 1,
                    },
                };
                // SAFETY: valid batched buffer-to-image copy from `staging_buf`.
                unsafe {
                    (fns.cmd_copy_buffer_to_image)(
                        cmd,
                        staging_buffer,
                        img,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &raw const copy,
                    );
                }
                *touched = true;
            }
            if touched_r8 {
                cmd_transition(
                    fns,
                    cmd,
                    r8_img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                );
                r8_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            }
            if touched_rgba {
                cmd_transition(
                    fns,
                    cmd,
                    rgba_img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                );
                rgba_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            }

            let mut cur_layout = target_old_layout;
            let mut first_pass = true;

            for &(batch_start, batch_count, blur_radius) in &batches {
                if let Some(radius) = blur_radius {
                    // Run 2-pass Dual-Kawase blur (downsample target -> ping, upsample ping -> pong).
                    cmd_transition(
                        fns,
                        cmd,
                        target_image,
                        cur_layout,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    );
                    cur_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;

                    // Downsample pass -> blur_ping
                    cmd_transition(
                        fns,
                        cmd,
                        down_img,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                    );
                    begin_dynamic_render(fns, cmd, down_view, blur_w, blur_h, None);
                    // SAFETY: binding blur pipeline & drawing fullscreen triangle.
                    unsafe {
                        (fns.cmd_bind_pipeline)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.blur_pipeline,
                        );
                        (fns.cmd_bind_descriptor_sets)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.blur_pipeline_layout,
                            0,
                            1,
                            &raw const self.blur_desc_down,
                            0,
                            ptr::null(),
                        );
                        let pc = BlurPushConstants {
                            texel_size: [1.0 / (w as f32), 1.0 / (h as f32)],
                            radius,
                            pass_mode: 0,
                        };
                        (fns.cmd_push_constants)(
                            cmd,
                            self.blur_pipeline_layout,
                            VK_SHADER_STAGE_FRAGMENT_BIT,
                            0,
                            size_of::<BlurPushConstants>() as u32,
                            (&raw const pc).cast(),
                        );
                        (fns.cmd_draw)(cmd, 3, 1, 0, 0);
                        (fns.cmd_end_rendering)(cmd);
                    }
                    cmd_transition(
                        fns,
                        cmd,
                        down_img,
                        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    );

                    // Upsample pass -> blur_pong
                    cmd_transition(
                        fns,
                        cmd,
                        up_img,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                    );
                    begin_dynamic_render(fns, cmd, up_view, blur_w, blur_h, None);
                    // SAFETY: binding blur pipeline & drawing fullscreen triangle.
                    unsafe {
                        (fns.cmd_bind_pipeline)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.blur_pipeline,
                        );
                        (fns.cmd_bind_descriptor_sets)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.blur_pipeline_layout,
                            0,
                            1,
                            &raw const self.blur_desc_up,
                            0,
                            ptr::null(),
                        );
                        let pc = BlurPushConstants {
                            texel_size: [1.0 / (blur_w as f32), 1.0 / (blur_h as f32)],
                            radius,
                            pass_mode: 1,
                        };
                        (fns.cmd_push_constants)(
                            cmd,
                            self.blur_pipeline_layout,
                            VK_SHADER_STAGE_FRAGMENT_BIT,
                            0,
                            size_of::<BlurPushConstants>() as u32,
                            (&raw const pc).cast(),
                        );
                        (fns.cmd_draw)(cmd, 3, 1, 0, 0);
                        (fns.cmd_end_rendering)(cmd);
                    }
                    cmd_transition(
                        fns,
                        cmd,
                        up_img,
                        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    );
                    draw_calls += 2;
                }

                cmd_transition(
                    fns,
                    cmd,
                    target_image,
                    cur_layout,
                    VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                );
                cur_layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;

                let clear = if first_pass { Some(clear_rgba) } else { None };
                first_pass = false;
                begin_dynamic_render(fns, cmd, target_view, w, h, clear);

                if batch_count > 0 {
                    // SAFETY: binding SDF uber-pipeline and issuing single instanced draw call.
                    unsafe {
                        (fns.cmd_bind_pipeline)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.sdf_pipeline,
                        );
                        (fns.cmd_bind_descriptor_sets)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            self.sdf_pipeline_layout,
                            0,
                            1,
                            &raw const self.sdf_desc_set,
                            0,
                            ptr::null(),
                        );
                        let pc = SdfPushConstants {
                            viewport_size: [w as f32, h as f32],
                            scale_factor: scale,
                            _pad: 0.0,
                        };
                        (fns.cmd_push_constants)(
                            cmd,
                            self.sdf_pipeline_layout,
                            VK_SHADER_STAGE_VERTEX_BIT,
                            0,
                            size_of::<SdfPushConstants>() as u32,
                            (&raw const pc).cast(),
                        );
                        (fns.cmd_draw)(cmd, 6, batch_count as u32, 0, batch_start as u32);
                    }
                    draw_calls += 1;
                }

                // SAFETY: closing dynamic rendering pass.
                unsafe { (fns.cmd_end_rendering)(cmd) };
            }

            // Transition final frame to GENERAL so Wayland DMA-BUF compositor can scan it out directly.
            cmd_transition(fns, cmd, target_image, cur_layout, VK_IMAGE_LAYOUT_GENERAL);

            if let Some(pool) = ts_pool {
                // SAFETY: writing end timestamp on valid query pool.
                unsafe {
                    (fns.cmd_write_timestamp)(cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, pool, 1);
                }
            }
        })?;

        self.r8_atlas_img.layout = r8_layout;
        self.rgba_atlas_img.layout = rgba_layout;
        self.pending_uploads.clear();
        self.targets[self.active_target].layout = VK_IMAGE_LAYOUT_GENERAL;

        let cpu_time_us = submit_done.saturating_duration_since(start).as_micros() as u64;
        let gpu_time_us = self.read_gpu_timestamp_us();

        Ok(FrameStats {
            draw_calls,
            instances: total_instances,
            cpu_time_us,
            gpu_time_us,
            fence_wait_us,
        })
    }
}

impl Drop for VulkanRenderer {
    fn drop(&mut self) {
        // SAFETY: waiting device idle and tearing down all owned Vulkan handles in reverse order.
        unsafe {
            let _ = (self.fns.device_wait_idle)(self.device);
            #[cfg(target_os = "windows")]
            self.destroy_all_win32_surfaces();
            for (_, saved) in self.extra_window_targets.drain() {
                for t in &saved.targets {
                    destroy_gpu_image(self.device, &self.fns, t);
                }
            }
            for t in &self.targets {
                destroy_gpu_image(self.device, &self.fns, t);
            }
            destroy_gpu_image(self.device, &self.fns, &self.blur_ping);
            destroy_gpu_image(self.device, &self.fns, &self.blur_pong);
            destroy_gpu_image(self.device, &self.fns, &self.r8_atlas_img);
            destroy_gpu_image(self.device, &self.fns, &self.rgba_atlas_img);
            destroy_gpu_buffer(self.device, &self.fns, &self.instance_buf);
            destroy_gpu_buffer(self.device, &self.fns, &self.staging_buf);
            (self.fns.destroy_descriptor_pool)(self.device, self.desc_pool, ptr::null());
            (self.fns.destroy_pipeline)(self.device, self.sdf_pipeline, ptr::null());
            (self.fns.destroy_pipeline_layout)(self.device, self.sdf_pipeline_layout, ptr::null());
            (self.fns.destroy_descriptor_set_layout)(self.device, self.sdf_set_layout, ptr::null());
            (self.fns.destroy_pipeline)(self.device, self.blur_pipeline, ptr::null());
            (self.fns.destroy_pipeline_layout)(self.device, self.blur_pipeline_layout, ptr::null());
            (self.fns.destroy_descriptor_set_layout)(
                self.device,
                self.blur_set_layout,
                ptr::null(),
            );
            (self.fns.destroy_sampler)(self.device, self.glyph_sampler, ptr::null());
            (self.fns.destroy_sampler)(self.device, self.sampler, ptr::null());
            if let Some(pool) = self.timestamp_pool {
                (self.fns.destroy_query_pool)(self.device, pool, ptr::null());
            }
            (self.fns.destroy_fence)(self.device, self.fence, ptr::null());
            (self.fns.destroy_command_pool)(self.device, self.cmd_pool, ptr::null());
            (self.fns.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackdropBlur, BoxShadow, Brush, Quad};
    use iney_math::{Color, Corners, Point, Rect};

    fn require_vulkan_in_ci() -> bool {
        matches!(
            std::env::var("INEY_REQUIRE_VULKAN").as_deref(),
            Ok("1" | "true" | "TRUE" | "yes")
        )
    }

    #[cfg(target_os = "linux")]
    fn require_dmabuf_in_ci() -> bool {
        matches!(
            std::env::var("INEY_REQUIRE_DMABUF").as_deref(),
            Ok("1" | "true" | "TRUE" | "yes")
        )
    }

    fn init_vulkan_or_skip(
        test_name: &str,
        res: io::Result<VulkanRenderer>,
    ) -> Option<VulkanRenderer> {
        match res {
            Ok(vk) => Some(vk),
            Err(err) => {
                assert!(
                    !require_vulkan_in_ci(),
                    "{test_name}: INEY_REQUIRE_VULKAN is set, but Vulkan initialization failed: {err}"
                );
                eprintln!(
                    "[iney-render] SKIP {test_name} (no Vulkan GPU; set INEY_REQUIRE_VULKAN=1 to require): {err}"
                );
                None
            }
        }
    }

    #[test]
    fn live_vulkan_1_3_gpu_renders_sdf_gradient_shadow_and_blur() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_1_3_gpu_renders_sdf_gradient_shadow_and_blur",
            VulkanRenderer::new(160, 120, 1.0, false),
        ) else {
            return;
        };
        let mut list = DisplayList::default();
        list.clear(Color::from_hex(0x0010_141E));
        list.push_shadow(BoxShadow {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            color: Color::BLACK.with_alpha(0.6),
            blur_radius: 12.0,
            spread: 0.0,
            offset: Point::new(0.0, 4.0),
        });
        list.push_quad(Quad {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            fill: Brush::linear_gradient(
                Point::new(24.0, 24.0),
                Point::new(136.0, 96.0),
                Color::oklch(0.65, 0.18, 250.0),
                Color::oklch(0.70, 0.17, 175.0),
            ),
            border_color: Color::WHITE.with_alpha(0.3),
            border_width: 0.0,
        });
        list.push_backdrop_blur(BackdropBlur {
            bounds: Rect::new(40.0, 40.0, 80.0, 40.0),
            corners: Corners::all(10.0),
            radius: 6.0,
            tint: Color::WHITE.with_alpha(0.15),
        });

        let stats = vk.render(&list).expect("vulkan render");
        assert!(stats.draw_calls >= 3, "expected SDF + Kawase blur passes");
        assert_eq!(stats.instances, 3);

        let rgba = vk.readback_rgba8().expect("gpu readback");
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 160 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        let bg = px(2, 2);
        let center = px(80, 60);
        assert_ne!(
            bg, center,
            "GPU frame must have distinct background vs card"
        );
        assert_eq!(center[3], 255);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn live_vulkan_dmabuf_export_produces_valid_fd_and_stride() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_dmabuf_export_produces_valid_fd_and_stride",
            VulkanRenderer::new(128, 128, 1.0, true),
        ) else {
            return;
        };
        if !vk.supports_dmabuf_export() {
            assert!(
                !require_dmabuf_in_ci(),
                "INEY_REQUIRE_DMABUF is set, but DMA-BUF export is unavailable on this GPU"
            );
            eprintln!(
                "[iney-render] SKIP live_vulkan_dmabuf_export_produces_valid_fd_and_stride (DMA-BUF unavailable; set INEY_REQUIRE_DMABUF=1 to require)"
            );
            return;
        }
        let info = vk.dmabuf_target(0).expect("exported dmabuf slot 0");
        assert!(info.fd >= 0);
        assert_eq!(info.width, 128);
        assert_eq!(info.height, 128);
        assert!(info.stride >= 128 * 4);

        let mut list = DisplayList::default();
        list.clear(Color::oklch(0.20, 0.02, 255.0));
        let stats = vk.render(&list).expect("dmabuf render");
        assert_eq!(stats.instances, 0);
    }

    #[test]
    fn live_vulkan_grows_ssbo_past_initial_8192_instances() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_grows_ssbo_past_initial_8192_instances",
            VulkanRenderer::new(420, 380, 1.0, false),
        ) else {
            return;
        };
        let mut list = DisplayList::default();
        list.clear(Color::BLACK);
        for i in 0..9_000_usize {
            list.push_solid_quad(
                Rect::new((i % 100) as f32 * 4.0, (i / 100) as f32 * 4.0, 4.0, 4.0),
                Corners::ZERO,
                Color::WHITE,
                Color::TRANSPARENT,
                0.0,
            );
        }
        let stats = vk.render(&list).expect("render 9000 instances");
        assert_eq!(stats.instances, 9_000);
        let rgba = vk.readback_rgba8().expect("readback");
        let idx = (358 * 420 + 398) * 4;
        assert_eq!(&rgba[idx..idx + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn live_vulkan_on_demand_grows_targets_ssbo_and_blur_lazily() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_on_demand_grows_targets_ssbo_and_blur_lazily",
            VulkanRenderer::new_for_window(160, 120, 1.0, true),
        ) else {
            return;
        };
        assert_eq!(vk.targets.len(), 1);
        assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (1, 1));
        #[cfg(target_os = "linux")]
        if vk.supports_dmabuf_export() {
            assert!(vk.dmabuf_target(0).is_some());
            assert!(vk.dmabuf_target(1).is_none());
        }

        // Grow swapchain ring on demand to slots 1 and 2.
        vk.prepare_target(1).expect("prepare slot 1");
        vk.prepare_target(2).expect("prepare slot 2");
        assert_eq!(vk.targets.len(), 3);
        #[cfg(target_os = "linux")]
        if vk.supports_dmabuf_export() {
            assert!(vk.dmabuf_target(2).is_some());
        }

        // First blur allocates half-resolution blur targets lazily and survives resize.
        let mut list = DisplayList::default();
        list.clear(Color::from_hex(0x0010_141E));
        for i in 0..70 {
            list.push_solid_quad(
                Rect::new((i % 10) as f32 * 10.0, (i / 10) as f32 * 10.0, 8.0, 8.0),
                Corners::ZERO,
                Color::WHITE,
                Color::TRANSPARENT,
                0.0,
            );
        }
        list.push_backdrop_blur(BackdropBlur {
            bounds: Rect::new(20.0, 20.0, 80.0, 40.0),
            corners: Corners::all(6.0),
            radius: 6.0,
            tint: Color::WHITE.with_alpha(0.15),
        });
        let stats = vk
            .render(&list)
            .expect("render with lazy SSBO growth + blur");
        assert_eq!(stats.instances, 71);
        assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (80, 60));

        // Resize collapses ring back to 1 target and recreates blur lazily on next blur render.
        vk.try_resize(Size::new(200.0, 140.0), 1.0)
            .expect("try_resize");
        assert_eq!(vk.targets.len(), 1);
        assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (80, 60));
        vk.render(&list).expect("render after resize");
        assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (100, 70));
    }

    #[test]
    fn live_vulkan_atlas_resize_failure_preserves_old_image_and_retries_cleanly() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_atlas_resize_failure_preserves_old_image_and_retries_cleanly",
            VulkanRenderer::new(128, 128, 1.0, false),
        ) else {
            return;
        };

        // 1. Upload initial 32x32 RGBA atlas.
        let small = vec![0xFF_u8; 32 * 32 * 4];
        let tid = vk
            .try_upload_texture(None, 32, 32, PixelFormat::Rgba8, &small)
            .expect("initial 32x32 atlas upload");
        let old_handle = vk.rgba_atlas_img.image;
        assert_eq!(
            (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
            (32, 32)
        );

        // 2. Inject allocation failure when resizing to 64x64 -> must return Err and keep old handle intact.
        let big = vec![0x80_u8; 64 * 64 * 4];
        vk.fail_next_atlas_alloc = true;
        let err = vk
            .try_upload_texture(Some(tid), 64, 64, PixelFormat::Rgba8, &big)
            .expect_err("injected resize failure must propagate");
        assert_eq!(err.kind(), io::ErrorKind::OutOfMemory);
        assert_eq!(vk.rgba_atlas_img.image, old_handle);
        assert_eq!(
            (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
            (32, 32)
        );

        // 3. Rendering with the preserved 32x32 atlas still works cleanly (no dangling handle).
        let mut list = DisplayList::default();
        list.clear(Color::BLACK);
        vk.render(&list).expect("render after failed atlas resize");

        // 4. Retry resize succeeds, replaces image cleanly, and Drop frees each handle once.
        vk.try_upload_texture(Some(tid), 64, 64, PixelFormat::Rgba8, &big)
            .expect("retry 64x64 atlas upload");
        assert_eq!(
            (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
            (64, 64)
        );
        vk.render(&list).expect("render after successful retry");
    }

    #[test]
    fn live_vulkan_timestamps_and_batched_atlas_upload_in_single_submit() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_timestamps_and_batched_atlas_upload_in_single_submit",
            VulkanRenderer::new(128, 128, 1.0, false),
        ) else {
            return;
        };

        // Upload RGBA atlas (full + subrect update) -> staged into pending_uploads without extra submit!
        let mut atlas = vec![0_u8; 32 * 32 * 4];
        let tid = vk
            .try_upload_texture(None, 32, 32, PixelFormat::Rgba8, &atlas)
            .expect("stage full RGBA atlas");
        // Paint solid bright green into subrect (0, 0, 16, 16).
        for y in 0..16 {
            for x in 0..16 {
                let off = (y * 32 + x) * 4;
                atlas[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
        vk.try_upload_texture_subrect(tid, 32, 32, 0, 0, 16, 16, PixelFormat::Rgba8, &atlas)
            .expect("stage RGBA subrect");
        assert_eq!(vk.pending_uploads.len(), 2);

        let mut list = DisplayList::default();
        list.clear(Color::BLACK);
        list.push_textured_quad(crate::TexturedQuad {
            bounds: Rect::new(16.0, 16.0, 96.0, 96.0),
            uv: Rect::new(0.0, 0.0, 0.5, 0.5),
            tint: Color::WHITE,
            texture: tid,
            corners: Corners::ZERO,
            is_alpha_mask: false,
        });

        let stats = vk.render(&list).expect("batched upload + render");
        assert!(vk.pending_uploads.is_empty());
        assert_eq!(stats.instances, 1);
        if vk.timestamp_pool.is_some() {
            assert!(
                stats.gpu_time_us > 0,
                "GPU timestamp query pool is active; expected real gpu_time_us > 0, got {stats:?}"
            );
        }

        // Verify the green subrect actually reached the GPU texture and rendered into the center!
        let rgba = vk.readback_rgba8().expect("readback");
        let center = (64 * 128 + 64) * 4;
        assert!(
            rgba[center + 1] > 200 && rgba[center] < 30 && rgba[center + 2] < 30,
            "expected batched green texture pixel at center, got {:?}",
            &rgba[center..center + 4]
        );
    }

    #[test]
    fn live_vulkan_shared_device_multi_window_targets_switch_without_realloc() {
        let Some(mut vk) = init_vulkan_or_skip(
            "live_vulkan_shared_device_multi_window_targets_switch_without_realloc",
            VulkanRenderer::new(160, 120, 1.0, false),
        ) else {
            return;
        };

        // Upload a shared RGBA texture on the single VkDevice / atlas.
        let green = [0_u8, 255, 0, 255].repeat(16 * 16);
        let tex = vk
            .try_upload_texture(None, 16, 16, PixelFormat::Rgba8, &green)
            .expect("upload shared atlas texture");

        // Window 1 (160x120): clear red + shared green quad.
        vk.select_window_surface(1, 160, 120, 1.0)
            .expect("select window 1");
        let mut list1 = DisplayList::default();
        list1.clear(Color::from_srgb(0.9, 0.1, 0.1, 1.0));
        list1.push_textured_quad(crate::TexturedQuad {
            bounds: Rect::new(40.0, 20.0, 80.0, 80.0),
            uv: Rect::new(0.0, 0.0, 1.0, 1.0),
            tint: Color::WHITE,
            texture: tex,
            corners: Corners::ZERO,
            is_alpha_mask: false,
        });
        vk.render(&list1).expect("render window 1");
        let win1_handle = vk.targets[0].image;

        // Window 2 (96x64): clear blue + same shared texture handle without re-uploading!
        vk.select_window_surface(2, 96, 64, 1.0)
            .expect("select window 2");
        let mut list2 = DisplayList::default();
        list2.clear(Color::from_srgb(0.1, 0.1, 0.9, 1.0));
        list2.push_textured_quad(crate::TexturedQuad {
            bounds: Rect::new(24.0, 16.0, 48.0, 32.0),
            uv: Rect::new(0.0, 0.0, 1.0, 1.0),
            tint: Color::WHITE,
            texture: tex,
            corners: Corners::ZERO,
            is_alpha_mask: false,
        });
        vk.render(&list2).expect("render window 2");
        let win2_rgba = vk.readback_rgba8().expect("readback window 2");
        let bg2 = &win2_rgba[0..4];
        let center2 = &win2_rgba[(32 * 96 + 48) * 4..(32 * 96 + 48) * 4 + 4];
        assert!(
            bg2[2] > 180 && bg2[0] < 60,
            "expected blue bg in win2, got {bg2:?}"
        );
        assert!(
            center2[1] > 200 && center2[2] < 40,
            "expected shared green texture in win2, got {center2:?}"
        );

        // Switch back to Window 1 -> must reuse its exact VkImage without reallocation!
        vk.select_window_surface(1, 160, 120, 1.0)
            .expect("switch back to window 1");
        assert_eq!(vk.targets[0].image, win1_handle);
        let win1_rgba = vk.readback_rgba8().expect("readback window 1");
        let bg1 = &win1_rgba[0..4];
        assert!(
            bg1[0] > 180 && bg1[2] < 60,
            "expected red bg in win1, got {bg1:?}"
        );

        // Release closed Window 2 cleanly while Window 1 keeps rendering.
        vk.release_window_surface(2);
        vk.render(&list1)
            .expect("render window 1 after closing win2");
    }
}
