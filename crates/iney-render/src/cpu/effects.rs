//! `OKLab` linear gradients, O(1)-radius row-major sliding-window backdrop blur, and R8/RGBA8
//! glyph & image blitting for [`CpuCanvas`].

use iney_math::{Corners, Rect, Transform2D};

use crate::{BackdropBlur, LinearGradient, PixelFormat, TexturedQuad};

use super::sdf::{clip_coverage, sd_rounded_box};
use super::{
    ColorLuts, CpuCanvas, CpuTexture, clip_pixel_bounds, color_luts, lin_f32_to_u16, lin16_to_srgb8,
};

/// Returns `true` only when `visible` actually overlaps one of the 4 rounded corners of `clip_rect`.
#[inline]
pub(super) fn needs_rounded_clip(visible: Rect, clip_rect: Rect, clip_corners: Corners) -> bool {
    let max_r = clip_corners.max_radius();
    if max_r <= 0.01 {
        return false;
    }
    let margin = max_r + 1.0;
    let in_horiz_strip = visible.left() >= clip_rect.left() + margin
        && visible.right() <= clip_rect.right() - margin;
    let in_vert_strip = visible.top() >= clip_rect.top() + margin
        && visible.bottom() <= clip_rect.bottom() - margin;
    !(in_horiz_strip || in_vert_strip)
}

/// Exact fixed-point reciprocals for sliding-window blur divisors `1..=49` (`rad <= 24`):
/// `((u64::from(sum) * BLUR_RECIP[cnt]) >> 32) as u32` replaces 16 runtime `udiv`s per pixel!
const BLUR_RECIP: [u64; 50] = {
    let mut table = [0_u64; 50];
    let mut i = 1_usize;
    while i < 50 {
        table[i] = (1_u64 << 32).div_ceil(i as u64);
        i += 1;
    }
    table
};

impl CpuCanvas {
    /// Rasterizes an `OKLab` linear gradient quad using a precomputed 512-entry ramp LUT.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_gradient_quad(
        &mut self,
        bounds: Rect,
        corners: Corners,
        g: LinearGradient,
        has_border: bool,
        clip_rect: Rect,
        clip_corners: Corners,
        has_clip_radius: bool,
        opacity: f32,
        transform: Transform2D,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        luts: &ColorLuts,
    ) {
        const GRAD_STEPS: usize = 512;
        const GRAD_MAX_F: f32 = (GRAD_STEPS - 1) as f32;

        let s = self.scale_factor;
        let max_r = corners.max_radius();
        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let w_usize = self.width as usize;

        let gs = transform.transform_point(g.start);
        let ge = transform.transform_point(g.end);
        let gsx = gs.x * s;
        let gsy = gs.y * s;
        let dx = (ge.x - gs.x) * s;
        let dy = (ge.y - gs.y) * s;
        let inv_denom = 1.0 / (dx * dx + dy * dy).max(1e-5);

        // Convert gradient endpoints to OKLab ONCE (6 `cbrt` instead of 3,072!).
        let lab_start = g.color_start.to_oklab();
        let lab_end = g.color_end.to_oklab();
        let grad_opaque = opacity >= 0.999 && g.color_start.a >= 0.999 && g.color_end.a >= 0.999;

        // Ultra-fast scanline loop for opaque unrounded borderless gradients without rounded clip.
        if grad_opaque && !has_clip_radius && max_r <= 0.01 && !has_border {
            let ix0 = (bounds.left().ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let iy0 = (bounds.top().ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let ix1 = (bounds.right().floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let iy1 = (bounds.bottom().floor() as i32).clamp(y0 as i32, y1 as i32) as usize;
            if ix0 == x0 && iy0 == y0 && ix1 == x1 && iy1 == y1 {
                let mut srgb_lut = [[0_u8; 4]; GRAD_STEPS];
                for (i, slot) in srgb_lut.iter_mut().enumerate() {
                    let c = lab_start
                        .lerp(lab_end, (i as f32) / GRAD_MAX_F)
                        .to_color_gamut_mapped();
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
                        let idx =
                            ((t_scaled + 0.5).clamp(0.0, GRAD_MAX_F) as usize).min(GRAD_STEPS - 1);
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
            let c = lab_start
                .lerp(lab_end, (i as f32) / GRAD_MAX_F)
                .to_color_gamut_mapped();
            *slot = [
                lin_f32_to_u16(c.r),
                lin_f32_to_u16(c.g),
                lin_f32_to_u16(c.b),
                lin_f32_to_u16(c.a * opacity),
            ];
        }
        let dt_x = dx * inv_denom * GRAD_MAX_F;
        let x0_f = (x0 as f32) + 0.5 - gsx;

        // Flat-interior split when not rounded-clipped: skip `sd_rounded_box` + `sqrt` on interior pixels!
        let (in_top, in_bot, in_left, in_right) = if has_clip_radius {
            (y1, y0, x1, x0)
        } else {
            let inset_y = (max_r + 1.0).ceil();
            let it = ((bounds.top() + inset_y).ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let ib =
                ((bounds.bottom() - inset_y).floor() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let il = ((bounds.left() + 1.0).ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let ir = ((bounds.right() - 1.0).floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
            (it, ib, il, ir)
        };

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            let mut t_scaled = (x0_f * dx + (fy - gsy) * dy) * inv_denom * GRAD_MAX_F;
            let is_interior_row =
                !has_clip_radius && py >= in_top && py < in_bot && in_left < in_right;
            let row_base = py * w_usize;
            for px in x0..x1 {
                let idx = ((t_scaled + 0.5).clamp(0.0, GRAD_MAX_F) as usize).min(GRAD_STEPS - 1);
                t_scaled += dt_x;
                let [sr, sg, sb, sa_base] = lin_lut[idx];

                if is_interior_row && px >= in_left && px < in_right {
                    if sa_base > 32 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            (row_base + px) * 4,
                            sr,
                            sg,
                            sb,
                            sa_base,
                            luts,
                        );
                    }
                    continue;
                }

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
                let cov = lin_f32_to_u16(fill_cov * clip_cov);
                let sa = (sa_base * cov + 32768) >> 16;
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
        }
    }

    pub(super) fn draw_backdrop_blur(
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
        let Some((x0, y0, x1, y1)) = clip_pixel_bounds(visible, self.width, self.height) else {
            return;
        };
        let rw = x1 - x0;
        let rh = y1 - y0;

        let luts = color_luts();
        let len = rw * rh;
        self.blur_a.resize(len, [0; 3]);
        self.blur_b.resize(len, [0; 3]);
        self.blur_col_sums.resize(rw, [0; 3]);
        let w_usize = self.width as usize;

        // Gather region into linear u16 RGB scratch (skipping unused alpha channel).
        for row in 0..rh {
            let dst_row = &mut self.blur_a[row * rw..(row + 1) * rw];
            let src_start = ((y0 + row) * w_usize + x0) * 4;
            let src_px = self.rgba8[src_start..src_start + rw * 4].as_chunks::<4>().0;
            for (dst, px) in dst_row.iter_mut().zip(src_px.iter()) {
                *dst = [
                    u32::from(luts.srgb_to_lin16[px[0] as usize]),
                    u32::from(luts.srgb_to_lin16[px[1] as usize]),
                    u32::from(luts.srgb_to_lin16[px[2] as usize]),
                ];
            }
        }

        // O(rw * rh) row-major sliding-window 2-iteration separable box blur with reciprocal
        // multiply-shift (zero column-major cache thrashing, zero runtime integer divisions!).
        let init_v_hi = rad.min(rh - 1);
        for _ in 0..2 {
            // Horizontal pass: blur_a -> blur_b.
            for row in 0..rh {
                let row_off = row * rw;
                let src = &self.blur_a[row_off..row_off + rw];
                let dst = &mut self.blur_b[row_off..row_off + rw];
                let mut sum = [0_u32; 3];
                let init_hi = rad.min(rw - 1);
                for p in &src[..=init_hi] {
                    sum[0] += p[0];
                    sum[1] += p[1];
                    sum[2] += p[2];
                }
                for (col, out_cell) in dst.iter_mut().enumerate().take(rw) {
                    let lo = col.saturating_sub(rad);
                    let hi = (col + rad).min(rw - 1);
                    let recip = BLUR_RECIP[hi - lo + 1];
                    *out_cell = [
                        ((u64::from(sum[0]) * recip) >> 32) as u32,
                        ((u64::from(sum[1]) * recip) >> 32) as u32,
                        ((u64::from(sum[2]) * recip) >> 32) as u32,
                    ];
                    if col >= rad {
                        let out_p = src[lo];
                        sum[0] -= out_p[0];
                        sum[1] -= out_p[1];
                        sum[2] -= out_p[2];
                    }
                    let next_in = col + rad + 1;
                    if next_in < rw {
                        let in_p = src[next_in];
                        sum[0] += in_p[0];
                        sum[1] += in_p[1];
                        sum[2] += in_p[2];
                    }
                }
            }

            // Row-major vertical pass: blur_b -> blur_a using streaming `blur_col_sums[0..rw]`.
            self.blur_col_sums[..rw].fill([0; 3]);
            for k in 0..=init_v_hi {
                let src_row = &self.blur_b[k * rw..(k + 1) * rw];
                for (acc, p) in self.blur_col_sums[..rw].iter_mut().zip(src_row.iter()) {
                    acc[0] += p[0];
                    acc[1] += p[1];
                    acc[2] += p[2];
                }
            }
            for row in 0..rh {
                let lo = row.saturating_sub(rad);
                let hi = (row + rad).min(rh - 1);
                let recip = BLUR_RECIP[hi - lo + 1];
                let dst_row = &mut self.blur_a[row * rw..(row + 1) * rw];
                for (dst, acc) in dst_row.iter_mut().zip(self.blur_col_sums[..rw].iter()) {
                    *dst = [
                        ((u64::from(acc[0]) * recip) >> 32) as u32,
                        ((u64::from(acc[1]) * recip) >> 32) as u32,
                        ((u64::from(acc[2]) * recip) >> 32) as u32,
                    ];
                }
                if row >= rad {
                    let out_row = &self.blur_b[lo * rw..(lo + 1) * rw];
                    for (acc, p) in self.blur_col_sums[..rw].iter_mut().zip(out_row.iter()) {
                        acc[0] -= p[0];
                        acc[1] -= p[1];
                        acc[2] -= p[2];
                    }
                }
                let next_in = row + rad + 1;
                if next_in < rh {
                    let in_row = &self.blur_b[next_in * rw..(next_in + 1) * rw];
                    for (acc, p) in self.blur_col_sums[..rw].iter_mut().zip(in_row.iter()) {
                        acc[0] += p[0];
                        acc[1] += p[1];
                        acc[2] += p[2];
                    }
                }
            }
        }

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let has_clip_radius = needs_rounded_clip(visible, clip_rect, clip_corners);
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let tint_a = lin_f32_to_u16(blur.tint.a);
        let inv_t = 65535 - tint_a;
        let tint_pre = [
            lin_f32_to_u16(blur.tint.r) * tint_a + 32768,
            lin_f32_to_u16(blur.tint.g) * tint_a + 32768,
            lin_f32_to_u16(blur.tint.b) * tint_a + 32768,
        ];

        // Flat-interior opaque split: write tinted blurred sRGB directly without `sd_rounded_box`/`sqrt`.
        let max_r = corners.max_radius();
        let opaque_interior = !has_clip_radius && opacity >= 0.999;
        let (in_top, in_bot, in_left, in_right) = if opaque_interior {
            let inset_y = (max_r + 1.0).ceil();
            let it = ((bounds.top() + inset_y).ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let ib =
                ((bounds.bottom() - inset_y).floor() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let il = ((bounds.left() + 1.0).ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let ir = ((bounds.right() - 1.0).floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
            (it, ib, il, ir)
        } else {
            (y1, y0, x1, x0)
        };

        for row in 0..rh {
            let py = y0 + row;
            let fy = (py as f32) + 0.5;
            let dy = fy - center.y;
            let row_base = py * w_usize;
            let blur_row = &self.blur_a[row * rw..(row + 1) * rw];

            if opaque_interior && py >= in_top && py < in_bot && in_left < in_right {
                // Left edge (if any)
                for (col, b) in blur_row.iter().enumerate().take(in_left - x0) {
                    let px = x0 + col;
                    let dist =
                        sd_rounded_box((px as f32) + 0.5 - center.x, dy, half.0, half.1, corners);
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    if cov > 0.001 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            (row_base + px) * 4,
                            (b[0] * inv_t + tint_pre[0]) >> 16,
                            (b[1] * inv_t + tint_pre[1]) >> 16,
                            (b[2] * inv_t + tint_pre[2]) >> 16,
                            lin_f32_to_u16(cov),
                            luts,
                        );
                    }
                }
                // Flat interior: direct sRGB store, zero SDF/sqrt, zero alpha blending!
                let dst_start = (row_base + in_left) * 4;
                let dst_end = (row_base + in_right) * 4;
                let dst_px = self.rgba8[dst_start..dst_end].as_chunks_mut::<4>().0;
                for (dst, b) in dst_px
                    .iter_mut()
                    .zip(&blur_row[in_left - x0..in_right - x0])
                {
                    *dst = [
                        lin16_to_srgb8(luts, (b[0] * inv_t + tint_pre[0]) >> 16),
                        lin16_to_srgb8(luts, (b[1] * inv_t + tint_pre[1]) >> 16),
                        lin16_to_srgb8(luts, (b[2] * inv_t + tint_pre[2]) >> 16),
                        255,
                    ];
                }
                // Right edge (if any)
                for (col, b) in blur_row.iter().enumerate().take(rw).skip(in_right - x0) {
                    let px = x0 + col;
                    let dist =
                        sd_rounded_box((px as f32) + 0.5 - center.x, dy, half.0, half.1, corners);
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    if cov > 0.001 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            (row_base + px) * 4,
                            (b[0] * inv_t + tint_pre[0]) >> 16,
                            (b[1] * inv_t + tint_pre[1]) >> 16,
                            (b[2] * inv_t + tint_pre[2]) >> 16,
                            lin_f32_to_u16(cov),
                            luts,
                        );
                    }
                }
                continue;
            }

            for (col, b) in blur_row.iter().enumerate() {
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
                let mr = (b[0] * inv_t + tint_pre[0]) >> 16;
                let mg = (b[1] * inv_t + tint_pre[1]) >> 16;
                let mb = (b[2] * inv_t + tint_pre[2]) >> 16;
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

    pub(super) fn draw_textured(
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

        let Some((x0, y0, x1, y1)) = clip_pixel_bounds(visible, self.width, self.height) else {
            return;
        };

        let is_alpha = quad.is_alpha_mask || tex.format == PixelFormat::R8;
        let tex_w = tex.width as usize;
        let tex_h = tex.height as usize;
        let bpp = if is_alpha { 1_usize } else { 4_usize };
        let Some(min_tex_bytes) = tex_w.checked_mul(tex_h).and_then(|n| n.checked_mul(bpp)) else {
            return;
        };
        if tex.pixels.len() < min_tex_bytes {
            return;
        }

        let luts = color_luts();
        let max_col = (tex.width as i32) - 1;
        let max_row = (tex.height as i32) - 1;
        let has_clip_radius = needs_rounded_clip(visible, clip_rect, clip_corners);
        let has_shape_radius = corners.max_radius() > 0.01;
        let w_usize = self.width as usize;
        let u_step = quad.uv.width() * (tex.width as f32) / bounds.width();
        let v_step = quad.uv.height() * (tex.height as f32) / bounds.height();
        let u_origin = quad.uv.left() * (tex.width as f32);
        let v_origin = quad.uv.top() * (tex.height as f32);

        // Ultra-fast glyph blitting path (99% of textured quads): 8-slot cached 256-entry gamma LUT
        // borrowed in place (zero 512B stack copy, zero `powf()` per glyph!), zero SDF.
        if is_alpha {
            let lum = quad.tint.relative_luminance().clamp(0.0, 1.0);
            let lut_slot = self.glyph_lut_slot(lum);
            let Self {
                rgba8, glyph_luts, ..
            } = self;
            let gamma_lut = &glyph_luts[lut_slot];
            let sr = lin_f32_to_u16(quad.tint.r);
            let sg = lin_f32_to_u16(quad.tint.g);
            let sb = lin_f32_to_u16(quad.tint.b);
            let tint_a = lin_f32_to_u16(quad.tint.a * opacity);

            if !has_clip_radius && !has_shape_radius {
                // Direct 1:1 integer texel copy path (zero per-pixel float math for snapped UI glyphs!).
                let u_start = u_origin + ((x0 as f32) + 0.5 - bounds.left());
                let v_start = v_origin + ((y0 as f32) + 0.5 - bounds.top());
                let is_one_to_one = (u_step - 1.0).abs() < 1e-3
                    && (v_step - 1.0).abs() < 1e-3
                    && u_start >= 0.0
                    && v_start >= 0.0;
                if is_one_to_one {
                    let src_col = (u_start.floor() as i32).clamp(0, max_col) as usize;
                    let src_row = (v_start.floor() as i32).clamp(0, max_row) as usize;
                    let span_w = (x1 - x0).min(tex_w.saturating_sub(src_col));
                    let span_h = (y1 - y0).min(tex_h.saturating_sub(src_row));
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
                            Self::blend_at_offset(rgba8, (fb_row + dx) * 4, sr, sg, sb, sa, luts);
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
                        Self::blend_at_offset(rgba8, (fb_row + px) * 4, sr, sg, sb, sa, luts);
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
                    Self::blend_at_offset(rgba8, (fb_row + px) * 4, sr, sg, sb, sa, luts);
                }
            }
            return;
        }

        // Full RGBA8 image/video/emoji/icon blitting.
        let tint_is_white = (quad.tint.r - 1.0).abs() < 1e-3
            && (quad.tint.g - 1.0).abs() < 1e-3
            && (quad.tint.b - 1.0).abs() < 1e-3;
        let tr = lin_f32_to_u16(quad.tint.r);
        let tg = lin_f32_to_u16(quad.tint.g);
        let tb = lin_f32_to_u16(quad.tint.b);

        // 1:1 integer RGBA8 fast path (icons, crisp canvases, unscaled images without rounding).
        if !has_clip_radius && !has_shape_radius && tint_is_white {
            let u_start = u_origin + ((x0 as f32) + 0.5 - bounds.left());
            let v_start = v_origin + ((y0 as f32) + 0.5 - bounds.top());
            if (u_step - 1.0).abs() < 1e-3
                && (v_step - 1.0).abs() < 1e-3
                && u_start >= 0.0
                && v_start >= 0.0
            {
                let src_col = (u_start.floor() as i32).clamp(0, max_col) as usize;
                let src_row = (v_start.floor() as i32).clamp(0, max_row) as usize;
                let span_w = (x1 - x0).min(tex_w.saturating_sub(src_col));
                let span_h = (y1 - y0).min(tex_h.saturating_sub(src_row));
                let alpha_scale = lin_f32_to_u16(quad.tint.a * opacity);
                let full_opacity = alpha_scale >= 65472;
                for row in 0..span_h {
                    let src_off = ((src_row + row) * tex_w + src_col) * 4;
                    let src_px = tex.pixels[src_off..src_off + span_w * 4].as_chunks::<4>().0;
                    let dst_off = ((y0 + row) * w_usize + x0) * 4;
                    let dst_px = self.rgba8[dst_off..dst_off + span_w * 4]
                        .as_chunks_mut::<4>()
                        .0;
                    for (dst, spx) in dst_px.iter_mut().zip(src_px.iter()) {
                        let sa_byte = spx[3];
                        if sa_byte == 0 {
                            continue;
                        }
                        if sa_byte == 255 && full_opacity {
                            *dst = *spx;
                            continue;
                        }
                        let sr = u32::from(luts.srgb_to_lin16[spx[0] as usize]);
                        let sg = u32::from(luts.srgb_to_lin16[spx[1] as usize]);
                        let sb = u32::from(luts.srgb_to_lin16[spx[2] as usize]);
                        let sa = ((u32::from(sa_byte) * 257) * alpha_scale + 32768) >> 16;
                        Self::blend_at_offset(dst, 0, sr, sg, sb, sa, luts);
                    }
                }
                return;
            }
        }

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();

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
