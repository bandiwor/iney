//! Interactive GPU-accelerated `Canvas` minimap for [`super::code_editor`].

use std::rc::Rc;

use iney_core::{View, canvas, col, row};
use iney_math::{Corners, Point, Rect};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::{DiagnosticSeverity, highlight_line};

use super::state::CodeEditorState;
use super::syntax_palette_for_theme;
use crate::theme::Theme;

/// Builds the interactive GPU Canvas minimap (`0.0%` CPU when idle; invalidates strictly on signals).
pub(super) fn build_minimap(
    theme: Theme,
    state: &CodeEditorState,
    show_minimap_sig: Signal<bool>,
    line_h: f32,
) -> View {
    let st_mini_draw = state.clone();
    let st_mini_track = state.clone();
    let st_mini_down = state.clone();
    let st_mini_move = state.clone();

    let scrub_minimap = Rc::new(move |st: &CodeEditorState, pos: Point, rect: Rect| {
        let total = st.line_count.get_untracked().max(1);
        let ratio = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let target_line = ((ratio * (total.saturating_sub(1) as f32)).round() as usize)
            .min(total.saturating_sub(1));
        st.scroll_to_line.set(Some(target_line));
    });
    let scrub_down = Rc::clone(&scrub_minimap);
    let scrub_move = scrub_minimap;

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
                .on_pointer_down(move |pos, rect| scrub_down(&st_mini_down, pos, rect))
                .on_pointer_move(move |pos, rect| scrub_move(&st_mini_move, pos, rect))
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
                        let scroll_y = st_mini_draw.scroll_y.get_untracked();
                        let view_h = st_mini_draw.viewport_height.get_untracked().max(line_h);

                        // Viewport indicator slider box (clamped inside canvas height even when min height applies).
                        let total_doc_px = (total_lines as f32 * line_h).max(view_h);
                        let vis_frac = (view_h / total_doc_px).clamp(0.06, 1.0);
                        let slider_h = (vis_frac * sz.height).clamp(18.0, sz.height);
                        let max_scroll = (total_doc_px - view_h).max(0.0);
                        let scroll_frac = if max_scroll > 0.0 {
                            (scroll_y / max_scroll).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let slider_y = scroll_frac * (sz.height - slider_h).max(0.0);
                        ctx.fill_solid_rect(
                            Rect::new(2.0, slider_y, (sz.width - 4.0).max(4.0), slider_h),
                            Corners::all(4.0),
                            t.text.with_alpha(if t.scheme == ColorScheme::Dark {
                                0.06
                            } else {
                                0.055
                            }),
                        );

                        // Sample up to 240 micro-bars across the document height for instant O(1) draw.
                        let max_bars = ((sz.height / 3.0).floor() as usize).clamp(1, 240);
                        let step = (total_lines as f32 / max_bars as f32).max(1.0);
                        let bar_h = 2.0_f32;
                        let max_bar_w = (sz.width - 14.0).max(8.0);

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
                                    ((line_idx as f32) / (total_lines as f32)) * (sz.height - 8.0)
                                        + 4.0
                                };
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
                            for diag in doc.diagnostics() {
                                let line_idx = doc.byte_to_line_col(diag.range.start).0;
                                let y = ((line_idx as f32) / (total_lines as f32))
                                    * (sz.height - 4.0)
                                    + 2.0;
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
                            st_mini_draw.with_doc(|doc| {
                                for m in matches.iter().take(128) {
                                    let line_idx = doc.byte_to_line_col(m.start).0;
                                    let y = ((line_idx as f32) / (total_lines as f32))
                                        * (sz.height - 4.0)
                                        + 2.0;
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
                        let _ = theme.get();
                    }),
                ),
        )
}
