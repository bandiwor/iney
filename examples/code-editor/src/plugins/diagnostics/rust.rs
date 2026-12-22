//! Fast Rust static diagnostics (delimiter balance, string/char literals, TODO/FIXME, `.unwrap()`).

use iney::prelude::*;

pub fn analyze(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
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
