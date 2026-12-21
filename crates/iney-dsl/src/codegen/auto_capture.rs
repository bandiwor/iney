//! Compile-time automatic closure capture cloning for `.iney` templates & components.
//!
//! Eliminates repetitive `let ws_a = ws.clone(); let ws_b = ws.clone();` boilerplate in `.iney`
//! files while keeping **zero runtime overhead**:
//! - Only analyzes bindings declared in the `.iney` file (`let x = ...`) or component parameters
//!   (`component Foo(ws: Workspace, ...)`), preserving 100% compatibility with outer Rust locals.
//! - Only marks a binding as shared if it is referenced across **>= 2 closures** (or a closure
//!   plus a non-closure expression), so single-use non-`Clone` props (`impl Fn() -> ...`) move
//!   directly without requiring `Clone`.
//! - Emits `#[allow(clippy::clone_on_copy)] let x = ::core::clone::Clone::clone(&x);` inside each
//!   capturing closure block — compiling to a zero-cost copy for `Copy` handles (`Signal<T>`,
//!   `Theme`) and a single mount-time `Rc::clone` for shared controllers (`Workspace`, `AppContext`).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::ast::{ArgExpr, ElementNode, PropKind, Stmt, Value};
use crate::parser::{is_valid_ident, split_top_level};

/// Extracts cloneable parameter identifier names from a raw `.iney` component parameter list
/// (skipping non-`Clone` `impl Fn` / `View` / `Vec<View>` parameters).
pub(crate) fn extract_component_param_idents(params_str: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_chunk in split_top_level(params_str, ',') {
        let mut s = raw_chunk.trim();
        // Strip leading `#[prop(...)]` attributes.
        while s.starts_with("#[") {
            let Some(end) = find_matching_bracket(s, 1) else {
                break;
            };
            s = s[end + 1..].trim_start();
        }
        let Some((lhs, rhs)) = s.split_once(':') else {
            continue;
        };
        let name = lhs.trim().strip_prefix("mut ").unwrap_or(lhs.trim()).trim();
        let ty = rhs.trim();
        if !is_valid_ident(name) || name == "_" {
            continue;
        }
        if ty.contains("impl Fn")
            || ty.contains("dyn Fn")
            || ty.contains("FnOnce")
            || ty.contains("FnMut")
            || ty == "View"
            || ty.ends_with("::View")
            || ty.contains("Vec<View>")
            || ty.contains("Option<View>")
        {
            continue;
        }
        out.push(name.to_owned());
    }
    out
}

/// Computes the set of scoped bindings in `items` (+ `param_names`) that need automatic
/// per-closure cloning because they are captured by multiple closures (or a closure and an
/// outside expression).
pub(super) fn collect_shared_bindings(items: &[Stmt], param_names: &[String]) -> HashSet<String> {
    let mut candidates: HashSet<String> = param_names.iter().cloned().collect();
    collect_declared_bindings(items, &mut candidates);
    if candidates.is_empty() {
        return HashSet::new();
    }

    let mut closure_uses: HashMap<String, usize> = HashMap::new();
    let mut other_uses: HashMap<String, usize> = HashMap::new();
    count_stmt_uses(items, &candidates, &mut closure_uses, &mut other_uses);

    candidates
        .into_iter()
        .filter(|name| {
            let c = closure_uses.get(name).copied().unwrap_or(0);
            let o = other_uses.get(name).copied().unwrap_or(0);
            c >= 2 || (c >= 1 && o >= 1)
        })
        .collect()
}

/// Wraps a generated closure expression with per-closure `Clone::clone` bindings for any
/// identifiers in `shared` referenced freely inside `body_expr`.
pub(super) fn wrap_with_captures(
    closure_code: &str,
    body_expr: &str,
    shadowed: &[&str],
    shared: &HashSet<String>,
) -> String {
    if shared.is_empty() {
        return closure_code.to_owned();
    }
    let free = collect_free_idents(body_expr, shadowed);
    let mut needed: Vec<&str> = free
        .iter()
        .filter(|id| shared.contains(id.as_str()))
        .map(String::as_str)
        .collect();
    if needed.is_empty() {
        return closure_code.to_owned();
    }
    needed.sort_unstable();
    let mut out = String::from("{ ");
    for name in needed {
        let _ = write!(
            out,
            "#[allow(clippy::clone_on_copy)] let {name} = ::core::clone::Clone::clone(&{name}); "
        );
    }
    out.push_str(closure_code);
    out.push_str(" }");
    out
}

fn find_matching_bracket(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0_usize;
    for (idx, &b) in bytes.iter().enumerate().skip(open_idx) {
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn extract_let_ident(code: &str) -> Option<(String, &str)> {
    let rest = code.trim().strip_prefix("let")?.trim_start();
    if rest.starts_with("mut ") {
        return None;
    }
    let eq_pos = find_top_level_eq(rest)?;
    let pat_and_ty = rest[..eq_pos].trim();
    let rhs = rest[eq_pos + 1..].trim();
    let pat = pat_and_ty
        .split_once(':')
        .map_or(pat_and_ty, |(p, _)| p)
        .trim();
    if is_valid_ident(pat) && pat != "_" {
        Some((pat.to_owned(), rhs))
    } else {
        None
    }
}

fn find_top_level_eq(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0_usize;
    let mut i = 0_usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' | b'>' => depth = depth.saturating_sub(1),
            b'=' if depth == 0
                && bytes.get(i + 1) != Some(&b'=')
                && bytes.get(i + 1) != Some(&b'>') =>
            {
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn collect_declared_bindings(stmts: &[Stmt], out: &mut HashSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { code, .. } => {
                if let Some((ident, _)) = extract_let_ident(code) {
                    out.insert(ident);
                }
            }
            Stmt::For { pat, children, .. } => {
                let p = pat.trim();
                if is_valid_ident(p) && p != "_" {
                    out.insert(p.to_owned());
                }
                collect_declared_bindings(children, out);
            }
            Stmt::Element(elem) => collect_declared_bindings(&elem.children, out),
            Stmt::When { children, .. } | Stmt::Slot { children, .. } => {
                collect_declared_bindings(children, out);
            }
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                collect_declared_bindings(then_branch, out);
                collect_declared_bindings(else_branch, out);
            }
            Stmt::ViewExpr { .. } | Stmt::ChildrenExpr { .. } => {}
        }
    }
}

fn record_uses(
    expr: &str,
    shadowed: &[&str],
    candidates: &HashSet<String>,
    counts: &mut HashMap<String, usize>,
) {
    for ident in collect_free_idents(expr, shadowed) {
        if candidates.contains(&ident) {
            *counts.entry(ident).or_insert(0) += 1;
        }
    }
}

fn record_value_uses(
    val: &Value,
    candidates: &HashSet<String>,
    counts: &mut HashMap<String, usize>,
) {
    match val {
        Value::Ident(id) => {
            if candidates.contains(id) {
                *counts.entry(id.clone()).or_insert(0) += 1;
            }
        }
        Value::RustExpr(expr) => record_uses(expr, &[], candidates, counts),
        Value::Tuple(items) => {
            for item in items {
                record_value_uses(item, candidates, counts);
            }
        }
        Value::StringLit(_)
        | Value::Px(_)
        | Value::Percent(_)
        | Value::Int(_)
        | Value::Number(_)
        | Value::HexColor(_)
        | Value::Bool(_) => {}
    }
}

fn count_stmt_uses(
    stmts: &[Stmt],
    candidates: &HashSet<String>,
    closure_uses: &mut HashMap<String, usize>,
    other_uses: &mut HashMap<String, usize>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { code, .. } => {
                if let Some((_, rhs)) = extract_let_ident(code) {
                    record_uses(rhs, &[], candidates, other_uses);
                } else {
                    record_uses(code, &[], candidates, other_uses);
                }
            }
            Stmt::Element(elem) => count_element_uses(elem, candidates, closure_uses, other_uses),
            Stmt::When { cond, children, .. } => {
                record_uses(cond, &[], candidates, closure_uses);
                count_stmt_uses(children, candidates, closure_uses, other_uses);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                record_uses(cond, &[], candidates, other_uses);
                count_stmt_uses(then_branch, candidates, closure_uses, other_uses);
                count_stmt_uses(else_branch, candidates, closure_uses, other_uses);
            }
            Stmt::For { iter, children, .. } => {
                record_uses(iter, &[], candidates, other_uses);
                count_stmt_uses(children, candidates, closure_uses, other_uses);
            }
            Stmt::Slot { children, .. } => {
                count_stmt_uses(children, candidates, closure_uses, other_uses);
            }
            Stmt::ViewExpr { code, .. } | Stmt::ChildrenExpr { code, .. } => {
                record_uses(code, &[], candidates, other_uses);
            }
        }
    }
}

fn count_element_uses(
    elem: &ElementNode,
    candidates: &HashSet<String>,
    closure_uses: &mut HashMap<String, usize>,
    other_uses: &mut HashMap<String, usize>,
) {
    for arg in &elem.pos_args {
        match arg {
            ArgExpr::Static(val) => record_value_uses(val, candidates, other_uses),
            ArgExpr::Reactive(expr) => record_uses(expr, &[], candidates, closure_uses),
        }
    }
    for prop in &elem.props {
        match &prop.kind {
            PropKind::Static(val) => record_value_uses(val, candidates, other_uses),
            PropKind::Reactive(expr) => record_uses(expr, &[], candidates, closure_uses),
            PropKind::EventShort { params, body } => {
                let sh: Vec<&str> = params.iter().map(String::as_str).collect();
                record_uses(body, &sh, candidates, closure_uses);
            }
        }
    }
    count_stmt_uses(&elem.children, candidates, closure_uses, other_uses);
}

const RUST_KEYWORDS: &[&str] = &[
    "Err", "None", "Ok", "Self", "Some", "as", "async", "await", "break", "const", "continue",
    "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let",
    "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct",
    "super", "trait", "true", "type", "unsafe", "use", "where", "while",
];

/// Lexically extracts free variable identifiers referenced in a Rust expression `expr`,
/// skipping comments, strings, char literals, field names (`.field`), path segments (`::item`),
/// and locally shadowed bindings (`shadowed`, `let x =`, inner closure `|x|`).
pub(super) fn collect_free_idents(expr: &str, shadowed: &[&str]) -> HashSet<String> {
    let bytes = expr.as_bytes();
    let mut local_shadow: HashSet<String> = shadowed.iter().map(|s| (*s).to_owned()).collect();
    let mut out = HashSet::new();
    let mut i = 0_usize;
    let mut prev_sig: Option<u8> = None;
    let mut prev_was_double_colon = false;
    let mut expect_let_ident = false;
    let mut last_ident_was_format_macro = false;

    while i < bytes.len() {
        let b = bytes[i];
        // Skip whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1_usize;
            while i + 1 < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Raw string literal `r"..."` or `r#"..."#`
        if b == b'r'
            && let Some(end) = skip_raw_string(bytes, i)
        {
            i = end;
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            last_ident_was_format_macro = false;
            continue;
        }
        // Double-quoted string literal `"..."` (also scan `{ident}` when inside `format!(...)`)
        if b == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    break;
                }
                i += 1;
            }
            if last_ident_was_format_macro && start <= i && i <= bytes.len() {
                scan_format_placeholders(&expr[start..i], &local_shadow, &mut out);
            }
            if i < bytes.len() {
                i += 1;
            }
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            last_ident_was_format_macro = false;
            continue;
        }
        // Character literal `'x'` / `'\n'` / `'\x1b'` / `'\u{...}'` (don't confuse with `'a` lifetime)
        if b == b'\''
            && let Some(end) = skip_char_literal(bytes, i)
        {
            i = end;
            prev_sig = Some(b'\'');
            prev_was_double_colon = false;
            continue;
        }
        // `::` path separator
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            prev_sig = Some(b':');
            prev_was_double_colon = true;
            i += 2;
            continue;
        }
        // Inner closure parameter list `|a, b|` (single `|`, not `||`)
        if b == b'|'
            && bytes.get(i + 1) != Some(&b'|')
            && prev_sig != Some(b'|')
            && matches!(
                prev_sig,
                None | Some(b'(' | b',' | b'=' | b'{' | b';' | b' ' | b'&')
            )
            && let Some((end, params)) = try_parse_closure_params(expr, i)
        {
            for p in params {
                local_shadow.insert(p);
            }
            i = end;
            prev_sig = Some(b'|');
            prev_was_double_colon = false;
            continue;
        }
        // Identifier
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &expr[start..i];
            let is_macro = bytes.get(i) == Some(&b'!');
            if is_macro {
                last_ident_was_format_macro =
                    matches!(word, "format" | "format_args" | "write" | "writeln");
                prev_sig = Some(b'!');
                prev_was_double_colon = false;
                i += 1;
                continue;
            }
            if word == "let" {
                expect_let_ident = true;
                prev_sig = Some(b'w');
                prev_was_double_colon = false;
                continue;
            }
            if expect_let_ident {
                if word == "mut" || word == "ref" {
                    continue;
                }
                expect_let_ident = false;
                if word != "_" {
                    local_shadow.insert(word.to_owned());
                }
                prev_sig = Some(b'w');
                prev_was_double_colon = false;
                continue;
            }

            let is_field = prev_sig == Some(b'.');
            let is_path_tail = prev_was_double_colon;
            let is_path_head = bytes.get(i) == Some(&b':') && bytes.get(i + 1) == Some(&b':');
            let is_struct_field = {
                let mut k = i;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                bytes.get(k) == Some(&b':') && bytes.get(k + 1) != Some(&b':')
            };

            if !is_field
                && !is_path_tail
                && !is_path_head
                && !is_struct_field
                && word != "_"
                && RUST_KEYWORDS.binary_search(&word).is_err()
                && !local_shadow.contains(word)
            {
                out.insert(word.to_owned());
            }

            prev_sig = Some(b'w');
            prev_was_double_colon = false;
            continue;
        }
        // Reset `expect_let_ident` if `let` was followed by pattern punctuation like `let (a, b)`
        if expect_let_ident && !matches!(b, b'&' | b'*') {
            expect_let_ident = false;
        }
        if b != b'(' {
            last_ident_was_format_macro = false;
        }
        prev_sig = Some(b);
        prev_was_double_colon = false;
        i += 1;
    }

    out
}

fn scan_format_placeholders(fmt_lit: &str, shadowed: &HashSet<String>, out: &mut HashSet<String>) {
    let bytes = fmt_lit.as_bytes();
    let mut i = 0_usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if bytes.get(i + 1) == Some(&b'{') {
                i += 2;
                continue;
            }
            i += 1;
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &fmt_lit[start..i];
            if !name.is_empty()
                && is_valid_ident(name)
                && matches!(bytes.get(i), Some(b'}' | b':'))
                && !shadowed.contains(name)
            {
                out.insert(name.to_owned());
            }
        }
        i += 1;
    }
}

fn skip_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut hashes = 0_usize;
    while i < bytes.len() && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut ok = true;
            for h in 0..hashes {
                if bytes.get(i + 1 + h) != Some(&b'#') {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(bytes.len())
}

fn skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let b1 = *bytes.get(start + 1)?;
    if b1 == b'\\' {
        let mut i = start + 2;
        while i < bytes.len() && i < start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        None
    } else if bytes.get(start + 2) == Some(&b'\'') {
        Some(start + 3)
    } else {
        None
    }
}

fn try_parse_closure_params(expr: &str, open_pipe: usize) -> Option<(usize, Vec<String>)> {
    let bytes = expr.as_bytes();
    let mut i = open_pipe + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'|' {
            let inner = &expr[open_pipe + 1..i];
            let mut params = Vec::new();
            for part in split_top_level(inner, ',') {
                let p = part
                    .split_once(':')
                    .map_or(part, |(lhs, _)| lhs)
                    .trim()
                    .trim_start_matches('&')
                    .trim_start_matches("mut ")
                    .trim();
                if is_valid_ident(p) && p != "_" {
                    params.push(p.to_owned());
                } else if !p.is_empty() && p != "_" {
                    return None;
                }
            }
            return Some((i + 1, params));
        }
        if matches!(b, b';' | b'{' | b'}' | b'\n') {
            return None;
        }
        i += 1;
    }
    None
}
