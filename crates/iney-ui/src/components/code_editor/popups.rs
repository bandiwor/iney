//! Floating inline autocomplete popup and LSP hover tooltip card rendered inside
//! `code_editor`'s viewport stack.

use iney_core::{Align, Justify, Overflow, Role, ShadowStyle, View, col, dynamic_view, row, text};
use iney_math::{Color, Point, Transform2D};
use iney_platform::{ColorScheme, CursorShape};
use iney_reactive::Signal;
use iney_text::TextWrap;

use super::state::{CodeEditorConfig, CodeEditorState, CompletionKind};
use super::{gutter_width_for_font, line_height_for_font};
use crate::skin::SurfaceRole;
use crate::theme::{Theme, ThemeTokens};

const MAX_VISIBLE_COMPLETION_ROWS: usize = 9;
const COMPLETION_POPUP_W: f32 = 368.0;
const COMPLETION_ROW_H: f32 = 24.0;
const HOVER_POPUP_MAX_W: f32 = 460.0;

#[inline]
fn kind_color(kind: CompletionKind, t: &ThemeTokens) -> Color {
    match kind {
        CompletionKind::Method | CompletionKind::Function | CompletionKind::Constructor => t.accent,
        CompletionKind::Field | CompletionKind::Property | CompletionKind::Variable => {
            t.accent.mix_oklab(t.success, 0.45)
        }
        CompletionKind::Class
        | CompletionKind::Struct
        | CompletionKind::Interface
        | CompletionKind::Enum
        | CompletionKind::TypeParameter => t.success,
        CompletionKind::Keyword | CompletionKind::Macro => t.warning,
        CompletionKind::Module | CompletionKind::Constant => t.text,
        CompletionKind::Snippet | CompletionKind::Other => t.text_muted,
    }
}

#[inline]
fn cursor_pixel_pos(
    line: usize,
    col_chars: usize,
    font_size: f32,
    config: CodeEditorConfig,
    scroll_x: f32,
    scroll_y: f32,
) -> (f32, f32, f32) {
    let clamped_font = font_size.clamp(6.0, 64.0);
    let line_h = line_height_for_font(clamped_font);
    let gutter_w = gutter_width_for_font(clamped_font);
    let char_w = clamped_font * 0.602;
    let gutter_total = if config.show_line_numbers {
        gutter_w + 1.0
    } else {
        0.0
    };
    let x = gutter_total + 12.0 + (col_chars as f32) * char_w - scroll_x;
    let y = (line as f32) * line_h - scroll_y;
    (x, y, line_h)
}

/// Builds the editor-local floating autocomplete popup anchored at the active identifier prefix.
pub(super) fn build_completion_popup(
    theme: Theme,
    state: &CodeEditorState,
    config: CodeEditorConfig,
    font_size_sig: Signal<f32>,
) -> View {
    let st_vis = state.clone();
    let st_pos = state.clone();
    let st_dep = state.clone();
    let st_render = state.clone();

    let list_body = dynamic_view(
        move || {
            st_dep.completion.with(|c| {
                if !c.open || c.filtered.is_empty() {
                    return None;
                }
                let total = c.filtered.len();
                let selected = c.selected.min(total - 1);
                let window_len = total.min(MAX_VISIBLE_COMPLETION_ROWS);
                let start = if selected + 1 > window_len {
                    (selected + 1 - window_len).min(total - window_len)
                } else {
                    0
                };
                let rows: Vec<(usize, String, CompletionKind, Option<String>)> = c.filtered
                    [start..start + window_len]
                    .iter()
                    .enumerate()
                    .map(|(offset, &item_idx)| {
                        let it = &c.items[item_idx];
                        (start + offset, it.label.clone(), it.kind, it.detail.clone())
                    })
                    .collect();
                let sel_item = &c.items[c.filtered[selected]];
                let footer = sel_item
                    .documentation
                    .as_deref()
                    .or(sel_item.detail.as_deref())
                    .map(clean_one_line_preview);
                Some((rows, selected, total, footer))
            })
        },
        move |snapshot| {
            let Some((rows, selected, total, footer)) = snapshot else {
                return col();
            };

            let mut container = col().w_full().gap(1.0);
            for (filtered_idx, label, kind, detail) in rows {
                let is_sel = filtered_idx == selected;
                let st_click = st_render.clone();
                let mut item_row = row()
                    .w_full()
                    .h(COMPLETION_ROW_H)
                    .px(7.0)
                    .gap(7.0)
                    .rounded(5.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .cursor(CursorShape::Pointer)
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .bind_bg(move || {
                        let t = theme.get();
                        if is_sel {
                            t.accent.with_alpha(0.22)
                        } else {
                            Color::TRANSPARENT
                        }
                    })
                    .bind_hover_bg(move || {
                        let t = theme.get();
                        if is_sel {
                            t.accent.with_alpha(0.26)
                        } else {
                            t.surface_hover
                        }
                    })
                    .on_click(move || {
                        st_click.accept_completion_at(filtered_idx);
                        st_click.focus.focus();
                    })
                    .child(
                        row()
                            .flex_grow(1.0)
                            .min_w(0.0)
                            .gap(6.0)
                            .align(Align::Center)
                            .child(
                                row()
                                    .w(28.0)
                                    .h(16.0)
                                    .rounded(3.5)
                                    .align(Align::Center)
                                    .justify(Justify::Center)
                                    .bind_bg(move || {
                                        kind_color(kind, &theme.get()).with_alpha(0.16)
                                    })
                                    .child(
                                        text(kind.badge_text())
                                            .font_size(9.5)
                                            .font_family("monospace")
                                            .font_weight(700)
                                            .trim_text_box()
                                            .bind_text_color(move || {
                                                kind_color(kind, &theme.get())
                                            }),
                                    ),
                            )
                            .child(
                                text(label)
                                    .font_size(12.0)
                                    .font_family("monospace")
                                    .font_weight(if is_sel { 650 } else { 500 })
                                    .text_wrap(TextWrap::Ellipsis)
                                    .trim_text_box()
                                    .bind_text_color(move || theme.get().text),
                            ),
                    );

                if let Some(det) = detail
                    && !det.is_empty()
                {
                    item_row = item_row.child(
                        text(det)
                            .max_w(148.0)
                            .font_size(10.5)
                            .font_family("monospace")
                            .text_wrap(TextWrap::Ellipsis)
                            .trim_text_box()
                            .bind_text_color(move || theme.get().text_muted),
                    );
                }
                container = container.child(item_row);
            }

            let hint = format!("{}/{} · ↑↓ · Enter · Esc", selected + 1, total);
            let mut footer_col = col().w_full().py(4.0).px(6.0).gap(2.0);
            if let Some(preview) = footer
                && !preview.is_empty()
            {
                footer_col = footer_col.child(
                    text(preview)
                        .font_size(10.5)
                        .font_family("monospace")
                        .text_wrap(TextWrap::Ellipsis)
                        .bind_text_color(move || theme.get().text_muted),
                );
            }
            footer_col = footer_col.child(
                text(hint)
                    .font_size(9.5)
                    .bind_text_color(move || theme.get().text_muted.with_alpha(0.8)),
            );
            container
                .child(
                    row()
                        .w_full()
                        .h(1.0)
                        .bind_bg(move || theme.get().border_subtle),
                )
                .child(footer_col)
        },
    );

    col()
        .w(COMPLETION_POPUP_W)
        .p(5.0)
        .rounded(8.0)
        .role(Role::Menu)
        .aria_label("Code completions")
        .visible_when(move || st_vis.completion.with(|c| c.open && !c.filtered.is_empty()))
        .bind_style_from(
            move || {
                let t = theme.get();
                let shadow = if t.scheme == ColorScheme::Light {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.16),
                        blur_radius: 16.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 6.0),
                    }
                } else {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.45),
                        blur_radius: 20.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 8.0),
                    }
                };
                (
                    theme.surface_recipe(SurfaceRole::Menu),
                    t.surface_elevated,
                    (1.0, t.border),
                    shadow,
                )
            },
            |(recipe, bg, border, shadow), s| {
                if let Some(r) = recipe {
                    r.apply_to_style(s, bg, border, Some(8.0), Some(shadow));
                } else {
                    s.set_bg_color(bg);
                    s.set_backdrop_blur(None);
                    s.border_width = border.0;
                    s.border_color = border.1;
                    s.set_shadow(Some(shadow));
                }
            },
        )
        .bind_transform(move || {
            let (open, line, col_chars, count) = st_pos.completion.with(|c| {
                (
                    c.open && !c.filtered.is_empty(),
                    c.anchor_line,
                    c.anchor_col_chars,
                    c.filtered.len().min(MAX_VISIBLE_COMPLETION_ROWS),
                )
            });
            if !open {
                return Transform2D::IDENTITY;
            }
            let scroll_x = st_pos.scroll_x.get();
            let scroll_y = st_pos.scroll_y.get();
            let vw = st_pos.viewport_width.get().max(COMPLETION_POPUP_W + 16.0);
            let vh = st_pos.viewport_height.get().max(160.0);
            let (raw_x, line_top_y, line_h) = cursor_pixel_pos(
                line,
                col_chars,
                font_size_sig.get(),
                config,
                scroll_x,
                scroll_y,
            );
            let est_h = (count as f32) * (COMPLETION_ROW_H + 1.0) + 46.0;
            let below_y = line_top_y + line_h + 2.0;
            let y = if below_y + est_h <= vh - 6.0 {
                below_y
            } else {
                (line_top_y - est_h - 2.0).max(6.0)
            };
            let x = raw_x.clamp(8.0, (vw - COMPLETION_POPUP_W - 8.0).max(8.0));
            Transform2D::translate(x.round(), y.round())
        })
        .child(list_body)
}

/// Builds the editor-local floating hover tooltip card for LSP symbol documentation & types.
pub(super) fn build_hover_popup(
    theme: Theme,
    state: &CodeEditorState,
    config: CodeEditorConfig,
    font_size_sig: Signal<f32>,
) -> View {
    let st_vis = state.clone();
    let st_pos = state.clone();
    let st_dep = state.clone();
    let st_click = state.clone();

    let body = dynamic_view(
        move || st_dep.hover.get().map(|h| h.text),
        move |maybe_text| {
            let Some(raw) = maybe_text else {
                return col();
            };
            let cleaned = format_hover_text(&raw);
            let mut content = col().w_full().gap(4.0);
            for (idx, block) in cleaned.into_iter().enumerate() {
                if idx > 0 {
                    content = content.child(
                        row()
                            .w_full()
                            .h(1.0)
                            .bind_bg(move || theme.get().border_subtle),
                    );
                }
                if block.is_code {
                    content = content.child(
                        text(block.text)
                            .font_size(11.5)
                            .font_family("monospace")
                            .font_weight(550)
                            .bind_text_color(move || theme.get().accent),
                    );
                } else {
                    content = content.child(
                        text(block.text)
                            .font_size(11.5)
                            .bind_text_color(move || theme.get().text),
                    );
                }
            }
            content
        },
    );

    col()
        .max_w(HOVER_POPUP_MAX_W)
        .max_h(220.0)
        .overflow(Overflow::ScrollY)
        .p(9.0)
        .rounded(8.0)
        .role(Role::Tooltip)
        .aria_label("Symbol hover documentation")
        .visible_when(move || st_vis.hover.with(Option::is_some))
        .on_click(move || st_click.dismiss_hover())
        .bind_style_from(
            move || {
                let t = theme.get();
                let shadow = if t.scheme == ColorScheme::Light {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.14),
                        blur_radius: 14.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 4.0),
                    }
                } else {
                    ShadowStyle {
                        color: Color::BLACK.with_alpha(0.42),
                        blur_radius: 18.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 6.0),
                    }
                };
                (
                    theme.surface_recipe(SurfaceRole::Menu),
                    t.surface_elevated,
                    (1.0, t.border),
                    shadow,
                )
            },
            |(recipe, bg, border, shadow), s| {
                if let Some(r) = recipe {
                    r.apply_to_style(s, bg, border, Some(8.0), Some(shadow));
                } else {
                    s.set_bg_color(bg);
                    s.set_backdrop_blur(None);
                    s.border_width = border.0;
                    s.border_color = border.1;
                    s.set_shadow(Some(shadow));
                }
            },
        )
        .bind_transform(move || {
            let Some((line, col_chars, line_count)) = st_pos.hover.with(|h| {
                h.as_ref()
                    .map(|hv| (hv.line, hv.col_chars, hv.text.lines().count().clamp(1, 10)))
            }) else {
                return Transform2D::IDENTITY;
            };
            let scroll_x = st_pos.scroll_x.get();
            let scroll_y = st_pos.scroll_y.get();
            let vw = st_pos.viewport_width.get().max(HOVER_POPUP_MAX_W + 16.0);
            let vh = st_pos.viewport_height.get().max(160.0);
            let (raw_x, line_top_y, line_h) = cursor_pixel_pos(
                line,
                col_chars,
                font_size_sig.get(),
                config,
                scroll_x,
                scroll_y,
            );
            let est_h = (line_count as f32 * 17.0 + 26.0).min(220.0);
            let y = if line_top_y - est_h - 6.0 >= 6.0 {
                line_top_y - est_h - 4.0
            } else {
                (line_top_y + line_h + 4.0).min((vh - est_h - 6.0).max(6.0))
            };
            let x = raw_x.clamp(8.0, (vw - HOVER_POPUP_MAX_W - 8.0).max(8.0));
            Transform2D::translate(x.round(), y.round())
        })
        .child(body)
}

struct HoverBlock {
    is_code: bool,
    text: String,
}

fn format_hover_text(raw: &str) -> Vec<HoverBlock> {
    const MAX_CHARS: usize = 900;

    let mut blocks = Vec::new();
    let mut in_fence = false;
    let mut current = String::new();
    let mut total_chars = 0_usize;

    let push_block = |blocks: &mut Vec<HoverBlock>, is_code: bool, buf: &mut String| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            blocks.push(HoverBlock {
                is_code,
                text: trimmed.to_owned(),
            });
        }
        buf.clear();
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            push_block(&mut blocks, in_fence, &mut current);
            in_fence = !in_fence;
            continue;
        }
        if trimmed == "---" && !in_fence {
            push_block(&mut blocks, false, &mut current);
            continue;
        }
        if total_chars >= MAX_CHARS {
            break;
        }
        if !current.is_empty() {
            current.push('\n');
        }
        let take: String = line.chars().take(MAX_CHARS - total_chars).collect();
        total_chars += take.chars().count();
        current.push_str(&take);
    }
    push_block(&mut blocks, in_fence, &mut current);
    if blocks.is_empty() && !raw.trim().is_empty() {
        blocks.push(HoverBlock {
            is_code: false,
            text: raw.trim().chars().take(MAX_CHARS).collect(),
        });
    }
    blocks
}

fn clean_one_line_preview(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("```") || t == "---" {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(t);
        if out.len() >= 120 {
            break;
        }
    }
    out
}
