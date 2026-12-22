//! Fast C/C++ static diagnostics supporting C23 digit separators (`1'000`) and preprocessor
//! conditional branches (`#if`/`#elif`/`#else`/`#endif`).

use iney::prelude::*;

#[derive(Debug)]
struct CPpFrame {
    saved_stack: Vec<(u8, usize)>,
    branch_stacks: Vec<Vec<(u8, usize)>>,
    has_else: bool,
    cur_branch_disabled: bool,
    parent_disabled: bool,
}

fn same_delimiter_shape(a: &[(u8, usize)], b: &[(u8, usize)]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.0 == y.0)
}

fn is_c_if_zero_condition(cond: &str) -> bool {
    let trimmed = cond
        .split("//")
        .next()
        .unwrap_or(cond)
        .split("/*")
        .next()
        .unwrap_or(cond)
        .trim();
    trimmed == "0"
}

fn advance_c_pp_directive_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'\\' {
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'\n' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

pub fn analyze(text: &str) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut pp_stack: Vec<CPpFrame> = Vec::new();
    let mut i = 0_usize;
    let mut at_line_start = true;

    while i < bytes.len() {
        let b = bytes[i];
        let in_disabled_branch = pp_stack
            .last()
            .is_some_and(|f| f.cur_branch_disabled || f.parent_disabled);

        if b == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if at_line_start && matches!(b, b' ' | b'\t' | b'\r') {
            i += 1;
            continue;
        }
        if at_line_start && b == b'#' {
            let line_end = advance_c_pp_directive_line(bytes, i + 1);
            let mut k = i + 1;
            while k < line_end && matches!(bytes[k], b' ' | b'\t') {
                k += 1;
            }
            let kw_start = k;
            while k < line_end && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
                k += 1;
            }
            let kw = &text[kw_start..k];
            let rest = text[k..line_end].trim();

            match kw {
                "if" | "ifdef" | "ifndef" => {
                    let is_zero = kw == "if" && is_c_if_zero_condition(rest);
                    pp_stack.push(CPpFrame {
                        saved_stack: stack.clone(),
                        branch_stacks: Vec::new(),
                        has_else: false,
                        cur_branch_disabled: is_zero,
                        parent_disabled: in_disabled_branch,
                    });
                }
                "elif" | "elifdef" | "elifndef" | "else" => {
                    if let Some(frame) = pp_stack.last_mut() {
                        if !frame.parent_disabled && !frame.cur_branch_disabled {
                            frame.branch_stacks.push(std::mem::take(&mut stack));
                        }
                        stack.clone_from(&frame.saved_stack);
                        if kw == "else" {
                            frame.has_else = true;
                            frame.cur_branch_disabled = false;
                        } else {
                            frame.cur_branch_disabled =
                                kw == "elif" && is_c_if_zero_condition(rest);
                        }
                    }
                }
                "endif" => {
                    if let Some(mut frame) = pp_stack.pop() {
                        if frame.parent_disabled {
                            stack = frame.saved_stack;
                        } else {
                            if !frame.cur_branch_disabled {
                                frame.branch_stacks.push(std::mem::take(&mut stack));
                            }
                            if frame.branch_stacks.is_empty() {
                                stack = frame.saved_stack;
                            } else if frame
                                .branch_stacks
                                .iter()
                                .all(|bs| same_delimiter_shape(bs, &frame.branch_stacks[0]))
                            {
                                stack = frame.branch_stacks.swap_remove(0);
                            } else if !frame.has_else
                                || frame
                                    .branch_stacks
                                    .iter()
                                    .any(|bs| same_delimiter_shape(bs, &frame.saved_stack))
                            {
                                stack = frame.saved_stack;
                            } else {
                                stack = frame
                                    .branch_stacks
                                    .into_iter()
                                    .min_by_key(Vec::len)
                                    .unwrap_or(frame.saved_stack);
                            }
                        }
                    }
                }
                _ => {}
            }

            i = line_end;
            at_line_start = true;
            continue;
        }
        at_line_start = false;

        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if !in_disabled_branch {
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
            }
            continue;
        }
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
            if !closed && !in_disabled_branch {
                diags.push(Diagnostic {
                    range: start..(start + 2).min(bytes.len()),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Unterminated block comment `/*`"),
                });
                break;
            }
            continue;
        }
        if in_disabled_branch {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' {
                    if matches!(c, b'e' | b'E' | b'p' | b'P')
                        && matches!(bytes.get(i + 1), Some(b'+' | b'-'))
                    {
                        i += 2;
                        continue;
                    }
                    i += 1;
                } else if c == b'\'' && bytes.get(i + 1).is_some_and(u8::is_ascii_alphanumeric) {
                    i += 2;
                } else {
                    break;
                }
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            continue;
        }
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
