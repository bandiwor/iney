//! Minimal direct Vulkan 1.3+ C-ABI bindings loaded dynamically via `dlopen("libvulkan.so.1")`.
//!
//! Zero compile-time Vulkan SDK or `ash`/`wgpu` dependency. Targets strictly Vulkan 1.3+
//! (`dynamicRendering`, `VK_KHR_external_memory_fd`, `VK_EXT_external_memory_dma_buf`).

#![allow(
    non_camel_case_types,
    dead_code,
    missing_debug_implementations,
    clippy::struct_field_names
)]

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

pub type VkResult = i32;
pub type VkFlags = u32;
pub type VkBool32 = u32;
pub type VkDeviceSize = u64;

pub type VkInstance = *mut c_void;
pub type VkPhysicalDevice = *mut c_void;
pub type VkDevice = *mut c_void;
pub type VkQueue = *mut c_void;
pub type VkCommandBuffer = *mut c_void;

pub type VkCommandPool = u64;
pub type VkFence = u64;
pub type VkBuffer = u64;
pub type VkDeviceMemory = u64;
pub type VkImage = u64;
pub type VkImageView = u64;
pub type VkSampler = u64;
pub type VkShaderModule = u64;
pub type VkDescriptorSetLayout = u64;
pub type VkDescriptorPool = u64;
pub type VkDescriptorSet = u64;
pub type VkPipelineLayout = u64;
pub type VkPipeline = u64;
pub type VkPipelineCache = u64;

pub const VK_TRUE: VkBool32 = 1;
pub const VK_FALSE: VkBool32 = 0;
pub const VK_SUCCESS: VkResult = 0;
pub const VK_API_VERSION_1_3: u32 = (1 << 22) | (3 << 12);
pub const VK_QUEUE_FAMILY_IGNORED: u32 = !0_u32;

// VkStructureType
pub const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
pub const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
pub const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
pub const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
pub const VK_STRUCTURE_TYPE_SUBMIT_INFO: u32 = 4;
pub const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: u32 = 5;
pub const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: u32 = 8;
pub const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: u32 = 12;
pub const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: u32 = 14;
pub const VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO: u32 = 15;
pub const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: u32 = 16;
pub const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
pub const VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO: u32 = 19;
pub const VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO: u32 = 20;
pub const VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO: u32 = 22;
pub const VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO: u32 = 23;
pub const VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO: u32 = 24;
pub const VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO: u32 = 26;
pub const VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO: u32 = 27;
pub const VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO: u32 = 28;
pub const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
pub const VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO: u32 = 31;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
pub const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: u32 = 35;
pub const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: u32 = 39;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
pub const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER: u32 = 45;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES: u32 = 53;
pub const VK_STRUCTURE_TYPE_RENDERING_INFO: u32 = 1_000_044_000;
pub const VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO: u32 = 1_000_044_001;
pub const VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO: u32 = 1_000_044_002;
pub const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO: u32 = 1_000_072_001;
pub const VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO: u32 = 1_000_072_002;
pub const VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR: u32 = 1_000_074_002;
pub const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: u32 = 1_000_127_000;

// Formats
pub const VK_FORMAT_R8_UNORM: u32 = 9;
pub const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
pub const VK_FORMAT_R8G8B8A8_SRGB: u32 = 43;
pub const VK_FORMAT_B8G8R8A8_SRGB: u32 = 50;

// Queue / memory / usage / stage / access flags
pub const VK_QUEUE_GRAPHICS_BIT: VkFlags = 1 << 0;

pub const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: VkFlags = 1 << 0;
pub const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: VkFlags = 1 << 1;
pub const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: VkFlags = 1 << 2;

pub const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: VkFlags = 1 << 0;
pub const VK_BUFFER_USAGE_TRANSFER_DST_BIT: VkFlags = 1 << 1;
pub const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: VkFlags = 1 << 5;

pub const VK_IMAGE_TYPE_2D: u32 = 1;
pub const VK_IMAGE_VIEW_TYPE_2D: u32 = 1;
pub const VK_IMAGE_TILING_OPTIMAL: u32 = 0;
pub const VK_IMAGE_TILING_LINEAR: u32 = 1;
pub const VK_SAMPLE_COUNT_1_BIT: VkFlags = 1;
pub const VK_SHARING_MODE_EXCLUSIVE: u32 = 0;

pub const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: VkFlags = 1 << 0;
pub const VK_IMAGE_USAGE_TRANSFER_DST_BIT: VkFlags = 1 << 1;
pub const VK_IMAGE_USAGE_SAMPLED_BIT: VkFlags = 1 << 2;
pub const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: VkFlags = 1 << 4;

pub const VK_IMAGE_LAYOUT_UNDEFINED: u32 = 0;
pub const VK_IMAGE_LAYOUT_GENERAL: u32 = 1;
pub const VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL: u32 = 2;
pub const VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL: u32 = 5;
pub const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: u32 = 6;
pub const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: u32 = 7;

pub const VK_IMAGE_ASPECT_COLOR_BIT: VkFlags = 1 << 0;

pub const VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT: VkFlags = 1 << 9;

pub const VK_SHADER_STAGE_VERTEX_BIT: VkFlags = 1 << 0;
pub const VK_SHADER_STAGE_FRAGMENT_BIT: VkFlags = 1 << 4;

pub const VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST: u32 = 3;
pub const VK_POLYGON_MODE_FILL: u32 = 0;
pub const VK_CULL_MODE_NONE: VkFlags = 0;
pub const VK_FRONT_FACE_CLOCKWISE: u32 = 1;

pub const VK_BLEND_FACTOR_ONE: u32 = 1;
pub const VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA: u32 = 7;
pub const VK_BLEND_OP_ADD: u32 = 0;
pub const VK_COLOR_COMPONENT_ALL: VkFlags = 0xF;

pub const VK_DYNAMIC_STATE_VIEWPORT: u32 = 0;
pub const VK_DYNAMIC_STATE_SCISSOR: u32 = 1;

pub const VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: u32 = 1;
pub const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: u32 = 7;

pub const VK_FILTER_NEAREST: u32 = 0;
pub const VK_FILTER_LINEAR: u32 = 1;
pub const VK_SAMPLER_MIPMAP_MODE_NEAREST: u32 = 0;
pub const VK_SAMPLER_MIPMAP_MODE_LINEAR: u32 = 1;
pub const VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE: u32 = 2;

pub const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: VkFlags = 1 << 1;
pub const VK_COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
pub const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: VkFlags = 1 << 0;

pub const VK_ATTACHMENT_LOAD_OP_LOAD: u32 = 0;
pub const VK_ATTACHMENT_LOAD_OP_CLEAR: u32 = 1;
pub const VK_ATTACHMENT_STORE_OP_STORE: u32 = 0;

pub const VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT: VkFlags = 1 << 0;
pub const VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT: VkFlags = 1 << 7;
pub const VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT: VkFlags = 1 << 10;
pub const VK_PIPELINE_STAGE_TRANSFER_BIT: VkFlags = 1 << 12;
pub const VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT: VkFlags = 1 << 13;
pub const VK_PIPELINE_STAGE_ALL_COMMANDS_BIT: VkFlags = 1 << 16;

pub const VK_ACCESS_SHADER_READ_BIT: VkFlags = 1 << 5;
pub const VK_ACCESS_COLOR_ATTACHMENT_READ_BIT: VkFlags = 1 << 7;
pub const VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT: VkFlags = 1 << 8;
pub const VK_ACCESS_TRANSFER_READ_BIT: VkFlags = 1 << 11;
pub const VK_ACCESS_TRANSFER_WRITE_BIT: VkFlags = 1 << 12;
pub const VK_ACCESS_MEMORY_READ_BIT: VkFlags = 1 << 15;

pub const VK_PIPELINE_BIND_POINT_GRAPHICS: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkApplicationInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub p_application_name: *const c_char,
    pub application_version: u32,
    pub p_engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkInstanceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_application_info: *const VkApplicationInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkExtent3D {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkExtent2D {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkOffset2D {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkOffset3D {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkRect2D {
    pub offset: VkOffset2D,
    pub extent: VkExtent2D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkViewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub min_depth: f32,
    pub max_depth: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkQueueFamilyProperties {
    pub queue_flags: VkFlags,
    pub queue_count: u32,
    pub timestamp_valid_bits: u32,
    pub min_image_transfer_granularity: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryType {
    pub property_flags: VkFlags,
    pub heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryHeap {
    pub size: VkDeviceSize,
    pub flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkPhysicalDeviceMemoryProperties {
    pub memory_type_count: u32,
    pub memory_types: [VkMemoryType; 32],
    pub memory_heap_count: u32,
    pub memory_heaps: [VkMemoryHeap; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExtensionProperties {
    pub extension_name: [c_char; 256],
    pub spec_version: u32,
}

impl Default for VkExtensionProperties {
    fn default() -> Self {
        Self {
            extension_name: [0; 256],
            spec_version: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceQueueCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
    pub queue_count: u32,
    pub p_queue_priorities: *const f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVulkan13Features {
    pub s_type: u32,
    pub p_next: *mut c_void,
    pub robust_image_access: VkBool32,
    pub inline_uniform_block: VkBool32,
    pub descriptor_binding_inline_uniform_block_update_after_bind: VkBool32,
    pub pipeline_creation_cache_control: VkBool32,
    pub private_data: VkBool32,
    pub shader_demote_to_helper_invocation: VkBool32,
    pub shader_terminate_invocation: VkBool32,
    pub subgroup_size_control: VkBool32,
    pub compute_full_subgroups: VkBool32,
    pub synchronization2: VkBool32,
    pub texture_compression_astc_hdr: VkBool32,
    pub shader_zero_initialize_workgroup_memory: VkBool32,
    pub dynamic_rendering: VkBool32,
    pub shader_integer_dot_product: VkBool32,
    pub maintenance4: VkBool32,
}

impl Default for VkPhysicalDeviceVulkan13Features {
    fn default() -> Self {
        Self {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
            p_next: ptr::null_mut(),
            robust_image_access: 0,
            inline_uniform_block: 0,
            descriptor_binding_inline_uniform_block_update_after_bind: 0,
            pipeline_creation_cache_control: 0,
            private_data: 0,
            shader_demote_to_helper_invocation: 0,
            shader_terminate_invocation: 0,
            subgroup_size_control: 0,
            compute_full_subgroups: 0,
            synchronization2: 0,
            texture_compression_astc_hdr: 0,
            shader_zero_initialize_workgroup_memory: 0,
            dynamic_rendering: 0,
            shader_integer_dot_product: 0,
            maintenance4: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_create_info_count: u32,
    pub p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
    pub p_enabled_features: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandPoolCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandBufferAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub command_pool: VkCommandPool,
    pub level: u32,
    pub command_buffer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandBufferBeginInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_inheritance_info: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkFenceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSubmitInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub wait_semaphore_count: u32,
    pub p_wait_semaphores: *const u64,
    pub p_wait_dst_stage_mask: *const VkFlags,
    pub command_buffer_count: u32,
    pub p_command_buffers: *const VkCommandBuffer,
    pub signal_semaphore_count: u32,
    pub p_signal_semaphores: *const u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBufferCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub size: VkDeviceSize,
    pub usage: VkFlags,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryRequirements {
    pub size: VkDeviceSize,
    pub alignment: VkDeviceSize,
    pub memory_type_bits: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub allocation_size: VkDeviceSize,
    pub memory_type_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExternalMemoryImageCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub handle_types: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExportMemoryAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub handle_types: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryDedicatedAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub image: VkImage,
    pub buffer: VkBuffer,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryGetFdInfoKHR {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub memory: VkDeviceMemory,
    pub handle_type: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image_type: u32,
    pub format: u32,
    pub extent: VkExtent3D,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub samples: VkFlags,
    pub tiling: u32,
    pub usage: VkFlags,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
    pub initial_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresource {
    pub aspect_mask: VkFlags,
    pub mip_level: u32,
    pub array_layer: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkSubresourceLayout {
    pub offset: VkDeviceSize,
    pub size: VkDeviceSize,
    pub row_pitch: VkDeviceSize,
    pub array_pitch: VkDeviceSize,
    pub depth_pitch: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkComponentMapping {
    pub r: u32,
    pub g: u32,
    pub b: u32,
    pub a: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresourceRange {
    pub aspect_mask: VkFlags,
    pub base_mip_level: u32,
    pub level_count: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageViewCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image: VkImage,
    pub view_type: u32,
    pub format: u32,
    pub components: VkComponentMapping,
    pub subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSamplerCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub mag_filter: u32,
    pub min_filter: u32,
    pub mipmap_mode: u32,
    pub address_mode_u: u32,
    pub address_mode_v: u32,
    pub address_mode_w: u32,
    pub mip_lod_bias: f32,
    pub anisotropy_enable: VkBool32,
    pub max_anisotropy: f32,
    pub compare_enable: VkBool32,
    pub compare_op: u32,
    pub min_lod: f32,
    pub max_lod: f32,
    pub border_color: u32,
    pub unnormalized_coordinates: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkShaderModuleCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub code_size: usize,
    pub p_code: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetLayoutBinding {
    pub binding: u32,
    pub descriptor_type: u32,
    pub descriptor_count: u32,
    pub stage_flags: VkFlags,
    pub p_immutable_samplers: *const VkSampler,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetLayoutCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub binding_count: u32,
    pub p_bindings: *const VkDescriptorSetLayoutBinding,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorPoolSize {
    pub kind: u32,
    pub descriptor_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorPoolCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub max_sets: u32,
    pub pool_size_count: u32,
    pub p_pool_sizes: *const VkDescriptorPoolSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub descriptor_pool: VkDescriptorPool,
    pub descriptor_set_count: u32,
    pub p_set_layouts: *const VkDescriptorSetLayout,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorBufferInfo {
    pub buffer: VkBuffer,
    pub offset: VkDeviceSize,
    pub range: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorImageInfo {
    pub sampler: VkSampler,
    pub image_view: VkImageView,
    pub image_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkWriteDescriptorSet {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub dst_set: VkDescriptorSet,
    pub dst_binding: u32,
    pub dst_array_element: u32,
    pub descriptor_count: u32,
    pub descriptor_type: u32,
    pub p_image_info: *const VkDescriptorImageInfo,
    pub p_buffer_info: *const VkDescriptorBufferInfo,
    pub p_texel_buffer_view: *const u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPushConstantRange {
    pub stage_flags: VkFlags,
    pub offset: u32,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineLayoutCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub set_layout_count: u32,
    pub p_set_layouts: *const VkDescriptorSetLayout,
    pub push_constant_range_count: u32,
    pub p_push_constant_ranges: *const VkPushConstantRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineShaderStageCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage: VkFlags,
    pub module: VkShaderModule,
    pub p_name: *const c_char,
    pub p_specialization_info: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineVertexInputStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub vertex_binding_description_count: u32,
    pub p_vertex_binding_descriptions: *const c_void,
    pub vertex_attribute_description_count: u32,
    pub p_vertex_attribute_descriptions: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineInputAssemblyStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub topology: u32,
    pub primitive_restart_enable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineViewportStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub viewport_count: u32,
    pub p_viewports: *const VkViewport,
    pub scissor_count: u32,
    pub p_scissors: *const VkRect2D,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineRasterizationStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub depth_clamp_enable: VkBool32,
    pub rasterizer_discard_enable: VkBool32,
    pub polygon_mode: u32,
    pub cull_mode: VkFlags,
    pub front_face: u32,
    pub depth_bias_enable: VkBool32,
    pub depth_bias_constant_factor: f32,
    pub depth_bias_clamp: f32,
    pub depth_bias_slope_factor: f32,
    pub line_width: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineMultisampleStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub rasterization_samples: VkFlags,
    pub sample_shading_enable: VkBool32,
    pub min_sample_shading: f32,
    pub p_sample_mask: *const u32,
    pub alpha_to_coverage_enable: VkBool32,
    pub alpha_to_one_enable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineColorBlendAttachmentState {
    pub blend_enable: VkBool32,
    pub src_color_blend_factor: u32,
    pub dst_color_blend_factor: u32,
    pub color_blend_op: u32,
    pub src_alpha_blend_factor: u32,
    pub dst_alpha_blend_factor: u32,
    pub alpha_blend_op: u32,
    pub color_write_mask: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineColorBlendStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub logic_op_enable: VkBool32,
    pub logic_op: u32,
    pub attachment_count: u32,
    pub p_attachments: *const VkPipelineColorBlendAttachmentState,
    pub blend_constants: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineDynamicStateCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub dynamic_state_count: u32,
    pub p_dynamic_states: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineRenderingCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub view_mask: u32,
    pub color_attachment_count: u32,
    pub p_color_attachment_formats: *const u32,
    pub depth_attachment_format: u32,
    pub stencil_attachment_format: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkGraphicsPipelineCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage_count: u32,
    pub p_stages: *const VkPipelineShaderStageCreateInfo,
    pub p_vertex_input_state: *const VkPipelineVertexInputStateCreateInfo,
    pub p_input_assembly_state: *const VkPipelineInputAssemblyStateCreateInfo,
    pub p_tessellation_state: *const c_void,
    pub p_viewport_state: *const VkPipelineViewportStateCreateInfo,
    pub p_rasterization_state: *const VkPipelineRasterizationStateCreateInfo,
    pub p_multisample_state: *const VkPipelineMultisampleStateCreateInfo,
    pub p_depth_stencil_state: *const c_void,
    pub p_color_blend_state: *const VkPipelineColorBlendStateCreateInfo,
    pub p_dynamic_state: *const VkPipelineDynamicStateCreateInfo,
    pub layout: VkPipelineLayout,
    pub render_pass: u64,
    pub subpass: u32,
    pub base_pipeline_handle: VkPipeline,
    pub base_pipeline_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union VkClearValue {
    pub color_f32: [f32; 4],
    pub color_u32: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkRenderingAttachmentInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub image_view: VkImageView,
    pub image_layout: u32,
    pub resolve_mode: u32,
    pub resolve_image_view: VkImageView,
    pub resolve_image_layout: u32,
    pub load_op: u32,
    pub store_op: u32,
    pub clear_value: VkClearValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkRenderingInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub render_area: VkRect2D,
    pub layer_count: u32,
    pub view_mask: u32,
    pub color_attachment_count: u32,
    pub p_color_attachments: *const VkRenderingAttachmentInfo,
    pub p_depth_attachment: *const VkRenderingAttachmentInfo,
    pub p_stencil_attachment: *const VkRenderingAttachmentInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageMemoryBarrier {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub src_access_mask: VkFlags,
    pub dst_access_mask: VkFlags,
    pub old_layout: u32,
    pub new_layout: u32,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
    pub image: VkImage,
    pub subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresourceLayers {
    pub aspect_mask: VkFlags,
    pub mip_level: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkBufferImageCopy {
    pub buffer_offset: VkDeviceSize,
    pub buffer_row_length: u32,
    pub buffer_image_height: u32,
    pub image_subresource: VkImageSubresourceLayers,
    pub image_offset: VkOffset3D,
    pub image_extent: VkExtent3D,
}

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
            get_memory_fd_khr,
        })
    }
}
