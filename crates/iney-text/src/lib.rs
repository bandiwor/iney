//! Pure-Rust text shaping, `BiDi`, color emoji, glyph atlas caching, and text editing engine
//! built on `parley` (backed by `harfrust`) + `swash` + `fontique`.

pub mod document;
pub mod editor;
mod engine;
pub mod markdown;
pub mod rich;
mod shaped;
#[cfg(test)]
mod tests;

use std::borrow::Cow;

use iney_math::Color;

pub use document::{
    ByteEdit, CodeDocument, Cursor, Diagnostic, DiagnosticSeverity, HighlightSpan, MoveDir,
    SyntaxKind, SyntaxLanguage, SyntaxPalette, first_token_kind, highlight_c_line,
    highlight_iney_line, highlight_json_line, highlight_line, highlight_rust_line,
    highlight_toml_line, line_to_rich_text,
};
pub use editor::TextEditor;
pub use engine::TextEngine;
pub(crate) use engine::{GlyphKey, hash_coords};
pub use markdown::{
    DEFAULT_ALLOWED_URL_SCHEMES, ListNumber, MarkdownLimits, MdBlock, is_safe_markdown_url,
    parse_inline_markdown, parse_inline_markdown_with_limits, parse_markdown,
    parse_markdown_with_limits,
};
pub use rich::{RichSpan, RichText, RichTextPalette, word_bounds_at};
pub use shaped::ShapedText;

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
    /// Single-line visual truncation with a trailing `…` when exceeding `max_width`,
    /// preserving the full text intact in the underlying node/accessibility model.
    Ellipsis,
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
