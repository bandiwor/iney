//! Zero-dependency single-line lexical syntax highlighters (Rust, C/H, `.iney` DSL, JSON, TOML)
//! and styled [`RichText`] line conversion.

use std::ops::Range;

use iney_math::Color;

use crate::{RichSpan, RichText};

use super::{
    DiagnosticSeverity, HighlightSpan, SyntaxKind, SyntaxLanguage, clamp_boundary,
    next_char_boundary,
};

/// Perceptual `OKLCH` syntax highlighting and editor decoration color palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxPalette {
    pub text: Color,
    pub keyword: Color,
    pub ty: Color,
    pub string: Color,
    pub comment: Color,
    pub number: Color,
    pub attribute: Color,
    pub tag: Color,
    pub property: Color,
    pub operator: Color,
    pub macro_call: Color,
    pub selection_bg: Color,
    pub search_match_bg: Color,
    pub active_match_bg: Color,
    pub error_underline: Color,
    pub warning_underline: Color,
    pub info_underline: Color,
}

impl SyntaxPalette {
    #[must_use]
    pub fn dark() -> Self {
        Self {
            text: Color::oklch(0.91, 0.012, 255.0),
            keyword: Color::oklch(0.76, 0.16, 315.0),
            ty: Color::oklch(0.80, 0.14, 195.0),
            string: Color::oklch(0.79, 0.14, 145.0),
            comment: Color::oklch(0.58, 0.02, 255.0),
            number: Color::oklch(0.80, 0.15, 65.0),
            attribute: Color::oklch(0.77, 0.14, 85.0),
            tag: Color::oklch(0.76, 0.16, 240.0),
            property: Color::oklch(0.82, 0.11, 210.0),
            operator: Color::oklch(0.76, 0.04, 255.0),
            macro_call: Color::oklch(0.78, 0.16, 35.0),
            selection_bg: Color::oklch(0.54, 0.17, 255.0).with_alpha(0.38),
            search_match_bg: Color::oklch(0.76, 0.16, 85.0).with_alpha(0.28),
            active_match_bg: Color::oklch(0.74, 0.19, 55.0).with_alpha(0.52),
            error_underline: Color::oklch(0.66, 0.22, 25.0),
            warning_underline: Color::oklch(0.78, 0.17, 80.0),
            info_underline: Color::oklch(0.72, 0.16, 240.0),
        }
    }

    #[must_use]
    pub fn light() -> Self {
        Self {
            text: Color::oklch(0.20, 0.015, 255.0),
            keyword: Color::oklch(0.46, 0.20, 315.0),
            ty: Color::oklch(0.44, 0.14, 210.0),
            string: Color::oklch(0.43, 0.15, 145.0),
            comment: Color::oklch(0.52, 0.02, 255.0),
            number: Color::oklch(0.48, 0.16, 55.0),
            attribute: Color::oklch(0.48, 0.15, 85.0),
            tag: Color::oklch(0.44, 0.20, 245.0),
            property: Color::oklch(0.40, 0.15, 215.0),
            operator: Color::oklch(0.36, 0.03, 255.0),
            macro_call: Color::oklch(0.48, 0.18, 30.0),
            selection_bg: Color::oklch(0.58, 0.18, 255.0).with_alpha(0.24),
            search_match_bg: Color::oklch(0.78, 0.17, 85.0).with_alpha(0.36),
            active_match_bg: Color::oklch(0.72, 0.20, 55.0).with_alpha(0.52),
            error_underline: Color::oklch(0.52, 0.23, 25.0),
            warning_underline: Color::oklch(0.58, 0.17, 75.0),
            info_underline: Color::oklch(0.48, 0.19, 245.0),
        }
    }

    #[must_use]
    pub fn high_contrast(dark: bool) -> Self {
        if dark {
            Self {
                text: Color::WHITE,
                keyword: Color::oklch(0.84, 0.20, 315.0),
                ty: Color::oklch(0.88, 0.17, 195.0),
                string: Color::oklch(0.88, 0.18, 145.0),
                comment: Color::oklch(0.74, 0.02, 255.0),
                number: Color::oklch(0.88, 0.18, 70.0),
                attribute: Color::oklch(0.86, 0.17, 88.0),
                tag: Color::oklch(0.84, 0.19, 240.0),
                property: Color::oklch(0.90, 0.14, 210.0),
                operator: Color::oklch(0.90, 0.03, 255.0),
                macro_call: Color::oklch(0.86, 0.19, 35.0),
                selection_bg: Color::oklch(0.62, 0.20, 255.0).with_alpha(0.48),
                search_match_bg: Color::oklch(0.82, 0.19, 85.0).with_alpha(0.38),
                active_match_bg: Color::oklch(0.78, 0.21, 50.0).with_alpha(0.62),
                error_underline: Color::oklch(0.74, 0.24, 25.0),
                warning_underline: Color::oklch(0.86, 0.19, 82.0),
                info_underline: Color::oklch(0.82, 0.19, 240.0),
            }
        } else {
            Self {
                text: Color::BLACK,
                keyword: Color::oklch(0.36, 0.22, 315.0),
                ty: Color::oklch(0.34, 0.16, 210.0),
                string: Color::oklch(0.34, 0.17, 145.0),
                comment: Color::oklch(0.42, 0.02, 255.0),
                number: Color::oklch(0.38, 0.18, 55.0),
                attribute: Color::oklch(0.38, 0.17, 85.0),
                tag: Color::oklch(0.34, 0.22, 245.0),
                property: Color::oklch(0.32, 0.17, 215.0),
                operator: Color::oklch(0.24, 0.03, 255.0),
                macro_call: Color::oklch(0.38, 0.20, 30.0),
                selection_bg: Color::oklch(0.50, 0.22, 255.0).with_alpha(0.30),
                search_match_bg: Color::oklch(0.74, 0.19, 85.0).with_alpha(0.44),
                active_match_bg: Color::oklch(0.66, 0.22, 50.0).with_alpha(0.58),
                error_underline: Color::oklch(0.44, 0.25, 25.0),
                warning_underline: Color::oklch(0.48, 0.19, 75.0),
                info_underline: Color::oklch(0.40, 0.21, 245.0),
            }
        }
    }

    #[must_use]
    pub const fn color_for(&self, kind: SyntaxKind) -> Color {
        match kind {
            SyntaxKind::Keyword => self.keyword,
            SyntaxKind::Type => self.ty,
            SyntaxKind::String => self.string,
            SyntaxKind::Comment => self.comment,
            SyntaxKind::Number => self.number,
            SyntaxKind::Attribute => self.attribute,
            SyntaxKind::Tag => self.tag,
            SyntaxKind::Property => self.property,
            SyntaxKind::Operator => self.operator,
            SyntaxKind::Macro => self.macro_call,
        }
    }
}

const RUST_KEYWORDS: &[&str] = &[
    "Self", "as", "async", "await", "break", "const", "continue", "crate", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

pub(super) const C_KEYWORDS: &[&str] = &[
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_Bool",
    "_Complex",
    "_Generic",
    "_Imaginary",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
    "alignas",
    "alignof",
    "auto",
    "bool",
    "break",
    "case",
    "char",
    "const",
    "constexpr",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "false",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "nullptr",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "struct",
    "switch",
    "thread_local",
    "true",
    "typedef",
    "typeof",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
];

pub(super) const C_STD_TYPES: &[&str] = &[
    "FILE",
    "int16_t",
    "int32_t",
    "int64_t",
    "int8_t",
    "intmax_t",
    "intptr_t",
    "off_t",
    "pid_t",
    "ptrdiff_t",
    "size_t",
    "ssize_t",
    "time_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "uint8_t",
    "uintmax_t",
    "uintptr_t",
    "va_list",
    "wchar_t",
];

fn is_c_all_caps_macro(word: &str) -> bool {
    word.len() >= 2
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && word.bytes().any(|b| b.is_ascii_uppercase())
}

fn is_c_type_ident(word: &str) -> bool {
    C_STD_TYPES.binary_search(&word).is_ok()
        || (word.len() > 2 && word.ends_with("_t"))
        || (word.as_bytes()[0].is_ascii_uppercase() && word.bytes().any(|b| b.is_ascii_lowercase()))
}

/// Zero-dependency lexical syntax highlighter for a single line of **C** (`.c` / `.h`) source code.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn highlight_c_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    // Leading preprocessor directive (`#include`, `#define`, `#ifdef`, `#pragma`, ...).
    let trimmed_start = line.len() - line.trim_start().len();
    if bytes.get(trimmed_start) == Some(&b'#') {
        let mut p = trimmed_start + 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        let dir_start = p;
        while p < bytes.len() && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_') {
            p += 1;
        }
        let directive = &line[dir_start..p];
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + p),
            kind: SyntaxKind::Attribute,
        });
        i = p;

        if directive == "include" {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'<' || bytes[i] == b'"') {
                let close = if bytes[i] == b'<' { b'>' } else { b'"' };
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != close {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::String,
                });
            }
        } else if matches!(directive, "define" | "undef" | "ifdef" | "ifndef") {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Macro,
                });
            }
        }
    }

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            spans.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + bytes.len()),
                kind: SyntaxKind::Comment,
            });
            break;
        }
        // Block comment `/* ... */` (or unclosed `/* ...` to end of line)
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Comment,
            });
            continue;
        }
        // String or character literal (`"..."` / `'x'`)
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::String,
            });
            continue;
        }
        // Numeric literal (decimal, hex `0x..`, binary `0b..`, float `3.14f`, C23 `1'000`)
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'\''))
            {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Number,
            });
            continue;
        }
        // Identifier / keyword / std type / ALL_CAPS macro / function call
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            if C_KEYWORDS.binary_search(&word).is_ok() {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Keyword,
                });
            } else if is_c_type_ident(word) {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Type,
                });
            } else if is_c_all_caps_macro(word) {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Macro,
                });
            } else if bytes.get(i) == Some(&b'(') {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Tag,
                });
            }
            continue;
        }
        i += 1;
    }
    spans
}

/// Zero-dependency lexical syntax highlighter for a single line of **Rust** source code.
#[must_use]
pub fn highlight_rust_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            spans.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + bytes.len()),
                kind: SyntaxKind::Comment,
            });
            break;
        }
        // Attribute `#[...]`
        if b == b'#' && (bytes.get(i + 1) == Some(&b'[') || bytes.get(i + 1) == Some(&b'!')) {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b']' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Attribute,
            });
            continue;
        }
        // Double-quoted string literal
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::String,
            });
            continue;
        }
        // Numeric literal
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Number,
            });
            continue;
        }
        // Identifier / keyword / macro! / CamelCase type
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            if bytes.get(i) == Some(&b'!') {
                i += 1;
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Macro,
                });
            } else if RUST_KEYWORDS.binary_search(&word).is_ok() {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Keyword,
                });
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Type,
                });
            }
            continue;
        }
        i += 1;
    }
    spans
}

/// Zero-dependency lexical syntax highlighter for a single line of **`.iney` DSL**.
#[must_use]
pub fn highlight_iney_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let trimmed_start = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_start..];
    let mut spans = Vec::new();

    if trimmed.is_empty() {
        return spans;
    }
    if trimmed.starts_with("//") {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + line.len()),
            kind: SyntaxKind::Comment,
        });
        return spans;
    }
    // Check `prop: value` vs tag line (`col`, `button`, `@nav = ...`, `@t(...)`).
    if let Some(colon_rel) = trimmed.find(':') {
        let key = trimmed[..colon_rel].trim();
        let valid_prop = !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@'));
        if valid_prop {
            spans.push(HighlightSpan {
                range: (base_offset + trimmed_start)..(base_offset + trimmed_start + colon_rel),
                kind: SyntaxKind::Property,
            });
            // Highlight strings & numbers in the property value tail.
            let val_base = trimmed_start + colon_rel + 1;
            spans.extend(highlight_rust_line(
                &line[val_base..],
                base_offset + val_base,
            ));
            return spans;
        }
    }

    // Tag identifier at start of line
    let tag_len = trimmed
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    if tag_len > 0 {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + trimmed_start + tag_len),
            kind: SyntaxKind::Tag,
        });
        let rest_off = trimmed_start + tag_len;
        spans.extend(highlight_rust_line(
            &line[rest_off..],
            base_offset + rest_off,
        ));
    }
    spans
}

/// Zero-dependency lexical syntax highlighter for a single line of **JSON**.
#[must_use]
pub fn highlight_json_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let after = line[i..].trim_start();
            let kind = if after.starts_with(':') {
                SyntaxKind::Property
            } else {
                SyntaxKind::String
            };
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind,
            });
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                i += 1;
            }
            spans.push(HighlightSpan {
                range: (base_offset + start)..(base_offset + i),
                kind: SyntaxKind::Number,
            });
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            if matches!(&line[start..i], "true" | "false" | "null") {
                spans.push(HighlightSpan {
                    range: (base_offset + start)..(base_offset + i),
                    kind: SyntaxKind::Keyword,
                });
            }
            continue;
        }
        i += 1;
    }
    spans
}

/// Finds the byte offset of the first `#` comment delimiter outside quoted TOML strings.
fn find_toml_comment_start(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if q == b'"' && b == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'#' {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

/// Zero-dependency lexical syntax highlighter for a single line of **TOML**.
#[must_use]
pub fn highlight_toml_line(line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    let trimmed_start = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_start..];
    let mut spans = Vec::new();
    if trimmed.is_empty() {
        return spans;
    }
    if trimmed.starts_with('#') {
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + line.len()),
            kind: SyntaxKind::Comment,
        });
        return spans;
    }
    if trimmed.starts_with('[') {
        let mut end = trimmed.find(']').map_or(trimmed.len(), |idx| idx + 1);
        while end < trimmed.len() && trimmed.as_bytes()[end] == b']' {
            end += 1;
        }
        spans.push(HighlightSpan {
            range: (base_offset + trimmed_start)..(base_offset + trimmed_start + end),
            kind: SyntaxKind::Tag,
        });
        if let Some(c_rel) = find_toml_comment_start(&trimmed[end..]) {
            spans.push(HighlightSpan {
                range: (base_offset + trimmed_start + end + c_rel)..(base_offset + line.len()),
                kind: SyntaxKind::Comment,
            });
        }
        return spans;
    }
    if let Some(eq_rel) = trimmed.find('=') {
        let key_end = trimmed[..eq_rel].trim_end().len();
        if key_end > 0 {
            spans.push(HighlightSpan {
                range: (base_offset + trimmed_start)..(base_offset + trimmed_start + key_end),
                kind: SyntaxKind::Property,
            });
        }
        let val_start = trimmed_start + eq_rel + 1;
        let val_str = &line[val_start..];
        let comment_rel = find_toml_comment_start(val_str);
        let code_part = comment_rel.map_or(val_str, |c| &val_str[..c]);
        spans.extend(highlight_json_line(code_part, base_offset + val_start));
        if let Some(c_rel) = comment_rel {
            spans.push(HighlightSpan {
                range: (base_offset + val_start + c_rel)..(base_offset + line.len()),
                kind: SyntaxKind::Comment,
            });
        }
        return spans;
    }
    spans
}

/// Dispatches line syntax highlighting for any supported [`SyntaxLanguage`].
#[must_use]
pub fn highlight_line(lang: SyntaxLanguage, line: &str, base_offset: usize) -> Vec<HighlightSpan> {
    match lang {
        SyntaxLanguage::Rust => highlight_rust_line(line, base_offset),
        SyntaxLanguage::C => highlight_c_line(line, base_offset),
        SyntaxLanguage::Iney => highlight_iney_line(line, base_offset),
        SyntaxLanguage::Json => highlight_json_line(line, base_offset),
        SyntaxLanguage::Toml => highlight_toml_line(line, base_offset),
        SyntaxLanguage::Plain => Vec::new(),
    }
}

/// Zero-allocation fast classifier returning the [`SyntaxKind`] of the first highlighted token
/// on `line` (ideal for GPU minimap bar coloring without full-line span allocations).
#[must_use]
pub fn first_token_kind(lang: SyntaxLanguage, line: &str) -> Option<SyntaxKind> {
    let trimmed = line.trim_start();
    let &b0 = trimmed.as_bytes().first()?;
    match lang {
        SyntaxLanguage::Plain => None,
        SyntaxLanguage::Rust => {
            if trimmed.starts_with("//") || trimmed.starts_with("/*") {
                return Some(SyntaxKind::Comment);
            }
            if b0 == b'#' && matches!(trimmed.as_bytes().get(1), Some(b'[' | b'!')) {
                return Some(SyntaxKind::Attribute);
            }
            if b0 == b'"' {
                return Some(SyntaxKind::String);
            }
            if b0.is_ascii_digit() {
                return Some(SyntaxKind::Number);
            }
            if b0.is_ascii_alphabetic() || b0 == b'_' {
                let end = trimmed
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                let word = &trimmed[..end];
                if trimmed.as_bytes().get(end) == Some(&b'!') {
                    return Some(SyntaxKind::Macro);
                }
                if RUST_KEYWORDS.binary_search(&word).is_ok() {
                    return Some(SyntaxKind::Keyword);
                }
                if word.as_bytes()[0].is_ascii_uppercase() {
                    return Some(SyntaxKind::Type);
                }
            }
            None
        }
        SyntaxLanguage::C => {
            if trimmed.starts_with("//") || trimmed.starts_with("/*") {
                return Some(SyntaxKind::Comment);
            }
            if b0 == b'#' {
                return Some(SyntaxKind::Attribute);
            }
            if b0 == b'"' || b0 == b'\'' {
                return Some(SyntaxKind::String);
            }
            if b0.is_ascii_digit() {
                return Some(SyntaxKind::Number);
            }
            if b0.is_ascii_alphabetic() || b0 == b'_' {
                let end = trimmed
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                let word = &trimmed[..end];
                if C_KEYWORDS.binary_search(&word).is_ok() {
                    return Some(SyntaxKind::Keyword);
                }
                if is_c_type_ident(word) {
                    return Some(SyntaxKind::Type);
                }
                if is_c_all_caps_macro(word) {
                    return Some(SyntaxKind::Macro);
                }
                if trimmed.as_bytes().get(end) == Some(&b'(') {
                    return Some(SyntaxKind::Tag);
                }
            }
            None
        }
        SyntaxLanguage::Iney => {
            if trimmed.starts_with("//") {
                return Some(SyntaxKind::Comment);
            }
            if b0 == b'@' {
                return Some(SyntaxKind::Keyword);
            }
            if b0 == b'"' {
                return Some(SyntaxKind::String);
            }
            if trimmed.contains(':') && !trimmed.starts_with("text ") {
                Some(SyntaxKind::Property)
            } else {
                Some(SyntaxKind::Tag)
            }
        }
        SyntaxLanguage::Json => {
            if b0 == b'"' {
                if let Some(after) = trimmed[1..].find('"')
                    && trimmed[after + 2..].trim_start().starts_with(':')
                {
                    return Some(SyntaxKind::Property);
                }
                return Some(SyntaxKind::String);
            }
            if b0.is_ascii_digit() || b0 == b'-' {
                return Some(SyntaxKind::Number);
            }
            if trimmed.starts_with("true")
                || trimmed.starts_with("false")
                || trimmed.starts_with("null")
            {
                return Some(SyntaxKind::Keyword);
            }
            None
        }
        SyntaxLanguage::Toml => {
            if b0 == b'#' {
                return Some(SyntaxKind::Comment);
            }
            if b0 == b'[' {
                return Some(SyntaxKind::Type);
            }
            if b0 == b'"' || b0 == b'\'' {
                return Some(SyntaxKind::String);
            }
            if b0.is_ascii_alphabetic() || b0 == b'_' {
                return Some(SyntaxKind::Property);
            }
            None
        }
    }
}

/// Converts one source line plus syntax tokens, selection ranges, search hits, and inline
/// diagnostics (all in line-local byte offsets) into a ready-to-render [`RichText`].
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn line_to_rich_text(
    line: &str,
    lang: SyntaxLanguage,
    palette: &SyntaxPalette,
    selections: &[Range<usize>],
    search_hits: &[Range<usize>],
    active_search_hit: Option<&Range<usize>>,
    diagnostics: &[(Range<usize>, DiagnosticSeverity)],
) -> RichText {
    let mut rich = RichText::plain(line);
    let len = line.len();
    if len == 0 {
        return rich;
    }

    for span in highlight_line(lang, line, 0) {
        let start = clamp_boundary(line, span.range.start);
        let end = clamp_boundary(line, span.range.end);
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.set_color(Some(palette.color_for(span.kind)));
            if span.kind == SyntaxKind::Comment {
                rs.set_italic(true);
            } else if matches!(span.kind, SyntaxKind::Keyword | SyntaxKind::Tag) {
                rs.set_weight(Some(600));
            }
            rich.spans.push(rs);
        }
    }

    for hit in search_hits {
        let start = clamp_boundary(line, hit.start);
        let end = clamp_boundary(line, hit.end);
        if start < end {
            let is_active = active_search_hit
                .as_ref()
                .is_some_and(|a| a.start == hit.start && a.end == hit.end);
            let mut rs = RichSpan::new(start..end);
            rs.set_bg_color(Some(if is_active {
                palette.active_match_bg
            } else {
                palette.search_match_bg
            }));
            rich.spans.push(rs);
        }
    }

    for sel in selections {
        let start = clamp_boundary(line, sel.start);
        let end = clamp_boundary(line, sel.end);
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.set_bg_color(Some(palette.selection_bg));
            rich.spans.push(rs);
        }
    }

    for (range, severity) in diagnostics {
        let start = clamp_boundary(line, range.start);
        let end = clamp_boundary(line, range.end).max(next_char_boundary(line, start).min(len));
        if start < end {
            let mut rs = RichSpan::new(start..end);
            rs.set_underline_color(Some(match severity {
                DiagnosticSeverity::Error => palette.error_underline,
                DiagnosticSeverity::Warning => palette.warning_underline,
                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => palette.info_underline,
            }));
            rich.spans.push(rs);
        }
    }

    rich
}
