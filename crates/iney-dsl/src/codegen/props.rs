//! View property & event lowering for `.iney` elements.

use std::fmt::Write as _;

use crate::ast::{DslError, ElementNode, Prop, PropKind, SpanInfo, Value};
use crate::color::emit_color_expr;

use super::values::{
    emit_anchor_placement, emit_f32, emit_reactive_closure, emit_router_nav_closure, emit_u16,
    emit_unit_block, emit_value_as_rust, extract_theme_expr, find_prop, split_reactive_border,
};
use super::{CratePaths, emit_child_stmts};

const TOOLTIP_PROPS: &[&str] = &["tooltip", "tooltip_shortcut", "tooltip_placement"];

pub(super) fn emit_with_props_and_children(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    let styled = emit_props_inner(base, elem, consumed, paths)?;
    let built = if elem.children.is_empty() {
        styled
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
    let styled = emit_props_inner(base, elem, consumed, paths)?;
    wrap_tooltip_if_present(&styled, elem, paths)
}

pub(super) fn emit_props_inner(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    let mut out = base.to_owned();
    for prop in &elem.props {
        let name = prop.name.as_str();
        if consumed.contains(&name) || TOOLTIP_PROPS.contains(&name) {
            continue;
        }
        apply_prop(&mut out, prop, paths)?;
    }
    Ok(out)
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
            let closure = emit_reactive_closure(re_expr, tip_prop.span, paths)?;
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

fn apply_prop(out: &mut String, prop: &Prop, paths: &CratePaths) -> Result<(), DslError> {
    let name = prop.name.as_str();
    match &prop.kind {
        PropKind::EventShort { params, body } => match name {
            "click" => {
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move || {blk}"), body, &[]);
                let _ = write!(out, ".on_click({cl})");
                Ok(())
            }
            "click_async" => {
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move || async move {blk}"), body, &[]);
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
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move |{p}| {blk}"), body, &[p]);
                let _ = write!(out, ".on_hover({cl})");
                Ok(())
            }
            "change" | "text_change" => {
                let p = params.first().map_or("_", String::as_str);
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move |{p}| {blk}"), body, &[p]);
                let _ = write!(out, ".on_text_change({cl})");
                Ok(())
            }
            "submit" => {
                let p = params.first().map_or("_", String::as_str);
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move |{p}| {blk}"), body, &[p]);
                let _ = write!(out, ".on_submit({cl})");
                Ok(())
            }
            "submit_async" => {
                let p = params.first().map_or("_", String::as_str);
                let blk = emit_unit_block(body);
                let cl =
                    paths.wrap_closure(&format!("move |{p}: String| async move {blk}"), body, &[p]);
                let _ = write!(out, ".on_submit_async({cl})");
                Ok(())
            }
            "blur" => {
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move || {blk}"), body, &[]);
                let _ = write!(out, ".on_blur({cl})");
                Ok(())
            }
            "dismiss" => {
                let blk = emit_unit_block(body);
                let cl = paths.wrap_closure(&format!("move || {blk}"), body, &[]);
                let _ = write!(out, ".on_dismiss({cl})");
                Ok(())
            }
            "key" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl =
                    paths.wrap_closure(&format!("move |{p0}, {p1}| {{ {body} }}"), body, &[p0, p1]);
                let _ = write!(out, ".on_key({cl})");
                Ok(())
            }
            "shortcut" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let cl =
                    paths.wrap_closure(&format!("move |{p0}, {p1}| {{ {body} }}"), body, &[p0, p1]);
                let _ = write!(out, ".on_shortcut({cl})");
                Ok(())
            }
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!(
                    "unknown short event `@{other}` (supported: @click, @click_async, @nav, @replace, @hover, @change, @submit, @submit_async, @blur, @dismiss, @key, @shortcut)"
                ),
            )),
        },

        PropKind::Reactive(expr) => match name {
            "bg" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_bg({cl})");
                Ok(())
            }
            "hover_bg" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_hover_bg({cl})");
                Ok(())
            }
            "active_bg" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_active_bg({cl})");
                Ok(())
            }
            "color" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_text_color({cl})");
                Ok(())
            }
            "focus_ring" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_focus_ring({cl})");
                Ok(())
            }
            "opacity" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_opacity({cl})");
                Ok(())
            }
            "transform" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_transform({cl})");
                Ok(())
            }
            "visible" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".visible_when({cl})");
                Ok(())
            }
            "disabled" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_disabled({cl})");
                Ok(())
            }
            "cursor" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_cursor({cl})");
                Ok(())
            }
            "w" | "width" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_width({cl})");
                Ok(())
            }
            "h" | "height" => {
                let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                let _ = write!(out, ".bind_height({cl})");
                Ok(())
            }
            "border" => {
                if let Some((w_expr, c_expr)) = split_reactive_border(expr, prop.span)? {
                    let cl = paths.wrap_closure(&format!("move || {{ {c_expr} }}"), &c_expr, &[]);
                    let _ = write!(out, ".bind_border({w_expr}, {cl})");
                } else {
                    let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                    let _ = write!(out, ".bind_border(1.0_f32, {cl})");
                }
                Ok(())
            }
            "text" => {
                let closure = emit_reactive_closure(expr, prop.span, paths)?;
                let _ = write!(out, ".bind_text({closure})");
                Ok(())
            }
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!("property `{other}` does not support `@` reactive binding"),
            )),
        },

        PropKind::Static(val) => apply_static_prop(out, name, val, prop.span, paths),
    }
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

        // ---- Colors & Decoration ----
        "bg" => {
            let c = emit_color_expr(val, span, &paths.math)?;
            let _ = write!(out, ".bg({c})");
        }
        "hover_bg" => {
            let c = emit_color_expr(val, span, &paths.math)?;
            let _ = write!(out, ".hover_bg({c})");
        }
        "active_bg" => {
            let c = emit_color_expr(val, span, &paths.math)?;
            let _ = write!(out, ".active_bg({c})");
        }
        "color" => {
            let c = emit_color_expr(val, span, &paths.math)?;
            let _ = write!(out, ".text_color({c})");
        }
        "focus_ring" => {
            let c = emit_color_expr(val, span, &paths.math)?;
            let _ = write!(out, ".focus_ring({c})");
        }
        "border" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let w = emit_f32(&items[0], span)?;
                let c = emit_color_expr(&items[1], span, &paths.math)?;
                let _ = write!(out, ".border({w}, {c})");
            }
            _ => {
                let c = emit_color_expr(val, span, &paths.math)?;
                let _ = write!(out, ".border(1.0_f32, {c})");
            }
        },
        "rounded" | "radius" => {
            let f = emit_f32(val, span)?;
            let _ = write!(out, ".rounded({f})");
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
        "font_weight" => {
            let w = emit_u16(val, span)?;
            let _ = write!(out, ".font_weight({w})");
        }
        "font_family" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".font_family({expr})");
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
        "trim_text_box" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".trim_text_box()");
            }
        }

        // ---- Accessibility & Events (direct handler functions/closures) ----
        "role" => {
            let variant = match val {
                Value::Ident(s) => match s.as_str() {
                    "button" => "Button",
                    "link" => "Link",
                    "dialog" => "Dialog",
                    "menu" => "Menu",
                    "list" => "List",
                    "list_item" => "ListItem",
                    "tab" => "Tab",
                    "tab_list" => "TabList",
                    "tooltip" => "Tooltip",
                    "header" => "Header",
                    "footer" => "Footer",
                    "navigation" => "Navigation",
                    "main" => "Main",
                    "tree" => "Tree",
                    "tree_item" => "TreeItem",
                    "text_input" => "TextInput",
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
        "on_click_async" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_click_async({expr})");
        }
        "on_hover" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_hover({expr})");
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
        "on_shortcut" => {
            let expr = emit_value_as_rust(val, span, paths)?;
            let _ = write!(out, ".on_shortcut({expr})");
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
