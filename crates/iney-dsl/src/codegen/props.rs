//! View property, bare flag shorthand, `$theme` promotion, and event lowering for `.iney` elements.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, Prop, PropKind, SpanInfo, Stmt, Value};
use crate::color::emit_color_expr;

use super::sugar::{RewriteMode, format_body_with_theme, rewrite_expr, value_contains_theme_token};
use super::values::{
    emit_anchor_placement, emit_event_unit_closure, emit_event_value_closure, emit_f32,
    emit_router_nav_closure, emit_typed_reactive_closure, emit_u16, emit_unit_block,
    emit_value_as_rust, extract_theme_expr, find_prop, split_reactive_border,
};
use super::{CratePaths, ReactiveForSpec, emit_child_stmts, emit_reactive_for_attach};

const TOOLTIP_PROPS: &[&str] = &["tooltip", "tooltip_shortcut", "tooltip_placement"];

pub(super) fn emit_with_props_and_children(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    emit_with_props_and_children_flags(base, elem, consumed, usize::MAX, paths)
}

pub(super) fn emit_with_props_and_children_flags(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    flag_start: usize,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let styled = emit_props_inner_flags(base, elem, consumed, flag_start, paths)?;
    let built = if elem.children.is_empty() {
        styled
    } else if elem.children.len() == 1
        && let Stmt::ReactiveFor {
            pat,
            iter,
            guard,
            children,
            empty,
            span,
        } = &elem.children[0]
    {
        // Sole `@for` child binds directly onto the container — zero extra wrapper node!
        let mut out = format!("{{ let mut __v = {styled}; ");
        emit_reactive_for_attach(
            "__v",
            &ReactiveForSpec {
                pat,
                iter,
                guard: guard.as_deref(),
                children,
                empty,
                span: *span,
            },
            &mut out,
            paths,
        )?;
        out.push_str("__v }");
        out
    } else {
        let mut out = format!("{{ let mut __v = {styled}; ");
        emit_child_stmts(&elem.children, "__v", &mut out, paths)?;
        out.push_str("__v }");
        out
    };
    wrap_tooltip_if_present(&built, elem, paths)
}

pub(super) fn emit_props_only(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    emit_props_only_flags(base, elem, consumed, usize::MAX, paths)
}

pub(super) fn emit_props_only_flags(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    flag_start: usize,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let styled = emit_props_inner_flags(base, elem, consumed, flag_start, paths)?;
    wrap_tooltip_if_present(&styled, elem, paths)
}

pub(super) fn emit_props_inner_flags(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    flag_start: usize,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let mut out = base.to_owned();
    if flag_start < elem.pos_args.len() {
        for arg in &elem.pos_args[flag_start..] {
            match arg {
                ArgExpr::Static(Value::Ident(flag)) => {
                    if consumed.contains(&flag.as_str()) {
                        continue;
                    }
                    apply_flag(&mut out, flag, elem.span, paths)?;
                }
                _ => {
                    return Err(DslError::new(
                        elem.span.line,
                        elem.span.col,
                        format!("unexpected extra positional argument on `{}`", elem.tag),
                    ));
                }
            }
        }
    }
    for prop in &elem.props {
        let name = prop.name.as_str();
        if consumed.contains(&name) || TOOLTIP_PROPS.contains(&name) {
            continue;
        }
        apply_prop(&mut out, prop, paths)?;
    }
    Ok(out)
}

fn apply_flag(
    out: &mut String,
    flag: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<(), DslError> {
    match flag {
        "center" => out.push_str(".align_center().justify_center()"),
        "grow" => out.push_str(".flex_grow(1.0_f32)"),
        "clip" => out.push_str(".clip()"),
        "wrap" => out.push_str(".flex_wrap()"),
        "full" => out.push_str(".w_full().h_full()"),
        "w_full" => out.push_str(".w_full()"),
        "h_full" => out.push_str(".h_full()"),
        "inert" => out.push_str(".inert(true)"),
        "mono" => out.push_str(".font_family(\"monospace\")"),
        "trim" => out.push_str(".trim_text_box()"),
        "nowrap" => {
            let _ = write!(out, ".text_wrap({}::TextWrap::NoWrap)", paths.text);
        }
        "ellipsis" => {
            let _ = write!(out, ".text_wrap({}::TextWrap::Ellipsis)", paths.text);
        }
        "balance" => {
            let _ = write!(out, ".text_wrap({}::TextWrap::Balance)", paths.text);
        }
        "bold" => out.push_str(".font_weight(700_u16)"),
        "semibold" => out.push_str(".font_weight(600_u16)"),
        "medium" => out.push_str(".font_weight(500_u16)"),
        "selectable" => out.push_str(".selectable()"),
        "non_selectable" => out.push_str(".non_selectable()"),
        "multiline" => out.push_str(".multiline(true)"),
        "muted" => out.push_str(".bind_text_color(move || __theme.get().text_muted)"),
        other => {
            return Err(DslError::new(
                span.line,
                span.col,
                format!(
                    "unknown flag `{other}` (supported: center, grow, clip, wrap, full, w_full, h_full, inert, mono, trim, nowrap, ellipsis, balance, bold, semibold, medium, muted, selectable, non_selectable, multiline)"
                ),
            ));
        }
    }
    Ok(())
}

/// Wraps `expr` in `iney_ui::with_tooltip_config` or `with_tooltip_reactive` when `tooltip = ...`
/// is present on `elem` (supporting optional `tooltip_shortcut` and `tooltip_placement`).
pub(super) fn wrap_tooltip_if_present(
    expr: &str,
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let Some(tip_prop) = find_prop(elem, "tooltip") else {
        if let Some(p) =
            find_prop(elem, "tooltip_shortcut").or_else(|| find_prop(elem, "tooltip_placement"))
        {
            return Err(DslError::new(
                p.span.line,
                p.span.col,
                format!(
                    "`{}` requires a `tooltip = ...` property on the same element",
                    p.name
                ),
            ));
        }
        return Ok(expr.to_owned());
    };

    let theme_expr = extract_theme_expr(elem, paths)?;
    let mut cfg = format!("{}::TooltipConfig::new()", paths.ui);
    if let Some(pl) = find_prop(elem, "tooltip_placement") {
        let pl_expr = emit_anchor_placement(pl, paths)?;
        let _ = write!(cfg, ".placement({pl_expr})");
    }
    if let Some(sc) = find_prop(elem, "tooltip_shortcut") {
        match &sc.kind {
            PropKind::Static(val) => {
                let sc_expr = emit_value_as_rust(val, sc.span, paths)?;
                let _ = write!(cfg, ".shortcut({sc_expr})");
            }
            _ => {
                return Err(DslError::new(
                    sc.span.line,
                    sc.span.col,
                    "`tooltip_shortcut` expects a string literal or expression",
                ));
            }
        }
    }

    match &tip_prop.kind {
        PropKind::Static(val) => {
            let tip_expr = emit_value_as_rust(val, tip_prop.span, paths)?;
            Ok(format!(
                "{}::with_tooltip_config({theme_expr}, {expr}, {tip_expr}, {cfg})",
                paths.ui
            ))
        }
        PropKind::Reactive(re_expr) => {
            let closure = emit_typed_reactive_closure(
                re_expr,
                "::std::string::String",
                false,
                tip_prop.span,
                paths,
            )?;
            Ok(format!(
                "{}::with_tooltip_reactive({theme_expr}, {expr}, {closure}, {cfg})",
                paths.ui
            ))
        }
        PropKind::EventShort { .. } => Err(DslError::new(
            tip_prop.span.line,
            tip_prop.span.col,
            "`tooltip` cannot be an event handler",
        )),
    }
}

#[allow(clippy::too_many_lines)]
fn apply_prop(out: &mut String, prop: &Prop, paths: &CratePaths) -> Result<(), DslError> {
    let name = prop.name.as_str();
    match &prop.kind {
        PropKind::EventShort { params, body } => match name {
            "click" => {
                let cl = emit_event_unit_closure(&[], body, prop.span, paths)?;
                let _ = write!(out, ".on_click({cl})");
                Ok(())
            }
            "double_click" => {
                let cl = emit_event_unit_closure(&[], body, prop.span, paths)?;
                let _ = write!(out, ".on_double_click({cl})");
                Ok(())
            }
            "click_async" => {
                let res = rewrite_expr(body, RewriteMode::Event, false, &[], prop.span, paths)?;
                let blk = emit_unit_block(&format_body_with_theme(&res, RewriteMode::Event));
                let cl = paths.wrap_closure(&format!("move || async move {blk}"), &res.code, &[]);
                let _ = write!(out, ".on_click_async({cl})");
                Ok(())
            }
            "nav" => {
                let nav = emit_router_nav_closure(body, false, paths);
                let _ = write!(out, ".on_click({nav})");
                Ok(())
            }
            "replace" => {
                let nav = emit_router_nav_closure(body, true, paths);
                let _ = write!(out, ".on_click({nav})");
                Ok(())
            }
            "hover" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_hover({cl})");
                Ok(())
            }
            "focus" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_focus({cl})");
                Ok(())
            }
            "change" | "text_change" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_text_change({cl})");
                Ok(())
            }
            "submit" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_submit({cl})");
                Ok(())
            }
            "submit_async" => {
                let p = params.first().map_or("_", String::as_str);
                let res = rewrite_expr(body, RewriteMode::Event, false, &[p], prop.span, paths)?;
                let blk = emit_unit_block(&format_body_with_theme(&res, RewriteMode::Event));
                let cl = paths.wrap_closure(
                    &format!("move |{p}: String| async move {blk}"),
                    &res.code,
                    &[p],
                );
                let _ = write!(out, ".on_submit_async({cl})");
                Ok(())
            }
            "blur" => {
                let cl = emit_event_unit_closure(&[], body, prop.span, paths)?;
                let _ = write!(out, ".on_blur({cl})");
                Ok(())
            }
            "dismiss" => {
                let cl = emit_event_unit_closure(&[], body, prop.span, paths)?;
                let _ = write!(out, ".on_dismiss({cl})");
                Ok(())
            }
            "key" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl = emit_event_value_closure(&[p0, p1], body, prop.span, paths)?;
                let _ = write!(out, ".on_key({cl})");
                Ok(())
            }
            "key_event" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl = emit_event_value_closure(&[p0, p1], body, prop.span, paths)?;
                let _ = write!(out, ".on_key_event({cl})");
                Ok(())
            }
            "shortcut" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl = emit_event_value_closure(&[p0, p1], body, prop.span, paths)?;
                let _ = write!(out, ".on_shortcut({cl})");
                Ok(())
            }
            "pointer_event" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_pointer_event({cl})");
                Ok(())
            }
            "paste" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_value_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_paste({cl})");
                Ok(())
            }
            "ime" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_ime({cl})");
                Ok(())
            }
            "wheel" | "wheel_event" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_value_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_wheel_event({cl})");
                Ok(())
            }
            "file_drop" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p0, p1], body, prop.span, paths)?;
                let _ = write!(out, ".on_file_drop({cl})");
                Ok(())
            }
            "layout_size" => {
                let p = params.first().map_or("_", String::as_str);
                let cl = emit_event_unit_closure(&[p], body, prop.span, paths)?;
                let _ = write!(out, ".on_layout_size({cl})");
                Ok(())
            }
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!(
                    "unknown short event `@{other}` (supported: @click, @double_click, @click_async, @nav, @replace, @hover, @focus, @change, @submit, @submit_async, @blur, @dismiss, @key, @key_event, @shortcut, @pointer_event, @paste, @ime, @wheel, @file_drop, @layout_size)"
                ),
            )),
        },

        PropKind::Reactive(expr) => {
            let color_ty = format!("{}::Color", paths.math);
            match name {
                "bg" => {
                    let cl = emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                    let _ = write!(out, ".bind_bg({cl})");
                    Ok(())
                }
                "hover_bg" => {
                    let cl = emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                    let _ = write!(out, ".bind_hover_bg({cl})");
                    Ok(())
                }
                "active_bg" => {
                    let cl = emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                    let _ = write!(out, ".bind_active_bg({cl})");
                    Ok(())
                }
                "color" => {
                    let cl = emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                    let _ = write!(out, ".bind_text_color({cl})");
                    Ok(())
                }
                "focus_ring" => {
                    let cl = emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                    let _ = write!(out, ".bind_focus_ring({cl})");
                    Ok(())
                }
                "opacity" => {
                    let cl = emit_typed_reactive_closure(expr, "f32", false, prop.span, paths)?;
                    let _ = write!(out, ".bind_opacity({cl})");
                    Ok(())
                }
                "transform" => {
                    let ty = format!("{}::Transform2D", paths.math);
                    let cl = emit_typed_reactive_closure(expr, &ty, false, prop.span, paths)?;
                    let _ = write!(out, ".bind_transform({cl})");
                    Ok(())
                }
                "visible" => {
                    let cl = emit_typed_reactive_closure(expr, "bool", false, prop.span, paths)?;
                    let _ = write!(out, ".visible_when({cl})");
                    Ok(())
                }
                "disabled" => {
                    let cl = emit_typed_reactive_closure(expr, "bool", false, prop.span, paths)?;
                    let _ = write!(out, ".bind_disabled({cl})");
                    Ok(())
                }
                "cursor" => {
                    let ty = format!("{}::CursorShape", paths.platform);
                    let cl = emit_typed_reactive_closure(expr, &ty, false, prop.span, paths)?;
                    let _ = write!(out, ".bind_cursor({cl})");
                    Ok(())
                }
                "w" | "width" => {
                    let ty = format!("{}::Length", paths.core);
                    let cl = emit_typed_reactive_closure(expr, &ty, false, prop.span, paths)?;
                    let _ = write!(out, ".bind_width({cl})");
                    Ok(())
                }
                "h" | "height" => {
                    let ty = format!("{}::Length", paths.core);
                    let cl = emit_typed_reactive_closure(expr, &ty, false, prop.span, paths)?;
                    let _ = write!(out, ".bind_height({cl})");
                    Ok(())
                }
                "border" => {
                    if let Some((w_expr, c_expr)) = split_reactive_border(expr, prop.span)? {
                        let cl = emit_typed_reactive_closure(
                            &c_expr, &color_ty, true, prop.span, paths,
                        )?;
                        let _ = write!(out, ".bind_border({w_expr}, {cl})");
                    } else {
                        let cl =
                            emit_typed_reactive_closure(expr, &color_ty, true, prop.span, paths)?;
                        let _ = write!(out, ".bind_border(1.0_f32, {cl})");
                    }
                    Ok(())
                }
                "text" => {
                    let closure = emit_typed_reactive_closure(
                        expr,
                        "::std::string::String",
                        false,
                        prop.span,
                        paths,
                    )?;
                    let _ = write!(out, ".bind_text({closure})");
                    Ok(())
                }
                other => Err(DslError::new(
                    prop.span.line,
                    prop.span.col,
                    format!("property `{other}` does not support `@` reactive binding"),
                )),
            }
        }

        PropKind::Static(val) => apply_static_prop(out, name, val, prop.span, paths),
    }
}

/// Helper: emits a reactive color closure for a static prop that contains `$theme` tokens
/// (e.g. `bg = $surface`, `bg = $accent.with_alpha(0.20)`).
pub(super) fn try_emit_theme_color_closure(
    val: &Value,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<Option<String>, DslError> {
    if !value_contains_theme_token(val) {
        return Ok(None);
    }
    let Value::RustExpr(expr) = val else {
        return Ok(None);
    };
    let color_ty = format!("{}::Color", paths.math);
    let cl = emit_typed_reactive_closure(expr, &color_ty, true, span, paths)?;
    Ok(Some(cl))
}

#[allow(clippy::too_many_lines)]
fn apply_static_prop(
    out: &mut String,
    name: &str,
    val: &Value,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<(), DslError> {
    match name {
        // ---- Dimensions ----
        "w" | "width" => match val {
            Value::Percent(pct) if (*pct - 100.0).abs() < 1e-4 => out.push_str(".w_full()"),
            Value::Percent(pct) => {
                let ratio = (*pct / 100.0) as f32;
                let _ = write!(out, ".w_percent({ratio:?}_f32)");
            }
            Value::Ident(id) if id == "full" => out.push_str(".w_full()"),
            _ => {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".w({f})");
            }
        },
        "h" | "height" => match val {
            Value::Percent(pct) if (*pct - 100.0).abs() < 1e-4 => out.push_str(".h_full()"),
            Value::Percent(pct) => {
                let ratio = (*pct / 100.0) as f32;
                let _ = write!(out, ".h_percent({ratio:?}_f32)");
            }
            Value::Ident(id) if id == "full" => out.push_str(".h_full()"),
            _ => {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".h({f})");
            }
        },
        "size" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".w({f}).h({f})");
        }
        "min_w" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".min_w({f})");
        }
        "max_w" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".max_w({f})");
        }
        "min_h" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".min_h({f})");
        }
        "max_h" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".max_h({f})");
        }
        "full" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".w_full().h_full()");
            }
        }
        "center" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".align_center().justify_center()");
            }
        }

        // ---- Spacing ----
        "p" | "padding" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let v = emit_f32(&items[0], span)?;
                let h = emit_f32(&items[1], span)?;
                let _ = write!(out, ".py({v}).px({h})");
            }
            Value::Tuple(items) if items.len() == 4 => {
                let t = emit_f32(&items[0], span)?;
                let r = emit_f32(&items[1], span)?;
                let b = emit_f32(&items[2], span)?;
                let l = emit_f32(&items[3], span)?;
                let _ = write!(
                    out,
                    ".padding({}::Edges::new({t}, {r}, {b}, {l}))",
                    paths.math
                );
            }
            _ => {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".p({f})");
            }
        },
        "px" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".px({f})");
        }
        "py" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".py({f})");
        }
        "m" | "margin" => emit_edges_prop(out, "margin", val, span, paths)?,
        "hit_slop" => emit_edges_prop(out, "hit_slop", val, span, paths)?,
        "gap" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".gap({f})");
        }

        // ---- Flex & Grid ----
        "grow" | "flex_grow" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".flex_grow({f})");
        }
        "wrap" | "flex_wrap" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".flex_wrap()");
            }
        }
        "align" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "start" => "Start",
                    "center" => "Center",
                    "end" => "End",
                    "stretch" => "Stretch",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `align = {s}` (expected start, center, end, stretch)"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `align`",
                    ));
                }
            };
            let _ = write!(out, ".align({}::Align::{variant})", paths.core);
        }
        "justify" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "start" => "Start",
                    "center" => "Center",
                    "end" => "End",
                    "between" | "space_between" => "SpaceBetween",
                    "around" | "space_around" => "SpaceAround",
                    "evenly" | "space_evenly" => "SpaceEvenly",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `justify = {s}`"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `justify`",
                    ));
                }
            };
            let _ = write!(out, ".justify({}::Justify::{variant})", paths.core);
        }
        "auto_fit" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".grid_auto_fit({f})");
        }
        "clip" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".clip()");
            }
        }
        "overflow" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "visible" => "Visible",
                    "clip" | "hidden" => "Clip",
                    "scroll_y" => "ScrollY",
                    "scroll_x" => "ScrollX",
                    "scroll" | "scroll_both" => "ScrollBoth",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `overflow = {s}`"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `overflow`",
                    ));
                }
            };
            let _ = write!(out, ".overflow({}::Overflow::{variant})", paths.core);
        }

        // ---- Colors & Decoration (auto-promotes `$theme` tokens to reactive bindings!) ----
        "bg" => {
            if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                let _ = write!(out, ".bind_bg({cl})");
            } else {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".bg({c})");
            }
        }
        "hover_bg" => {
            if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                let _ = write!(out, ".bind_hover_bg({cl})");
            } else {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".hover_bg({c})");
            }
        }
        "active_bg" => {
            if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                let _ = write!(out, ".bind_active_bg({cl})");
            } else {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".active_bg({c})");
            }
        }
        "color" => {
            if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                let _ = write!(out, ".bind_text_color({cl})");
            } else {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".text_color({c})");
            }
        }
        "muted" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".bind_text_color(move || __theme.get().text_muted)");
            }
        }
        "focus_ring" => {
            if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                let _ = write!(out, ".bind_focus_ring({cl})");
            } else {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".focus_ring({c})");
            }
        }
        "border" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let w = emit_f32(&items[0], span)?;
                if let Some(cl) = try_emit_theme_color_closure(&items[1], span, paths)? {
                    let _ = write!(out, ".bind_border({w}, {cl})");
                } else {
                    let c = emit_color_expr(&items[1], span, &paths.math)?;
                    let _ = write!(out, ".border({w}, {c})");
                }
            }
            _ => {
                if let Some(cl) = try_emit_theme_color_closure(val, span, paths)? {
                    let _ = write!(out, ".bind_border(1.0_f32, {cl})");
                } else {
                    let c = emit_color_expr(val, span, &paths.math)?;
                    let _ = write!(out, ".border(1.0_f32, {c})");
                }
            }
        },
        "rounded" | "radius" => {
            if value_contains_theme_token(val)
                && let Value::RustExpr(expr) = val
            {
                let res = rewrite_expr(expr, RewriteMode::Event, false, &[], span, paths)?;
                let body = format_body_with_theme(&res, RewriteMode::Event);
                let _ = write!(out, ".rounded({{ {body} }})");
            } else {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".rounded({f})");
            }
        }
        "shadow" => match val {
            Value::Tuple(items) if items.len() == 3 => {
                let blur = emit_f32(&items[0], span)?;
                let offset = emit_f32(&items[1], span)?;
                let c = emit_color_expr(&items[2], span, &paths.math)?;
                let _ = write!(out, ".shadow({blur}, {offset}, {c})");
            }
            _ => {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    "`shadow` expects `(blur_px, offset_y_px, color)` e.g. `shadow = (20px, 8px, #00000066)`",
                ));
            }
        },
        "opacity" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".opacity({f})");
        }
        "visible" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".visible({expr})");
        }
        "inert" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".inert({expr})");
        }
        "cursor" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "default" => "Default",
                    "pointer" => "Pointer",
                    "text" => "Text",
                    "grab" => "Grab",
                    "grabbing" => "Grabbing",
                    "ew_resize" => "EwResize",
                    "ns_resize" => "NsResize",
                    "nwse_resize" => "NwseResize",
                    "nesw_resize" => "NeswResize",
                    "move" => "Move",
                    "not_allowed" => "NotAllowed",
                    "wait" => "Wait",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `cursor = {s}`"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `cursor`",
                    ));
                }
            };
            let _ = write!(out, ".cursor({}::CursorShape::{variant})", paths.platform);
        }

        // ---- Typography ----
        "font_size" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".font_size({f})");
        }
        "font_weight" | "weight" => {
            let w = emit_u16(val, span)?;
            let _ = write!(out, ".font_weight({w})");
        }
        "font_family" | "family" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".font_family({expr})");
        }
        "line_height" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".line_height({f})");
        }
        "text_wrap" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "wrap" => "Wrap",
                    "nowrap" => "NoWrap",
                    "balance" => "Balance",
                    "pretty" => "Pretty",
                    "ellipsis" => "Ellipsis",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `text_wrap = {s}`"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `text_wrap`",
                    ));
                }
            };
            let _ = write!(out, ".text_wrap({}::TextWrap::{variant})", paths.text);
        }
        "text_align" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "start" | "left" => "Start",
                    "center" => "Center",
                    "end" | "right" => "End",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `text_align = {s}` (expected start, center, end)"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected identifier for `text_align`",
                    ));
                }
            };
            let _ = write!(out, ".text_align({}::TextAlign::{variant})", paths.text);
        }
        "trim_text_box" | "trim" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".trim_text_box()");
            }
        }
        "selectable" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".selectable()");
            } else if matches!(val, Value::Bool(false)) {
                out.push_str(".non_selectable()");
            }
        }
        "multiline" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".multiline({expr})");
        }

        // ---- Accessibility & Events (direct handler functions/closures) ----
        "role" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "button" => "Button",
                    "link" => "Link",
                    "dialog" => "Dialog",
                    "alert_dialog" => "AlertDialog",
                    "menu" => "Menu",
                    "menu_item" => "MenuItem",
                    "list" => "List",
                    "list_item" => "ListItem",
                    "tab" => "Tab",
                    "tab_list" => "TabList",
                    "tab_panel" => "TabPanel",
                    "tooltip" => "Tooltip",
                    "header" => "Header",
                    "footer" => "Footer",
                    "navigation" => "Navigation",
                    "main" => "Main",
                    "tree" => "Tree",
                    "tree_item" => "TreeItem",
                    "text_input" => "TextInput",
                    "checkbox" => "Checkbox",
                    "switch" => "Switch",
                    "slider" => "Slider",
                    "progress_bar" => "ProgressBar",
                    "image" => "Image",
                    "video" => "Video",
                    "table" => "Table",
                    "separator" => "Separator",
                    "generic" => "Generic",
                    _ => {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("invalid `role = {s}`"),
                        ));
                    }
                },
                _ => {
                    return Err(DslError::new(span.line, span.col, "expected role ident"));
                }
            };
            let _ = write!(out, ".role({}::Role::{variant})", paths.core);
        }
        "aria_label" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".aria_label({expr})");
        }
        "focusable" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".focusable({expr})");
        }
        "focus_handle" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".focus_handle({expr})");
        }
        "disabled" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".disabled({expr})");
        }
        "on_click" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_click({expr})");
        }
        "on_double_click" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_double_click({expr})");
        }
        "on_click_async" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_click_async({expr})");
        }
        "on_hover" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_hover({expr})");
        }
        "on_focus" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_focus({expr})");
        }
        "on_text_change" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_text_change({expr})");
        }
        "on_submit" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_submit({expr})");
        }
        "on_submit_async" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_submit_async({expr})");
        }
        "on_blur" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_blur({expr})");
        }
        "on_dismiss" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_dismiss({expr})");
        }
        "on_key" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_key({expr})");
        }
        "on_key_event" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_key_event({expr})");
        }
        "on_shortcut" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_shortcut({expr})");
        }
        "on_pointer_event" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_pointer_event({expr})");
        }
        "on_paste" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_paste({expr})");
        }
        "on_ime" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_ime({expr})");
        }
        "on_wheel" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_wheel({expr})");
        }
        "on_wheel_event" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_wheel_event({expr})");
        }
        "on_file_drop" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_file_drop({expr})");
        }
        "on_layout_size" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_layout_size({expr})");
        }
        other => {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("unknown property `{other}`"),
            ));
        }
    }
    Ok(())
}

fn emit_edges_prop(
    out: &mut String,
    method: &str,
    val: &Value,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<(), DslError> {
    match val {
        Value::Tuple(items) if items.len() == 2 => {
            let v = emit_f32(&items[0], span)?;
            let h = emit_f32(&items[1], span)?;
            let _ = write!(out, ".{method}({}::Edges::symmetric({v}, {h}))", paths.math);
        }
        Value::Tuple(items) if items.len() == 4 => {
            let t = emit_f32(&items[0], span)?;
            let r = emit_f32(&items[1], span)?;
            let b = emit_f32(&items[2], span)?;
            let l = emit_f32(&items[3], span)?;
            let _ = write!(
                out,
                ".{method}({}::Edges::new({t}, {r}, {b}, {l}))",
                paths.math
            );
        }
        _ => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".{method}({}::Edges::all({f}))", paths.math);
        }
    }
    Ok(())
}
