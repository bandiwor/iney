//! Interactive GPU-accelerated `Canvas` minimap for [`super::code_editor`].

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{View, canvas, col, row};
use iney_math::{Corners, Rect};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::{DiagnosticSeverity, highlight_line};

use super::state::CodeEditorState;
use super::syntax_palette_for_theme;
use crate::theme::Theme;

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

/// Builds the interactive GPU Canvas minimap (`0.0%` CPU when idle; invalidates strictly on signals).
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
                        let palette = syntax_palette_for_theme(theme);
                        let t = theme.get_untracked();
                        let lang = st_mini_draw.language.get_untracked();
                        let total_lines = st_mini_draw.line_count.get_untracked().max(1);
                        let lh = line_h_sig.get_untracked();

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

                        // Sample up to 240 micro-bars across the document height for instant O(1) draw.
                        let max_bars = ((sz.height / 3.0).floor() as usize).clamp(1, 240);
                        let step = (total_lines as f32 / max_bars as f32).max(1.0);
                        let bar_h = 2.0_f32;
                        let max_bar_w = (sz.width - 14.0).max(8.0);
                        let usable_h = (sz.height - 8.0).max(1.0);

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
                                    let spans = highlight_line(lang, line, 0);
                                    let bar_col = spans
                                        .first()
                                        .map_or(palette.text, |sp| palette.color_for(sp.kind))
                                        .with_alpha(0.54);
                                    ctx.fill_solid_rect(
                                        Rect::new(x, y, w, bar_h),
                                        Corners::all(1.0),
                                        bar_col,
                                    );
                                }
                                sample_idx += 1;
                            }

                            // Diagnostic markers on the right minimap rail.
                            let rail_h = (sz.height - 4.0).max(1.0);
                            for diag in doc.diagnostics() {
                                let line_idx = doc.byte_to_line_col(diag.range.start).0;
                                let y = ((line_idx as f32) / (total_lines as f32)) * rail_h + 2.0;
                                let col = match diag.severity {
                                    DiagnosticSeverity::Error => palette.error_underline,
                                    DiagnosticSeverity::Warning => palette.warning_underline,
                                    DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                        palette.info_underline
                                    }
                                };
                                ctx.fill_solid_rect(
                                    Rect::new(sz.width - 7.0, y, 5.0, 3.0),
                                    Corners::all(1.5),
                                    col,
                                );
                            }
                        });

                        // Search match markers on the minimap rail.
                        let matches = st_mini_draw.search_matches.get_untracked();
                        if !matches.is_empty() {
                            let rail_h = (sz.height - 4.0).max(1.0);
                            st_mini_draw.with_doc(|doc| {
                                for m in matches.iter().take(128) {
                                    let line_idx = doc.byte_to_line_col(m.start).0;
                                    let y =
                                        ((line_idx as f32) / (total_lines as f32)) * rail_h + 2.0;
                                    ctx.fill_solid_rect(
                                        Rect::new(sz.width - 13.0, y, 4.0, 2.5),
                                        Corners::all(1.0),
                                        palette.active_match_bg.with_alpha(0.95),
                                    );
                                }
                            });
                        }
                    })
                    .w_full()
                    .h_full()
                    .invalidate_canvas_when(move || {
                        let _ = st_mini_track.version.get();
                        let _ = st_mini_track.scroll_y.get();
                        let _ = st_mini_track.viewport_height.get();
                        let _ = line_h_sig.get();
                        let _ = theme.get();
                    }),
                ),
        )
}
