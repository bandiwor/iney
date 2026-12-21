//! Vulkan descriptor updates, initial texture layout transitions, command recording/submission,
//! and hardware GPU timestamp query readback for [`VulkanRenderer`].

use std::io;
use std::ptr;
use std::time::Instant;

use super::resources::cmd_transition;
use super::sys::*;
use super::{VulkanRenderer, check};

impl VulkanRenderer {
    pub(super) fn transition_initial_textures(&mut self) -> io::Result<()> {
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

    /// Updates the main SDF descriptor set (`SSBO` + `R8` atlas + `RGBA` atlas + `blur_pong`)
    /// ONLY when one of its underlying buffers or images was created/recreated.
    pub(super) fn sync_sdf_descriptors(&mut self) {
        if !self.sdf_desc_dirty {
            return;
        }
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
        ];

        // SAFETY: updating live SDF descriptor set with live buffer/image handles.
        unsafe {
            (self.fns.update_descriptor_sets)(
                self.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }
        self.sdf_desc_dirty = false;
    }

    /// Updates Dual-Kawase blur descriptor sets ONLY when a frame actually runs a blur pass
    /// and the active target image view or `blur_ping` view changed.
    pub(super) fn sync_blur_descriptors(&mut self, target_view: VkImageView) {
        let update_down = self.blur_bound_target_view != target_view;
        let update_up = self.blur_up_desc_dirty;
        if !update_down && !update_up {
            return;
        }
        let target_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: target_view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let blur_down_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: self.blur_ping.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let mut writes = [VkWriteDescriptorSet {
            s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
            p_next: ptr::null(),
            dst_set: 0,
            dst_binding: 0,
            dst_array_element: 0,
            descriptor_count: 1,
            descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            p_image_info: ptr::null(),
            p_buffer_info: ptr::null(),
            p_texel_buffer_view: ptr::null(),
        }; 2];
        let mut count = 0_usize;
        if update_down {
            writes[count].dst_set = self.blur_desc_down;
            writes[count].p_image_info = &raw const target_info;
            count += 1;
        }
        if update_up {
            writes[count].dst_set = self.blur_desc_up;
            writes[count].p_image_info = &raw const blur_down_info;
            count += 1;
        }
        // SAFETY: updating live blur descriptor sets with live image views.
        unsafe {
            (self.fns.update_descriptor_sets)(
                self.device,
                count as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }
        self.blur_bound_target_view = target_view;
        self.blur_up_desc_dirty = false;
    }

    pub(super) fn record_and_submit(
        &self,
        record: impl FnOnce(&VkDeviceFns, VkCommandBuffer),
    ) -> io::Result<()> {
        let _ = self.record_and_submit_timed(record)?;
        Ok(())
    }

    /// Records `record` into the reusable command buffer, submits to the graphics queue,
    /// waits for the fence, and returns `(submit_done_instant, fence_wait_us)`.
    pub(super) fn record_and_submit_timed(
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

    pub(super) fn read_gpu_timestamp_us(&self) -> u64 {
        let Some(pool) = self.timestamp_pool else {
            return 0;
        };
        let mut timestamps = [0_u64; 2];
        // SAFETY: fence has already signaled; reading 2 64-bit timestamps from valid query pool.
        let res = unsafe {
            (self.fns.get_query_pool_results)(
                self.device,
                pool.get(),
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
