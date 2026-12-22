//! Core `iney-core` primitive emitters (`text`, `rich_text`, `text_input`, `image`, `virtual_list`,
//! `modal`, `popover`) — emit zero `iney-ui` references unless `$theme` / `muted` is explicitly used.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, PropKind};
use crate::color::emit_color_expr;

use super::CratePaths;
use super::props::{emit_with_props_and_children, emit_with_props_and_children_flags};
use super::values::{
    emit_anchor_placement, emit_arg_static, emit_f32, emit_prop_f32, emit_prop_static_expr,
    emit_prop_usize, emit_typed_reactive_closure, emit_usize, emit_value_as_rust, find_prop,
};

pub(super) fn emit_text(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let mut flag_start = 0_usize;
    let mut base = match elem.pos_args.first() {
        Some(ArgExpr::Static(val)) => {
            flag_start = 1;
            let expr = emit_value_as_rust(val, elem.span, paths)?;
            format!("{}::text({expr})", paths.core)
        }
        Some(ArgExpr::Reactive(expr)) => {
            flag_start = 1;
            let closure = emit_typed_reactive_closure(
                expr,
                "::std::string::String",
                false,
                elem.span,
                paths,
            )?;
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
                        let closure = emit_typed_reactive_closure(
                            expr,
                            "::std::string::String",
                            false,
                            p.span,
                            paths,
                        )?;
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

    // Ergonomic `size = 12px` alias for `font_size` on `text(...)`.
    if let Some(sz) = find_prop(elem, "size") {
        let f = emit_prop_f32(sz)?;
        let _ = write!(base, ".font_size({f})");
    }

    emit_with_props_and_children_flags(&base, elem, &["value", "text", "size"], flag_start, paths)
}

pub(super) fn emit_rich_text(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let mut flag_start = 0_usize;
    let mut base = if let Some(arg) = elem.pos_args.first() {
        flag_start = 1;
        let expr = emit_arg_static(arg, elem.span, paths)?;
        format!("{}::rich_text({expr})", paths.core)
    } else if let Some(p) = find_prop(elem, "value") {
        let expr = emit_prop_static_expr(p, paths)?;
        format!("{}::rich_text({expr})", paths.core)
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`rich_text` requires a `RichText` expression as 1st argument",
        ));
    };

    if let Some(pal) = find_prop(elem, "palette") {
        let expr = emit_prop_static_expr(pal, paths)?;
        let _ = write!(base, ".rich_palette({expr})");
    }
    if let Some(sz) = find_prop(elem, "size") {
        let f = emit_prop_f32(sz)?;
        let _ = write!(base, ".font_size({f})");
    }

    emit_with_props_and_children_flags(
        &base,
        elem,
        &["value", "palette", "size"],
        flag_start,
        paths,
    )
}

pub(super) fn emit_text_input(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let mut flag_start = 0_usize;
    let placeholder = if let Some(arg) = elem.pos_args.first() {
        flag_start = 1;
        emit_arg_static(arg, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "placeholder") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("\"\"")
    };
    let mut base = format!("{}::text_input({placeholder})", paths.core);

    if let Some(bind_prop) = find_prop(elem, "bind") {
        if find_prop(elem, "value").is_some() {
            return Err(DslError::new(
                bind_prop.span.line,
                bind_prop.span.col,
                "`text_input` cannot specify both `bind` and `value`",
            ));
        }
        let sig = emit_prop_static_expr(bind_prop, paths)?;
        let read_cl = paths.wrap_closure(&format!("move || {{ ({sig}).get() }}"), &sig, &[]);
        let write_cl = paths.wrap_closure(
            &format!("move |__iney_txt| {{ ({sig}).set(__iney_txt.to_owned()); }}"),
            &sig,
            &["__iney_txt"],
        );
        let _ = write!(base, ".bind_text({read_cl}).on_text_change({write_cl})");
    } else if let Some(p) = find_prop(elem, "value") {
        match &p.kind {
            PropKind::Reactive(expr) => {
                let closure = emit_typed_reactive_closure(
                    expr,
                    "::std::string::String",
                    false,
                    p.span,
                    paths,
                )?;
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

    emit_with_props_and_children_flags(
        &base,
        elem,
        &["placeholder", "value", "bind"],
        flag_start,
        paths,
    )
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
    emit_with_props_and_children_flags(&base, elem, &["light_dismiss", "scrim"], 0, paths)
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
    emit_with_props_and_children_flags(
        &base,
        elem,
        &["anchor", "placement", "offset", "light_dismiss"],
        0,
        paths,
    )
}
