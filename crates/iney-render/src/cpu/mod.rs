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

mod effects;
mod sdf;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use iney_math::{Color, Corners, Rect, Size, Transform2D};

use crate::{
    DisplayList, FrameStats, PixelFormat, QuadFill, RenderBackend, RenderCmd, TextureId,
    TexturedQuad,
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

/// Converts a visible floating-point rectangle into clamped pixel bounds `(x0, y0, x1, y1)`
/// safely handling negative, out-of-range, and non-finite coordinates without integer wraparound.
#[inline]
fn clip_pixel_bounds(
    visible: Rect,
    width: u32,
    height: u32,
) -> Option<(usize, usize, usize, usize)> {
    let left = visible.left();
    let top = visible.top();
    let right = visible.right();
    let bottom = visible.bottom();
    if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
        return None;
    }
    let w = width as i32;
    let h = height as i32;
    let x0 = (left.floor() as i32).clamp(0, w) as usize;
    let y0 = (top.floor() as i32).clamp(0, h) as usize;
    let x1 = (right.ceil() as i32).clamp(0, w) as usize;
    let y1 = (bottom.ceil() as i32).clamp(0, h) as usize;
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

#[derive(Debug, Clone)]
struct CpuTexture {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
}

/// Reusable 3-channel linear u32 row/column scratch and 8-slot glyph gamma LUT cache.
#[derive(Debug)]
struct CpuCanvas {
    width: u32,
    height: u32,
    scale_factor: f32,
    /// Single-buffer sRGB RGBA8 pixel output (`width * height * 4` bytes, `4 B/px`).
    rgba8: Vec<u8>,
    /// Reusable sliding-window blur scratch buffers (linear u32 RGB per pixel).
    blur_a: Vec<[u32; 3]>,
    blur_b: Vec<[u32; 3]>,
    /// Reusable row-major vertical blur column accumulator (eliminates column-major cache misses).
    blur_col_sums: Vec<[u32; 3]>,
    /// Reusable 1D shadow edge alpha scratch (eliminates per-row `erf` on left/right edges).
    shadow_edge_l: Vec<u32>,
    shadow_edge_r: Vec<u32>,
    /// 8-slot LRU-ish cache of 256-entry glyph gamma LUTs keyed by `lum.to_bits()` (eliminates
    /// 512B stack copies per glyph and 254-`powf` thrashing across multi-colored syntax tokens).
    glyph_lut_keys: [u32; 8],
    glyph_luts: Box<[[u16; 256]; 8]>,
    glyph_lut_next: usize,
}

impl CpuCanvas {
    fn new(width: u32, height: u32, scale_factor: f32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            scale_factor: scale_factor.max(0.5),
            rgba8: vec![0_u8; (w as usize) * (h as usize) * 4],
            blur_a: Vec::new(),
            blur_b: Vec::new(),
            blur_col_sums: Vec::new(),
            shadow_edge_l: Vec::new(),
            shadow_edge_r: Vec::new(),
            glyph_lut_keys: [u32::MAX; 8],
            glyph_luts: Box::new([[0_u16; 256]; 8]),
            glyph_lut_next: 0,
        }
    }

    /// Returns the cache slot index for text luminance `lum`, computing `powf` only on cache miss.
    fn glyph_lut_slot(&mut self, lum: f32) -> usize {
        let bits = lum.to_bits();
        for (i, &k) in self.glyph_lut_keys.iter().enumerate() {
            if k == bits {
                return i;
            }
        }
        let slot = self.glyph_lut_next & 7;
        self.glyph_lut_next = self.glyph_lut_next.wrapping_add(1);
        self.glyph_lut_keys[slot] = bits;
        let srgb_lum = lum.powf(1.0 / 2.2);
        let gamma = 0.58 + (1.85 - 0.58) * srgb_lum;
        let lut = &mut self.glyph_luts[slot];
        lut[0] = 0;
        for (i, entry) in lut.iter_mut().enumerate().take(255).skip(1) {
            let cov = ((i as f32) / 255.0).powf(gamma);
            *entry = (cov.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        }
        lut[255] = 65535;
        slot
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
            loop {
                let raw = self.next_texture_id.max(1);
                self.next_texture_id = raw.saturating_add(1);
                let candidate = TextureId(NonZeroU32::new(raw).unwrap_or(NonZeroU32::MIN));
                if !self.textures.contains_key(&candidate) || raw == u32::MAX {
                    break candidate;
                }
            }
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

    fn try_upload_texture_subrect(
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
    ) -> io::Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        let Some(existing) = self.textures.get_mut(&id) else {
            let _ = self.upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels);
            return Ok(());
        };
        if existing.width != atlas_width
            || existing.height != atlas_height
            || existing.format != format
            || x.saturating_add(width) > atlas_width
            || y.saturating_add(height) > atlas_height
        {
            let _ = self.upload_texture(Some(id), atlas_width, atlas_height, format, atlas_pixels);
            return Ok(());
        }
        let bpp: usize = match format {
            PixelFormat::R8 | PixelFormat::Nv12 => 1,
            PixelFormat::Rgba8 => 4,
        };
        let Some(row_bytes) = (width as usize).checked_mul(bpp) else {
            return Ok(());
        };
        let Some(stride) = (atlas_width as usize).checked_mul(bpp) else {
            return Ok(());
        };
        for row in 0..(height as usize) {
            let off = ((y as usize) + row) * stride + (x as usize) * bpp;
            if off.saturating_add(row_bytes) <= atlas_pixels.len()
                && off.saturating_add(row_bytes) <= existing.pixels.len()
            {
                existing.pixels[off..off + row_bytes]
                    .copy_from_slice(&atlas_pixels[off..off + row_bytes]);
            }
        }
        Ok(())
    }

    fn render(&mut self, list: &DisplayList) -> io::Result<FrameStats> {
        let start = Instant::now();
        let full_clip = Rect::new(
            0.0,
            0.0,
            self.canvas.width as f32,
            self.canvas.height as f32,
        );
        // Skip redundant full-frame clear only when the first command is an opaque unrounded
        // quad covering the entire physical framebuffer at 100% edge pixel coverage.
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
                && bounds.right() * self.canvas.scale_factor >= full_clip.width()
                && bounds.bottom() * self.canvas.scale_factor >= full_clip.height()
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
        let mut last_tex: Option<(TextureId, &CpuTexture)> = None;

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
                        // (e.g. a card painted over its shadow), skip blending inside the card's
                        // fully opaque interior (respecting both corner radius and border width).
                        let occluder = if opacity >= 0.999 {
                            match list.commands.get(cmd_idx + 1) {
                                Some(RenderCmd::Quad {
                                    bounds,
                                    corners,
                                    fill: QuadFill::Solid(c),
                                    border,
                                }) if c.a >= 0.999 => {
                                    let s = self.canvas.scale_factor;
                                    let pb = transform.transform_rect_bbox(*bounds).scale(s);
                                    let r = corners.scale(s).clamp_to_size(pb.size).max_radius();
                                    let bw = border
                                        .and_then(|bid| list.border(bid))
                                        .map_or(0.0, |bd| bd.width * s);
                                    let inset = (r.max(bw) + 1.5).ceil();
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
                    let tex = match last_tex {
                        Some((tid, t)) if tid == texture => Some(t),
                        _ => {
                            let found = self.textures.get(&texture);
                            if let Some(t) = found {
                                last_tex = Some((texture, t));
                            }
                            found
                        }
                    };
                    if let Some(tex) = tex {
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
