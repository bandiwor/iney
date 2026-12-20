//! Rich Text & Markdown viewer components with selectable text, clickable links,
//! styled blockquotes, monospaced fenced code blocks, and Telegram-style `||spoilers||`.

use std::rc::Rc;

use iney_core::{View, col, rich_text, row, text};
use iney_math::{Color, Edges};
use iney_platform::ColorScheme;
use iney_text::{
    MarkdownLimits, MdBlock, RichText, RichTextPalette, TextWrap, parse_markdown,
    parse_markdown_with_limits,
};

use crate::theme::{Theme, ThemeTokens};

/// Builds a theme-matched [`RichTextPalette`] guaranteeing crisp WCAG AA contrast
/// in both Dark and Light color schemes.
pub fn rich_palette(t: ThemeTokens) -> RichTextPalette {
    let (code_ink, code_surface, spoiler_bg, spoiler_dot) = match t.scheme {
        ColorScheme::Dark => (
            Color::oklch(0.86, 0.12, 168.0),
            t.surface_elevated,
            Color::oklch(0.30, 0.025, 255.0),
            Color::oklch(0.72, 0.04, 255.0),
        ),
        ColorScheme::Light => (
            Color::oklch(0.38, 0.14, 168.0),
            t.surface_active,
            Color::oklch(0.84, 0.02, 255.0),
            Color::oklch(0.42, 0.04, 255.0),
        ),
    };
    RichTextPalette {
        text: t.text,
        link: t.accent,
        link_hover: t.accent_hover,
        code_fg: code_ink,
        code_bg: code_surface,
        code_border: t.border_subtle,
        spoiler_bg,
        spoiler_dot,
        selection: t.accent.with_alpha(0.35),
    }
}

/// Renders a single [`RichText`] paragraph with theme-reactive colors, mouse-drag selection,
/// `Ctrl+C` clipboard copy, interactive spoilers, and clickable links.
pub fn rich_text_view(theme: Theme, rich: RichText, on_link: impl Fn(&str) + 'static) -> View {
    rich_text(rich)
        .w_full()
        .font_size(14.0)
        .line_height(1.5)
        .selectable()
        .bind_rich_palette(move || rich_palette(theme.get()))
        .on_link(on_link)
}

/// Renders full Markdown source (`#` headings, paragraphs, `**bold**`, `*italic*`, `~~strike~~`,
/// `` `code` ``, fenced code blocks, `> blockquotes`, lists, `||spoilers||`, and clickable links)
/// with mouse text selection and `Ctrl+C` copy on every block.
pub fn markdown_view(theme: Theme, source: &str, on_link: impl Fn(&str) + 'static) -> View {
    let blocks = parse_markdown(source);
    let link_cb: Rc<dyn Fn(&str)> = Rc::new(on_link);
    render_blocks(theme, blocks, &link_cb)
}

/// Renders Markdown source with explicit resource budgets and allowed link URL schemes.
pub fn markdown_view_with_limits(
    theme: Theme,
    source: &str,
    limits: &MarkdownLimits,
    on_link: impl Fn(&str) + 'static,
) -> View {
    let blocks = parse_markdown_with_limits(source, limits);
    let link_cb: Rc<dyn Fn(&str)> = Rc::new(on_link);
    render_blocks(theme, blocks, &link_cb)
}

fn render_blocks(theme: Theme, blocks: Vec<MdBlock>, on_link: &Rc<dyn Fn(&str)>) -> View {
    let mut root = col().w_full().gap(8.0);
    for block in blocks {
        root = root.child(render_block(theme, block, on_link));
    }
    root
}

fn render_block(theme: Theme, block: MdBlock, on_link: &Rc<dyn Fn(&str)>) -> View {
    match block {
        MdBlock::Heading { level, content } => {
            let (size, weight) = match level {
                1 => (20.0, 700),
                2 => (17.0, 700),
                _ => (15.0, 650),
            };
            let cb = Rc::clone(on_link);
            rich_text(content)
                .w_full()
                .font_size(size)
                .font_weight(weight)
                .line_height(1.3)
                .text_wrap(TextWrap::Balance)
                .selectable()
                .bind_rich_palette(move || rich_palette(theme.get()))
                .on_link(move |u| cb(u))
        }
        MdBlock::Paragraph(content) => {
            let cb = Rc::clone(on_link);
            rich_text(content)
                .w_full()
                .font_size(14.0)
                .line_height(1.5)
                .selectable()
                .bind_rich_palette(move || rich_palette(theme.get()))
                .on_link(move |u| cb(u))
        }
        MdBlock::Blockquote(inner) => row()
            .w_full()
            .rounded(theme.get_untracked().radius_sm)
            .bind_bg(move || {
                let t = theme.get();
                t.accent.with_alpha(match t.scheme {
                    ColorScheme::Dark => 0.08,
                    ColorScheme::Light => 0.07,
                })
            })
            .clip()
            .child(col().w(3.5).h_full().bind_bg(move || theme.get().accent))
            .child(
                col()
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .padding(Edges::new(8.0, 12.0, 8.0, 12.0))
                    .child(render_blocks(theme, inner, on_link)),
            ),
        MdBlock::CodeBlock { language, code } => {
            let mut box_view = col()
                .w_full()
                .rounded(theme.get_untracked().radius_sm)
                .bind_bg(move || theme.get().bg)
                .bind_border(1.0, move || theme.get().border_subtle)
                .clip();
            if let Some(lang) = language {
                box_view = box_view.child(
                    row()
                        .w_full()
                        .px(10.0)
                        .py(4.0)
                        .bind_bg(move || theme.get().surface_elevated)
                        .child(
                            text(lang)
                                .font_family("monospace")
                                .font_size(11.0)
                                .font_weight(600)
                                .bind_text_color(move || theme.get().text_muted),
                        ),
                );
            }
            box_view.child(
                text(code)
                    .w_full()
                    .p(10.0)
                    .font_family("monospace")
                    .font_size(12.5)
                    .line_height(1.45)
                    .selectable()
                    .bind_text_color(move || rich_palette(theme.get()).code_fg)
                    .bind_selection_color(move || theme.get().accent.with_alpha(0.35)),
            )
        }
        MdBlock::ListItem { ordered, content } => {
            let marker = match ordered {
                Some(n) => format!("{n}."),
                None => String::from("•"),
            };
            let cb = Rc::clone(on_link);
            row()
                .w_full()
                .gap(8.0)
                .padding(Edges::new(0.0, 0.0, 0.0, 4.0))
                .child(
                    text(marker)
                        .font_size(14.0)
                        .font_weight(600)
                        .text_wrap(TextWrap::NoWrap)
                        .bind_text_color(move || theme.get().accent),
                )
                .child(
                    rich_text(content)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .font_size(14.0)
                        .line_height(1.5)
                        .selectable()
                        .bind_rich_palette(move || rich_palette(theme.get()))
                        .on_link(move |u| cb(u)),
                )
        }
        MdBlock::HorizontalRule => col()
            .w_full()
            .h(1.0)
            .bind_bg(move || theme.get().border_subtle),
    }
}
