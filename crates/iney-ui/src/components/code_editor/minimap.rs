//! Interactive GPU-accelerated `Canvas` minimap for [`super::code_editor`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use iney_core::{View, WheelEvent, canvas, col, row};
use iney_math::{Color, Corners, Rect};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::{DiagnosticSeverity, SyntaxLanguage, first_token_kind};

use super::apply_ctrl_wheel_zoom;
use super::state::CodeEditorState;
use super::syntax_palette_for_theme;
use crate::theme::Theme;

const MINIMAP_PAD_Y: f32 = 4.0;
const MINIMAP_LINE_STEP: f32 = 3.0;
const MINIMAP_BAR_H: f32 = 2.0;

#[derive(PartialEq, Eq)]
struct MinimapCacheKey {
    content_version: u64,
    diagnostics_version: u64,
    search_version: u64,
    lang: SyntaxLanguage,
    scheme: ColorScheme,
    high_contrast: bool,
    width_px: u32,
    height_px: u32,
}

#[derive(Default)]
struct MinimapCache {
    key: Option<MinimapCacheKey>,
    bars: Vec<(Rect, f32, Color)>,
}

/// Unified coordinate geometry shared by the minimap code stripes, diagnostic/search rails,
/// viewport slider thumb, pointer scrubbing, and accelerated wheel scroll.
///
/// Both short files (`total_lines * 3px < usable_h`) and long files (`total_lines * 3px >= usable_h`)
/// map strictly onto `[track_top .. track_top + content_h]`, so the viewport highlight box ALWAYS
/// aligns 1:1 with the actual visible lines in the code preview.
#[derive(Clone, Copy)]
struct MinimapGeometry {
    total_lines: usize,
    track_top: f32,
    content_h: f32,
    slider_y: f32,
    slider_h: f32,
    track_h: f32,
    max_scroll: f32,
    view_h: f32,
}

impl MinimapGeometry {
    #[inline]
    fn compute(st: &CodeEditorState, line_h: f32, canvas_h: f32) -> Self {
        let lh = line_h.max(10.0);
        let total_lines = st.line_count.get_untracked().max(1);
        let view_h = st.viewport_height.get_untracked().max(lh);
        let total_doc_px = (total_lines as f32 * lh).max(view_h);
        let max_scroll = (total_doc_px - view_h).max(0.0);
        let scroll_y = st.scroll_y.get_untracked().clamp(0.0, max_scroll);

        let pad_y = MINIMAP_PAD_Y.min((canvas_h * 0.2).max(0.0));
        let usable_h = (canvas_h - pad_y * 2.0).max(1.0);
        let natural_h = (total_lines as f32) * MINIMAP_LINE_STEP;
        let content_h = natural_h.min(usable_h).max(1.0);

        let vis_frac = (view_h / total_doc_px).clamp(0.0, 1.0);
        let min_slider = 18.0_f32.min(content_h);
        let slider_h = (vis_frac * content_h).clamp(min_slider, content_h);
        let track_h = (content_h - slider_h).max(0.0);
        let scroll_frac = if max_scroll > 0.0 {
            (scroll_y / max_scroll).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let slider_y = pad_y + scroll_frac * track_h;

        Self {
            total_lines,
            track_top: pad_y,
            content_h,
            slider_y,
            slider_h,
            track_h,
            max_scroll,
            view_h,
        }
    }

    /// Maps a 0-based document line index onto the exact Y coordinate inside the rendered minimap.
    #[inline]
    fn line_to_y(&self, line_idx: usize) -> f32 {
        self.track_top + ((line_idx as f32) / (self.total_lines as f32)) * self.content_h
    }
}

/// Builds the interactive GPU Canvas minimap (`0.0%` CPU when idle; caches syntax micro-bars
/// across scroll ticks so scrolling performs zero re-lexing and zero heap allocations).
pub(super) fn build_minimap(
    theme: Theme,
    state: &CodeEditorState,
    show_minimap_sig: Signal<bool>,
    line_h_sig: Signal<f32>,
    font_size_sig: Signal<f32>,
) -> View {
    let st_mini_draw = state.clone();
    let st_mini_track = state.clone();
    let st_mini_down = state.clone();
    let st_mini_move = state.clone();
    let st_mini_wheel = state.clone();
    let grab_offset = Rc::new(Cell::new(0.0_f32));
    let grab_down = Rc::clone(&grab_offset);
    let grab_move = grab_offset;
    let zoom_accum = Cell::new(0.0_f32);
    let bar_cache = Rc::new(RefCell::new(MinimapCache::default()));

    row()
        .w(84.0)
        .h_full()
        .visible_when(move || show_minimap_sig.get())
        .bind_bg(move || theme.get().bg)
        .child(
            col()
                .w(1.0)
                .h_full()
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        )
        .child(
            col()
                .flex_grow(1.0)
                .h_full()
                .cursor(CursorShape::Pointer)
                .on_pointer_down(move |pos, rect| {
                    let h = rect.height().max(1.0);
                    let local_y = (pos.y - rect.top()).clamp(0.0, h);
                    let lh = line_h_sig.get_untracked();
                    let g = MinimapGeometry::compute(&st_mini_down, lh, h);
                    if g.max_scroll <= 0.0 || g.track_h <= 0.0 {
                        grab_down.set(0.0);
                        return;
                    }
                    if local_y >= g.slider_y && local_y <= g.slider_y + g.slider_h {
                        // Grab the viewport thumb at the exact clicked offset for 1:1 smooth dragging.
                        grab_down.set(local_y - g.slider_y);
                    } else {
                        // Click anywhere outside the thumb: center thumb on pointer and keep dragging.
                        let half = g.slider_h * 0.5;
                        grab_down.set(half);
                        let rel_y = (local_y - g.track_top - half).clamp(0.0, g.track_h);
                        st_mini_down
                            .scroll_to_offset
                            .set(Some((rel_y / g.track_h) * g.max_scroll));
                    }
                })
                .on_pointer_move(move |pos, rect| {
                    let h = rect.height().max(1.0);
                    let local_y = pos.y - rect.top();
                    let lh = line_h_sig.get_untracked();
                    let g = MinimapGeometry::compute(&st_mini_move, lh, h);
                    if g.max_scroll <= 0.0 || g.track_h <= 0.0 {
                        return;
                    }
                    let rel_y = (local_y - g.track_top - grab_move.get()).clamp(0.0, g.track_h);
                    st_mini_move
                        .scroll_to_offset
                        .set(Some((rel_y / g.track_h) * g.max_scroll));
                })
                .on_wheel_event(move |ev: WheelEvent| {
                    if ev.modifiers.ctrl && !ev.modifiers.alt {
                        return apply_ctrl_wheel_zoom(font_size_sig, ev.delta_y, &zoom_accum);
                    }
                    if ev.delta_y.abs() <= 0.01 {
                        return false;
                    }
                    let lh = line_h_sig.get_untracked().max(10.0);
                    let view_h = st_mini_wheel.viewport_height.get_untracked().max(lh);
                    let g = MinimapGeometry::compute(&st_mini_wheel, lh, view_h);
                    if g.max_scroll <= 0.0 {
                        return true;
                    }
                    // Accelerated overview scroll: >=4.5x faster than regular editor wheel (`3.0`),
                    // scaling gently up to ~12x on very large multi-thousand-line files.
                    let length_boost = (g.max_scroll / (g.view_h * 14.0)).clamp(1.0, 2.8);
                    let cur = st_mini_wheel.scroll_y.get_untracked();
                    let next = (cur + ev.delta_y * 13.5 * length_boost).clamp(0.0, g.max_scroll);
                    st_mini_wheel.scroll_to_offset.set(Some(next));
                    true
                })
                .child(
                    canvas(move |ctx| {
                        let sz = ctx.size();
                        if sz.width < 4.0 || sz.height < 4.0 {
                            return;
                        }
                        let tokens = theme.get_untracked();
                        let lh = line_h_sig.get_untracked();
                        let geom = MinimapGeometry::compute(&st_mini_draw, lh, sz.height);

                        // 1. Dynamic viewport slider aligned 1:1 with the rendered code bars.
                        ctx.fill_solid_rect(
                            Rect::new(2.0, geom.slider_y, (sz.width - 4.0).max(4.0), geom.slider_h),
                            Corners::all(4.0_f32.min(geom.slider_h * 0.5)),
                            tokens
                                .text
                                .with_alpha(if tokens.scheme == ColorScheme::Dark {
                                    0.10
                                } else {
                                    0.08
                                }),
                        );

                        // 2. Cached syntax micro-bars + diagnostic/search rails (rebuilt ONLY on content/theme/resize).
                        let lang = st_mini_draw.language.get_untracked();
                        let key = MinimapCacheKey {
                            content_version: st_mini_draw.content_version.get_untracked(),
                            diagnostics_version: st_mini_draw.diagnostics_version.get_untracked(),
                            search_version: st_mini_draw.search_version.get_untracked(),
                            lang,
                            scheme: tokens.scheme,
                            high_contrast: tokens.high_contrast,
                            width_px: sz.width.round() as u32,
                            height_px: sz.height.round() as u32,
                        };
                        let mut cache = bar_cache.borrow_mut();
                        if cache.key.as_ref() != Some(&key) {
                            cache.bars.clear();
                            let palette = syntax_palette_for_theme(theme);
                            let total_lines = geom.total_lines;
                            let max_bars = ((geom.content_h / MINIMAP_LINE_STEP).floor() as usize)
                                .clamp(1, 512);
                            let step = (total_lines as f32 / max_bars as f32).max(1.0);
                            let max_bar_w = (sz.width - 14.0).max(8.0);

                            st_mini_draw.with_doc(|doc| {
                                let mut sample_idx = 0_usize;
                                while sample_idx < max_bars {
                                    let line_idx = ((sample_idx as f32) * step).floor() as usize;
                                    if line_idx >= total_lines {
                                        break;
                                    }
                                    let bar_y = geom.line_to_y(line_idx);
                                    if bar_y + MINIMAP_BAR_H > sz.height {
                                        break;
                                    }
                                    let line = doc.line_str(line_idx).unwrap_or("");
                                    let trimmed = line.trim();
                                    if !trimmed.is_empty() {
                                        let indent =
                                            (line.len() - line.trim_start().len()).min(24) as f32;
                                        let bar_x = 6.0 + indent * 0.7;
                                        let bar_w = ((trimmed.len() as f32) * 0.72)
                                            .clamp(4.0, (max_bar_w - indent * 0.7).max(4.0));
                                        let bar_col = first_token_kind(lang, line)
                                            .map_or(palette.text, |k| palette.color_for(k))
                                            .with_alpha(0.56);
                                        cache.bars.push((
                                            Rect::new(bar_x, bar_y, bar_w, MINIMAP_BAR_H),
                                            1.0,
                                            bar_col,
                                        ));
                                    }
                                    sample_idx += 1;
                                }

                                // Diagnostic markers aligned identically with code lines on the right rail.
                                for diag in doc.diagnostics() {
                                    let line_idx = doc.byte_to_line_col(diag.range.start).0;
                                    let marker_y = geom.line_to_y(line_idx);
                                    let col = match diag.severity {
                                        DiagnosticSeverity::Error => palette.error_underline,
                                        DiagnosticSeverity::Warning => palette.warning_underline,
                                        DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                            palette.info_underline
                                        }
                                    };
                                    cache.bars.push((
                                        Rect::new(sz.width - 7.0, marker_y, 5.0, 3.0),
                                        1.5,
                                        col,
                                    ));
                                }

                                // Search match markers aligned identically with code lines (zero Vec clone).
                                st_mini_draw.search_matches.with_untracked(|matches| {
                                    if !matches.is_empty() {
                                        let hit_col = palette.active_match_bg.with_alpha(0.95);
                                        for m in matches.iter().take(128) {
                                            let line_idx = doc.byte_to_line_col(m.start).0;
                                            let marker_y = geom.line_to_y(line_idx);
                                            cache.bars.push((
                                                Rect::new(sz.width - 13.0, marker_y, 4.0, 2.5),
                                                1.0,
                                                hit_col,
                                            ));
                                        }
                                    }
                                });
                            });
                            cache.key = Some(key);
                        }

                        for &(rect, radius, color) in &cache.bars {
                            ctx.fill_solid_rect(rect, Corners::all(radius), color);
                        }
                    })
                    .w_full()
                    .h_full()
                    .invalidate_canvas_when(move || {
                        let _ = st_mini_track.content_version.get();
                        let _ = st_mini_track.diagnostics_version.get();
                        let _ = st_mini_track.search_version.get();
                        let _ = st_mini_track.scroll_y.get();
                        let _ = st_mini_track.viewport_height.get();
                        let _ = line_h_sig.get();
                        let _ = theme.get();
                    }),
                ),
        )
}
