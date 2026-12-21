#version 460

struct GpuInstance {
    vec4 bounds;
    vec4 corners;
    vec4 clip_rect;
    vec4 clip_corners;
    vec4 color0;
    vec4 color1;
    vec4 uv_rect;
    vec4 params;
};

layout(std430, set = 0, binding = 0) readonly buffer InstanceBuffer {
    GpuInstance instances[];
};

layout(set = 0, binding = 1) uniform sampler2D u_r8_atlas;
layout(set = 0, binding = 2) uniform sampler2D u_rgba_atlas;
layout(set = 0, binding = 3) uniform sampler2D u_blur_tex;

layout(location = 0) flat in uint v_instance_id;
layout(location = 1) in vec2 v_pixel_pos;

layout(location = 0) out vec4 out_color;

// Rounded rectangle signed distance function (Inigo Quilez), per-corner radii (tl, tr, br, bl).
float sd_rounded_box(vec2 p, vec2 half_size, vec4 r) {
    vec2 rad = (p.x > 0.0) ? vec2(r.y, r.z) : vec2(r.x, r.w);
    float radius = (p.y > 0.0) ? rad.y : rad.x;
    vec2 q = abs(p) - half_size + vec2(radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - radius;
}

// Fast OKLab conversions for perceptually smooth gradient interpolation in shader.
vec3 linear_srgb_to_oklab(vec3 c) {
    float l = pow(max(0.0, 0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b), 1.0 / 3.0);
    float m = pow(max(0.0, 0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b), 1.0 / 3.0);
    float s = pow(max(0.0, 0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b), 1.0 / 3.0);
    return vec3(
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s
    );
}

vec3 oklab_to_linear_srgb(vec3 lab) {
    float l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    float m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    float s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    float l = l_ * l_ * l_;
    float m = m_ * m_ * m_;
    float s = s_ * s_ * s_;
    return clamp(vec3(
        +4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
    ), 0.0, 1.0);
}

// Analytical erf approximation for smooth Gaussian rounded-box shadows.
float erf_approx(float x) {
    float s = sign(x);
    float a = abs(x);
    float t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    float t2 = t * t;
    return s - s / (t2 * t2);
}

void main() {
    GpuInstance inst = instances[v_instance_id];

    // Clip rect SDF mask (warp-uniform fast path when clip corners are sharp).
    vec2 clip_half = inst.clip_rect.zw * 0.5;
    vec2 clip_center = inst.clip_rect.xy + clip_half;
    float clip_dist;
    if (all(equal(inst.clip_corners, vec4(0.0)))) {
        vec2 clip_d = abs(v_pixel_pos - clip_center) - clip_half;
        clip_dist = max(clip_d.x, clip_d.y);
    } else {
        clip_dist = sd_rounded_box(v_pixel_pos - clip_center, clip_half, inst.clip_corners);
    }
    float clip_alpha = clamp(0.5 - clip_dist, 0.0, 1.0);
    if (clip_alpha <= 0.001) {
        discard;
    }

    vec2 half_size = inst.bounds.zw * 0.5;
    vec2 center = inst.bounds.xy + half_size;
    vec2 local_p = v_pixel_pos - center;

    int kind = int(inst.params.x + 0.5);
    float opacity = inst.params.z;
    vec4 color = vec4(0.0);

    if (kind == 0 || kind == 1) {
        // Solid or OKLab linear-gradient rounded rectangle with optional border.
        float bw = inst.params.y;
        if (kind == 0 && bw <= 0.01 && all(equal(inst.corners, vec4(0.0)))) {
            // Warp-uniform fast path for sharp solid rectangles (zero sqrt).
            vec2 box_d = abs(local_p) - half_size;
            float fill_cov = clamp(0.5 - max(box_d.x, box_d.y), 0.0, 1.0);
            vec4 fill = inst.color0;
            color = vec4(fill.rgb * fill.a, fill.a) * fill_cov;
        } else {
            float dist = sd_rounded_box(local_p, half_size, inst.corners);
            float fill_cov = clamp(0.5 - dist, 0.0, 1.0);

            vec4 fill = inst.color0;
            if (kind == 1) {
                vec2 g_start = inst.uv_rect.xy;
                vec2 g_end = inst.uv_rect.zw;
                vec2 dir = g_end - g_start;
                float denom = max(dot(dir, dir), 1e-5);
                float t = clamp(dot(v_pixel_pos - g_start, dir) / denom, 0.0, 1.0);
                vec3 lab = mix(linear_srgb_to_oklab(inst.color0.rgb), linear_srgb_to_oklab(inst.color1.rgb), t);
                fill = vec4(oklab_to_linear_srgb(lab), mix(inst.color0.a, inst.color1.a, t));
            }

            if (bw > 0.01 && kind == 0) {
                float inner_cov = clamp(0.5 - (dist + bw), 0.0, 1.0);
                float border_cov = clamp(fill_cov - inner_cov, 0.0, 1.0);
                vec4 premul_fill = vec4(fill.rgb * fill.a, fill.a) * inner_cov;
                vec4 premul_border = vec4(inst.color1.rgb * inst.color1.a, inst.color1.a) * border_cov;
                color = premul_border + premul_fill * (1.0 - premul_border.a);
            } else {
                color = vec4(fill.rgb * fill.a, fill.a) * fill_cov;
            }
        }
    } else if (kind == 2) {
        // Analytical Gaussian rounded-box shadow.
        float blur = max(inst.params.y, 0.5);
        float spread = inst.params.w;
        float dist = sd_rounded_box(local_p, half_size + vec2(spread), inst.corners);
        float sigma = blur * 0.5;
        float shadow = 0.5 - 0.5 * erf_approx(dist / (sigma * 1.41421356));
        color = vec4(inst.color0.rgb * inst.color0.a, inst.color0.a) * clamp(shadow, 0.0, 1.0);
    } else if (kind == 3) {
        // Grayscale R8 alpha-mask glyph from 1:1 nearest-sampled subpixel-baked glyph atlas.
        vec2 local_uv = (v_pixel_pos - inst.bounds.xy) / max(inst.bounds.zw, vec2(1.0));
        if (any(lessThan(local_uv, vec2(0.0))) || any(greaterThan(local_uv, vec2(1.0)))) {
            discard;
        }
        vec2 atlas_uv = inst.uv_rect.xy + local_uv * inst.uv_rect.zw;
        float cov = texture(u_r8_atlas, atlas_uv).r;
        if (cov <= 0.002) {
            discard;
        }
        // Perceptual stem gamma is precomputed on CPU in `inst.params.y`; skip `pow` for opaque core texels.
        if (cov < 0.998) {
            cov = pow(cov, inst.params.y);
        }
        float a = inst.color0.a * cov;
        color = vec4(inst.color0.rgb * a, a);
    } else if (kind == 4) {
        // RGBA8 textured quad (images, icons, color emoji) with rounded-corner clipping.
        float dist = sd_rounded_box(local_p, half_size, inst.corners);
        float cov = clamp(0.5 - dist, 0.0, 1.0);
        vec2 local_uv = clamp((v_pixel_pos - inst.bounds.xy) / max(inst.bounds.zw, vec2(1.0)), 0.0, 1.0);
        vec2 atlas_uv = inst.uv_rect.xy + local_uv * inst.uv_rect.zw;
        vec4 tex = texture(u_rgba_atlas, atlas_uv);
        vec4 tinted = tex * inst.color0;
        color = vec4(tinted.rgb * tinted.a, tinted.a) * cov;
    } else if (kind == 5) {
        // Dual-Kawase backdrop blur composite with tint and rounded corners.
        float dist = sd_rounded_box(local_p, half_size, inst.corners);
        float cov = clamp(0.5 - dist, 0.0, 1.0);
        vec2 uv = inst.uv_rect.xy + ((v_pixel_pos - inst.bounds.xy) / max(inst.bounds.zw, vec2(1.0))) * inst.uv_rect.zw;
        vec4 blurred = texture(u_blur_tex, clamp(uv, 0.0, 1.0));
        vec4 tint = inst.color0;
        vec3 mixed = mix(blurred.rgb, tint.rgb, tint.a);
        color = vec4(mixed, 1.0) * cov;
    }

    color *= (clip_alpha * opacity);
    if (color.a <= 0.0005) {
        discard;
    }
    out_color = color;
}
