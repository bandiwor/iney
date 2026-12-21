#version 460

// Per-instance payload in std430 storage buffer (128 bytes = 8 x vec4).
struct GpuInstance {
    vec4 bounds;        // xy = origin (px), zw = size (px)
    vec4 corners;       // tl, tr, br, bl (px)
    vec4 clip_rect;     // xy = origin (px), zw = size (px)
    vec4 clip_corners;  // tl, tr, br, bl (px)
    vec4 color0;        // linear RGBA (fill start / tint / shadow color)
    vec4 color1;        // linear RGBA (fill end / border color)
    vec4 uv_rect;       // xy = uv origin, zw = uv size (or gradient start/end in local space)
    vec4 params;        // x = kind (0=quad,1=grad,2=shadow,3=glyph_r8,4=rgba_tex,5=blur_sample)
                        // y = border_width or blur_radius
                        // z = opacity
                        // w = extra (spread or texture_slot)
};

layout(std430, set = 0, binding = 0) readonly buffer InstanceBuffer {
    GpuInstance instances[];
};

layout(push_constant) uniform PushConstants {
    vec2 viewport_size;
    float scale_factor;
    float _pad;
} pc;

layout(location = 0) flat out uint v_instance_id;
layout(location = 1) out vec2 v_pixel_pos;

const vec2 QUAD_VERTS[6] = vec2[6](
    vec2(0.0, 0.0),
    vec2(1.0, 0.0),
    vec2(0.0, 1.0),
    vec2(1.0, 0.0),
    vec2(1.0, 1.0),
    vec2(0.0, 1.0)
);

void main() {
    GpuInstance inst = instances[gl_InstanceIndex];
    vec2 uv = QUAD_VERTS[gl_VertexIndex];

    // Expand quad tightly by primitive kind:
    // - kind 2 (shadow): full Gaussian blur + spread fringe
    // - kind 3 (pixel-snapped R8 glyph): 0px pad (exact texel coverage, zero wasted fringe fragments)
    // - other SDF quads: 1px pad (strictly covers 0.5px AA fringe + 0.5px pixel-center offset)
    float k = inst.params.x;
    float pad = (k > 1.5 && k < 2.5)
        ? (inst.params.y * 2.5 + abs(inst.params.w) + 2.0)
        : ((k > 2.5 && k < 3.5) ? 0.0 : 1.0);

    vec2 origin = inst.bounds.xy - vec2(pad);
    vec2 size = inst.bounds.zw + vec2(pad * 2.0);
    vec2 px = origin + uv * size;

    vec2 ndc = (px / max(pc.viewport_size, vec2(1.0))) * 2.0 - 1.0;
    gl_Position = vec4(ndc, 0.0, 1.0);

    v_instance_id = uint(gl_InstanceIndex);
    v_pixel_pos = px;
}
