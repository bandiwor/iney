//! Full LSP `textDocument/semanticTokens/full` highlighter for `.iney` files.

use std::collections::{HashMap, HashSet};

use crate::analyzer::{CallArgKind, DocumentAnalysis, LocalBindingKind};
use crate::catalog::{find_flag, find_icon, find_prop, find_tag};
use crate::json::JsonValue;
use crate::lexer::{Token, TokenKind};

/// Ordered LSP semantic token type legend (indices MUST match `TokenType` enum discriminants).
pub const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword",    // 0
    "macro",      // 1
    "function",   // 2
    "class",      // 3
    "property",   // 4
    "enumMember", // 5
    "variable",   // 6
    "parameter",  // 7
    "type",       // 8
    "string",     // 9
    "number",     // 10
    "comment",    // 11
    "operator",   // 12
    "decorator",  // 13
];

/// Ordered LSP semantic token modifier legend (bit positions).
pub const SEMANTIC_TOKEN_MODIFIERS: &[&str] = &[
    "declaration",    // bit 0 (1)
    "definition",     // bit 1 (2)
    "readonly",       // bit 2 (4)
    "static",         // bit 3 (8)
    "defaultLibrary", // bit 4 (16)
    "modification",   // bit 5 (32)
];

const TY_KEYWORD: u32 = 0;
const TY_MACRO: u32 = 1;
const TY_FUNCTION: u32 = 2;
const TY_CLASS: u32 = 3;
const TY_PROPERTY: u32 = 4;
const TY_ENUM_MEMBER: u32 = 5;
const TY_VARIABLE: u32 = 6;
const TY_PARAMETER: u32 = 7;
const TY_TYPE: u32 = 8;
const TY_STRING: u32 = 9;
const TY_NUMBER: u32 = 10;
const TY_COMMENT: u32 = 11;
const TY_OPERATOR: u32 = 12;
const TY_DECORATOR: u32 = 13;

const MOD_DECLARATION: u32 = 1 << 0;
const MOD_DEFINITION: u32 = 1 << 1;
const MOD_READONLY: u32 = 1 << 2;
const MOD_STATIC: u32 = 1 << 3;
const MOD_DEFAULT_LIB: u32 = 1 << 4;

/// Returns the LSP `semanticTokensProvider` capability object.
pub fn semantic_tokens_legend_json() -> JsonValue {
    JsonValue::object([
        (
            "tokenTypes",
            JsonValue::Array(
                SEMANTIC_TOKEN_TYPES
                    .iter()
                    .map(|&s| JsonValue::str(s))
                    .collect(),
            ),
        ),
        (
            "tokenModifiers",
            JsonValue::Array(
                SEMANTIC_TOKEN_MODIFIERS
                    .iter()
                    .map(|&s| JsonValue::str(s))
                    .collect(),
            ),
        ),
    ])
}

/// Computes the LSP delta-encoded `data: Vec<u32>` array for `textDocument/semanticTokens/full`.
pub fn encode_semantic_tokens(src: &str, analysis: &DocumentAnalysis) -> Vec<u32> {
    // Build fast byte-offset role lookup tables from structural analysis.
    let mut exact_roles: HashMap<usize, (u32, u32)> = HashMap::new();
    let mut comp_header_ranges: Vec<(usize, usize)> = Vec::new();

    for comp in &analysis.components {
        exact_roles.insert(
            comp.name_start,
            (TY_CLASS, MOD_DECLARATION | MOD_DEFINITION),
        );
        comp_header_ranges.push((comp.name_end, comp.header_end_offset));
    }

    let mut param_names: HashSet<&str> = HashSet::new();
    let mut signal_names: HashSet<&str> = HashSet::new();
    let mut computed_names: HashSet<&str> = HashSet::new();
    for b in &analysis.bindings {
        match b.kind {
            LocalBindingKind::Param
            | LocalBindingKind::ParamSignal
            | LocalBindingKind::ParamReadSignal
            | LocalBindingKind::ParamCallback => {
                exact_roles.insert(b.name_start, (TY_PARAMETER, MOD_DECLARATION));
                param_names.insert(b.name.as_str());
            }
            LocalBindingKind::State | LocalBindingKind::Signal => {
                exact_roles.insert(b.name_start, (TY_VARIABLE, MOD_DECLARATION));
                signal_names.insert(b.name.as_str());
            }
            LocalBindingKind::Computed | LocalBindingKind::Memo => {
                exact_roles.insert(b.name_start, (TY_FUNCTION, MOD_DECLARATION | MOD_READONLY));
                computed_names.insert(b.name.as_str());
            }
            LocalBindingKind::Let | LocalBindingKind::ForVar => {
                exact_roles.insert(b.name_start, (TY_VARIABLE, MOD_DECLARATION));
            }
        }
    }

    for elem in &analysis.elements {
        if find_tag(&elem.tag).is_some() {
            exact_roles.insert(elem.tag_start, (TY_FUNCTION, MOD_DEFAULT_LIB));
        } else if elem
            .tag
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase)
        {
            exact_roles.insert(elem.tag_start, (TY_CLASS, 0));
        } else {
            exact_roles.insert(elem.tag_start, (TY_FUNCTION, 0));
        }

        let tag_spec = find_tag(&elem.tag);
        let mut pos_idx = 0_usize;
        for arg in &elem.args {
            match arg {
                CallArgKind::NamedProp {
                    name,
                    name_start,
                    val_start,
                    val_end,
                    is_reactive,
                    ..
                } => {
                    exact_roles.insert(*name_start, (TY_PROPERTY, 0));
                    if !*is_reactive
                        && *val_start < *val_end
                        && let Some(ps) = find_prop(tag_spec.map(|t| t.name), name)
                    {
                        let raw_val = src[*val_start..*val_end].trim();
                        if ps.enum_values.iter().any(|&(v, _)| v == raw_val) {
                            exact_roles.insert(*val_start, (TY_ENUM_MEMBER, 0));
                        }
                    }
                }
                CallArgKind::ShortEvent {
                    at_start, params, ..
                } => {
                    exact_roles.insert(*at_start, (TY_MACRO, 0));
                    for (_, ps, _) in params {
                        exact_roles.insert(*ps, (TY_PARAMETER, MOD_DECLARATION));
                    }
                }
                CallArgKind::Positional {
                    start,
                    bare_ident,
                    is_reactive,
                    ..
                } => {
                    if !*is_reactive && let Some(id) = bare_ident {
                        if pos_idx == 0
                            && tag_spec.is_some_and(|t| t.first_arg_is_icon)
                            && find_icon(id).is_some()
                        {
                            exact_roles.insert(*start, (TY_ENUM_MEMBER, MOD_DEFAULT_LIB));
                        } else if find_flag(id).is_some()
                            || tag_spec.is_some_and(|t| t.extra_flags.contains(&id.as_str()))
                        {
                            exact_roles.insert(*start, (TY_ENUM_MEMBER, 0));
                        }
                    }
                    pos_idx += 1;
                }
            }
        }
    }

    let tokens = &analysis.tokens;
    let mut data: Vec<u32> = Vec::with_capacity(tokens.len() * 5);
    let mut prev_line = 0_u32;
    let mut prev_start = 0_u32;

    // Monotonic O(N) streaming UTF-16 position cursor (avoids O(T * line_len) rescans).
    let src_bytes = src.as_bytes();
    let mut cur_byte = 0_usize;
    let mut cur_line = 0_u32;
    let mut cur_utf16 = 0_u32;
    let mut header_cursor = 0_usize;

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.kind == TokenKind::Newline || tok.start >= tok.end {
            continue;
        }
        while header_cursor < comp_header_ranges.len()
            && comp_header_ranges[header_cursor].1 <= tok.start
        {
            header_cursor += 1;
        }
        let in_comp_header = comp_header_ranges
            .get(header_cursor)
            .is_some_and(|&(s, e)| tok.start >= s && tok.end <= e);
        let Some((ty, mods)) = classify_token(
            src,
            tokens,
            idx,
            tok,
            &exact_roles,
            in_comp_header,
            &param_names,
            &signal_names,
            &computed_names,
        ) else {
            continue;
        };

        // LSP semantic tokens must not span newlines: split if needed (e.g. raw strings).
        let text = tok.slice(src);
        let mut chunk_start = tok.start;
        for part in text.split('\n') {
            if !part.is_empty() {
                // Advance streaming cursor from `cur_byte` to `chunk_start` in O(delta).
                if chunk_start > cur_byte && chunk_start <= src_bytes.len() {
                    let gap = &src[cur_byte..chunk_start];
                    if gap.is_ascii() {
                        for &b in gap.as_bytes() {
                            if b == b'\n' {
                                cur_line += 1;
                                cur_utf16 = 0;
                            } else {
                                cur_utf16 += 1;
                            }
                        }
                    } else {
                        for ch in gap.chars() {
                            if ch == '\n' {
                                cur_line += 1;
                                cur_utf16 = 0;
                            } else {
                                cur_utf16 += ch.len_utf16() as u32;
                            }
                        }
                    }
                    cur_byte = chunk_start;
                }
                let utf16_len: u32 = if part.is_ascii() {
                    part.len() as u32
                } else {
                    part.chars().map(|c| c.len_utf16() as u32).sum()
                };
                if utf16_len > 0 {
                    let delta_line = cur_line - prev_line;
                    let delta_start = if delta_line == 0 {
                        cur_utf16 - prev_start
                    } else {
                        cur_utf16
                    };
                    data.push(delta_line);
                    data.push(delta_start);
                    data.push(utf16_len);
                    data.push(ty);
                    data.push(mods);
                    prev_line = cur_line;
                    prev_start = cur_utf16;
                }
            }
            chunk_start += part.len() + 1;
        }
    }

    data
}

#[allow(clippy::too_many_arguments)]
fn classify_token(
    src: &str,
    tokens: &[Token],
    idx: usize,
    tok: &Token,
    exact_roles: &HashMap<usize, (u32, u32)>,
    in_comp_header: bool,
    param_names: &HashSet<&str>,
    signal_names: &HashSet<&str>,
    computed_names: &HashSet<&str>,
) -> Option<(u32, u32)> {
    if let Some(&role) = exact_roles.get(&tok.start) {
        return Some(role);
    }

    match tok.kind {
        TokenKind::Comment => Some((TY_COMMENT, 0)),
        TokenKind::Attr => Some((TY_DECORATOR, 0)),
        TokenKind::String | TokenKind::UnterminatedString | TokenKind::Char => Some((TY_STRING, 0)),
        TokenKind::Number | TokenKind::HexColor => Some((TY_NUMBER, 0)),
        TokenKind::ThemeToken => Some((TY_VARIABLE, MOD_READONLY | MOD_STATIC | MOD_DEFAULT_LIB)),
        TokenKind::AtIdent | TokenKind::AtBare => Some((TY_MACRO, MOD_DEFAULT_LIB)),
        TokenKind::Eq | TokenKind::FatArrow | TokenKind::Arrow | TokenKind::Op => {
            Some((TY_OPERATOR, 0))
        }
        TokenKind::Ident => {
            let text = tok.slice(src);
            // Lifetimes like `'static`
            if text.starts_with('\'') {
                return Some((TY_TYPE, MOD_STATIC));
            }
            // Keywords
            if matches!(
                text,
                "pub"
                    | "component"
                    | "state"
                    | "signal"
                    | "computed"
                    | "memo"
                    | "let"
                    | "when"
                    | "if"
                    | "else"
                    | "for"
                    | "in"
                    | "empty"
                    | "slot"
                    | "match"
                    | "true"
                    | "false"
                    | "mut"
                    | "ref"
                    | "move"
                    | "return"
                    | "as"
                    | "impl"
                    | "dyn"
                    | "where"
                    | "async"
                    | "await"
                    | "crate"
                    | "super"
                    | "self"
            ) {
                return Some((TY_KEYWORD, 0));
            }
            if text == "transparent" {
                return Some((TY_ENUM_MEMBER, MOD_DEFAULT_LIB));
            }
            let prev = prev_non_nl(tokens, idx);
            let next = next_non_nl(tokens, idx);
            // Rust macros like `format!`, `matches!`, `vec!`
            if next.is_some_and(|n| n.kind == TokenKind::Op && n.slice(src) == "!") {
                return Some((TY_MACRO, 0));
            }
            // Inside component parameter header -> highlight Rust types nicely
            if in_comp_header
                && (is_rust_primitive(text)
                    || text.as_bytes().first().is_some_and(u8::is_ascii_uppercase))
            {
                return Some((TY_TYPE, 0));
            }
            // After `::` -> enum variant / associated item
            if prev.is_some_and(|p| p.kind == TokenKind::ColonColon) {
                if text.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
                    return Some((TY_ENUM_MEMBER, 0));
                }
                if next.is_some_and(|n| n.kind == TokenKind::LParen) {
                    return Some((TY_FUNCTION, 0));
                }
                return Some((TY_ENUM_MEMBER, 0));
            }
            // After `.` -> method call or struct field
            if prev.is_some_and(|p| p.kind == TokenKind::Dot) {
                if next.is_some_and(|n| n.kind == TokenKind::LParen) {
                    return Some((TY_FUNCTION, 0));
                }
                return Some((TY_PROPERTY, 0));
            }
            // Before `::` -> type / namespace
            if next.is_some_and(|n| n.kind == TokenKind::ColonColon) {
                return Some((TY_TYPE, 0));
            }
            // Legacy `prop: value`
            if next.is_some_and(|n| n.kind == TokenKind::Colon) && !in_comp_header {
                return Some((TY_PROPERTY, 0));
            }
            // PascalCase types / enum constructors
            if text.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
                if matches!(text, "Some" | "None" | "Ok" | "Err") {
                    return Some((TY_ENUM_MEMBER, MOD_DEFAULT_LIB));
                }
                return Some((TY_TYPE, 0));
            }
            // Primitive types
            if is_rust_primitive(text) {
                return Some((TY_TYPE, MOD_DEFAULT_LIB));
            }
            // Function call `foo(...)`
            if next.is_some_and(|n| n.kind == TokenKind::LParen) {
                if text == "t" {
                    return Some((TY_MACRO, MOD_DEFAULT_LIB));
                }
                return Some((TY_FUNCTION, 0));
            }
            // Known local bindings
            if param_names.contains(text) {
                return Some((TY_PARAMETER, 0));
            }
            if computed_names.contains(text) {
                return Some((TY_FUNCTION, MOD_READONLY));
            }
            if signal_names.contains(text) {
                return Some((TY_VARIABLE, 0));
            }
            Some((TY_VARIABLE, 0))
        }
        _ => None,
    }
}

fn prev_non_nl(tokens: &[Token], idx: usize) -> Option<&Token> {
    let mut k = idx;
    while k > 0 {
        k -= 1;
        if !matches!(tokens[k].kind, TokenKind::Newline | TokenKind::Comment) {
            return Some(&tokens[k]);
        }
    }
    None
}

fn next_non_nl(tokens: &[Token], idx: usize) -> Option<&Token> {
    let mut k = idx + 1;
    while k < tokens.len() {
        if !matches!(tokens[k].kind, TokenKind::Newline | TokenKind::Comment) {
            return Some(&tokens[k]);
        }
        k += 1;
    }
    None
}

fn is_rust_primitive(s: &str) -> bool {
    matches!(
        s,
        "bool"
            | "char"
            | "str"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}
