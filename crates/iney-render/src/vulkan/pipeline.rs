//! Vulkan 1.3+ dynamic-rendering graphics pipeline creation (SDF uber-shader & Dual-Kawase blur).

use std::io;
use std::ptr;

use super::sys::*;
use super::{check, spv_bytes_to_words};

#[allow(clippy::too_many_arguments)]
pub(super) fn create_graphics_pipeline(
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
