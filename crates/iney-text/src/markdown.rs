//! Zero-dependency Markdown parser lowering `CommonMark` + Telegram-style `||spoilers||`
//! into structured [`MdBlock`] items and styled [`RichText`] paragraphs.

use crate::rich::{RichSpan, RichText};

/// Block-level Markdown AST element.
#[derive(Debug, Clone, PartialEq)]
pub enum MdBlock {
    Heading {
        level: u8,
        content: RichText,
    },
    Paragraph(RichText),
    Blockquote(Vec<Self>),
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    ListItem {
        ordered: Option<usize>,
        content: RichText,
    },
    HorizontalRule,
}

/// Parses Markdown source into a sequence of structured [`MdBlock`] nodes.
///
/// Supports:
/// - Headings (`#`, `##`, `###`)
/// - Paragraphs with soft-wrap joining
/// - Fenced code blocks (` ```lang ... ``` `)
/// - Blockquotes (`> ...`)
/// - Unordered (`- `, `* `) and ordered (`1. `) lists
/// - Horizontal rules (`---`, `***`)
/// - Inline `**bold**`, `*italic*`, `~~strike~~`, `` `code` ``, `||spoiler||`,
///   `[links](url)`, and bare `https://...` URLs.
pub fn parse_markdown(input: &str) -> Vec<MdBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0_usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if let Some(fence_rest) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            let fence = if trimmed.starts_with("```") {
                "```"
            } else {
                "~~~"
            };
            let lang_str = fence_rest.trim();
            let language = (!lang_str.is_empty()).then(|| lang_str.to_owned());
            i += 1;
            let mut code = String::new();
            while i < lines.len() {
                if lines[i].trim().starts_with(fence) {
                    i += 1;
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[i]);
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock { language, code });
            continue;
        }

        // Horizontal rule
        if is_hr(trimmed) {
            blocks.push(MdBlock::HorizontalRule);
            i += 1;
            continue;
        }

        // ATX Heading (# .. ###)
        if let Some((level, rest)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                content: parse_inline_markdown(rest),
            });
            i += 1;
            continue;
        }

        // Blockquote (> ...)
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let qt = lines[i].trim();
                if let Some(after) = qt.strip_prefix('>') {
                    quote_lines.push(after.strip_prefix(' ').unwrap_or(after));
                    i += 1;
                } else {
                    break;
                }
            }
            let inner = parse_markdown(&quote_lines.join("\n"));
            blocks.push(MdBlock::Blockquote(inner));
            continue;
        }

        // Unordered list item (- / * / •)
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            blocks.push(MdBlock::ListItem {
                ordered: None,
                content: parse_inline_markdown(rest),
            });
            i += 1;
            continue;
        }

        // Ordered list item (1. ...)
        if let Some((num, rest)) = parse_ordered_item(trimmed) {
            blocks.push(MdBlock::ListItem {
                ordered: Some(num),
                content: parse_inline_markdown(rest),
            });
            i += 1;
            continue;
        }

        // Paragraph: collect contiguous normal lines
        let mut para = String::new();
        while i < lines.len() {
            let cur = lines[i].trim();
            if cur.is_empty()
                || cur.starts_with("```")
                || cur.starts_with("~~~")
                || cur.starts_with('>')
                || is_hr(cur)
                || parse_heading(cur).is_some()
                || cur.starts_with("- ")
                || cur.starts_with("* ")
                || parse_ordered_item(cur).is_some()
            {
                break;
            }
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(cur);
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(MdBlock::Paragraph(parse_inline_markdown(&para)));
        }
    }

    blocks
}

/// Parses inline Markdown into a [`RichText`] with bold, italic, strikethrough, inline code,
/// `[links](url)`, bare URLs, and Telegram-style `||spoilers||`.
pub fn parse_inline_markdown(src: &str) -> RichText {
    let mut out = RichText::new();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;

    while i < len {
        // Escape sequences (\*, \`, \|, \[, \\)
        if bytes[i] == b'\\'
            && i + 1 < len
            && let Some(ch) = src[i + 1..].chars().next()
        {
            out.text.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }

        // Inline code: `code`
        if bytes[i] == b'`'
            && let Some(end_rel) = src[i + 1..].find('`')
        {
            let content = &src[i + 1..i + 1 + end_rel];
            if !content.is_empty() {
                out.push_code(content);
                i += end_rel + 2;
                continue;
            }
        }

        // Spoiler: ||secret||
        if src[i..].starts_with("||")
            && let Some(end_rel) = src[i + 2..].find("||")
            && end_rel > 0
        {
            let content = &src[i + 2..i + 2 + end_rel];
            out.push_spoiler(content);
            i += end_rel + 4;
            continue;
        }

        // Bold: **text** or __text__
        if (src[i..].starts_with("**") || src[i..].starts_with("__"))
            && let delim = &src[i..i + 2]
            && let Some(end_rel) = src[i + 2..].find(delim)
            && end_rel > 0
        {
            let content = &src[i + 2..i + 2 + end_rel];
            out.push_bold(content);
            i += end_rel + 4;
            continue;
        }

        // Strikethrough: ~~text~~
        if src[i..].starts_with("~~")
            && let Some(end_rel) = src[i + 2..].find("~~")
            && end_rel > 0
        {
            let content = &src[i + 2..i + 2 + end_rel];
            out.push_strike(content);
            i += end_rel + 4;
            continue;
        }

        // Italic: *text* or _text_ (avoiding word-internal snake_case underscores)
        if (bytes[i] == b'*'
            || (bytes[i] == b'_'
                && (i == 0
                    || !src[..i]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric))))
            && let delim = bytes[i] as char
            && let Some(end_rel) = src[i + 1..].find(delim)
            && end_rel > 0
        {
            let content = &src[i + 1..i + 1 + end_rel];
            if !content.starts_with(' ') && !content.ends_with(' ') {
                out.push_italic(content);
                i += end_rel + 2;
                continue;
            }
        }

        // Markdown link: [label](url)
        if bytes[i] == b'['
            && let Some(close_bracket) = src[i + 1..].find("](")
        {
            let label = &src[i + 1..i + 1 + close_bracket];
            let url_start = i + 1 + close_bracket + 2;
            if let Some(close_paren) = src[url_start..].find(')') {
                let url = src[url_start..url_start + close_paren].trim();
                if !label.is_empty() && !url.is_empty() {
                    out.push_link(label, url);
                    i = url_start + close_paren + 1;
                    continue;
                }
            }
        }

        // Bare URL auto-linking: https://... or http://...
        if src[i..].starts_with("https://") || src[i..].starts_with("http://") {
            let mut end = i;
            for (rel, ch) in src[i..].char_indices() {
                if ch.is_whitespace() || matches!(ch, ')' | ']' | '<' | '>' | '"') {
                    break;
                }
                end = i + rel + ch.len_utf8();
            }
            // Strip trailing punctuation like `.` or `,` or `!`
            let mut url = &src[i..end];
            while let Some(last) = url.chars().next_back() {
                if matches!(last, '.' | ',' | ';' | '!' | '?') {
                    url = &url[..url.len() - last.len_utf8()];
                } else {
                    break;
                }
            }
            if url.len() > "http://a".len() {
                let mut span = RichSpan::new(0..0);
                span.link = Some(url.to_owned());
                span.weight = Some(500);
                out.push_span(url, span);
                i += url.len();
                continue;
            }
        }

        // Regular UTF-8 character
        if let Some(ch) = src[i..].chars().next() {
            out.text.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn is_hr(line: &str) -> bool {
    let stripped: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    stripped.len() >= 3
        && (stripped.chars().all(|c| c == '-')
            || stripped.chars().all(|c| c == '*')
            || stripped.chars().all(|c| c == '_'))
}

fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

fn parse_ordered_item(line: &str) -> Option<(usize, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    let rest = line[digits..].strip_prefix(". ")?;
    let num = line[..digits].parse::<usize>().ok()?;
    Some((num, rest))
}
