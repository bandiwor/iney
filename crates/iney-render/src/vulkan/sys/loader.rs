//! Dynamic `dlopen("libvulkan.so.1")` instance and device function-table loader.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use super::types::*;

pub type PfnGetInstanceProcAddr =
    unsafe extern "C" fn(instance: VkInstance, name: *const c_char) -> *const c_void;
pub type PfnGetDeviceProcAddr =
    unsafe extern "C" fn(device: VkDevice, name: *const c_char) -> *const c_void;

/// Dynamically loaded Vulkan 1.3+ dispatch table.
pub struct VkLib {
    lib: *mut c_void,
    pub get_instance_proc_addr: PfnGetInstanceProcAddr,
    pub create_instance: unsafe extern "C" fn(
        *const VkInstanceCreateInfo,
        *const c_void,
        *mut VkInstance,
    ) -> VkResult,
}

impl VkLib {
    pub fn load() -> Option<Self> {
        // SAFETY: loading standard Linux Vulkan loader library.
        let lib = unsafe {
            libc::dlopen(
                c"libvulkan.so.1".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        };
        if lib.is_null() {
            return None;
        }
        // SAFETY: resolving standard vkGetInstanceProcAddr bootstrap symbol.
        let gipa_ptr = unsafe { libc::dlsym(lib, c"vkGetInstanceProcAddr".as_ptr()) };
        if gipa_ptr.is_null() {
            // SAFETY: freeing dlopen handle on missing symbol.
            unsafe { libc::dlclose(lib) };
            return None;
        }
        // SAFETY: matching signature of vkGetInstanceProcAddr.
        let get_instance_proc_addr: PfnGetInstanceProcAddr =
            unsafe { std::mem::transmute_copy(&gipa_ptr) };

        // SAFETY: querying global vkCreateInstance via vkGetInstanceProcAddr(NULL, ...).
        let create_ptr =
            unsafe { get_instance_proc_addr(ptr::null_mut(), c"vkCreateInstance".as_ptr()) };
        if create_ptr.is_null() {
            // SAFETY: freeing dlopen handle on missing symbol.
            unsafe { libc::dlclose(lib) };
            return None;
        }
        // SAFETY: matching signature of vkCreateInstance.
        let create_instance = unsafe { std::mem::transmute_copy(&create_ptr) };

        Some(Self {
            lib,
            get_instance_proc_addr,
            create_instance,
        })
    }

    pub unsafe fn inst_sym<T: Copy>(&self, inst: VkInstance, name: &CStr) -> Option<T> {
        // SAFETY: caller guarantees `inst` is valid and `T` matches Vulkan C ABI function pointer.
        let ptr = unsafe { (self.get_instance_proc_addr)(inst, name.as_ptr()) };
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { std::mem::transmute_copy(&ptr) })
        }
    }
}

impl Drop for VkLib {
    fn drop(&mut self) {
        if !self.lib.is_null() {
            // SAFETY: closing uniquely owned dlopen handle after Vulkan instance/device teardown.
            unsafe { libc::dlclose(self.lib) };
        }
    }
}

/// Resolved Vulkan 1.3 device function pointers.
pub struct VkDeviceFns {
    pub destroy_device: unsafe extern "C" fn(VkDevice, *const c_void),
    pub get_device_queue: unsafe extern "C" fn(VkDevice, u32, u32, *mut VkQueue),
    pub queue_submit: unsafe extern "C" fn(VkQueue, u32, *const VkSubmitInfo, VkFence) -> VkResult,
    pub queue_wait_idle: unsafe extern "C" fn(VkQueue) -> VkResult,
    pub device_wait_idle: unsafe extern "C" fn(VkDevice) -> VkResult,
    pub create_command_pool: unsafe extern "C" fn(
        VkDevice,
        *const VkCommandPoolCreateInfo,
        *const c_void,
        *mut VkCommandPool,
    ) -> VkResult,
    pub destroy_command_pool: unsafe extern "C" fn(VkDevice, VkCommandPool, *const c_void),
    pub allocate_command_buffers: unsafe extern "C" fn(
        VkDevice,
        *const VkCommandBufferAllocateInfo,
        *mut VkCommandBuffer,
    ) -> VkResult,
    pub reset_command_buffer: unsafe extern "C" fn(VkCommandBuffer, VkFlags) -> VkResult,
    pub begin_command_buffer:
        unsafe extern "C" fn(VkCommandBuffer, *const VkCommandBufferBeginInfo) -> VkResult,
    pub end_command_buffer: unsafe extern "C" fn(VkCommandBuffer) -> VkResult,
    pub create_fence: unsafe extern "C" fn(
        VkDevice,
        *const VkFenceCreateInfo,
        *const c_void,
        *mut VkFence,
    ) -> VkResult,
    pub destroy_fence: unsafe extern "C" fn(VkDevice, VkFence, *const c_void),
    pub wait_for_fences:
        unsafe extern "C" fn(VkDevice, u32, *const VkFence, VkBool32, u64) -> VkResult,
    pub reset_fences: unsafe extern "C" fn(VkDevice, u32, *const VkFence) -> VkResult,
    pub create_buffer: unsafe extern "C" fn(
        VkDevice,
        *const VkBufferCreateInfo,
        *const c_void,
        *mut VkBuffer,
    ) -> VkResult,
    pub destroy_buffer: unsafe extern "C" fn(VkDevice, VkBuffer, *const c_void),
    pub get_buffer_memory_requirements:
        unsafe extern "C" fn(VkDevice, VkBuffer, *mut VkMemoryRequirements),
    pub allocate_memory: unsafe extern "C" fn(
        VkDevice,
        *const VkMemoryAllocateInfo,
        *const c_void,
        *mut VkDeviceMemory,
    ) -> VkResult,
    pub free_memory: unsafe extern "C" fn(VkDevice, VkDeviceMemory, *const c_void),
    pub bind_buffer_memory:
        unsafe extern "C" fn(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) -> VkResult,
    pub map_memory: unsafe extern "C" fn(
        VkDevice,
        VkDeviceMemory,
        VkDeviceSize,
        VkDeviceSize,
        VkFlags,
        *mut *mut c_void,
    ) -> VkResult,
    pub unmap_memory: unsafe extern "C" fn(VkDevice, VkDeviceMemory),
    pub flush_mapped_memory_ranges:
        unsafe extern "C" fn(VkDevice, u32, *const VkMappedMemoryRange) -> VkResult,
    pub invalidate_mapped_memory_ranges:
        unsafe extern "C" fn(VkDevice, u32, *const VkMappedMemoryRange) -> VkResult,
    pub create_image: unsafe extern "C" fn(
        VkDevice,
        *const VkImageCreateInfo,
        *const c_void,
        *mut VkImage,
    ) -> VkResult,
    pub destroy_image: unsafe extern "C" fn(VkDevice, VkImage, *const c_void),
    pub get_image_memory_requirements:
        unsafe extern "C" fn(VkDevice, VkImage, *mut VkMemoryRequirements),
    pub bind_image_memory:
        unsafe extern "C" fn(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) -> VkResult,
    pub get_image_subresource_layout: unsafe extern "C" fn(
        VkDevice,
        VkImage,
        *const VkImageSubresource,
        *mut VkSubresourceLayout,
    ),
    pub create_image_view: unsafe extern "C" fn(
        VkDevice,
        *const VkImageViewCreateInfo,
        *const c_void,
        *mut VkImageView,
    ) -> VkResult,
    pub destroy_image_view: unsafe extern "C" fn(VkDevice, VkImageView, *const c_void),
    pub create_sampler: unsafe extern "C" fn(
        VkDevice,
        *const VkSamplerCreateInfo,
        *const c_void,
        *mut VkSampler,
    ) -> VkResult,
    pub destroy_sampler: unsafe extern "C" fn(VkDevice, VkSampler, *const c_void),
    pub create_shader_module: unsafe extern "C" fn(
        VkDevice,
        *const VkShaderModuleCreateInfo,
        *const c_void,
        *mut VkShaderModule,
    ) -> VkResult,
    pub destroy_shader_module: unsafe extern "C" fn(VkDevice, VkShaderModule, *const c_void),
    pub create_descriptor_set_layout: unsafe extern "C" fn(
        VkDevice,
        *const VkDescriptorSetLayoutCreateInfo,
        *const c_void,
        *mut VkDescriptorSetLayout,
    ) -> VkResult,
    pub destroy_descriptor_set_layout:
        unsafe extern "C" fn(VkDevice, VkDescriptorSetLayout, *const c_void),
    pub create_descriptor_pool: unsafe extern "C" fn(
        VkDevice,
        *const VkDescriptorPoolCreateInfo,
        *const c_void,
        *mut VkDescriptorPool,
    ) -> VkResult,
    pub destroy_descriptor_pool: unsafe extern "C" fn(VkDevice, VkDescriptorPool, *const c_void),
    pub allocate_descriptor_sets: unsafe extern "C" fn(
        VkDevice,
        *const VkDescriptorSetAllocateInfo,
        *mut VkDescriptorSet,
    ) -> VkResult,
    pub update_descriptor_sets:
        unsafe extern "C" fn(VkDevice, u32, *const VkWriteDescriptorSet, u32, *const c_void),
    pub create_pipeline_layout: unsafe extern "C" fn(
        VkDevice,
        *const VkPipelineLayoutCreateInfo,
        *const c_void,
        *mut VkPipelineLayout,
    ) -> VkResult,
    pub destroy_pipeline_layout: unsafe extern "C" fn(VkDevice, VkPipelineLayout, *const c_void),
    pub create_graphics_pipelines: unsafe extern "C" fn(
        VkDevice,
        VkPipelineCache,
        u32,
        *const VkGraphicsPipelineCreateInfo,
        *const c_void,
        *mut VkPipeline,
    ) -> VkResult,
    pub destroy_pipeline: unsafe extern "C" fn(VkDevice, VkPipeline, *const c_void),
    pub cmd_begin_rendering: unsafe extern "C" fn(VkCommandBuffer, *const VkRenderingInfo),
    pub cmd_end_rendering: unsafe extern "C" fn(VkCommandBuffer),
    pub cmd_bind_pipeline: unsafe extern "C" fn(VkCommandBuffer, u32, VkPipeline),
    pub cmd_bind_descriptor_sets: unsafe extern "C" fn(
        VkCommandBuffer,
        u32,
        VkPipelineLayout,
        u32,
        u32,
        *const VkDescriptorSet,
        u32,
        *const u32,
    ),
    pub cmd_push_constants:
        unsafe extern "C" fn(VkCommandBuffer, VkPipelineLayout, VkFlags, u32, u32, *const c_void),
    pub cmd_set_viewport: unsafe extern "C" fn(VkCommandBuffer, u32, u32, *const VkViewport),
    pub cmd_set_scissor: unsafe extern "C" fn(VkCommandBuffer, u32, u32, *const VkRect2D),
    pub cmd_draw: unsafe extern "C" fn(VkCommandBuffer, u32, u32, u32, u32),
    pub cmd_pipeline_barrier: unsafe extern "C" fn(
        VkCommandBuffer,
        VkFlags,
        VkFlags,
        VkFlags,
        u32,
        *const c_void,
        u32,
        *const c_void,
        u32,
        *const VkImageMemoryBarrier,
    ),
    pub cmd_copy_buffer_to_image: unsafe extern "C" fn(
        VkCommandBuffer,
        VkBuffer,
        VkImage,
        u32,
        u32,
        *const VkBufferImageCopy,
    ),
    pub cmd_copy_image_to_buffer: unsafe extern "C" fn(
        VkCommandBuffer,
        VkImage,
        u32,
        VkBuffer,
        u32,
        *const VkBufferImageCopy,
    ),
    pub create_query_pool: unsafe extern "C" fn(
        VkDevice,
        *const VkQueryPoolCreateInfo,
        *const c_void,
        *mut VkQueryPool,
    ) -> VkResult,
    pub destroy_query_pool: unsafe extern "C" fn(VkDevice, VkQueryPool, *const c_void),
    pub cmd_reset_query_pool: unsafe extern "C" fn(VkCommandBuffer, VkQueryPool, u32, u32),
    pub cmd_write_timestamp: unsafe extern "C" fn(VkCommandBuffer, VkFlags, VkQueryPool, u32),
    pub get_query_pool_results: unsafe extern "C" fn(
        VkDevice,
        VkQueryPool,
        u32,
        u32,
        usize,
        *mut c_void,
        VkDeviceSize,
        VkFlags,
    ) -> VkResult,
    pub get_memory_fd_khr:
        Option<unsafe extern "C" fn(VkDevice, *const VkMemoryGetFdInfoKHR, *mut i32) -> VkResult>,
}

impl VkDeviceFns {
    pub unsafe fn load(get_dev: PfnGetDeviceProcAddr, device: VkDevice) -> Option<Self> {
        macro_rules! sym {
            ($name:literal) => {{
                let p = unsafe { get_dev(device, $name.as_ptr()) };
                if p.is_null() {
                    return None;
                }
                unsafe { std::mem::transmute_copy(&p) }
            }};
        }
        let fd_ptr = unsafe { get_dev(device, c"vkGetMemoryFdKHR".as_ptr()) };
        let get_memory_fd_khr = if fd_ptr.is_null() {
            None
        } else {
            Some(unsafe { std::mem::transmute_copy(&fd_ptr) })
        };

        Some(Self {
            destroy_device: sym!(c"vkDestroyDevice"),
            get_device_queue: sym!(c"vkGetDeviceQueue"),
            queue_submit: sym!(c"vkQueueSubmit"),
            queue_wait_idle: sym!(c"vkQueueWaitIdle"),
            device_wait_idle: sym!(c"vkDeviceWaitIdle"),
            create_command_pool: sym!(c"vkCreateCommandPool"),
            destroy_command_pool: sym!(c"vkDestroyCommandPool"),
            allocate_command_buffers: sym!(c"vkAllocateCommandBuffers"),
            reset_command_buffer: sym!(c"vkResetCommandBuffer"),
            begin_command_buffer: sym!(c"vkBeginCommandBuffer"),
            end_command_buffer: sym!(c"vkEndCommandBuffer"),
            create_fence: sym!(c"vkCreateFence"),
            destroy_fence: sym!(c"vkDestroyFence"),
            wait_for_fences: sym!(c"vkWaitForFences"),
            reset_fences: sym!(c"vkResetFences"),
            create_buffer: sym!(c"vkCreateBuffer"),
            destroy_buffer: sym!(c"vkDestroyBuffer"),
            get_buffer_memory_requirements: sym!(c"vkGetBufferMemoryRequirements"),
            allocate_memory: sym!(c"vkAllocateMemory"),
            free_memory: sym!(c"vkFreeMemory"),
            bind_buffer_memory: sym!(c"vkBindBufferMemory"),
            map_memory: sym!(c"vkMapMemory"),
            unmap_memory: sym!(c"vkUnmapMemory"),
            flush_mapped_memory_ranges: sym!(c"vkFlushMappedMemoryRanges"),
            invalidate_mapped_memory_ranges: sym!(c"vkInvalidateMappedMemoryRanges"),
            create_image: sym!(c"vkCreateImage"),
            destroy_image: sym!(c"vkDestroyImage"),
            get_image_memory_requirements: sym!(c"vkGetImageMemoryRequirements"),
            bind_image_memory: sym!(c"vkBindImageMemory"),
            get_image_subresource_layout: sym!(c"vkGetImageSubresourceLayout"),
            create_image_view: sym!(c"vkCreateImageView"),
            destroy_image_view: sym!(c"vkDestroyImageView"),
            create_sampler: sym!(c"vkCreateSampler"),
            destroy_sampler: sym!(c"vkDestroySampler"),
            create_shader_module: sym!(c"vkCreateShaderModule"),
            destroy_shader_module: sym!(c"vkDestroyShaderModule"),
            create_descriptor_set_layout: sym!(c"vkCreateDescriptorSetLayout"),
            destroy_descriptor_set_layout: sym!(c"vkDestroyDescriptorSetLayout"),
            create_descriptor_pool: sym!(c"vkCreateDescriptorPool"),
            destroy_descriptor_pool: sym!(c"vkDestroyDescriptorPool"),
            allocate_descriptor_sets: sym!(c"vkAllocateDescriptorSets"),
            update_descriptor_sets: sym!(c"vkUpdateDescriptorSets"),
            create_pipeline_layout: sym!(c"vkCreatePipelineLayout"),
            destroy_pipeline_layout: sym!(c"vkDestroyPipelineLayout"),
            create_graphics_pipelines: sym!(c"vkCreateGraphicsPipelines"),
            destroy_pipeline: sym!(c"vkDestroyPipeline"),
            cmd_begin_rendering: sym!(c"vkCmdBeginRendering"),
            cmd_end_rendering: sym!(c"vkCmdEndRendering"),
            cmd_bind_pipeline: sym!(c"vkCmdBindPipeline"),
            cmd_bind_descriptor_sets: sym!(c"vkCmdBindDescriptorSets"),
            cmd_push_constants: sym!(c"vkCmdPushConstants"),
            cmd_set_viewport: sym!(c"vkCmdSetViewport"),
            cmd_set_scissor: sym!(c"vkCmdSetScissor"),
            cmd_draw: sym!(c"vkCmdDraw"),
            cmd_pipeline_barrier: sym!(c"vkCmdPipelineBarrier"),
            cmd_copy_buffer_to_image: sym!(c"vkCmdCopyBufferToImage"),
            cmd_copy_image_to_buffer: sym!(c"vkCmdCopyImageToBuffer"),
            create_query_pool: sym!(c"vkCreateQueryPool"),
            destroy_query_pool: sym!(c"vkDestroyQueryPool"),
            cmd_reset_query_pool: sym!(c"vkCmdResetQueryPool"),
            cmd_write_timestamp: sym!(c"vkCmdWriteTimestamp"),
            get_query_pool_results: sym!(c"vkGetQueryPoolResults"),
            get_memory_fd_khr,
        })
    }
}
