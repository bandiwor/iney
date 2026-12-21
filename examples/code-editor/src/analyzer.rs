//! Live zero-dependency static analyzer & symbol outline extractor for Rust, C/H, `.iney` DSL,
//! JSON, and TOML buffers.

use iney::prelude::*;

/// One extracted outline symbol (function, struct, enum, `.iney` tag, TOML section, JSON key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: &'static str,
    /// 0-based line index in the buffer.
    pub line: usize,
}

/// Runs fast incremental syntax & style diagnostics on `text` for `lang`.
pub fn analyze_buffer(text: &str, lang: SyntaxLanguage) -> Vec<Diagnostic> {
    match lang {
        SyntaxLanguage::Rust => analyze_rust(text),
        SyntaxLanguage::C => analyze_c(text),
        SyntaxLanguage::Iney => analyze_iney(text),
        SyntaxLanguage::Json => analyze_json(text),
        SyntaxLanguage::Toml => analyze_toml(text),
        SyntaxLanguage::Plain => Vec::new(),
    }
}

/// Extracts navigable structural symbols for the IDE Outline sidebar.
pub fn extract_symbols(text: &str, lang: SyntaxLanguage) -> Vec<OutlineSymbol> {
    let mut out = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match lang {
            SyntaxLanguage::Rust => {
                let rest = trimmed
                    .strip_prefix("pub(crate) ")
                    .or_else(|| trimmed.strip_prefix("pub(super) "))
                    .or_else(|| trimmed.strip_prefix("pub "))
                    .unwrap_or(trimmed);
                let rest = rest
                    .strip_prefix("async ")
                    .or_else(|| rest.strip_prefix("const "))
                    .unwrap_or(rest);
                for (kw, kind) in [
                    ("fn ", "fn"),
                    ("struct ", "struct"),
                    ("enum ", "enum"),
                    ("trait ", "trait"),
                    ("impl ", "impl"),
                    ("mod ", "mod"),
                    ("type ", "type"),
                ] {
                    if let Some(after) = rest.strip_prefix(kw) {
                        let name: String = after
                            .chars()
                            .take_while(|c| {
                                c.is_alphanumeric() || matches!(c, '_' | '<' | '>' | ':')
                            })
                            .collect();
                        if !name.is_empty() {
                            out.push(OutlineSymbol {
                                name,
                                kind,
                                line: line_idx,
                            });
                        }
                        break;
                    }
                }
            }
            SyntaxLanguage::C => {
                if let Some(sym) = extract_c_symbol(raw_line, trimmed, line_idx) {
                    out.push(sym);
                }
            }
            SyntaxLanguage::Iney => {
                if !trimmed.starts_with("//") && !trimmed.contains(':') {
                    let indent = raw_line.len() - raw_line.trim_start().len();
                    if indent <= 4 {
                        let tag: String = trimmed
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '@'))
                            .collect();
                        if !tag.is_empty() {
                            out.push(OutlineSymbol {
                                name: trimmed.chars().take(34).collect(),
                                kind: "tag",
                                line: line_idx,
                            });
                        }
                    }
                }
            }
            SyntaxLanguage::Json => {
                if let Some(after_q) = trimmed.strip_prefix('"')
                    && let Some((key, rest)) = after_q.split_once('"')
                    && rest.trim_start().starts_with(':')
                {
                    let indent = raw_line.len() - raw_line.trim_start().len();
                    if indent <= 2 {
                        out.push(OutlineSymbol {
                            name: key.to_owned(),
                            kind: "key",
                            line: line_idx,
                        });
                    }
                }
            }
            SyntaxLanguage::Toml => {
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    out.push(OutlineSymbol {
                        name: trimmed.trim_matches(['[', ']']).to_owned(),
                        kind: "sec",
                        line: line_idx,
                    });
                }
            }
            SyntaxLanguage::Plain => {}
        }
    }
    out
}

fn analyze_rust(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            let comment = &text[start..i];
            if let Some(rel) = comment.find("FIXME") {
                diags.push(Diagnostic {
                    range: (start + rel)..(start + rel + 5),
                    severity: DiagnosticSeverity::Warning,
                    message: String::from("FIXME marker requires attention"),
                });
            } else if let Some(rel) = comment.find("TODO") {
                diags.push(Diagnostic {
                    range: (start + rel)..(start + rel + 4),
                    severity: DiagnosticSeverity::Info,
                    message: String::from("Pending TODO item"),
                });
            }
            continue;
        }
        // Double-quoted string literal
        if b == b'"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    break;
                }
                i += 1;
            }
            if !closed {
                diags.push(Diagnostic {
                    range: start..i.min(bytes.len()),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Unterminated string literal"),
                });
            }
            continue;
        }
        // Character literal `'x'` (skip lifetimes `'a`)
        if b == b'\'' {
            if bytes.get(i + 1) == Some(&b'\\') && bytes.get(i + 3) == Some(&b'\'') {
                i += 4;
                continue;
            }
            if bytes.get(i + 2) == Some(&b'\'') {
                i += 3;
                continue;
            }
        }
        // Delimiter balancing
        if matches!(b, b'(' | b'[' | b'{') {
            stack.push((b, i));
        } else if matches!(b, b')' | b']' | b'}') {
            let expected = match b {
                b')' => b'(',
                b']' => b'[',
                _ => b'{',
            };
            if let Some(&(open, _)) = stack.last()
                && open == expected
            {
                stack.pop();
            } else {
                diags.push(Diagnostic {
                    range: i..(i + 1),
                    severity: DiagnosticSeverity::Error,
                    message: format!("Unexpected closing delimiter `{}`", char::from(b)),
                });
            }
        }
        i += 1;
    }

    for (open, pos) in stack {
        diags.push(Diagnostic {
            range: pos..(pos + 1),
            severity: DiagnosticSeverity::Error,
            message: format!("Unclosed delimiter `{}`", char::from(open)),
        });
    }

    // Advisory `.unwrap()` check
    let mut search = 0;
    while let Some(rel) = text[search..].find(".unwrap()") {
        let pos = search + rel;
        let line_start = text[..pos].rfind('\n').map_or(0, |n| n + 1);
        if !text[line_start..pos].contains("//") {
            diags.push(Diagnostic {
                range: pos..(pos + 9),
                severity: DiagnosticSeverity::Warning,
                message: String::from("Consider `.expect(...)` or `?` instead of `.unwrap()`"),
            });
        }
        search = pos + 9;
    }

    diags.sort_by_key(|d| d.range.start);
    diags
}

fn extract_c_symbol(raw_line: &str, trimmed: &str, line_idx: usize) -> Option<OutlineSymbol> {
    if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
        return None;
    }
    if let Some(after_hash) = trimmed.strip_prefix('#') {
        let rest = after_hash.trim_start();
        if let Some(after_def) = rest.strip_prefix("define ") {
            let name: String = after_def
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(OutlineSymbol {
                    name,
                    kind: "def",
                    line: line_idx,
                });
            }
        }
        return None;
    }
    let rest = trimmed.strip_prefix("typedef ").unwrap_or(trimmed);
    for (kw, kind) in [
        ("struct ", "struct"),
        ("enum ", "enum"),
        ("union ", "union"),
    ] {
        if let Some(after) = rest.strip_prefix(kw) {
            let name: String = after
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() && (trimmed.contains('{') || trimmed.ends_with(';')) {
                return Some(OutlineSymbol {
                    name,
                    kind,
                    line: line_idx,
                });
            }
        }
    }
    // Top-level C function definition/prototype (column 0, `ret_type fn_name(...)`).
    if !raw_line.starts_with(' ')
        && !raw_line.starts_with('\t')
        && let Some(paren) = trimmed.find('(')
    {
        let before = trimmed[..paren].trim_end();
        let name: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let has_prefix = before.len() > name.len();
        if has_prefix
            && !name.is_empty()
            && !matches!(
                name.as_str(),
                "if" | "for" | "while" | "switch" | "return" | "sizeof"
            )
            && (trimmed.ends_with('{') || trimmed.ends_with(';') || trimmed.ends_with(')'))
        {
            return Some(OutlineSymbol {
                name,
                kind: "fn",
                line: line_idx,
            });
        }
    }
    None
}

fn analyze_c(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            let comment = &text[start..i];
            if let Some(rel) = comment.find("FIXME") {
                diags.push(Diagnostic {
                    range: (start + rel)..(start + rel + 5),
                    severity: DiagnosticSeverity::Warning,
                    message: String::from("FIXME marker requires attention"),
                });
            } else if let Some(rel) = comment.find("TODO") {
                diags.push(Diagnostic {
                    range: (start + rel)..(start + rel + 4),
                    severity: DiagnosticSeverity::Info,
                    message: String::from("Pending TODO item"),
                });
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                diags.push(Diagnostic {
                    range: start..(start + 2).min(bytes.len()),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Unterminated block comment `/*`"),
                });
                break;
            }
            continue;
        }
        // String or char literal
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    break;
                }
                i += 1;
            }
            if !closed {
                diags.push(Diagnostic {
                    range: start..i.min(bytes.len()),
                    severity: DiagnosticSeverity::Error,
                    message: if quote == b'"' {
                        String::from("Unterminated string literal")
                    } else {
                        String::from("Unterminated character literal")
                    },
                });
            }
            continue;
        }
        // Delimiter balancing
        if matches!(b, b'(' | b'[' | b'{') {
            stack.push((b, i));
        } else if matches!(b, b')' | b']' | b'}') {
            let expected = match b {
                b')' => b'(',
                b']' => b'[',
                _ => b'{',
            };
            if let Some(&(open, _)) = stack.last()
                && open == expected
            {
                stack.pop();
            } else {
                diags.push(Diagnostic {
                    range: i..(i + 1),
                    severity: DiagnosticSeverity::Error,
                    message: format!("Unexpected closing delimiter `{}`", char::from(b)),
                });
            }
        }
        i += 1;
    }

    for (open, pos) in stack {
        diags.push(Diagnostic {
            range: pos..(pos + 1),
            severity: DiagnosticSeverity::Error,
            message: format!("Unclosed delimiter `{}`", char::from(open)),
        });
    }

    diags.sort_by_key(|d| d.range.start);
    diags
}

fn analyze_iney(text: &str) -> Vec<Diagnostic> {
    const KNOWN_PROPS: &[&str] = &[
        "w",
        "h",
        "p",
        "px",
        "py",
        "gap",
        "bg",
        "color",
        "border",
        "rounded",
        "shadow",
        "opacity",
        "font",
        "size",
        "weight",
        "align",
        "justify",
        "grow",
        "min_w",
        "min_h",
        "max_w",
        "max_h",
        "visible",
        "disabled",
        "clip",
        "scroll",
        "wrap",
        "padding",
        "margin",
        "cursor",
        "role",
        "aria_label",
        "on_click",
        "on_change",
        "on_submit",
        "@nav",
    ];

    let mut diags = Vec::new();
    let mut offset = 0_usize;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let indent = line.len() - line.trim_start().len();
        let trimmed = &line[indent..];

        if line.starts_with('\t') {
            diags.push(Diagnostic {
                range: offset..(offset + 1),
                severity: DiagnosticSeverity::Warning,
                message: String::from("Prefer spaces over tabs in `.iney` indentation"),
            });
        } else if indent % 2 != 0 && !trimmed.is_empty() && !trimmed.starts_with("//") {
            diags.push(Diagnostic {
                range: offset..(offset + indent),
                severity: DiagnosticSeverity::Warning,
                message: String::from("Odd indentation width; `.iney` recommends 2-space indents"),
            });
        }

        if !trimmed.is_empty() && !trimmed.starts_with("//") {
            // Unclosed quotes check
            let mut in_str = false;
            let mut str_start = 0;
            let bytes = trimmed.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' && in_str && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    if !in_str {
                        str_start = i;
                    }
                    in_str = !in_str;
                }
                i += 1;
            }
            if in_str {
                diags.push(Diagnostic {
                    range: (offset + indent + str_start)..(offset + line.len()),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Unterminated string literal in `.iney` view"),
                });
            }

            // Empty `@t("")` check
            if let Some(rel) = trimmed.find("@t(\"\")") {
                diags.push(Diagnostic {
                    range: (offset + indent + rel)..(offset + indent + rel + 6),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Empty i18n translation key in `@t(\"\")`"),
                });
            }

            // Property name check
            if let Some(colon) = trimmed.find(':') {
                let prop = trimmed[..colon].trim();
                let looks_like_prop = !prop.is_empty()
                    && prop
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@'));
                if looks_like_prop && !KNOWN_PROPS.contains(&prop) {
                    diags.push(Diagnostic {
                        range: (offset + indent)..(offset + indent + colon),
                        severity: DiagnosticSeverity::Warning,
                        message: format!("Unknown `.iney` property `{prop}`"),
                    });
                }
            }
        }

        offset += raw_line.len() + 1;
    }

    diags
}

fn analyze_json(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    break;
                }
                i += 1;
            }
            if !closed {
                diags.push(Diagnostic {
                    range: start..i.min(bytes.len()),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Unterminated JSON string"),
                });
            }
            continue;
        }
        if b == b',' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if matches!(bytes.get(j), Some(b'}' | b']')) {
                diags.push(Diagnostic {
                    range: i..(i + 1),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Trailing comma is not allowed in strict JSON"),
                });
            }
        } else if matches!(b, b'{' | b'[') {
            stack.push((b, i));
        } else if matches!(b, b'}' | b']') {
            let want = if b == b'}' { b'{' } else { b'[' };
            if stack.last().is_some_and(|&(o, _)| o == want) {
                stack.pop();
            } else {
                diags.push(Diagnostic {
                    range: i..(i + 1),
                    severity: DiagnosticSeverity::Error,
                    message: format!("Mismatched JSON closing `{}`", char::from(b)),
                });
            }
        }
        i += 1;
    }
    for (open, pos) in stack {
        diags.push(Diagnostic {
            range: pos..(pos + 1),
            severity: DiagnosticSeverity::Error,
            message: format!("Unclosed JSON `{}`", char::from(open)),
        });
    }
    diags
}

fn analyze_toml(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let mut offset = 0;
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.starts_with('[') && !trimmed.contains(']') {
            diags.push(Diagnostic {
                range: offset..(offset + line.len()),
                severity: DiagnosticSeverity::Error,
                message: String::from("Unclosed TOML table header `[...]`"),
            });
        }
        offset += raw_line.len() + 1;
    }
    diags
}
