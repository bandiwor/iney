//! Pure-Rust text shaping, `BiDi`, emoji, glyph atlas, and editing engine (`parley` + `swash`).

use iney_math::Color;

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
}

/// Horizontal text alignment within the layout box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// Style properties for a text run.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub family: String,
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
            family: String::from("sans-serif"),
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
