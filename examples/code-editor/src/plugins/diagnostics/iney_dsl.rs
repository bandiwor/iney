//! Fast `.iney` template diagnostics (indentation, string literals, `@t("")`, property checks).

use iney::prelude::*;

pub fn analyze(text: &str) -> Vec<Diagnostic> {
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

            if let Some(rel) = trimmed.find("@t(\"\")") {
                diags.push(Diagnostic {
                    range: (offset + indent + rel)..(offset + indent + rel + 6),
                    severity: DiagnosticSeverity::Error,
                    message: String::from("Empty i18n translation key in `@t(\"\")`"),
                });
            }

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
