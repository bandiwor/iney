//! Fault-tolerant `.iney` lexer with exact byte spans for semantic tokens and structural analysis.

/// Kind of lexical token in a `.iney` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Comment,
    Attr,
    String,
    UnterminatedString,
    Char,
    HexColor,
    Number,
    ThemeToken,
    AtIdent,
    AtBare,
    Ident,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Eq,
    FatArrow,
    Arrow,
    ColonColon,
    Colon,
    Dot,
    Semi,
    Op,
    Newline,
}

/// Single lexical token with byte span (`start..end`) and 0-based `line`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    pub line: u32,
}

impl Token {
    pub fn slice<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

/// Lexes an entire `.iney` document into a flat token stream without ever failing.
pub fn lex(src: &str) -> Vec<Token> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::with_capacity(src.len() / 4);
    let mut i = 0_usize;
    let mut line = 0_u32;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\n' => {
                tokens.push(Token {
                    kind: TokenKind::Newline,
                    start: i,
                    end: i + 1,
                    line,
                });
                line += 1;
                i += 1;
            }
            // `// ...` line comment
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Comment,
                    start,
                    end: i,
                    line,
                });
            }
            // `#[...]` attribute, `#RGB`/`#RRGGBB` hex color, or `# ...` comment
            b'#' => {
                let start = i;
                if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                    i += 2;
                    let mut depth = 1_i32;
                    let mut in_str = false;
                    while i < bytes.len() && depth > 0 {
                        if bytes[i] == b'\n' {
                            break;
                        }
                        if in_str {
                            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                                i += 2;
                                continue;
                            }
                            if bytes[i] == b'"' {
                                in_str = false;
                            }
                        } else {
                            match bytes[i] {
                                b'"' => in_str = true,
                                b'[' => depth += 1,
                                b']' => depth -= 1,
                                _ => {}
                            }
                        }
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokenKind::Attr,
                        start,
                        end: i,
                        line,
                    });
                } else if is_hex_color_start(bytes, i) {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokenKind::HexColor,
                        start,
                        end: i,
                        line,
                    });
                } else {
                    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokenKind::Comment,
                        start,
                        end: i,
                        line,
                    });
                }
            }
            // String literal `"..."`
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        break;
                    }
                    if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                tokens.push(Token {
                    kind: if closed {
                        TokenKind::String
                    } else {
                        TokenKind::UnterminatedString
                    },
                    start,
                    end: i,
                    line,
                });
            }
            // Char literal `'a'` or Rust lifetime `'static`
            b'\'' => {
                let start = i;
                if let Some(end) = try_scan_char_literal(bytes, i) {
                    i = end;
                    tokens.push(Token {
                        kind: TokenKind::Char,
                        start,
                        end: i,
                        line,
                    });
                } else {
                    i += 1;
                    while i < bytes.len() && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokenKind::Ident,
                        start,
                        end: i,
                        line,
                    });
                }
            }
            // Sass `$theme` token
            b'$' => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::ThemeToken,
                    start,
                    end: i,
                    line,
                });
            }
            // `@event`, `@for`, `@if`, `@match`, `@t`, `@view`, `@children`, or reactive `@` prefix
            b'@' => {
                let start = i;
                i += 1;
                if i < bytes.len() && is_ident_start(bytes[i]) {
                    while i < bytes.len() && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokenKind::AtIdent,
                        start,
                        end: i,
                        line,
                    });
                } else {
                    tokens.push(Token {
                        kind: TokenKind::AtBare,
                        start,
                        end: i,
                        line,
                    });
                }
            }
            // Number literal (with optional `px` or `%` suffix)
            b'0'..=b'9' => {
                let start = i;
                if b == b'0'
                    && i + 1 < bytes.len()
                    && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'o')
                {
                    i += 2;
                    while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                        i += 1;
                    }
                } else {
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                        i += 1;
                        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                    // Optional unit suffix `px`, `%`, or Rust numeric suffix (`f32`, `u16`, `usize`, etc.)
                    if bytes[i..].starts_with(b"px")
                        && !bytes.get(i + 2).copied().is_some_and(is_ident_continue)
                    {
                        i += 2;
                    } else if bytes.get(i) == Some(&b'%') {
                        i += 1;
                    } else if i < bytes.len() && is_ident_start(bytes[i]) {
                        while i < bytes.len() && is_ident_continue(bytes[i]) {
                            i += 1;
                        }
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Number,
                    start,
                    end: i,
                    line,
                });
            }
            // Identifier (or raw string `r#"..."#`)
            c if is_ident_start(c) => {
                let start = i;
                if c == b'r'
                    && let Some(end) = try_scan_raw_string(bytes, i)
                {
                    let newlines = bytes[i..end]
                        .iter()
                        .fold(0_u32, |acc, &x| acc + u32::from(x == b'\n'));
                    tokens.push(Token {
                        kind: TokenKind::String,
                        start,
                        end,
                        line,
                    });
                    line += newlines;
                    i = end;
                    continue;
                }
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Ident,
                    start,
                    end: i,
                    line,
                });
            }
            b'(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b'{' => {
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b'}' => {
                tokens.push(Token {
                    kind: TokenKind::RBrace,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b'[' => {
                tokens.push(Token {
                    kind: TokenKind::LBracket,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b']' => {
                tokens.push(Token {
                    kind: TokenKind::RBracket,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b',' => {
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b';' => {
                tokens.push(Token {
                    kind: TokenKind::Semi,
                    start: i,
                    end: i + 1,
                    line,
                });
                i += 1;
            }
            b'.' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'.' {
                    let end = if bytes.get(i + 2) == Some(&b'=') {
                        i + 3
                    } else {
                        i + 2
                    };
                    tokens.push(Token {
                        kind: TokenKind::Op,
                        start: i,
                        end,
                        line,
                    });
                    i = end;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Dot,
                        start: i,
                        end: i + 1,
                        line,
                    });
                    i += 1;
                }
            }
            b':' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b':' {
                    tokens.push(Token {
                        kind: TokenKind::ColonColon,
                        start: i,
                        end: i + 2,
                        line,
                    });
                    i += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Colon,
                        start: i,
                        end: i + 1,
                        line,
                    });
                    i += 1;
                }
            }
            b'=' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    tokens.push(Token {
                        kind: TokenKind::FatArrow,
                        start: i,
                        end: i + 2,
                        line,
                    });
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::Op,
                        start: i,
                        end: i + 2,
                        line,
                    });
                    i += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Eq,
                        start: i,
                        end: i + 1,
                        line,
                    });
                    i += 1;
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                tokens.push(Token {
                    kind: TokenKind::Arrow,
                    start: i,
                    end: i + 2,
                    line,
                });
                i += 2;
            }
            b'&' | b'|' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'?' => {
                let start = i;
                i += 1;
                if i < bytes.len()
                    && (bytes[i] == b'='
                        || (bytes[start] == b'&' && bytes[i] == b'&')
                        || (bytes[start] == b'|' && bytes[i] == b'|')
                        || (bytes[start] == b'<' && bytes[i] == b'<')
                        || (bytes[start] == b'>' && bytes[i] == b'>'))
                {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Op,
                    start,
                    end: i,
                    line,
                });
            }
            _ => {
                // Skip unknown UTF-8 char safely.
                let ch_len = src[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
        }
    }

    tokens
}

const fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

const fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_hex_color_start(bytes: &[u8], hash_idx: usize) -> bool {
    let mut k = hash_idx + 1;
    let mut count = 0;
    while k < bytes.len() && bytes[k].is_ascii_hexdigit() {
        k += 1;
        count += 1;
    }
    // Check that it's not a `# comment` at line start (a comment starts with `# ` or `#word` where word has non-hex chars).
    if count < 3 {
        return false;
    }
    // If preceded immediately by newline/indent and followed by non-hex text, it's a comment.
    if k < bytes.len() && bytes[k].is_ascii_alphabetic() {
        return false;
    }
    // Check it's not at start of line as a standalone `#deadbeef` comment — hex colors only appear after `=`, `(`, `,`, or space after value.
    let mut p = hash_idx;
    while p > 0 && matches!(bytes[p - 1], b' ' | b'\t') {
        p -= 1;
    }
    p > 0 && bytes[p - 1] != b'\n'
}

fn try_scan_char_literal(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 2 >= bytes.len() || bytes[i] != b'\'' {
        return None;
    }
    if bytes[i + 1] == b'\\' {
        if i + 3 < bytes.len() && bytes[i + 3] == b'\'' {
            return Some(i + 4);
        }
        return None;
    }
    if bytes[i + 2] == b'\'' {
        return Some(i + 3);
    }
    None
}

fn try_scan_raw_string(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    let mut hashes = 0_usize;
    while j < bytes.len() && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut h = 0;
            while h < hashes && bytes.get(j + 1 + h) == Some(&b'#') {
                h += 1;
            }
            if h == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(bytes.len())
}

/// Parses `#RGB`, `#RGBA`, `#RRGGBB`, or `#RRGGBBAA` into normalized `(r, g, b, a)` in `0.0..=1.0`.
pub fn parse_hex_color(raw: &str) -> Option<(f64, f64, f64, f64)> {
    let hex = raw.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                1.0,
            ))
        }
        4 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
            Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                f64::from(a) / 255.0,
            ))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                1.0,
            ))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                f64::from(a) / 255.0,
            ))
        }
        _ => None,
    }
}
