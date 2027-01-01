//! Virtualized, multi-cursor IDE code editor component (`code_editor`) built directly atop
//! `iney-core` (`virtual_list`, `rich_text`, `canvas`) and `iney-text::CodeDocument`.
//!
//! Architecture & performance:
//! - `O(visible)` virtualized line rows with zero per-line reactive subscriptions;
//! - Decoupled GPU `Canvas` underlay (active-line tint, continuous multi-line selection bars,
//!   single vertical gutter hairline) and `Canvas` caret overlay (multi-cursor carets on top of
//!   glyphs) — moving cursors or dragging selections triggers **zero** `VirtualList` row rebuilds
//!   and **zero** Parley text re-shapes;
//! - Single-line typing selectively refreshes ONLY the edited row via `RefreshVirtualIndices`;
//! - Cached `OKLCH` [`SyntaxPalette`] and cached `Canvas` minimap (`0` re-lexing while scrolling).

mod minimap;
mod plugin;
mod popups;
mod snippet;
mod state;
mod vim;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use iney_core::{
    Align, Justify, PointerDownEvent, Role, View, WheelEvent, canvas, rich_text, row, scoped_view,
    stack, text, virtual_list,
};
use iney_math::{Corners, Edges, Point, Rect, Transform2D};
use iney_platform::{ColorScheme, CursorShape, ImeEvent};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_runtime::{TaskHandle, sleep, spawn_local};
use iney_text::{
    CodeDocument, Cursor, DiagnosticSeverity, RichTextPalette, SyntaxPalette, TextAlign, TextWrap,
    line_to_rich_text,
};

pub use plugin::{AutoClosePairsPlugin, CodeEditorPlugin, PluginAction};
pub use state::{
    CodeEditorConfig, CodeEditorState, CompletionEdit, CompletionItem, CompletionKind,
    CompletionPopupState, CompletionTrigger, DEFAULT_EDITOR_FONT_SIZE, EDITOR_FONT_ZOOM_STEP,
    HoverPopupState, MAX_EDITOR_FONT_SIZE, MIN_EDITOR_FONT_SIZE, gutter_width_for_font,
    line_height_for_font,
};
pub use vim::{VimHostAction, VimMode, VimPaneDir};

use crate::theme::Theme;

/// Computes (and caches) the theme-synchronized `OKLCH` [`SyntaxPalette`] matching `tokens`.
#[inline]
fn syntax_palette_for_tokens(t: &crate::theme::ThemeTokens) -> SyntaxPalette {
    static DARK: OnceLock<SyntaxPalette> = OnceLock::new();
    static LIGHT: OnceLock<SyntaxPalette> = OnceLock::new();
    static HC_DARK: OnceLock<SyntaxPalette> = OnceLock::new();
    static HC_LIGHT: OnceLock<SyntaxPalette> = OnceLock::new();

    if t.high_contrast {
        if t.scheme == ColorScheme::Dark {
            *HC_DARK.get_or_init(|| SyntaxPalette::high_contrast(true))
        } else {
            *HC_LIGHT.get_or_init(|| SyntaxPalette::high_contrast(false))
        }
    } else if t.scheme == ColorScheme::Dark {
        *DARK.get_or_init(SyntaxPalette::dark)
    } else {
        *LIGHT.get_or_init(SyntaxPalette::light)
    }
}

/// Computes (and caches) the theme-synchronized `OKLCH` [`SyntaxPalette`] matching `theme`.
#[must_use]
pub fn syntax_palette_for_theme(theme: Theme) -> SyntaxPalette {
    let t = theme.get_untracked();
    syntax_palette_for_tokens(&t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSelectMode {
    Char {
        anchor: usize,
    },
    MultiCursor,
    Word {
        anchor_start: usize,
        anchor_end: usize,
    },
    Line {
        anchor_line: usize,
    },
}

#[derive(Clone, Copy)]
struct LineMetrics {
    line_h: f32,
    font_sz: f32,
    char_w: f32,
    gutter_w: f32,
    code_pad_x: f32,
    show_line_numbers: bool,
}

#[inline]
fn line_char_col(line: &str, byte_offset_in_line: usize) -> usize {
    let mut b = byte_offset_in_line.min(line.len());
    while b > 0 && !line.is_char_boundary(b) {
        b -= 1;
    }
    if line.is_ascii() {
        b
    } else {
        line[..b].chars().count()
    }
}

fn build_line_row(
    theme: Theme,
    st_item: &CodeEditorState,
    line_idx: usize,
    m: LineMetrics,
) -> View {
    let t = theme.get_untracked();
    let palette = syntax_palette_for_tokens(&t);
    let lang = st_item.language.get_untracked();

    // Borrow the line slice directly inside `with_doc` — zero per-line `String` clone!
    let (rich, worst_diag) = st_item.with_doc(|doc| {
        let range = doc.line_range(line_idx).unwrap_or(0..0);
        let line_start = range.start;
        let line_end = range.end;
        let line_text = doc.text().get(range.clone()).unwrap_or("");
        let mut diags_local = Vec::new();
        let mut worst: Option<DiagnosticSeverity> = None;
        doc.for_each_diagnostic_on_line(line_idx, |d| {
            let lo = d.range.start.max(line_start).min(line_end);
            let hi = d.range.end.max(lo).min(line_end);
            diags_local.push(((lo - line_start)..(hi - line_start), d.severity));
            worst = Some(match (worst, d.severity) {
                (Some(DiagnosticSeverity::Error), _) | (_, DiagnosticSeverity::Error) => {
                    DiagnosticSeverity::Error
                }
                (Some(DiagnosticSeverity::Warning), _) | (_, DiagnosticSeverity::Warning) => {
                    DiagnosticSeverity::Warning
                }
                _ => d.severity,
            });
        });

        // Borrow search matches in O(log M) via `partition_point` — zero Vec cloning per line!
        let mut search_local = Vec::new();
        let active_local = st_item.search_matches.with_untracked(|matches| {
            if matches.is_empty() {
                return None;
            }
            let active_idx = st_item.active_match.get_untracked();
            let first = matches.partition_point(|hit| hit.end <= line_start);
            for hit in &matches[first..] {
                if hit.start >= line_end {
                    break;
                }
                let lo = hit.start.max(line_start) - line_start;
                let hi = hit.end.min(line_end) - line_start;
                if lo < hi {
                    search_local.push(lo..hi);
                }
            }
            matches.get(active_idx).and_then(|hit| {
                if hit.end > line_start && hit.start < line_end {
                    let lo = hit.start.max(line_start) - line_start;
                    let hi = hit.end.min(line_end) - line_start;
                    (lo < hi).then_some(lo..hi)
                } else {
                    None
                }
            })
        });

        let rich = line_to_rich_text(
            line_text,
            lang,
            &palette,
            &[],
            &search_local,
            active_local.as_ref(),
            &diags_local,
        );
        (rich, worst)
    });
    let rich_pal = RichTextPalette {
        text: palette.text,
        selection: palette.selection_bg,
        ..RichTextPalette::default()
    };

    let scroll_x_sig = st_item.scroll_x;
    let left_pad = if m.show_line_numbers {
        // Reserve 1px for the shared vertical gutter hairline drawn once in `underlay_canvas`.
        m.code_pad_x + 1.0
    } else {
        m.code_pad_x
    };
    // Bind horizontal scroll as a paint-only transform so scrolling long lines never rebuilds
    // or re-shapes `VirtualList` rows!
    let rich_view = rich_text(rich)
        .non_selectable()
        .rich_palette(rich_pal)
        .font_family("monospace")
        .font_size(m.font_sz)
        .line_height(1.25)
        .text_wrap(TextWrap::NoWrap)
        .trim_text_box()
        .bind_transform(move || {
            let sx = scroll_x_sig.get().max(0.0);
            if sx > 0.25 {
                Transform2D::translate(-sx, 0.0)
            } else {
                Transform2D::IDENTITY
            }
        });

    let code_cell = stack()
        .flex_grow(1.0)
        .min_w(0.0)
        .h(m.line_h)
        .padding(Edges::new(0.0, m.code_pad_x, 0.0, left_pad))
        .align(Align::Start)
        .justify(Justify::Center)
        .cursor(CursorShape::Text)
        .clip()
        .child(rich_view);

    let mut line_row = row().w_full().h(m.line_h).align_center();

    if m.show_line_numbers {
        let diag_dot = match worst_diag {
            Some(DiagnosticSeverity::Error) => Some(palette.error_underline),
            Some(DiagnosticSeverity::Warning) => Some(palette.warning_underline),
            Some(DiagnosticSeverity::Info | DiagnosticSeverity::Hint) => {
                Some(palette.info_underline)
            }
            None => None,
        };
        let mut gutter = row()
            .w(m.gutter_w)
            .h(m.line_h)
            .px(10.0)
            .gap(5.0)
            .align_center()
            .justify(Justify::End)
            .cursor(CursorShape::Pointer);
        if let Some(dot_col) = diag_dot {
            gutter = gutter.child(row().w(6.0).h(6.0).rounded(3.0).bg(dot_col));
        }
        gutter = gutter.child(
            text(format!("{}", line_idx + 1))
                .font_family("monospace")
                .font_size((m.font_sz - 1.5).max(5.5))
                .text_align(TextAlign::End)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .text_color(t.text_muted.with_alpha(0.62)),
        );
        line_row = line_row.child(gutter);
    }

    line_row.child(code_cell)
}

/// Callback invoked when the user right-clicks inside the code editor viewport.
pub type CodeEditorContextHandler = Rc<dyn Fn(Point)>;

/// Interactive IDE code editor widget with virtualized syntax-highlighted lines, multi-cursor
/// carets, multi-line mouse-drag selection, inline diagnostic underlines, gutter line numbers,
/// and a GPU `Canvas` minimap.
pub fn code_editor(theme: Theme, state: &CodeEditorState, config: CodeEditorConfig) -> View {
    code_editor_with_context(theme, state, config, None)
}

/// Interactive IDE [`code_editor`] variant with a right-click context menu handler that preserves
/// active selections while focusing the editor.
pub fn code_editor_with_context(
    theme: Theme,
    state: &CodeEditorState,
    config: CodeEditorConfig,
    on_context_menu: Option<CodeEditorContextHandler>,
) -> View {
    let state = state.clone();
    scoped_view(move |_| code_editor_inner(theme, &state, config, on_context_menu))
}

/// Applies `Ctrl+Wheel` zoom to `font_size_sig` (scroll up = zoom in, scroll down = zoom out).
/// Fires immediately on discrete wheel notches (`|dy| >= 6.0`) and smoothly accumulates fine
/// high-resolution trackpad deltas without jitter.
pub(super) fn apply_ctrl_wheel_zoom(
    font_size_sig: Signal<f32>,
    delta_y: f32,
    accum: &Cell<f32>,
) -> bool {
    if delta_y.abs() <= 0.01 {
        return true;
    }
    let dir = if delta_y.abs() >= 6.0 {
        accum.set(0.0);
        if delta_y < 0.0 { 1.0_f32 } else { -1.0_f32 }
    } else {
        let next_acc = accum.get() + delta_y;
        if next_acc.abs() >= 6.0 {
            accum.set(0.0);
            if next_acc < 0.0 { 1.0_f32 } else { -1.0_f32 }
        } else {
            accum.set(next_acc);
            return true;
        }
    };
    let cur = font_size_sig.get_untracked();
    let step = if cur >= 32.0 {
        EDITOR_FONT_ZOOM_STEP * 2.0
    } else if cur <= 10.5 {
        1.0
    } else {
        EDITOR_FONT_ZOOM_STEP
    };
    let next = (cur + dir * step).clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
    if (next - cur).abs() > 0.05 {
        font_size_sig.set(next);
    }
    true
}

fn metrics_for_font(font_sz: f32, config: CodeEditorConfig) -> LineMetrics {
    let clamped = font_sz.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
    let line_h = if config.font_size_signal.is_none() && (clamped - config.font_size).abs() < 0.05 {
        config.line_height.max(10.0)
    } else {
        line_height_for_font(clamped)
    };
    let char_w = clamped * 0.602;
    let gutter_w = if config.show_line_numbers {
        gutter_width_for_font(clamped)
    } else {
        0.0
    };
    LineMetrics {
        line_h,
        font_sz: clamped,
        char_w,
        gutter_w,
        code_pad_x: 12.0,
        show_line_numbers: config.show_line_numbers,
    }
}

fn code_editor_inner(
    theme: Theme,
    state: &CodeEditorState,
    config: CodeEditorConfig,
    on_context_menu: Option<CodeEditorContextHandler>,
) -> View {
    let font_size_sig = if let Some(shared) = config.font_size_signal {
        shared
    } else {
        state.set_font_size(config.font_size);
        state.font_size
    };
    let init_metrics = metrics_for_font(font_size_sig.get_untracked(), config);
    let line_h_sig = create_signal(init_metrics.line_h);

    let show_minimap_sig = if let Some(shared) = config.minimap_visible {
        shared
    } else {
        state.show_minimap.set(config.show_minimap);
        state.show_minimap
    };

    // Re-tint visible syntax-highlighted lines immediately when Theme switches Dark/Light/HighContrast.
    let full_ver_theme = state.full_lines_version;
    let theme_init = Cell::new(false);
    create_effect(move || {
        let _ = theme.get();
        if theme_init.replace(true) {
            full_ver_theme.update(|v| *v = v.wrapping_add(1));
        }
    });

    // Update virtual list item height & re-materialize visible rows when editor font size zooms.
    let full_ver_zoom = state.full_lines_version;
    let zoom_init = Cell::new(false);
    create_effect(move || {
        let fsz = font_size_sig.get();
        let next_lh = metrics_for_font(fsz, config).line_h;
        if (line_h_sig.get_untracked() - next_lh).abs() > 0.05 {
            line_h_sig.set(next_lh);
        }
        if zoom_init.replace(true) {
            full_ver_zoom.update(|v| *v = v.wrapping_add(1));
        }
    });

    // Automatically keep the primary cursor horizontally scrolled into view on long lines!
    let st_horiz = state.clone();
    create_effect(move || {
        let (_, col_1based) = st_horiz.cursor_line_col.get();
        let fsz = font_size_sig.get();
        let vp_w = st_horiz.viewport_width.get();
        let m = metrics_for_font(fsz, config);
        let gutter_total = if m.show_line_numbers {
            m.gutter_w + 1.0
        } else {
            0.0
        };
        let code_view_w = (vp_w - gutter_total - m.code_pad_x * 2.0).max(40.0);
        let caret_x = (col_1based.saturating_sub(1) as f32) * m.char_w;
        let cur_sx = st_horiz.scroll_x.get_untracked();
        let margin = (m.char_w * 4.0).min(code_view_w * 0.25);
        let next_sx = if caret_x < cur_sx + margin {
            (caret_x - margin).max(0.0)
        } else if caret_x > cur_sx + code_view_w - margin {
            (caret_x - code_view_w + margin).max(0.0)
        } else {
            cur_sx
        };
        if (next_sx - cur_sx).abs() > 0.5 {
            st_horiz.scroll_x.set(next_sx);
        }
    });

    let initial_lines = state.line_count.get_untracked();
    let st_item = state.clone();
    let st_underlay_draw = state.clone();
    let st_underlay_track = state.clone();
    let st_caret_draw = state.clone();
    let st_caret_track = state.clone();
    let st_key = state.clone();
    let st_paste = state.clone();
    let st_ime = state.clone();
    let st_scroll = state.clone();
    let st_layout = state.clone();
    let st_down = state.clone();
    let st_move = state.clone();

    // Layer 1 (Underlay): active-line band, continuous multi-line selection highlights,
    // and ONE shared 1px vertical gutter hairline (painted underneath glyphs; zero row rebuilds!).
    let underlay_canvas = canvas(move |ctx| {
        let sz = ctx.size();
        if sz.width < 2.0 || sz.height < 2.0 {
            return;
        }
        let t = theme.get_untracked();
        let palette = syntax_palette_for_theme(theme);
        let m = metrics_for_font(font_size_sig.get_untracked(), config);
        let scroll_y = st_underlay_draw.scroll_y.get_untracked().max(0.0);
        let scroll_x = st_underlay_draw.scroll_x.get_untracked().max(0.0);
        let gutter_total = if m.show_line_numbers {
            m.gutter_w + 1.0
        } else {
            0.0
        };
        let code_origin_x = gutter_total + m.code_pad_x;

        st_underlay_draw.with_doc(|doc| {
            let total_lines = doc.line_count();
            if total_lines == 0 {
                return;
            }
            let first_vis = ((scroll_y / m.line_h).floor() as usize).min(total_lines - 1);
            let last_vis =
                (((scroll_y + sz.height) / m.line_h).ceil() as usize).min(total_lines - 1);
            let any_sel = doc.cursors().iter().any(|c| !c.is_collapsed());

            // Continuous full-height selection rectangles across visible lines,
            // or a subtle active-line tint band when all cursors are collapsed.
            // Highlight active snippet tabstop placeholders (e.g. `foo(|arg1|, arg2)`) cleanly.
            let snippet_stops: Vec<(std::ops::Range<usize>, bool)> = {
                let stack = st_underlay_draw.snippet_stack.borrow();
                if let Some(top) = stack.last() {
                    top.highlight_ranges()
                        .iter()
                        .enumerate()
                        .map(|(i, r)| (r.clone(), i == top.active_idx))
                        .collect()
                } else {
                    Vec::new()
                }
            };
            for (stop_range, is_active_stop) in snippet_stops {
                let (s_line, s_col_b) = doc.byte_to_line_col(stop_range.start);
                let (e_line, e_col_b) = doc.byte_to_line_col(stop_range.end);
                if s_line != e_line || s_line < first_vis || s_line > last_vis {
                    continue;
                }
                let txt = doc.line_str(s_line).unwrap_or("");
                let c0 = line_char_col(txt, s_col_b);
                let c1 = line_char_col(txt, e_col_b);
                let raw_x0 = code_origin_x + (c0 as f32) * m.char_w - scroll_x;
                let raw_w = ((c1.saturating_sub(c0)) as f32 * m.char_w).max(m.char_w * 0.65);
                let x0 = raw_x0.max(gutter_total);
                let x1 = (raw_x0 + raw_w).min(sz.width);
                if x1 > x0 {
                    let y = (s_line as f32) * m.line_h - scroll_y;
                    let bg_alpha = if is_active_stop { 0.22 } else { 0.12 };
                    ctx.fill_solid_rect(
                        Rect::new(x0, y + 1.0, x1 - x0, (m.line_h - 2.0).max(4.0)),
                        Corners::all(3.0),
                        t.accent.with_alpha(bg_alpha),
                    );
                    ctx.fill_solid_rect(
                        Rect::new(x0, y + m.line_h - 2.0, x1 - x0, 1.5),
                        Corners::all(1.0),
                        t.accent
                            .with_alpha(if is_active_stop { 0.85 } else { 0.45 }),
                    );
                }
            }

            if any_sel {
                for c in doc.cursors() {
                    if c.is_collapsed() {
                        continue;
                    }
                    let sel_start = c.start();
                    let sel_end = c.end();
                    let l0 = doc.byte_to_line_col(sel_start).0.max(first_vis);
                    let l1 = doc.byte_to_line_col(sel_end).0.min(last_vis);
                    for line_idx in l0..=l1 {
                        let Some(range) = doc.line_range(line_idx) else {
                            continue;
                        };
                        let txt = doc.text().get(range.clone()).unwrap_or("");
                        let crosses_newline = sel_start <= range.end && sel_end > range.end;
                        let lo = sel_start.max(range.start);
                        let hi = sel_end.min(range.end);
                        if lo >= hi && !crosses_newline {
                            continue;
                        }
                        let start_col = if lo <= range.start {
                            0
                        } else {
                            line_char_col(txt, lo - range.start)
                        };
                        let mut end_col = if hi >= range.end {
                            if txt.is_ascii() {
                                txt.len()
                            } else {
                                txt.chars().count()
                            }
                        } else {
                            line_char_col(txt, hi - range.start)
                        };
                        if crosses_newline {
                            end_col = end_col.max(start_col) + 1;
                        }
                        if end_col > start_col {
                            let raw_x0 = code_origin_x + (start_col as f32) * m.char_w - scroll_x;
                            let raw_w = ((end_col - start_col) as f32 * m.char_w).max(m.char_w);
                            let x0 = raw_x0.max(gutter_total);
                            let x1 = (raw_x0 + raw_w).min(sz.width);
                            if x1 > x0 {
                                let y = (line_idx as f32) * m.line_h - scroll_y;
                                ctx.fill_solid_rect(
                                    Rect::new(x0, y, x1 - x0, m.line_h),
                                    Corners::all(2.0),
                                    palette.selection_bg,
                                );
                            }
                        }
                    }
                }
            } else {
                let primary_line = doc.primary_line_col().0;
                if primary_line >= first_vis && primary_line <= last_vis {
                    let y = (primary_line as f32) * m.line_h - scroll_y;
                    let band_col = t.surface.with_alpha(if t.scheme == ColorScheme::Dark {
                        0.55
                    } else {
                        0.65
                    });
                    ctx.fill_solid_rect(
                        Rect::new(0.0, y, sz.width, m.line_h),
                        Corners::ZERO,
                        band_col,
                    );
                    if m.show_line_numbers {
                        ctx.fill_solid_rect(
                            Rect::new(0.0, y + 2.0, 2.0, (m.line_h - 4.0).max(4.0)),
                            Corners::all(1.0),
                            t.accent.with_alpha(0.85),
                        );
                    }
                }
            }
        });

        // Shared 1px vertical gutter hairline spanning the viewport height.
        if m.show_line_numbers {
            ctx.fill_solid_rect(
                Rect::new(m.gutter_w, 0.0, 1.0, sz.height),
                Corners::ZERO,
                t.border_subtle.with_alpha(0.65),
            );
        }
    })
    .w_full()
    .h_full()
    .inert(true)
    .invalidate_canvas_when(move || {
        let _ = st_underlay_track.cursor_version.get();
        let _ = st_underlay_track.snippet_version.get();
        let _ = st_underlay_track.scroll_y.get();
        let _ = st_underlay_track.scroll_x.get();
        let _ = line_h_sig.get();
        let _ = theme.get();
    });

    // Layer 2 (Middle): O(visible) virtualized syntax-highlighted line rows.
    // Restore prior scroll position if this `CodeEditorState` is being re-mounted (e.g. tab switch)
    // so `VirtualListState` and `state.scroll_y` stay 100% aligned from frame 0.
    let saved_scroll_y = state.scroll_y.get_untracked();
    if saved_scroll_y > 0.5 {
        state.scroll_to_offset.set(Some(saved_scroll_y));
    }
    let wheel_zoom_accum = Rc::new(Cell::new(0.0_f32));
    let wheel_zoom_lines = Rc::clone(&wheel_zoom_accum);
    let lines_view = virtual_list(initial_lines, init_metrics.line_h, false, move |line_idx| {
        let m = metrics_for_font(font_size_sig.get_untracked(), config);
        build_line_row(theme, &st_item, line_idx, m)
    })
    .w_full()
    .h_full()
    .flex_grow(1.0)
    .gap(0.0)
    .on_wheel_event(move |ev: WheelEvent| {
        if ev.modifiers.ctrl && !ev.modifiers.alt {
            apply_ctrl_wheel_zoom(font_size_sig, ev.delta_y, &wheel_zoom_lines)
        } else {
            false
        }
    })
    .bind_virtual_count(state.line_count.read_only())
    .bind_virtual_item_height(line_h_sig)
    .bind_virtual_refresh(state.full_lines_version)
    .bind_virtual_refresh_indices(state.dirty_line_indices)
    .bind_virtual_scroll_to(state.scroll_to_line)
    .bind_virtual_scroll_offset(state.scroll_to_offset)
    .on_scroll_state(move |_, y| {
        if (st_scroll.scroll_y.get_untracked() - y).abs() > 0.05 {
            st_scroll.scroll_y.set(y);
        }
    })
    .on_layout_size(move |sz| {
        if sz.height > 1.0 && (st_layout.viewport_height.get_untracked() - sz.height).abs() > 0.5 {
            st_layout.viewport_height.set(sz.height);
        }
        if sz.width > 1.0 && (st_layout.viewport_width.get_untracked() - sz.width).abs() > 0.5 {
            st_layout.viewport_width.set(sz.width);
        }
    });

    // Layer 3 (Top overlay, inert): crisp 2px multi-cursor vertical carets drawn above text glyphs.
    let caret_canvas = canvas(move |ctx| {
        let sz = ctx.size();
        if sz.width < 2.0 || sz.height < 2.0 {
            return;
        }
        let t = theme.get_untracked();
        let m = metrics_for_font(font_size_sig.get_untracked(), config);
        let scroll_y = st_caret_draw.scroll_y.get_untracked().max(0.0);
        let scroll_x = st_caret_draw.scroll_x.get_untracked().max(0.0);
        let gutter_total = if m.show_line_numbers {
            m.gutter_w + 1.0
        } else {
            0.0
        };
        let code_origin_x = gutter_total + m.code_pad_x;
        let caret_h = (m.line_h - 3.0).max(12.0);
        let caret_y_pad = (m.line_h - caret_h) * 0.5;

        st_caret_draw.with_doc(|doc| {
            let total_lines = doc.line_count();
            if total_lines == 0 {
                return;
            }
            let first_vis = ((scroll_y / m.line_h).floor() as usize).min(total_lines - 1);
            let last_vis =
                (((scroll_y + sz.height) / m.line_h).ceil() as usize).min(total_lines - 1);
            let vim_active = config.vim_mode_signal.map_or_else(
                || st_caret_draw.vim_enabled.get_untracked(),
                Signal::get_untracked,
            );
            let vim_mode = st_caret_draw.vim_mode.get_untracked();
            let vim_pending = !st_caret_draw
                .vim_pending_keys
                .with_untracked(String::is_empty);
            for c in doc.cursors() {
                let (head_line, col_b) = doc.byte_to_line_col(c.head);
                if head_line < first_vis || head_line > last_vis {
                    continue;
                }
                let txt = doc.line_str(head_line).unwrap_or("");
                let col_chars = line_char_col(txt, col_b);
                let caret_x = code_origin_x + (col_chars as f32) * m.char_w - scroll_x;
                if caret_x >= gutter_total - 1.0 && caret_x <= sz.width {
                    let y = (head_line as f32) * m.line_h - scroll_y + caret_y_pad;
                    if vim_active && vim_mode != VimMode::Insert {
                        let block_w = m.char_w.max(7.0);
                        if vim_pending {
                            // Operator-pending half-height bottom block cursor (classic Vim).
                            let half_h = (caret_h * 0.42).max(5.0);
                            ctx.fill_solid_rect(
                                Rect::new(caret_x, y + caret_h - half_h, block_w, half_h),
                                Corners::all(1.5),
                                t.warning.with_alpha(0.75),
                            );
                        } else {
                            let tint = match vim_mode {
                                VimMode::Visual | VimMode::VisualLine => t.warning,
                                _ => t.accent,
                            };
                            ctx.fill_solid_rect(
                                Rect::new(caret_x, y, block_w, caret_h),
                                Corners::all(2.0),
                                tint.with_alpha(0.45),
                            );
                            ctx.fill_solid_rect(
                                Rect::new(caret_x, y, 2.0, caret_h),
                                Corners::all(1.0),
                                tint,
                            );
                        }
                    } else {
                        ctx.fill_solid_rect(
                            Rect::new(caret_x, y, 2.0, caret_h),
                            Corners::all(1.0),
                            t.accent,
                        );
                    }
                }
            }
        });
    })
    .w_full()
    .h_full()
    .inert(true)
    .invalidate_canvas_when(move || {
        let _ = st_caret_track.cursor_version.get();
        let _ = st_caret_track.scroll_y.get();
        let _ = st_caret_track.scroll_x.get();
        let _ = st_caret_track.vim_enabled.get();
        let _ = st_caret_track.vim_mode.get();
        let _ = st_caret_track.vim_pending_keys.get();
        if let Some(vs) = config.vim_mode_signal {
            let _ = vs.get();
        }
        let _ = line_h_sig.get();
        let _ = theme.get();
    });

    // Coordinate -> (line_idx, byte_offset, in_gutter) helper shared between pointer-down & drag.
    let map_point =
        move |doc: &CodeDocument, scroll_x: f32, scroll_y: f32, pos: Point, rect: Rect| {
            let m = metrics_for_font(font_size_sig.get_untracked(), config);
            let gutter_total = if m.show_line_numbers {
                m.gutter_w + 1.0
            } else {
                0.0
            };
            let total = doc.line_count().max(1);
            let rel_y = (pos.y - rect.top()) + scroll_y;
            let line_idx = if rel_y <= 0.0 {
                0
            } else {
                ((rel_y / m.line_h).floor() as usize).min(total - 1)
            };
            let in_gutter = m.show_line_numbers && pos.x < rect.left() + gutter_total;
            let rel_x = (pos.x - (rect.left() + gutter_total + m.code_pad_x) + scroll_x).max(0.0);
            let col_chars = (rel_x / m.char_w).round() as usize;
            let byte = doc.line_col_chars_to_byte(line_idx, col_chars);
            (line_idx, byte, in_gutter, m.line_h)
        };

    let drag_mode = Rc::new(Cell::new(DragSelectMode::Char { anchor: 0 }));
    let drag_mode_down = Rc::clone(&drag_mode);
    let drag_mode_move = drag_mode;

    // Stable viewport stack owns pointer-down & drag-move capture so refreshing VirtualList rows
    // never drops drag capture — enabling seamless multi-line, word, and gutter-line drag selection!
    let mut editor_viewport = stack()
        .flex_grow(1.0)
        .min_w(0.0)
        .h_full()
        .cursor(CursorShape::Text)
        .clip()
        .on_wheel_event(move |ev: WheelEvent| {
            if ev.modifiers.ctrl && !ev.modifiers.alt {
                apply_ctrl_wheel_zoom(font_size_sig, ev.delta_y, &wheel_zoom_accum)
            } else {
                false
            }
        })
        .on_pointer_event(move |ev: PointerDownEvent| {
            st_down.dismiss_completion();
            st_down.dismiss_hover();
            st_down.clear_snippets();
            if st_down.is_vim_enabled(config)
                && matches!(
                    st_down.vim_mode.get_untracked(),
                    VimMode::Visual | VimMode::VisualLine
                )
            {
                st_down.set_vim_mode(VimMode::Normal);
            }
            let scroll_x = st_down.scroll_x.get_untracked();
            let scroll_y = st_down.scroll_y.get_untracked();
            let mut ctrl_click_target: Option<(usize, usize)> = None;
            st_down.with_doc_mut(|doc| {
                let (line_idx, byte, in_gutter, _) =
                    map_point(doc, scroll_x, scroll_y, ev.pos, ev.rect);
                if in_gutter || ev.click_count >= 3 {
                    if ev.modifiers.shift && in_gutter {
                        let anchor_line = doc.byte_to_line_col(doc.primary_cursor().anchor).0;
                        let (lo_line, hi_line) = if line_idx >= anchor_line {
                            (anchor_line, line_idx)
                        } else {
                            (line_idx, anchor_line)
                        };
                        let start = doc.line_full_range(lo_line).map_or(0, |r| r.start);
                        let end = doc
                            .line_full_range(hi_line)
                            .map_or(doc.text().len(), |r| r.end);
                        if line_idx >= anchor_line {
                            doc.set_selection(start, end);
                        } else {
                            doc.set_selection(end, start);
                        }
                        drag_mode_down.set(DragSelectMode::Line { anchor_line });
                    } else {
                        let r = doc
                            .line_full_range(line_idx)
                            .unwrap_or_else(|| 0..doc.text().len());
                        doc.set_selection(r.start, r.end);
                        drag_mode_down.set(DragSelectMode::Line {
                            anchor_line: line_idx,
                        });
                    }
                } else if ev.click_count == 2 {
                    let r = doc.word_range_at(byte);
                    doc.set_selection(r.start, r.end);
                    drag_mode_down.set(DragSelectMode::Word {
                        anchor_start: r.start,
                        anchor_end: r.end,
                    });
                } else if ev.modifiers.alt {
                    doc.add_cursor(Cursor::caret(byte));
                    drag_mode_down.set(DragSelectMode::MultiCursor);
                } else if ev.modifiers.shift {
                    let anchor = doc.primary_cursor().anchor;
                    doc.set_selection(anchor, byte);
                    drag_mode_down.set(DragSelectMode::Char { anchor });
                } else {
                    doc.set_cursor(byte);
                    drag_mode_down.set(DragSelectMode::Char { anchor: byte });
                    if ev.modifiers.ctrl && ev.click_count == 1 {
                        let (_, col_b) = doc.byte_to_line_col(byte);
                        let line_str = doc.line_str(line_idx).unwrap_or("");
                        let mut valid = col_b.min(line_str.len());
                        while valid > 0 && !line_str.is_char_boundary(valid) {
                            valid -= 1;
                        }
                        let utf16 = line_str[..valid].encode_utf16().count();
                        ctrl_click_target = Some((line_idx, utf16));
                    }
                }
            });
            st_down.sync_cursor_only(false);
            st_down.focus.focus();
            if let Some((line_idx, utf16)) = ctrl_click_target {
                st_down.emit_ctrl_click(line_idx, utf16);
            }
        })
        .on_pointer_move(move |pos, rect| {
            let scroll_x = st_move.scroll_x.get_untracked();
            let scroll_y = st_move.scroll_y.get_untracked();
            let (changed, auto_scroll_line) = st_move.with_doc_mut(|doc| {
                let total = doc.line_count().max(1);
                let (line_idx, byte, _, cur_line_h) = map_point(doc, scroll_x, scroll_y, pos, rect);
                let prev_single = (doc.cursors().len() == 1).then(|| doc.cursors()[0]);
                let prev_multi = prev_single.is_none().then(|| doc.cursors().to_vec());

                match drag_mode_move.get() {
                    DragSelectMode::Char { anchor } => {
                        doc.set_selection(anchor, byte);
                    }
                    DragSelectMode::MultiCursor => {
                        doc.set_last_cursor_head(byte);
                    }
                    DragSelectMode::Word {
                        anchor_start,
                        anchor_end,
                    } => {
                        let cur_word = doc.word_range_at(byte);
                        if byte < anchor_start {
                            doc.set_selection(anchor_end, cur_word.start);
                        } else if byte > anchor_end {
                            doc.set_selection(anchor_start, cur_word.end);
                        } else {
                            doc.set_selection(anchor_start, anchor_end);
                        }
                    }
                    DragSelectMode::Line { anchor_line } => {
                        if line_idx >= anchor_line {
                            let start = doc.line_full_range(anchor_line).map_or(0, |r| r.start);
                            let end = doc
                                .line_full_range(line_idx)
                                .map_or(doc.text().len(), |r| r.end);
                            doc.set_selection(start, end);
                        } else {
                            let anchor = doc
                                .line_full_range(anchor_line)
                                .map_or(doc.text().len(), |r| r.end);
                            let head = doc.line_full_range(line_idx).map_or(0, |r| r.start);
                            doc.set_selection(anchor, head);
                        }
                    }
                }

                let auto_scroll = if pos.y < rect.top() + cur_line_h * 0.35 && line_idx > 0 {
                    Some(line_idx.saturating_sub(1))
                } else if pos.y > rect.bottom() - cur_line_h * 0.35 && line_idx + 1 < total {
                    Some((line_idx + 1).min(total - 1))
                } else {
                    None
                };

                let cursors_changed = if let Some(prev) = prev_single {
                    doc.cursors().len() != 1 || doc.cursors()[0] != prev
                } else {
                    prev_multi
                        .as_deref()
                        .is_none_or(|prev| doc.cursors() != prev)
                };
                (cursors_changed, auto_scroll)
            });

            if changed {
                st_move.sync_cursor_only(false);
            }
            if let Some(target_line) = auto_scroll_line {
                st_move.scroll_to_line.set(Some(target_line));
            }
        })
        .child(underlay_canvas)
        .child(lines_view)
        .child(caret_canvas)
        .child(popups::build_completion_popup(
            theme,
            state,
            config,
            font_size_sig,
        ))
        .child(popups::build_hover_popup(
            theme,
            state,
            config,
            font_size_sig,
        ));

    // Debounced pointer-dwell hover listener for LSP symbol documentation tooltips.
    {
        let hover_alive = Rc::new(Cell::new(true));
        let hover_timer: Rc<std::cell::RefCell<Option<TaskHandle>>> =
            Rc::new(std::cell::RefCell::new(None));
        let last_word: Rc<Cell<Option<(usize, usize, usize)>>> = Rc::new(Cell::new(None));

        let st_hm = state.clone();
        let alive_hm = Rc::clone(&hover_alive);
        let timer_hm = Rc::clone(&hover_timer);
        let last_hm = Rc::clone(&last_word);

        let st_leave = state.clone();
        let timer_leave = Rc::clone(&hover_timer);
        let last_leave = Rc::clone(&last_word);

        let alive_unmount = hover_alive;
        let timer_unmount = hover_timer;

        editor_viewport = editor_viewport
            .on_hover_move(move |pos, rect| {
                if !alive_hm.get()
                    || st_hm
                        .completion
                        .with_untracked(|c| c.open && !c.filtered.is_empty())
                {
                    return;
                }
                let scroll_x = st_hm.scroll_x.get_untracked();
                let scroll_y = st_hm.scroll_y.get_untracked();
                let target = st_hm.with_doc(|doc| {
                    let m = metrics_for_font(font_size_sig.get_untracked(), config);
                    let gutter_total = if m.show_line_numbers {
                        m.gutter_w + 1.0
                    } else {
                        0.0
                    };
                    if m.show_line_numbers && pos.x < rect.left() + gutter_total {
                        return None;
                    }
                    let total = doc.line_count();
                    if total == 0 {
                        return None;
                    }
                    let rel_y = (pos.y - rect.top()) + scroll_y;
                    if rel_y < 0.0 {
                        return None;
                    }
                    let line_idx = (rel_y / m.line_h).floor() as usize;
                    if line_idx >= total {
                        return None;
                    }
                    let rel_x = pos.x - (rect.left() + gutter_total + m.code_pad_x) + scroll_x;
                    if rel_x < 0.0 {
                        return None;
                    }
                    let col_chars = (rel_x / m.char_w).floor() as usize;
                    let line_str = doc.line_str(line_idx)?;
                    let ch = line_str.chars().nth(col_chars)?;
                    if !(ch.is_alphanumeric() || ch == '_') {
                        return None;
                    }
                    let byte = doc.line_col_chars_to_byte(line_idx, col_chars);
                    let wr = doc.word_range_at(byte);
                    let (_, col_b) = doc.byte_to_line_col(byte);
                    let mut valid = col_b.min(line_str.len());
                    while valid > 0 && !line_str.is_char_boundary(valid) {
                        valid -= 1;
                    }
                    let col_utf16 = line_str[..valid].encode_utf16().count();
                    Some((line_idx, wr.start, wr.end, col_utf16, col_chars))
                });

                let Some((line_idx, w_start, w_end, col_utf16, col_chars)) = target else {
                    if last_hm.take().is_some() {
                        if let Some(h) = timer_hm.borrow_mut().take() {
                            h.cancel();
                        }
                        st_hm.dismiss_hover();
                    }
                    return;
                };
                let key = (line_idx, w_start, w_end);
                if last_hm.get() == Some(key) {
                    return;
                }
                last_hm.set(Some(key));
                if let Some(h) = timer_hm.borrow_mut().take() {
                    h.cancel();
                }
                st_hm.dismiss_hover();

                let st_fire = st_hm.clone();
                let alive_fire = Rc::clone(&alive_hm);
                let last_fire = Rc::clone(&last_hm);
                let handle = spawn_local(async move {
                    sleep(Duration::from_millis(420)).await;
                    if alive_fire.get() && last_fire.get() == Some(key) {
                        st_fire.emit_hover_request(line_idx, col_utf16, col_chars);
                    }
                });
                *timer_hm.borrow_mut() = Some(handle);
            })
            .on_hover(move |hovered| {
                if !hovered {
                    last_leave.set(None);
                    if let Some(h) = timer_leave.borrow_mut().take() {
                        h.cancel();
                    }
                    st_leave.dismiss_hover();
                }
            })
            .on_unmount(move || {
                alive_unmount.set(false);
                if let Some(h) = timer_unmount.borrow_mut().take() {
                    h.cancel();
                }
            });
    }

    if let Some(ctx_cb) = on_context_menu {
        let st_rc = state.clone();
        editor_viewport = editor_viewport.on_right_click(move |pos| {
            st_rc.focus.focus();
            ctx_cb(pos);
        });
    }

    let minimap_view =
        minimap::build_minimap(theme, state, show_minimap_sig, line_h_sig, font_size_sig);

    row()
        .w_full()
        .h_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .role(Role::TextInput)
        .aria_label("Code editor")
        .focus_handle(state.focus)
        .bind_bg(move || theme.get().bg)
        .bind_focus_ring(move || theme.get().focus_ring)
        .clip()
        .on_key_event(move |ev, kctx| st_key.handle_key_event(ev, kctx, config))
        .on_paste(move |txt| {
            if config.read_only
                || txt.is_empty()
                || (st_paste.is_vim_enabled(config)
                    && st_paste.vim_mode.get_untracked() != VimMode::Insert)
            {
                return false;
            }
            st_paste.insert_text(txt);
            true
        })
        .on_ime(move |ev| {
            if !config.read_only
                && (!st_ime.is_vim_enabled(config)
                    || st_ime.vim_mode.get_untracked() == VimMode::Insert)
                && let ImeEvent::Commit(committed) = ev
                && !committed.is_empty()
            {
                st_ime.insert_text(committed);
            }
        })
        .child(editor_viewport)
        .child(minimap_view)
}
