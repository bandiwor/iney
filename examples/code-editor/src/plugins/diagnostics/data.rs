//! Fast JSON and TOML static diagnostics.

use iney::prelude::*;

pub fn analyze_json(text: &str) -> Vec<Diagnostic> {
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

pub fn analyze_toml(text: &str) -> Vec<Diagnostic> {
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
