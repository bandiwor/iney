//! Zero-dependency Markdown parser lowering `CommonMark` + Telegram-style `||spoilers||`
//! into structured [`MdBlock`] items and styled [`RichText`] paragraphs.

use std::fmt;
use std::num::NonZeroU32;

use crate::rich::{RichSpan, RichText};

/// Default allowlist of URL schemes permitted in clickable Markdown links.
pub const DEFAULT_ALLOWED_URL_SCHEMES: &[&str] = &["https", "http", "mailto"];

/// Defensive resource and URL-scheme policy for [`parse_markdown_with_limits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownLimits {
    /// Maximum source length in bytes parsed before safely truncating at a UTF-8 boundary.
    pub max_input_bytes: usize,
    /// Maximum nested blockquote recursion depth before degrading inner quotes to plain text.
    pub max_nesting_depth: usize,
    /// Maximum total [`MdBlock`] nodes emitted across the entire document.
    pub max_blocks: usize,
    /// Maximum inline spans emitted per block before degrading remaining text to plain text.
    pub max_spans_per_block: usize,
    /// Allowlisted URL schemes for Markdown `[label](url)` links (case-insensitive).
    pub allowed_url_schemes: Vec<String>,
}

impl Default for MarkdownLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 512 * 1024,
            max_nesting_depth: 16,
            max_blocks: 4_096,
            max_spans_per_block: 2_048,
            allowed_url_schemes: DEFAULT_ALLOWED_URL_SCHEMES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }
}

impl MarkdownLimits {
    /// Replaces the allowed URL scheme allowlist (case-insensitive, e.g. `["https", "iney"]`).
    pub fn with_allowed_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_url_schemes = schemes.into_iter().map(Into::into).collect();
        self
    }

    /// Returns `true` when `url` is safe to activate under this policy's scheme allowlist.
    pub fn is_url_allowed(&self, url: &str) -> bool {
        let trimmed = url.trim();
        if trimmed.is_empty()
            || trimmed
                .bytes()
                .any(|b| b <= 0x1F || b == 0x7F || b == b' ' || b == b'\t')
        {
            return false;
        }
        let Some((scheme, _)) = split_url_scheme(trimmed) else {
            // Allow fragment-only anchors (`#section`) and same-app relative paths (`/docs`),
            // while rejecting scheme-relative URLs (`//evil.example`) or ambiguous colons.
            return trimmed.starts_with('#')
                || (trimmed.starts_with('/') && !trimmed.starts_with("//"));
        };
        self.allowed_url_schemes
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(scheme))
    }
}

/// Checks whether a Markdown link URL is permitted under [`DEFAULT_ALLOWED_URL_SCHEMES`]
/// (`https`, `http`, `mailto`, fragment `#...`, or single-slash relative path `/...`).
pub fn is_safe_markdown_url(url: &str) -> bool {
    MarkdownLimits::default().is_url_allowed(url)
}

fn split_url_scheme(url: &str) -> Option<(&str, &str)> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let first = scheme.as_bytes().first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !scheme
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    Some((scheme, &url[colon + 1..]))
}

/// Compact 0-based-capable ordered list marker (`0..=u32::MAX - 1`) with a built-in niche so
/// `Option<ListNumber>` is 4 bytes (shrinking [`MdBlock`] from 80 B to 64 B / 1 cache line).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ListNumber(NonZeroU32);

impl ListNumber {
    /// Wraps an ordered list marker (`0..=u32::MAX - 1`), storing `n + 1` to reserve `0` as niche.
    #[inline]
    pub const fn new(n: u32) -> Option<Self> {
        match n.checked_add(1) {
            Some(v) => match NonZeroU32::new(v) {
                Some(nz) => Some(Self(nz)),
                None => None,
            },
            None => None,
        }
    }

    /// Returns the original ordered list number (including `0`).
    #[inline]
    pub const fn get(self) -> u32 {
        self.0.get() - 1
    }
}

impl fmt::Display for ListNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.get())
    }
}

impl PartialEq<u32> for ListNumber {
    #[inline]
    fn eq(&self, other: &u32) -> bool {
        self.get() == *other
    }
}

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
        ordered: Option<ListNumber>,
        content: RichText,
    },
    HorizontalRule,
}

const _: () = {
    assert!(size_of::<Option<ListNumber>>() == 4);
    assert!(size_of::<MdBlock>() == 64);
};

/// Parses Markdown source into a sequence of structured [`MdBlock`] nodes using default safety
/// budgets ([`MarkdownLimits::default`]).
///
/// Supports:
/// - Headings (`#`, `##`, `###`)
/// - Paragraphs with soft-wrap joining
/// - Fenced code blocks (` ```lang ... ``` `)
/// - Blockquotes (`> ...`)
/// - Unordered (`- `, `* `) and ordered (`1. `) lists
/// - Horizontal rules (`---`, `***`)
/// - Inline `**bold**`, `*italic*`, `~~strike~~`, `` `code` ``, `||spoiler||`,
///   `[links](url)` (filtered by allowed URL schemes), and bare `https://...` URLs.
pub fn parse_markdown(input: &str) -> Vec<MdBlock> {
    parse_markdown_with_limits(input, &MarkdownLimits::default())
}

/// Parses Markdown source into structured [`MdBlock`] nodes while enforcing caller-supplied
/// size, nesting-depth, block-count, and URL-scheme budgets.
pub fn parse_markdown_with_limits(input: &str, limits: &MarkdownLimits) -> Vec<MdBlock> {
    let bounded = truncate_utf8_boundary(input, limits.max_input_bytes);
    let mut emitted_blocks = 0_usize;
    parse_markdown_inner(bounded, limits, 0, &mut emitted_blocks)
}

fn truncate_utf8_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn parse_markdown_inner(
    input: &str,
    limits: &MarkdownLimits,
    depth: usize,
    emitted_blocks: &mut usize,
) -> Vec<MdBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0_usize;

    while i < lines.len() && *emitted_blocks < limits.max_blocks {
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
            *emitted_blocks += 1;
            continue;
        }

        // Horizontal rule
        if is_hr(trimmed) {
            blocks.push(MdBlock::HorizontalRule);
            *emitted_blocks += 1;
            i += 1;
            continue;
        }

        // ATX Heading (# .. ###)
        if let Some((level, rest)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                content: parse_inline_markdown_with_limits(rest, limits),
            });
            *emitted_blocks += 1;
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
            let joined = quote_lines.join("\n");
            if depth >= limits.max_nesting_depth {
                // Degrade excessively deep blockquotes safely to plain paragraph text (no recursion!).
                if !joined.trim().is_empty() {
                    blocks.push(MdBlock::Paragraph(RichText::plain(joined)));
                    *emitted_blocks += 1;
                }
            } else {
                *emitted_blocks += 1;
                let inner = parse_markdown_inner(&joined, limits, depth + 1, emitted_blocks);
                blocks.push(MdBlock::Blockquote(inner));
            }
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
                content: parse_inline_markdown_with_limits(rest, limits),
            });
            *emitted_blocks += 1;
            i += 1;
            continue;
        }

        // Ordered list item (1. ...)
        if let Some((num, rest)) = parse_ordered_item(trimmed) {
            blocks.push(MdBlock::ListItem {
                ordered: ListNumber::new(num),
                content: parse_inline_markdown_with_limits(rest, limits),
            });
            *emitted_blocks += 1;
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
            blocks.push(MdBlock::Paragraph(parse_inline_markdown_with_limits(
                &para, limits,
            )));
            *emitted_blocks += 1;
        }
    }

    blocks
}

/// Parses inline Markdown into a [`RichText`] with bold, italic, strikethrough, inline code,
/// `[links](url)` (scheme-validated), bare URLs, and Telegram-style `||spoilers||`.
pub fn parse_inline_markdown(src: &str) -> RichText {
    parse_inline_markdown_with_limits(src, &MarkdownLimits::default())
}

/// Parses inline Markdown while enforcing [`MarkdownLimits`].
pub fn parse_inline_markdown_with_limits(src: &str, limits: &MarkdownLimits) -> RichText {
    let src = truncate_utf8_boundary(src, limits.max_input_bytes);
    let mut out = RichText::new();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;

    while i < len {
        // Once the inline span budget is exhausted, degrade remaining text to plain text.
        if out.spans.len() >= limits.max_spans_per_block {
            out.text.push_str(&src[i..]);
            break;
        }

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
                    if limits.is_url_allowed(url) {
                        out.push_link(label, url);
                    } else {
                        // Disallowed URL scheme (e.g. `javascript:`, `file:`): render label as safe plain text.
                        out.text.push_str(label);
                    }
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
            if url.len() > "http://a".len() && limits.is_url_allowed(url) {
                let mut span = RichSpan::new(0..0);
                span.set_link(Some(url.to_owned()));
                span.set_weight(Some(500));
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
    let mut marker: Option<char> = None;
    let mut count = 0_usize;
    for c in line.chars() {
        if c.is_whitespace() {
            continue;
        }
        if !matches!(c, '-' | '*' | '_') {
            return false;
        }
        match marker {
            None => {
                marker = Some(c);
                count = 1;
            }
            Some(m) if m == c => count += 1,
            Some(_) => return false,
        }
    }
    count >= 3
}

fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

fn parse_ordered_item(line: &str) -> Option<(u32, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    let rest = line[digits..].strip_prefix(". ")?;
    let num = line[..digits].parse::<u32>().ok()?;
    Some((num, rest))
}
