//! Compile-time color parser emitting `const` linear `::iney_math::Color` expressions.
//!
//! Converts sRGB hex literals (`#fff`, `#0008`, `#1e293b`, `#3b82f6cc`) to linear sRGB
//! at macro-expansion time so runtime cost is literally zero.

use crate::ast::{DslError, SpanInfo, Value};

fn srgb_u8_to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Parses `#RGB`, `#RGBA`, `#RRGGBB`, or `#RRGGBBAA` into `(r, g, b, a)` bytes.
pub fn parse_hex_rgba8(raw: &str, span: SpanInfo) -> Result<[u8; 4], DslError> {
    let hex = raw.strip_prefix('#').ok_or_else(|| {
        DslError::new(
            span.line,
            span.col,
            format!("expected `#` hex color, got `{raw}`"),
        )
    })?;

    let hex_digit = |b: u8| -> Result<u8, DslError> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(DslError::new(
                span.line,
                span.col,
                format!("invalid hex digit in color `{raw}`"),
            )),
        }
    };

    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = hex_digit(bytes[0])? * 17;
            let g = hex_digit(bytes[1])? * 17;
            let b = hex_digit(bytes[2])? * 17;
            Ok([r, g, b, 255])
        }
        4 => {
            let r = hex_digit(bytes[0])? * 17;
            let g = hex_digit(bytes[1])? * 17;
            let b = hex_digit(bytes[2])? * 17;
            let a = hex_digit(bytes[3])? * 17;
            Ok([r, g, b, a])
        }
        6 => {
            let r = (hex_digit(bytes[0])? << 4) | hex_digit(bytes[1])?;
            let g = (hex_digit(bytes[2])? << 4) | hex_digit(bytes[3])?;
            let b = (hex_digit(bytes[4])? << 4) | hex_digit(bytes[5])?;
            Ok([r, g, b, 255])
        }
        8 => {
            let r = (hex_digit(bytes[0])? << 4) | hex_digit(bytes[1])?;
            let g = (hex_digit(bytes[2])? << 4) | hex_digit(bytes[3])?;
            let b = (hex_digit(bytes[4])? << 4) | hex_digit(bytes[5])?;
            let a = (hex_digit(bytes[6])? << 4) | hex_digit(bytes[7])?;
            Ok([r, g, b, a])
        }
        _ => Err(DslError::new(
            span.line,
            span.col,
            format!("invalid hex color `{raw}`: expected #RGB, #RGBA, #RRGGBB, or #RRGGBBAA"),
        )),
    }
}

/// Emits a zero-cost `Color` Rust expression for a static DSL color value using `math_path`.
pub fn emit_color_expr(val: &Value, span: SpanInfo, math_path: &str) -> Result<String, DslError> {
    match val {
        Value::HexColor(raw) => emit_hex_const(raw, span, math_path),
        Value::StringLit(s) if s.starts_with('#') => emit_hex_const(s, span, math_path),
        Value::Ident(name) => match name.as_str() {
            "transparent" => Ok(format!("{math_path}::Color::TRANSPARENT")),
            "black" => Ok(format!("{math_path}::Color::BLACK")),
            "white" => Ok(format!("{math_path}::Color::WHITE")),
            // Treat any other identifier as a Rust `Color` variable in scope.
            other => Ok(other.to_owned()),
        },
        Value::RustExpr(expr) => {
            let trimmed = expr.trim();
            if let Some(inner) = trimmed
                .strip_prefix("oklch(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return Ok(format!("{math_path}::Color::oklch({inner})"));
            }
            if let Some(inner) = trimmed
                .strip_prefix("oklcha(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return Ok(format!("{math_path}::Color::oklcha({inner})"));
            }
            if let Some(inner) = trimmed
                .strip_prefix("rgb(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return Ok(format!("{math_path}::Color::from_rgb8({inner})"));
            }
            if let Some(inner) = trimmed
                .strip_prefix("rgba(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return Ok(format!("{math_path}::Color::from_rgba8({inner})"));
            }
            Ok(trimmed.to_owned())
        }
        other => Err(DslError::new(
            span.line,
            span.col,
            format!(
                "expected color literal (#fff, transparent, oklch(...)) or Color expr, got {other:?}"
            ),
        )),
    }
}

fn emit_hex_const(raw: &str, span: SpanInfo, math_path: &str) -> Result<String, DslError> {
    let [r, g, b, a] = parse_hex_rgba8(raw, span)?;
    if a == 0 && r == 0 && g == 0 && b == 0 {
        return Ok(format!("{math_path}::Color::TRANSPARENT"));
    }
    if a == 255 && r == 0 && g == 0 && b == 0 {
        return Ok(format!("{math_path}::Color::BLACK"));
    }
    if a == 255 && r == 255 && g == 255 && b == 255 {
        return Ok(format!("{math_path}::Color::WHITE"));
    }
    let lr = srgb_u8_to_linear(r);
    let lg = srgb_u8_to_linear(g);
    let lb = srgb_u8_to_linear(b);
    let la = f32::from(a) / 255.0;
    Ok(format!(
        "{math_path}::Color::from_linear({lr:?}_f32, {lg:?}_f32, {lb:?}_f32, {la:?}_f32)"
    ))
}
