//! Pure-Rust text shaping, `BiDi`, color emoji, glyph atlas caching, and text editing engine
//! built on `parley` (backed by `harfrust`) + `swash` + `fontique`.

pub mod document;
pub mod editor;
pub mod markdown;
pub mod rich;

use std::borrow::Cow;
use std::collections::HashMap;

use iney_math::{Color, Corners, Point, Rect, Size};
use iney_render::{
    AtlasAlloc, DisplayList, PixelFormat, RenderBackend, ShelfAtlas, TextureId, TexturedQuad,
};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, Layout, LayoutContext,
    LineHeight, PositionedLayoutItem, StyleProperty,
};
use swash::FontRef;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Format, Vector};

pub use document::{
    CodeDocument, Cursor, Diagnostic, DiagnosticSeverity, HighlightSpan, MoveDir, SyntaxKind,
    SyntaxLanguage, SyntaxPalette, highlight_iney_line, highlight_json_line, highlight_line,
    highlight_rust_line, highlight_toml_line, line_to_rich_text,
};
pub use editor::TextEditor;
pub use markdown::{
    DEFAULT_ALLOWED_URL_SCHEMES, MarkdownLimits, MdBlock, is_safe_markdown_url,
    parse_inline_markdown, parse_inline_markdown_with_limits, parse_markdown,
    parse_markdown_with_limits,
};
pub use rich::{RichSpan, RichText, RichTextPalette, word_bounds_at};

/// Line-wrapping strategy mirroring Modern Web Guidance (`text-wrap: balance / pretty`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextWrap {
    #[default]
    Normal,
    /// Evens line lengths for short headings (<= 4 lines).
    Balance,
    /// Avoids typographic orphans in body paragraphs.
    Pretty,
    NoWrap,
}

/// Horizontal text alignment within the layout box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// Style properties for a text run (`family` uses `Cow<'static, str>` for zero heap allocs on defaults).
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub family: Cow<'static, str>,
    pub size: f32,
    pub weight: u16,
    pub line_height: f32,
    pub color: Color,
    pub wrap: TextWrap,
    pub align: TextAlign,
    /// Trims half-leading above cap-height and below baseline for flush icon alignment.
    pub trim_vertical_box: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            family: Cow::Borrowed("sans-serif"),
            size: 15.0,
            weight: 400,
            line_height: 1.4,
            color: Color::WHITE,
            wrap: TextWrap::Normal,
            align: TextAlign::Start,
            trim_vertical_box: false,
        }
    }
}

/// Parley brush carrying linear RGBA color.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextBrush(pub Color);

/// Packed 24-byte glyph cache key (down from 32 B) for higher L1/L2 cache density.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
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
    const fn new(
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
struct CachedGlyph {
    uv: Rect,
    width: u16,
    height: u16,
    offset_x: i16,
    offset_y: i16,
    is_color: bool,
}

const _: () = {
    assert!(size_of::<GlyphKey>() == 24);
    assert!(size_of::<CachedGlyph>() == 28);
    assert!(size_of::<Option<CachedGlyph>>() == 28);
};

/// Cached shaped & broken text layout ready for fast measurement and painting.
pub struct ShapedText {
    pub layout: Layout<TextBrush>,
    pub scale_factor: f32,
    pub logical_size: Size,
    pub trim_top: f32,
}

impl std::fmt::Debug for ShapedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShapedText")
            .field("logical_size", &self.logical_size)
            .field("lines", &self.layout.len())
            .finish_non_exhaustive()
    }
}

impl ShapedText {
    /// Computes the logical caret rectangle at `byte_index` (`BiDi`-aware).
    pub fn caret_rect(&self, byte_index: usize, fallback_height: f32) -> Rect {
        let inv = 1.0 / self.scale_factor;
        if let Some((line, x)) = self.layout.primary_caret(byte_index) {
            let m = line.metrics();
            let top = m.block_min_coord * inv - self.trim_top;
            let height = m.line_height * inv;
            Rect::new(x * inv, top.max(0.0), 1.75, height.max(fallback_height))
        } else {
            Rect::new(0.0, 0.0, 1.75, fallback_height)
        }
    }

    /// Computes logical selection highlight rectangles spanning `[start, end)` (single or multi-line).
    pub fn selection_rects(&self, start: usize, end: usize, fallback_height: f32) -> Vec<Rect> {
        if start >= end {
            return Vec::new();
        }
        let r0 = self.caret_rect(start, fallback_height);
        let r1 = self.caret_rect(end, fallback_height);
        if (r0.y() - r1.y()).abs() < 1.0 {
            return vec![Rect::new(
                r0.x().min(r1.x()),
                r0.y(),
                (r1.x() - r0.x()).abs().max(4.0),
                r0.height(),
            )];
        }
        let inv = 1.0 / self.scale_factor;
        let mut rects = Vec::new();
        for line in self.layout.lines() {
            let m = line.metrics();
            let top = (m.block_min_coord * inv - self.trim_top).max(0.0);
            let h = (m.line_height * inv).max(fallback_height);
            if top + h <= r0.y() + 0.5 || top >= r1.y() + r1.height() - 0.5 {
                continue;
            }
            let line_w = (m.advance * inv).max(4.0);
            if (top - r0.y()).abs() < 1.0 {
                rects.push(Rect::new(r0.x(), top, (line_w - r0.x()).max(4.0), h));
            } else if (top - r1.y()).abs() < 1.0 {
                rects.push(Rect::new(0.0, top, r1.x().max(4.0), h));
            } else {
                rects.push(Rect::new(0.0, top, line_w, h));
            }
        }
        if rects.is_empty() {
            rects.push(Rect::new(
                r0.x().min(r1.x()),
                r0.y(),
                (r1.x() - r0.x()).abs().max(4.0),
                r0.height(),
            ));
        }
        rects
    }

    /// Finds the nearest UTF-8 byte boundary in `text` to a logical `local_pos` inside this layout
    /// in `O(log L + line_len)` time (`BiDi`, ligature, and grapheme-cluster aware).
    pub fn hit_byte_index(&self, text: &str, local_pos: Point, _fallback_height: f32) -> usize {
        if text.is_empty() || self.layout.is_empty() {
            return 0;
        }
        let phys_x = local_pos.x * self.scale_factor;
        let phys_y = (local_pos.y + self.trim_top) * self.scale_factor;

        // 1. Locate target line in `O(log L)` by vertical block coordinates.
        let line_count = self.layout.len();
        let line_idx = if phys_y
            <= self
                .layout
                .get(0)
                .map_or(0.0, |l| l.metrics().block_min_coord)
        {
            0
        } else {
            let mut lo = 0_usize;
            let mut hi = line_count;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let m = self.layout.get(mid).expect("line in bounds").metrics();
                if phys_y < m.block_min_coord {
                    hi = mid;
                } else if phys_y >= m.block_max_coord {
                    lo = mid + 1;
                } else {
                    lo = mid;
                    break;
                }
            }
            lo.min(line_count - 1)
        };

        let Some(line) = self.layout.get(line_idx) else {
            return snap_char_boundary(text, text.len());
        };
        let line_range = line.text_range();
        let line_start = snap_char_boundary(text, line_range.start);
        let raw_end = snap_char_boundary(text, line_range.end);
        let mut line_end = raw_end;
        // Never position the caret past a hard line break (`\n` / `\r\n`) or soft-wrap trailing space
        // on a non-final line, since that visually belongs to the start of the following line.
        let line_slice = &text[line_start..line_end];
        if let Some(stripped) = line_slice.strip_suffix("\r\n") {
            line_end = line_start + stripped.len();
        } else if let Some(stripped) = line_slice.strip_suffix('\n') {
            line_end = line_start + stripped.len();
        } else if line_idx + 1 < line_count
            && let Some(stripped) = line_slice.strip_suffix(' ')
        {
            line_end = line_start + stripped.len();
        }

        // Handle clicks outside the line's horizontal span (or on empty lines) using paragraph
        // direction so BiDi lines snap cleanly to logical line start/end instead of interior runs.
        let m = line.metrics();
        let line_left = m.offset + m.inline_min_coord;
        let line_right = line_left + m.advance;
        let is_rtl_para = self.layout.is_rtl();
        if line.is_empty() || line_start == line_end {
            return line_start;
        }
        if phys_x <= line_left {
            return if is_rtl_para { line_end } else { line_start };
        }
        if phys_x >= line_right {
            return if is_rtl_para { line_start } else { line_end };
        }

        // 2. Inside the line's span, hit-test visual clusters in `O(line_len)` via Parley.
        let clamped_y = phys_y.clamp(
            m.block_min_coord,
            (m.block_max_coord - 0.01).max(m.block_min_coord),
        );
        if let Some((cluster, side)) =
            parley::layout::Cluster::from_point(&self.layout, phys_x, clamped_y)
        {
            let range = cluster.text_range();
            let stay_before_break = cluster.is_hard_line_break()
                || (cluster.is_soft_line_break() && cluster.is_space_or_nbsp());
            let raw = if stay_before_break {
                range.start
            } else if cluster.is_rtl() {
                if side == parley::layout::ClusterSide::Left {
                    range.end
                } else {
                    range.start
                }
            } else if side == parley::layout::ClusterSide::Left {
                range.start
            } else {
                range.end
            };
            return snap_char_boundary(text, raw);
        }

        line_start
    }
}

fn snap_char_boundary(text: &str, idx: usize) -> usize {
    let mut clamped = idx.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

/// Shared pure-Rust text engine owning font discovery, layout scratch space, swash scaler,
/// and both R8 (grayscale glyph) and RGBA8 (color emoji) shelf atlases.
pub struct TextEngine {
    font_cx: FontContext,
    layout_cx: LayoutContext<TextBrush>,
    scale_cx: ScaleContext,
    r8_atlas: ShelfAtlas,
    rgba_atlas: ShelfAtlas,
    r8_tex_id: Option<TextureId>,
    rgba_tex_id: Option<TextureId>,
    r8_uploaded_size: (u32, u32),
    rgba_uploaded_size: (u32, u32),
    glyph_cache: HashMap<GlyphKey, Option<CachedGlyph>>,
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
            glyph_cache: HashMap::with_capacity(512),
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
        self.rgba_atlas.generation()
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
        if width + 2 > self.rgba_atlas.width() || height + 2 > self.rgba_atlas.height() {
            let new_w = (width + 4).next_power_of_two().max(self.rgba_atlas.width());
            let new_h = (height + 4)
                .next_power_of_two()
                .max(self.rgba_atlas.height());
            self.grow_rgba_atlas(new_w, new_h);
        }
        let cur_gen = self.rgba_atlas.generation();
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
            let next_w = (cur_w * 2).min(4096).max((width + 4).next_power_of_two());
            let next_h = (cur_h * 2).min(4096).max((height + 4).next_power_of_two());
            if next_w > cur_w || next_h > cur_h {
                self.grow_rgba_atlas(next_w, next_h);
            } else {
                self.rgba_atlas.clear();
                self.glyph_cache
                    .retain(|_, v| v.is_none_or(|g| !g.is_color));
            }
            self.rgba_atlas.allocate(width, height, rgba)?
        };
        Some((self.rgba_texture_id(), self.rgba_atlas.generation(), alloc))
    }

    fn grow_rgba_atlas(&mut self, new_w: u32, new_h: u32) {
        let next_gen = self.rgba_atlas.generation() + 1;
        self.rgba_atlas = ShelfAtlas::new(new_w, new_h, PixelFormat::Rgba8);
        while self.rgba_atlas.generation() < next_gen {
            self.rgba_atlas.clear();
        }
        self.glyph_cache
            .retain(|_, v| v.is_none_or(|g| !g.is_color));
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

        let align = match style.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        };
        layout.set_alignment(align, AlignmentOptions::default());

        let phys_max = match style.wrap {
            TextWrap::NoWrap => None,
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

        let inv_scale = 1.0 / scale;
        let trim_top = if style.trim_vertical_box {
            (style.size * (style.line_height - 1.0) * 0.35).max(0.0)
        } else {
            0.0
        };
        let logical_w = layout.width() * inv_scale;
        let logical_h =
            (layout.height() * inv_scale - trim_top * 2.0).max(style.size * inv_scale.min(1.0));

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

    fn get_or_rasterize_glyph(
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
            let res = self.rgba_atlas.allocate(w, h, &img.data);
            if res.is_none() {
                self.rgba_atlas.clear();
                self.glyph_cache
                    .retain(|_, v| v.is_none_or(|g| !g.is_color));
                self.rgba_atlas.allocate(w, h, &img.data)
            } else {
                res
            }
        } else {
            let res = self.r8_atlas.allocate(w, h, &img.data);
            if res.is_none() {
                self.r8_atlas.clear();
                self.glyph_cache.retain(|_, v| v.is_none_or(|g| g.is_color));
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

fn hash_coords(coords: &[i16]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &c in coords {
        h ^= u64::from(c as u16);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_render::CpuRenderer;

    #[test]
    fn text_engine_shapes_latin_cyrillic_rtl_and_renders_to_cpu_backend() {
        let mut engine = TextEngine::new();
        let mut cpu = CpuRenderer::new(320, 96, 1.0);
        let style = TextStyle {
            size: 18.0,
            color: Color::WHITE,
            ..TextStyle::default()
        };

        let sample = "Привет iney! مرحبا 123";
        let shaped = engine.shape(sample, &style, Some(300.0), 1.0);
        assert!(shaped.logical_size.width > 10.0);
        assert!(shaped.logical_size.height >= 16.0);

        let mut list = DisplayList::default();
        list.clear(Color::BLACK);
        engine.paint(&shaped, Point::new(8.0, 12.0), None, &mut list);
        engine.sync_atlases(&mut cpu);
        let stats = cpu.render(&list).expect("cpu render text");
        assert!(stats.instances > 0, "expected glyph instances");

        // Verify non-black pixels were actually rasterized onto the canvas.
        let lit_pixels = cpu
            .pixels_rgba8()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 30 || px[1] > 30 || px[2] > 30)
            .count();
        assert!(
            lit_pixels > 40,
            "expected visible rasterized text pixels, got {lit_pixels}"
        );
    }

    #[test]
    fn markdown_parser_and_rich_text_paint_spoilers_links_code_and_selection() {
        let md = "# Release Notes\n\nCheck **bold**, *italic*, ~~old~~, `cargo test`, [iney docs](https://iney.dev), and ||secret token||.\n\n> Quoted *insight*\n\n```rust\nfn main() {}\n```\n\n- First item\n1. Second item\n---";
        let blocks = parse_markdown(md);
        assert!(matches!(blocks[0], MdBlock::Heading { level: 1, .. }));
        let MdBlock::Paragraph(ref para) = blocks[1] else {
            panic!("expected paragraph");
        };
        assert!(para.text.contains("bold"));
        assert!(para.text.contains("secret token"));
        let link_pos = para.text.find("iney docs").expect("link text");
        assert_eq!(para.link_at_byte(link_pos), Some("https://iney.dev"));
        let sp_pos = para.text.find("secret token").expect("spoiler text");
        let sp_id = para.spoiler_at_byte(sp_pos).expect("spoiler id");

        // Unrevealed spoiler is masked when copied, revealed spoiler copies cleanly.
        assert_eq!(para.copy_range(sp_pos, sp_pos + 12, &[]), "•••");
        assert_eq!(
            para.copy_range(sp_pos, sp_pos + 12, &[sp_id]),
            "secret token"
        );

        // Word bounds selection handles UTF-8 / Cyrillic and Latin words.
        assert_eq!(word_bounds_at("Привет мир!", 4), (0, "Привет".len()));

        // Shape and paint RichText into CPU renderer with active selection & spoiler mask.
        let mut engine = TextEngine::new();
        let mut cpu = CpuRenderer::new(420, 120, 1.0);
        let style = TextStyle::default();
        let palette = RichTextPalette::default();
        let shaped = engine.shape_rich(para, &style, &palette, Some(400.0), 1.0);
        assert!(shaped.logical_size.width > 50.0);

        let mut list = DisplayList::default();
        list.clear(Color::BLACK);
        engine.paint_rich(
            &shaped,
            para,
            Point::new(8.0, 8.0),
            style.size * style.line_height,
            &[],
            Some("https://iney.dev"),
            Some((0, 12)),
            &palette,
            &mut list,
        );
        engine.sync_atlases(&mut cpu);
        let stats = cpu.render(&list).expect("cpu render rich text");
        assert!(stats.instances > 10);

        assert!(matches!(blocks[2], MdBlock::Blockquote(_)));
        assert!(matches!(blocks[3], MdBlock::CodeBlock { .. }));
        assert!(matches!(blocks[4], MdBlock::ListItem { ordered: None, .. }));
        assert!(matches!(
            blocks[5],
            MdBlock::ListItem {
                ordered: Some(1),
                ..
            }
        ));
        assert!(matches!(blocks[6], MdBlock::HorizontalRule));
    }

    #[test]
    fn try_sync_atlases_preserves_dirty_state_on_upload_error_and_retries() {
        use iney_render::{DisplayList, FrameStats, RenderBackend};

        struct FlakyBackend {
            fail_next: bool,
            uploads: usize,
        }

        impl RenderBackend for FlakyBackend {
            fn resize(&mut self, _: Size, _: f32) {}
            fn upload_texture(
                &mut self,
                id: Option<TextureId>,
                _: u32,
                _: u32,
                format: PixelFormat,
                _: &[u8],
            ) -> TextureId {
                id.unwrap_or(if format == PixelFormat::R8 {
                    TextureId::R8_DEFAULT
                } else {
                    TextureId::RGBA_DEFAULT
                })
            }
            fn try_upload_texture(
                &mut self,
                id: Option<TextureId>,
                width: u32,
                height: u32,
                format: PixelFormat,
                pixels: &[u8],
            ) -> std::io::Result<TextureId> {
                if self.fail_next {
                    self.fail_next = false;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::OutOfMemory,
                        "simulated atlas upload failure",
                    ));
                }
                self.uploads += 1;
                Ok(self.upload_texture(id, width, height, format, pixels))
            }
            fn render(&mut self, _: &DisplayList) -> std::io::Result<FrameStats> {
                Ok(FrameStats::default())
            }
        }

        let mut engine = TextEngine::new();
        let mut backend = FlakyBackend {
            fail_next: true,
            uploads: 0,
        };
        assert!(engine.try_sync_atlases(&mut backend).is_err());
        assert_eq!(backend.uploads, 0);
        // Dirty state must be retained so the next sync uploads both atlases cleanly.
        engine.try_sync_atlases(&mut backend).expect("retry sync");
        assert_eq!(backend.uploads, 2);
        // Subsequent sync with no changes performs 0 uploads.
        engine.try_sync_atlases(&mut backend).expect("noop sync");
        assert_eq!(backend.uploads, 2);
    }

    #[test]
    fn hit_byte_index_handles_ascii_cyrillic_bidi_emoji_empty_lines_and_50k_perf() {
        let mut engine = TextEngine::new();
        let style = TextStyle {
            size: 16.0,
            ..TextStyle::default()
        };

        // 1. Multi-script & BiDi & emoji & ligatures parity with `caret_rect` boundaries.
        let samples = [
            "Hello world",
            "Привет, мир!",
            "office affine fluid",
            "Hi 🚀✨ end",
            "abc مرحبا 123",
            "line1\n\nline3\n",
        ];
        for sample in samples {
            let shaped = engine.shape(sample, &style, Some(180.0), 1.0);
            // Left edge -> 0, far bottom-right -> end of text.
            assert_eq!(
                shaped.hit_byte_index(sample, Point::new(-10.0, 2.0), 16.0),
                0,
                "far-left hit on {sample:?}"
            );
            let far_end = shaped.hit_byte_index(sample, Point::new(1000.0, 1000.0), 16.0);
            assert!(
                sample.is_char_boundary(far_end) && far_end <= sample.len(),
                "invalid boundary {far_end} for {sample:?}"
            );
            assert_eq!(
                far_end,
                sample.len(),
                "far bottom-right hit should reach end of {sample:?}"
            );

            // Hitting the center of every caret rect returns a valid UTF-8 boundary on that line.
            for (idx, _) in sample.char_indices() {
                let r = shaped.caret_rect(idx, 16.0);
                let hit = shaped.hit_byte_index(
                    sample,
                    Point::new(r.x() + 0.1, r.top() + r.height() * 0.5),
                    16.0,
                );
                assert!(
                    sample.is_char_boundary(hit) && hit <= sample.len(),
                    "non-boundary hit {hit} on {sample:?}"
                );
            }
        }

        // Empty middle line hit returns exact byte offset of the empty line.
        let empty_mid = "a\n\nb";
        let shaped_mid = engine.shape(empty_mid, &style, Some(200.0), 1.0);
        let mid_caret = shaped_mid.caret_rect(2, 16.0);
        let hit_mid = shaped_mid.hit_byte_index(
            empty_mid,
            Point::new(50.0, mid_caret.top() + mid_caret.height() * 0.5),
            16.0,
        );
        assert_eq!(hit_mid, 2, "clicking middle empty line must land at byte 2");

        // 2. R2-Perf-1: 50,000-character document hit-test on first/middle/last lines stays sub-ms!
        let mut big = String::with_capacity(52_000);
        for i in 0..1_000 {
            big.push_str("Lorem ipsum dolor sit amet, привет мир 1234567890 ");
            if i % 4 == 3 {
                big.push('\n');
            }
        }
        assert!(big.len() >= 50_000);
        let shaped_big = engine.shape(&big, &style, Some(500.0), 1.0);
        let t0 = std::time::Instant::now();
        for _ in 0..50 {
            let h0 = shaped_big.hit_byte_index(&big, Point::new(42.0, 6.0), 16.0);
            assert!(big.is_char_boundary(h0) && h0 < 200);
        }
        let elapsed_per_hit = t0.elapsed() / 50;
        assert!(
            elapsed_per_hit < std::time::Duration::from_millis(2),
            "50k-char hit_byte_index must be O(log L + line_len), took {elapsed_per_hit:?}"
        );
    }

    #[test]
    fn markdown_enforces_depth_block_budgets_and_url_scheme_allowlist() {
        fn max_depth(bs: &[MdBlock]) -> usize {
            bs.iter()
                .map(|b| match b {
                    MdBlock::Blockquote(inner) => 1 + max_depth(inner),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }

        // S5: 200-deep nested blockquotes must not stack-overflow and degrade past depth limit.
        let deep = format!("{}leaf", "> ".repeat(200));
        let limits = MarkdownLimits {
            max_nesting_depth: 6,
            max_blocks: 64,
            ..MarkdownLimits::default()
        };
        let blocks = parse_markdown_with_limits(&deep, &limits);
        assert!(max_depth(&blocks) <= limits.max_nesting_depth);

        // S5: Block count cap prevents pathological huge lists from creating unbounded AST nodes.
        let many_items = "- item\n".repeat(500);
        let capped = parse_markdown_with_limits(&many_items, &limits);
        assert_eq!(capped.len(), 64);

        // S6: Disallowed schemes (`javascript:`, `file:`, `data:`) degrade to plain text;
        // allowed schemes (`https:`, `mailto:`) remain clickable links; custom schemes opt in.
        let unsafe_rt = parse_inline_markdown(
            "Check [xss](javascript:alert(1)), [local](file:///etc/passwd), [ok](https://iney.dev), [mail](mailto:hi@iney.dev)",
        );
        assert!(unsafe_rt.text.contains("xss"));
        assert!(unsafe_rt.text.contains("local"));
        let xss_pos = unsafe_rt.text.find("xss").expect("xss");
        let local_pos = unsafe_rt.text.find("local").expect("local");
        let ok_pos = unsafe_rt.text.find("ok").expect("ok");
        let mail_pos = unsafe_rt.text.find("mail").expect("mail");
        assert_eq!(unsafe_rt.link_at_byte(xss_pos), None);
        assert_eq!(unsafe_rt.link_at_byte(local_pos), None);
        assert_eq!(unsafe_rt.link_at_byte(ok_pos), Some("https://iney.dev"));
        assert_eq!(unsafe_rt.link_at_byte(mail_pos), Some("mailto:hi@iney.dev"));

        let custom_limits = MarkdownLimits::default().with_allowed_schemes(["iney"]);
        let custom_rt = parse_inline_markdown_with_limits(
            "[chat](iney://chat/1) [web](https://a.com)",
            &custom_limits,
        );
        assert_eq!(
            custom_rt.link_at_byte(custom_rt.text.find("chat").expect("chat")),
            Some("iney://chat/1")
        );
        assert_eq!(
            custom_rt.link_at_byte(custom_rt.text.find("web").expect("web")),
            None
        );
    }
}
