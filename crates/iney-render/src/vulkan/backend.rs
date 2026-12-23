//! [`RenderBackend`] implementation (batched atlas uploads, Dual-Kawase blur passes,
//! instanced SDF rendering) and deterministic [`Drop`] teardown for [`VulkanRenderer`].

use std::io;
use std::ptr;
use std::time::Instant;

use iney_math::Size;

use crate::{DisplayList, FrameStats, PixelFormat, RenderBackend, TextureId};

use super::resources::{
    begin_dynamic_render, begin_dynamic_render_dont_care, cmd_transition, create_gpu_image,
    destroy_gpu_buffer, destroy_gpu_image,
};
use super::sys::*;
use super::{
    BlurPushConstants, GpuInstance, PendingAtlasUpload, SdfPushConstants, VulkanRenderer, check,
};

/// Inserts a `TRANSFER_WRITE -> TRANSFER_WRITE` pipeline barrier on `image` between overlapping
/// staged atlas copies within the same command buffer (prevents Vulkan WAW sync hazards).
fn cmd_transfer_waw_barrier(fns: &VkDeviceFns, cmd: VkCommandBuffer, image: VkImage) {
    let barrier = VkImageMemoryBarrier {
        s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        p_next: ptr::null(),
        src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
        dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
        old_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        new_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
        dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
        image,
        subresource_range: VkImageSubresourceRange {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
    };
    // SAFETY: valid single image memory barrier synchronizing back-to-back transfer writes.
    unsafe {
        (fns.cmd_pipeline_barrier)(
            cmd,
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            0,
            0,
            ptr::null(),
            0,
            ptr::null(),
            1,
            &raw const barrier,
        );
    }
}

/// Records a single Dual-Kawase blur fullscreen triangle pass (downsample or upsample).
#[allow(clippy::too_many_arguments)]
fn cmd_blur_pass(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    pipeline: VkPipeline,
    pipeline_layout: VkPipelineLayout,
    desc_set: VkDescriptorSet,
    dst_img: VkImage,
    dst_view: VkImageView,
    blur_w: u32,
    blur_h: u32,
    texel_size: [f32; 2],
    radius: f32,
    pass_mode: i32,
) {
    cmd_transition(
        fns,
        cmd,
        dst_img,
        VK_IMAGE_LAYOUT_UNDEFINED,
        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
    );
    begin_dynamic_render_dont_care(fns, cmd, dst_view, blur_w, blur_h);
    // SAFETY: binding blur pipeline & drawing fullscreen triangle.
    unsafe {
        (fns.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
        (fns.cmd_bind_descriptor_sets)(
            cmd,
            VK_PIPELINE_BIND_POINT_GRAPHICS,
            pipeline_layout,
            0,
            1,
            &raw const desc_set,
            0,
            ptr::null(),
        );
        let pc = BlurPushConstants {
            texel_size,
            radius,
            pass_mode,
        };
        (fns.cmd_push_constants)(
            cmd,
            pipeline_layout,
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
        dst_img,
        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
    );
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
            self.sdf_desc_dirty = true;
        }

        // Stage full atlas upload into the shared byte arena so it executes in the same single
        // command-buffer submit as the upcoming frame render pass (zero per-upload Vec allocation).
        self.pending_uploads.retain(|u| u.is_r8 != is_r8);
        let data_offset = self.pending_upload_data.len();
        self.pending_upload_data
            .extend_from_slice(&pixels[..expected_bytes]);
        self.pending_uploads.push(PendingAtlasUpload {
            is_r8,
            x: 0,
            y: 0,
            width: w,
            height: h,
            data_offset,
            data_len: expected_bytes,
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
        let sub_row_bytes = (width as usize)
            .checked_mul(bpp)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "subrect row overflow"))?;
        let sub_total = sub_row_bytes
            .checked_mul(height as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "subrect size overflow"))?;
        let atlas_stride = (atlas_width as usize)
            .checked_mul(bpp)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "atlas stride overflow"))?;
        let data_offset = self.pending_upload_data.len();
        self.pending_upload_data.reserve(sub_total);
        for row in 0..(height as usize) {
            let src_off = ((y as usize) + row) * atlas_stride + (x as usize) * bpp;
            if src_off.saturating_add(sub_row_bytes) <= atlas_pixels.len() {
                self.pending_upload_data
                    .extend_from_slice(&atlas_pixels[src_off..src_off + sub_row_bytes]);
            } else {
                self.pending_upload_data
                    .resize(self.pending_upload_data.len() + sub_row_bytes, 0);
            }
        }
        self.pending_uploads.push(PendingAtlasUpload {
            is_r8,
            x,
            y,
            width,
            height,
            data_offset,
            data_len: sub_total,
        });
        Ok(())
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        self.render_internal(list, false)
    }
}

impl VulkanRenderer {
    /// Renders `list` and copies the resulting frame into the mapped staging buffer inside the
    /// **same** Vulkan command buffer and single fence wait (eliminating the second
    /// `vkQueueSubmit` + `vkWaitForFences` stall on `wl_shm` / GDI CPU-readback presentation
    /// paths), then writes BGRA8 pixels directly into `dst`.
    pub fn render_and_readback_bgra8_into(
        &mut self,
        list: &DisplayList,
        dst: &mut [u8],
    ) -> io::Result<FrameStats> {
        let stats = self.render_internal(list, true)?;
        let byte_len = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        let fmt = self.targets[self.active_target].format;
        self.copy_staging_bgra8_into(dst, byte_len, fmt);
        Ok(stats)
    }

    fn render_internal(
        &mut self,
        list: &DisplayList,
        readback_to_staging: bool,
    ) -> io::Result<FrameStats> {
        let start = Instant::now();
        self.encode_display_list(list);
        let total_instances = self.staged_instances.len() as u32;
        let has_blur = self.batches.iter().any(|batch| batch.2.is_some());

        if has_blur {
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

        // Pack any pending atlas uploads into `staging_buf` once so atlas transfers, frame
        // rendering, and optional readback execute inside a single `vkQueueSubmit` without
        // extra fence stalls.
        let readback_bytes = if readback_to_staging {
            u64::from(self.width) * u64::from(self.height) * 4
        } else {
            0
        };
        self.staged_uploads_scratch.clear();
        let mut upload_bytes = 0_u64;
        if !self.pending_uploads.is_empty() {
            for u in &self.pending_uploads {
                upload_bytes = (upload_bytes + 3) & !3;
                self.staged_uploads_scratch.push((
                    u.is_r8,
                    upload_bytes,
                    u.x,
                    u.y,
                    u.width,
                    u.height,
                ));
                upload_bytes += u.data_len as u64;
            }
        }
        let required_staging = upload_bytes.max(readback_bytes);
        if required_staging > self.staging_buf.size {
            self.recreate_staging_buffer(required_staging)?;
        }
        if !self.pending_uploads.is_empty() {
            for (u, &(_, offset, _, _, _, _)) in self
                .pending_uploads
                .iter()
                .zip(self.staged_uploads_scratch.iter())
            {
                if u.data_len > 0 {
                    // SAFETY: `staging_buf.mapped` is valid for at least `upload_bytes`.
                    unsafe {
                        ptr::copy_nonoverlapping(
                            self.pending_upload_data.as_ptr().add(u.data_offset),
                            self.staging_buf.mapped.add(offset as usize),
                            u.data_len,
                        );
                    }
                }
            }
            self.flush_staging()?;
        }

        let target_image = self.targets[self.active_target].image;
        let target_view = self.targets[self.active_target].view;
        let target_old_layout = self.targets[self.active_target].layout;

        // Lazily update descriptors ONLY when resources changed (0 Vulkan descriptor writes on normal frames!).
        self.sync_sdf_descriptors();
        if has_blur {
            self.sync_blur_descriptors(target_view);
        }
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
                    (fns.cmd_reset_query_pool)(cmd, pool.get(), 0, 2);
                    (fns.cmd_write_timestamp)(
                        cmd,
                        VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                        pool.get(),
                        0,
                    );
                }
            }

            // Record batched atlas transfers before any fragment shader samples the atlases.
            let mut touched_r8 = false;
            let mut touched_rgba = false;
            for &(is_r8, buf_offset, ux, uy, uw, uh) in &self.staged_uploads_scratch {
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
                } else if *touched {
                    // Synchronize back-to-back overlapping copies into the same atlas (WAW hazard).
                    cmd_transfer_waw_barrier(fns, cmd, img);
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

            for &(batch_start, batch_count, blur_radius) in &self.batches {
                if let Some(radius) = blur_radius.get() {
                    // If a BackdropBlur appears before any prior draw pass, clear the target first
                    // so the blur samples `clear_color` instead of undefined or stale frame memory.
                    if first_pass {
                        cmd_transition(
                            fns,
                            cmd,
                            target_image,
                            VK_IMAGE_LAYOUT_UNDEFINED,
                            VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                        );
                        cur_layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
                        begin_dynamic_render(fns, cmd, target_view, w, h, Some(clear_rgba));
                        // SAFETY: closing initial clear dynamic rendering pass before blur sampling.
                        unsafe { (fns.cmd_end_rendering)(cmd) };
                        first_pass = false;
                    }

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
                    cmd_blur_pass(
                        fns,
                        cmd,
                        self.blur_pipeline,
                        self.blur_pipeline_layout,
                        self.blur_desc_down,
                        down_img,
                        down_view,
                        blur_w,
                        blur_h,
                        [1.0 / (w as f32), 1.0 / (h as f32)],
                        radius,
                        0,
                    );
                    // Upsample pass -> blur_pong
                    cmd_blur_pass(
                        fns,
                        cmd,
                        self.blur_pipeline,
                        self.blur_pipeline_layout,
                        self.blur_desc_up,
                        up_img,
                        up_view,
                        blur_w,
                        blur_h,
                        [1.0 / (blur_w as f32), 1.0 / (blur_h as f32)],
                        radius,
                        1,
                    );
                    draw_calls += 2;
                }

                cmd_transition(
                    fns,
                    cmd,
                    target_image,
                    if first_pass {
                        VK_IMAGE_LAYOUT_UNDEFINED
                    } else {
                        cur_layout
                    },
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
                        (fns.cmd_draw)(cmd, 6, batch_count, 0, batch_start);
                    }
                    draw_calls += 1;
                }

                // SAFETY: closing dynamic rendering pass.
                unsafe { (fns.cmd_end_rendering)(cmd) };
            }

            if readback_to_staging {
                // If `staging_buf` was read by atlas uploads earlier in this same command buffer,
                // synchronize `TRANSFER_READ -> TRANSFER_WRITE` before copying the rendered frame
                // back into `staging_buf`.
                if !self.staged_uploads_scratch.is_empty() {
                    let mb = VkMemoryBarrier {
                        s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                        p_next: ptr::null(),
                        src_access_mask: VK_ACCESS_TRANSFER_READ_BIT,
                        dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    };
                    // SAFETY: valid global transfer memory barrier ordering staging read before write.
                    unsafe {
                        (fns.cmd_pipeline_barrier)(
                            cmd,
                            VK_PIPELINE_STAGE_TRANSFER_BIT,
                            VK_PIPELINE_STAGE_TRANSFER_BIT,
                            0,
                            1,
                            (&raw const mb).cast(),
                            0,
                            ptr::null(),
                            0,
                            ptr::null(),
                        );
                    }
                }
                cmd_transition(
                    fns,
                    cmd,
                    target_image,
                    cur_layout,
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
                        width: w,
                        height: h,
                        depth: 1,
                    },
                };
                // SAFETY: valid fused image-to-buffer readback into sufficiently sized `staging_buf`.
                unsafe {
                    (fns.cmd_copy_image_to_buffer)(
                        cmd,
                        target_image,
                        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        staging_buffer,
                        1,
                        &raw const copy,
                    );
                }
            } else {
                // Transition final frame to GENERAL so Wayland DMA-BUF compositor can scan it out directly.
                cmd_transition(fns, cmd, target_image, cur_layout, VK_IMAGE_LAYOUT_GENERAL);
            }

            if let Some(pool) = ts_pool {
                // SAFETY: writing end timestamp on valid query pool.
                unsafe {
                    (fns.cmd_write_timestamp)(
                        cmd,
                        VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                        pool.get(),
                        1,
                    );
                }
            }
        })?;

        self.r8_atlas_img.layout = r8_layout;
        self.rgba_atlas_img.layout = rgba_layout;
        if has_blur {
            self.blur_ping.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            self.blur_pong.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        }
        self.pending_uploads.clear();
        self.pending_upload_data.clear();
        self.targets[self.active_target].layout = if readback_to_staging {
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
        } else {
            VK_IMAGE_LAYOUT_GENERAL
        };
        if readback_to_staging {
            self.invalidate_staging()?;
        }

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
                (self.fns.destroy_query_pool)(self.device, pool.get(), ptr::null());
            }
            (self.fns.destroy_fence)(self.device, self.fence, ptr::null());
            (self.fns.destroy_command_pool)(self.device, self.cmd_pool, ptr::null());
            (self.fns.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}
