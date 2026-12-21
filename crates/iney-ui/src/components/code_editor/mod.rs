//! Virtualized, multi-cursor IDE code editor component (`code_editor`) built directly atop
//! `iney-core` (`virtual_list`, `rich_text`, `canvas`) and `iney-text::CodeDocument`.
//!
//! Features:
//! - `O(visible)` virtualized line rendering supporting 100k+ line buffers with `0.0%` idle CPU;
//! - Syntax highlighting (`Rust`, `.iney` DSL, `JSON`, `TOML`) synced to the active OKLCH [`Theme`];
//! - Multi-cursor editing (`Alt+Click`, `Ctrl+D` add next match), `Shift+Click` range select,
//!   double-click word select, atomic Undo/Redo (`Ctrl+Z`/`Ctrl+Y`), auto-indent `Enter`,
//!   `Tab`/`Shift+Tab` indent/outdent, `Ctrl+/` toggle line comment, clipboard (`Ctrl+C`/`X`/`V`),
//!   and native IME composition;
//! - Inline search match highlighting, active match navigation, and diagnostic underlines + gutter dots;
//! - Interactive GPU-accelerated `Canvas` minimap with dirty-invalidation and click/drag scrubbing.

mod minimap;
mod state;

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{
    Align, Justify, PointerDownEvent, Role, View, col, rich_text, row, scoped_view, stack, text,
    virtual_list,
};
use iney_math::{Color, Point, Rect, Transform2D};
use iney_platform::{ColorScheme, CursorShape, ImeEvent};
use iney_reactive::{create_effect, create_signal};
use iney_text::{
    CodeDocument, Cursor, DiagnosticSeverity, RichTextPalette, SyntaxPalette, TextAlign, TextWrap,
    line_to_rich_text,
};

pub use state::{
    CodeEditorConfig, CodeEditorState, DEFAULT_EDITOR_FONT_SIZE, EDITOR_FONT_ZOOM_STEP,
    MAX_EDITOR_FONT_SIZE, MIN_EDITOR_FONT_SIZE, gutter_width_for_font, line_height_for_font,
};

use crate::theme::Theme;

/// Computes the theme-synchronized `OKLCH` [`SyntaxPalette`] matching `theme`.
#[must_use]
pub fn syntax_palette_for_theme(theme: Theme) -> SyntaxPalette {
    let t = theme.get_untracked();
    if t.high_contrast {
        SyntaxPalette::high_contrast(t.scheme == ColorScheme::Dark)
    } else if t.scheme == ColorScheme::Dark {
        SyntaxPalette::dark()
    } else {
        SyntaxPalette::light()
    }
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

fn build_line_row(
    theme: Theme,
    st_item: &CodeEditorState,
    line_idx: usize,
    m: LineMetrics,
) -> View {
    let palette = syntax_palette_for_theme(theme);
    let lang = st_item.language.get_untracked();
    let active_match_range = st_item.search_matches.with_untracked(|matches| {
        let idx = st_item.active_match.get_untracked();
        matches.get(idx).cloned()
    });
    let all_matches = st_item.search_matches.get_untracked();

    let (
        line_text,
        line_start,
        line_end,
        is_primary_line,
        has_any_selection,
        sel_char_spans,
        caret_cols,
        diags_local,
        worst_diag,
    ) = st_item.with_doc(|doc| {
        let range = doc.line_range(line_idx).unwrap_or(0..0);
        let txt = doc.text().get(range.clone()).unwrap_or("").to_owned();
        let line_chars = txt.chars().count();
        let primary_line = doc.primary_line_col().0;
        let any_sel = doc.cursors().iter().any(|c| !c.is_collapsed());
        let mut sel_cols: Vec<(usize, usize)> = Vec::new();
        let mut carets = Vec::new();
        for c in doc.cursors() {
            let head_line = doc.byte_to_line_col(c.head).0;
            if head_line == line_idx {
                let col_b = c.head.saturating_sub(range.start).min(txt.len());
                let mut cb = col_b;
                while cb > 0 && !txt.is_char_boundary(cb) {
                    cb -= 1;
                }
                carets.push(txt[..cb].chars().count());
            }
            if !c.is_collapsed() {
                let sel_start = c.start();
                let sel_end = c.end();
                let crosses_newline = sel_start <= range.end && sel_end > range.end;
                let lo = sel_start.max(range.start);
                let hi = sel_end.min(range.end);
                if lo < hi || crosses_newline {
                    let start_col = if lo <= range.start {
                        0
                    } else {
                        let mut b = (lo - range.start).min(txt.len());
                        while b > 0 && !txt.is_char_boundary(b) {
                            b -= 1;
                        }
                        txt[..b].chars().count()
                    };
                    let mut end_col = if hi >= range.end {
                        line_chars
                    } else {
                        let mut b = (hi - range.start).min(txt.len());
                        while b > 0 && !txt.is_char_boundary(b) {
                            b -= 1;
                        }
                        txt[..b].chars().count()
                    };
                    // Extend by 1 char width when the selection includes this line's trailing `\n`
                    // (ensures empty selected lines and multi-line tails look continuous!).
                    if crosses_newline {
                        end_col = end_col.max(start_col) + 1;
                    }
                    if end_col > start_col {
                        sel_cols.push((start_col, end_col));
                    }
                }
            }
        }
        let mut diags = Vec::new();
        let mut worst: Option<DiagnosticSeverity> = None;
        for d in doc.diagnostics_for_line(line_idx) {
            let lo = d.range.start.max(range.start).min(range.end);
            let hi = d.range.end.max(lo).min(range.end);
            diags.push(((lo - range.start)..(hi - range.start), d.severity));
            worst = Some(match (worst, d.severity) {
                (Some(DiagnosticSeverity::Error), _) | (_, DiagnosticSeverity::Error) => {
                    DiagnosticSeverity::Error
                }
                (Some(DiagnosticSeverity::Warning), _) | (_, DiagnosticSeverity::Warning) => {
                    DiagnosticSeverity::Warning
                }
                _ => d.severity,
            });
        }
        (
            txt,
            range.start,
            range.end,
            primary_line == line_idx,
            any_sel,
            sel_cols,
            carets,
            diags,
            worst,
        )
    });

    let mut search_local = Vec::new();
    for hit in &all_matches {
        if hit.end > line_start && hit.start < line_end {
            let lo = hit.start.max(line_start) - line_start;
            let hi = hit.end.min(line_end) - line_start;
            if lo < hi {
                search_local.push(lo..hi);
            }
        }
    }
    let active_local = active_match_range.and_then(|hit| {
        if hit.end > line_start && hit.start < line_end {
            let lo = hit.start.max(line_start) - line_start;
            let hi = hit.end.min(line_end) - line_start;
            (lo < hi).then_some(lo..hi)
        } else {
            None
        }
    });

    // Render syntax + search + diagnostic underlines; selection highlights are painted as
    // full-height flush bars underneath the glyphs so multi-line selection has zero seams.
    let rich = line_to_rich_text(
        &line_text,
        lang,
        &palette,
        &[],
        &search_local,
        active_local.as_ref(),
        &diags_local,
    );
    let rich_pal = RichTextPalette {
        text: palette.text,
        selection: palette.selection_bg,
        ..RichTextPalette::default()
    };

    let mut code_cell = stack()
        .flex_grow(1.0)
        .min_w(0.0)
        .h(m.line_h)
        .px(m.code_pad_x)
        .align(Align::Start)
        .justify(Justify::Center)
        .cursor(CursorShape::Text)
        .clip();

    let scroll_x = st_item.scroll_x.get_untracked().max(0.0);

    // Continuous full-height selection rectangles behind syntax-highlighted text.
    for (start_col, end_col) in sel_char_spans {
        let sel_x = (start_col as f32) * m.char_w - scroll_x;
        let sel_w = ((end_col - start_col) as f32 * m.char_w).max(m.char_w);
        code_cell = code_cell.child(
            row()
                .w(sel_w)
                .h(m.line_h)
                .rounded(2.0)
                .transform(Transform2D::translate(sel_x, 0.0))
                .bg(palette.selection_bg),
        );
    }

    let mut rich_view = rich_text(rich)
        .non_selectable()
        .rich_palette(rich_pal)
        .font_family("monospace")
        .font_size(m.font_sz)
        .line_height(1.25)
        .text_wrap(TextWrap::NoWrap)
        .trim_text_box();
    if scroll_x > 0.25 {
        rich_view = rich_view.transform(Transform2D::translate(-scroll_x, 0.0));
    }
    code_cell = code_cell.child(rich_view);

    // Paint crisp multi-cursor vertical carets directly on active lines!
    for col_chars in caret_cols {
        let caret_x = (col_chars as f32) * m.char_w - scroll_x;
        code_cell = code_cell.child(
            row()
                .w(2.0)
                .h((m.line_h - 3.0).max(12.0))
                .rounded(1.0)
                .transform(Transform2D::translate(caret_x, 0.0))
                .bind_bg(move || theme.get().accent),
        );
    }

    let mut line_row = row().w_full().h(m.line_h).align_center().bind_bg(move || {
        let t = theme.get();
        if is_primary_line && !has_any_selection {
            t.surface.with_alpha(if t.scheme == ColorScheme::Dark {
                0.55
            } else {
                0.65
            })
        } else {
            Color::TRANSPARENT
        }
    });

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
                .font_size(m.font_sz - 1.5)
                .text_align(TextAlign::End)
                .text_wrap(TextWrap::NoWrap)
                .trim_text_box()
                .bind_text_color(move || {
                    let t = theme.get();
                    if is_primary_line {
                        t.text
                    } else {
                        t.text_muted.with_alpha(0.58)
                    }
                }),
        );
        line_row = line_row.child(gutter).child(
            row()
                .w(1.0)
                .h(m.line_h)
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        );
    }

    line_row.child(code_cell)
}

/// Interactive IDE code editor widget with virtualized syntax-highlighted lines, multi-cursor
/// carets, multi-line mouse-drag selection, inline diagnostic underlines, gutter line numbers,
/// and a GPU `Canvas` minimap.
pub fn code_editor(theme: Theme, state: &CodeEditorState, config: CodeEditorConfig) -> View {
    let state = state.clone();
    scoped_view(move |_| code_editor_inner(theme, &state, config))
}

fn metrics_for_font(font_sz: f32, config: CodeEditorConfig) -> LineMetrics {
    let clamped = font_sz.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
    let line_h = if config.font_size_signal.is_none() && (clamped - config.font_size).abs() < 0.05 {
        config.line_height.max(16.0)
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

fn code_editor_inner(theme: Theme, state: &CodeEditorState, config: CodeEditorConfig) -> View {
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
    let version_theme = state.version;
    let theme_init = Cell::new(false);
    create_effect(move || {
        let _ = theme.get();
        if theme_init.replace(true) {
            version_theme.update(|v| *v = v.wrapping_add(1));
        }
    });

    // Update virtual list item height & re-materialize visible rows when editor font size zooms.
    let version_zoom = state.version;
    let zoom_init = Cell::new(false);
    create_effect(move || {
        let fsz = font_size_sig.get();
        let next_lh = metrics_for_font(fsz, config).line_h;
        line_h_sig.set(next_lh);
        if zoom_init.replace(true) {
            version_zoom.update(|v| *v = v.wrapping_add(1));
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
            st_horiz.version.update(|v| *v = v.wrapping_add(1));
        }
    });

    let initial_lines = state.line_count.get_untracked();
    let st_item = state.clone();
    let st_key = state.clone();
    let st_paste = state.clone();
    let st_ime = state.clone();
    let st_scroll = state.clone();
    let st_layout = state.clone();
    let st_down = state.clone();
    let st_move = state.clone();

    let lines_view = virtual_list(initial_lines, init_metrics.line_h, false, move |line_idx| {
        let m = metrics_for_font(font_size_sig.get_untracked(), config);
        build_line_row(theme, &st_item, line_idx, m)
    })
    .w_full()
    .h_full()
    .flex_grow(1.0)
    .gap(0.0)
    .bind_virtual_count(state.line_count.read_only())
    .bind_virtual_item_height(line_h_sig)
    .bind_virtual_refresh(state.version)
    .bind_virtual_scroll_to(state.scroll_to_line)
    .bind_virtual_scroll_offset(state.scroll_to_offset)
    .on_scroll_state(move |_, y| st_scroll.scroll_y.set(y))
    .on_layout_size(move |sz| {
        if sz.height > 1.0 {
            st_layout.viewport_height.set(sz.height);
        }
        if sz.width > 1.0 {
            st_layout.viewport_width.set(sz.width);
        }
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

    // Stable viewport wrapper owns pointer-down & drag-move capture so refreshing VirtualList rows
    // never drops drag capture — enabling seamless multi-line, word, and gutter-line drag selection!
    let editor_viewport = col()
        .flex_grow(1.0)
        .min_w(0.0)
        .h_full()
        .cursor(CursorShape::Text)
        .clip()
        .on_pointer_event(move |ev: PointerDownEvent| {
            let scroll_x = st_down.scroll_x.get_untracked();
            let scroll_y = st_down.scroll_y.get_untracked();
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
                }
            });
            st_down.sync_cursor_only(false);
            st_down.focus.focus();
        })
        .on_pointer_move(move |pos, rect| {
            let scroll_x = st_move.scroll_x.get_untracked();
            let scroll_y = st_move.scroll_y.get_untracked();
            let (changed, auto_scroll_line) = st_move.with_doc_mut(|doc| {
                let total = doc.line_count().max(1);
                let (line_idx, byte, _, cur_line_h) = map_point(doc, scroll_x, scroll_y, pos, rect);
                let prev_cursors = doc.cursors().to_vec();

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

                (doc.cursors() != prev_cursors.as_slice(), auto_scroll)
            });

            if changed {
                st_move.sync_cursor_only(false);
            }
            if let Some(target_line) = auto_scroll_line {
                st_move.scroll_to_line.set(Some(target_line));
            }
        })
        .child(lines_view);

    let minimap_view = minimap::build_minimap(theme, state, show_minimap_sig, line_h_sig);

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
            if config.read_only || txt.is_empty() {
                return false;
            }
            st_paste.insert_text(txt);
            true
        })
        .on_ime(move |ev| {
            if !config.read_only
                && let ImeEvent::Commit(committed) = ev
                && !committed.is_empty()
            {
                st_ime.insert_text(committed);
            }
        })
        .child(editor_viewport)
        .child(minimap_view)
}
