//! Vulkan 1.3+ instance, physical/logical device, descriptor, sampler, and pipeline initialization.

use std::ffi::{CStr, c_char};
use std::io;
use std::ptr;

use super::pipeline::create_graphics_pipeline;
use super::resources::{create_gpu_image, create_host_buffer, create_render_target};
use super::sys::*;
#[cfg(target_os = "windows")]
use super::win32_swapchain::Win32SurfaceFns;
use super::{
    BLUR_FRAG_SPV, BLUR_VERT_SPV, BlurPushConstants, FnCreateDevice, FnDestroyInstance,
    FnEnumDevExt, FnEnumPhys, FnMemProps, FnPhysProps, FnQueueProps, GpuInstance,
    INITIAL_INSTANCES, SDF_FRAG_SPV, SDF_VERT_SPV, SdfPushConstants, VulkanRenderer, check,
};

impl VulkanRenderer {
    /// Set `export_dmabuf = true` for zero-copy Wayland presentation (`zwp_linux_dmabuf_v1`),
    /// or `false` for optimal-tiling offscreen rendering / readback.
    pub fn new(
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
        export_dmabuf: bool,
    ) -> io::Result<Self> {
        Self::init(
            physical_width,
            physical_height,
            scale_factor,
            export_dmabuf,
            false,
            false,
        )
    }

    /// Creates a low-VRAM windowed renderer starting with a single render target, compact SSBO/staging
    /// buffers, and `1×1` blur placeholders. Additional swapchain slots are allocated on demand via
    /// [`Self::prepare_target`] only when the compositor still holds existing buffers.
    pub fn new_for_window(
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
        export_dmabuf: bool,
    ) -> io::Result<Self> {
        Self::init(
            physical_width,
            physical_height,
            scale_factor,
            export_dmabuf,
            true,
            false,
        )
    }

    /// Creates a low-VRAM Windows Vulkan host with `VK_KHR_surface` + `VK_KHR_win32_surface` +
    /// `VK_KHR_swapchain` enabled so one or more Win32 windows can present directly on GPU.
    #[cfg(target_os = "windows")]
    pub fn new_for_win32_window(
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
    ) -> io::Result<Self> {
        Self::init(
            physical_width,
            physical_height,
            scale_factor,
            false,
            true,
            true,
        )
    }

    fn init(
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
        export_dmabuf: bool,
        on_demand: bool,
        enable_win32_surface: bool,
    ) -> io::Result<Self> {
        let lib = VkLib::load().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                if cfg!(target_os = "windows") {
                    "vulkan-1.dll not available"
                } else {
                    "libvulkan.so.1 not available"
                },
            )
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
        let mut inst_exts: Vec<*const c_char> = Vec::new();
        if enable_win32_surface {
            inst_exts.push(c"VK_KHR_surface".as_ptr());
            inst_exts.push(c"VK_KHR_win32_surface".as_ptr());
        }
        let inst_ci = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &raw const app_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: inst_exts.len() as u32,
            pp_enabled_extension_names: if inst_exts.is_empty() {
                ptr::null()
            } else {
                inst_exts.as_ptr()
            },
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
            phys_props_fn,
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
                lib.inst_sym::<FnPhysProps>(instance, c"vkGetPhysicalDeviceProperties")
                    .ok_or_else(|| io::Error::other("missing vkGetPhysicalDeviceProperties"))?,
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

        let mut chosen: Option<(VkPhysicalDevice, u32, u32, u8)> = None;
        for &phys in &phys_devs {
            let mut qcount = 0_u32;
            // SAFETY: querying queue family count.
            unsafe { queue_props(phys, &raw mut qcount, ptr::null_mut()) };
            let mut qprops = vec![VkQueueFamilyProperties::default(); qcount as usize];
            // SAFETY: populating queue family properties.
            unsafe { queue_props(phys, &raw mut qcount, qprops.as_mut_ptr()) };
            if let Some((idx, q)) = qprops
                .iter()
                .enumerate()
                .find(|(_, q)| (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0)
            {
                let mut props = VkPhysicalDeviceProperties::default();
                // SAFETY: querying physical device type to rank hardware GPUs ahead of software CPU.
                unsafe { phys_props_fn(phys, &raw mut props) };
                let rank = match props.device_type {
                    VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => 4,
                    VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => 3,
                    VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => 2,
                    VK_PHYSICAL_DEVICE_TYPE_CPU => 1,
                    _ => 0,
                };
                if chosen.is_none_or(|(_, _, _, best)| rank > best) {
                    chosen = Some((phys, idx as u32, q.timestamp_valid_bits, rank));
                }
            }
        }
        let Some((phys, graphics_family, timestamp_valid_bits, _)) = chosen else {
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

        let mut phys_props = VkPhysicalDeviceProperties::default();
        // SAFETY: querying limits (including `timestamp_period`) of chosen physical device.
        unsafe { phys_props_fn(phys, &raw mut phys_props) };
        let timestamp_period_ns = f64::from(phys_props.limits.timestamp_period);
        let timestamp_valid_mask = if timestamp_valid_bits == 0 {
            0
        } else if timestamp_valid_bits >= 64 {
            u64::MAX
        } else {
            (1_u64 << timestamp_valid_bits) - 1
        };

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
        #[cfg(target_os = "linux")]
        let dmabuf_export_supported =
            has_ext(c"VK_KHR_external_memory_fd") && has_ext(c"VK_EXT_external_memory_dma_buf");
        #[cfg(not(target_os = "linux"))]
        let dmabuf_export_supported = false;

        let swapchain_supported = enable_win32_surface && has_ext(c"VK_KHR_swapchain");

        let mut enabled_exts: Vec<*const c_char> = Vec::new();
        if dmabuf_export_supported {
            enabled_exts.push(c"VK_KHR_external_memory_fd".as_ptr());
            enabled_exts.push(c"VK_EXT_external_memory_dma_buf".as_ptr());
        }
        if swapchain_supported {
            enabled_exts.push(c"VK_KHR_swapchain".as_ptr());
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

        // Hardware GPU timestamp query pool (2 queries: frame start & frame end).
        let timestamp_pool = if timestamp_valid_mask != 0
            && timestamp_period_ns > 0.0
            && timestamp_period_ns.is_finite()
        {
            let qp_ci = VkQueryPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                query_type: VK_QUERY_TYPE_TIMESTAMP,
                query_count: 2,
                pipeline_statistics: 0,
            };
            let mut pool = 0;
            // SAFETY: creating 2-slot timestamp query pool on valid device.
            let res = unsafe {
                (fns.create_query_pool)(device, &raw const qp_ci, ptr::null(), &raw mut pool)
            };
            if res == VK_SUCCESS {
                std::num::NonZeroU64::new(pool)
            } else {
                None
            }
        } else {
            None
        };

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

        let target_format =
            if on_demand || (export_dmabuf && dmabuf_export_supported) || swapchain_supported {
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

        // Growable host-coherent instance SSBO and CPU-cached staging buffer
        // (start compact in `on_demand` window mode to minimize idle GTT/VRAM).
        let initial_instances = if on_demand { 64 } else { INITIAL_INSTANCES };
        let instance_buf = create_host_buffer(
            device,
            &fns,
            &mem_props,
            (initial_instances * size_of::<GpuInstance>()) as u64,
            VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            false,
        )?;
        let staging_buf = create_host_buffer(
            device,
            &fns,
            &mem_props,
            if on_demand { 4096 } else { 512 * 1024 },
            VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            true,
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

        let target_count = if on_demand { 1 } else { 3 };
        let mut targets = Vec::with_capacity(3);
        for _ in 0..target_count {
            targets.push(create_render_target(
                device,
                &fns,
                &mem_props,
                w,
                h,
                target_format,
                use_dmabuf,
            )?);
        }
        // Keep 1x1 sampled placeholders until a display list first requests `BackdropBlur`.
        let blur_w = 1;
        let blur_h = 1;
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

        #[cfg(target_os = "windows")]
        let win32_surface_fns = if swapchain_supported {
            // SAFETY: `instance` was created with `VK_KHR_surface` + `VK_KHR_win32_surface`.
            unsafe { Win32SurfaceFns::load(&lib, instance) }
        } else {
            None
        };

        let mut renderer = Self {
            _lib: lib,
            instance,
            destroy_instance,
            #[cfg(target_os = "windows")]
            phys_device: phys,
            #[cfg(target_os = "windows")]
            graphics_family,
            device,
            fns,
            queue,
            mem_props,
            dmabuf_export_supported,
            cmd_pool,
            cmd_buf,
            fence,
            timestamp_pool,
            timestamp_period_ns,
            timestamp_valid_mask,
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
            sdf_desc_dirty: true,
            blur_up_desc_dirty: true,
            blur_bound_target_view: 0,
            instance_buf,
            staging_buf,
            r8_atlas_img,
            rgba_atlas_img,
            targets,
            active_window_key: 0,
            extra_window_targets: std::collections::HashMap::new(),
            #[cfg(target_os = "windows")]
            win32_surface_fns,
            #[cfg(target_os = "windows")]
            win32_swapchains: std::collections::HashMap::new(),
            on_demand,
            active_target: 0,
            export_dmabuf: use_dmabuf,
            blur_ping: blur_down_img,
            blur_pong: blur_up_img,
            width: w,
            height: h,
            scale_factor: scale_factor.max(0.5),
            staged_instances: Vec::with_capacity(if on_demand { 64 } else { 512 }),
            clip_stack: Vec::with_capacity(16),
            transform_stack: Vec::with_capacity(16),
            opacity_stack: Vec::with_capacity(16),
            batches: Vec::with_capacity(8),
            blur_group_rects: Vec::with_capacity(8),
            staged_uploads_scratch: Vec::with_capacity(8),
            pending_uploads: Vec::new(),
            pending_upload_data: Vec::new(),
            #[cfg(test)]
            fail_next_atlas_alloc: false,
        };

        renderer.transition_initial_textures()?;
        renderer.sync_sdf_descriptors();
        Ok(renderer)
    }
}
