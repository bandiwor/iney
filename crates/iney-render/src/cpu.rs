//! Deterministic CPU / headless software renderer implementing `RenderBackend`.
//!
//! Renders the exact same `DisplayList` math (linear-light compositing, SDF rounded rectangles,
//! `OKLab` linear gradients, analytical `erf` Gaussian shadows, bounded backdrop blur, and glyph
//! atlases) as the Vulkan 1.3+ GPU backend. Powers both `wl_shm` fallback and instant headless
//! visual-regression tests in CI.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter};
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Instant;

use iney_math::{Color, Corners, Point, Rect, Size, Transform2D};

use crate::{
    BackdropBlur, BoxShadow, DisplayList, FrameStats, LinearGradient, PixelFormat, QuadFill,
    RenderBackend, RenderCmd, TextureId, TexturedQuad,
};

#[derive(Debug, Clone)]
struct CpuTexture {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
}

/// Software renderer writing into an internal linear-f32 canvas and converting to sRGB RGBA8.
#[derive(Debug)]
pub struct CpuRenderer {
    width: u32,
    height: u32,
    scale_factor: f32,
    linear_fb: Vec<[f32; 4]>,
    rgba8_out: Vec<u8>,
    textures: HashMap<TextureId, CpuTexture>,
    next_texture_id: u32,
}

impl CpuRenderer {
    pub fn new(physical_width: u32, physical_height: u32, scale_factor: f32) -> Self {
        let w = physical_width.max(1);
        let h = physical_height.max(1);
        let count = (w as usize) * (h as usize);
        Self {
            width: w,
            height: h,
            scale_factor: scale_factor.max(0.5),
            linear_fb: vec![[0.0; 4]; count],
            rgba8_out: vec![0_u8; count * 4],
            textures: HashMap::new(),
            next_texture_id: 1,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the rendered sRGB RGBA8 pixel buffer (`width * height * 4` bytes).
    pub fn pixels_rgba8(&self) -> &[u8] {
        &self.rgba8_out
    }

    /// Reads back a single sRGB RGBA8 pixel at `(x, y)` (for visual assertions in tests).
    pub fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.rgba8_out[idx],
            self.rgba8_out[idx + 1],
            self.rgba8_out[idx + 2],
            self.rgba8_out[idx + 3],
        ]
    }

    /// Saves the current frame as a PNG image for visual inspection or snapshot baselines.
    pub fn save_png(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let file = File::create(path)?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder
            .write_header()
            .map_err(|e| io::Error::other(e.to_string()))?;
        png_writer
            .write_image_data(&self.rgba8_out)
            .map_err(|e| io::Error::other(e.to_string()))
    }

    fn blend_pixel(&mut self, px: usize, py: usize, premul: [f32; 4]) {
        let a = premul[3];
        if a <= 0.0005 {
            return;
        }
        let idx = py * (self.width as usize) + px;
        let dst = &mut self.linear_fb[idx];
        let inv = 1.0 - a;
        dst[0] = premul[0] + dst[0] * inv;
        dst[1] = premul[1] + dst[1] * inv;
        dst[2] = premul[2] + dst[2] * inv;
        dst[3] = a + dst[3] * inv;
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

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                if clip_cov <= 0.001 {
                    continue;
                }

                let dist = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                if fill_cov <= 0.001 {
                    continue;
                }

                let fill = if let Some(c) = solid_fill {
                    c
                } else if let Some(g) = grad_fill {
                    let gs = transform.transform_point(g.start);
                    let ge = transform.transform_point(g.end);
                    let dx = (ge.x - gs.x) * s;
                    let dy = (ge.y - gs.y) * s;
                    let denom = (dx * dx + dy * dy).max(1e-5);
                    let t = (((fx - gs.x * s) * dx + (fy - gs.y * s) * dy) / denom).clamp(0.0, 1.0);
                    g.color_start.mix_oklab(g.color_end, t)
                } else {
                    Color::TRANSPARENT
                };

                let mut premul = if bw > 0.01 && solid_fill.is_some() {
                    let inner_cov = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                    let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                    let pf = [
                        fill.r * fill.a * inner_cov,
                        fill.g * fill.a * inner_cov,
                        fill.b * fill.a * inner_cov,
                        fill.a * inner_cov,
                    ];
                    let pb = [
                        border_color.r * border_color.a * border_cov,
                        border_color.g * border_color.a * border_cov,
                        border_color.b * border_color.a * border_cov,
                        border_color.a * border_cov,
                    ];
                    let inv_b = 1.0 - pb[3];
                    [
                        pb[0] + pf[0] * inv_b,
                        pb[1] + pf[1] * inv_b,
                        pb[2] + pf[2] * inv_b,
                        pb[3] + pf[3] * inv_b,
                    ]
                } else {
                    let a = fill.a * fill_cov;
                    [fill.r * a, fill.g * a, fill.b * a, a]
                };

                let factor = clip_cov * opacity;
                for c in &mut premul {
                    *c *= factor;
                }
                self.blend_pixel(px, py, premul);
            }
        }
    }

    fn draw_shadow(
        &mut self,
        shadow: BoxShadow,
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

        let half = (
            bounds.width() * 0.5 + spread,
            bounds.height() * 0.5 + spread,
        );
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let sigma_sqrt2 = blur * 0.5 * core::f32::consts::SQRT_2;

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                if clip_cov <= 0.001 {
                    continue;
                }
                let dist = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                let alpha = (0.5 - 0.5 * erf_approx(dist / sigma_sqrt2)).clamp(0.0, 1.0);
                let a = shadow.color.a * alpha * clip_cov * opacity;
                if a > 0.0005 {
                    self.blend_pixel(
                        px,
                        py,
                        [
                            shadow.color.r * a,
                            shadow.color.g * a,
                            shadow.color.b * a,
                            a,
                        ],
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

        // Fast 2-pass separable box blur over the bounded region (2 iterations approximate Gaussian).
        let mut scratch_a = vec![[0.0_f32; 4]; rw * rh];
        let mut scratch_b = vec![[0.0_f32; 4]; rw * rh];
        for row in 0..rh {
            let src_start = (y0 + row) * (self.width as usize) + x0;
            scratch_a[row * rw..(row + 1) * rw]
                .copy_from_slice(&self.linear_fb[src_start..src_start + rw]);
        }

        for _ in 0..2 {
            // Horizontal pass.
            for row in 0..rh {
                let row_off = row * rw;
                for col in 0..rw {
                    let lo = col.saturating_sub(rad);
                    let hi = (col + rad).min(rw - 1);
                    let mut sum = [0.0_f32; 4];
                    for k in lo..=hi {
                        let px = scratch_a[row_off + k];
                        for c in 0..4 {
                            sum[c] += px[c];
                        }
                    }
                    let inv = 1.0 / ((hi - lo + 1) as f32);
                    scratch_b[row_off + col] =
                        [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
                }
            }
            // Vertical pass.
            for col in 0..rw {
                for row in 0..rh {
                    let lo = row.saturating_sub(rad);
                    let hi = (row + rad).min(rh - 1);
                    let mut sum = [0.0_f32; 4];
                    for k in lo..=hi {
                        let px = scratch_b[k * rw + col];
                        for c in 0..4 {
                            sum[c] += px[c];
                        }
                    }
                    let inv = 1.0 / ((hi - lo + 1) as f32);
                    scratch_a[row * rw + col] =
                        [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
                }
            }
        }

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();

        for row in 0..rh {
            let py = y0 + row;
            let fy = (py as f32) + 0.5;
            for col in 0..rw {
                let px = x0 + col;
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                let dist = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                let cov = (0.5 - dist).clamp(0.0, 1.0) * clip_cov * opacity;
                if cov <= 0.001 {
                    continue;
                }
                let blurred = scratch_a[row * rw + col];
                let t = blur.tint.a;
                let mixed = [
                    blurred[0] * (1.0 - t) + blur.tint.r * t,
                    blurred[1] * (1.0 - t) + blur.tint.g * t,
                    blurred[2] * (1.0 - t) + blur.tint.b * t,
                    1.0,
                ];
                let idx = py * (self.width as usize) + px;
                let pixel = &mut self.linear_fb[idx];
                let inv = 1.0 - cov;
                pixel[0] = mixed[0] * cov + pixel[0] * inv;
                pixel[1] = mixed[1] * cov + pixel[1] * inv;
                pixel[2] = mixed[2] * cov + pixel[2] * inv;
                pixel[3] = cov + pixel[3] * inv;
            }
        }
    }

    fn draw_textured(
        &mut self,
        quad: TexturedQuad,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let Some(tex) = self.textures.get(&quad.texture).cloned() else {
            return;
        };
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

        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();

        let glyph_gamma = if quad.is_alpha_mask || tex.format == PixelFormat::R8 {
            let srgb_lum = quad
                .tint
                .relative_luminance()
                .clamp(0.0, 1.0)
                .powf(1.0 / 2.2);
            0.58 + (1.85 - 0.58) * srgb_lum
        } else {
            1.0
        };

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            let lv = ((fy - bounds.top()) / bounds.height()).clamp(0.0, 1.0);
            let uv_y = quad.uv.top() + lv * quad.uv.height();
            let ty = ((uv_y * (tex.height as f32)).floor() as i32).clamp(0, (tex.height as i32) - 1)
                as usize;

            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                if clip_cov <= 0.001 {
                    continue;
                }
                let shape_cov = if corners.max_radius() > 0.01 {
                    let d = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if shape_cov <= 0.001 {
                    continue;
                }

                let lu = ((fx - bounds.left()) / bounds.width()).clamp(0.0, 1.0);
                let uv_x = quad.uv.left() + lu * quad.uv.width();
                let tx = ((uv_x * (tex.width as f32)).floor() as i32)
                    .clamp(0, (tex.width as i32) - 1) as usize;

                let premul = if quad.is_alpha_mask || tex.format == PixelFormat::R8 {
                    let raw_cov = f32::from(tex.pixels[ty * (tex.width as usize) + tx]) / 255.0;
                    let cov = raw_cov.powf(glyph_gamma);
                    let a = quad.tint.a * cov * shape_cov * clip_cov * opacity;
                    [quad.tint.r * a, quad.tint.g * a, quad.tint.b * a, a]
                } else {
                    let off = (ty * (tex.width as usize) + tx) * 4;
                    let sample = Color::from_rgba8(
                        tex.pixels[off],
                        tex.pixels[off + 1],
                        tex.pixels[off + 2],
                        tex.pixels[off + 3],
                    );
                    let a = sample.a * quad.tint.a * shape_cov * clip_cov * opacity;
                    [
                        sample.r * quad.tint.r * a,
                        sample.g * quad.tint.g * a,
                        sample.b * quad.tint.b * a,
                        a,
                    ]
                };
                self.blend_pixel(px, py, premul);
            }
        }
    }
}

impl RenderBackend for CpuRenderer {
    fn resize(&mut self, physical_size: Size, scale_factor: f32) {
        let w = (physical_size.width.round() as u32).max(1);
        let h = (physical_size.height.round() as u32).max(1);
        self.scale_factor = scale_factor.max(0.5);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            let count = (w as usize) * (h as usize);
            self.linear_fb.resize(count, [0.0; 4]);
            self.rgba8_out.resize(count * 4, 0);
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
        self.textures.insert(
            tid,
            CpuTexture {
                width: width.max(1),
                height: height.max(1),
                format,
                pixels: pixels.to_vec(),
            },
        );
        tid
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        let start = Instant::now();
        let clear = list.clear_color.to_premultiplied_linear();
        self.linear_fb.fill(clear);

        let full_clip = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let mut clip_stack = vec![(full_clip, Corners::ZERO)];
        let mut transform_stack = vec![Transform2D::IDENTITY];
        let mut opacity_stack = vec![1.0_f32];
        let mut instances = 0_u32;

        for cmd in &list.commands {
            let (clip_rect, clip_corners) = *clip_stack.last().expect("clip stack");
            let transform = *transform_stack.last().expect("transform stack");
            let opacity = *opacity_stack.last().expect("opacity stack");

            match *cmd {
                RenderCmd::PushClip { rect, corners } => {
                    let phys = transform.transform_rect_bbox(rect).scale(self.scale_factor);
                    let next_rect = clip_rect.intersection(phys);
                    clip_stack.push((next_rect, corners.scale(self.scale_factor)));
                }
                RenderCmd::PopClip => {
                    if clip_stack.len() > 1 {
                        clip_stack.pop();
                    }
                }
                RenderCmd::PushTransform(t) => {
                    transform_stack.push(transform.then(t));
                }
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
                    self.draw_quad(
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
                        self.draw_shadow(shadow, clip_rect, clip_corners, opacity, transform);
                        instances += 1;
                    }
                }
                RenderCmd::BackdropBlur(blur) => {
                    self.draw_backdrop_blur(blur, clip_rect, clip_corners, opacity, transform);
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
                    let tq = TexturedQuad {
                        bounds,
                        uv,
                        texture,
                        tint,
                        corners: corners.map_or(Corners::ZERO, |cid| list.corners(cid)),
                        is_alpha_mask,
                    };
                    self.draw_textured(tq, clip_rect, clip_corners, opacity, transform);
                    instances += 1;
                }
                RenderCmd::ExternalVideo { .. } => {
                    // Handled by GPU YCbCr sampler or CPU NV12 upload via TexturedQuad.
                }
            }
        }

        // Convert linear premultiplied framebuffer -> sRGB RGBA8 output.
        for (i, &[r, g, b, a]) in self.linear_fb.iter().enumerate() {
            let inv_a = if a > 1e-5 { 1.0 / a } else { 0.0 };
            let srgb = Color::from_linear(r * inv_a, g * inv_a, b * inv_a, a).to_rgba8();
            let base = i * 4;
            self.rgba8_out[base..base + 4].copy_from_slice(&srgb);
        }

        Ok(FrameStats {
            draw_calls: 1,
            instances,
            cpu_time_us: start.elapsed().as_micros() as u64,
            gpu_time_us: 0,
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
    qx.max(qy).min(0.0) + (qx.max(0.0).hypot(qy.max(0.0))) - rad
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
