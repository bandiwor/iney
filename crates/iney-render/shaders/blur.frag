#version 460

layout(set = 0, binding = 0) uniform sampler2D u_src;

layout(push_constant) uniform BlurPush {
    vec2 texel_size;
    float radius;
    int pass_mode; // 0 = downsample Kawase, 1 = upsample Kawase
} pc;

layout(location = 0) in vec2 v_uv;
layout(location = 0) out vec4 out_color;

void main() {
    vec2 d = pc.texel_size * max(pc.radius, 0.5);
    if (pc.pass_mode == 0) {
        vec4 sum = texture(u_src, v_uv) * 4.0;
        sum += texture(u_src, v_uv - d);
        sum += texture(u_src, v_uv + d);
        sum += texture(u_src, v_uv + vec2(d.x, -d.y));
        sum += texture(u_src, v_uv + vec2(-d.x, d.y));
        out_color = sum / 8.0;
    } else {
        vec4 sum = texture(u_src, v_uv + vec2(-d.x * 2.0, 0.0));
        sum += texture(u_src, v_uv + vec2(-d.x, d.y)) * 2.0;
        sum += texture(u_src, v_uv + vec2(0.0, d.y * 2.0));
        sum += texture(u_src, v_uv + vec2(d.x, d.y)) * 2.0;
        sum += texture(u_src, v_uv + vec2(d.x * 2.0, 0.0));
        sum += texture(u_src, v_uv + vec2(d.x, -d.y)) * 2.0;
        sum += texture(u_src, v_uv + vec2(0.0, -d.y * 2.0));
        sum += texture(u_src, v_uv + vec2(-d.x, -d.y)) * 2.0;
        out_color = sum / 12.0;
    }
}
