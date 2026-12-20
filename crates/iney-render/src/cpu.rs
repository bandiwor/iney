//! High-performance deterministic CPU / headless software renderer implementing `RenderBackend`.
//!
//! Renders the exact same `DisplayList` math (gamma-correct 16-bit linear-light compositing,
//! SDF rounded rectangles, `OKLab` linear gradients, analytical `erf` Gaussian shadows, O(1)-radius
//! sliding-window backdrop blur, and glyph atlases) as the Vulkan 1.3+ GPU backend.
//!
//! Optimized for headless CI, tests, and `wl_shm` software fallback:
//! - Single `RGBA8` framebuffer (`4 B/px`, eliminating separate `16 B/px` linear float buffers).
//! - Precomputed L1-resident `SRGB <-> Linear` LUTs (zero per-pixel `powf()`).
//! - Split canvas/texture storage (zero texture cloning during glyph blitting).
//! - Flat-interior scanline splitting for quads and shadows (memset fast path for opaque interiors).
//! - Reusable stacks and blur scratch buffers (zero per-frame heap allocations).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use iney_math::{Color, Corners, Point, Rect, Size, Transform2D};

use crate::{
    BackdropBlur, BoxShadow, DisplayList, FrameStats, LinearGradient, PixelFormat, QuadFill,
    RenderBackend, RenderCmd, TextureId, TexturedQuad,
};

struct ColorLuts {
    srgb_to_lin16: [u16; 256],
    lin13_to_srgb8: [u8; 8192],
}

fn color_luts() -> &'static ColorLuts {
    static LUTS: OnceLock<ColorLuts> = OnceLock::new();
    LUTS.get_or_init(|| {
        let mut srgb_to_lin16 = [0_u16; 256];
        for (i, slot) in srgb_to_lin16.iter_mut().enumerate() {
            let s = (i as f32) / 255.0;
            let lin = if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            };
            *slot = (lin.clamp(0.0, 1.0) * 65535.0).round() as u16;
        }
        let mut lin13_to_srgb8 = [0_u8; 8192];
        for (i, slot) in lin13_to_srgb8.iter_mut().enumerate() {
            let lin = (i as f32) / 8191.0;
            let s = if lin <= 0.003_130_8 {
                lin * 12.92
            } else {
                1.055 * lin.powf(1.0 / 2.4) - 0.055
            };
            *slot = (s.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        ColorLuts {
            srgb_to_lin16,
            lin13_to_srgb8,
        }
    })
}

#[inline]
fn lin_f32_to_u16(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32
}

#[inline]
fn lin16_to_srgb8(luts: &ColorLuts, v: u32) -> u8 {
    let idx = ((v.min(65535) + 4) >> 3).min(8191) as usize;
    luts.lin13_to_srgb8[idx]
}

#[derive(Debug, Clone)]
struct CpuTexture {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
}

#[derive(Debug)]
struct CpuCanvas {
    width: u32,
    height: u32,
    scale_factor: f32,
    /// Single-buffer sRGB RGBA8 pixel output (`width * height * 4` bytes, `4 B/px`).
    rgba8: Vec<u8>,
    /// Reusable sliding-window blur scratch buffers (linear u32 per channel).
    blur_a: Vec<[u32; 4]>,
    blur_b: Vec<[u32; 4]>,
    /// Reusable 1D shadow edge alpha scratch (eliminates per-row `erf` on left/right edges).
    shadow_edge_l: Vec<u32>,
    shadow_edge_r: Vec<u32>,
    /// Cached 256-entry glyph gamma curve so `powf()` runs once per unique text luminance, not per pixel.
    cached_gamma_bits: u32,
    glyph_gamma_lut: [u16; 256],
}

impl CpuCanvas {
    fn new(width: u32, height: u32, scale_factor: f32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let mut lut = [0_u16; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = ((i as u32) * 257) as u16;
        }
        Self {
            width: w,
            height: h,
            scale_factor: scale_factor.max(0.5),
            rgba8: vec![0_u8; (w as usize) * (h as usize) * 4],
            blur_a: Vec::new(),
            blur_b: Vec::new(),
            shadow_edge_l: Vec::new(),
            shadow_edge_r: Vec::new(),
            cached_gamma_bits: 1.0_f32.to_bits(),
            glyph_gamma_lut: lut,
        }
    }

    fn glyph_lut(&mut self, gamma: f32) -> &[u16; 256] {
        let bits = gamma.to_bits();
        if self.cached_gamma_bits != bits {
            self.cached_gamma_bits = bits;
            self.glyph_gamma_lut[0] = 0;
            for i in 1..255_usize {
                let cov = ((i as f32) / 255.0).powf(gamma);
                self.glyph_gamma_lut[i] = (cov.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            }
            self.glyph_gamma_lut[255] = 65535;
        }
        &self.glyph_gamma_lut
    }

    #[inline]
    fn clear(&mut self, color: Color) {
        let px = color.to_rgba8();
        self.rgba8.as_chunks_mut::<4>().0.fill(px);
    }

    /// Blends a straight-linear source color `(sr, sg, sb)` (`0..=65535`) with alpha `sa` (`0..=65535`)
    /// over destination pixel at byte offset `base` in exact 16-bit linear light.
    #[inline]
    fn blend_at_offset(
        rgba8: &mut [u8],
        base: usize,
        sr: u32,
        sg: u32,
        sb: u32,
        sa: u32,
        luts: &ColorLuts,
    ) {
        if sa <= 32 {
            return;
        }
        if sa >= 65472 {
            rgba8[base] = lin16_to_srgb8(luts, sr);
            rgba8[base + 1] = lin16_to_srgb8(luts, sg);
            rgba8[base + 2] = lin16_to_srgb8(luts, sb);
            rgba8[base + 3] = 255;
            return;
        }
        let da = rgba8[base + 3];
        if da == 255 {
            let inv = 65535 - sa;
            let dr = u32::from(luts.srgb_to_lin16[rgba8[base] as usize]);
            let dg = u32::from(luts.srgb_to_lin16[rgba8[base + 1] as usize]);
            let db = u32::from(luts.srgb_to_lin16[rgba8[base + 2] as usize]);
            let or = (sr * sa + dr * inv + 32768) >> 16;
            let og = (sg * sa + dg * inv + 32768) >> 16;
            let ob = (sb * sa + db * inv + 32768) >> 16;
            rgba8[base] = lin16_to_srgb8(luts, or);
            rgba8[base + 1] = lin16_to_srgb8(luts, og);
            rgba8[base + 2] = lin16_to_srgb8(luts, ob);
            return;
        }
        if da == 0 {
            rgba8[base] = lin16_to_srgb8(luts, sr);
            rgba8[base + 1] = lin16_to_srgb8(luts, sg);
            rgba8[base + 2] = lin16_to_srgb8(luts, sb);
            rgba8[base + 3] = ((sa * 255 + 32768) >> 16) as u8;
            return;
        }
        // General translucent destination Porter-Duff Source-Over in linear light.
        let da16 = u32::from(da) * 257;
        let inv_sa = 65535 - sa;
        let dst_contrib = (da16 * inv_sa + 32768) >> 16;
        let out_a = (sa + dst_contrib).min(65535);
        if out_a == 0 {
            return;
        }
        let dr = u32::from(luts.srgb_to_lin16[rgba8[base] as usize]);
        let dg = u32::from(luts.srgb_to_lin16[rgba8[base + 1] as usize]);
        let db = u32::from(luts.srgb_to_lin16[rgba8[base + 2] as usize]);
        let or = (sr * sa + dr * dst_contrib) / out_a;
        let og = (sg * sa + dg * dst_contrib) / out_a;
        let ob = (sb * sa + db * dst_contrib) / out_a;
        rgba8[base] = lin16_to_srgb8(luts, or);
        rgba8[base + 1] = lin16_to_srgb8(luts, og);
        rgba8[base + 2] = lin16_to_srgb8(luts, ob);
        rgba8[base + 3] = ((out_a * 255 + 32768) >> 16) as u8;
    }

    /// Blends a flat horizontal span `[x0..x1)` on row `py` with constant linear color and alpha.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn blend_span_solid(
        &mut self,
        py: usize,
        x0: usize,
        x1: usize,
        sr: u32,
        sg: u32,
        sb: u32,
        sa: u32,
        opaque_srgb: [u8; 4],
        luts: &ColorLuts,
    ) {
        if x0 >= x1 || sa <= 32 {
            return;
        }
        let row_start = (py * (self.width as usize) + x0) * 4;
        let row_end = (py * (self.width as usize) + x1) * 4;
        let pixels = self.rgba8[row_start..row_end].as_chunks_mut::<4>().0;
        if sa >= 65472 {
            pixels.fill(opaque_srgb);
            return;
        }
        let inv = 65535 - sa;
        let s_r = sr * sa + 32768;
        let s_g = sg * sa + 32768;
        let s_b = sb * sa + 32768;
        for px in pixels {
            if px[3] == 255 {
                let dr = u32::from(luts.srgb_to_lin16[px[0] as usize]);
                let dg = u32::from(luts.srgb_to_lin16[px[1] as usize]);
                let db = u32::from(luts.srgb_to_lin16[px[2] as usize]);
                px[0] = lin16_to_srgb8(luts, (s_r + dr * inv) >> 16);
                px[1] = lin16_to_srgb8(luts, (s_g + dg * inv) >> 16);
                px[2] = lin16_to_srgb8(luts, (s_b + db * inv) >> 16);
            } else {
                Self::blend_at_offset(px, 0, sr, sg, sb, sa, luts);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quad(
        &mut self,
        quad_bounds: Rect,
        quad_corners: Corners,
        solid_fill: Option<Color>,
        grad_fill: Option<LinearGradient>,
        border_color: Color,
        border_width: f32,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let bounds = transform.transform_rect_bbox(quad_bounds).scale(s);
        let corners = quad_corners.scale(s).clamp_to_size(bounds.size);
        let bw = border_width * s;

        let visible = bounds.intersection(clip_rect);
        if visible.is_empty() {
            return;
        }
        let x0 = (visible.left().floor() as i32).max(0) as usize;
        let y0 = (visible.top().floor() as i32).max(0) as usize;
        let x1 = (visible.right().ceil() as i32).min(self.width as i32) as usize;
        let y1 = (visible.bottom().ceil() as i32).min(self.height as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let luts = color_luts();
        let has_clip_radius = clip_corners.max_radius() > 0.01;
        let max_r = corners.max_radius();
        let has_border = bw > 0.01 && solid_fill.is_some() && border_color.a > 0.001;

        // Ultra-fast flat-interior split for solid quads without rounded clip.
        if let Some(fill) = solid_fill
            && !has_clip_radius
        {
            let fill_alpha = (fill.a * opacity).clamp(0.0, 1.0);
            let sr = lin_f32_to_u16(fill.r);
            let sg = lin_f32_to_u16(fill.g);
            let sb = lin_f32_to_u16(fill.b);
            let sa = lin_f32_to_u16(fill_alpha);
            let opaque_srgb = [
                lin16_to_srgb8(luts, sr),
                lin16_to_srgb8(luts, sg),
                lin16_to_srgb8(luts, sb),
                255,
            ];

            // Axis-aligned integer-ish unrounded rectangle without border: pure scanline fast path!
            if max_r <= 0.01 && !has_border {
                let ix0 = (bounds.left().ceil() as i32).max(x0 as i32) as usize;
                let iy0 = (bounds.top().ceil() as i32).max(y0 as i32) as usize;
                let ix1 = (bounds.right().floor() as i32).min(x1 as i32) as usize;
                let iy1 = (bounds.bottom().floor() as i32).min(y1 as i32) as usize;
                if ix0 == x0 && iy0 == y0 && ix1 == x1 && iy1 == y1 {
                    for py in y0..y1 {
                        self.blend_span_solid(py, x0, x1, sr, sg, sb, sa, opaque_srgb, luts);
                    }
                    return;
                }
            }

            // General solid (possibly rounded/bordered) quad: split flat interior from edge/corner pixels!
            let inset = (max_r.max(bw) + 1.5).ceil();
            let in_left =
                ((bounds.left() + inset).ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let in_right =
                ((bounds.right() - inset).floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let in_top =
                ((bounds.top() + inset).ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let in_bottom =
                ((bounds.bottom() - inset).floor() as i32).clamp(y0 as i32, y1 as i32) as usize;

            let half = (bounds.width() * 0.5, bounds.height() * 0.5);
            let center = bounds.center();
            let br = lin_f32_to_u16(border_color.r);
            let bg = lin_f32_to_u16(border_color.g);
            let bb = lin_f32_to_u16(border_color.b);
            let w_usize = self.width as usize;

            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let has_flat_mid = py >= in_top && py < in_bottom && in_left < in_right;
                if has_flat_mid {
                    // Left border/AA edge.
                    Self::draw_solid_edge_span(
                        &mut self.rgba8,
                        w_usize,
                        py,
                        x0,
                        in_left,
                        fy,
                        center,
                        half,
                        corners,
                        bw,
                        has_border,
                        fill,
                        border_color,
                        sr,
                        sg,
                        sb,
                        br,
                        bg,
                        bb,
                        opacity,
                        luts,
                    );
                    // Flat interior (90%+ of card pixels): zero SDF / zero sqrt!
                    if fill_alpha > 0.0005 {
                        self.blend_span_solid(
                            py,
                            in_left,
                            in_right,
                            sr,
                            sg,
                            sb,
                            sa,
                            opaque_srgb,
                            luts,
                        );
                    }
                    // Right border/AA edge.
                    Self::draw_solid_edge_span(
                        &mut self.rgba8,
                        w_usize,
                        py,
                        in_right,
                        x1,
                        fy,
                        center,
                        half,
                        corners,
                        bw,
                        has_border,
                        fill,
                        border_color,
                        sr,
                        sg,
                        sb,
                        br,
                        bg,
                        bb,
                        opacity,
                        luts,
                    );
                } else {
                    Self::draw_solid_edge_span(
                        &mut self.rgba8,
                        w_usize,
                        py,
                        x0,
                        x1,
                        fy,
                        center,
                        half,
                        corners,
                        bw,
                        has_border,
                        fill,
                        border_color,
                        sr,
                        sg,
                        sb,
                        br,
                        bg,
                        bb,
                        opacity,
                        luts,
                    );
                }
            }
            return;
        }

        // General path: gradient fill or rounded clip mask.
        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let w_usize = self.width as usize;

        // Precompute a 512-entry OKLab ramp once per gradient quad (eliminating millions of cbrt/powf calls).
        if let Some(g) = grad_fill {
            const GRAD_STEPS: usize = 512;
            const GRAD_MAX_F: f32 = (GRAD_STEPS - 1) as f32;

            let gs = transform.transform_point(g.start);
            let ge = transform.transform_point(g.end);
            let gsx = gs.x * s;
            let gsy = gs.y * s;
            let dx = (ge.x - gs.x) * s;
            let dy = (ge.y - gs.y) * s;
            let inv_denom = 1.0 / (dx * dx + dy * dy).max(1e-5);

            let grad_opaque =
                opacity >= 0.999 && g.color_start.a >= 0.999 && g.color_end.a >= 0.999;

            // Ultra-fast scanline loop for opaque unrounded borderless gradients without rounded clip.
            if grad_opaque && !has_clip_radius && max_r <= 0.01 && !has_border {
                let ix0 = (bounds.left().ceil() as i32).max(x0 as i32) as usize;
                let iy0 = (bounds.top().ceil() as i32).max(y0 as i32) as usize;
                let ix1 = (bounds.right().floor() as i32).min(x1 as i32) as usize;
                let iy1 = (bounds.bottom().floor() as i32).min(y1 as i32) as usize;
                if ix0 == x0 && iy0 == y0 && ix1 == x1 && iy1 == y1 {
                    let mut srgb_lut = [[0_u8; 4]; GRAD_STEPS];
                    for (i, slot) in srgb_lut.iter_mut().enumerate() {
                        let c = g
                            .color_start
                            .mix_oklab(g.color_end, (i as f32) / GRAD_MAX_F);
                        *slot = [
                            lin16_to_srgb8(luts, lin_f32_to_u16(c.r)),
                            lin16_to_srgb8(luts, lin_f32_to_u16(c.g)),
                            lin16_to_srgb8(luts, lin_f32_to_u16(c.b)),
                            255,
                        ];
                    }
                    let dt_x = dx * inv_denom * GRAD_MAX_F;
                    let x0_f = (x0 as f32) + 0.5 - gsx;
                    for py in y0..y1 {
                        let fy = (py as f32) + 0.5;
                        let mut t_scaled = (x0_f * dx + (fy - gsy) * dy) * inv_denom * GRAD_MAX_F;
                        let row_start = (py * w_usize + x0) * 4;
                        let row_end = (py * w_usize + x1) * 4;
                        for px_out in self.rgba8[row_start..row_end].as_chunks_mut::<4>().0 {
                            let idx = ((t_scaled + 0.5).clamp(0.0, GRAD_MAX_F) as usize)
                                .min(GRAD_STEPS - 1);
                            *px_out = srgb_lut[idx];
                            t_scaled += dt_x;
                        }
                    }
                    return;
                }
            }

            // General gradient (rounded, translucent, or clipped-radius): 512-entry linear-16 LUT.
            let mut lin_lut = [[0_u32; 4]; GRAD_STEPS];
            for (i, slot) in lin_lut.iter_mut().enumerate() {
                let c = g
                    .color_start
                    .mix_oklab(g.color_end, (i as f32) / GRAD_MAX_F);
                *slot = [
                    lin_f32_to_u16(c.r),
                    lin_f32_to_u16(c.g),
                    lin_f32_to_u16(c.b),
                    lin_f32_to_u16(c.a * opacity),
                ];
            }
            let dt_x = dx * inv_denom * GRAD_MAX_F;
            let x0_f = (x0 as f32) + 0.5 - gsx;
            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let mut t_scaled = (x0_f * dx + (fy - gsy) * dy) * inv_denom * GRAD_MAX_F;
                for px in x0..x1 {
                    let fx = (px as f32) + 0.5;
                    let idx =
                        ((t_scaled + 0.5).clamp(0.0, GRAD_MAX_F) as usize).min(GRAD_STEPS - 1);
                    t_scaled += dt_x;

                    let clip_cov = if has_clip_radius {
                        clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                    } else {
                        1.0
                    };
                    if clip_cov <= 0.001 {
                        continue;
                    }
                    let dist =
                        sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                    let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                    if fill_cov <= 0.001 {
                        continue;
                    }
                    let [sr, sg, sb, sa_base] = lin_lut[idx];
                    let cov = lin_f32_to_u16(fill_cov * clip_cov);
                    let sa = (sa_base * cov + 32768) >> 16;
                    if sa > 32 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            (py * w_usize + px) * 4,
                            sr,
                            sg,
                            sb,
                            sa,
                            luts,
                        );
                    }
                }
            }
            return;
        }

        // Solid quad with rounded clip mask.
        let fill = solid_fill.unwrap_or(Color::TRANSPARENT);
        let sr = lin_f32_to_u16(fill.r);
        let sg = lin_f32_to_u16(fill.g);
        let sb = lin_f32_to_u16(fill.b);
        let br = lin_f32_to_u16(border_color.r);
        let bg = lin_f32_to_u16(border_color.g);
        let bb = lin_f32_to_u16(border_color.b);

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = if has_clip_radius {
                    clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                } else {
                    1.0
                };
                if clip_cov <= 0.001 {
                    continue;
                }

                let dist = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                if fill_cov <= 0.001 {
                    continue;
                }

                let base = (py * w_usize + px) * 4;
                if has_border {
                    let inner_cov = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                    let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                    let fa = fill.a * inner_cov * clip_cov * opacity;
                    if fa > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            sr,
                            sg,
                            sb,
                            lin_f32_to_u16(fa),
                            luts,
                        );
                    }
                    let ba = border_color.a * border_cov * clip_cov * opacity;
                    if ba > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            br,
                            bg,
                            bb,
                            lin_f32_to_u16(ba),
                            luts,
                        );
                    }
                } else {
                    let a = fill.a * fill_cov * clip_cov * opacity;
                    if a > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            sr,
                            sg,
                            sb,
                            lin_f32_to_u16(a),
                            luts,
                        );
                    }
                }
            }
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn draw_solid_edge_span(
        rgba8: &mut [u8],
        width: usize,
        py: usize,
        x0: usize,
        x1: usize,
        fy: f32,
        center: Point,
        half: (f32, f32),
        corners: Corners,
        bw: f32,
        has_border: bool,
        fill: Color,
        border_color: Color,
        sr: u32,
        sg: u32,
        sb: u32,
        br: u32,
        bg: u32,
        bb: u32,
        opacity: f32,
        luts: &ColorLuts,
    ) {
        let dy = fy - center.y;
        let row_base = py * width;
        for px in x0..x1 {
            let fx = (px as f32) + 0.5;
            let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
            let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
            if fill_cov <= 0.001 {
                continue;
            }
            let base = (row_base + px) * 4;
            if has_border {
                let inner_cov = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                let fa = fill.a * inner_cov * opacity;
                if fa > 0.0005 {
                    Self::blend_at_offset(rgba8, base, sr, sg, sb, lin_f32_to_u16(fa), luts);
                }
                let ba = border_color.a * border_cov * opacity;
                if ba > 0.0005 {
                    Self::blend_at_offset(rgba8, base, br, bg, bb, lin_f32_to_u16(ba), luts);
                }
            } else {
                let a = fill.a * fill_cov * opacity;
                if a > 0.0005 {
                    Self::blend_at_offset(rgba8, base, sr, sg, sb, lin_f32_to_u16(a), luts);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_shadow(
        &mut self,
        shadow: BoxShadow,
        occluder: Option<(usize, usize, usize, usize)>,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let shifted = Rect::new(
            shadow.bounds.x() + shadow.offset.x,
            shadow.bounds.y() + shadow.offset.y,
            shadow.bounds.width(),
            shadow.bounds.height(),
        );
        let bounds = transform.transform_rect_bbox(shifted).scale(s);
        let blur = (shadow.blur_radius * s).max(0.5);
        let spread = shadow.spread * s;
        let corners = shadow.corners.scale(s).clamp_to_size(bounds.size);

        let pad = blur * 2.5 + spread.abs() + 2.0;
        let expanded = Rect::new(
            bounds.x() - pad,
            bounds.y() - pad,
            bounds.width() + pad * 2.0,
            bounds.height() + pad * 2.0,
        );
        let visible = expanded.intersection(clip_rect);
        if visible.is_empty() {
            return;
        }
        let x0 = (visible.left().floor() as i32).max(0) as usize;
        let y0 = (visible.top().floor() as i32).max(0) as usize;
        let x1 = (visible.right().ceil() as i32).min(self.width as i32) as usize;
        let y1 = (visible.bottom().ceil() as i32).min(self.height as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let luts = color_luts();
        let half = (
            bounds.width() * 0.5 + spread,
            bounds.height() * 0.5 + spread,
        );
        let center = bounds.center();
        let has_clip_radius = clip_corners.max_radius() > 0.01;
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let inv_sigma_sqrt2 = 1.0 / (blur * 0.5 * core::f32::consts::SQRT_2);

        let sr = lin_f32_to_u16(shadow.color.r);
        let sg = lin_f32_to_u16(shadow.color.g);
        let sb = lin_f32_to_u16(shadow.color.b);
        let base_a = shadow.color.a * opacity;
        let full_sa = lin_f32_to_u16(base_a);
        let opaque_srgb = [
            lin16_to_srgb8(luts, sr),
            lin16_to_srgb8(luts, sg),
            lin16_to_srgb8(luts, sb),
            255,
        ];

        let w_usize = self.width as usize;

        // Fast separable straight-edge + corner decomposition (zero rounded clip):
        // Away from the 4 corners, shadow distance depends ONLY on X (left/right edges) or ONLY on Y
        // (top/bottom edges), cutting `sd_rounded_box + erf_approx` evaluations by ~15-20x!
        if !has_clip_radius {
            let max_r = corners.max_radius();
            let edge_inset = (max_r + 1.0).ceil();
            let c_left = ((center.x - half.0 + edge_inset).ceil() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let c_right = ((center.x + half.0 - edge_inset).floor() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let c_top = ((center.y - half.1 + edge_inset).ceil() as i32).clamp(y0 as i32, y1 as i32)
                as usize;
            let c_bottom = ((center.y + half.1 - edge_inset).floor() as i32)
                .clamp(y0 as i32, y1 as i32) as usize;

            let flat_inset = max_r + blur * 2.2;
            let f_left = ((center.x - half.0 + flat_inset).ceil() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let f_right = ((center.x + half.0 - flat_inset).floor() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let f_top = ((center.y - half.1 + flat_inset).ceil() as i32).clamp(y0 as i32, y1 as i32)
                as usize;
            let f_bottom = ((center.y + half.1 - flat_inset).floor() as i32)
                .clamp(y0 as i32, y1 as i32) as usize;

            // Precompute 1D left/right edge alpha profile ONCE for all middle rows (`c_top..c_bottom`).
            let has_mid_band = c_left < c_right && c_top < c_bottom;
            let mid_left_end = if f_left < f_right {
                f_left
            } else {
                x0 + (x1 - x0) / 2
            };
            let mid_right_start = if f_left < f_right {
                f_right
            } else {
                mid_left_end
            };
            if has_mid_band {
                self.shadow_edge_l.clear();
                for px in x0..mid_left_end {
                    let dist = ((px as f32) + 0.5 - center.x).abs() - half.0;
                    let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                    self.shadow_edge_l.push(lin_f32_to_u16(base_a * alpha));
                }
                self.shadow_edge_r.clear();
                for px in mid_right_start..x1 {
                    let dist = ((px as f32) + 0.5 - center.x).abs() - half.0;
                    let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                    self.shadow_edge_r.push(lin_f32_to_u16(base_a * alpha));
                }
            }

            let blend_unoccluded_span =
                |canvas: &mut CpuCanvas, py: usize, sx0: usize, sx1: usize, sa: u32| {
                    if sx0 >= sx1 || sa <= 32 {
                        return;
                    }
                    if let Some((ox0, oy0, ox1, oy1)) = occluder
                        && py >= oy0
                        && py < oy1
                    {
                        if sx0 < ox0 {
                            canvas.blend_span_solid(
                                py,
                                sx0,
                                sx1.min(ox0),
                                sr,
                                sg,
                                sb,
                                sa,
                                opaque_srgb,
                                luts,
                            );
                        }
                        if sx1 > ox1 {
                            canvas.blend_span_solid(
                                py,
                                sx0.max(ox1),
                                sx1,
                                sr,
                                sg,
                                sb,
                                sa,
                                opaque_srgb,
                                luts,
                            );
                        }
                        return;
                    }
                    canvas.blend_span_solid(py, sx0, sx1, sr, sg, sb, sa, opaque_srgb, luts);
                };

            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let dy = fy - center.y;
                let row_base = py * w_usize;
                let row_occ = occluder.filter(|&(_, oy0, _, oy1)| py >= oy0 && py < oy1);

                if has_mid_band && py >= c_top && py < c_bottom {
                    let in_flat_y = py >= f_top && py < f_bottom;
                    let y_alpha = if in_flat_y {
                        1.0
                    } else {
                        let d_y = dy.abs() - half.1;
                        (0.5 - 0.5 * erf_approx(d_y * inv_sigma_sqrt2)).clamp(0.0, 1.0)
                    };
                    let y_scale = lin_f32_to_u16(y_alpha);

                    for (i, px) in (x0..mid_left_end).enumerate() {
                        if let Some((ox0, _, ox1, _)) = row_occ
                            && px >= ox0
                            && px < ox1
                        {
                            continue;
                        }
                        let mut sa = self.shadow_edge_l[i];
                        if !in_flat_y {
                            sa = (sa * y_scale + 32768) >> 16;
                        }
                        if sa > 32 {
                            Self::blend_at_offset(
                                &mut self.rgba8,
                                (row_base + px) * 4,
                                sr,
                                sg,
                                sb,
                                sa,
                                luts,
                            );
                        }
                    }

                    if mid_left_end < mid_right_start {
                        let mid_sa = if in_flat_y {
                            full_sa
                        } else {
                            lin_f32_to_u16(base_a * y_alpha)
                        };
                        blend_unoccluded_span(self, py, mid_left_end, mid_right_start, mid_sa);
                    }

                    for (i, px) in (mid_right_start..x1).enumerate() {
                        if let Some((ox0, _, ox1, _)) = row_occ
                            && px >= ox0
                            && px < ox1
                        {
                            continue;
                        }
                        let mut sa = self.shadow_edge_r[i];
                        if !in_flat_y {
                            sa = (sa * y_scale + 32768) >> 16;
                        }
                        if sa > 32 {
                            Self::blend_at_offset(
                                &mut self.rgba8,
                                (row_base + px) * 4,
                                sr,
                                sg,
                                sb,
                                sa,
                                luts,
                            );
                        }
                    }
                } else {
                    let straight_sa = if c_left < c_right {
                        let d_y = dy.abs() - half.1;
                        let alpha = (0.5 - 0.5 * erf_approx(d_y * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                        lin_f32_to_u16(base_a * alpha)
                    } else {
                        0
                    };
                    if c_left < c_right {
                        blend_unoccluded_span(self, py, c_left, c_right, straight_sa);
                    }
                    let corner_ranges = if c_left < c_right {
                        [(x0, c_left), (c_right, x1)]
                    } else {
                        [(x0, x1), (x1, x1)]
                    };
                    for (rx0, rx1) in corner_ranges {
                        for px in rx0..rx1 {
                            if let Some((ox0, _, ox1, _)) = row_occ
                                && px >= ox0
                                && px < ox1
                            {
                                continue;
                            }
                            let fx = (px as f32) + 0.5;
                            let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
                            let alpha =
                                (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                            let a = base_a * alpha;
                            if a > 0.0005 {
                                Self::blend_at_offset(
                                    &mut self.rgba8,
                                    (row_base + px) * 4,
                                    sr,
                                    sg,
                                    sb,
                                    lin_f32_to_u16(a),
                                    luts,
                                );
                            }
                        }
                    }
                }
            }
            return;
        }

        // General rounded-clip shadow path.
        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            let dy = fy - center.y;
            let row_base = py * w_usize;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                if clip_cov <= 0.001 {
                    continue;
                }
                let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
                let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                let a = base_a * alpha * clip_cov;
                if a > 0.0005 {
                    Self::blend_at_offset(
                        &mut self.rgba8,
                        (row_base + px) * 4,
                        sr,
                        sg,
                        sb,
                        lin_f32_to_u16(a),
                        luts,
                    );
                }
            }
        }
    }

    fn draw_backdrop_blur(
        &mut self,
        blur: BackdropBlur,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let bounds = transform.transform_rect_bbox(blur.bounds).scale(s);
        let corners = blur.corners.scale(s).clamp_to_size(bounds.size);
        let visible = bounds.intersection(clip_rect);
        if visible.is_empty() {
            return;
        }
        let rad = ((blur.radius * s * 0.5).round() as usize).clamp(1, 24);
        let x0 = (visible.left().floor() as i32).max(0) as usize;
        let y0 = (visible.top().floor() as i32).max(0) as usize;
        let x1 = (visible.right().ceil() as i32).min(self.width as i32) as usize;
        let y1 = (visible.bottom().ceil() as i32).min(self.height as i32) as usize;
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        if rw == 0 || rh == 0 {
            return;
        }

        let luts = color_luts();
        let len = rw * rh;
        self.blur_a.resize(len, [0; 4]);
        self.blur_b.resize(len, [0; 4]);
        let w_usize = self.width as usize;

        // Gather region into linear u16 scratch (reusing allocations across frames).
        for row in 0..rh {
            let dst_off = row * rw;
            let src_row = (y0 + row) * w_usize + x0;
            for col in 0..rw {
                let off = (src_row + col) * 4;
                self.blur_a[dst_off + col] = [
                    u32::from(luts.srgb_to_lin16[self.rgba8[off] as usize]),
                    u32::from(luts.srgb_to_lin16[self.rgba8[off + 1] as usize]),
                    u32::from(luts.srgb_to_lin16[self.rgba8[off + 2] as usize]),
                    u32::from(self.rgba8[off + 3]) * 257,
                ];
            }
        }

        // O(rw * rh) sliding-window 2-iteration separable box blur (independent of blur radius!).
        for _ in 0..2 {
            // Horizontal pass: blur_a -> blur_b.
            for row in 0..rh {
                let row_off = row * rw;
                let mut sum = [0_u32; 4];
                let init_hi = rad.min(rw - 1);
                for k in 0..=init_hi {
                    let p = self.blur_a[row_off + k];
                    sum[0] += p[0];
                    sum[1] += p[1];
                    sum[2] += p[2];
                    sum[3] += p[3];
                }
                for col in 0..rw {
                    let lo = col.saturating_sub(rad);
                    let hi = (col + rad).min(rw - 1);
                    let cnt = (hi - lo + 1) as u32;
                    self.blur_b[row_off + col] =
                        [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt, sum[3] / cnt];
                    if col >= rad {
                        let out_p = self.blur_a[row_off + lo];
                        sum[0] -= out_p[0];
                        sum[1] -= out_p[1];
                        sum[2] -= out_p[2];
                        sum[3] -= out_p[3];
                    }
                    if col + rad + 1 < rw {
                        let in_p = self.blur_a[row_off + col + rad + 1];
                        sum[0] += in_p[0];
                        sum[1] += in_p[1];
                        sum[2] += in_p[2];
                        sum[3] += in_p[3];
                    }
                }
            }
            // Vertical pass: blur_b -> blur_a.
            for col in 0..rw {
                let mut sum = [0_u32; 4];
                let init_hi = rad.min(rh - 1);
                for k in 0..=init_hi {
                    let p = self.blur_b[k * rw + col];
                    sum[0] += p[0];
                    sum[1] += p[1];
                    sum[2] += p[2];
                    sum[3] += p[3];
                }
                for row in 0..rh {
                    let lo = row.saturating_sub(rad);
                    let hi = (row + rad).min(rh - 1);
                    let cnt = (hi - lo + 1) as u32;
                    self.blur_a[row * rw + col] =
                        [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt, sum[3] / cnt];
                    if row >= rad {
                        let out_p = self.blur_b[lo * rw + col];
                        sum[0] -= out_p[0];
                        sum[1] -= out_p[1];
                        sum[2] -= out_p[2];
                        sum[3] -= out_p[3];
                    }
                    if row + rad + 1 < rh {
                        let in_p = self.blur_b[(row + rad + 1) * rw + col];
                        sum[0] += in_p[0];
                        sum[1] += in_p[1];
                        sum[2] += in_p[2];
                        sum[3] += in_p[3];
                    }
                }
            }
        }

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let has_clip_radius = clip_corners.max_radius() > 0.01;
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let tint_a = lin_f32_to_u16(blur.tint.a);
        let inv_t = 65535 - tint_a;
        let tr = lin_f32_to_u16(blur.tint.r);
        let tg = lin_f32_to_u16(blur.tint.g);
        let tb = lin_f32_to_u16(blur.tint.b);

        for row in 0..rh {
            let py = y0 + row;
            let fy = (py as f32) + 0.5;
            let dy = fy - center.y;
            let row_base = py * w_usize;
            for col in 0..rw {
                let px = x0 + col;
                let fx = (px as f32) + 0.5;
                let clip_cov = if has_clip_radius {
                    clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                } else {
                    1.0
                };
                let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
                let cov = (0.5 - dist).clamp(0.0, 1.0) * clip_cov * opacity;
                if cov <= 0.001 {
                    continue;
                }
                let b = self.blur_a[row * rw + col];
                let mr = (b[0] * inv_t + tr * tint_a + 32768) >> 16;
                let mg = (b[1] * inv_t + tg * tint_a + 32768) >> 16;
                let mb = (b[2] * inv_t + tb * tint_a + 32768) >> 16;
                Self::blend_at_offset(
                    &mut self.rgba8,
                    (row_base + px) * 4,
                    mr,
                    mg,
                    mb,
                    lin_f32_to_u16(cov),
                    luts,
                );
            }
        }
    }

    fn draw_textured(
        &mut self,
        tex: &CpuTexture,
        quad: TexturedQuad,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let raw_bounds = transform.transform_rect_bbox(quad.bounds).scale(s);
        let bounds = if quad.is_alpha_mask {
            Rect::new(
                raw_bounds.x().round(),
                raw_bounds.y().round(),
                raw_bounds.width().round(),
                raw_bounds.height().round(),
            )
        } else {
            raw_bounds
        };
        let corners = quad.corners.scale(s).clamp_to_size(bounds.size);
        let visible = bounds.intersection(clip_rect);
        if visible.is_empty() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return;
        }

        let x0 = (visible.left().floor() as i32).max(0) as usize;
        let y0 = (visible.top().floor() as i32).max(0) as usize;
        let x1 = (visible.right().ceil() as i32).min(self.width as i32) as usize;
        let y1 = (visible.bottom().ceil() as i32).min(self.height as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let luts = color_luts();
        let tex_w = tex.width as usize;
        let max_col = (tex.width as i32) - 1;
        let max_row = (tex.height as i32) - 1;
        let has_clip_radius = clip_corners.max_radius() > 0.01;
        let has_shape_radius = corners.max_radius() > 0.01;
        let w_usize = self.width as usize;
        let u_step = quad.uv.width() * (tex.width as f32) / bounds.width();
        let v_step = quad.uv.height() * (tex.height as f32) / bounds.height();
        let u_origin = quad.uv.left() * (tex.width as f32);
        let v_origin = quad.uv.top() * (tex.height as f32);

        // Ultra-fast glyph blitting path (99% of textured quads): cached 256-entry gamma LUT,
        // zero per-pixel `powf()`, zero SDF, instant skip on zero-alpha atlas texels!
        if quad.is_alpha_mask || tex.format == PixelFormat::R8 {
            let srgb_lum = quad
                .tint
                .relative_luminance()
                .clamp(0.0, 1.0)
                .powf(1.0 / 2.2);
            let glyph_gamma = 0.58 + (1.85 - 0.58) * srgb_lum;
            let gamma_lut = *self.glyph_lut(glyph_gamma);
            let sr = lin_f32_to_u16(quad.tint.r);
            let sg = lin_f32_to_u16(quad.tint.g);
            let sb = lin_f32_to_u16(quad.tint.b);
            let tint_a = lin_f32_to_u16(quad.tint.a * opacity);

            if !has_clip_radius && !has_shape_radius {
                // Direct 1:1 integer texel copy path (zero per-pixel float math for snapped UI glyphs!).
                let is_one_to_one = (u_step - 1.0).abs() < 1e-3 && (v_step - 1.0).abs() < 1e-3;
                if is_one_to_one {
                    let src_col = ((u_origin + ((x0 as f32) + 0.5 - bounds.left())).floor() as i32)
                        .clamp(0, max_col) as usize;
                    let src_row = ((v_origin + ((y0 as f32) + 0.5 - bounds.top())).floor() as i32)
                        .clamp(0, max_row) as usize;
                    let span_w = (x1 - x0).min(tex_w.saturating_sub(src_col));
                    let span_h = (y1 - y0).min((tex.height as usize).saturating_sub(src_row));
                    for row in 0..span_h {
                        let tex_row = &tex.pixels[(src_row + row) * tex_w + src_col
                            ..(src_row + row) * tex_w + src_col + span_w];
                        let fb_row = (y0 + row) * w_usize + x0;
                        for (dx, &raw) in tex_row.iter().enumerate() {
                            if raw == 0 {
                                continue;
                            }
                            let cov = u32::from(gamma_lut[raw as usize]);
                            let sa = (cov * tint_a + 32768) >> 16;
                            Self::blend_at_offset(
                                &mut self.rgba8,
                                (fb_row + dx) * 4,
                                sr,
                                sg,
                                sb,
                                sa,
                                luts,
                            );
                        }
                    }
                    return;
                }
                for py in y0..y1 {
                    let fy = (py as f32) + 0.5;
                    let ty = ((v_origin + (fy - bounds.top()) * v_step).floor() as i32)
                        .clamp(0, max_row) as usize;
                    let tex_row = &tex.pixels[ty * tex_w..(ty + 1) * tex_w];
                    let fb_row = py * w_usize;
                    for px in x0..x1 {
                        let fx = (px as f32) + 0.5;
                        let tx = ((u_origin + (fx - bounds.left()) * u_step).floor() as i32)
                            .clamp(0, max_col) as usize;
                        let raw = tex_row[tx];
                        if raw == 0 {
                            continue;
                        }
                        let cov = u32::from(gamma_lut[raw as usize]);
                        let sa = (cov * tint_a + 32768) >> 16;
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            (fb_row + px) * 4,
                            sr,
                            sg,
                            sb,
                            sa,
                            luts,
                        );
                    }
                }
                return;
            }

            let half = (bounds.width() * 0.5, bounds.height() * 0.5);
            let center = bounds.center();
            let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
            let clip_center = clip_rect.center();
            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let ty = ((v_origin + (fy - bounds.top()) * v_step).floor() as i32)
                    .clamp(0, max_row) as usize;
                let tex_row = &tex.pixels[ty * tex_w..(ty + 1) * tex_w];
                let fb_row = py * w_usize;
                for px in x0..x1 {
                    let fx = (px as f32) + 0.5;
                    let tx = ((u_origin + (fx - bounds.left()) * u_step).floor() as i32)
                        .clamp(0, max_col) as usize;
                    let raw = tex_row[tx];
                    if raw == 0 {
                        continue;
                    }
                    let clip_cov = if has_clip_radius {
                        clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                    } else {
                        1.0
                    };
                    if clip_cov <= 0.001 {
                        continue;
                    }
                    let shape_cov = if has_shape_radius {
                        let d =
                            sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                        (0.5 - d).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    if shape_cov <= 0.001 {
                        continue;
                    }
                    let cov = u32::from(gamma_lut[raw as usize]);
                    let mask = lin_f32_to_u16(quad.tint.a * shape_cov * clip_cov * opacity);
                    let sa = (cov * mask + 32768) >> 16;
                    Self::blend_at_offset(&mut self.rgba8, (fb_row + px) * 4, sr, sg, sb, sa, luts);
                }
            }
            return;
        }

        // Full RGBA8 image/video/emoji blitting (zero per-pixel powf via `srgb_to_lin16`).
        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let tint_is_white = (quad.tint.r - 1.0).abs() < 1e-3
            && (quad.tint.g - 1.0).abs() < 1e-3
            && (quad.tint.b - 1.0).abs() < 1e-3;
        let tr = lin_f32_to_u16(quad.tint.r);
        let tg = lin_f32_to_u16(quad.tint.g);
        let tb = lin_f32_to_u16(quad.tint.b);

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            let ty = ((v_origin + (fy - bounds.top()) * v_step).floor() as i32).clamp(0, max_row)
                as usize;
            let row_tex_off = ty * tex_w;
            let fb_row = py * w_usize;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = if has_clip_radius {
                    clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                } else {
                    1.0
                };
                if clip_cov <= 0.001 {
                    continue;
                }
                let shape_cov = if has_shape_radius {
                    let d = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if shape_cov <= 0.001 {
                    continue;
                }
                let tx = ((u_origin + (fx - bounds.left()) * u_step).floor() as i32)
                    .clamp(0, max_col) as usize;
                let off = (row_tex_off + tx) * 4;
                let sa_byte = tex.pixels[off + 3];
                if sa_byte == 0 {
                    continue;
                }
                let base = (fb_row + px) * 4;
                if tint_is_white
                    && sa_byte == 255
                    && quad.tint.a >= 0.999
                    && opacity >= 0.999
                    && shape_cov >= 0.999
                    && clip_cov >= 0.999
                {
                    self.rgba8[base..base + 4].copy_from_slice(&tex.pixels[off..off + 4]);
                    continue;
                }
                let mut sr = u32::from(luts.srgb_to_lin16[tex.pixels[off] as usize]);
                let mut sg = u32::from(luts.srgb_to_lin16[tex.pixels[off + 1] as usize]);
                let mut sb = u32::from(luts.srgb_to_lin16[tex.pixels[off + 2] as usize]);
                if !tint_is_white {
                    sr = (sr * tr + 32768) >> 16;
                    sg = (sg * tg + 32768) >> 16;
                    sb = (sb * tb + 32768) >> 16;
                }
                let eff_a =
                    (f32::from(sa_byte) / 255.0) * quad.tint.a * shape_cov * clip_cov * opacity;
                Self::blend_at_offset(
                    &mut self.rgba8,
                    base,
                    sr,
                    sg,
                    sb,
                    lin_f32_to_u16(eff_a),
                    luts,
                );
            }
        }
    }
}

/// Software renderer writing directly into a single sRGB RGBA8 buffer (`4 B/px`) with exact
/// 16-bit linear-light blending via L1-cached LUTs and zero per-frame allocations.
#[derive(Debug)]
pub struct CpuRenderer {
    canvas: CpuCanvas,
    textures: HashMap<TextureId, CpuTexture>,
    next_texture_id: u32,
    clip_stack: Vec<(Rect, Corners)>,
    transform_stack: Vec<Transform2D>,
    opacity_stack: Vec<f32>,
}

impl CpuRenderer {
    pub fn new(physical_width: u32, physical_height: u32, scale_factor: f32) -> Self {
        Self {
            canvas: CpuCanvas::new(physical_width, physical_height, scale_factor),
            textures: HashMap::new(),
            next_texture_id: 1,
            clip_stack: Vec::with_capacity(16),
            transform_stack: Vec::with_capacity(16),
            opacity_stack: Vec::with_capacity(16),
        }
    }

    pub fn width(&self) -> u32 {
        self.canvas.width
    }

    pub fn height(&self) -> u32 {
        self.canvas.height
    }

    /// Returns the rendered sRGB RGBA8 pixel buffer (`width * height * 4` bytes).
    pub fn pixels_rgba8(&self) -> &[u8] {
        &self.canvas.rgba8
    }

    /// Reads back a single sRGB RGBA8 pixel at `(x, y)` (for visual assertions in tests).
    pub fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (self.canvas.width as usize) + (x as usize)) * 4;
        [
            self.canvas.rgba8[idx],
            self.canvas.rgba8[idx + 1],
            self.canvas.rgba8[idx + 2],
            self.canvas.rgba8[idx + 3],
        ]
    }

    /// Saves the current frame as a PNG image for visual inspection or snapshot baselines.
    pub fn save_png(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let file = File::create(path)?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, self.canvas.width, self.canvas.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder
            .write_header()
            .map_err(|e| io::Error::other(e.to_string()))?;
        png_writer
            .write_image_data(&self.canvas.rgba8)
            .map_err(|e| io::Error::other(e.to_string()))
    }
}

impl RenderBackend for CpuRenderer {
    fn resize(&mut self, physical_size: Size, scale_factor: f32) {
        let w = (physical_size.width.round() as u32).max(1);
        let h = (physical_size.height.round() as u32).max(1);
        self.canvas.scale_factor = scale_factor.max(0.5);
        if w != self.canvas.width || h != self.canvas.height {
            self.canvas.width = w;
            self.canvas.height = h;
            self.canvas.rgba8.resize((w as usize) * (h as usize) * 4, 0);
        }
    }

    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        width: u32,
        height: u32,
        format: PixelFormat,
        pixels: &[u8],
    ) -> TextureId {
        let tid = id.unwrap_or_else(|| {
            let raw = self.next_texture_id.max(1);
            self.next_texture_id = raw.saturating_add(1);
            TextureId(NonZeroU32::new(raw).unwrap_or(NonZeroU32::MIN))
        });
        if let Some(existing) = self.textures.get_mut(&tid) {
            existing.width = width.max(1);
            existing.height = height.max(1);
            existing.format = format;
            existing.pixels.clear();
            existing.pixels.extend_from_slice(pixels);
        } else {
            self.textures.insert(
                tid,
                CpuTexture {
                    width: width.max(1),
                    height: height.max(1),
                    format,
                    pixels: pixels.to_vec(),
                },
            );
        }
        tid
    }

    fn upload_texture_subrect(
        &mut self,
        id: TextureId,
        atlas_width: u32,
        atlas_height: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        format: PixelFormat,
        atlas_pixels: &[u8],
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let Some(existing) = self.textures.get_mut(&id) else {
            let _ = self.upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels);
            return;
        };
        if existing.width != atlas_width
            || existing.height != atlas_height
            || existing.format != format
            || x.saturating_add(width) > atlas_width
            || y.saturating_add(height) > atlas_height
        {
            let _ = self.upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels);
            return;
        }
        let bpp: usize = match format {
            PixelFormat::R8 | PixelFormat::Nv12 => 1,
            PixelFormat::Rgba8 => 4,
        };
        let row_bytes = (width as usize) * bpp;
        let stride = (atlas_width as usize) * bpp;
        for row in 0..(height as usize) {
            let off = ((y as usize) + row) * stride + (x as usize) * bpp;
            if off + row_bytes <= atlas_pixels.len() && off + row_bytes <= existing.pixels.len() {
                existing.pixels[off..off + row_bytes]
                    .copy_from_slice(&atlas_pixels[off..off + row_bytes]);
            }
        }
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        let start = Instant::now();
        let full_clip = Rect::new(
            0.0,
            0.0,
            self.canvas.width as f32,
            self.canvas.height as f32,
        );
        // Skip redundant full-frame clear when the first command is an opaque full-viewport quad.
        let skip_clear = matches!(
            list.commands.first(),
            Some(RenderCmd::Quad {
                bounds,
                corners,
                fill,
                border: None,
            }) if match *fill {
                    QuadFill::Solid(c) => c.a >= 0.999,
                    QuadFill::Gradient(gid) => list
                        .gradient(gid)
                        .is_some_and(|g| g.color_start.a >= 0.999 && g.color_end.a >= 0.999),
                }
                && corners.max_radius() <= 0.01
                && bounds.left() <= 0.0
                && bounds.top() <= 0.0
                && bounds.right() * self.canvas.scale_factor >= full_clip.width() - 0.5
                && bounds.bottom() * self.canvas.scale_factor >= full_clip.height() - 0.5
        );
        if !skip_clear {
            self.canvas.clear(list.clear_color);
        }

        self.clip_stack.clear();
        self.clip_stack.push((full_clip, Corners::ZERO));
        self.transform_stack.clear();
        self.transform_stack.push(Transform2D::IDENTITY);
        self.opacity_stack.clear();
        self.opacity_stack.push(1.0_f32);
        let mut instances = 0_u32;

        for (cmd_idx, cmd) in list.commands.iter().enumerate() {
            let (clip_rect, clip_corners) = *self.clip_stack.last().expect("clip stack");
            let transform = *self.transform_stack.last().expect("transform stack");
            let opacity = *self.opacity_stack.last().expect("opacity stack");

            match *cmd {
                RenderCmd::PushClip { rect, corners } => {
                    let phys = transform
                        .transform_rect_bbox(rect)
                        .scale(self.canvas.scale_factor);
                    let next_rect = clip_rect.intersection(phys);
                    self.clip_stack
                        .push((next_rect, corners.scale(self.canvas.scale_factor)));
                }
                RenderCmd::PopClip => {
                    if self.clip_stack.len() > 1 {
                        self.clip_stack.pop();
                    }
                }
                RenderCmd::PushTransform(t) => {
                    self.transform_stack.push(transform.then(t));
                }
                RenderCmd::PopTransform => {
                    if self.transform_stack.len() > 1 {
                        self.transform_stack.pop();
                    }
                }
                RenderCmd::PushOpacity(a) => {
                    self.opacity_stack.push((opacity * a).clamp(0.0, 1.0));
                }
                RenderCmd::PopOpacity => {
                    if self.opacity_stack.len() > 1 {
                        self.opacity_stack.pop();
                    }
                }
                RenderCmd::Quad {
                    bounds,
                    corners,
                    fill,
                    border,
                } => {
                    let (solid, grad) = match fill {
                        QuadFill::Solid(c) => (Some(c), None),
                        QuadFill::Gradient(gid) => (None, list.gradient(gid)),
                    };
                    let (bc, bw) = border
                        .and_then(|bid| list.border(bid))
                        .map_or((Color::TRANSPARENT, 0.0), |bd| (bd.color, bd.width));
                    self.canvas.draw_quad(
                        bounds,
                        corners,
                        solid,
                        grad,
                        bc,
                        bw,
                        clip_rect,
                        clip_corners,
                        opacity,
                        transform,
                    );
                    instances += 1;
                }
                RenderCmd::Shadow(sh_id) => {
                    if let Some(shadow) = list.shadow(sh_id) {
                        // Look ahead 1 command: if immediately followed by an opaque solid Quad
                        // (e.g. a card painted over its shadow), skip blending inside the card interior!
                        let occluder = if opacity >= 0.999 {
                            match list.commands.get(cmd_idx + 1) {
                                Some(RenderCmd::Quad {
                                    bounds,
                                    corners,
                                    fill: QuadFill::Solid(c),
                                    ..
                                }) if c.a >= 0.999 => {
                                    let s = self.canvas.scale_factor;
                                    let pb = transform.transform_rect_bbox(*bounds).scale(s);
                                    let r = corners.scale(s).clamp_to_size(pb.size).max_radius();
                                    let inset = (r + 1.5).ceil();
                                    let ox0 = ((pb.left() + inset).ceil() as i32).max(0) as usize;
                                    let oy0 = ((pb.top() + inset).ceil() as i32).max(0) as usize;
                                    let ox1 = ((pb.right() - inset).floor() as i32)
                                        .min(self.canvas.width as i32)
                                        .max(0)
                                        as usize;
                                    let oy1 = ((pb.bottom() - inset).floor() as i32)
                                        .min(self.canvas.height as i32)
                                        .max(0)
                                        as usize;
                                    (ox0 < ox1 && oy0 < oy1).then_some((ox0, oy0, ox1, oy1))
                                }
                                _ => None,
                            }
                        } else {
                            None
                        };
                        self.canvas.draw_shadow(
                            shadow,
                            occluder,
                            clip_rect,
                            clip_corners,
                            opacity,
                            transform,
                        );
                        instances += 1;
                    }
                }
                RenderCmd::BackdropBlur(blur) => {
                    self.canvas.draw_backdrop_blur(
                        blur,
                        clip_rect,
                        clip_corners,
                        opacity,
                        transform,
                    );
                    instances += 1;
                }
                RenderCmd::TexturedQuad {
                    bounds,
                    uv,
                    tint,
                    texture,
                    corners,
                    is_alpha_mask,
                } => {
                    if let Some(tex) = self.textures.get(&texture) {
                        let tq = TexturedQuad {
                            bounds,
                            uv,
                            texture,
                            tint,
                            corners: corners.map_or(Corners::ZERO, |cid| list.corners(cid)),
                            is_alpha_mask,
                        };
                        self.canvas.draw_textured(
                            tex,
                            tq,
                            clip_rect,
                            clip_corners,
                            opacity,
                            transform,
                        );
                        instances += 1;
                    }
                }
                RenderCmd::ExternalVideo { .. } | RenderCmd::CustomShader(_) => {
                    // External video & custom SPIR-V shader passes are GPU-only commands.
                }
            }
        }

        Ok(FrameStats {
            draw_calls: 1,
            instances,
            cpu_time_us: start.elapsed().as_micros() as u64,
            gpu_time_us: 0,
            fence_wait_us: 0,
        })
    }
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: Corners) -> f32 {
    let rad = if px > 0.0 {
        if py > 0.0 {
            r.bottom_right
        } else {
            r.top_right
        }
    } else if py > 0.0 {
        r.bottom_left
    } else {
        r.top_left
    };
    let qx = px.abs() - hx + rad;
    let qy = py.abs() - hy + rad;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    qx.max(qy).min(0.0) + (ox * ox + oy * oy).sqrt() - rad
}

#[inline]
fn clip_coverage(fx: f32, fy: f32, center: Point, half: (f32, f32), corners: Corners) -> f32 {
    if corners.max_radius() <= 0.01 {
        return 1.0;
    }
    let d = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
    (0.5 - d).clamp(0.0, 1.0)
}

#[inline]
fn erf_approx(x: f32) -> f32 {
    let s = x.signum();
    let a = x.abs();
    let t = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * (a * a)) * a) * a;
    let t2 = t * t;
    s - s / (t2 * t2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Brush, Quad};

    #[test]
    fn cpu_renderer_draws_rounded_quad_shadow_blur_and_gradient() {
        let mut renderer = CpuRenderer::new(160, 120, 1.0);
        let mut list = DisplayList::default();
        list.clear(Color::from_hex(0x0010_141E));
        list.push_shadow(BoxShadow {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            color: Color::BLACK.with_alpha(0.6),
            blur_radius: 12.0,
            spread: 0.0,
            offset: Point::new(0.0, 4.0),
        });
        list.push_quad(Quad {
            bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
            corners: Corners::all(16.0),
            fill: Brush::linear_gradient(
                Point::new(24.0, 24.0),
                Point::new(136.0, 96.0),
                Color::oklch(0.65, 0.18, 250.0),
                Color::oklch(0.70, 0.17, 175.0),
            ),
            border_color: Color::WHITE.with_alpha(0.4),
            border_width: 0.0,
        });
        list.push_backdrop_blur(BackdropBlur {
            bounds: Rect::new(40.0, 40.0, 80.0, 40.0),
            corners: Corners::all(10.0),
            radius: 6.0,
            tint: Color::WHITE.with_alpha(0.15),
        });

        let stats = renderer.render(&list).expect("cpu render");
        assert_eq!(stats.instances, 3);

        let bg = renderer.pixel_at(2, 2);
        let card = renderer.pixel_at(80, 60);
        assert_ne!(bg, card);
        assert_eq!(card[3], 255);
    }
}
