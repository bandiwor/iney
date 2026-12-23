//! Vulkan buffer/image allocation, DMA-BUF export, dynamic rendering pass & layout barriers.

use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{FromRawFd, OwnedFd};
use std::ptr;

use super::sys::*;
use super::{GpuBuffer, GpuImage, check, find_memory_type};

pub(super) fn begin_dynamic_render(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    view: VkImageView,
    width: u32,
    height: u32,
    clear: Option<[f32; 4]>,
) {
    let load_op = if clear.is_some() {
        VK_ATTACHMENT_LOAD_OP_CLEAR
    } else {
        VK_ATTACHMENT_LOAD_OP_LOAD
    };
    begin_dynamic_render_op(
        fns,
        cmd,
        view,
        width,
        height,
        load_op,
        clear.unwrap_or([0.0; 4]),
    );
}

pub(super) fn begin_dynamic_render_dont_care(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    view: VkImageView,
    width: u32,
    height: u32,
) {
    begin_dynamic_render_op(
        fns,
        cmd,
        view,
        width,
        height,
        VK_ATTACHMENT_LOAD_OP_DONT_CARE,
        [0.0; 4],
    );
}

fn begin_dynamic_render_op(
    fns: &VkDeviceFns,
    cmd: VkCommandBuffer,
    view: VkImageView,
    width: u32,
    height: u32,
    load_op: u32,
    clear_color: [f32; 4],
) {
    let att = VkRenderingAttachmentInfo {
        s_type: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
        p_next: ptr::null(),
        image_view: view,
        image_layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        resolve_mode: 0,
        resolve_image_view: 0,
        resolve_image_layout: 0,
        load_op,
        store_op: VK_ATTACHMENT_STORE_OP_STORE,
        clear_value: VkClearValue {
            color_f32: clear_color,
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

pub(super) fn cmd_transition(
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
        VK_IMAGE_LAYOUT_GENERAL | VK_IMAGE_LAYOUT_PRESENT_SRC_KHR => (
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
        VK_IMAGE_LAYOUT_GENERAL | VK_IMAGE_LAYOUT_PRESENT_SRC_KHR => (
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

pub(super) fn create_host_buffer(
    device: VkDevice,
    fns: &VkDeviceFns,
    mem_props: &VkPhysicalDeviceMemoryProperties,
    size: u64,
    usage: u32,
    prefer_cached: bool,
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

    let (mem_type, coherent) = if prefer_cached {
        // Prefer CPU-cached coherent system RAM for fast GPU->CPU readback (avoids uncached WC reads).
        if let Some(idx) = find_memory_type(
            mem_props,
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
                | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT
                | VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
        ) {
            (idx, true)
        } else if let Some(idx) = find_memory_type(
            mem_props,
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
        ) {
            (idx, false)
        } else if let Some(idx) = find_memory_type(
            mem_props,
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        ) {
            (idx, true)
        } else {
            return Err(io::Error::other("no host-visible Vulkan memory type"));
        }
    } else {
        let idx = find_memory_type(
            mem_props,
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        )
        .ok_or_else(|| io::Error::other("no host-coherent Vulkan memory type"))?;
        (idx, true)
    };

    let ai = VkMemoryAllocateInfo {
        s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        p_next: ptr::null(),
        allocation_size: req.size,
        memory_type_index: mem_type,
    };
    let mut memory = 0;
    // SAFETY: allocating host-visible memory.
    check("vkAllocateMemory(buffer)", unsafe {
        (fns.allocate_memory)(device, &raw const ai, ptr::null(), &raw mut memory)
    })?;
    // SAFETY: binding memory to buffer.
    check("vkBindBufferMemory", unsafe {
        (fns.bind_buffer_memory)(device, buffer, memory, 0)
    })?;

    let mut mapped: *mut std::ffi::c_void = ptr::null_mut();
    // SAFETY: persistently mapping host-visible memory.
    check("vkMapMemory", unsafe {
        (fns.map_memory)(device, memory, 0, size, 0, &raw mut mapped)
    })?;

    Ok(GpuBuffer {
        buffer,
        memory,
        size,
        mapped: mapped.cast::<u8>(),
        coherent,
    })
}

pub(super) fn destroy_gpu_buffer(device: VkDevice, fns: &VkDeviceFns, buf: &GpuBuffer) {
    // SAFETY: destroying owned Vulkan buffer and freeing mapped memory.
    unsafe {
        (fns.unmap_memory)(device, buf.memory);
        (fns.destroy_buffer)(device, buf.buffer, ptr::null());
        (fns.free_memory)(device, buf.memory, ptr::null());
    }
}

pub(super) fn create_render_target(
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
pub(super) fn create_gpu_image(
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

    #[cfg(target_os = "linux")]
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
    #[cfg(not(target_os = "linux"))]
    let (stride, offset) = {
        let _ = export_dmabuf;
        (width * 4, 0)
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
        #[cfg(target_os = "linux")]
        dmabuf_fd,
    })
}

pub(super) fn destroy_gpu_image(device: VkDevice, fns: &VkDeviceFns, img: &GpuImage) {
    // SAFETY: destroying owned Vulkan image, view, and memory.
    unsafe {
        (fns.destroy_image_view)(device, img.view, ptr::null());
        (fns.destroy_image)(device, img.image, ptr::null());
        (fns.free_memory)(device, img.memory, ptr::null());
    }
}
