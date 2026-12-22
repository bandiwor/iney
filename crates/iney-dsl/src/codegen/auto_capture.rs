//! Compile-time automatic closure capture cloning for `.iney` templates & components.
//!
//! Eliminates repetitive `let ws_a = ws.clone(); let ws_b = ws.clone();` boilerplate in `.iney`
//! files while keeping **zero runtime overhead**:
//! - Only analyzes bindings declared in the `.iney` file (`let x = ...`) or component parameters
//!   (`component Foo(ws: Workspace, ...)`), preserving 100% compatibility with outer Rust locals.
//! - Tracks field-path granularity (`s.a` vs `s.b`), so closures accessing disjoint fields of a
//!   non-`Clone` struct rely on Rust 2021+ disjoint field capture without requiring `Clone`.
//! - Emits `#[allow(clippy::clone_on_copy)] let x = ::core::clone::Clone::clone(&x);` inside each
//!   capturing closure block — compiling to a zero-cost copy for `Copy` handles (`Signal<T>`,
//!   `Theme`) and a single mount-time `Rc::clone` for shared controllers (`Workspace`, `AppContext`).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::ast::{ArgExpr, ElementNode, PropKind, Stmt, Value};
use crate::parser::{is_valid_ident, split_top_level};

/// Computed capture-cloning plan for a `.iney` file or component body.
pub(super) struct CapturePlan {
    /// Bindings that must be cloned into each capturing closure (`Clone::clone(&x)`).
    pub(super) shared: HashSet<String>,
    /// `impl Fn(...)` component params referenced across >= 2 closures (auto-wrapped in `Rc::new`).
    pub(super) rc_wrap_params: Vec<String>,
}

/// How a free variable is accessed inside an expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AccessKind {
    /// Whole value is used (`x`, `&x`, `x.method()`, `format!("{x}")`, `x[i]`).
    Whole,
    /// Dotted struct/tuple field projection (`x.a`, `x.inner.b`, `x.0`) — eligible for Rust 2021+
    /// disjoint field capture when non-overlapping across closures.
    Field(String),
}

/// Accumulated access profile of a single candidate binding across a template or component.
#[derive(Debug, Default)]
struct UsageProfile {
    whole_closure: usize,
    whole_other: usize,
    /// `(dotted_field_path, weight)` for each closure use.
    field_closure: Vec<(String, usize)>,
    /// `(dotted_field_path, weight)` for each non-closure use.
    field_other: Vec<(String, usize)>,
}

impl UsageProfile {
    fn needs_clone(&self) -> bool {
        let has_field_closure = !self.field_closure.is_empty();
        let has_field_other = !self.field_other.is_empty();

        // Any whole-value capture that overlaps with any other use (whole or field) requires cloning.
        if self.whole_closure >= 2
            || (self.whole_closure >= 1
                && (self.whole_other >= 1 || has_field_closure || has_field_other))
            || (self.whole_other >= 1 && has_field_closure)
        {
            return true;
        }

        // Check whether any closure field access has weight >= 2 (e.g. inside `@for`/`for` loop)
        // or overlaps with another closure field access or a non-closure field access.
        for (i, (path_a, w_a)) in self.field_closure.iter().enumerate() {
            if *w_a >= 2 {
                return true;
            }
            for (path_b, _) in &self.field_closure[i + 1..] {
                if field_paths_overlap(path_a, path_b) {
                    return true;
                }
            }
            for (path_o, _) in &self.field_other {
                if field_paths_overlap(path_a, path_o) {
                    return true;
                }
            }
        }

        false
    }
}

fn field_paths_overlap(a: &str, b: &str) -> bool {
    a == b
        || (a.len() > b.len() && a.starts_with(b) && a.as_bytes()[b.len()] == b'.')
        || (b.len() > a.len() && b.starts_with(a) && b.as_bytes()[a.len()] == b'.')
}

/// Computes the set of scoped bindings in `items` (+ `param_names` / `fn_params`) that need
/// automatic per-closure cloning, plus any `impl Fn` component params that need `Rc::new(...)`.
pub(super) fn analyze_captures(
    items: &[Stmt],
    param_names: &[String],
    fn_params: &[String],
) -> CapturePlan {
    let mut candidates: HashSet<String> = param_names.iter().cloned().collect();
    let fn_set: HashSet<String> = fn_params.iter().cloned().collect();
    candidates.extend(fn_params.iter().cloned());
    collect_declared_bindings(items, &mut candidates);
    if candidates.is_empty() {
        return CapturePlan {
            shared: HashSet::new(),
            rc_wrap_params: Vec::new(),
        };
    }

    let mut usage: HashMap<String, UsageProfile> = HashMap::new();
    count_stmt_uses(items, &candidates, false, &mut usage);

    let mut shared = HashSet::new();
    let mut rc_wrap_params = Vec::new();
    for name in candidates {
        if usage.get(&name).is_some_and(UsageProfile::needs_clone) {
            if fn_set.contains(&name) {
                rc_wrap_params.push(name.clone());
            }
            shared.insert(name);
        }
    }
    rc_wrap_params.sort_unstable();
    CapturePlan {
        shared,
        rc_wrap_params,
    }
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

pub(super) fn collect_declared_bindings(stmts: &[Stmt], out: &mut HashSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { code, .. } => {
                if let Some((ident, _)) = extract_let_ident(code) {
                    out.insert(ident);
                }
            }
            Stmt::State { name, .. }
            | Stmt::SignalBind { name, .. }
            | Stmt::Computed { name, .. }
            | Stmt::Memo { name, .. } => {
                out.insert(name.clone());
            }
            Stmt::For { pat, children, .. } => {
                collect_pattern_idents(pat, out);
                collect_declared_bindings(children, out);
            }
            Stmt::ReactiveFor {
                pat,
                children,
                empty,
                ..
            } => {
                collect_pattern_idents(pat, out);
                collect_declared_bindings(children, out);
                collect_declared_bindings(empty, out);
            }
            Stmt::Element(elem) => collect_declared_bindings(&elem.children, out),
            Stmt::When { children, .. } | Stmt::Slot { children, .. } => {
                collect_declared_bindings(children, out);
            }
            Stmt::If {
                then_branch,
                else_branch,
                ..
            }
            | Stmt::ReactiveIf {
                then_branch,
                else_branch,
                ..
            } => {
                collect_declared_bindings(then_branch, out);
                collect_declared_bindings(else_branch, out);
            }
            Stmt::ReactiveMatch { arms, .. } => {
                for (_, body, _) in arms {
                    collect_declared_bindings(body, out);
                }
            }
            Stmt::ViewExpr { .. } | Stmt::ChildrenExpr { .. } => {}
        }
    }
}

fn collect_pattern_idents(pat: &str, out: &mut HashSet<String>) {
    let p = pat.trim();
    if is_valid_ident(p) && p != "_" {
        out.insert(p.to_owned());
        return;
    }
    // Tuple pattern `(a, b)`
    if let Some(inner) = p.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        for part in split_top_level(inner, ',') {
            collect_pattern_idents(part, out);
        }
    }
}

fn record_expr_uses(
    expr: &str,
    shadowed: &[&str],
    candidates: &HashSet<String>,
    is_closure: bool,
    weight: usize,
    usage: &mut HashMap<String, UsageProfile>,
) {
    let accesses = collect_free_accesses(expr, shadowed);
    // Group per-variable accesses inside THIS single expression so repeated mentions of the
    // same variable/field inside one closure count as a single capture of that expression.
    let mut per_var: HashMap<String, Vec<AccessKind>> = HashMap::new();
    for (ident, kind) in accesses {
        if candidates.contains(&ident) {
            per_var.entry(ident).or_default().push(kind);
        }
    }
    for (ident, kinds) in per_var {
        let entry = usage.entry(ident).or_default();
        if kinds.iter().any(|k| matches!(k, AccessKind::Whole)) {
            if is_closure {
                entry.whole_closure += weight;
            } else {
                entry.whole_other += weight;
            }
        } else {
            let mut dedup_fields: Vec<String> = kinds
                .into_iter()
                .filter_map(|k| match k {
                    AccessKind::Field(f) => Some(f),
                    AccessKind::Whole => None,
                })
                .collect();
            dedup_fields.sort_unstable();
            dedup_fields.dedup();
            // Prune deeper paths already covered by a shallower prefix in the same expression.
            let mut minimal: Vec<String> = Vec::with_capacity(dedup_fields.len());
            for f in dedup_fields {
                if !minimal
                    .iter()
                    .any(|p| f.starts_with(p) && f.as_bytes().get(p.len()) == Some(&b'.'))
                {
                    minimal.push(f);
                }
            }
            for f in minimal {
                if is_closure {
                    entry.field_closure.push((f, weight));
                } else {
                    entry.field_other.push((f, weight));
                }
            }
        }
    }
}

fn record_value_uses(
    val: &Value,
    candidates: &HashSet<String>,
    is_closure: bool,
    weight: usize,
    usage: &mut HashMap<String, UsageProfile>,
) {
    match val {
        Value::Ident(id) => {
            if candidates.contains(id) {
                let entry = usage.entry(id.clone()).or_default();
                if is_closure {
                    entry.whole_closure += weight;
                } else {
                    entry.whole_other += weight;
                }
            }
        }
        Value::RustExpr(expr) => record_expr_uses(expr, &[], candidates, is_closure, weight, usage),
        Value::Tuple(items) => {
            for item in items {
                record_value_uses(item, candidates, is_closure, weight, usage);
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
    in_repeatable_closure: bool,
    usage: &mut HashMap<String, UsageProfile>,
) {
    let w = if in_repeatable_closure { 2 } else { 1 };
    for stmt in stmts {
        match stmt {
            Stmt::Let { code, .. } => {
                if let Some((_, rhs)) = extract_let_ident(code) {
                    record_expr_uses(rhs, &[], candidates, in_repeatable_closure, w, usage);
                } else {
                    record_expr_uses(code, &[], candidates, in_repeatable_closure, w, usage);
                }
            }
            Stmt::State { init, .. } => {
                record_expr_uses(init, &[], candidates, in_repeatable_closure, w, usage);
            }
            Stmt::SignalBind { expr, .. } => {
                record_expr_uses(expr, &[], candidates, in_repeatable_closure, w, usage);
            }
            Stmt::Computed { expr, .. } | Stmt::Memo { expr, .. } => {
                record_expr_uses(expr, &[], candidates, true, w, usage);
            }
            Stmt::Element(elem) => {
                count_element_uses(elem, candidates, in_repeatable_closure, usage);
            }
            Stmt::When { cond, children, .. } => {
                record_expr_uses(cond, &[], candidates, true, w, usage);
                count_stmt_uses(children, candidates, in_repeatable_closure, usage);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                record_expr_uses(cond, &[], candidates, in_repeatable_closure, w, usage);
                count_stmt_uses(then_branch, candidates, in_repeatable_closure, usage);
                count_stmt_uses(else_branch, candidates, in_repeatable_closure, usage);
            }
            Stmt::ReactiveIf {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                record_expr_uses(cond, &[], candidates, true, 2, usage);
                count_stmt_uses(then_branch, candidates, true, usage);
                count_stmt_uses(else_branch, candidates, true, usage);
            }
            Stmt::ReactiveMatch {
                scrutinee, arms, ..
            } => {
                record_expr_uses(scrutinee, &[], candidates, true, 2, usage);
                for (_, body, _) in arms {
                    count_stmt_uses(body, candidates, true, usage);
                }
            }
            Stmt::For { iter, children, .. } => {
                record_expr_uses(iter, &[], candidates, in_repeatable_closure, w, usage);
                count_stmt_uses(children, candidates, true, usage);
            }
            Stmt::ReactiveFor {
                iter,
                guard,
                children,
                empty,
                ..
            } => {
                if let Some(g) = guard {
                    record_expr_uses(g, &[], candidates, true, 2, usage);
                }
                record_expr_uses(iter, &[], candidates, true, 2, usage);
                count_stmt_uses(children, candidates, true, usage);
                count_stmt_uses(empty, candidates, true, usage);
            }
            Stmt::Slot { children, .. } => {
                count_stmt_uses(children, candidates, in_repeatable_closure, usage);
            }
            Stmt::ViewExpr { code, .. } | Stmt::ChildrenExpr { code, .. } => {
                record_expr_uses(code, &[], candidates, in_repeatable_closure, w, usage);
            }
        }
    }
}

fn count_element_uses(
    elem: &ElementNode,
    candidates: &HashSet<String>,
    in_repeatable_closure: bool,
    usage: &mut HashMap<String, UsageProfile>,
) {
    let w = if in_repeatable_closure { 2 } else { 1 };
    for arg in &elem.pos_args {
        match arg {
            ArgExpr::Static(val) => {
                record_value_uses(val, candidates, in_repeatable_closure, w, usage);
            }
            ArgExpr::Reactive(expr) => record_expr_uses(expr, &[], candidates, true, w, usage),
        }
    }
    for prop in &elem.props {
        match &prop.kind {
            PropKind::Static(val) => {
                // `bind = sig` generates TWO closures (read + write), so count as closure use!
                let is_bind = prop.name == "bind";
                let prop_w = if is_bind { 2 } else { w };
                record_value_uses(
                    val,
                    candidates,
                    in_repeatable_closure || is_bind,
                    prop_w,
                    usage,
                );
            }
            PropKind::Reactive(expr) => record_expr_uses(expr, &[], candidates, true, w, usage),
            PropKind::EventShort { params, body } => {
                let sh: Vec<&str> = params.iter().map(String::as_str).collect();
                record_expr_uses(body, &sh, candidates, true, w, usage);
            }
        }
    }
    count_stmt_uses(&elem.children, candidates, in_repeatable_closure, usage);
}

const RUST_KEYWORDS: &[&str] = &[
    "Err", "None", "Ok", "Self", "Some", "as", "async", "await", "break", "const", "continue",
    "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let",
    "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct",
    "super", "trait", "true", "type", "unsafe", "use", "where", "while",
];

fn is_format_macro_name(word: &str) -> bool {
    matches!(
        word,
        "format"
            | "format_args"
            | "write"
            | "writeln"
            | "print"
            | "println"
            | "eprint"
            | "eprintln"
            | "panic"
            | "todo"
            | "unimplemented"
            | "unreachable"
            | "assert"
            | "debug_assert"
    )
}

#[derive(Debug)]
struct PendingLet {
    names: Vec<String>,
    in_pattern: bool,
    in_type: bool,
    is_cond: bool,
    start_depth: usize,
}

/// Lexically extracts free variable identifiers referenced in a Rust expression `expr`,
/// skipping comments, strings, char literals, field names (`.field`), path segments (`::item`),
/// and locally shadowed bindings (`shadowed`, `let x =`, inner closure `|x|`).
pub(super) fn collect_free_idents(expr: &str, shadowed: &[&str]) -> HashSet<String> {
    collect_free_accesses(expr, shadowed)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

fn is_shadowed(scopes: &[HashSet<String>], name: &str) -> bool {
    scopes.iter().any(|s| s.contains(name))
}

/// Extracts `(ident, AccessKind)` pairs for all free variable references in `expr`.
fn collect_free_accesses(expr: &str, shadowed: &[&str]) -> Vec<(String, AccessKind)> {
    let bytes = expr.as_bytes();
    let base_shadow: HashSet<String> = shadowed.iter().map(|s| (*s).to_owned()).collect();
    let mut shadow_scopes: Vec<HashSet<String>> = vec![base_shadow];
    let mut out: Vec<(String, AccessKind)> = Vec::new();
    let mut i = 0_usize;
    let mut prev_sig: Option<u8> = None;
    let mut prev_was_double_colon = false;
    let mut prev_was_move = false;
    let mut prev_was_cond_kw = false;
    let mut delim_depth = 0_usize;
    let mut pending_lets: Vec<PendingLet> = Vec::new();
    let mut expect_format_delim = false;
    let mut format_macro_depths: Vec<usize> = Vec::new();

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
        // Raw string literal `r"..."` or `r#"..."#` (also scan `{ident}` inside format macros!)
        if b == b'r'
            && let Some((inner_start, inner_end, end)) = scan_raw_string_bounds(bytes, i)
        {
            if format_macro_depths
                .last()
                .is_some_and(|&d| d == delim_depth)
                && inner_start <= inner_end
                && inner_end <= bytes.len()
            {
                scan_format_placeholders(&expr[inner_start..inner_end], &shadow_scopes, &mut out);
            }
            i = end;
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            prev_was_move = false;
            prev_was_cond_kw = false;
            expect_format_delim = false;
            continue;
        }
        // Double-quoted string literal `"..."` (also scan `{ident}` when inside format macros)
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
            if format_macro_depths
                .last()
                .is_some_and(|&d| d == delim_depth)
                && start <= i
                && i <= bytes.len()
            {
                scan_format_placeholders(&expr[start..i], &shadow_scopes, &mut out);
            }
            if i < bytes.len() {
                i += 1;
            }
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            prev_was_move = false;
            prev_was_cond_kw = false;
            expect_format_delim = false;
            continue;
        }
        // Character literal `'x'` / `'\n'` / `'\x1b'` / `'\u{...}'` (don't confuse with `'a` lifetime)
        if b == b'\''
            && let Some(end) = skip_char_literal(bytes, i)
        {
            i = end;
            prev_sig = Some(b'\'');
            prev_was_double_colon = false;
            prev_was_move = false;
            prev_was_cond_kw = false;
            expect_format_delim = false;
            continue;
        }
        // `::` path separator
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            prev_sig = Some(b':');
            prev_was_double_colon = true;
            prev_was_move = false;
            prev_was_cond_kw = false;
            expect_format_delim = false;
            i += 2;
            continue;
        }
        // `&&` logical AND (can precede chained `let` in `if cond && let Some(x) = e`)
        if b == b'&' && bytes.get(i + 1) == Some(&b'&') {
            prev_sig = Some(b'&');
            prev_was_double_colon = false;
            prev_was_move = false;
            prev_was_cond_kw = true;
            expect_format_delim = false;
            i += 2;
            continue;
        }
        // Inner closure parameter list `|a, b|` or `move |a, b|` (single `|`, not `||`)
        if b == b'|'
            && bytes.get(i + 1) != Some(&b'|')
            && prev_sig != Some(b'|')
            && (prev_was_move
                || matches!(
                    prev_sig,
                    None | Some(b'(' | b',' | b'=' | b'{' | b';' | b' ' | b'&')
                ))
            && let Some((end, params)) = try_parse_closure_params(expr, i)
        {
            if let Some(scope) = shadow_scopes.last_mut() {
                for p in params {
                    scope.insert(p);
                }
            }
            i = end;
            prev_sig = Some(b'|');
            prev_was_double_colon = false;
            prev_was_move = false;
            prev_was_cond_kw = false;
            expect_format_delim = false;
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
                expect_format_delim = is_format_macro_name(word);
                prev_sig = Some(b'!');
                prev_was_double_colon = false;
                prev_was_move = false;
                prev_was_cond_kw = false;
                i += 1;
                continue;
            }
            expect_format_delim = false;

            if word == "let" {
                pending_lets.push(PendingLet {
                    names: Vec::new(),
                    in_pattern: true,
                    in_type: false,
                    is_cond: prev_was_cond_kw,
                    start_depth: delim_depth,
                });
                prev_sig = Some(b'w');
                prev_was_double_colon = false;
                prev_was_move = false;
                prev_was_cond_kw = false;
                continue;
            }

            if let Some(top_let) = pending_lets.last_mut()
                && top_let.in_pattern
            {
                let is_path_head = bytes.get(i) == Some(&b':') && bytes.get(i + 1) == Some(&b':');
                let is_variant = word.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                if !top_let.in_type
                    && !matches!(word, "mut" | "ref" | "_")
                    && !is_path_head
                    && !prev_was_double_colon
                    && !is_variant
                {
                    // Defer shadowing until after the initializer (`;` for `let x = rhs;`, or
                    // `{` for `if let ... = rhs {`) so `let value = value.clone();` still captures
                    // the outer `value` on the RHS!
                    top_let.names.push(word.to_owned());
                }
                prev_sig = Some(b'w');
                prev_was_double_colon = false;
                prev_was_move = false;
                prev_was_cond_kw = false;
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
                && !is_shadowed(&shadow_scopes, word)
            {
                let access = scan_field_projection(expr, i);
                out.push((word.to_owned(), access));
            }

            prev_sig = Some(b'w');
            prev_was_double_colon = false;
            prev_was_move = word == "move";
            prev_was_cond_kw = matches!(word, "if" | "while");
            continue;
        }

        // Delimiters, `=`, `:`, `;`
        match b {
            b':' if pending_lets
                .last()
                .is_some_and(|l| l.in_pattern && l.start_depth == delim_depth) =>
            {
                if let Some(top_let) = pending_lets.last_mut() {
                    top_let.in_type = true;
                }
            }
            b'=' if bytes.get(i + 1) != Some(&b'=')
                && bytes.get(i + 1) != Some(&b'>')
                && !matches!(prev_sig, Some(b'!' | b'<' | b'>')) =>
            {
                if let Some(top_let) = pending_lets.last_mut()
                    && top_let.in_pattern
                    && top_let.start_depth == delim_depth
                {
                    top_let.in_pattern = false;
                    top_let.in_type = false;
                }
            }
            b';' => {
                while pending_lets
                    .last()
                    .is_some_and(|l| !l.is_cond && l.start_depth == delim_depth)
                {
                    if let Some(done_let) = pending_lets.pop()
                        && let Some(scope) = shadow_scopes.last_mut()
                    {
                        scope.extend(done_let.names);
                    }
                }
            }
            b'(' | b'[' | b'{' => {
                let mut new_scope = HashSet::new();
                if b == b'{' {
                    while pending_lets
                        .last()
                        .is_some_and(|l| l.is_cond && l.start_depth == delim_depth)
                    {
                        if let Some(done_let) = pending_lets.pop() {
                            new_scope.extend(done_let.names);
                        }
                    }
                    shadow_scopes.push(new_scope);
                }
                delim_depth += 1;
                if expect_format_delim {
                    format_macro_depths.push(delim_depth);
                    expect_format_delim = false;
                }
            }
            b')' | b']' | b'}' => {
                if format_macro_depths
                    .last()
                    .is_some_and(|&d| d == delim_depth)
                {
                    format_macro_depths.pop();
                }
                delim_depth = delim_depth.saturating_sub(1);
                if b == b'}' && shadow_scopes.len() > 1 {
                    shadow_scopes.pop();
                }
                // Discard any unclosed `let` from an inner scope.
                while pending_lets
                    .last()
                    .is_some_and(|l| l.start_depth > delim_depth)
                {
                    pending_lets.pop();
                }
            }
            _ => {
                expect_format_delim = false;
            }
        }

        prev_sig = Some(b);
        prev_was_double_colon = false;
        prev_was_move = false;
        prev_was_cond_kw = false;
        i += 1;
    }

    out
}

/// Scans any immediately following dotted struct/tuple field chain (`.a`, `.inner.b`, `.0`)
/// right after an identifier, stopping before a method call (`.foo(...)` or `.foo::<T>(...)`).
///
/// Returns `AccessKind::Whole` if the identifier is used directly or has a method called on it.
fn scan_field_projection(expr: &str, mut i: usize) -> AccessKind {
    let bytes = expr.as_bytes();
    let mut fields: Vec<&str> = Vec::new();

    loop {
        let mut k = i;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        // Must be a single `.` (not `..` range operator).
        if bytes.get(k) != Some(&b'.') || bytes.get(k + 1) == Some(&b'.') {
            break;
        }
        k += 1;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        let seg_start = k;
        if let Some(&first) = bytes.get(k) {
            if first.is_ascii_alphabetic() || first == b'_' {
                k += 1;
                while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
                    k += 1;
                }
            } else if first.is_ascii_digit() {
                k += 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
            } else {
                break;
            }
        } else {
            break;
        }
        let seg = &expr[seg_start..k];
        // Check if this segment is actually a method call `seg(` or `seg::<` or `.await`!
        let mut after = k;
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        let is_method_call = bytes.get(after) == Some(&b'(')
            || (bytes.get(after) == Some(&b':')
                && bytes.get(after + 1) == Some(&b':')
                && bytes.get(after + 2) == Some(&b'<'));
        if seg == "await" || is_method_call {
            break;
        }
        fields.push(seg);
        i = k;
    }

    if fields.is_empty() {
        AccessKind::Whole
    } else {
        AccessKind::Field(fields.join("."))
    }
}

fn scan_format_placeholders(
    fmt_lit: &str,
    shadow_scopes: &[HashSet<String>],
    out: &mut Vec<(String, AccessKind)>,
) {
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
                && !is_shadowed(shadow_scopes, name)
            {
                out.push((name.to_owned(), AccessKind::Whole));
            }
        }
        i += 1;
    }
}

/// Scans a raw string literal `r"..."` or `r#"..."#`, returning `(inner_start, inner_end, end_after_closing)`.
fn scan_raw_string_bounds(bytes: &[u8], start: usize) -> Option<(usize, usize, usize)> {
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
    let inner_start = i;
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
                return Some((inner_start, i, i + 1 + hashes));
            }
        }
        i += 1;
    }
    Some((inner_start, bytes.len(), bytes.len()))
}

pub(super) fn skip_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    scan_raw_string_bounds(bytes, start).map(|(_, _, end)| end)
}

pub(super) fn skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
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

pub(super) fn try_parse_closure_params(
    expr: &str,
    open_pipe: usize,
) -> Option<(usize, Vec<String>)> {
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
