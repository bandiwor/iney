//! Zero-dependency parsers for JSON (nested or flat) and key-value / Fluent-style translation files.

use std::fmt;

/// Error returned while parsing a translation resource file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceParseError {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl fmt::Display for ResourceParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "resource parse error at {}:{}: {}",
            self.line, self.col, self.message
        )
    }
}

impl std::error::Error for ResourceParseError {}

/// Parses a JSON translation object into `(key, template)` pairs.
///
/// Nested JSON objects are automatically flattened with `.` separators:
/// ```json
/// { "nav": { "save": "Save", "cancel": "Cancel" } }
/// ```
/// yields `[("nav.save", "Save"), ("nav.cancel", "Cancel")]`.
/// Keys prefixed with `@` (e.g. `"@brand": "iney"`) are preserved as shared term definitions.
pub fn parse_json_messages(src: &str) -> Result<Vec<(String, String)>, ResourceParseError> {
    let mut parser = JsonParser::new(src);
    parser.skip_ws();
    let mut out = Vec::new();
    parser.parse_object("", &mut out)?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(parser.err("unexpected trailing characters after JSON root object"));
    }
    Ok(out)
}

/// Parses a Fluent-inspired / `.ini` / `.properties` translation file into `(key, template)` pairs.
///
/// Features:
/// - `#` or `//` full-line comments
/// - `[namespace]` section headers (auto-prepended as `namespace.key`)
/// - `@term = Value` shared brand/term definitions (never prefixed by section)
/// - Multiline continuations when subsequent lines start with 2+ spaces or a tab
pub fn parse_kv_messages(src: &str) -> Result<Vec<(String, String)>, ResourceParseError> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut section: Option<String> = None;
    let mut prev_key_indent: Option<usize> = None;

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed_end = raw_line.trim_end_matches(['\r', ' ', '\t']);
        let trimmed = trimmed_end.trim_start();
        let indent = trimmed_end.len() - trimmed.len();

        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }

        // More deeply indented line than the active key appends as a multiline continuation.
        if let Some(key_indent) = prev_key_indent
            && indent > key_indent
            && !(trimmed.starts_with('[') && trimmed.ends_with(']'))
            && let Some((_, prev_val)) = out.last_mut()
        {
            if !prev_val.is_empty() {
                prev_val.push('\n');
            }
            prev_val.push_str(&unescape_kv_value(trimmed));
            continue;
        }

        // Section header `[file_dialog]`
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let sec = trimmed[1..trimmed.len() - 1].trim();
            section = if sec.is_empty() {
                None
            } else {
                Some(sec.to_owned())
            };
            prev_key_indent = None;
            continue;
        }

        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            return Err(ResourceParseError {
                line: line_no,
                col: 1,
                message: format!("expected `key = value`, found `{trimmed}`"),
            });
        };
        let key_part = lhs.trim();
        if key_part.is_empty() {
            return Err(ResourceParseError {
                line: line_no,
                col: 1,
                message: String::from("empty translation key before `=`"),
            });
        }
        let full_key = if key_part.starts_with('@') {
            key_part.to_owned()
        } else if let Some(sec) = &section {
            format!("{sec}.{key_part}")
        } else {
            key_part.to_owned()
        };
        let val = unescape_kv_value(rhs.trim());
        out.push((full_key, val));
        prev_key_indent = Some(indent);
    }

    Ok(out)
}

fn unescape_kv_value(raw: &str) -> String {
    let s = if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') | None => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

// ---- Minimal strict RFC 8259 JSON object/string parser (zero dependencies) ----

struct JsonParser<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> JsonParser<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_ws(&mut self) {
        // Strip UTF-8 BOM if present at byte 0.
        if self.pos == 0 && self.src.starts_with('\u{FEFF}') {
            self.pos += '\u{FEFF}'.len_utf8();
        }
        while let Some(ch) = self.peek() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn err(&self, message: impl Into<String>) -> ResourceParseError {
        ResourceParseError {
            line: self.line,
            col: self.col,
            message: message.into(),
        }
    }

    fn parse_object(
        &mut self,
        prefix: &str,
        out: &mut Vec<(String, String)>,
    ) -> Result<(), ResourceParseError> {
        if self.bump() != Some('{') {
            return Err(self.err("expected '{'"));
        }
        self.skip_ws();
        if self.peek() == Some('}') {
            self.bump();
            return Ok(());
        }

        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump() != Some(':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.skip_ws();

            let full_key = if prefix.is_empty() || key.starts_with('@') {
                key
            } else {
                format!("{prefix}.{key}")
            };

            match self.peek() {
                Some('"') => {
                    let val = self.parse_string()?;
                    out.push((full_key, val));
                }
                Some('{') => {
                    self.parse_object(&full_key, out)?;
                }
                _ => {
                    return Err(self.err(format!(
                        "expected string or nested object for key `{full_key}`"
                    )));
                }
            }

            self.skip_ws();
            match self.bump() {
                Some(',') => {
                    self.skip_ws();
                    // Gracefully allow trailing comma before `}` if present.
                    if self.peek() == Some('}') {
                        self.bump();
                        return Ok(());
                    }
                }
                Some('}') => return Ok(()),
                _ => return Err(self.err("expected ',' or '}' in JSON object")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ResourceParseError> {
        if self.bump() != Some('"') {
            return Err(self.err("expected '\"'"));
        }
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let esc = self
                        .bump()
                        .ok_or_else(|| self.err("unterminated escape sequence"))?;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let code = self.read_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // UTF-16 surrogate pair (`\uD83D\uDE00`).
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err(
                                        self.err("expected low surrogate after high surrogate")
                                    );
                                }
                                let low = self.read_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.err("invalid UTF-16 low surrogate"));
                                }
                                let combined = 0x1_0000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let decoded = char::from_u32(combined)
                                    .ok_or_else(|| self.err("invalid Unicode scalar value"))?;
                                out.push(decoded);
                            } else {
                                let decoded = char::from_u32(u32::from(code))
                                    .ok_or_else(|| self.err("invalid Unicode escape"))?;
                                out.push(decoded);
                            }
                        }
                        other => {
                            return Err(self.err(format!("invalid JSON escape `\\{other}`")));
                        }
                    }
                }
                c if c.is_control() => {
                    return Err(self.err("unescaped control character in JSON string"));
                }
                c => out.push(c),
            }
        }
        Err(self.err("unterminated JSON string"))
    }

    fn read_hex4(&mut self) -> Result<u16, ResourceParseError> {
        let mut val = 0_u16;
        for _ in 0..4 {
            let ch = self
                .bump()
                .ok_or_else(|| self.err("truncated \\uXXXX escape"))?;
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| self.err(format!("invalid hex digit `{ch}` in \\uXXXX")))?;
            val = (val << 4) | (digit as u16);
        }
        Ok(val)
    }
}
