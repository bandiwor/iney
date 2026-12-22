//! Compile-time reactive & Sass theme token sugar for `.iney` templates, `ui!`, and components.
//!
//! Lowers ergonomic Svelte/Sass-style syntax directly into zero-cost `iney-reactive` / `iney-ui`
//! Rust code at macro-expansion time:
//! - `$surface`, `$text_muted`, `$accent`, `$is_dark`, ... -> single hoisted `let __theme` +
//!   `let __t = __theme.get();` per reactive closure (0 `iney-ui` references emitted when unused).
//! - `state x = init`, `signal x = sig`, `Signal<T>` component params -> bare reads (`x.get()` in
//!   reactive expressions, `x.get_untracked()` in event handlers) and bare writes (`x = v` ->
//!   `x.set(v)`, `x += 1` -> `x.update(|__v| *__v += 1)`).
//! - `computed active = open && mode == target` -> zero-cost `Clone` closure (`active()` in
//!   reactive expressions, `untrack(|| active())` in event handlers).
//! - `transparent` in reactive color expressions -> `Color::TRANSPARENT`.

use std::collections::{HashMap, HashSet};

use crate::ast::{ArgExpr, DslError, ElementNode, PropKind, SpanInfo, Stmt, Value};
use crate::parser::{is_valid_ident, split_top_level};

use super::CratePaths;
use super::auto_capture::{skip_char_literal, skip_raw_string, try_parse_closure_params};
use super::values::find_prop;

/// Kind of reactive binding known to the DSL compiler in the current scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindingKind {
    /// `state`, `signal`, or `Signal<...>` component parameter (supports reads AND writes).
    WritableSignal,
    /// `memo`, or `ReadSignal<...>` / `Memo<...>` component parameter (reads only).
    ReadableSignal,
    /// `computed` zero-cost derived closure (called as `name()`).
    Computed,
}

/// Context in which an expression is being lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RewriteMode {
    /// Reactive expression (`@...`, `when`, `computed`, `memo`, `@if`, `@for`, `@match`).
    Reactive,
    /// Event handler (`@click`, `@hover`, `@change`, `@submit`, `@key`, `@shortcut`, ...).
    Event,
}

/// Result of rewriting a single expression.
#[derive(Debug, Clone)]
pub(super) struct RewriteResult {
    pub(super) code: String,
    pub(super) used_theme: bool,
}

/// Extracted metadata from a `.iney` component parameter list.
#[derive(Debug, Clone, Default)]
pub(crate) struct ComponentParamInfo {
    pub(crate) cloneable: Vec<String>,
    pub(crate) fn_params: Vec<String>,
    pub(crate) reactive: HashMap<String, BindingKind>,
}

const SIGNAL_METHODS: &[&str] = &[
    "clone",
    "get",
    "get_untracked",
    "peek",
    "read_only",
    "read_signal",
    "sender",
    "set",
    "set_if_changed",
    "toggle",
    "try_update",
    "update",
    "with",
    "with_untracked",
];

const THEME_DIRECT_FIELDS: &[&str] = &[
    "accent",
    "accent_fg",
    "accent_hover",
    "bg",
    "border",
    "border_subtle",
    "danger",
    "danger_fg",
    "focus_ring",
    "high_contrast",
    "radius_lg",
    "radius_md",
    "radius_sm",
    "reduced_motion",
    "scheme",
    "scrim",
    "success",
    "success_fg",
    "surface",
    "surface_active",
    "surface_elevated",
    "surface_hover",
    "text",
    "text_muted",
    "warning",
];

const THEMED_UI_TAGS: &[&str] = &[
    "action_button",
    "async_button",
    "badge",
    "breadcrumb",
    "button",
    "card",
    "checkbox",
    "chip",
    "code_editor",
    "command_palette",
    "context_menu",
    "divider",
    "file_dialog",
    "hairline",
    "icon_button",
    "kbd",
    "pressable",
    "progress",
    "progress_ring",
    "scroll_area",
    "search_input",
    "slider",
    "split",
    "switch",
    "tab_bar",
    "tool_button",
    "tool_button_toggle",
    "tree_view",
    "tree_view_flat",
];

/// Analyzes a raw `.iney` component parameter list into cloneable params, `impl Fn` params,
/// and typed reactive signal params (`Signal<...>`, `ReadSignal<...>`, `Memo<...>`).
pub(crate) fn extract_component_param_info(params_str: &str) -> ComponentParamInfo {
    let mut info = ComponentParamInfo::default();
    for raw_chunk in split_top_level(params_str, ',') {
        let mut s = raw_chunk.trim();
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
        if ty.contains("impl Fn(") || ty.contains("impl Fn ") {
            info.fn_params.push(name.to_owned());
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
        if is_type_head(ty, "Signal") {
            info.reactive
                .insert(name.to_owned(), BindingKind::WritableSignal);
        } else if is_type_head(ty, "ReadSignal") || is_type_head(ty, "Memo") {
            info.reactive
                .insert(name.to_owned(), BindingKind::ReadableSignal);
        }
        info.cloneable.push(name.to_owned());
    }
    info
}

fn is_type_head(ty: &str, head: &str) -> bool {
    let trimmed = ty.trim();
    let Some(lt) = trimmed.find('<') else {
        return false;
    };
    let prefix = trimmed[..lt].trim();
    prefix == head || prefix.ends_with(&format!("::{head}"))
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

/// Collects all reactive bindings (`state`, `signal`, `computed`, `memo`) declared in `stmts`
/// merged with any component `Signal`/`ReadSignal`/`Memo` parameters.
pub(super) fn collect_reactive_env(
    stmts: &[Stmt],
    param_reactive: &HashMap<String, BindingKind>,
) -> HashMap<String, BindingKind> {
    let mut env = param_reactive.clone();
    collect_reactive_stmts(stmts, &mut env);
    env
}

fn collect_reactive_stmts(stmts: &[Stmt], env: &mut HashMap<String, BindingKind>) {
    for stmt in stmts {
        match stmt {
            Stmt::State { name, .. } | Stmt::SignalBind { name, .. } => {
                env.insert(name.clone(), BindingKind::WritableSignal);
            }
            Stmt::Computed { name, .. } => {
                env.insert(name.clone(), BindingKind::Computed);
            }
            Stmt::Memo { name, .. } => {
                env.insert(name.clone(), BindingKind::ReadableSignal);
            }
            Stmt::Element(e) => collect_reactive_stmts(&e.children, env),
            Stmt::When { children, .. }
            | Stmt::For { children, .. }
            | Stmt::Slot { children, .. } => collect_reactive_stmts(children, env),
            Stmt::ReactiveFor {
                children, empty, ..
            } => {
                collect_reactive_stmts(children, env);
                collect_reactive_stmts(empty, env);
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
                collect_reactive_stmts(then_branch, env);
                collect_reactive_stmts(else_branch, env);
            }
            Stmt::ReactiveMatch { arms, .. } => {
                for (_, body, _) in arms {
                    collect_reactive_stmts(body, env);
                }
            }
            Stmt::ViewExpr { .. } | Stmt::ChildrenExpr { .. } | Stmt::Let { .. } => {}
        }
    }
}

/// Returns `true` if `stmts` uses any `$theme` token, implicit-theme `iney-ui` widget,
/// `tooltip = ...` without explicit `theme`, or `text(..., muted)` — enabling single hoisted
/// `let __theme = use_context::<Theme>();` while keeping core-only screens 100% free of `iney-ui`.
pub(super) fn stmts_need_hoisted_theme(stmts: &[Stmt]) -> bool {
    for stmt in stmts {
        match stmt {
            Stmt::Element(elem) => {
                if element_needs_hoisted_theme(elem) {
                    return true;
                }
            }
            Stmt::When { cond, children, .. } => {
                if contains_theme_token(cond) || stmts_need_hoisted_theme(children) {
                    return true;
                }
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            }
            | Stmt::ReactiveIf {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                if contains_theme_token(cond)
                    || stmts_need_hoisted_theme(then_branch)
                    || stmts_need_hoisted_theme(else_branch)
                {
                    return true;
                }
            }
            Stmt::For { iter, children, .. } => {
                if contains_theme_token(iter) || stmts_need_hoisted_theme(children) {
                    return true;
                }
            }
            Stmt::ReactiveFor {
                iter,
                guard,
                children,
                empty,
                ..
            } => {
                if contains_theme_token(iter)
                    || guard.as_deref().is_some_and(contains_theme_token)
                    || stmts_need_hoisted_theme(children)
                    || stmts_need_hoisted_theme(empty)
                {
                    return true;
                }
            }
            Stmt::ReactiveMatch {
                scrutinee, arms, ..
            } => {
                if contains_theme_token(scrutinee)
                    || arms
                        .iter()
                        .any(|(_, body, _)| stmts_need_hoisted_theme(body))
                {
                    return true;
                }
            }
            Stmt::Slot { children, .. } => {
                if stmts_need_hoisted_theme(children) {
                    return true;
                }
            }
            Stmt::State { init, .. } => {
                if contains_theme_token(init) {
                    return true;
                }
            }
            Stmt::SignalBind { expr, .. }
            | Stmt::Computed { expr, .. }
            | Stmt::Memo { expr, .. } => {
                if contains_theme_token(expr) {
                    return true;
                }
            }
            Stmt::Let { code, .. }
            | Stmt::ViewExpr { code, .. }
            | Stmt::ChildrenExpr { code, .. } => {
                if contains_theme_token(code) {
                    return true;
                }
            }
        }
    }
    false
}

fn element_needs_hoisted_theme(elem: &ElementNode) -> bool {
    let has_explicit_theme = find_prop(elem, "theme").is_some();
    if !has_explicit_theme {
        if THEMED_UI_TAGS.contains(&elem.tag.as_str()) {
            return true;
        }
        if elem.tag == "icon" && find_prop(elem, "color").is_none() {
            return true;
        }
        if find_prop(elem, "tooltip").is_some() {
            return true;
        }
        if elem.tag == "text"
            && (find_prop(elem, "muted").is_some()
                || elem
                    .pos_args
                    .iter()
                    .skip(1)
                    .any(|a| matches!(a, ArgExpr::Static(Value::Ident(id)) if id == "muted")))
        {
            return true;
        }
    }
    for arg in &elem.pos_args {
        match arg {
            ArgExpr::Static(v) if value_contains_theme_token(v) => return true,
            ArgExpr::Reactive(e) if contains_theme_token(e) => return true,
            _ => {}
        }
    }
    for prop in &elem.props {
        match &prop.kind {
            PropKind::Static(v) if value_contains_theme_token(v) => return true,
            PropKind::Reactive(e) if contains_theme_token(e) => return true,
            PropKind::EventShort { body, .. } if contains_theme_token(body) => return true,
            _ => {}
        }
    }
    stmts_need_hoisted_theme(&elem.children)
}

pub(super) fn value_contains_theme_token(val: &Value) -> bool {
    match val {
        Value::RustExpr(expr) => contains_theme_token(expr),
        Value::Tuple(items) => items.iter().any(value_contains_theme_token),
        _ => false,
    }
}

/// Returns `true` if `expr` contains a `$token` outside string/char literals and comments.
pub(super) fn contains_theme_token(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    let mut i = 0_usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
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
        if b == b'r'
            && let Some(end) = skip_raw_string(bytes, i)
        {
            i = end;
            continue;
        }
        if b == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'\''
            && let Some(end) = skip_char_literal(bytes, i)
        {
            i = end;
            continue;
        }
        if b == b'$'
            && bytes
                .get(i + 1)
                .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_')
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Rewrites `$theme` tokens, bare signal reads/writes, bare `computed` calls, and optional
/// `transparent` color keywords inside `expr`, respecting Rust strings, comments, paths,
/// field accesses, and local `let`/closure shadowing.
pub(super) fn rewrite_expr(
    expr: &str,
    mode: RewriteMode,
    color_keywords: bool,
    shadowed: &[&str],
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<RewriteResult, DslError> {
    let mut local_shadow: HashSet<String> = shadowed.iter().map(|s| (*s).to_owned()).collect();
    let mut used_theme = false;
    let rewritten = rewrite_slice(
        expr,
        mode,
        color_keywords,
        &mut local_shadow,
        &mut used_theme,
        span,
        paths,
    )?;
    Ok(RewriteResult {
        code: rewritten,
        used_theme,
    })
}

/// Formats a rewritten closure body, prepending `let __t = __theme.get();` (or `get_untracked()`
/// in event mode) once when `$token` was used.
pub(super) fn format_body_with_theme(res: &RewriteResult, mode: RewriteMode) -> String {
    if !res.used_theme {
        return res.code.clone();
    }
    let getter = match mode {
        RewriteMode::Reactive => "get",
        RewriteMode::Event => "get_untracked",
    };
    format!("let __t = __theme.{getter}(); {}", res.code)
}

#[allow(clippy::too_many_lines)]
fn rewrite_slice(
    expr: &str,
    mode: RewriteMode,
    color_keywords: bool,
    local_shadow: &mut HashSet<String>,
    used_theme: &mut bool,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let bytes = expr.as_bytes();
    let mut out = String::with_capacity(expr.len() + 24);
    let mut i = 0_usize;
    let mut prev_sig: Option<u8> = None;
    let mut prev_was_double_colon = false;
    let mut prev_was_move = false;
    let mut in_let_pattern = false;

    while i < bytes.len() {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            out.push(b as char);
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&expr[start..i]);
            continue;
        }
        // Block comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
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
            out.push_str(&expr[start..i]);
            continue;
        }
        // Raw string literal
        if b == b'r'
            && let Some(end) = skip_raw_string(bytes, i)
        {
            out.push_str(&expr[i..end]);
            i = end;
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            continue;
        }
        // String literal
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&expr[start..i]);
            prev_sig = Some(b'"');
            prev_was_double_colon = false;
            continue;
        }
        // Char literal
        if b == b'\''
            && let Some(end) = skip_char_literal(bytes, i)
        {
            out.push_str(&expr[i..end]);
            i = end;
            prev_sig = Some(b'\'');
            prev_was_double_colon = false;
            continue;
        }
        // `::` path separator
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            out.push_str("::");
            prev_sig = Some(b':');
            prev_was_double_colon = true;
            i += 2;
            continue;
        }
        // Sass theme token `$token`
        if b == b'$'
            && bytes
                .get(i + 1)
                .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_')
        {
            let name_start = i + 1;
            let mut end = name_start + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let token = &expr[name_start..end];
            let replacement = resolve_theme_token(token, span, paths)?;
            *used_theme = true;
            out.push_str(&replacement);
            i = end;
            prev_sig = Some(b'w');
            prev_was_double_colon = false;
            continue;
        }
        // Inner closure parameter list `|a, b|` or `move |a, b|`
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
            for p in params {
                local_shadow.insert(p);
            }
            out.push_str(&expr[i..end]);
            i = end;
            prev_sig = Some(b'|');
            prev_was_double_colon = false;
            prev_was_move = false;
            continue;
        }
        // End of `let <pat> =` pattern
        if in_let_pattern && matches!(b, b'=' | b';') {
            in_let_pattern = false;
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
                out.push_str(word);
                out.push('!');
                i += 1;
                prev_sig = Some(b'!');
                prev_was_double_colon = false;
                continue;
            }

            if word == "let" {
                in_let_pattern = true;
                out.push_str(word);
                prev_sig = Some(b'w');
                prev_was_double_colon = false;
                continue;
            }

            if in_let_pattern {
                out.push_str(word);
                let is_path_head = bytes.get(i) == Some(&b':') && bytes.get(i + 1) == Some(&b':');
                let is_variant = word.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                if !matches!(word, "mut" | "ref" | "_")
                    && !is_path_head
                    && !prev_was_double_colon
                    && !is_variant
                {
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

            let is_bare_value_ident = !is_field
                && !is_path_tail
                && !is_path_head
                && !is_struct_field
                && !local_shadow.contains(word);

            if is_bare_value_ident {
                if let Some(&kind) = paths.reactive_env.get(word) {
                    let next_non_ws = skip_ws(bytes, i);

                    // 1. Signal assignment in Event mode (`open = false`, `count += 1`)
                    if mode == RewriteMode::Event
                        && kind == BindingKind::WritableSignal
                        && let Some((op_end, compound_op)) = match_assignment_op(bytes, next_non_ws)
                    {
                        let rhs_end = scan_assign_rhs_end(bytes, op_end);
                        let rhs_raw = expr[op_end..rhs_end].trim();
                        let rhs_rewritten = rewrite_slice(
                            rhs_raw,
                            mode,
                            color_keywords,
                            local_shadow,
                            used_theme,
                            span,
                            paths,
                        )?;
                        if let Some(op_ch) = compound_op {
                            out.push_str(word);
                            out.push_str(".update(|__iney_v| *__iney_v ");
                            out.push(op_ch);
                            out.push_str("= ");
                            out.push_str(&rhs_rewritten);
                            out.push(')');
                        } else {
                            out.push_str(word);
                            out.push_str(".set(");
                            out.push_str(&rhs_rewritten);
                            out.push(')');
                        }
                        i = rhs_end;
                        prev_sig = Some(b')');
                        prev_was_double_colon = false;
                        continue;
                    }

                    // 2. Method call directly on Signal/ReadSignal/Memo (`open.set(...)`, `open.toggle()`, `open.with(...)`)
                    if kind != BindingKind::Computed
                        && bytes.get(next_non_ws) == Some(&b'.')
                        && let Some(method) = peek_ident(expr, skip_ws(bytes, next_non_ws + 1))
                        && SIGNAL_METHODS.binary_search(&method).is_ok()
                    {
                        out.push_str(word);
                        prev_sig = Some(b'w');
                        prev_was_double_colon = false;
                        continue;
                    }

                    // 3. Computed call (`active` -> `active()` or `untrack(&active)`)
                    if kind == BindingKind::Computed {
                        if bytes.get(next_non_ws) == Some(&b'(') {
                            out.push_str(word);
                        } else if mode == RewriteMode::Event {
                            out.push_str(&paths.reactive);
                            out.push_str("::untrack(&");
                            out.push_str(word);
                            out.push(')');
                        } else {
                            out.push_str(word);
                            out.push_str("()");
                        }
                        prev_sig = Some(b')');
                        prev_was_double_colon = false;
                        continue;
                    }

                    // 4. Plain signal read (`open` -> `open.get()` or `open.get_untracked()`)
                    out.push_str(word);
                    match mode {
                        RewriteMode::Reactive => out.push_str(".get()"),
                        RewriteMode::Event => out.push_str(".get_untracked()"),
                    }
                    prev_sig = Some(b')');
                    prev_was_double_colon = false;
                    continue;
                }

                // Bare `transparent` keyword inside reactive color expressions
                if color_keywords && word == "transparent" {
                    out.push_str(&paths.math);
                    out.push_str("::Color::TRANSPARENT");
                    prev_sig = Some(b'w');
                    prev_was_double_colon = false;
                    continue;
                }
            }

            out.push_str(word);
            prev_sig = Some(b'w');
            prev_was_double_colon = false;
            prev_was_move = word == "move";
            continue;
        }

        out.push(b as char);
        prev_sig = Some(b);
        prev_was_double_colon = false;
        prev_was_move = false;
        i += 1;
    }

    Ok(out)
}

fn resolve_theme_token(
    token: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if token == "is_dark" {
        return Ok(format!(
            "::core::matches!(__t.scheme, {}::ColorScheme::Dark)",
            paths.platform
        ));
    }
    if token == "is_light" {
        return Ok(format!(
            "::core::matches!(__t.scheme, {}::ColorScheme::Light)",
            paths.platform
        ));
    }
    if THEME_DIRECT_FIELDS.binary_search(&token).is_ok() {
        return Ok(format!("__t.{token}"));
    }
    Err(DslError::new(
        span.line,
        span.col,
        format!(
            "unknown theme token `${token}` (supported: $bg, $surface, $surface_elevated, $surface_hover, $surface_active, $border, $border_subtle, $text, $text_muted, $accent, $accent_hover, $accent_fg, $focus_ring, $danger, $danger_fg, $success, $success_fg, $warning, $scrim, $radius_sm, $radius_md, $radius_lg, $is_dark, $is_light, $high_contrast, $reduced_motion, $scheme)"
        ),
    ))
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn peek_ident(s: &str, start: usize) -> Option<&str> {
    let bytes = s.as_bytes();
    let &first = bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = start + 1;
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    Some(&s[start..end])
}

/// Matches a standalone assignment operator (`=`, `+=`, `-=`, `*=`, `/=`) at `pos`.
fn match_assignment_op(bytes: &[u8], pos: usize) -> Option<(usize, Option<char>)> {
    let b = *bytes.get(pos)?;
    if b == b'=' {
        let next = bytes.get(pos + 1).copied();
        if matches!(next, Some(b'=' | b'>')) {
            return None;
        }
        return Some((pos + 1, None));
    }
    if matches!(b, b'+' | b'-' | b'*' | b'/') && bytes.get(pos + 1) == Some(&b'=') {
        return Some((pos + 2, Some(b as char)));
    }
    None
}

/// Scans forward from `start` at bracket depth 0 to locate the end of an assignment RHS
/// (stopping before `;`, unmatched `}` / `)` / `]`, or `,` at depth 0).
fn scan_assign_rhs_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0_i32;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'r'
            && let Some(end) = skip_raw_string(bytes, i)
        {
            i = end;
            continue;
        }
        if b == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'\''
            && let Some(end) = skip_char_literal(bytes, i)
        {
            i = end;
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
            }
            b';' | b',' if depth == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    i
}
