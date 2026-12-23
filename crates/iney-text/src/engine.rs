//! Shared pure-Rust text shaping, glyph rasterization, and R8/RGBA8 shelf-atlas management.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::ops::Range;

use iney_math::{Color, Corners, Point, Rect, Size};
use iney_render::{
    AtlasAlloc, DisplayList, PixelFormat, RenderBackend, ShelfAtlas, TextureId, TexturedQuad,
};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, LayoutContext, LineHeight,
    PositionedLayoutItem, StyleProperty,
};
use swash::FontRef;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Format, Vector};

use crate::{ShapedText, TextAlign, TextBrush, TextStyle, TextWrap, rich};

/// Packed 24-byte glyph cache key (down from 32 B) for higher L1/L2 cache density.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    font_blob_id: u64,
    /// Hash of normalized variable-font variation coordinates (e.g. wght axis in Adwaita Sans / Inter).
    coords_hash: u64,
    font_index: u16,
    /// Quantized font size in quarter-pixels (`font_size * 4`, up to 16,383 px).
    size_q4: u16,
    glyph_id: u16,
    /// Bits `0..=1`: horizontal subpixel phase (`0..=3`), Bit `2`: grid hinted.
    flags: u8,
}

impl GlyphKey {
    #[inline]
    pub(crate) const fn new(
        font_blob_id: u64,
        font_index: u32,
        glyph_id: u16,
        size_q4: u32,
        subpx_x: u8,
        coords_hash: u64,
        hinted: bool,
    ) -> Self {
        let flags = (subpx_x & 0b11) | ((hinted as u8) << 2);
        Self {
            font_blob_id,
            coords_hash,
            font_index: font_index as u16,
            size_q4: if size_q4 > u16::MAX as u32 {
                u16::MAX
            } else {
                size_q4 as u16
            },
            glyph_id,
            flags,
        }
    }

    #[inline]
    const fn subpx_x(self) -> u8 {
        self.flags & 0b11
    }

    #[inline]
    const fn hinted(self) -> bool {
        (self.flags & 0b100) != 0
    }
}

/// Packed 28-byte cached glyph entry (`Option<CachedGlyph>` stays 28 B via `bool` niche).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CachedGlyph {
    pub(crate) uv: Rect,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) offset_x: i16,
    pub(crate) offset_y: i16,
    pub(crate) is_color: bool,
}

const _: () = {
    assert!(size_of::<GlyphKey>() == 24);
    assert!(size_of::<CachedGlyph>() == 28);
    assert!(size_of::<Option<CachedGlyph>>() == 28);
};

/// Zero-dependency fast FxHash-style hasher for internal non-attacker-controlled `GlyphKey` lookups.
#[derive(Default, Clone, Copy)]
pub(crate) struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let (chunks, remainder) = bytes.as_chunks::<8>();
        for &chunk in chunks {
            let word = u64::from_ne_bytes(chunk);
            h = (h.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        for &b in remainder {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.write_u64(u64::from(i));
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.write_u64(u64::from(i));
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.write_u64(u64::from(i));
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct FastBuildHasher;

impl BuildHasher for FastBuildHasher {
    type Hasher = FastHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        FastHasher(0)
    }
}

/// Reusable scratch vectors for `paint_rich` & `for_each_span_rect` (zero per-frame heap allocs).
#[derive(Default)]
pub(crate) struct RichPaintScratch {
    pub(crate) code_pill_indices: Vec<usize>,
    pub(crate) bg_indices: Vec<usize>,
    pub(crate) deco_indices: Vec<usize>,
    pub(crate) unrevealed_spoilers: Vec<Range<usize>>,
    pub(crate) hovered_link_ranges: Vec<Range<usize>>,
    pub(crate) span_active: Vec<(usize, f32, f32)>,
}

/// Shared pure-Rust text engine owning font discovery, layout scratch space, swash scaler,
/// and both R8 (grayscale glyph) and RGBA8 (color emoji) shelf atlases.
pub struct TextEngine {
    pub(crate) font_cx: FontContext,
    pub(crate) layout_cx: LayoutContext<TextBrush>,
    scale_cx: ScaleContext,
    r8_atlas: ShelfAtlas,
    rgba_atlas: ShelfAtlas,
    r8_tex_id: Option<TextureId>,
    rgba_tex_id: Option<TextureId>,
    r8_uploaded_size: (u32, u32),
    rgba_uploaded_size: (u32, u32),
    rgba_gen_offset: u64,
    /// Monotonic epoch bumped whenever either shelf atlas grows or clears (invalidating prior UVs).
    atlas_epoch: u64,
    pub(crate) glyph_cache: HashMap<GlyphKey, Option<CachedGlyph>, FastBuildHasher>,
    pub(crate) rich_scratch: RichPaintScratch,
}

impl std::fmt::Debug for TextEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextEngine")
            .field("cached_glyphs", &self.glyph_cache.len())
            .finish_non_exhaustive()
    }
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    pub fn new() -> Self {
        Self {
            font_cx: FontContext::new(),
            layout_cx: LayoutContext::new(),
            scale_cx: ScaleContext::new(),
            r8_atlas: ShelfAtlas::new(1024, 512, PixelFormat::R8),
            rgba_atlas: ShelfAtlas::new(128, 128, PixelFormat::Rgba8),
            r8_tex_id: None,
            rgba_tex_id: None,
            r8_uploaded_size: (0, 0),
            rgba_uploaded_size: (0, 0),
            rgba_gen_offset: 0,
            atlas_epoch: 0,
            glyph_cache: HashMap::with_capacity_and_hasher(512, FastBuildHasher),
            rich_scratch: RichPaintScratch::default(),
        }
    }

    /// Uploads dirty glyph/image atlas regions to the active `RenderBackend` (Vulkan or CPU),
    /// using incremental sub-rectangle transfers whenever atlas dimensions are unchanged.
    ///
    /// If a GPU upload fails (for example on atlas resize OOM), dirty tracking and uploaded sizes
    /// are preserved so the next frame retries cleanly without dropping updates.
    pub fn sync_atlases(&mut self, backend: &mut dyn RenderBackend) {
        let _ = self.try_sync_atlases(backend);
    }

    /// Fallible version of [`Self::sync_atlases`] returning any backend upload error while keeping
    /// dirty flags and uploaded sizes intact for retry.
    pub fn try_sync_atlases(&mut self, backend: &mut dyn RenderBackend) -> std::io::Result<()> {
        let r8_size = (self.r8_atlas.width(), self.r8_atlas.height());
        if self.r8_tex_id.is_none() || self.r8_uploaded_size != r8_size {
            let id = backend.try_upload_texture(
                self.r8_tex_id,
                r8_size.0,
                r8_size.1,
                PixelFormat::R8,
                self.r8_atlas.pixels(),
            )?;
            let _ = self.r8_atlas.take_dirty_rect();
            self.r8_tex_id = Some(id);
            self.r8_uploaded_size = r8_size;
        } else if let Some((x, y, w, h)) = self.r8_atlas.dirty_rect()
            && let Some(id) = self.r8_tex_id
        {
            if x == 0 && y == 0 && w == r8_size.0 && h == r8_size.1 {
                backend.try_upload_texture(
                    Some(id),
                    r8_size.0,
                    r8_size.1,
                    PixelFormat::R8,
                    self.r8_atlas.pixels(),
                )?;
            } else {
                backend.try_upload_texture_subrect(
                    id,
                    r8_size.0,
                    r8_size.1,
                    x,
                    y,
                    w,
                    h,
                    PixelFormat::R8,
                    self.r8_atlas.pixels(),
                )?;
            }
            let _ = self.r8_atlas.take_dirty_rect();
        }

        let rgba_size = (self.rgba_atlas.width(), self.rgba_atlas.height());
        if self.rgba_tex_id.is_none() || self.rgba_uploaded_size != rgba_size {
            let id = backend.try_upload_texture(
                self.rgba_tex_id,
                rgba_size.0,
                rgba_size.1,
                PixelFormat::Rgba8,
                self.rgba_atlas.pixels(),
            )?;
            let _ = self.rgba_atlas.take_dirty_rect();
            self.rgba_tex_id = Some(id);
            self.rgba_uploaded_size = rgba_size;
        } else if let Some((x, y, w, h)) = self.rgba_atlas.dirty_rect()
            && let Some(id) = self.rgba_tex_id
        {
            if x == 0 && y == 0 && w == rgba_size.0 && h == rgba_size.1 {
                backend.try_upload_texture(
                    Some(id),
                    rgba_size.0,
                    rgba_size.1,
                    PixelFormat::Rgba8,
                    self.rgba_atlas.pixels(),
                )?;
            } else {
                backend.try_upload_texture_subrect(
                    id,
                    rgba_size.0,
                    rgba_size.1,
                    x,
                    y,
                    w,
                    h,
                    PixelFormat::Rgba8,
                    self.rgba_atlas.pixels(),
                )?;
            }
            let _ = self.rgba_atlas.take_dirty_rect();
        }
        Ok(())
    }

    pub fn r8_texture_id(&self) -> TextureId {
        self.r8_tex_id.unwrap_or(TextureId::R8_DEFAULT)
    }

    pub fn rgba_texture_id(&self) -> TextureId {
        self.rgba_tex_id.unwrap_or(TextureId::RGBA_DEFAULT)
    }

    pub fn rgba_atlas_generation(&self) -> u64 {
        self.rgba_gen_offset
            .saturating_add(self.rgba_atlas.generation())
    }

    /// Monotonic epoch incremented whenever the R8 or RGBA8 shelf atlas grows or clears.
    ///
    /// Callers recording a frame `DisplayList` compare this before and after painting: if it
    /// changed mid-frame, earlier quads hold stale UVs and the frame is re-recorded once cleanly.
    #[inline]
    pub const fn atlas_epoch(&self) -> u64 {
        self.atlas_epoch
    }

    /// Uploads or updates an RGBA8 image/video frame inside the shared RGBA8 shelf atlas
    /// (zero allocation churn when dimensions stay constant across frames, growing the atlas
    /// cleanly up to `4096×4096` before ever recycling pages).
    pub fn upsert_rgba_image(
        &mut self,
        prev: Option<(u64, AtlasAlloc)>,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Option<(TextureId, u64, AtlasAlloc)> {
        if width == 0 || height == 0 {
            return None;
        }
        if width.saturating_add(2) > self.rgba_atlas.width()
            || height.saturating_add(2) > self.rgba_atlas.height()
        {
            let new_w = width
                .checked_add(4)
                .and_then(u32::checked_next_power_of_two)?
                .max(self.rgba_atlas.width());
            let new_h = height
                .checked_add(4)
                .and_then(u32::checked_next_power_of_two)?
                .max(self.rgba_atlas.height());
            self.grow_rgba_atlas(new_w, new_h);
        }
        let cur_gen = self.rgba_atlas_generation();
        if let Some((gen_id, alloc)) = prev
            && gen_id == cur_gen
            && alloc.width == width
            && alloc.height == height
        {
            self.rgba_atlas.update_region(alloc, rgba);
            return Some((self.rgba_texture_id(), cur_gen, alloc));
        }
        let alloc = if let Some(a) = self.rgba_atlas.allocate(width, height, rgba) {
            a
        } else {
            let cur_w = self.rgba_atlas.width();
            let cur_h = self.rgba_atlas.height();
            let min_w = width
                .checked_add(4)
                .and_then(u32::checked_next_power_of_two)?;
            let min_h = height
                .checked_add(4)
                .and_then(u32::checked_next_power_of_two)?;
            let next_w = cur_w.saturating_mul(2).min(4096).max(min_w);
            let next_h = cur_h.saturating_mul(2).min(4096).max(min_h);
            if next_w > cur_w || next_h > cur_h {
                self.grow_rgba_atlas(next_w, next_h);
            } else {
                self.rgba_atlas.clear();
                self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
                self.glyph_cache
                    .retain(|_, v| v.is_none_or(|g| !g.is_color));
            }
            self.rgba_atlas.allocate(width, height, rgba)?
        };
        Some((self.rgba_texture_id(), self.rgba_atlas_generation(), alloc))
    }

    fn grow_rgba_atlas(&mut self, new_w: u32, new_h: u32) {
        self.rgba_gen_offset = self.rgba_atlas_generation();
        self.rgba_atlas = ShelfAtlas::new(new_w, new_h, PixelFormat::Rgba8);
        self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
        self.glyph_cache
            .retain(|_, v| v.is_none_or(|g| !g.is_color));
    }

    fn grow_r8_atlas(&mut self, new_w: u32, new_h: u32) {
        self.r8_atlas = ShelfAtlas::new(new_w, new_h, PixelFormat::R8);
        self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
        self.glyph_cache.retain(|_, v| v.is_none_or(|g| g.is_color));
    }

    fn build_plain_layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        scale: f32,
        align: Alignment,
    ) -> parley::Layout<TextBrush> {
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, scale, true);

        // Prefer modern crisp UI/variable fonts ahead of legacy generic fallbacks like FreeSans.
        let family_str = rich::resolve_family(style.family.as_ref());
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            Cow::Borrowed(family_str),
        )));
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(f32::from(
            style.weight,
        ))));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            style.line_height,
        )));
        builder.push_default(StyleProperty::Brush(TextBrush(style.color)));

        let mut layout = builder.build(text);
        layout.set_alignment(align, AlignmentOptions::default());
        layout
    }

    /// Shapes, wraps, and aligns `text` at `scale_factor` inside an optional `max_width` (logical px).
    pub fn shape(
        &mut self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f32>,
        scale_factor: f32,
    ) -> ShapedText {
        let scale = scale_factor.max(0.5);
        let align = match style.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        };

        let mut layout = self.build_plain_layout(text, style, scale, align);

        if style.wrap == TextWrap::Ellipsis {
            layout.break_all_lines(None);
            if let Some(limit) = max_width
                .filter(|w| w.is_finite() && *w >= 0.0)
                .map(|w| w * scale)
                && layout.width() > limit + 0.5
            {
                if limit <= 0.5 {
                    layout = self.build_plain_layout("", style, scale, align);
                    layout.break_all_lines(None);
                } else {
                    // Estimate exact cut point directly from the already-shaped layout clusters
                    // (1 ellipsis measure + 1 final reshape instead of 8-12 HarfBuzz binary searches!).
                    let mut ell_layout = self.build_plain_layout("…", style, scale, align);
                    ell_layout.break_all_lines(None);
                    let ell_w = ell_layout.width();
                    let target_w = (limit - ell_w).max(0.0);

                    let mut cut = 0_usize;
                    if target_w > 0.0
                        && let Some(line) = layout.lines().next()
                    {
                        let mut acc = 0.0_f32;
                        for run in line.runs() {
                            for cluster in run.visual_clusters() {
                                let adv = cluster.advance();
                                if acc + adv > target_w + 0.5 {
                                    break;
                                }
                                acc += adv;
                                cut = cut.max(cluster.text_range().end);
                            }
                            if acc > target_w + 0.5 {
                                break;
                            }
                        }
                    }
                    cut = cut.min(text.len());
                    while cut > 0 && !text.is_char_boundary(cut) {
                        cut -= 1;
                    }

                    let mut candidate = String::with_capacity(cut + 4);
                    loop {
                        candidate.clear();
                        candidate.push_str(text[..cut].trim_end_matches(' '));
                        candidate.push('…');
                        let mut trial = self.build_plain_layout(&candidate, style, scale, align);
                        trial.break_all_lines(None);
                        if trial.width() <= limit + 0.5 || cut == 0 {
                            layout = trial;
                            break;
                        }
                        // Rare kerning/ligature overshoot: step back one scalar value.
                        cut = text[..cut]
                            .char_indices()
                            .next_back()
                            .map_or(0, |(idx, _)| idx);
                    }
                }
            }
        } else {
            let phys_max = match style.wrap {
                TextWrap::NoWrap | TextWrap::Ellipsis => None,
                _ => max_width
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .map(|w| w * scale),
            };

            layout.break_all_lines(phys_max);

            // `text-wrap: balance`: tighten width via binary search while preserving line count (<= 4 lines).
            if style.wrap == TextWrap::Balance
                && let Some(limit) = phys_max
                && (2..=4).contains(&layout.len())
            {
                let target_lines = layout.len();
                let mut lo = limit * 0.45;
                let mut hi = layout.width().min(limit);
                for _ in 0..7 {
                    let mid = f32::midpoint(lo, hi);
                    layout.break_all_lines(Some(mid));
                    if layout.len() <= target_lines {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                layout.break_all_lines(Some(hi + 0.5));
            }
        }

        let inv_scale = 1.0 / scale;
        let logical_w = layout.width() * inv_scale;
        let (trim_top, logical_h) = compute_trim_metrics(&layout, style, scale);

        ShapedText {
            layout,
            scale_factor: scale,
            logical_size: Size::new(logical_w, logical_h),
            trim_top,
        }
    }

    /// Emits textured glyph quads for `shaped` into `display_list` at logical `origin`.
    pub fn paint(
        &mut self,
        shaped: &ShapedText,
        origin: Point,
        color_override: Option<Color>,
        display_list: &mut DisplayList,
    ) {
        let scale = shaped.scale_factor;
        let inv_scale = 1.0 / scale;
        let r8_tex = self.r8_texture_id();
        let rgba_tex = self.rgba_texture_id();
        let origin_px_x = (origin.x * scale).round();
        let origin_px_y = ((origin.y - shaped.trim_top) * scale).round();

        for line in shaped.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font_data = run.font();
                let font_size = run.font_size();
                let size_q4 = (font_size * 4.0).round() as u32;
                let tint = color_override.unwrap_or(glyph_run.style().brush.0);

                let blob_id = font_data.data.id();
                let font_index = font_data.index;
                let mut coord_buf = [0_i16; 8];
                let raw_coords = run.normalized_coords();
                let coord_len = raw_coords.len().min(coord_buf.len());
                for (dst, src) in coord_buf[..coord_len].iter_mut().zip(raw_coords) {
                    *dst = src.to_bits();
                }
                let norm_coords = &coord_buf[..coord_len];
                let coords_hash = hash_coords(norm_coords);
                let hinted = scale <= 1.5;
                let mut cached_font_ref: Option<FontRef<'_>> = None;

                for glyph in glyph_run.positioned_glyphs() {
                    let phys_x = origin_px_x + glyph.x;
                    let phys_y = origin_px_y + glyph.y;
                    let (base_x, subpx_x) = if hinted {
                        (phys_x.round(), 0_u8)
                    } else {
                        let bx = phys_x.floor();
                        let frac_x = phys_x - bx;
                        (bx, ((frac_x * 4.0).floor() as u8).min(3))
                    };

                    let key = GlyphKey::new(
                        blob_id,
                        font_index,
                        glyph.id as u16,
                        size_q4,
                        subpx_x,
                        coords_hash,
                        hinted,
                    );

                    let cg = if let Some(&cached) = self.glyph_cache.get(&key) {
                        let Some(g) = cached else {
                            continue;
                        };
                        g
                    } else {
                        let font_ref = if let Some(fr) = cached_font_ref {
                            fr
                        } else {
                            let Some(fr) = FontRef::from_index(
                                font_data.data.as_ref(),
                                font_data.index as usize,
                            ) else {
                                break;
                            };
                            cached_font_ref = Some(fr);
                            fr
                        };
                        let Some(g) =
                            self.get_or_rasterize_glyph(key, font_ref, font_size, norm_coords)
                        else {
                            continue;
                        };
                        g
                    };

                    // Snap final physical pixel position to exact integers so 1:1 atlas texels never blur.
                    let gx = (base_x + f32::from(cg.offset_x)) * inv_scale;
                    let gy = (phys_y.round() - f32::from(cg.offset_y)) * inv_scale;
                    let gw = f32::from(cg.width) * inv_scale;
                    let gh = f32::from(cg.height) * inv_scale;

                    display_list.push_textured_quad(TexturedQuad {
                        bounds: Rect::new(gx, gy, gw, gh),
                        uv: cg.uv,
                        texture: if cg.is_color { rgba_tex } else { r8_tex },
                        tint: if cg.is_color { Color::WHITE } else { tint },
                        corners: Corners::ZERO,
                        is_alpha_mask: !cg.is_color,
                    });
                }
            }
        }
    }

    pub(crate) fn get_or_rasterize_glyph(
        &mut self,
        key: GlyphKey,
        font_ref: FontRef<'_>,
        font_size: f32,
        norm_coords: &[i16],
    ) -> Option<CachedGlyph> {
        if let Some(&cached) = self.glyph_cache.get(&key) {
            return cached;
        }

        // Apply variable-font axes (e.g. wght on Adwaita Sans / Inter) and grid hinting on <= 1.5x DPI.
        let mut scaler = self
            .scale_cx
            .builder(font_ref)
            .size(font_size)
            .normalized_coords(norm_coords)
            .hint(key.hinted())
            .build();

        let subpx_offset = Vector::new(f32::from(key.subpx_x()) * 0.25, 0.0);
        let image = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ])
        .format(Format::Alpha)
        .offset(subpx_offset)
        .render(&mut scaler, key.glyph_id);

        let Some(img) = image else {
            self.glyph_cache.insert(key, None);
            return None;
        };
        let w = img.placement.width;
        let h = img.placement.height;
        if w == 0 || h == 0 {
            self.glyph_cache.insert(key, None);
            return None;
        }

        let is_color = img.content == Content::Color;
        let alloc = if is_color {
            if (w.saturating_add(2) > self.rgba_atlas.width()
                || h.saturating_add(2) > self.rgba_atlas.height())
                && w <= 4094
                && h <= 4094
            {
                let new_w = (w + 4)
                    .next_power_of_two()
                    .clamp(self.rgba_atlas.width(), 4096);
                let new_h = (h + 4)
                    .next_power_of_two()
                    .clamp(self.rgba_atlas.height(), 4096);
                self.grow_rgba_atlas(new_w, new_h);
            }
            let res = self.rgba_atlas.allocate(w, h, &img.data);
            if res.is_none() {
                let next_w = self.rgba_atlas.width().saturating_mul(2).min(4096);
                let next_h = self.rgba_atlas.height().saturating_mul(2).min(4096);
                if next_w > self.rgba_atlas.width() || next_h > self.rgba_atlas.height() {
                    self.grow_rgba_atlas(next_w, next_h);
                } else {
                    self.rgba_atlas.clear();
                    self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
                    self.glyph_cache
                        .retain(|_, v| v.is_none_or(|g| !g.is_color));
                }
                self.rgba_atlas.allocate(w, h, &img.data)
            } else {
                res
            }
        } else {
            if (w.saturating_add(2) > self.r8_atlas.width()
                || h.saturating_add(2) > self.r8_atlas.height())
                && w <= 4094
                && h <= 4094
            {
                let new_w = (w + 4)
                    .next_power_of_two()
                    .clamp(self.r8_atlas.width(), 4096);
                let new_h = (h + 4)
                    .next_power_of_two()
                    .clamp(self.r8_atlas.height(), 4096);
                self.grow_r8_atlas(new_w, new_h);
            }
            let res = self.r8_atlas.allocate(w, h, &img.data);
            if res.is_none() {
                let next_w = self.r8_atlas.width().saturating_mul(2).min(4096);
                let next_h = self.r8_atlas.height().saturating_mul(2).min(4096);
                if next_w > self.r8_atlas.width() || next_h > self.r8_atlas.height() {
                    self.grow_r8_atlas(next_w, next_h);
                } else {
                    self.r8_atlas.clear();
                    self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
                    self.glyph_cache.retain(|_, v| v.is_none_or(|g| g.is_color));
                }
                self.r8_atlas.allocate(w, h, &img.data)
            } else {
                res
            }
        };

        let result = alloc.map(|a| CachedGlyph {
            uv: a.uv,
            width: w.min(u32::from(u16::MAX)) as u16,
            height: h.min(u32::from(u16::MAX)) as u16,
            offset_x: img
                .placement
                .left
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            offset_y: img
                .placement
                .top
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            is_color,
        });
        self.glyph_cache.insert(key, result);
        result
    }
}

/// Computes `(trim_top, logical_height)` in logical pixels. When `style.trim_vertical_box` is
/// enabled, trims ghost leading above cap-height on the first line and below the alphabetic
/// baseline on the last line (equivalent to CSS `text-box: trim-both cap alphabetic`) so single-line
/// text centers optically flush beside icons and inside input boxes.
pub(crate) fn compute_trim_metrics(
    layout: &parley::Layout<TextBrush>,
    style: &TextStyle,
    scale: f32,
) -> (f32, f32) {
    let inv_scale = 1.0 / scale;
    if !style.trim_vertical_box {
        return (
            0.0,
            (layout.height() * inv_scale).max(style.size * inv_scale.min(1.0)),
        );
    }
    if let (Some(first), Some(last)) = (layout.get(0), layout.get(layout.len().saturating_sub(1))) {
        let fm = first.metrics();
        let lm = last.metrics();
        let ascent = (fm.baseline - fm.content_block_min_coord).max(0.0);
        let cap_h = (ascent * 0.73).max(style.size * 0.62 * scale);
        let cap_top = (fm.baseline - cap_h).max(0.0);
        let trim_top = cap_top * inv_scale;
        let trimmed_h = ((lm.baseline - cap_top) * inv_scale).max(style.size * 0.65);
        return (trim_top, trimmed_h);
    }
    let fallback_trim = (style.size * (style.line_height - 1.0) * 0.35).max(0.0);
    let fallback_h = (layout.height() * inv_scale - fallback_trim * 2.0).max(style.size * 0.72);
    (fallback_trim, fallback_h)
}

pub(crate) fn hash_coords(coords: &[i16]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &c in coords {
        h ^= u64::from(c as u16);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
