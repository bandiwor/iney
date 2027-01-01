//! Multi-tabstop LSP snippet parser, callable-parameter snippet synthesizer, and live
//! [`SnippetSession`] tracker for `Tab` / `Shift+Tab` placeholder navigation.

use std::fmt::Write;
use std::ops::Range;

use iney_text::ByteEdit;

/// Expanded snippet ready for insertion alongside its sorted relative tabstop byte ranges
/// (`$1`, `$2`, ..., final exit `$0`).
#[derive(Debug, Clone)]
pub(super) struct ParsedSnippet {
    pub(super) text: String,
    /// Ordered relative byte ranges (`[stop_1, stop_2, ..., exit_$0]`).
    pub(super) stops: Vec<Range<usize>>,
}

/// One active snippet session in document UTF-8 byte coordinates.
#[derive(Debug, Clone)]
pub(super) struct SnippetSession {
    /// Absolute byte ranges in traversal order (`[stop_1, ..., stop_k, exit_$0]`).
    pub(super) stops: Vec<Range<usize>>,
    /// Index of the currently active placeholder stop in `stops`.
    pub(super) active_idx: usize,
    /// Bounding span of the entire inserted snippet so leaving it cancels cleanly.
    pub(super) bounds: Range<usize>,
}

impl SnippetSession {
    /// Creates a live session anchored at `base_offset` from `parsed`.
    /// Returns `None` if there are fewer than 2 stops (i.e. no placeholder before `$0`).
    pub(super) fn from_parsed(parsed: &ParsedSnippet, base_offset: usize) -> Option<Self> {
        if parsed.stops.len() < 2 {
            return None;
        }
        let stops: Vec<Range<usize>> = parsed
            .stops
            .iter()
            .map(|r| (base_offset + r.start)..(base_offset + r.end))
            .collect();
        Some(Self {
            stops,
            active_idx: 0,
            bounds: base_offset..(base_offset + parsed.text.len()),
        })
    }

    pub(super) fn active_range(&self) -> Range<usize> {
        self.stops
            .get(self.active_idx)
            .cloned()
            .unwrap_or(self.bounds.end..self.bounds.end)
    }

    /// Returns the remaining non-exit placeholder ranges for underlay highlight rendering.
    pub(super) fn highlight_ranges(&self) -> &[Range<usize>] {
        let len = self.stops.len();
        if len <= 1 {
            &[]
        } else {
            &self.stops[..len - 1]
        }
    }

    /// Adjusts all stop ranges and overall bounds after sequential document [`ByteEdit`]s.
    /// Returns `false` if the edit invalidated the session.
    pub(super) fn apply_byte_edits(&mut self, edits: &[ByteEdit], doc_len: usize) -> bool {
        for &ed in edits {
            let delta = (ed.new_len as isize) - (ed.old_len as isize);
            let edit_end = ed.start + ed.old_len;
            let active = self.active_idx;

            for (idx, stop) in self.stops.iter_mut().enumerate() {
                if edit_end <= stop.start {
                    if idx == active && ed.start == stop.start && ed.old_len == 0 {
                        stop.end = (stop.end + ed.new_len).min(doc_len);
                    } else {
                        stop.start = ((stop.start as isize + delta).max(0) as usize).min(doc_len);
                        stop.end = ((stop.end as isize + delta).max(0) as usize).min(doc_len);
                    }
                } else if ed.start >= stop.end {
                    if idx == active && ed.start == stop.end && ed.old_len == 0 {
                        stop.end = (stop.end + ed.new_len).min(doc_len);
                    }
                } else {
                    let new_s = if ed.start < stop.start {
                        ed.start
                    } else {
                        stop.start
                    };
                    let new_e = if edit_end <= stop.end {
                        ((stop.end as isize + delta).max(new_s as isize) as usize).min(doc_len)
                    } else {
                        (ed.start + ed.new_len).min(doc_len)
                    };
                    stop.start = new_s.min(doc_len);
                    stop.end = new_e.max(stop.start).min(doc_len);
                }
            }

            // Adjust overall bounds inclusively so edits inside the snippet grow/shrink bounds.
            if edit_end < self.bounds.start {
                self.bounds.start =
                    ((self.bounds.start as isize + delta).max(0) as usize).min(doc_len);
                self.bounds.end = ((self.bounds.end as isize + delta).max(0) as usize).min(doc_len);
            } else if ed.start <= self.bounds.end {
                if ed.start < self.bounds.start {
                    self.bounds.start = ed.start.min(doc_len);
                }
                self.bounds.end = ((self.bounds.end as isize + delta)
                    .max(self.bounds.start as isize) as usize)
                    .min(doc_len);
            }
        }
        self.bounds.start <= self.bounds.end && self.stops.len() >= 2
    }

    /// Moves to the next (`forward == true`) or previous (`forward == false`) tabstop.
    /// Returns `(target_range, finished_at_exit)` where `finished_at_exit == true` means we jumped
    /// to `$0` and this session should be popped.
    pub(super) fn step(&mut self, forward: bool) -> (Range<usize>, bool) {
        let last = self.stops.len().saturating_sub(1);
        if forward {
            if self.active_idx + 1 >= last {
                self.active_idx = last;
                return (self.stops[last].clone(), true);
            }
            self.active_idx += 1;
            (self.stops[self.active_idx].clone(), false)
        } else {
            self.active_idx = self.active_idx.saturating_sub(1);
            (self.stops[self.active_idx].clone(), false)
        }
    }
}

/// Parses an LSP TextMate-style snippet (`$0`, `$1`, `${1:placeholder}`, `${1|a,b|}`, nested
/// placeholders, escaped `\$`/`\}`/`\\`) and indents multiline continuations with `base_indent`.
pub(super) fn parse_lsp_snippet(raw: &str, base_indent: &str, tab_spaces: usize) -> ParsedSnippet {
    let mut out = String::with_capacity(raw.len());
    let mut raw_stops: Vec<(usize, usize, usize)> = Vec::new(); // (tabstop_num, start, end)
    let mut i = 0_usize;
    parse_segment(
        raw,
        &mut i,
        false,
        base_indent,
        tab_spaces,
        &mut out,
        &mut raw_stops,
    );

    // Deduplicate/keep first occurrence of each non-zero tabstop in ascending tabstop order,
    // followed by `$0` (or synthetic end-of-snippet exit stop).
    let mut non_zero: Vec<(usize, Range<usize>)> = Vec::new();
    let mut zero_stop: Option<Range<usize>> = None;
    for (num, s, e) in raw_stops {
        if num == 0 {
            if zero_stop.is_none() {
                zero_stop = Some(s..e);
            }
        } else if !non_zero.iter().any(|(n, _)| *n == num) {
            non_zero.push((num, s..e));
        }
    }
    non_zero.sort_by_key(|(n, _)| *n);

    let mut stops: Vec<Range<usize>> = non_zero.into_iter().map(|(_, r)| r).collect();
    let exit_stop = zero_stop.unwrap_or(out.len()..out.len());
    stops.push(exit_stop);

    ParsedSnippet { text: out, stops }
}

fn parse_segment(
    raw: &str,
    i: &mut usize,
    stop_at_brace: bool,
    base_indent: &str,
    tab_spaces: usize,
    out: &mut String,
    stops: &mut Vec<(usize, usize, usize)>,
) {
    let bytes = raw.as_bytes();
    while *i < bytes.len() {
        let b = bytes[*i];
        if stop_at_brace && b == b'}' {
            *i += 1;
            return;
        }
        if b == b'\\'
            && *i + 1 < bytes.len()
            && matches!(bytes[*i + 1], b'$' | b'}' | b'\\' | b',' | b'|')
        {
            out.push(char::from(bytes[*i + 1]));
            *i += 2;
            continue;
        }
        if b == b'$' {
            if *i + 1 < bytes.len() && bytes[*i + 1].is_ascii_digit() {
                // Simple `$N` tabstop.
                let mut j = *i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if let Ok(num) = raw[*i + 1..j].parse::<usize>() {
                    let pos = out.len();
                    stops.push((num, pos, pos));
                    *i = j;
                    continue;
                }
            } else if *i + 1 < bytes.len() && bytes[*i + 1] == b'{' {
                let save = *i;
                *i += 2;
                let num_start = *i;
                while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                    *i += 1;
                }
                if *i > num_start
                    && let Ok(num) = raw[num_start..*i].parse::<usize>()
                {
                    if *i < bytes.len() && bytes[*i] == b'}' {
                        *i += 1;
                        let pos = out.len();
                        stops.push((num, pos, pos));
                        continue;
                    } else if *i < bytes.len() && bytes[*i] == b':' {
                        *i += 1;
                        let start_pos = out.len();
                        parse_segment(raw, i, true, base_indent, tab_spaces, out, stops);
                        let end_pos = out.len();
                        stops.push((num, start_pos, end_pos));
                        continue;
                    } else if *i < bytes.len() && bytes[*i] == b'|' {
                        // Choice placeholder `${1|opt1,opt2|}` -> insert first choice.
                        *i += 1;
                        let choice_start = *i;
                        let mut first_end = None;
                        while *i < bytes.len() {
                            if bytes[*i] == b',' && first_end.is_none() {
                                first_end = Some(*i);
                            } else if bytes[*i] == b'|'
                                && *i + 1 < bytes.len()
                                && bytes[*i + 1] == b'}'
                            {
                                let end = first_end.unwrap_or(*i);
                                let start_pos = out.len();
                                out.push_str(&raw[choice_start..end]);
                                let end_pos = out.len();
                                stops.push((num, start_pos, end_pos));
                                *i += 2;
                                break;
                            }
                            *i += 1;
                        }
                        continue;
                    }
                }
                // Variable `${VAR}` or `${VAR:default}` -> use default or empty.
                let mut var_i = num_start;
                while var_i < bytes.len()
                    && (bytes[var_i].is_ascii_alphanumeric() || bytes[var_i] == b'_')
                {
                    var_i += 1;
                }
                if var_i > num_start && var_i < bytes.len() {
                    if bytes[var_i] == b'}' {
                        *i = var_i + 1;
                        continue;
                    } else if bytes[var_i] == b':' {
                        *i = var_i + 1;
                        parse_segment(raw, i, true, base_indent, tab_spaces, out, stops);
                        continue;
                    }
                }
                // Malformed `${...}`: emit literal `$`.
                *i = save + 1;
                out.push('$');
                continue;
            }
        }
        if b == b'\n' {
            out.push('\n');
            out.push_str(base_indent);
            *i += 1;
            continue;
        }
        if b == b'\t' {
            for _ in 0..tab_spaces.clamp(1, 8) {
                out.push(' ');
            }
            *i += 1;
            continue;
        }
        let ch = raw[*i..].chars().next().unwrap_or(' ');
        out.push(ch);
        *i += ch.len_utf8();
    }
}

/// Synthesizes an LSP snippet like `foo(${1:a}, ${2:b})$0` from a callable's name and signature
/// `detail` when the LSP server returned plain text without snippet placeholders.
pub(super) fn synthesize_callable_snippet(name: &str, detail: Option<&str>) -> Option<String> {
    let sig = detail?;
    let inner = extract_param_list_str(sig)?;
    let args = extract_call_arg_placeholders(inner);
    if args.is_empty() {
        return None;
    }
    let mut snippet = String::with_capacity(name.len() + args.len() * 12 + 6);
    snippet.push_str(name);
    snippet.push('(');
    for (idx, arg) in args.iter().enumerate() {
        if idx > 0 {
            snippet.push_str(", ");
        }
        let clean = arg.replace(['$', '}'], "");
        let _ = write!(snippet, "${{{}:{clean}}}", idx + 1);
    }
    snippet.push_str(")$0");
    Some(snippet)
}

pub(super) fn extract_param_list_str(sig: &str) -> Option<&str> {
    let mut angle_depth = 0_usize;
    let mut open_idx = None;
    for (idx, ch) in sig.char_indices() {
        match ch {
            '<' => angle_depth += 1,
            '>' => angle_depth = angle_depth.saturating_sub(1),
            '(' if angle_depth == 0 => {
                open_idx = Some(idx);
                break;
            }
            _ => {}
        }
    }
    let start = open_idx? + 1;
    let mut depth = 1_usize;
    for (rel, ch) in sig[start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&sig[start..start + rel]);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn extract_call_arg_placeholders(inner: &str) -> Vec<String> {
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed == "void" {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut seg_start = 0_usize;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(trimmed[seg_start..idx].trim());
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = trimmed[seg_start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let first = parts[0];
    let is_receiver = first == "self"
        || first == "mut self"
        || first == "&self"
        || first == "&mut self"
        || first == "cls"
        || first.starts_with("self:")
        || (first.starts_with('&') && first.ends_with(" self"));
    let remaining = if is_receiver { &parts[1..] } else { &parts[..] };

    remaining
        .iter()
        .enumerate()
        .filter_map(|(i, raw)| {
            let p = raw.trim();
            if p.is_empty() || p == "void" {
                return None;
            }
            // Strip default value (`x: int = 0` -> `x: int`).
            let no_default = p.split('=').next().unwrap_or(p).trim();
            // Rust / Python / TS `name: Type` -> extract clean identifier `name`.
            if let Some((lhs, _)) = no_default.split_once(':') {
                let lhs = lhs.trim().trim_start_matches("mut ").trim();
                if !lhs.is_empty()
                    && lhs
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '*')
                {
                    return Some(lhs.to_owned());
                }
            }
            // C / C++ `const char *path` -> extract trailing identifier if present.
            if let Some(last_tok) = no_default.split_whitespace().last() {
                let clean = last_tok.trim_start_matches(['*', '&']).trim();
                if !clean.is_empty()
                    && clean != "..."
                    && clean != "…"
                    && clean.chars().all(|c| c.is_alphanumeric() || c == '_')
                    && no_default.contains(' ')
                {
                    return Some(clean.to_owned());
                }
            }
            if p == "..." || p == "…" || p == ".." {
                return Some(format!("arg{}", i + 1));
            }
            Some(no_default.to_owned())
        })
        .collect()
}
