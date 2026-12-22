//! Multi-window render target rings, DMA-BUF export queries, resize, blur target management,
//! staging/SSBO resizing, and GPU-to-CPU readback for [`VulkanRenderer`].

use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::ptr;

use iney_math::Size;

#[cfg(target_os = "linux")]
use super::ExportedDmabuf;
use super::resources::{
    cmd_transition, create_gpu_image, create_host_buffer, create_render_target, destroy_gpu_buffer,
    destroy_gpu_image,
};
use super::sys::*;
use super::{SavedWindowTargets, VulkanRenderer, check};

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
                self.blur_bound_target_view = 0;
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
                self.blur_bound_target_view = 0;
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
                self.blur_bound_target_view = 0;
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
            self.blur_bound_target_view = 0;
        }
        self.scale_factor = scale_factor.max(0.5);
        Ok(())
    }

    pub(super) fn ensure_blur(&mut self) -> io::Result<()> {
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
        self.sdf_desc_dirty = true;
        self.blur_up_desc_dirty = true;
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

    pub(super) fn flush_staging(&self) -> io::Result<()> {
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

    pub(super) fn invalidate_staging(&self) -> io::Result<()> {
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
        self.copy_staging_bgra8_into(dst, byte_len, fmt);
        Ok(())
    }

    pub(super) fn copy_staging_bgra8_into(&self, dst: &mut [u8], byte_len: usize, fmt: u32) {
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
    }

    pub(super) fn recreate_staging_buffer(&mut self, min_size: u64) -> io::Result<()> {
        // SAFETY: waiting idle before replacing staging buffer.
        check("vkDeviceWaitIdle", unsafe {
            (self.fns.device_wait_idle)(self.device)
        })?;
        let alloc_size = min_size.checked_next_power_of_two().unwrap_or(min_size);
        let next = create_host_buffer(
            self.device,
            &self.fns,
            &self.mem_props,
            alloc_size,
            VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            true,
        )?;
        destroy_gpu_buffer(self.device, &self.fns, &self.staging_buf);
        self.staging_buf = next;
        Ok(())
    }

    pub(super) fn recreate_instance_buffer(&mut self, min_size: u64) -> io::Result<()> {
        // SAFETY: waiting idle before replacing instance SSBO.
        check("vkDeviceWaitIdle", unsafe {
            (self.fns.device_wait_idle)(self.device)
        })?;
        let alloc_size = min_size.checked_next_power_of_two().unwrap_or(min_size);
        let next = create_host_buffer(
            self.device,
            &self.fns,
            &self.mem_props,
            alloc_size,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            false,
        )?;
        destroy_gpu_buffer(self.device, &self.fns, &self.instance_buf);
        self.instance_buf = next;
        self.sdf_desc_dirty = true;
        Ok(())
    }
}
