//! Multi-style rich text spans (bold, italic, underline, strikethrough, inline code, links,
//! interactive spoilers) shaped by `parley` and painted with SDF pills & selection highlights.

use std::borrow::Cow;
use std::num::NonZeroU32;
use std::ops::Range;

use iney_math::{Color, Corners, OptColor, OptF32, Point, Rect, Size};
use iney_render::{DisplayList, TexturedQuad};
use parley::{
    Alignment, AlignmentOptions, FontFamily, FontStyle, FontWeight, LineHeight,
    PositionedLayoutItem, StyleProperty,
};
use swash::FontRef;

use crate::{GlyphKey, ShapedText, TextAlign, TextBrush, TextEngine, TextStyle, TextWrap};

/// Theme-aware colors applied when painting a [`RichText`] block (allows instant theme switches
/// and spoiler toggles without rebuilding the parsed document).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RichTextPalette {
    pub text: Color,
    pub link: Color,
    pub link_hover: Color,
    pub code_fg: Color,
    pub code_bg: Color,
    pub code_border: Color,
    pub spoiler_bg: Color,
    pub spoiler_dot: Color,
    pub selection: Color,
}

impl Default for RichTextPalette {
    fn default() -> Self {
        Self {
            text: Color::WHITE,
            link: Color::oklch(0.75, 0.16, 240.0),
            link_hover: Color::oklch(0.84, 0.18, 240.0),
            code_fg: Color::oklch(0.86, 0.12, 165.0),
            code_bg: Color::oklch(0.24, 0.015, 255.0),
            code_border: Color::oklch(0.36, 0.02, 255.0),
            spoiler_bg: Color::oklch(0.32, 0.025, 255.0),
            spoiler_dot: Color::oklch(0.68, 0.03, 255.0),
            selection: Color::oklch(0.55, 0.18, 255.0).with_alpha(0.42),
        }
    }
}

const SPAN_ITALIC: u8 = 1 << 0;
const SPAN_MONOSPACE: u8 = 1 << 1;
const SPAN_CODE_PILL: u8 = 1 << 2;
const SPAN_UNDERLINE: u8 = 1 << 3;
const SPAN_STRIKETHROUGH: u8 = 1 << 4;
const SPAN_HAS_COLOR: u8 = 1 << 5;

#[derive(Debug, Clone, Default, PartialEq)]
struct RichSpanExtras {
    bg_color: OptColor,
    underline_color: OptColor,
    font_size: OptF32,
    spoiler_id: Option<NonZeroU32>,
    link: Option<String>,
}

const _: () = {
    assert!(size_of::<RichSpanExtras>() == 64);
};

/// Compact 48-byte visual & semantic attributes attached to a UTF-8 byte range inside a
/// [`RichText`] paragraph (down from 128 B; rare decorations live out-of-line so syntax tokens
/// allocate zero extra heap blocks).
#[derive(Debug, Clone, PartialEq)]
pub struct RichSpan {
    pub range: Range<usize>,
    color: Color,
    extras: Option<Box<RichSpanExtras>>,
    weight: u16,
    flags: u8,
}

const _: () = {
    assert!(size_of::<RichSpan>() == 48);
};

impl RichSpan {
    pub const fn new(range: Range<usize>) -> Self {
        Self {
            range,
            color: Color::TRANSPARENT,
            extras: None,
            weight: 0,
            flags: 0,
        }
    }

    #[inline]
    pub const fn weight(&self) -> Option<u16> {
        if self.weight == 0 {
            None
        } else {
            Some(self.weight)
        }
    }

    #[inline]
    pub fn set_weight(&mut self, weight: Option<u16>) {
        self.weight = weight.unwrap_or(0);
    }

    #[inline]
    pub const fn color(&self) -> Option<Color> {
        if (self.flags & SPAN_HAS_COLOR) != 0 {
            Some(self.color)
        } else {
            None
        }
    }

    #[inline]
    pub fn set_color(&mut self, color: Option<Color>) {
        if let Some(c) = color {
            self.color = c;
            self.flags |= SPAN_HAS_COLOR;
        } else {
            self.color = Color::TRANSPARENT;
            self.flags &= !SPAN_HAS_COLOR;
        }
    }

    #[inline]
    fn set_flag(&mut self, bit: u8, v: bool) {
        if v {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    #[inline]
    pub const fn italic(&self) -> bool {
        (self.flags & SPAN_ITALIC) != 0
    }

    #[inline]
    pub fn set_italic(&mut self, v: bool) {
        self.set_flag(SPAN_ITALIC, v);
    }

    #[inline]
    pub const fn monospace(&self) -> bool {
        (self.flags & SPAN_MONOSPACE) != 0
    }

    #[inline]
    pub fn set_monospace(&mut self, v: bool) {
        self.set_flag(SPAN_MONOSPACE, v);
    }

    #[inline]
    pub const fn code_pill(&self) -> bool {
        (self.flags & SPAN_CODE_PILL) != 0
    }

    #[inline]
    pub fn set_code_pill(&mut self, v: bool) {
        self.set_flag(SPAN_CODE_PILL, v);
    }

    #[inline]
    pub const fn underline(&self) -> bool {
        (self.flags & SPAN_UNDERLINE) != 0
    }

    #[inline]
    pub fn set_underline(&mut self, v: bool) {
        self.set_flag(SPAN_UNDERLINE, v);
    }

    #[inline]
    pub const fn strikethrough(&self) -> bool {
        (self.flags & SPAN_STRIKETHROUGH) != 0
    }

    #[inline]
    pub fn set_strikethrough(&mut self, v: bool) {
        self.set_flag(SPAN_STRIKETHROUGH, v);
    }

    #[inline]
    pub fn bg_color(&self) -> Option<Color> {
        self.extras.as_deref().and_then(|e| e.bg_color.get())
    }

    #[inline]
    pub fn set_bg_color(&mut self, color: Option<Color>) {
        if let Some(c) = color {
            self.extras.get_or_insert_with(Box::default).bg_color = OptColor::some(c);
        } else if let Some(e) = self.extras.as_deref_mut() {
            e.bg_color = OptColor::NONE;
        }
    }

    #[inline]
    pub fn underline_color(&self) -> Option<Color> {
        self.extras.as_deref().and_then(|e| e.underline_color.get())
    }

    #[inline]
    pub fn set_underline_color(&mut self, color: Option<Color>) {
        if let Some(c) = color {
            self.extras.get_or_insert_with(Box::default).underline_color = OptColor::some(c);
        } else if let Some(e) = self.extras.as_deref_mut() {
            e.underline_color = OptColor::NONE;
        }
    }

    #[inline]
    pub fn font_size(&self) -> Option<f32> {
        self.extras.as_deref().and_then(|e| e.font_size.get())
    }

    #[inline]
    pub fn set_font_size(&mut self, size: Option<f32>) {
        if let Some(sz) = size {
            self.extras.get_or_insert_with(Box::default).font_size = OptF32::some(sz);
        } else if let Some(e) = self.extras.as_deref_mut() {
            e.font_size = OptF32::NONE;
        }
    }

    #[inline]
    pub fn link(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.link.as_deref())
    }

    #[inline]
    pub fn set_link(&mut self, url: Option<String>) {
        if let Some(u) = url {
            self.extras.get_or_insert_with(Box::default).link = Some(u);
        } else if let Some(e) = self.extras.as_deref_mut() {
            e.link = None;
        }
    }

    #[inline]
    pub fn spoiler_id(&self) -> Option<u32> {
        self.extras
            .as_deref()
            .and_then(|e| e.spoiler_id.map(NonZeroU32::get))
    }

    #[inline]
    pub fn set_spoiler_id(&mut self, id: Option<u32>) {
        if let Some(sid) = id.and_then(NonZeroU32::new) {
            self.extras.get_or_insert_with(Box::default).spoiler_id = Some(sid);
        } else if let Some(e) = self.extras.as_deref_mut() {
            e.spoiler_id = None;
        }
    }

    #[inline]
    fn has_decorations(&self) -> bool {
        (self.flags & (SPAN_CODE_PILL | SPAN_UNDERLINE | SPAN_STRIKETHROUGH)) != 0
            || self.extras.as_deref().is_some_and(|e| {
                e.bg_color.is_some()
                    || e.underline_color.is_some()
                    || e.link.is_some()
                    || e.spoiler_id.is_some()
            })
    }
}

/// A single styled text paragraph with non-empty UTF-8 backing text and ranged style spans.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RichText {
    pub text: String,
    pub spans: Vec<RichSpan>,
    next_spoiler_id: u32,
}

impl RichText {
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            spans: Vec::new(),
            next_spoiler_id: 1,
        }
    }

    pub fn plain(s: impl Into<String>) -> Self {
        Self {
            text: s.into(),
            spans: Vec::new(),
            next_spoiler_id: 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn push(&mut self, s: &str) -> &mut Self {
        self.text.push_str(s);
        self
    }

    pub fn push_span(&mut self, s: &str, mut span: RichSpan) -> &mut Self {
        let start = self.text.len();
        self.text.push_str(s);
        let end = self.text.len();
        if end > start {
            span.range = start..end;
            self.spans.push(span);
        }
        self
    }

    pub fn push_bold(&mut self, s: &str) -> &mut Self {
        let mut span = RichSpan::new(0..0);
        span.set_weight(Some(700));
        self.push_span(s, span)
    }

    pub fn push_italic(&mut self, s: &str) -> &mut Self {
        let mut span = RichSpan::new(0..0);
        span.set_italic(true);
        self.push_span(s, span)
    }

    pub fn push_code(&mut self, s: &str) -> &mut Self {
        let mut span = RichSpan::new(0..0);
        span.set_monospace(true);
        span.set_code_pill(true);
        self.push_span(s, span)
    }

    pub fn push_strike(&mut self, s: &str) -> &mut Self {
        let mut span = RichSpan::new(0..0);
        span.set_strikethrough(true);
        self.push_span(s, span)
    }

    pub fn push_link(&mut self, label: &str, url: impl Into<String>) -> &mut Self {
        let mut span = RichSpan::new(0..0);
        span.set_link(Some(url.into()));
        span.set_weight(Some(500));
        self.push_span(label, span)
    }

    pub fn push_spoiler(&mut self, secret: &str) -> &mut Self {
        let id = self.alloc_spoiler_id();
        let mut span = RichSpan::new(0..0);
        span.set_spoiler_id(Some(id));
        self.push_span(secret, span)
    }

    pub fn alloc_spoiler_id(&mut self) -> u32 {
        let id = self.next_spoiler_id;
        self.next_spoiler_id = self.next_spoiler_id.saturating_add(1);
        id
    }

    /// Returns `true` when any span carries an interactive hyperlink (fast O(1) null check per syntax token).
    #[inline]
    pub fn has_links(&self) -> bool {
        self.spans.iter().any(|s| s.link().is_some())
    }

    /// Returns the URL of the link span covering `byte_idx`, if any.
    pub fn link_at_byte(&self, byte_idx: usize) -> Option<&str> {
        self.spans.iter().rev().find_map(|s| {
            if byte_idx >= s.range.start && byte_idx < s.range.end {
                s.link()
            } else {
                None
            }
        })
    }

    /// Returns the spoiler ID covering `byte_idx`, if any.
    pub fn spoiler_at_byte(&self, byte_idx: usize) -> Option<u32> {
        self.spans.iter().rev().find_map(|s| {
            if byte_idx >= s.range.start && byte_idx < s.range.end {
                s.spoiler_id()
            } else {
                None
            }
        })
    }

    /// Extracts plain text for `[start, end)`, masking any unrevealed spoilers as `"•••"`.
    pub fn copy_range(&self, start: usize, end: usize, revealed_spoilers: &[u32]) -> String {
        let lo = start.min(self.text.len());
        let hi = end.min(self.text.len());
        if lo >= hi {
            return String::new();
        }
        let mut out = String::with_capacity(hi - lo);
        let mut cur = lo;
        while cur < hi {
            if let Some(sp) = self.spans.iter().find(|s| {
                s.spoiler_id()
                    .is_some_and(|id| !revealed_spoilers.contains(&id))
                    && cur >= s.range.start
                    && cur < s.range.end
            }) {
                out.push_str("•••");
                cur = sp.range.end.min(hi);
            } else {
                let next_spoiler = self
                    .spans
                    .iter()
                    .filter(|s| {
                        s.spoiler_id()
                            .is_some_and(|id| !revealed_spoilers.contains(&id))
                            && s.range.start > cur
                            && s.range.start < hi
                    })
                    .map(|s| s.range.start)
                    .min()
                    .unwrap_or(hi);
                if let Some(slice) = self.text.get(cur..next_spoiler) {
                    out.push_str(slice);
                }
                cur = next_spoiler;
            }
        }
        out
    }
}

/// Finds UTF-8 word boundaries `(start, end)` around `byte_idx` for double-click selection.
pub fn word_bounds_at(text: &str, byte_idx: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let clamped = floor_char_boundary(text, byte_idx.min(text.len()));
    let is_word = |c: char| c.is_alphanumeric() || c == '_';

    // Determine whether the clicked char (or preceding char at end-of-string) is a word char.
    let anchor_idx = if clamped < text.len() {
        clamped
    } else {
        text.char_indices().next_back().map_or(0, |(i, _)| i)
    };
    let Some(anchor_ch) = text[anchor_idx..].chars().next() else {
        return (0, 0);
    };
    let match_word = is_word(anchor_ch);
    let match_ws = anchor_ch.is_whitespace();
    let same_class = |c: char| {
        if match_word {
            is_word(c)
        } else if match_ws {
            c.is_whitespace()
        } else {
            !is_word(c) && !c.is_whitespace()
        }
    };

    let mut start = anchor_idx;
    for (i, c) in text[..anchor_idx].char_indices().rev() {
        if same_class(c) {
            start = i;
        } else {
            break;
        }
    }
    let mut end = anchor_idx;
    for (rel_i, c) in text[anchor_idx..].char_indices() {
        if same_class(c) {
            end = anchor_idx + rel_i + c.len_utf8();
        } else {
            break;
        }
    }
    (start, end)
}

#[inline]
fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

impl TextEngine {
    /// Shapes a [`RichText`] paragraph with per-span weights, italics, monospace fonts, sizes,
    /// and theme-aware colors.
    pub fn shape_rich(
        &mut self,
        rich: &RichText,
        base_style: &TextStyle,
        palette: &RichTextPalette,
        max_width: Option<f32>,
        scale_factor: f32,
    ) -> ShapedText {
        let scale = scale_factor.max(0.5);
        let text = &rich.text;
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, scale, true);

        let default_family = resolve_family(base_style.family.as_ref());
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            Cow::Borrowed(default_family),
        )));
        builder.push_default(StyleProperty::FontSize(base_style.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(f32::from(
            base_style.weight,
        ))));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            base_style.line_height,
        )));
        builder.push_default(StyleProperty::Brush(TextBrush(palette.text)));

        let mono_family = resolve_family("monospace");
        for span in &rich.spans {
            if span.range.start >= span.range.end || span.range.end > text.len() {
                continue;
            }
            let r = span.range.clone();
            if let Some(w) = span.weight() {
                builder.push(
                    StyleProperty::FontWeight(FontWeight::new(f32::from(w))),
                    r.clone(),
                );
            }
            if span.italic() {
                builder.push(StyleProperty::FontStyle(FontStyle::Italic), r.clone());
            }
            if span.monospace() {
                builder.push(
                    StyleProperty::FontFamily(FontFamily::Source(Cow::Borrowed(mono_family))),
                    r.clone(),
                );
                builder.push(
                    StyleProperty::FontSize(span.font_size().unwrap_or(base_style.size * 0.90)),
                    r.clone(),
                );
            } else if let Some(sz) = span.font_size() {
                builder.push(StyleProperty::FontSize(sz), r.clone());
            }
            let span_color = if let Some(c) = span.color() {
                Some(c)
            } else if span.link().is_some() {
                Some(palette.link)
            } else if span.code_pill() {
                Some(palette.code_fg)
            } else {
                None
            };
            if let Some(c) = span_color {
                builder.push(StyleProperty::Brush(TextBrush(c)), r);
            }
        }

        let mut layout = builder.build(text);
        let align = match base_style.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        };
        layout.set_alignment(align, AlignmentOptions::default());

        let phys_max = match base_style.wrap {
            TextWrap::NoWrap | TextWrap::Ellipsis => None,
            _ => max_width
                .filter(|w| w.is_finite() && *w > 0.0)
                .map(|w| w * scale),
        };
        layout.break_all_lines(phys_max);

        let inv_scale = 1.0 / scale;
        let logical_w = layout.width() * inv_scale;
        let (trim_top, logical_h) = crate::engine::compute_trim_metrics(&layout, base_style, scale);

        ShapedText {
            layout,
            scale_factor: scale,
            logical_size: Size::new(logical_w, logical_h),
            trim_top,
        }
    }

    /// Paints a shaped [`RichText`] block with inline-code pills, selection highlights,
    /// glyphs, hover link underlines, strikethroughs, and interactive spoiler masks.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_rich(
        &mut self,
        shaped: &ShapedText,
        rich: &RichText,
        origin: Point,
        fallback_line_h: f32,
        revealed_spoilers: &[u32],
        hovered_link: Option<&str>,
        selection: Option<(usize, usize)>,
        palette: &RichTextPalette,
        display_list: &mut DisplayList,
    ) {
        // Fast-path check: 99% of syntax-highlighted code lines carry ONLY foreground colors/weights
        // with zero pills, backgrounds, underlines, links, or spoilers -> zero heap allocations!
        let has_any_deco = rich.spans.iter().any(RichSpan::has_decorations);

        // Reuse `TextEngine::rich_scratch` buffers across calls (zero per-frame heap allocations).
        let mut scratch = std::mem::take(&mut self.rich_scratch);
        scratch.code_pill_indices.clear();
        scratch.bg_indices.clear();
        scratch.deco_indices.clear();
        scratch.unrevealed_spoilers.clear();
        scratch.hovered_link_ranges.clear();

        if has_any_deco {
            for (idx, span) in rich.spans.iter().enumerate() {
                if span.range.start >= span.range.end || !span.has_decorations() {
                    continue;
                }
                if span.code_pill() {
                    scratch.code_pill_indices.push(idx);
                }
                if span.bg_color().is_some() {
                    scratch.bg_indices.push(idx);
                }
                let is_unrevealed_spoiler = span
                    .spoiler_id()
                    .is_some_and(|id| !revealed_spoilers.contains(&id));
                if is_unrevealed_spoiler {
                    scratch.unrevealed_spoilers.push(span.range.clone());
                    scratch.deco_indices.push(idx);
                } else {
                    if span.underline()
                        || span.underline_color().is_some()
                        || span.link().is_some()
                        || span.strikethrough()
                    {
                        scratch.deco_indices.push(idx);
                    }
                    if let Some(hl) = hovered_link
                        && span.link() == Some(hl)
                    {
                        scratch.hovered_link_ranges.push(span.range.clone());
                    }
                }
            }
        }

        // 1. Inline-code background pills & per-span highlight backgrounds (drawn beneath selection & glyphs).
        if !scratch.code_pill_indices.is_empty() {
            sort_span_indices_if_needed(&mut scratch.code_pill_indices, &rich.spans);
            for_each_span_rect(
                shaped,
                rich,
                &scratch.code_pill_indices,
                fallback_line_h,
                &mut scratch.span_active,
                |_span_idx, r| {
                    display_list.push_solid_quad(
                        Rect::new(
                            origin.x + r.x() - 3.0,
                            origin.y + r.y() + 1.0,
                            r.width() + 6.0,
                            (r.height() - 2.0).max(4.0),
                        ),
                        Corners::all(4.5),
                        palette.code_bg,
                        palette.code_border,
                        1.0,
                    );
                },
            );
        }
        if !scratch.bg_indices.is_empty() {
            sort_span_indices_if_needed(&mut scratch.bg_indices, &rich.spans);
            for_each_span_rect(
                shaped,
                rich,
                &scratch.bg_indices,
                fallback_line_h,
                &mut scratch.span_active,
                |span_idx, r| {
                    if let Some(bg) = rich.spans[span_idx].bg_color() {
                        display_list.push_solid_quad(
                            Rect::new(origin.x + r.x(), origin.y + r.y(), r.width(), r.height()),
                            Corners::all(2.5),
                            bg,
                            Color::TRANSPARENT,
                            0.0,
                        );
                    }
                },
            );
        }

        // 2. Active text selection highlight rectangles.
        if let Some((sel_start, sel_end)) = selection
            && sel_start < sel_end
        {
            for r in shaped.selection_rects(sel_start, sel_end, fallback_line_h) {
                display_list.push_solid_quad(
                    Rect::new(origin.x + r.x(), origin.y + r.y(), r.width(), r.height()),
                    Corners::all(3.0),
                    palette.selection,
                    Color::TRANSPARENT,
                    0.0,
                );
            }
        }

        // 3. Shaped glyphs (skipping runs strictly inside unrevealed spoilers so zero text leaks).
        let scale = shaped.scale_factor;
        let inv_scale = 1.0 / scale;
        let r8_tex = self.r8_texture_id();
        let rgba_tex = self.rgba_texture_id();
        let origin_px_x = (origin.x * scale).round();
        let origin_px_y = ((origin.y - shaped.trim_top) * scale).round();
        let has_spoilers = !scratch.unrevealed_spoilers.is_empty();
        let has_hovered_links = !scratch.hovered_link_ranges.is_empty();
        let hinted = scale <= 1.5;

        for line in shaped.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                if has_spoilers {
                    let run_range = run.text_range();
                    if scratch
                        .unrevealed_spoilers
                        .iter()
                        .any(|r| run_range.start >= r.start && run_range.end <= r.end)
                    {
                        continue;
                    }
                }

                let hovered_run_link = has_hovered_links && {
                    let run_range = run.text_range();
                    scratch
                        .hovered_link_ranges
                        .iter()
                        .any(|r| run_range.start < r.end && run_range.end > r.start)
                };
                let tint = if hovered_run_link {
                    palette.link_hover
                } else {
                    glyph_run.style().brush.0
                };

                let font_data = run.font();
                let font_size = run.font_size();
                let size_q4 = (font_size * 4.0).round() as u32;
                let blob_id = font_data.data.id();
                let font_index = font_data.index;
                let mut coord_buf = [0_i16; 8];
                let raw_coords = run.normalized_coords();
                let coord_len = raw_coords.len().min(coord_buf.len());
                for (dst, src) in coord_buf[..coord_len].iter_mut().zip(raw_coords) {
                    *dst = src.to_bits();
                }
                let norm_coords = &coord_buf[..coord_len];
                let coords_hash = crate::hash_coords(norm_coords);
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

        // 4. Underlines, strikethroughs, and Telegram-style masked spoiler pills (single O(lines + runs + decos) pass).
        if !scratch.deco_indices.is_empty() {
            sort_span_indices_if_needed(&mut scratch.deco_indices, &rich.spans);
            for_each_span_rect(
                shaped,
                rich,
                &scratch.deco_indices,
                fallback_line_h,
                &mut scratch.span_active,
                |span_idx, r| {
                    let span = &rich.spans[span_idx];
                    let is_unrevealed_spoiler = span
                        .spoiler_id()
                        .is_some_and(|id| !revealed_spoilers.contains(&id));
                    if is_unrevealed_spoiler {
                        let pill = Rect::new(
                            origin.x + r.x() - 2.0,
                            origin.y + r.y() + 1.0,
                            r.width() + 4.0,
                            (r.height() - 2.0).max(6.0),
                        );
                        display_list.push_solid_quad(
                            pill,
                            Corners::all(4.5),
                            palette.spoiler_bg,
                            palette.spoiler_dot.with_alpha(0.35),
                            1.0,
                        );
                        // Subtle deterministic sparkle dots across the spoiler mask pill.
                        let step = 9.0_f32;
                        let mut x = pill.left() + 5.0;
                        let mut idx = 0_u32;
                        while x + 2.5 < pill.right() - 3.0 {
                            let y_frac = if idx.is_multiple_of(3) {
                                0.32
                            } else if idx % 3 == 1 {
                                0.64
                            } else {
                                0.48
                            };
                            let dot_y = pill.top() + pill.height() * y_frac;
                            display_list.push_solid_quad(
                                Rect::new(x, dot_y, 2.2, 2.2),
                                Corners::all(1.1),
                                palette.spoiler_dot.with_alpha(0.72),
                                Color::TRANSPARENT,
                                0.0,
                            );
                            x += step;
                            idx += 1;
                        }
                        return;
                    }
                    let is_hovered_link = span.link().is_some() && span.link() == hovered_link;
                    if span.underline() || span.underline_color().is_some() || span.link().is_some()
                    {
                        let color = if let Some(uc) = span.underline_color() {
                            uc
                        } else if span.link().is_some() {
                            if is_hovered_link {
                                palette.link_hover
                            } else {
                                palette.link.with_alpha(0.55)
                            }
                        } else {
                            span.color().unwrap_or(palette.text)
                        };
                        let thickness = if span.underline_color().is_some() {
                            1.75
                        } else if is_hovered_link {
                            1.5
                        } else {
                            1.0
                        };
                        display_list.push_solid_quad(
                            Rect::new(
                                origin.x + r.x(),
                                origin.y + r.bottom() - 2.0,
                                r.width(),
                                thickness,
                            ),
                            Corners::ZERO,
                            color,
                            Color::TRANSPARENT,
                            0.0,
                        );
                    }
                    if span.strikethrough() {
                        let color = span.color().unwrap_or(palette.text).with_alpha(0.8);
                        display_list.push_solid_quad(
                            Rect::new(
                                origin.x + r.x(),
                                origin.y + r.y() + r.height() * 0.52,
                                r.width(),
                                1.25,
                            ),
                            Corners::ZERO,
                            color,
                            Color::TRANSPARENT,
                            0.0,
                        );
                    }
                },
            );
        }
        self.rich_scratch = scratch;
    }
}

fn sort_span_indices_if_needed(indices: &mut [usize], spans: &[RichSpan]) {
    let already_sorted = indices
        .windows(2)
        .all(|w| spans[w[0]].range.start <= spans[w[1]].range.start);
    if !already_sorted {
        indices.sort_unstable_by_key(|&i| spans[i].range.start);
    }
}

/// Computes logical per-line bounding rectangles for every span index in `sorted_indices`
/// in a single linear sweep over `shaped.layout.lines()` and `line.runs()` (zero `primary_caret`
/// calls and zero per-span heap allocations).
fn for_each_span_rect(
    shaped: &ShapedText,
    rich: &RichText,
    sorted_indices: &[usize],
    fallback_line_h: f32,
    active: &mut Vec<(usize, f32, f32)>,
    mut emit: impl FnMut(usize, Rect),
) {
    let inv_scale = 1.0 / shaped.scale_factor;
    let mut cursor = 0_usize;

    for line in shaped.layout.lines() {
        let line_range = line.text_range();
        while cursor < sorted_indices.len()
            && rich.spans[sorted_indices[cursor]].range.end <= line_range.start
        {
            cursor += 1;
        }
        if cursor >= sorted_indices.len() {
            break;
        }
        if rich.spans[sorted_indices[cursor]].range.start >= line_range.end {
            continue;
        }

        active.clear();
        let mut scan = cursor;
        while scan < sorted_indices.len() {
            let s_idx = sorted_indices[scan];
            let sr = &rich.spans[s_idx].range;
            if sr.start >= line_range.end {
                break;
            }
            if sr.end > line_range.start {
                active.push((s_idx, f32::INFINITY, f32::NEG_INFINITY));
            }
            scan += 1;
        }
        if active.is_empty() {
            continue;
        }

        let m = line.metrics();
        let top = (m.block_min_coord * inv_scale - shaped.trim_top).max(0.0);
        let h = (m.line_height * inv_scale).max(fallback_line_h);

        let mut run_x = m.offset;
        let mut first_active = 0_usize;
        for run in line.runs() {
            let r_adv = run.advance();
            let r_x0 = run_x;
            let r_x1 = run_x + r_adv;
            run_x = r_x1;

            let r_range = run.text_range();
            if r_range.is_empty() {
                continue;
            }

            let is_rtl = run.is_rtl();
            if !is_rtl {
                while first_active < active.len()
                    && rich.spans[active[first_active].0].range.end <= r_range.start
                {
                    first_active += 1;
                }
            }
            let start_i = if is_rtl { 0 } else { first_active };
            for (s_idx, min_x, max_x) in &mut active[start_i..] {
                let s_range = &rich.spans[*s_idx].range;
                if !is_rtl && s_range.start >= r_range.end {
                    break;
                }
                if s_range.end <= r_range.start || s_range.start >= r_range.end {
                    continue;
                }
                if r_range.start >= s_range.start && r_range.end <= s_range.end {
                    *min_x = min_x.min(r_x0);
                    *max_x = max_x.max(r_x1);
                } else {
                    let mut cx = r_x0;
                    for cl in run.visual_clusters() {
                        let ca = cl.advance();
                        let cr = cl.text_range();
                        if cr.start < s_range.end && cr.end > s_range.start {
                            *min_x = min_x.min(cx);
                            *max_x = max_x.max(cx + ca);
                        }
                        cx += ca;
                    }
                }
            }
        }

        for &(s_idx, min_x, max_x) in active.iter() {
            if min_x.is_finite() && max_x.is_finite() {
                emit(
                    s_idx,
                    Rect::new(
                        min_x * inv_scale,
                        top,
                        ((max_x - min_x) * inv_scale).max(4.0),
                        h,
                    ),
                );
            }
        }
    }
}

pub(crate) fn resolve_family(family: &str) -> &str {
    match family {
        "" | "sans-serif" => {
            "Inter, Adwaita Sans, SF Pro Text, Segoe UI, Noto Sans, Roboto, Liberation Sans, sans-serif"
        }
        "monospace" => {
            "JetBrains Mono, Adwaita Mono, SF Mono, Cascadia Mono, Noto Sans Mono, Liberation Mono, monospace"
        }
        "serif" => "Noto Serif, Liberation Serif, Georgia, serif",
        custom => custom,
    }
}
