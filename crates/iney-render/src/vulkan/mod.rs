//! Direct zero-crate Vulkan 1.3+ GPU renderer (`dynamicRendering`, instanced SDF uber-shader,
//! Dual-Kawase backdrop blur, R8/RGBA8 atlas uploads, zero-copy `DMA-BUF` Wayland export, and
//! offscreen GPU readback for automated verification).

pub(crate) mod sys;

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr;
use std::time::Instant;

use iney_math::{Corners, Rect, Size, Transform2D};

use crate::{Brush, DisplayList, FrameStats, PixelFormat, RenderBackend, RenderCmd, TextureId};
use sys::{
    PfnGetDeviceProcAddr, VK_ACCESS_COLOR_ATTACHMENT_READ_BIT,
    VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_MEMORY_READ_BIT, VK_ACCESS_SHADER_READ_BIT,
    VK_ACCESS_TRANSFER_READ_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_API_VERSION_1_3,
    VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_LOAD_OP_LOAD, VK_ATTACHMENT_STORE_OP_STORE,
    VK_BLEND_FACTOR_ONE, VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA, VK_BLEND_OP_ADD,
    VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
    VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VK_COLOR_COMPONENT_ALL, VK_COMMAND_BUFFER_LEVEL_PRIMARY,
    VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
    VK_CULL_MODE_NONE, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
    VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, VK_DYNAMIC_STATE_SCISSOR, VK_DYNAMIC_STATE_VIEWPORT,
    VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, VK_FALSE, VK_FILTER_LINEAR, VK_FILTER_NEAREST,
    VK_FORMAT_B8G8R8A8_SRGB, VK_FORMAT_R8_UNORM, VK_FORMAT_R8G8B8A8_SRGB, VK_FRONT_FACE_CLOCKWISE,
    VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL,
    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_TILING_LINEAR,
    VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_TYPE_2D, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
    VK_IMAGE_USAGE_SAMPLED_BIT, VK_IMAGE_USAGE_TRANSFER_DST_BIT, VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
    VK_IMAGE_VIEW_TYPE_2D, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
    VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
    VK_PIPELINE_BIND_POINT_GRAPHICS, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
    VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
    VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
    VK_PIPELINE_STAGE_TRANSFER_BIT, VK_POLYGON_MODE_FILL, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
    VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_GRAPHICS_BIT, VK_SAMPLE_COUNT_1_BIT,
    VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, VK_SAMPLER_MIPMAP_MODE_LINEAR,
    VK_SAMPLER_MIPMAP_MODE_NEAREST, VK_SHADER_STAGE_FRAGMENT_BIT, VK_SHADER_STAGE_VERTEX_BIT,
    VK_SHARING_MODE_EXCLUSIVE, VK_STRUCTURE_TYPE_APPLICATION_INFO,
    VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
    VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
    VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
    VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
    VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
    VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO, VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
    VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
    VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
    VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
    VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
    VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
    VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, VK_STRUCTURE_TYPE_RENDERING_INFO,
    VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
    VK_STRUCTURE_TYPE_SUBMIT_INFO, VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, VK_SUCCESS, VK_TRUE,
    VkApplicationInfo, VkBuffer, VkBufferCreateInfo, VkBufferImageCopy, VkClearValue,
    VkCommandBuffer, VkCommandBufferAllocateInfo, VkCommandBufferBeginInfo, VkCommandPool,
    VkCommandPoolCreateInfo, VkComponentMapping, VkDescriptorBufferInfo, VkDescriptorImageInfo,
    VkDescriptorPool, VkDescriptorPoolCreateInfo, VkDescriptorPoolSize, VkDescriptorSet,
    VkDescriptorSetAllocateInfo, VkDescriptorSetLayout, VkDescriptorSetLayoutBinding,
    VkDescriptorSetLayoutCreateInfo, VkDevice, VkDeviceCreateInfo, VkDeviceFns, VkDeviceMemory,
    VkDeviceQueueCreateInfo, VkExportMemoryAllocateInfo, VkExtensionProperties, VkExtent2D,
    VkExtent3D, VkExternalMemoryImageCreateInfo, VkFence, VkFenceCreateInfo,
    VkGraphicsPipelineCreateInfo, VkImage, VkImageCreateInfo, VkImageMemoryBarrier,
    VkImageSubresource, VkImageSubresourceLayers, VkImageSubresourceRange, VkImageView,
    VkImageViewCreateInfo, VkInstance, VkInstanceCreateInfo, VkLib, VkMemoryAllocateInfo,
    VkMemoryDedicatedAllocateInfo, VkMemoryGetFdInfoKHR, VkMemoryRequirements, VkOffset2D,
    VkOffset3D, VkPhysicalDevice, VkPhysicalDeviceMemoryProperties,
    VkPhysicalDeviceVulkan13Features, VkPipeline, VkPipelineColorBlendAttachmentState,
    VkPipelineColorBlendStateCreateInfo, VkPipelineDynamicStateCreateInfo,
    VkPipelineInputAssemblyStateCreateInfo, VkPipelineLayout, VkPipelineLayoutCreateInfo,
    VkPipelineMultisampleStateCreateInfo, VkPipelineRasterizationStateCreateInfo,
    VkPipelineRenderingCreateInfo, VkPipelineShaderStageCreateInfo,
    VkPipelineVertexInputStateCreateInfo, VkPipelineViewportStateCreateInfo, VkPushConstantRange,
    VkQueue, VkQueueFamilyProperties, VkRect2D, VkRenderingAttachmentInfo, VkRenderingInfo,
    VkResult, VkSampler, VkSamplerCreateInfo, VkShaderModuleCreateInfo, VkSubmitInfo,
    VkSubresourceLayout, VkViewport, VkWriteDescriptorSet,
};

const SDF_VERT_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sdf_uber.vert.spv"));
const SDF_FRAG_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sdf_uber.frag.spv"));
const BLUR_VERT_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur.vert.spv"));
const BLUR_FRAG_SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur.frag.spv"));

const MAX_INSTANCES: usize = 8_192;

/// 128-byte std430 instance record uploaded directly to the GPU SSBO.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct GpuInstance {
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
struct SdfPushConstants {
    viewport_size: [f32; 2],
    scale_factor: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BlurPushConstants {
    texel_size: [f32; 2],
    radius: f32,
    pass_mode: i32,
}

const _: () = {
    assert!(size_of::<GpuInstance>() == 128);
};

/// Descriptor for a zero-copy Vulkan DMA-BUF render target exported to Wayland.
#[derive(Debug, Clone, Copy)]
pub struct ExportedDmabuf {
    pub fd: RawFd,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
}

struct GpuImage {
    image: VkImage,
    memory: VkDeviceMemory,
    view: VkImageView,
    width: u32,
    height: u32,
    format: u32,
    layout: u32,
    stride: u32,
    offset: u32,
    dmabuf_fd: Option<OwnedFd>,
}

struct GpuBuffer {
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    size: u64,
    mapped: *mut u8,
}

/// Direct Vulkan 1.3+ GPU renderer supporting both zero-copy Wayland DMA-BUF presentation and
/// offscreen GPU rendering/readback.
pub struct VulkanRenderer {
    _lib: VkLib,
    instance: VkInstance,
    destroy_instance: unsafe extern "C" fn(VkInstance, *const std::ffi::c_void),
    device: VkDevice,
    fns: VkDeviceFns,
    queue: VkQueue,
    mem_props: VkPhysicalDeviceMemoryProperties,
    dmabuf_export_supported: bool,

    cmd_pool: VkCommandPool,
    cmd_buf: VkCommandBuffer,
    fence: VkFence,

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

    // Triple-buffered render targets (exportable as DMA-BUF when `export_dmabuf == true`,
    // guaranteeing flicker-free fullscreen direct scanout with wl_buffer::release tracking).
    targets: [GpuImage; 3],
    active_target: usize,
    export_dmabuf: bool,

    // Half-resolution Dual-Kawase blur targets.
    blur_ping: GpuImage,
    blur_pong: GpuImage,

    width: u32,
    height: u32,
    scale_factor: f32,
    staged_instances: Vec<GpuInstance>,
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

fn check(op: &str, code: VkResult) -> io::Result<()> {
    if code == VK_SUCCESS {
        Ok(())
    } else {
        Err(vk_err(op, code))
    }
}

fn spv_bytes_to_words(bytes: &[u8]) -> Vec<u32> {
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

fn find_memory_type(
    props: &VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: u32,
) -> Option<u32> {
    (0..props.memory_type_count).find(|&i| {
        (type_bits & (1 << i)) != 0
            && (props.memory_types[i as usize].property_flags & required) == required
    })
}

type FnDestroyInstance = unsafe extern "C" fn(VkInstance, *const std::ffi::c_void);
type FnEnumPhys = unsafe extern "C" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
type FnQueueProps = unsafe extern "C" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
type FnMemProps = unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties);
type FnEnumDevExt = unsafe extern "C" fn(
    VkPhysicalDevice,
    *const std::ffi::c_char,
    *mut u32,
    *mut VkExtensionProperties,
) -> VkResult;
type FnCreateDevice = unsafe extern "C" fn(
    VkPhysicalDevice,
    *const VkDeviceCreateInfo,
    *const std::ffi::c_void,
    *mut VkDevice,
) -> VkResult;

impl VulkanRenderer {
    /// Initializes a Vulkan 1.3+ GPU renderer.
    ///
    /// Set `export_dmabuf = true` for zero-copy Wayland presentation (`zwp_linux_dmabuf_v1`),
    /// or `false` for optimal-tiling offscreen rendering / readback.
    pub fn new(
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
        export_dmabuf: bool,
    ) -> io::Result<Self> {
        let lib = VkLib::load().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "libvulkan.so.1 not available")
        })?;

        let app_info = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: c"iney".as_ptr(),
            application_version: 1,
            p_engine_name: c"iney-render".as_ptr(),
            engine_version: 1,
            api_version: VK_API_VERSION_1_3,
        };
        let inst_ci = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &raw const app_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
        };

        let mut instance: VkInstance = ptr::null_mut();
        // SAFETY: valid instance create info.
        check("vkCreateInstance", unsafe {
            (lib.create_instance)(&raw const inst_ci, ptr::null(), &raw mut instance)
        })?;

        // SAFETY: instance is live and function names match Vulkan 1.3 spec.
        let (
            destroy_instance,
            enum_phys,
            queue_props,
            mem_props_fn,
            enum_dev_ext,
            create_device,
            get_dev_proc,
        ) = unsafe {
            (
                lib.inst_sym::<FnDestroyInstance>(instance, c"vkDestroyInstance")
                    .ok_or_else(|| io::Error::other("missing vkDestroyInstance"))?,
                lib.inst_sym::<FnEnumPhys>(instance, c"vkEnumeratePhysicalDevices")
                    .ok_or_else(|| io::Error::other("missing vkEnumeratePhysicalDevices"))?,
                lib.inst_sym::<FnQueueProps>(instance, c"vkGetPhysicalDeviceQueueFamilyProperties")
                    .ok_or_else(|| {
                        io::Error::other("missing vkGetPhysicalDeviceQueueFamilyProperties")
                    })?,
                lib.inst_sym::<FnMemProps>(instance, c"vkGetPhysicalDeviceMemoryProperties")
                    .ok_or_else(|| {
                        io::Error::other("missing vkGetPhysicalDeviceMemoryProperties")
                    })?,
                lib.inst_sym::<FnEnumDevExt>(instance, c"vkEnumerateDeviceExtensionProperties")
                    .ok_or_else(|| {
                        io::Error::other("missing vkEnumerateDeviceExtensionProperties")
                    })?,
                lib.inst_sym::<FnCreateDevice>(instance, c"vkCreateDevice")
                    .ok_or_else(|| io::Error::other("missing vkCreateDevice"))?,
                lib.inst_sym::<PfnGetDeviceProcAddr>(instance, c"vkGetDeviceProcAddr")
                    .ok_or_else(|| io::Error::other("missing vkGetDeviceProcAddr"))?,
            )
        };

        // Pick a physical device with graphics support.
        let mut dev_count = 0_u32;
        // SAFETY: querying count of physical devices.
        check("vkEnumeratePhysicalDevices(count)", unsafe {
            enum_phys(instance, &raw mut dev_count, ptr::null_mut())
        })?;
        if dev_count == 0 {
            // SAFETY: destroying instance on failure.
            unsafe { destroy_instance(instance, ptr::null()) };
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no Vulkan physical devices found",
            ));
        }
        let mut phys_devs = vec![ptr::null_mut(); dev_count as usize];
        // SAFETY: populating physical devices slice.
        check("vkEnumeratePhysicalDevices", unsafe {
            enum_phys(instance, &raw mut dev_count, phys_devs.as_mut_ptr())
        })?;

        let mut chosen_phys = None;
        let mut graphics_family = 0_u32;
        for &phys in &phys_devs {
            let mut qcount = 0_u32;
            // SAFETY: querying queue family count.
            unsafe { queue_props(phys, &raw mut qcount, ptr::null_mut()) };
            let mut qprops = vec![VkQueueFamilyProperties::default(); qcount as usize];
            // SAFETY: populating queue family properties.
            unsafe { queue_props(phys, &raw mut qcount, qprops.as_mut_ptr()) };
            if let Some((idx, _)) = qprops
                .iter()
                .enumerate()
                .find(|(_, q)| (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0)
            {
                chosen_phys = Some(phys);
                graphics_family = idx as u32;
                break;
            }
        }
        let Some(phys) = chosen_phys else {
            // SAFETY: destroying instance on failure.
            unsafe { destroy_instance(instance, ptr::null()) };
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no graphics-capable Vulkan queue family",
            ));
        };

        let mut mem_props = VkPhysicalDeviceMemoryProperties::default();
        // SAFETY: querying memory properties of chosen physical device.
        unsafe { mem_props_fn(phys, &raw mut mem_props) };

        // Check DMA-BUF export extension support.
        let mut ext_count = 0_u32;
        // SAFETY: querying device extension count.
        let _ = unsafe { enum_dev_ext(phys, ptr::null(), &raw mut ext_count, ptr::null_mut()) };
        let mut exts = vec![VkExtensionProperties::default(); ext_count as usize];
        // SAFETY: reading device extensions.
        let _ = unsafe { enum_dev_ext(phys, ptr::null(), &raw mut ext_count, exts.as_mut_ptr()) };

        let has_ext = |target: &CStr| {
            exts.iter().any(|e| {
                // SAFETY: Vulkan guarantees extension_name is NUL-terminated.
                let name = unsafe { CStr::from_ptr(e.extension_name.as_ptr()) };
                name == target
            })
        };
        let dmabuf_export_supported =
            has_ext(c"VK_KHR_external_memory_fd") && has_ext(c"VK_EXT_external_memory_dma_buf");

        let mut enabled_exts: Vec<*const std::ffi::c_char> = Vec::new();
        if dmabuf_export_supported {
            enabled_exts.push(c"VK_KHR_external_memory_fd".as_ptr());
            enabled_exts.push(c"VK_EXT_external_memory_dma_buf".as_ptr());
        }

        let priority = 1.0_f32;
        let queue_ci = VkDeviceQueueCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_family_index: graphics_family,
            queue_count: 1,
            p_queue_priorities: &raw const priority,
        };
        let mut vk13 = VkPhysicalDeviceVulkan13Features {
            dynamic_rendering: VK_TRUE,
            synchronization2: VK_TRUE,
            ..VkPhysicalDeviceVulkan13Features::default()
        };
        let dev_ci = VkDeviceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            p_next: (&raw mut vk13).cast(),
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &raw const queue_ci,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: enabled_exts.len() as u32,
            pp_enabled_extension_names: enabled_exts.as_ptr(),
            p_enabled_features: ptr::null(),
        };

        let mut device: VkDevice = ptr::null_mut();
        // SAFETY: creating logical Vulkan 1.3 device.
        if let Err(err) = check("vkCreateDevice", unsafe {
            create_device(phys, &raw const dev_ci, ptr::null(), &raw mut device)
        }) {
            // SAFETY: cleaning up instance on device creation error.
            unsafe { destroy_instance(instance, ptr::null()) };
            return Err(err);
        }

        // SAFETY: loading device function table for newly created device.
        let fns = unsafe { VkDeviceFns::load(get_dev_proc, device) }
            .ok_or_else(|| io::Error::other("failed to load Vulkan 1.3 device functions"))?;

        let mut queue: VkQueue = ptr::null_mut();
        // SAFETY: retrieving primary graphics queue.
        unsafe { (fns.get_device_queue)(device, graphics_family, 0, &raw mut queue) };

        // Command pool, command buffer, and fence.
        let pool_ci = VkCommandPoolCreateInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
            queue_family_index: graphics_family,
        };
        let mut cmd_pool = 0;
        // SAFETY: creating command pool on valid device.
        check("vkCreateCommandPool", unsafe {
            (fns.create_command_pool)(device, &raw const pool_ci, ptr::null(), &raw mut cmd_pool)
        })?;

        let alloc_ci = VkCommandBufferAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
            p_next: ptr::null(),
            command_pool: cmd_pool,
            level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
        };
        let mut cmd_buf: VkCommandBuffer = ptr::null_mut();
        // SAFETY: allocating single reusable primary command buffer.
        check("vkAllocateCommandBuffers", unsafe {
            (fns.allocate_command_buffers)(device, &raw const alloc_ci, &raw mut cmd_buf)
        })?;

        let fence_ci = VkFenceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
        };
        let mut fence = 0;
        // SAFETY: creating frame fence.
        check("vkCreateFence", unsafe {
            (fns.create_fence)(device, &raw const fence_ci, ptr::null(), &raw mut fence)
        })?;

        // Shared linear sampler.
        let sampler_ci = VkSamplerCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            mag_filter: VK_FILTER_LINEAR,
            min_filter: VK_FILTER_LINEAR,
            mipmap_mode: VK_SAMPLER_MIPMAP_MODE_LINEAR,
            address_mode_u: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            address_mode_v: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            address_mode_w: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            mip_lod_bias: 0.0,
            anisotropy_enable: VK_FALSE,
            max_anisotropy: 1.0,
            compare_enable: VK_FALSE,
            compare_op: 0,
            min_lod: 0.0,
            max_lod: 0.0,
            border_color: 0,
            unnormalized_coordinates: VK_FALSE,
        };
        let mut sampler = 0;
        // SAFETY: creating linear clamp-to-edge sampler.
        check("vkCreateSampler", unsafe {
            (fns.create_sampler)(device, &raw const sampler_ci, ptr::null(), &raw mut sampler)
        })?;

        let glyph_sampler_ci = VkSamplerCreateInfo {
            mag_filter: VK_FILTER_NEAREST,
            min_filter: VK_FILTER_NEAREST,
            mipmap_mode: VK_SAMPLER_MIPMAP_MODE_NEAREST,
            ..sampler_ci
        };
        let mut glyph_sampler = 0;
        // SAFETY: creating 1:1 nearest sampler for crisp subpixel-baked R8 glyph atlas.
        check("vkCreateSampler(glyph)", unsafe {
            (fns.create_sampler)(
                device,
                &raw const glyph_sampler_ci,
                ptr::null(),
                &raw mut glyph_sampler,
            )
        })?;

        // Descriptor layouts & pipelines.
        let sdf_bindings = [
            VkDescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            },
            VkDescriptorSetLayoutBinding {
                binding: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            },
            VkDescriptorSetLayoutBinding {
                binding: 2,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            },
            VkDescriptorSetLayoutBinding {
                binding: 3,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            },
        ];
        let sdf_dsl_ci = VkDescriptorSetLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: sdf_bindings.len() as u32,
            p_bindings: sdf_bindings.as_ptr(),
        };
        let mut sdf_set_layout = 0;
        // SAFETY: creating SDF descriptor set layout.
        check("vkCreateDescriptorSetLayout(sdf)", unsafe {
            (fns.create_descriptor_set_layout)(
                device,
                &raw const sdf_dsl_ci,
                ptr::null(),
                &raw mut sdf_set_layout,
            )
        })?;

        let blur_binding = VkDescriptorSetLayoutBinding {
            binding: 0,
            descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
            p_immutable_samplers: ptr::null(),
        };
        let blur_dsl_ci = VkDescriptorSetLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: 1,
            p_bindings: &raw const blur_binding,
        };
        let mut blur_set_layout = 0;
        // SAFETY: creating blur descriptor set layout.
        check("vkCreateDescriptorSetLayout(blur)", unsafe {
            (fns.create_descriptor_set_layout)(
                device,
                &raw const blur_dsl_ci,
                ptr::null(),
                &raw mut blur_set_layout,
            )
        })?;

        let target_format = if export_dmabuf && dmabuf_export_supported {
            VK_FORMAT_B8G8R8A8_SRGB
        } else {
            VK_FORMAT_R8G8B8A8_SRGB
        };

        let (sdf_pipeline_layout, sdf_pipeline) = create_graphics_pipeline(
            device,
            &fns,
            sdf_set_layout,
            size_of::<SdfPushConstants>() as u32,
            VK_SHADER_STAGE_VERTEX_BIT,
            SDF_VERT_SPV,
            SDF_FRAG_SPV,
            target_format,
            true,
        )?;
        let (blur_pipeline_layout, blur_pipeline) = create_graphics_pipeline(
            device,
            &fns,
            blur_set_layout,
            size_of::<BlurPushConstants>() as u32,
            VK_SHADER_STAGE_FRAGMENT_BIT,
            BLUR_VERT_SPV,
            BLUR_FRAG_SPV,
            VK_FORMAT_R8G8B8A8_SRGB,
            false,
        )?;

        // Descriptor pool + sets.
        let pool_sizes = [
            VkDescriptorPoolSize {
                kind: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 2,
            },
            VkDescriptorPoolSize {
                kind: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 8,
            },
        ];
        let dp_ci = VkDescriptorPoolCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            max_sets: 4,
            pool_size_count: pool_sizes.len() as u32,
            p_pool_sizes: pool_sizes.as_ptr(),
        };
        let mut desc_pool = 0;
        // SAFETY: creating descriptor pool.
        check("vkCreateDescriptorPool", unsafe {
            (fns.create_descriptor_pool)(device, &raw const dp_ci, ptr::null(), &raw mut desc_pool)
        })?;

        let layouts = [sdf_set_layout, blur_set_layout, blur_set_layout];
        let ds_ai = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: ptr::null(),
            descriptor_pool: desc_pool,
            descriptor_set_count: 3,
            p_set_layouts: layouts.as_ptr(),
        };
        let mut desc_sets = [0_u64; 3];
        // SAFETY: allocating descriptor sets.
        check("vkAllocateDescriptorSets", unsafe {
            (fns.allocate_descriptor_sets)(device, &raw const ds_ai, desc_sets.as_mut_ptr())
        })?;
        let [sdf_desc_set, blur_desc_down, blur_desc_up] = desc_sets;

        // Compact host-coherent instance SSBO (1 MB for 8k instances) + 512 KB growable staging buffer.
        let instance_buf = create_host_buffer(
            device,
            &fns,
            &mem_props,
            (MAX_INSTANCES * size_of::<GpuInstance>()) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
        )?;
        let staging_buf = create_host_buffer(
            device,
            &fns,
            &mem_props,
            512 * 1024,
            VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;

        let w = physical_width.max(1);
        let h = physical_height.max(1);
        let use_dmabuf = export_dmabuf && dmabuf_export_supported;

        // Seed 1x1 dummy atlas textures so descriptors are always valid.
        let r8_atlas_img = create_gpu_image(
            device,
            &fns,
            &mem_props,
            1,
            1,
            VK_FORMAT_R8_UNORM,
            VK_IMAGE_TILING_OPTIMAL,
            VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            false,
        )?;
        let rgba_atlas_img = create_gpu_image(
            device,
            &fns,
            &mem_props,
            1,
            1,
            VK_FORMAT_R8G8B8A8_SRGB,
            VK_IMAGE_TILING_OPTIMAL,
            VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            false,
        )?;

        let target0 =
            create_render_target(device, &fns, &mem_props, w, h, target_format, use_dmabuf)?;
        let target1 =
            create_render_target(device, &fns, &mem_props, w, h, target_format, use_dmabuf)?;
        let target2 =
            create_render_target(device, &fns, &mem_props, w, h, target_format, use_dmabuf)?;
        let blur_w = (w / 2).max(1);
        let blur_h = (h / 2).max(1);
        let blur_down_img = create_gpu_image(
            device,
            &fns,
            &mem_props,
            blur_w,
            blur_h,
            VK_FORMAT_R8G8B8A8_SRGB,
            VK_IMAGE_TILING_OPTIMAL,
            VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            false,
        )?;
        let blur_up_img = create_gpu_image(
            device,
            &fns,
            &mem_props,
            blur_w,
            blur_h,
            VK_FORMAT_R8G8B8A8_SRGB,
            VK_IMAGE_TILING_OPTIMAL,
            VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            false,
        )?;

        let mut renderer = Self {
            _lib: lib,
            instance,
            destroy_instance,
            device,
            fns,
            queue,
            mem_props,
            dmabuf_export_supported,
            cmd_pool,
            cmd_buf,
            fence,
            sampler,
            glyph_sampler,
            sdf_set_layout,
            sdf_pipeline_layout,
            sdf_pipeline,
            blur_set_layout,
            blur_pipeline_layout,
            blur_pipeline,
            desc_pool,
            sdf_desc_set,
            blur_desc_down,
            blur_desc_up,
            instance_buf,
            staging_buf,
            r8_atlas_img,
            rgba_atlas_img,
            targets: [target0, target1, target2],
            active_target: 0,
            export_dmabuf: use_dmabuf,
            blur_ping: blur_down_img,
            blur_pong: blur_up_img,
            width: w,
            height: h,
            scale_factor: scale_factor.max(0.5),
            staged_instances: Vec::with_capacity(512),
        };

        renderer.transition_initial_textures()?;
        renderer.update_descriptors();
        Ok(renderer)
    }

    pub fn supports_dmabuf_export(&self) -> bool {
        self.export_dmabuf
    }

    /// Returns the exported DMA-BUF descriptor of the active swapchain target (`slot 0` or `1`).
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

    /// Selects which triple-buffered swapchain slot (`0`, `1`, or `2`) will be rendered next.
    pub fn set_active_target(&mut self, slot: usize) {
        self.active_target = slot % self.targets.len();
    }

    /// Copies the last rendered target back to CPU RGBA8 bytes (used in GPU tests & screenshots).
    pub fn readback_rgba8(&mut self) -> io::Result<Vec<u8>> {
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

        let mut out = vec![0_u8; byte_len as usize];
        // SAFETY: staging_buf is persistently mapped host-coherent memory of size >= byte_len.
        unsafe {
            ptr::copy_nonoverlapping(self.staging_buf.mapped, out.as_mut_ptr(), out.len());
        }
        if fmt == VK_FORMAT_B8G8R8A8_SRGB {
            for px in out.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Ok(out)
    }

    fn recreate_staging_buffer(&mut self, min_size: u64) -> io::Result<()> {
        // SAFETY: waiting idle before freeing staging buffer.
        unsafe { (self.fns.device_wait_idle)(self.device) };
        destroy_gpu_buffer(self.device, &self.fns, &self.staging_buf);
        self.staging_buf = create_host_buffer(
            self.device,
            &self.fns,
            &self.mem_props,
            min_size.next_power_of_two(),
            VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        )?;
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
        check("vkWaitForFences", unsafe {
            (self.fns.wait_for_fences)(self.device, 1, &raw const self.fence, VK_TRUE, u64::MAX)
        })
    }

    fn encode_display_list(&mut self, list: &DisplayList) -> Vec<(usize, usize, Option<f32>)> {
        self.staged_instances.clear();
        let s = self.scale_factor;
        let full_clip = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let mut clip_stack = vec![(full_clip, Corners::ZERO)];
        let mut transform_stack = vec![Transform2D::IDENTITY];
        let mut opacity_stack = vec![1.0_f32];

        // Each batch is `(start_instance, count, Option<blur_radius_before_this_batch>)`.
        let mut batches: Vec<(usize, usize, Option<f32>)> = Vec::new();
        let mut batch_start = 0_usize;
        let mut pending_blur: Option<f32> = None;

        for cmd in &list.commands {
            if self.staged_instances.len() >= MAX_INSTANCES {
                break;
            }
            let (clip_rect, clip_corners) = *clip_stack.last().expect("clip");
            let transform = *transform_stack.last().expect("transform");
            let opacity = *opacity_stack.last().expect("opacity");
            let clip_arr = [
                clip_rect.x(),
                clip_rect.y(),
                clip_rect.width(),
                clip_rect.height(),
            ];
            let clip_c_arr = clip_corners.to_array();

            match *cmd {
                RenderCmd::PushClip { rect, corners } => {
                    let phys = transform.transform_rect_bbox(rect).scale(s);
                    clip_stack.push((clip_rect.intersection(phys), corners.scale(s)));
                }
                RenderCmd::PopClip => {
                    if clip_stack.len() > 1 {
                        clip_stack.pop();
                    }
                }
                RenderCmd::PushTransform(t) => transform_stack.push(transform.then(t)),
                RenderCmd::PopTransform => {
                    if transform_stack.len() > 1 {
                        transform_stack.pop();
                    }
                }
                RenderCmd::PushOpacity(a) => {
                    opacity_stack.push((opacity * a).clamp(0.0, 1.0));
                }
                RenderCmd::PopOpacity => {
                    if opacity_stack.len() > 1 {
                        opacity_stack.pop();
                    }
                }
                RenderCmd::Quad(q) => {
                    let b = transform.transform_rect_bbox(q.bounds).scale(s);
                    let c = q.corners.scale(s).clamp_to_size(b.size);
                    let (kind, color0, color1, uv_rect) = match q.fill {
                        Brush::Solid(col) => (
                            0.0,
                            col.to_linear_array(),
                            q.border_color.to_linear_array(),
                            [0.0; 4],
                        ),
                        Brush::LinearGradient {
                            start,
                            end,
                            color_start,
                            color_end,
                        } => {
                            let gs = transform.transform_point(start);
                            let ge = transform.transform_point(end);
                            (
                                1.0,
                                color_start.to_linear_array(),
                                color_end.to_linear_array(),
                                [gs.x * s, gs.y * s, ge.x * s, ge.y * s],
                            )
                        }
                    };
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0,
                        color1,
                        uv_rect,
                        params: [kind, q.border_width * s, opacity, 0.0],
                    });
                }
                RenderCmd::Shadow(sh) => {
                    let shifted = Rect::new(
                        sh.bounds.x() + sh.offset.x,
                        sh.bounds.y() + sh.offset.y,
                        sh.bounds.width(),
                        sh.bounds.height(),
                    );
                    let b = transform.transform_rect_bbox(shifted).scale(s);
                    let c = sh.corners.scale(s).clamp_to_size(b.size);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0: sh.color.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [0.0; 4],
                        params: [2.0, sh.blur_radius * s, opacity, sh.spread * s],
                    });
                }
                RenderCmd::TexturedQuad(tq) => {
                    let b = transform.transform_rect_bbox(tq.bounds).scale(s);
                    let (bx, by, bw, bh) = if tq.is_alpha_mask {
                        (
                            b.x().round(),
                            b.y().round(),
                            b.width().round(),
                            b.height().round(),
                        )
                    } else {
                        (b.x(), b.y(), b.width(), b.height())
                    };
                    let c = tq.corners.scale(s).clamp_to_size(b.size);
                    let kind = if tq.is_alpha_mask { 3.0 } else { 4.0 };
                    self.staged_instances.push(GpuInstance {
                        bounds: [bx, by, bw, bh],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0: tq.tint.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [tq.uv.x(), tq.uv.y(), tq.uv.width(), tq.uv.height()],
                        params: [kind, 0.0, opacity, 0.0],
                    });
                }
                RenderCmd::BackdropBlur(blur) => {
                    // Flush instances before the blur pass so the Kawase shader samples them!
                    let count = self.staged_instances.len() - batch_start;
                    if count > 0 || pending_blur.is_some() {
                        batches.push((batch_start, count, pending_blur.take()));
                        batch_start = self.staged_instances.len();
                    }
                    pending_blur = Some((blur.radius * s * 0.5).clamp(1.0, 16.0));

                    let b = transform.transform_rect_bbox(blur.bounds).scale(s);
                    let c = blur.corners.scale(s).clamp_to_size(b.size);
                    let inv_w = 1.0 / (self.width as f32);
                    let inv_h = 1.0 / (self.height as f32);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0: blur.tint.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [
                            b.x() * inv_w,
                            b.y() * inv_h,
                            b.width() * inv_w,
                            b.height() * inv_h,
                        ],
                        params: [5.0, blur.radius * s, opacity, 0.0],
                    });
                }
                RenderCmd::ExternalVideo { .. } => {}
            }
        }

        let tail = self.staged_instances.len() - batch_start;
        if tail > 0 || pending_blur.is_some() || batches.is_empty() {
            batches.push((batch_start, tail, pending_blur));
        }
        batches
    }
}

impl RenderBackend for VulkanRenderer {
    fn resize(&mut self, physical_size: Size, scale_factor: f32) {
        let w = (physical_size.width.round() as u32).max(1);
        let h = (physical_size.height.round() as u32).max(1);
        self.scale_factor = scale_factor.max(0.5);
        if w == self.width && h == self.height {
            return;
        }
        // SAFETY: ensuring no GPU work references old targets before recreation.
        unsafe { (self.fns.device_wait_idle)(self.device) };

        let target_format = self.targets[0].format;
        for t in &self.targets {
            destroy_gpu_image(self.device, &self.fns, t);
        }
        destroy_gpu_image(self.device, &self.fns, &self.blur_ping);
        destroy_gpu_image(self.device, &self.fns, &self.blur_pong);

        if let (Ok(t0), Ok(t1), Ok(t2)) = (
            create_render_target(
                self.device,
                &self.fns,
                &self.mem_props,
                w,
                h,
                target_format,
                self.export_dmabuf,
            ),
            create_render_target(
                self.device,
                &self.fns,
                &self.mem_props,
                w,
                h,
                target_format,
                self.export_dmabuf,
            ),
            create_render_target(
                self.device,
                &self.fns,
                &self.mem_props,
                w,
                h,
                target_format,
                self.export_dmabuf,
            ),
        ) {
            self.targets = [t0, t1, t2];
            self.width = w;
            self.height = h;
        }

        let bw = (w / 2).max(1);
        let bh = (h / 2).max(1);
        if let (Ok(ping), Ok(pong)) = (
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
            ),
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
            ),
        ) {
            self.blur_ping = ping;
            self.blur_pong = pong;
            let _ = self.transition_initial_textures();
        }
        self.update_descriptors();
    }

    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> TextureId {
        let w = width.max(1);
        let h = height.max(1);
        let is_r8 = format == PixelFormat::R8;
        let vk_fmt = if is_r8 {
            VK_FORMAT_R8_UNORM
        } else {
            VK_FORMAT_R8G8B8A8_SRGB
        };
        let tid = id.unwrap_or(if is_r8 { TextureId(1) } else { TextureId(2) });

        if (pixels.len() as u64) > self.staging_buf.size
            && self.recreate_staging_buffer(pixels.len() as u64).is_err()
        {
            return tid;
        }

        // SAFETY: staging_buf is persistently mapped and large enough for `pixels`.
        unsafe {
            ptr::copy_nonoverlapping(pixels.as_ptr(), self.staging_buf.mapped, pixels.len());
        }

        let cur = if is_r8 {
            &self.r8_atlas_img
        } else {
            &self.rgba_atlas_img
        };
        if cur.width != w || cur.height != h {
            // SAFETY: waiting idle before recreating atlas texture.
            unsafe { (self.fns.device_wait_idle)(self.device) };
            destroy_gpu_image(self.device, &self.fns, cur);
            if let Ok(new_img) = create_gpu_image(
                self.device,
                &self.fns,
                &self.mem_props,
                w,
                h,
                vk_fmt,
                VK_IMAGE_TILING_OPTIMAL,
                VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
                false,
            ) {
                if is_r8 {
                    self.r8_atlas_img = new_img;
                } else {
                    self.rgba_atlas_img = new_img;
                }
                self.update_descriptors();
            }
        }

        let (img, old_layout) = if is_r8 {
            (self.r8_atlas_img.image, self.r8_atlas_img.layout)
        } else {
            (self.rgba_atlas_img.image, self.rgba_atlas_img.layout)
        };

        let _ = self.record_and_submit(|fns, cmd| {
            cmd_transition(
                fns,
                cmd,
                img,
                old_layout,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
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
            // SAFETY: valid buffer-to-image upload.
            unsafe {
                (fns.cmd_copy_buffer_to_image)(
                    cmd,
                    self.staging_buf.buffer,
                    img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &raw const copy,
                );
            }
            cmd_transition(
                fns,
                cmd,
                img,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
        });

        if is_r8 {
            self.r8_atlas_img.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        } else {
            self.rgba_atlas_img.layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        }
        tid
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        let start = Instant::now();
        let batches = self.encode_display_list(list);
        let total_instances = self.staged_instances.len() as u32;

        // Upload staged instances into persistent host-coherent SSBO.
        if !self.staged_instances.is_empty() {
            let bytes = self.staged_instances.len() * size_of::<GpuInstance>();
            // SAFETY: `instance_buf.mapped` is valid for MAX_INSTANCES * 128 bytes.
            unsafe {
                ptr::copy_nonoverlapping(
                    self.staged_instances.as_ptr().cast::<u8>(),
                    self.instance_buf.mapped,
                    bytes,
                );
            }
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

        let mut draw_calls = 0_u32;

        self.record_and_submit(|fns, cmd| {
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
        })?;

        self.targets[self.active_target].layout = VK_IMAGE_LAYOUT_GENERAL;

        Ok(FrameStats {
            draw_calls,
            instances: total_instances,
            cpu_time_us: start.elapsed().as_micros() as u64,
            gpu_time_us: 0,
        })
    }
}

impl Drop for VulkanRenderer {
    fn drop(&mut self) {
        // SAFETY: waiting device idle and tearing down all owned Vulkan handles in reverse order.
        unsafe {
            let _ = (self.fns.device_wait_idle)(self.device);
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
            (self.fns.destroy_fence)(self.device, self.fence, ptr::null());
            (self.fns.destroy_command_pool)(self.device, self.cmd_pool, ptr::null());
            (self.fns.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}

fn begin_dynamic_render(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    view: VkImageView,
    width: u32,
    height: u32,
    clear: Option<[f32; 4]>,
) {
    let att = VkRenderingAttachmentInfo {
        s_type: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
        p_next: ptr::null(),
        image_view: view,
        image_layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        resolve_mode: 0,
        resolve_image_view: 0,
        resolve_image_layout: 0,
        load_op: if clear.is_some() {
            VK_ATTACHMENT_LOAD_OP_CLEAR
        } else {
            VK_ATTACHMENT_LOAD_OP_LOAD
        },
        store_op: VK_ATTACHMENT_STORE_OP_STORE,
        clear_value: VkClearValue {
            color_f32: clear.unwrap_or([0.0; 4]),
        },
    };
    let info = VkRenderingInfo {
        s_type: VK_STRUCTURE_TYPE_RENDERING_INFO,
        p_next: ptr::null(),
        flags: 0,
        render_area: VkRect2D {
            offset: VkOffset2D { x: 0, y: 0 },
            extent: VkExtent2D { width, height },
        },
        layer_count: 1,
        view_mask: 0,
        color_attachment_count: 1,
        p_color_attachments: &raw const att,
        p_depth_attachment: ptr::null(),
        p_stencil_attachment: ptr::null(),
    };
    let viewport = VkViewport {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    };
    let scissor = VkRect2D {
        offset: VkOffset2D { x: 0, y: 0 },
        extent: VkExtent2D { width, height },
    };
    // SAFETY: valid Vulkan 1.3 dynamic rendering info & dynamic viewport/scissor.
    unsafe {
        (fns.cmd_begin_rendering)(cmd, &raw const info);
        (fns.cmd_set_viewport)(cmd, 0, 1, &raw const viewport);
        (fns.cmd_set_scissor)(cmd, 0, 1, &raw const scissor);
    }
}

fn cmd_transition(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    image: VkImage,
    old_layout: u32,
    new_layout: u32,
) {
    if old_layout == new_layout {
        return;
    }
    let (src_stage, src_access) = match old_layout {
        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL => (
            VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
            VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        ),
        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL => {
            (VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT)
        }
        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL => {
            (VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_READ_BIT)
        }
        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL => (
            VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
            VK_ACCESS_SHADER_READ_BIT,
        ),
        VK_IMAGE_LAYOUT_GENERAL => (
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            VK_ACCESS_MEMORY_READ_BIT,
        ),
        _ => (VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, 0),
    };
    let (dst_stage, dst_access) = match new_layout {
        VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL => (
            VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
            VK_ACCESS_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        ),
        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL => {
            (VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT)
        }
        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL => {
            (VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_READ_BIT)
        }
        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL => (
            VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
            VK_ACCESS_SHADER_READ_BIT,
        ),
        VK_IMAGE_LAYOUT_GENERAL => (
            VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
            VK_ACCESS_MEMORY_READ_BIT,
        ),
        _ => (VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0),
    };

    let barrier = VkImageMemoryBarrier {
        s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        p_next: ptr::null(),
        src_access_mask: src_access,
        dst_access_mask: dst_access,
        old_layout,
        new_layout,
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
    // SAFETY: valid single image memory barrier.
    unsafe {
        (fns.cmd_pipeline_barrier)(
            cmd,
            src_stage,
            dst_stage,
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

#[allow(clippy::too_many_arguments)]
fn create_graphics_pipeline(
    device: VkDevice,
    fns: &VkDeviceFns,
    set_layout: VkDescriptorSetLayout,
    push_size: u32,
    push_stages: u32,
    vert_spv: &[u8],
    frag_spv: &[u8],
    color_format: u32,
    enable_premul_blend: bool,
) -> io::Result<(VkPipelineLayout, VkPipeline)> {
    let vert_words = spv_bytes_to_words(vert_spv);
    let frag_words = spv_bytes_to_words(frag_spv);

    let v_ci = VkShaderModuleCreateInfo {
        s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        code_size: vert_words.len() * 4,
        p_code: vert_words.as_ptr(),
    };
    let f_ci = VkShaderModuleCreateInfo {
        s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        code_size: frag_words.len() * 4,
        p_code: frag_words.as_ptr(),
    };
    let mut v_mod = 0;
    let mut f_mod = 0;
    // SAFETY: valid SPIR-V shader modules compiled by glslc.
    check("vkCreateShaderModule(vert)", unsafe {
        (fns.create_shader_module)(device, &raw const v_ci, ptr::null(), &raw mut v_mod)
    })?;
    if let Err(err) = check("vkCreateShaderModule(frag)", unsafe {
        (fns.create_shader_module)(device, &raw const f_ci, ptr::null(), &raw mut f_mod)
    }) {
        // SAFETY: cleaning up vertex module on error.
        unsafe { (fns.destroy_shader_module)(device, v_mod, ptr::null()) };
        return Err(err);
    }

    let push_range = VkPushConstantRange {
        stage_flags: push_stages,
        offset: 0,
        size: push_size,
    };
    let pl_ci = VkPipelineLayoutCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        set_layout_count: 1,
        p_set_layouts: &raw const set_layout,
        push_constant_range_count: 1,
        p_push_constant_ranges: &raw const push_range,
    };
    let mut layout = 0;
    // SAFETY: creating pipeline layout.
    let res = check("vkCreatePipelineLayout", unsafe {
        (fns.create_pipeline_layout)(device, &raw const pl_ci, ptr::null(), &raw mut layout)
    });
    if let Err(err) = res {
        // SAFETY: destroying temporary shader modules.
        unsafe {
            (fns.destroy_shader_module)(device, v_mod, ptr::null());
            (fns.destroy_shader_module)(device, f_mod, ptr::null());
        }
        return Err(err);
    }

    let stages = [
        VkPipelineShaderStageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage: VK_SHADER_STAGE_VERTEX_BIT,
            module: v_mod,
            p_name: c"main".as_ptr(),
            p_specialization_info: ptr::null(),
        },
        VkPipelineShaderStageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage: VK_SHADER_STAGE_FRAGMENT_BIT,
            module: f_mod,
            p_name: c"main".as_ptr(),
            p_specialization_info: ptr::null(),
        },
    ];
    let vi = VkPipelineVertexInputStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        vertex_binding_description_count: 0,
        p_vertex_binding_descriptions: ptr::null(),
        vertex_attribute_description_count: 0,
        p_vertex_attribute_descriptions: ptr::null(),
    };
    let ia = VkPipelineInputAssemblyStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
        primitive_restart_enable: VK_FALSE,
    };
    let vp = VkPipelineViewportStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        viewport_count: 1,
        p_viewports: ptr::null(),
        scissor_count: 1,
        p_scissors: ptr::null(),
    };
    let rast = VkPipelineRasterizationStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        depth_clamp_enable: VK_FALSE,
        rasterizer_discard_enable: VK_FALSE,
        polygon_mode: VK_POLYGON_MODE_FILL,
        cull_mode: VK_CULL_MODE_NONE,
        front_face: VK_FRONT_FACE_CLOCKWISE,
        depth_bias_enable: VK_FALSE,
        depth_bias_constant_factor: 0.0,
        depth_bias_clamp: 0.0,
        depth_bias_slope_factor: 0.0,
        line_width: 1.0,
    };
    let ms = VkPipelineMultisampleStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
        sample_shading_enable: VK_FALSE,
        min_sample_shading: 1.0,
        p_sample_mask: ptr::null(),
        alpha_to_coverage_enable: VK_FALSE,
        alpha_to_one_enable: VK_FALSE,
    };
    let blend_att = VkPipelineColorBlendAttachmentState {
        blend_enable: u32::from(enable_premul_blend),
        src_color_blend_factor: VK_BLEND_FACTOR_ONE,
        dst_color_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
        color_blend_op: VK_BLEND_OP_ADD,
        src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
        dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
        alpha_blend_op: VK_BLEND_OP_ADD,
        color_write_mask: VK_COLOR_COMPONENT_ALL,
    };
    let blend = VkPipelineColorBlendStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        logic_op_enable: VK_FALSE,
        logic_op: 0,
        attachment_count: 1,
        p_attachments: &raw const blend_att,
        blend_constants: [0.0; 4],
    };
    let dyn_states = [VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
    let dyn_ci = VkPipelineDynamicStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        dynamic_state_count: dyn_states.len() as u32,
        p_dynamic_states: dyn_states.as_ptr(),
    };
    let rendering_ci = VkPipelineRenderingCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
        p_next: ptr::null(),
        view_mask: 0,
        color_attachment_count: 1,
        p_color_attachment_formats: &raw const color_format,
        depth_attachment_format: 0,
        stencil_attachment_format: 0,
    };
    let gp_ci = VkGraphicsPipelineCreateInfo {
        s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        p_next: (&raw const rendering_ci).cast(),
        flags: 0,
        stage_count: 2,
        p_stages: stages.as_ptr(),
        p_vertex_input_state: &raw const vi,
        p_input_assembly_state: &raw const ia,
        p_tessellation_state: ptr::null(),
        p_viewport_state: &raw const vp,
        p_rasterization_state: &raw const rast,
        p_multisample_state: &raw const ms,
        p_depth_stencil_state: ptr::null(),
        p_color_blend_state: &raw const blend,
        p_dynamic_state: &raw const dyn_ci,
        layout,
        render_pass: 0,
        subpass: 0,
        base_pipeline_handle: 0,
        base_pipeline_index: -1,
    };

    let mut pipeline = 0;
    // SAFETY: creating graphics pipeline with Vulkan 1.3 dynamic rendering.
    let p_res = check("vkCreateGraphicsPipelines", unsafe {
        (fns.create_graphics_pipelines)(
            device,
            0,
            1,
            &raw const gp_ci,
            ptr::null(),
            &raw mut pipeline,
        )
    });

    // Shader modules are no longer needed after pipeline compilation.
    // SAFETY: destroying temporary shader modules.
    unsafe {
        (fns.destroy_shader_module)(device, v_mod, ptr::null());
        (fns.destroy_shader_module)(device, f_mod, ptr::null());
    }
    p_res?;
    Ok((layout, pipeline))
}

fn create_host_buffer(
    device: VkDevice,
    fns: &VkDeviceFns,
    mem_props: &VkPhysicalDeviceMemoryProperties,
    size: u64,
    usage: u32,
) -> io::Result<GpuBuffer> {
    let ci = VkBufferCreateInfo {
        s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        size,
        usage,
        sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
        queue_family_index_count: 0,
        p_queue_family_indices: ptr::null(),
    };
    let mut buffer = 0;
    // SAFETY: creating host-visible buffer.
    check("vkCreateBuffer", unsafe {
        (fns.create_buffer)(device, &raw const ci, ptr::null(), &raw mut buffer)
    })?;

    let mut req = VkMemoryRequirements::default();
    // SAFETY: querying buffer memory requirements.
    unsafe { (fns.get_buffer_memory_requirements)(device, buffer, &raw mut req) };

    let mem_type = find_memory_type(
        mem_props,
        req.memory_type_bits,
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
    )
    .ok_or_else(|| io::Error::other("no host-coherent Vulkan memory type"))?;

    let ai = VkMemoryAllocateInfo {
        s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        p_next: ptr::null(),
        allocation_size: req.size,
        memory_type_index: mem_type,
    };
    let mut memory = 0;
    // SAFETY: allocating host-coherent memory.
    check("vkAllocateMemory(buffer)", unsafe {
        (fns.allocate_memory)(device, &raw const ai, ptr::null(), &raw mut memory)
    })?;
    // SAFETY: binding memory to buffer.
    check("vkBindBufferMemory", unsafe {
        (fns.bind_buffer_memory)(device, buffer, memory, 0)
    })?;

    let mut mapped: *mut std::ffi::c_void = ptr::null_mut();
    // SAFETY: persistently mapping host-coherent memory.
    check("vkMapMemory", unsafe {
        (fns.map_memory)(device, memory, 0, size, 0, &raw mut mapped)
    })?;

    Ok(GpuBuffer {
        buffer,
        memory,
        size,
        mapped: mapped.cast::<u8>(),
    })
}

fn destroy_gpu_buffer(device: VkDevice, fns: &VkDeviceFns, buf: &GpuBuffer) {
    // SAFETY: destroying owned Vulkan buffer and freeing mapped memory.
    unsafe {
        (fns.unmap_memory)(device, buf.memory);
        (fns.destroy_buffer)(device, buf.buffer, ptr::null());
        (fns.free_memory)(device, buf.memory, ptr::null());
    }
}

fn create_render_target(
    device: VkDevice,
    fns: &VkDeviceFns,
    mem_props: &VkPhysicalDeviceMemoryProperties,
    width: u32,
    height: u32,
    format: u32,
    export_dmabuf: bool,
) -> io::Result<GpuImage> {
    let tiling = if export_dmabuf {
        VK_IMAGE_TILING_LINEAR
    } else {
        VK_IMAGE_TILING_OPTIMAL
    };
    create_gpu_image(
        device,
        fns,
        mem_props,
        width,
        height,
        format,
        tiling,
        VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT
            | VK_IMAGE_USAGE_SAMPLED_BIT
            | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
        export_dmabuf,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_image(
    device: VkDevice,
    fns: &VkDeviceFns,
    mem_props: &VkPhysicalDeviceMemoryProperties,
    width: u32,
    height: u32,
    format: u32,
    tiling: u32,
    usage: u32,
    export_dmabuf: bool,
) -> io::Result<GpuImage> {
    let ext_img = VkExternalMemoryImageCreateInfo {
        s_type: VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
        p_next: ptr::null(),
        handle_types: VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    let img_ci = VkImageCreateInfo {
        s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        p_next: if export_dmabuf {
            (&raw const ext_img).cast()
        } else {
            ptr::null()
        },
        flags: 0,
        image_type: VK_IMAGE_TYPE_2D,
        format,
        extent: VkExtent3D {
            width: width.max(1),
            height: height.max(1),
            depth: 1,
        },
        mip_levels: 1,
        array_layers: 1,
        samples: VK_SAMPLE_COUNT_1_BIT,
        tiling,
        usage,
        sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
        queue_family_index_count: 0,
        p_queue_family_indices: ptr::null(),
        initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
    };
    let mut image = 0;
    // SAFETY: creating 2D Vulkan image.
    check("vkCreateImage", unsafe {
        (fns.create_image)(device, &raw const img_ci, ptr::null(), &raw mut image)
    })?;

    let mut req = VkMemoryRequirements::default();
    // SAFETY: querying image memory requirements.
    unsafe { (fns.get_image_memory_requirements)(device, image, &raw mut req) };

    let mem_type = find_memory_type(
        mem_props,
        req.memory_type_bits,
        VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
    )
    .or_else(|| find_memory_type(mem_props, req.memory_type_bits, 0))
    .ok_or_else(|| io::Error::other("no compatible Vulkan image memory type"))?;

    let dedicated = VkMemoryDedicatedAllocateInfo {
        s_type: VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        p_next: ptr::null(),
        image,
        buffer: 0,
    };
    let export_info = VkExportMemoryAllocateInfo {
        s_type: VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
        p_next: (&raw const dedicated).cast(),
        handle_types: VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    let ai = VkMemoryAllocateInfo {
        s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        p_next: if export_dmabuf {
            (&raw const export_info).cast()
        } else {
            ptr::null()
        },
        allocation_size: req.size,
        memory_type_index: mem_type,
    };
    let mut memory = 0;
    // SAFETY: allocating device memory for image.
    check("vkAllocateMemory(image)", unsafe {
        (fns.allocate_memory)(device, &raw const ai, ptr::null(), &raw mut memory)
    })?;
    // SAFETY: binding image memory.
    check("vkBindImageMemory", unsafe {
        (fns.bind_image_memory)(device, image, memory, 0)
    })?;

    let view_ci = VkImageViewCreateInfo {
        s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        image,
        view_type: VK_IMAGE_VIEW_TYPE_2D,
        format,
        components: VkComponentMapping::default(),
        subresource_range: VkImageSubresourceRange {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
    };
    let mut view = 0;
    // SAFETY: creating 2D image view.
    check("vkCreateImageView", unsafe {
        (fns.create_image_view)(device, &raw const view_ci, ptr::null(), &raw mut view)
    })?;

    let (stride, offset, dmabuf_fd) = if export_dmabuf {
        let sub = VkImageSubresource {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            mip_level: 0,
            array_layer: 0,
        };
        let mut sub_layout = VkSubresourceLayout::default();
        // SAFETY: querying linear subresource pitch & offset for DMA-BUF handoff.
        unsafe {
            (fns.get_image_subresource_layout)(device, image, &raw const sub, &raw mut sub_layout);
        }

        let fd_fn = fns
            .get_memory_fd_khr
            .ok_or_else(|| io::Error::other("vkGetMemoryFdKHR missing"))?;
        let get_fd = VkMemoryGetFdInfoKHR {
            s_type: VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
            p_next: ptr::null(),
            memory,
            handle_type: VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        };
        let mut raw_fd = -1_i32;
        // SAFETY: exporting dedicated image memory as a DMA-BUF file descriptor.
        check("vkGetMemoryFdKHR", unsafe {
            fd_fn(device, &raw const get_fd, &raw mut raw_fd)
        })?;
        // SAFETY: raw_fd is newly exported and uniquely owned.
        let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        (
            sub_layout.row_pitch as u32,
            sub_layout.offset as u32,
            Some(owned),
        )
    } else {
        (width * 4, 0, None)
    };

    Ok(GpuImage {
        image,
        memory,
        view,
        width: width.max(1),
        height: height.max(1),
        format,
        layout: VK_IMAGE_LAYOUT_UNDEFINED,
        stride,
        offset,
        dmabuf_fd,
    })
}

fn destroy_gpu_image(device: VkDevice, fns: &VkDeviceFns, img: &GpuImage) {
    // SAFETY: destroying owned Vulkan image, view, and memory.
    unsafe {
        (fns.destroy_image_view)(device, img.view, ptr::null());
        (fns.destroy_image)(device, img.image, ptr::null());
        (fns.free_memory)(device, img.memory, ptr::null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackdropBlur, BoxShadow, Quad};
    use iney_math::{Color, Point};

    #[test]
    fn live_vulkan_1_3_gpu_renders_sdf_gradient_shadow_and_blur() {
        let Ok(mut vk) = VulkanRenderer::new(160, 120, 1.0, false) else {
            return; // skip cleanly on headless CI without GPU
        };
        let mut list = DisplayList::default();
        list.clear(Color::from_hex(0x0010_141E));
        list.push(RenderCmd::Shadow(BoxShadow {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            color: Color::BLACK.with_alpha(0.6),
            blur_radius: 12.0,
            spread: 0.0,
            offset: Point::new(0.0, 4.0),
        }));
        list.push(RenderCmd::Quad(Quad {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            fill: Brush::LinearGradient {
                start: Point::new(24.0, 24.0),
                end: Point::new(136.0, 96.0),
                color_start: Color::oklch(0.65, 0.18, 250.0),
                color_end: Color::oklch(0.70, 0.17, 175.0),
            },
            border_color: Color::WHITE.with_alpha(0.3),
            border_width: 0.0,
        }));
        list.push(RenderCmd::BackdropBlur(BackdropBlur {
            bounds: Rect::new(40.0, 40.0, 80.0, 40.0),
            corners: Corners::all(10.0),
            radius: 6.0,
            tint: Color::WHITE.with_alpha(0.15),
        }));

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

    #[test]
    fn live_vulkan_dmabuf_export_produces_valid_fd_and_stride() {
        let Ok(mut vk) = VulkanRenderer::new(128, 128, 1.0, true) else {
            return;
        };
        if !vk.supports_dmabuf_export() {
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
}
