//! Static custom component codegen (`#[component]`, `include_component!`, named props, slots).

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, PropKind, Stmt};

use super::props::emit_with_props_and_children;
use super::values::{
    emit_event_unit_closure, emit_reactive_closure, emit_router_nav_closure, emit_value_as_rust,
};
use super::{CratePaths, emit_child_stmts, emit_root_stmt};

fn is_pascal_case_tag(tag: &str) -> bool {
    tag.rsplit("::")
        .next()
        .and_then(|seg| seg.chars().next())
        .is_some_and(|ch| ch.is_ascii_uppercase())
}

pub(super) fn emit_custom_component(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let has_slots = elem.children.iter().any(|c| matches!(c, Stmt::Slot { .. }));
    let has_custom_props = elem
        .props
        .iter()
        .any(|p| !is_standard_view_prop(&p.name, &p.kind));
    let use_builder = is_pascal_case_tag(&elem.tag) || has_slots || has_custom_props;

    if !use_builder {
        // Legacy positional function component (`custom_pill("Zero-Cost", #22c55e, rounded = 999px)`).
        let mut args = Vec::with_capacity(elem.pos_args.len());
        for arg in &elem.pos_args {
            match arg {
                ArgExpr::Static(val) => args.push(emit_value_as_rust(val, elem.span, paths)?),
                ArgExpr::Reactive(expr) => {
                    args.push(emit_reactive_closure(expr, elem.span, paths)?);
                }
            }
        }
        let base = format!(
            "{}::Component::render({}({}))",
            paths.core,
            elem.tag,
            args.join(", ")
        );
        return emit_with_props_and_children(&base, elem, &[], paths);
    }

    // Builder / `#[component]` static protocol (zero boxing, zero VDOM).
    let mut base = if elem.pos_args.is_empty() {
        format!("{}::builder()", elem.tag)
    } else {
        let mut args = Vec::with_capacity(elem.pos_args.len());
        for arg in &elem.pos_args {
            match arg {
                ArgExpr::Static(val) => args.push(emit_value_as_rust(val, elem.span, paths)?),
                ArgExpr::Reactive(expr) => {
                    args.push(emit_reactive_closure(expr, elem.span, paths)?);
                }
            }
        }
        format!("{}::new({})", elem.tag, args.join(", "))
    };

    for prop in &elem.props {
        match &prop.kind {
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, prop.span, paths)?;
                let _ = write!(base, ".{}({expr})", prop.name);
            }
            PropKind::Reactive(expr) => {
                let closure = emit_reactive_closure(expr, prop.span, paths)?;
                let _ = write!(base, ".{}({closure})", prop.name);
            }
            PropKind::EventShort { params, body } => {
                if prop.name == "nav" {
                    let nav = emit_router_nav_closure(body, false, paths);
                    let _ = write!(base, ".on_click({nav})");
                } else if prop.name == "replace" {
                    let nav = emit_router_nav_closure(body, true, paths);
                    let _ = write!(base, ".on_click({nav})");
                } else {
                    let method = if prop.name.starts_with("on_") {
                        prop.name.clone()
                    } else {
                        format!("on_{}", prop.name)
                    };
                    let p_refs: Vec<&str> = params.iter().map(String::as_str).collect();
                    let cl = emit_event_unit_closure(&p_refs, body, prop.span, paths)?;
                    let _ = write!(base, ".{method}({cl})");
                }
            }
        }
    }

    // Separate named `slot <name>` blocks from default children.
    let mut default_children = Vec::new();
    for child in &elem.children {
        if let Stmt::Slot {
            name,
            children,
            span,
        } = child
        {
            if children.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("`slot {name}` must contain at least one indented child"),
                ));
            }
            let slot_view = if children.len() == 1
                && matches!(
                    children[0],
                    Stmt::Element(_)
                        | Stmt::ViewExpr { .. }
                        | Stmt::When { .. }
                        | Stmt::ReactiveIf { .. }
                        | Stmt::ReactiveMatch { .. }
                ) {
                emit_root_stmt(&children[0], paths)?
            } else {
                let mut sb = format!("{{ let mut __slot = {}::col().w_full(); ", paths.core);
                emit_child_stmts(children, "__slot", &mut sb, paths)?;
                sb.push_str("__slot }");
                sb
            };
            let _ = write!(base, ".{name}({slot_view})");
        } else {
            default_children.push(child.clone());
        }
    }

    if default_children.is_empty() {
        return Ok(format!("{}::Component::render({base})", paths.core));
    }

    let mut out = format!("{{ let mut __c = {base}; ");
    emit_child_stmts(&default_children, "__c", &mut out, paths)?;
    let _ = write!(out, "{}::Component::render(__c) }}", paths.core);
    Ok(out)
}

fn is_standard_view_prop(name: &str, kind: &PropKind) -> bool {
    match kind {
        PropKind::EventShort { .. } => matches!(
            name,
            "click"
                | "double_click"
                | "click_async"
                | "hover"
                | "focus"
                | "change"
                | "text_change"
                | "submit"
                | "submit_async"
                | "blur"
                | "dismiss"
                | "key"
                | "key_event"
                | "shortcut"
                | "pointer_event"
                | "paste"
                | "ime"
                | "wheel"
                | "wheel_event"
                | "file_drop"
                | "layout_size"
                | "nav"
                | "replace"
        ),
        PropKind::Reactive(_) => matches!(
            name,
            "bg" | "hover_bg"
                | "active_bg"
                | "color"
                | "focus_ring"
                | "opacity"
                | "transform"
                | "visible"
                | "disabled"
                | "cursor"
                | "w"
                | "width"
                | "h"
                | "height"
                | "border"
                | "text"
        ),
        PropKind::Static(_) => matches!(
            name,
            "w" | "width"
                | "h"
                | "height"
                | "size"
                | "min_w"
                | "max_w"
                | "min_h"
                | "max_h"
                | "full"
                | "center"
                | "p"
                | "padding"
                | "px"
                | "py"
                | "m"
                | "margin"
                | "hit_slop"
                | "gap"
                | "grow"
                | "flex_grow"
                | "wrap"
                | "flex_wrap"
                | "align"
                | "justify"
                | "auto_fit"
                | "clip"
                | "overflow"
                | "bg"
                | "hover_bg"
                | "active_bg"
                | "color"
                | "muted"
                | "focus_ring"
                | "border"
                | "rounded"
                | "radius"
                | "shadow"
                | "opacity"
                | "visible"
                | "inert"
                | "cursor"
                | "font_size"
                | "font_weight"
                | "weight"
                | "font_family"
                | "family"
                | "line_height"
                | "text_wrap"
                | "text_align"
                | "trim_text_box"
                | "trim"
                | "selectable"
                | "multiline"
                | "role"
                | "aria_label"
                | "focusable"
                | "focus_handle"
                | "disabled"
                | "on_click"
                | "on_double_click"
                | "on_click_async"
                | "on_hover"
                | "on_focus"
                | "on_text_change"
                | "on_submit"
                | "on_submit_async"
                | "on_blur"
                | "on_dismiss"
                | "on_key"
                | "on_key_event"
                | "on_shortcut"
                | "on_pointer_event"
                | "on_paste"
                | "on_ime"
                | "on_wheel"
                | "on_wheel_event"
                | "on_file_drop"
                | "on_layout_size"
        ),
    }
}
