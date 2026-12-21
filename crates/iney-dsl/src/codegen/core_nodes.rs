//! Core `iney-core` primitive emitters (`text`, `text_input`, `image`, `virtual_list`,
//! `modal`, `popover`) — emit zero `iney-ui` references.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, PropKind};
use crate::color::emit_color_expr;

use super::CratePaths;
use super::props::emit_with_props_and_children;
use super::values::{
    emit_anchor_placement, emit_arg_static, emit_f32, emit_prop_f32, emit_prop_static_expr,
    emit_prop_usize, emit_reactive_closure, emit_usize, emit_value_as_rust, find_prop,
};

pub(super) fn emit_text(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let base = match elem.pos_args.first() {
        Some(ArgExpr::Static(val)) => {
            let expr = emit_value_as_rust(val, elem.span, paths)?;
            format!("{}::text({expr})", paths.core)
        }
        Some(ArgExpr::Reactive(expr)) => {
            let closure = emit_reactive_closure(expr, elem.span, paths)?;
            format!("{}::text_reactive({closure})", paths.core)
        }
        None => {
            if let Some(p) = find_prop(elem, "value").or_else(|| find_prop(elem, "text")) {
                match &p.kind {
                    PropKind::Static(val) => {
                        let expr = emit_value_as_rust(val, p.span, paths)?;
                        format!("{}::text({expr})", paths.core)
                    }
                    PropKind::Reactive(expr) => {
                        let closure = emit_reactive_closure(expr, p.span, paths)?;
                        format!("{}::text_reactive({closure})", paths.core)
                    }
                    PropKind::EventShort { .. } => {
                        return Err(DslError::new(
                            p.span.line,
                            p.span.col,
                            "`text` value cannot be an event handler",
                        ));
                    }
                }
            } else {
                format!("{}::text(\"\")", paths.core)
            }
        }
    };
    emit_with_props_and_children(&base, elem, &["value", "text"], paths)
}

pub(super) fn emit_text_input(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let placeholder = if let Some(arg) = elem.pos_args.first() {
        emit_arg_static(arg, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "placeholder") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("\"\"")
    };
    let mut base = format!("{}::text_input({placeholder})", paths.core);
    if let Some(p) = find_prop(elem, "value") {
        match &p.kind {
            PropKind::Reactive(expr) => {
                let closure = emit_reactive_closure(expr, p.span, paths)?;
                let _ = write!(base, ".bind_text({closure})");
            }
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, p.span, paths)?;
                let cl =
                    paths.wrap_closure(&format!("move || {{ ({expr}).to_owned() }}"), &expr, &[]);
                let _ = write!(base, ".bind_text({cl})");
            }
            PropKind::EventShort { .. } => {
                return Err(DslError::new(
                    p.span.line,
                    p.span.col,
                    "invalid `value` property on `text_input`",
                ));
            }
        }
    }
    emit_with_props_and_children(&base, elem, &["placeholder", "value"], paths)
}

pub(super) fn emit_image(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let base = if let Some(arg) = elem.pos_args.first() {
        match arg {
            ArgExpr::Static(val) => {
                let expr = emit_value_as_rust(val, elem.span, paths)?;
                format!("{}::image_canvas({expr})", paths.core)
            }
            ArgExpr::Reactive(sig) => {
                format!(
                    "{}::image_canvas(({sig}).get_untracked()).bind_image({sig})",
                    paths.core
                )
            }
        }
    } else if let Some(src) = find_prop(elem, "src") {
        match &src.kind {
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, src.span, paths)?;
                format!("{}::image_canvas({expr})", paths.core)
            }
            PropKind::Reactive(sig) => {
                format!(
                    "{}::image_canvas(({sig}).get_untracked()).bind_image({sig})",
                    paths.core
                )
            }
            PropKind::EventShort { .. } => {
                return Err(DslError::new(
                    src.span.line,
                    src.span.col,
                    "`image(src = ...)` cannot be an event handler",
                ));
            }
        }
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`image(...)` requires an `ImageFrame` or `@Signal<ImageFrame>` argument (positional or `src = ...`)",
        ));
    };
    emit_with_props_and_children(&base, elem, &["src"], paths)
}

pub(super) fn emit_virtual_list(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let count = if let Some(p) = find_prop(elem, "count") {
        emit_prop_usize(p)?
    } else if let Some(a) = elem.pos_args.first() {
        match a {
            ArgExpr::Static(v) => emit_usize(v, elem.span)?,
            ArgExpr::Reactive(expr) => expr.clone(),
        }
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`virtual_list` requires `count` (1st arg or `count = n`)",
        ));
    };
    let item_height = if let Some(p) = find_prop(elem, "item_height") {
        emit_prop_f32(p)?
    } else if let Some(a) = elem.pos_args.get(1) {
        match a {
            ArgExpr::Static(v) => emit_f32(v, elem.span)?,
            ArgExpr::Reactive(expr) => expr.clone(),
        }
    } else {
        String::from("40.0_f32")
    };
    let reverse = if let Some(p) = find_prop(elem, "reverse") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("false")
    };
    let builder = if let Some(p) = find_prop(elem, "builder").or_else(|| find_prop(elem, "item")) {
        emit_prop_static_expr(p, paths)?
    } else if let Some(a) = elem.pos_args.get(2) {
        emit_arg_static(a, elem.span, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`virtual_list` requires an item builder closure (`builder = |idx| ...` or 3rd arg)",
        ));
    };
    let base = format!(
        "{}::virtual_list({count}, {item_height}, {reverse}, {builder})",
        paths.core
    );
    emit_with_props_and_children(
        &base,
        elem,
        &["count", "item_height", "reverse", "builder", "item"],
        paths,
    )
}

pub(super) fn emit_modal(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let light_dismiss = if let Some(p) = find_prop(elem, "light_dismiss") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("true")
    };
    let scrim = if let Some(p) = find_prop(elem, "scrim") {
        match &p.kind {
            PropKind::Static(v) => emit_color_expr(v, p.span, &paths.math)?,
            _ => {
                return Err(DslError::new(
                    p.span.line,
                    p.span.col,
                    "`modal(scrim = ...)` expects a static color literal or Color expr",
                ));
            }
        }
    } else {
        format!(
            "{}::Color::from_linear(0.0_f32, 0.0_f32, 0.0_f32, 0.55_f32)",
            paths.math
        )
    };
    let base = format!("{}::modal_dialog({light_dismiss}, {scrim})", paths.core);
    emit_with_props_and_children(&base, elem, &["light_dismiss", "scrim"], paths)
}

pub(super) fn emit_popover(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let anchor = if let Some(p) = find_prop(elem, "anchor") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("::core::option::Option::None")
    };
    let placement = if let Some(p) = find_prop(elem, "placement") {
        emit_anchor_placement(p, paths)?
    } else {
        format!("{}::AnchorPlacement::BottomStart", paths.core)
    };
    let offset = if let Some(p) = find_prop(elem, "offset") {
        emit_prop_f32(p)?
    } else {
        String::from("6.0_f32")
    };
    let light_dismiss = if let Some(p) = find_prop(elem, "light_dismiss") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("true")
    };
    let base = format!(
        "{}::popover({anchor}, {placement}, {offset}, {light_dismiss})",
        paths.core
    );
    emit_with_props_and_children(
        &base,
        elem,
        &["anchor", "placement", "offset", "light_dismiss"],
        paths,
    )
}
