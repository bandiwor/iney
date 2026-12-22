//! Value coercion, reactive/event closure lowering (`@t(...)`, `@nav`, `$theme`, `state`/`computed`),
//! and property extractors.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, Prop, PropKind, SpanInfo, Value};
use crate::color::emit_color_expr;
use crate::parser::{
    find_top_level_assign, is_single_balanced_group, is_valid_ident, split_top_level,
};

use super::CratePaths;
use super::sugar::{RewriteMode, format_body_with_theme, rewrite_expr};

/// Lowers a reactive expression `expr` (already stripped of leading `@`) into a `Fn() -> ...`
/// closure expression, rewriting `$theme` tokens and known `state`/`signal`/`computed` bindings.
///
/// Recognizes the zero-boilerplate i18n shortcut `t("key")` / `t("key", n = count, ...)`
/// and resolves `I18n` from scoped context **once** at build time (0 ns lookup on updates).
pub(super) fn emit_reactive_closure(
    expr: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if let Some(i18n_closure) = try_emit_i18n_shortcut(expr, span, paths)? {
        return Ok(i18n_closure);
    }
    let res = rewrite_expr(expr, RewriteMode::Reactive, false, &[], span, paths)?;
    let body = format_body_with_theme(&res, RewriteMode::Reactive);
    Ok(paths.wrap_closure(&format!("move || {{ {body} }}"), &res.code, &[]))
}

/// Lowers a reactive expression into a `Fn() -> <target_ty>` closure coerced via `IntoReactive`
/// (accepting either a direct value of `<target_ty>` or a `Signal`/`ReadSignal`/`Memo` handle).
pub(super) fn emit_typed_reactive_closure(
    expr: &str,
    target_ty: &str,
    color_keywords: bool,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if target_ty == "::std::string::String"
        && let Some(i18n_closure) = try_emit_i18n_shortcut(expr, span, paths)?
    {
        return Ok(i18n_closure);
    }
    let res = rewrite_expr(
        expr,
        RewriteMode::Reactive,
        color_keywords,
        &[],
        span,
        paths,
    )?;
    let arg_expr = wrap_as_call_arg(&res.code);
    let inner = if res.used_theme {
        format!(
            "let __t = __theme.get(); {}::IntoReactive::<{target_ty}>::resolve_reactive({arg_expr})",
            paths.core
        )
    } else {
        format!(
            "{}::IntoReactive::<{target_ty}>::resolve_reactive({arg_expr})",
            paths.core
        )
    };
    Ok(paths.wrap_closure(&format!("move || {{ {inner} }}"), &res.code, &[]))
}

/// Lowers a unit-returning event handler body (`@click`, `@hover(h)`, `@change(v)`, ...) with
/// `$theme` token expansion and bare signal read/write rewriting (`open = false` -> `open.set(false)`).
pub(super) fn emit_event_unit_closure(
    params: &[&str],
    body: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let res = rewrite_expr(body, RewriteMode::Event, false, params, span, paths)?;
    let blk = emit_unit_block(&format_body_with_theme(&res, RewriteMode::Event));
    let header = if params.is_empty() {
        format!("move || {blk}")
    } else {
        format!("move |{}| {blk}", params.join(", "))
    };
    Ok(paths.wrap_closure(&header, &res.code, params))
}

/// Lowers a value-returning event handler body (`@key(k, m)`, `@shortcut(k, m)`, `@wheel(ev)`).
pub(super) fn emit_event_value_closure(
    params: &[&str],
    body: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let res = rewrite_expr(body, RewriteMode::Event, false, params, span, paths)?;
    let inner = format_body_with_theme(&res, RewriteMode::Event);
    let header = if params.is_empty() {
        format!("move || {{ {inner} }}")
    } else {
        format!("move |{}| {{ {inner} }}", params.join(", "))
    };
    Ok(paths.wrap_closure(&header, &res.code, params))
}

fn wrap_as_call_arg(expr: &str) -> String {
    let trimmed = expr.trim();
    if trimmed.starts_with('{')
        && trimmed.ends_with('}')
        && is_single_balanced_group(trimmed, b'{', b'}')
    {
        return trimmed.to_owned();
    }
    if has_top_level_semicolon(trimmed) {
        format!("{{ {trimmed} }}")
    } else {
        trimmed.to_owned()
    }
}

fn has_top_level_semicolon(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0_usize;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn try_emit_i18n_shortcut(
    expr: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<Option<String>, DslError> {
    let trimmed = expr.trim();
    let Some(rest) = trimmed.strip_prefix("t(") else {
        return Ok(None);
    };
    if !trimmed.ends_with(')') || !is_single_balanced_group(&trimmed[1..], b'(', b')') {
        return Ok(None);
    }
    let inner = &rest[..rest.len() - 1];
    let parts: Vec<&str> = split_top_level(inner, ',')
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            "`@t(...)` requires a translation key, e.g. `@t(\"hero.title\")`",
        ));
    }

    let key_res = rewrite_expr(parts[0], RewriteMode::Reactive, false, &[], span, paths)?;
    let key_expr = &key_res.code;
    if parts.len() == 1 {
        let inner_code = format!(
            "{{ let __i18n = {reactive}::use_context::<{i18n}::I18n>(); \
                move || {{ __i18n.t({key_expr}) }} }}",
            reactive = paths.reactive,
            i18n = paths.i18n,
        );
        return Ok(Some(paths.wrap_closure(&inner_code, key_expr, &[])));
    }

    let arg_count = parts.len() - 1;
    let mut args_builder = format!("{}::Args::with_capacity({arg_count}_usize)", paths.i18n);
    let mut all_refs = key_res.code.clone();
    for arg_item in &parts[1..] {
        if let Some(eq_idx) = find_top_level_assign(arg_item) {
            let lhs = arg_item[..eq_idx].trim();
            let rhs_raw = arg_item[eq_idx + 1..].trim();
            if !is_valid_ident(lhs) || rhs_raw.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("invalid `@t(...)` argument `{arg_item}` (expected `name = expr`)"),
                ));
            }
            let rhs_res = rewrite_expr(rhs_raw, RewriteMode::Reactive, false, &[], span, paths)?;
            all_refs.push(' ');
            all_refs.push_str(&rhs_res.code);
            let _ = write!(args_builder, ".with({lhs:?}, {})", rhs_res.code);
        } else if let Some((lhs, rhs_raw)) = arg_item.split_once("=>") {
            let lhs = lhs.trim();
            let rhs_raw = rhs_raw.trim();
            if lhs.is_empty() || rhs_raw.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("invalid `@t(...)` argument `{arg_item}`"),
                ));
            }
            let rhs_res = rewrite_expr(rhs_raw, RewriteMode::Reactive, false, &[], span, paths)?;
            all_refs.push(' ');
            all_refs.push_str(&rhs_res.code);
            let _ = write!(args_builder, ".with({lhs}, {})", rhs_res.code);
        } else {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("expected named argument `name = expr` in `@t(...)`, found `{arg_item}`"),
            ));
        }
    }

    let closure = format!(
        "{{ let __i18n = {reactive}::use_context::<{i18n}::I18n>(); \
            move || {{ __i18n.t_args({key_expr}, &{args_builder}) }} }}",
        reactive = paths.reactive,
        i18n = paths.i18n,
    );
    Ok(Some(paths.wrap_closure(&closure, &all_refs, &[])))
}

/// Emits a zero-lookup click closure backed by `use_context::<Router>()` captured once at build time.
///
/// Supports `@nav = "/settings"`, `@nav = back`, `@nav = forward`, and `@replace = "/home"`.
pub(super) fn emit_router_nav_closure(
    target_expr: &str,
    replace: bool,
    paths: &CratePaths,
) -> String {
    let trimmed = target_expr.trim();
    let call = if !replace && trimmed == "back" {
        String::from("let _ = __router.back();")
    } else if !replace && trimmed == "forward" {
        String::from("let _ = __router.forward();")
    } else if replace {
        format!("let _ = __router.replace({trimmed});")
    } else {
        format!("let _ = __router.push({trimmed});")
    };
    let raw = format!(
        "{{ let __router = {reactive}::use_context::<{router}::Router>(); \
            move || {{ {call} }} }}",
        reactive = paths.reactive,
        router = paths.router,
    );
    paths.wrap_closure(&raw, target_expr, &[])
}

pub(super) fn find_prop<'a>(elem: &'a ElementNode, name: &str) -> Option<&'a Prop> {
    elem.props.iter().find(|p| p.name == name)
}

pub(super) fn extract_theme_expr(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "theme") {
        emit_prop_static_expr(p, paths)
    } else if paths.has_hoisted_theme {
        Ok(String::from("__theme"))
    } else {
        Ok(format!(
            "{}::use_context::<{}::Theme>()",
            paths.reactive, paths.ui
        ))
    }
}

/// Wraps an event handler body into a clean `{ ... }` block evaluating to `()`,
/// unwrapping a single balanced outer `{ ... }` and omitting redundant `;` after block-ended
/// control flow (`if ... { ... }`, `match ... { ... }`) to satisfy `clippy::pedantic`.
pub(super) fn emit_unit_block(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with('{')
        && trimmed.ends_with('}')
        && is_single_balanced_group(trimmed, b'{', b'}')
    {
        let inner = trimmed[1..trimmed.len() - 1].trim();
        format!("{{ {inner} }}")
    } else if trimmed.ends_with('}') || trimmed.ends_with(';') {
        format!("{{ {trimmed} }}")
    } else {
        format!("{{ {trimmed}; }}")
    }
}

pub(super) fn extract_click_closure(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "click")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return emit_event_unit_closure(&[], body, p.span, paths);
    }
    if let Some(p) = find_prop(elem, "nav")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(emit_router_nav_closure(body, false, paths));
    }
    if let Some(p) = find_prop(elem, "replace")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(emit_router_nav_closure(body, true, paths));
    }
    if let Some(p) = find_prop(elem, "on_click") {
        return emit_prop_static_expr(p, paths);
    }
    Ok(String::from("|| {}"))
}

pub(super) fn extract_async_click_closure(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<Option<String>, DslError> {
    if let Some(p) = find_prop(elem, "click_async")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        let res = rewrite_expr(body, RewriteMode::Event, false, &[], p.span, paths)?;
        let blk = emit_unit_block(&format_body_with_theme(&res, RewriteMode::Event));
        let c = format!("move || async move {blk}");
        return Ok(Some(paths.wrap_closure(&c, &res.code, &[])));
    }
    if let Some(p) = find_prop(elem, "on_click_async") {
        return Ok(Some(emit_prop_static_expr(p, paths)?));
    }
    Ok(None)
}

pub(super) fn extract_loading_label_opt(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "loading_label") {
        let expr = emit_prop_static_expr(p, paths)?;
        Ok(format!(
            "::std::option::Option::Some(::std::string::String::from({expr}))"
        ))
    } else {
        Ok(String::from("::std::option::Option::None"))
    }
}

pub(super) fn require_pos_arg(
    elem: &ElementNode,
    idx: usize,
    desc: &str,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let arg = elem.pos_args.get(idx).ok_or_else(|| {
        DslError::new(
            elem.span.line,
            elem.span.col,
            format!(
                "`{}` requires positional argument #{}: {desc}",
                elem.tag,
                idx + 1
            ),
        )
    })?;
    emit_arg_static(arg, elem.span, paths)
}

pub(super) fn emit_arg_static(
    arg: &ArgExpr,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    match arg {
        ArgExpr::Static(val) => emit_value_as_rust(val, span, paths),
        ArgExpr::Reactive(expr) => Ok(expr.clone()),
    }
}

/// Resolves an `Icon` argument cleanly: bare `PascalCase` names like `Search` expand to
/// `{ui}::Icon::Search`, while lowercase variables (`kind`) or qualified paths (`Icon::Search`)
/// pass straight through.
pub(super) fn emit_icon_arg(
    val: &Value,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    match val {
        Value::Ident(id) if id.chars().next().is_some_and(|c| c.is_ascii_uppercase()) => {
            Ok(format!("{}::Icon::{id}", paths.ui))
        }
        other => emit_value_as_rust(other, span, paths),
    }
}

pub(super) fn emit_prop_static_expr(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(val) => emit_value_as_rust(val, prop.span, paths),
        PropKind::Reactive(expr) => Ok(expr.clone()),
        PropKind::EventShort { .. } => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("unexpected event handler for `{}`", prop.name),
        )),
    }
}

pub(super) fn emit_value_as_rust(
    val: &Value,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    match val {
        Value::StringLit(s) => Ok(format!("{s:?}")),
        Value::Px(n) => {
            let f = *n as f32;
            Ok(format!("{f:?}_f32"))
        }
        Value::Int(i) => Ok(i.to_string()),
        Value::Number(n) => Ok(format!("{n:?}")),
        Value::Percent(pct) => {
            let ratio = (*pct / 100.0) as f32;
            Ok(format!("{}::Length::Percent({ratio:?}_f32)", paths.core))
        }
        Value::HexColor(_) => emit_color_expr(val, span, &paths.math),
        Value::Bool(b) => Ok(if *b {
            String::from("true")
        } else {
            String::from("false")
        }),
        Value::Ident(id) | Value::RustExpr(id) => Ok(id.clone()),
        Value::Tuple(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                parts.push(emit_value_as_rust(item, span, paths)?);
            }
            Ok(format!("({})", parts.join(", ")))
        }
    }
}

pub(super) fn emit_f32(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
        Value::Px(n) | Value::Number(n) => {
            let f = *n as f32;
            Ok(format!("{f:?}_f32"))
        }
        Value::Int(i) => {
            let f = *i as f32;
            Ok(format!("{f:?}_f32"))
        }
        Value::Ident(id) | Value::RustExpr(id) => Ok(id.clone()),
        other => Err(DslError::new(
            span.line,
            span.col,
            format!("expected pixel or numeric value (e.g. `5px`, `12.0`), got {other:?}"),
        )),
    }
}

pub(super) fn emit_prop_f32(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_f32(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be a static numeric/px value", prop.name),
        )),
    }
}

pub(super) fn emit_usize(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
        Value::Int(i) if *i >= 0 => Ok(format!("{i}_usize")),
        Value::Ident(id) | Value::RustExpr(id) => Ok(id.clone()),
        other => Err(DslError::new(
            span.line,
            span.col,
            format!("expected non-negative integer count, got {other:?}"),
        )),
    }
}

pub(super) fn emit_prop_usize(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_usize(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be an integer expression", prop.name),
        )),
    }
}

pub(super) fn emit_u16(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
        Value::Int(i) => {
            let u = (*i).clamp(1, 1000) as u16;
            Ok(format!("{u}_u16"))
        }
        Value::Number(n) | Value::Px(n) => {
            let u = (*n).clamp(1.0, 1000.0) as u16;
            Ok(format!("{u}_u16"))
        }
        Value::Ident(s) => match s.as_str() {
            "normal" => Ok(String::from("400_u16")),
            "medium" => Ok(String::from("500_u16")),
            "semibold" => Ok(String::from("600_u16")),
            "bold" => Ok(String::from("700_u16")),
            other => Ok(other.to_owned()),
        },
        Value::RustExpr(expr) => Ok(expr.clone()),
        other => Err(DslError::new(
            span.line,
            span.col,
            format!("expected font weight (`400`, `700`, `bold`), got {other:?}"),
        )),
    }
}

pub(super) fn emit_prop_u16(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_u16(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be a static weight", prop.name),
        )),
    }
}

pub(super) fn emit_anchor_placement(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => {
            let variant = match s.as_str() {
                "bottom" => "Bottom",
                "bottom_start" => "BottomStart",
                "bottom_end" => "BottomEnd",
                "top" => "Top",
                "top_start" => "TopStart",
                "top_end" => "TopEnd",
                "right" => "Right",
                "right_start" => "RightStart",
                "left" => "Left",
                "left_start" => "LeftStart",
                other => {
                    return Err(DslError::new(
                        prop.span.line,
                        prop.span.col,
                        format!(
                            "unknown popover placement `{other}` (expected top, bottom, left, right, bottom_start, bottom_end, top_start, top_end, right_start, left_start)"
                        ),
                    ));
                }
            };
            Ok(format!("{}::AnchorPlacement::{variant}", paths.core))
        }
        PropKind::Static(Value::RustExpr(expr)) => Ok(expr.clone()),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            "expected popover placement identifier",
        )),
    }
}

pub(super) fn emit_button_variant(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => {
            let variant = match s.as_str() {
                "primary" => "Primary",
                "secondary" => "Secondary",
                "ghost" => "Ghost",
                "danger" => "Danger",
                other => {
                    return Err(DslError::new(
                        prop.span.line,
                        prop.span.col,
                        format!(
                            "unknown button variant `{other}` (expected primary, secondary, ghost, danger)"
                        ),
                    ));
                }
            };
            Ok(format!("{}::ButtonVariant::{variant}", paths.ui))
        }
        PropKind::Static(Value::RustExpr(expr)) => Ok(expr.clone()),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            "expected button variant (`primary`, `secondary`, `ghost`, `danger`)",
        )),
    }
}

pub(super) fn emit_button_size(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => {
            let variant = match s.as_str() {
                "sm" => "Sm",
                "md" => "Md",
                "lg" => "Lg",
                other => {
                    return Err(DslError::new(
                        prop.span.line,
                        prop.span.col,
                        format!("unknown button size `{other}` (expected sm, md, lg)"),
                    ));
                }
            };
            Ok(format!("{}::ButtonSize::{variant}", paths.ui))
        }
        PropKind::Static(Value::RustExpr(expr)) => Ok(expr.clone()),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            "expected button size (`sm`, `md`, `lg`)",
        )),
    }
}

pub(super) fn split_reactive_border(
    expr: &str,
    span: SpanInfo,
) -> Result<Option<(String, String)>, DslError> {
    let trimmed = expr.trim();
    if let Some(inner) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
        && let Some((left, right)) = inner.split_once(',')
    {
        let width_val = crate::parser::parse_value(left.trim(), span)?;
        let w = emit_f32(&width_val, span)?;
        return Ok(Some((w, right.trim().to_owned())));
    }
    Ok(None)
}
