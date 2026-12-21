//! Interactive GPU-accelerated `Canvas` minimap for [`super::code_editor`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use iney_core::{View, canvas, col, row};
use iney_math::{Color, Corners, Rect};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::{DiagnosticSeverity, SyntaxLanguage, first_token_kind};

use super::state::CodeEditorState;
use super::syntax_palette_for_theme;
use crate::theme::Theme;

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

/// Computes `(slider_y, slider_h, max_scroll, track_h)` for the minimap viewport indicator.
/// Safely handles tiny heights (`4.0..18.0` px) without `f32::clamp` panics.
#[inline]
fn minimap_slider_metrics(
    st: &CodeEditorState,
    line_h: f32,
    canvas_h: f32,
) -> (f32, f32, f32, f32) {
    let lh = line_h.max(16.0);
    let total_lines = st.line_count.get_untracked().max(1);
    let scroll_y = st.scroll_y.get_untracked();
    let view_h = st.viewport_height.get_untracked().max(lh);
    let total_doc_px = (total_lines as f32 * lh).max(view_h);
    let vis_frac = (view_h / total_doc_px).clamp(0.06, 1.0);
    let min_slider = 18.0_f32.min(canvas_h);
    let slider_h = (vis_frac * canvas_h).clamp(min_slider, canvas_h);
    let max_scroll = (total_doc_px - view_h).max(0.0);
    let track_h = (canvas_h - slider_h).max(0.0);
    let scroll_frac = if max_scroll > 0.0 {
        (scroll_y / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let slider_y = scroll_frac * track_h;
    (slider_y, slider_h, max_scroll, track_h)
}

/// Builds the interactive GPU Canvas minimap (`0.0%` CPU when idle; caches syntax micro-bars
/// across scroll ticks so scrolling performs zero re-lexing and zero heap allocations).
pub(super) fn build_minimap(
    theme: Theme,
    state: &CodeEditorState,
    show_minimap_sig: Signal<bool>,
    line_h_sig: Signal<f32>,
) -> View {
    let st_mini_draw = state.clone();
    let st_mini_track = state.clone();
    let st_mini_down = state.clone();
    let st_mini_move = state.clone();
    let st_mini_wheel = state.clone();
    let grab_offset = Rc::new(Cell::new(0.0_f32));
    let grab_down = Rc::clone(&grab_offset);
    let grab_move = grab_offset;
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
                    let (slider_y, slider_h, max_scroll, track_h) =
                        minimap_slider_metrics(&st_mini_down, lh, h);
                    if max_scroll <= 0.0 || track_h <= 0.0 {
                        grab_down.set(0.0);
                        return;
                    }
                    if local_y >= slider_y && local_y <= slider_y + slider_h {
                        // Grab the viewport thumb at the exact clicked offset for 1:1 smooth dragging.
                        grab_down.set(local_y - slider_y);
                    } else {
                        // Click anywhere outside the thumb: center thumb on pointer and keep dragging.
                        let half = slider_h * 0.5;
                        grab_down.set(half);
                        let desired_y = (local_y - half).clamp(0.0, track_h);
                        st_mini_down
                            .scroll_to_offset
                            .set(Some((desired_y / track_h) * max_scroll));
                    }
                })
                .on_pointer_move(move |pos, rect| {
                    let h = rect.height().max(1.0);
                    let local_y = pos.y - rect.top();
                    let lh = line_h_sig.get_untracked();
                    let (_, _, max_scroll, track_h) = minimap_slider_metrics(&st_mini_move, lh, h);
                    if max_scroll <= 0.0 || track_h <= 0.0 {
                        return;
                    }
                    let desired_y = (local_y - grab_move.get()).clamp(0.0, track_h);
                    st_mini_move
                        .scroll_to_offset
                        .set(Some((desired_y / track_h) * max_scroll));
                })
                .on_wheel(move |_dx, dy| {
                    if dy.abs() <= 0.01 {
                        return false;
                    }
                    let lh = line_h_sig.get_untracked().max(16.0);
                    let view_h = st_mini_wheel.viewport_height.get_untracked().max(lh);
                    let (_, _, max_scroll, _) = minimap_slider_metrics(&st_mini_wheel, lh, view_h);
                    let cur = st_mini_wheel.scroll_y.get_untracked();
                    let next = (cur + dy * 3.0).clamp(0.0, max_scroll);
                    st_mini_wheel.scroll_to_offset.set(Some(next));
                    true
                })
                .child(
                    canvas(move |ctx| {
                        let sz = ctx.size();
                        if sz.width < 4.0 || sz.height < 4.0 {
                            return;
                        }
                        let t = theme.get_untracked();
                        let lh = line_h_sig.get_untracked();

                        // 1. Dynamic viewport slider (cheap single SDF rect; updates on scroll).
                        let (slider_y, slider_h, _, _) =
                            minimap_slider_metrics(&st_mini_draw, lh, sz.height);
                        ctx.fill_solid_rect(
                            Rect::new(2.0, slider_y, (sz.width - 4.0).max(4.0), slider_h),
                            Corners::all(4.0_f32.min(slider_h * 0.5)),
                            t.text.with_alpha(if t.scheme == ColorScheme::Dark {
                                0.09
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
                            scheme: t.scheme,
                            high_contrast: t.high_contrast,
                            width_px: sz.width.round() as u32,
                            height_px: sz.height.round() as u32,
                        };
                        let mut cache = bar_cache.borrow_mut();
                        if cache.key.as_ref() != Some(&key) {
                            cache.bars.clear();
                            let palette = syntax_palette_for_theme(theme);
                            let total_lines = st_mini_draw.line_count.get_untracked().max(1);
                            let max_bars = ((sz.height / 3.0).floor() as usize).clamp(1, 240);
                            let step = (total_lines as f32 / max_bars as f32).max(1.0);
                            let bar_h = 2.0_f32;
                            let max_bar_w = (sz.width - 14.0).max(8.0);
                            let usable_h = (sz.height - 8.0).max(1.0);
                            let rail_h = (sz.height - 4.0).max(1.0);

                            st_mini_draw.with_doc(|doc| {
                                let mut sample_idx = 0_usize;
                                while sample_idx < max_bars {
                                    let line_idx = ((sample_idx as f32) * step).floor() as usize;
                                    if line_idx >= total_lines {
                                        break;
                                    }
                                    let y = if total_lines <= max_bars {
                                        (line_idx as f32) * 3.0 + 4.0
                                    } else {
                                        ((line_idx as f32) / (total_lines as f32)) * usable_h + 4.0
                                    };
                                    if y + bar_h > sz.height {
                                        break;
                                    }
                                    let line = doc.line_str(line_idx).unwrap_or("");
                                    let trimmed = line.trim();
                                    if !trimmed.is_empty() {
                                        let indent =
                                            (line.len() - line.trim_start().len()).min(24) as f32;
                                        let x = 6.0 + indent * 0.7;
                                        let w = ((trimmed.len() as f32) * 0.72)
                                            .clamp(4.0, (max_bar_w - indent * 0.7).max(4.0));
                                        let bar_col = first_token_kind(lang, line)
                                            .map_or(palette.text, |k| palette.color_for(k))
                                            .with_alpha(0.54);
                                        cache.bars.push((Rect::new(x, y, w, bar_h), 1.0, bar_col));
                                    }
                                    sample_idx += 1;
                                }

                                // Diagnostic markers on the right minimap rail.
                                for diag in doc.diagnostics() {
                                    let line_idx = doc.byte_to_line_col(diag.range.start).0;
                                    let y =
                                        ((line_idx as f32) / (total_lines as f32)) * rail_h + 2.0;
                                    let col = match diag.severity {
                                        DiagnosticSeverity::Error => palette.error_underline,
                                        DiagnosticSeverity::Warning => palette.warning_underline,
                                        DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                            palette.info_underline
                                        }
                                    };
                                    cache.bars.push((
                                        Rect::new(sz.width - 7.0, y, 5.0, 3.0),
                                        1.5,
                                        col,
                                    ));
                                }

                                // Search match markers on the minimap rail (borrowed without cloning Vec).
                                st_mini_draw.search_matches.with_untracked(|matches| {
                                    if !matches.is_empty() {
                                        let hit_col = palette.active_match_bg.with_alpha(0.95);
                                        for m in matches.iter().take(128) {
                                            let line_idx = doc.byte_to_line_col(m.start).0;
                                            let y = ((line_idx as f32) / (total_lines as f32))
                                                * rail_h
                                                + 2.0;
                                            cache.bars.push((
                                                Rect::new(sz.width - 13.0, y, 4.0, 2.5),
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
