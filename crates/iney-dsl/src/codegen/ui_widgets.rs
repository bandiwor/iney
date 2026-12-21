//! Themed `iney-ui` widget emitters (`card`, `button`, `icon`, `tool_button`, `hairline`,
//! `badge`, `kbd`, `search_input`, form controls, etc.).

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, ElementNode, PropKind, Value};
use crate::color::emit_color_expr;

use super::props::{
    emit_props_inner, emit_props_only, emit_with_props_and_children, wrap_tooltip_if_present,
};
use super::values::{
    emit_arg_static, emit_button_size, emit_button_variant, emit_f32, emit_icon_arg, emit_prop_f32,
    emit_prop_static_expr, emit_prop_u16, emit_reactive_closure, emit_value_as_rust,
    extract_async_click_closure, extract_click_closure, extract_loading_label_opt,
    extract_theme_expr, find_prop, require_pos_arg,
};
use super::{CratePaths, emit_child_stmts, emit_root_stmt};

pub(super) fn emit_card(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;

    // Support both static titles (`title = "Profile"`) and reactive titles (`title = @t("profile")`).
    let mut static_title_expr: Option<String> = None;
    let mut reactive_title_closure: Option<String> = None;
    if let Some(arg) = elem.pos_args.first() {
        match arg {
            ArgExpr::Static(val) => {
                static_title_expr = Some(emit_value_as_rust(val, elem.span, paths)?);
            }
            ArgExpr::Reactive(expr) => {
                reactive_title_closure = Some(emit_reactive_closure(expr, elem.span, paths)?);
            }
        }
    } else if let Some(p) = find_prop(elem, "title") {
        match &p.kind {
            PropKind::Static(val) => {
                static_title_expr = Some(emit_value_as_rust(val, p.span, paths)?);
            }
            PropKind::Reactive(expr) => {
                reactive_title_closure = Some(emit_reactive_closure(expr, p.span, paths)?);
            }
            PropKind::EventShort { .. } => {
                return Err(DslError::new(
                    p.span.line,
                    p.span.col,
                    "`card(title = ...)` cannot be an event handler",
                ));
            }
        }
    }

    let gap_expr = if let Some(p) = find_prop(elem, "gap") {
        match &p.kind {
            PropKind::Static(v) => emit_f32(v, p.span)?,
            _ => {
                return Err(DslError::new(
                    p.span.line,
                    p.span.col,
                    "`gap` must be a static pixel value (e.g. `gap = 12px`)",
                ));
            }
        }
    } else {
        String::from("10.0_f32")
    };

    if let Some(title_closure) = reactive_title_closure {
        let mut body = format!(
            "{{ let __card_theme: {ui}::Theme = {theme_expr}; \
               let mut __body = {core}::col().w_full().gap({gap_expr}); \
               __body = __body.child({core}::text_reactive({title_closure})\
                 .font_size(15.0_f32)\
                 .font_weight(650_u16)\
                 .text_wrap({text}::TextWrap::Balance)\
                 .bind_text_color(move || __card_theme.get().text)); ",
            ui = paths.ui,
            core = paths.core,
            text = paths.text,
        );
        emit_child_stmts(&elem.children, "__body", &mut body, paths)?;
        let _ = write!(
            body,
            "{ui}::card(__card_theme, ::core::option::Option::None, __body) }}",
            ui = paths.ui
        );
        return emit_props_only(&body, elem, &["theme", "title", "gap"], paths);
    }

    let title_opt = match static_title_expr {
        Some(s) => format!("::core::option::Option::Some({s})"),
        None => String::from("::core::option::Option::None"),
    };

    let mut body = format!(
        "{{ let mut __body = {}::col().w_full().gap({gap_expr}); ",
        paths.core
    );
    emit_child_stmts(&elem.children, "__body", &mut body, paths)?;
    body.push_str("__body }");

    let base = format!("{}::card({theme_expr}, {title_opt}, {body})", paths.ui);
    emit_props_only(&base, elem, &["theme", "title", "gap"], paths)
}

pub(super) fn emit_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let has_children = !elem.children.is_empty();
    let has_reactive_label = matches!(elem.pos_args.first(), Some(ArgExpr::Reactive(_)));
    let needs_custom_button = has_children
        || has_reactive_label
        || find_prop(elem, "color").is_some()
        || find_prop(elem, "font_size").is_some()
        || find_prop(elem, "font_weight").is_some()
        || find_prop(elem, "font_family").is_some()
        || find_prop(elem, "bg").is_some()
        || find_prop(elem, "hover_bg").is_some()
        || find_prop(elem, "active_bg").is_some()
        || find_prop(elem, "border").is_some();

    let variant_expr = match find_prop(elem, "variant") {
        Some(p) => emit_button_variant(p, paths)?,
        None => format!("{}::ButtonVariant::Primary", paths.ui),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p, paths)?,
        None => format!("{}::ButtonSize::Md", paths.ui),
    };
    let async_click = extract_async_click_closure(elem, paths)?;
    let click_closure = extract_click_closure(elem, paths)?;

    if !needs_custom_button {
        let label_expr = match elem.pos_args.first() {
            Some(ArgExpr::Static(v)) => emit_value_as_rust(v, elem.span, paths)?,
            Some(ArgExpr::Reactive(_)) => unreachable!("checked above"),
            None => String::from("\"\""),
        };
        if let Some(async_handler) = async_click {
            let loading_label = extract_loading_label_opt(elem, paths)?;
            let base = format!(
                "{}::async_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {async_handler})",
                paths.ui
            );
            return emit_props_only(
                &base,
                elem,
                &[
                    "theme",
                    "variant",
                    "size",
                    "loading_label",
                    "click",
                    "on_click",
                    "click_async",
                    "on_click_async",
                    "nav",
                    "replace",
                ],
                paths,
            );
        }
        let base = format!(
            "{}::button({theme_expr}, {label_expr}, {variant_expr}, {size_expr}, {click_closure})",
            paths.ui
        );
        return emit_props_only(
            &base,
            elem,
            &[
                "theme", "variant", "size", "click", "on_click", "nav", "replace",
            ],
            paths,
        );
    }

    emit_custom_button(
        elem,
        &theme_expr,
        &variant_expr,
        &size_expr,
        &click_closure,
        async_click.as_deref(),
        paths,
    )
}

pub(super) fn emit_async_button(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label_expr = match elem.pos_args.first() {
        Some(arg) => emit_arg_static(arg, elem.span, paths)?,
        None => String::from("\"\""),
    };
    let loading_label = extract_loading_label_opt(elem, paths)?;
    let variant_expr = match find_prop(elem, "variant") {
        Some(p) => emit_button_variant(p, paths)?,
        None => format!("{}::ButtonVariant::Primary", paths.ui),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p, paths)?,
        None => format!("{}::ButtonSize::Md", paths.ui),
    };
    let handler = if let Some(h) = extract_async_click_closure(elem, paths)? {
        h
    } else if let Some(p) = find_prop(elem, "click")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        paths.wrap_closure(&format!("move || async move {{ {body}; }}"), body, &[])
    } else {
        String::from("|| async {}")
    };
    let base = format!(
        "{}::async_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {handler})",
        paths.ui
    );
    emit_props_only(
        &base,
        elem,
        &[
            "theme",
            "variant",
            "size",
            "loading_label",
            "click",
            "click_async",
            "on_click_async",
        ],
        paths,
    )
}

pub(super) fn emit_action_button(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label_expr = match elem.pos_args.first() {
        Some(arg) => emit_arg_static(arg, elem.span, paths)?,
        None => String::from("\"\""),
    };
    let loading_label = extract_loading_label_opt(elem, paths)?;
    let variant_expr = match find_prop(elem, "variant") {
        Some(p) => emit_button_variant(p, paths)?,
        None => format!("{}::ButtonVariant::Primary", paths.ui),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p, paths)?,
        None => format!("{}::ButtonSize::Md", paths.ui),
    };
    let action_expr = if let Some(p) = find_prop(elem, "action") {
        emit_prop_static_expr(p, paths)?
    } else {
        require_pos_arg(elem, 1, "AsyncAction handle", paths)?
    };
    let base = format!(
        "{}::action_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {action_expr})",
        paths.ui
    );
    emit_props_only(
        &base,
        elem,
        &["theme", "variant", "size", "loading_label", "action"],
        paths,
    )
}

fn emit_custom_button(
    elem: &ElementNode,
    theme_expr: &str,
    variant_expr: &str,
    size_expr: &str,
    click_closure: &str,
    async_click: Option<&str>,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let mut base = format!(
        "{core}::row().gap(6.0_f32).align_center().justify_center().cursor({plat}::CursorShape::Pointer).role({core}::Role::Button).focusable(true)",
        core = paths.core,
        plat = paths.platform,
    );

    let has_all_pad = find_prop(elem, "padding").is_some() || find_prop(elem, "p").is_some();
    if !has_all_pad && find_prop(elem, "px").is_none() {
        base.push_str(".px(__btn_px)");
    }
    if !has_all_pad && find_prop(elem, "py").is_none() {
        base.push_str(".py(__btn_py)");
    }
    if find_prop(elem, "h").is_none()
        && find_prop(elem, "height").is_none()
        && find_prop(elem, "min_h").is_none()
        && find_prop(elem, "min_height").is_none()
    {
        base.push_str(".min_h(__btn_min_h)");
    }
    if find_prop(elem, "rounded").is_none() && find_prop(elem, "radius").is_none() {
        base.push_str(".rounded(__btn_theme.get_untracked().radius_md)");
    }
    if find_prop(elem, "bg").is_none() {
        base.push_str(".bind_bg(move || __btn_variant.bg(&__btn_theme.get()))");
    }
    if find_prop(elem, "hover_bg").is_none() && find_prop(elem, "bg").is_none() {
        base.push_str(".bind_hover_bg(move || __btn_variant.hover_bg(&__btn_theme.get()))");
    }
    if find_prop(elem, "active_bg").is_none() && find_prop(elem, "bg").is_none() {
        base.push_str(".bind_active_bg(move || __btn_variant.active_bg(&__btn_theme.get()))");
    }
    if find_prop(elem, "border").is_none() {
        base.push_str(
            ".bind_style_from(move || __btn_variant.border(&__btn_theme.get()), |(w, c), s| { s.border_width = w; s.border_color = c; })",
        );
    }
    if find_prop(elem, "focus_ring").is_none() {
        base.push_str(".bind_focus_ring(move || __btn_theme.get().focus_ring)");
    }

    let static_label_expr = match elem.pos_args.first() {
        Some(ArgExpr::Static(val)) => Some(emit_value_as_rust(val, elem.span, paths)?),
        _ => None,
    };
    if static_label_expr.is_some() && find_prop(elem, "aria_label").is_none() {
        base.push_str(".aria_label(__btn_label.clone())");
    }

    if let Some(async_handler) = async_click {
        let _ = write!(base, ".on_click_async({async_handler})");
    } else {
        let _ = write!(base, ".on_click({click_closure})");
    }

    let container_with_props = emit_props_inner(
        &base,
        elem,
        &[
            "theme",
            "variant",
            "size",
            "click",
            "on_click",
            "click_async",
            "on_click_async",
            "nav",
            "replace",
            "loading_label",
            "color",
            "font_size",
            "font_weight",
            "font_family",
        ],
        paths,
    )?;

    // Capture `__btn_theme` ONCE outside every reactive closure (0 ns context lookup during updates).
    let mut out = format!(
        "{{ let __btn_theme: {ui}::Theme = {theme_expr}; \
           let __btn_variant: {ui}::ButtonVariant = {variant_expr}; \
           let __btn_size: {ui}::ButtonSize = {size_expr}; \
           let (__btn_px, __btn_py, __btn_font_sz) = __btn_size.metrics(); \
           let __btn_min_h = __btn_size.min_height(); \
           let _ = (__btn_theme, __btn_variant, __btn_px, __btn_py, __btn_font_sz, __btn_min_h); ",
        ui = paths.ui,
    );
    if let Some(expr) = &static_label_expr {
        let _ = write!(
            out,
            "let __btn_label = ::std::string::String::from({expr}); "
        );
    }
    let _ = write!(out, "let mut __v = {container_with_props}; ");

    if let Some(arg) = elem.pos_args.first() {
        let mut lbl = match arg {
            ArgExpr::Static(_) => format!("{}::text(__btn_label)", paths.core),
            ArgExpr::Reactive(expr) => {
                let closure = emit_reactive_closure(expr, elem.span, paths)?;
                format!("{}::text_reactive({closure})", paths.core)
            }
        };
        let _ = write!(
            lbl,
            ".text_wrap({}::TextWrap::NoWrap).trim_text_box()",
            paths.text
        );
        if let Some(fs) = find_prop(elem, "font_size") {
            let f = emit_prop_f32(fs)?;
            let _ = write!(lbl, ".font_size({f})");
        } else {
            lbl.push_str(".font_size(__btn_font_sz)");
        }
        if let Some(fw) = find_prop(elem, "font_weight") {
            let w = emit_prop_u16(fw)?;
            let _ = write!(lbl, ".font_weight({w})");
        } else {
            lbl.push_str(".font_weight(600_u16)");
        }
        if let Some(ff) = find_prop(elem, "font_family") {
            let expr = emit_prop_static_expr(ff, paths)?;
            let _ = write!(lbl, ".font_family({expr})");
        }
        if let Some(col_prop) = find_prop(elem, "color") {
            match &col_prop.kind {
                PropKind::Static(val) => {
                    let c = emit_color_expr(val, col_prop.span, &paths.math)?;
                    let _ = write!(lbl, ".text_color({c})");
                }
                PropKind::Reactive(expr) => {
                    let cl = paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[]);
                    let _ = write!(lbl, ".bind_text_color({cl})");
                }
                PropKind::EventShort { .. } => {
                    return Err(DslError::new(
                        col_prop.span.line,
                        col_prop.span.col,
                        "`color` cannot be an event handler",
                    ));
                }
            }
        } else {
            lbl.push_str(".bind_text_color(move || __btn_variant.text_color(&__btn_theme.get()))");
        }
        let _ = write!(out, "__v = __v.child({lbl}); ");
    }

    emit_child_stmts(&elem.children, "__v", &mut out, paths)?;
    out.push_str("__v }");
    wrap_tooltip_if_present(&out, elem, paths)
}

pub(super) fn emit_icon_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let glyph = elem
        .pos_args
        .first()
        .map(|a| emit_arg_static(a, elem.span, paths))
        .transpose()?
        .unwrap_or_else(|| String::from("\"\""));
    let aria = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "aria_label") {
        emit_prop_static_expr(p, paths)?
    } else {
        glyph.clone()
    };
    let click = extract_click_closure(elem, paths)?;
    let base = format!(
        "{}::icon_button({theme_expr}, {glyph}, {aria}, {click})",
        paths.ui
    );
    emit_with_props_and_children(
        &base,
        elem,
        &["theme", "aria_label", "click", "on_click", "nav", "replace"],
        paths,
    )
}

/// Pure-vector icon widget:
/// - `icon(Search, size = 14px)`
/// - `icon(Search, size = 14px, muted = true)`
/// - `icon(Search, size = 14px, color = @theme.get().accent)`
/// - `icon(@if dark { Icon::Sun } else { Icon::Moon }, size = 15px, color = @theme.get().text)`
pub(super) fn emit_icon(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let size = if let Some(p) = find_prop(elem, "size") {
        emit_prop_f32(p)?
    } else if let Some(a) = elem.pos_args.get(1) {
        match a {
            ArgExpr::Static(v) => emit_f32(v, elem.span)?,
            ArgExpr::Reactive(expr) => expr.clone(),
        }
    } else {
        String::from("16.0_f32")
    };

    let arg = elem.pos_args.first().ok_or_else(|| {
        DslError::new(
            elem.span.line,
            elem.span.col,
            "`icon` requires an `Icon` variant or expression as 1st argument (e.g. `icon(Search, size = 14px)`)",
        )
    })?;

    let is_muted = find_prop(elem, "muted")
        .is_some_and(|p| matches!(p.kind, PropKind::Static(Value::Bool(true))));
    let color_prop = find_prop(elem, "color");

    let base = match arg {
        ArgExpr::Reactive(kind_expr) => {
            let color_closure = if let Some(cp) = color_prop {
                match &cp.kind {
                    PropKind::Reactive(ce) => {
                        paths.wrap_closure(&format!("move || {{ {ce} }}"), ce, &[])
                    }
                    PropKind::Static(v) => {
                        let c = emit_color_expr(v, cp.span, &paths.math)?;
                        paths.wrap_closure(&format!("move || {{ {c} }}"), &c, &[])
                    }
                    PropKind::EventShort { .. } => {
                        return Err(DslError::new(
                            cp.span.line,
                            cp.span.col,
                            "`icon(color = ...)` cannot be an event handler",
                        ));
                    }
                }
            } else {
                let theme_expr = extract_theme_expr(elem, paths)?;
                let field = if is_muted { "text_muted" } else { "text" };
                format!("{{ let __t = {theme_expr}; move || __t.get().{field} }}")
            };
            let kind_cl = paths.wrap_closure(&format!("move || {{ {kind_expr} }}"), kind_expr, &[]);
            format!(
                "{}::icon_reactive({size}, {kind_cl}, {color_closure})",
                paths.ui
            )
        }
        ArgExpr::Static(val) => {
            let kind_rust = emit_icon_arg(val, elem.span, paths)?;
            if let Some(cp) = color_prop {
                let color_closure = match &cp.kind {
                    PropKind::Reactive(ce) => {
                        paths.wrap_closure(&format!("move || {{ {ce} }}"), ce, &[])
                    }
                    PropKind::Static(v) => {
                        let c = emit_color_expr(v, cp.span, &paths.math)?;
                        paths.wrap_closure(&format!("move || {{ {c} }}"), &c, &[])
                    }
                    PropKind::EventShort { .. } => {
                        return Err(DslError::new(
                            cp.span.line,
                            cp.span.col,
                            "`icon(color = ...)` cannot be an event handler",
                        ));
                    }
                };
                format!(
                    "{}::icon_colored({kind_rust}, {size}, {color_closure})",
                    paths.ui
                )
            } else {
                let theme_expr = extract_theme_expr(elem, paths)?;
                let fn_name = if is_muted { "icon_muted" } else { "icon" };
                format!("{}::{fn_name}({theme_expr}, {kind_rust}, {size})", paths.ui)
            }
        }
    };

    emit_props_only(&base, elem, &["theme", "size", "muted", "color"], paths)
}

/// Ghost toolbar icon button (`tool_button(Plus, aria_label = "New file", @click = ...)`).
pub(super) fn emit_tool_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let kind_arg = elem.pos_args.first().ok_or_else(|| {
        DslError::new(
            elem.span.line,
            elem.span.col,
            "`tool_button` requires an `Icon` as 1st argument (e.g. `tool_button(Plus, aria_label = \"New\", @click = ...)`)",
        )
    })?;
    let kind_rust = match kind_arg {
        ArgExpr::Static(v) => emit_icon_arg(v, elem.span, paths)?,
        ArgExpr::Reactive(e) => e.clone(),
    };
    let aria = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "aria_label") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("\"Action\"")
    };
    let click = extract_click_closure(elem, paths)?;
    let base = format!(
        "{}::tool_button({theme_expr}, {kind_rust}, {aria}, {click})",
        paths.ui
    );
    emit_props_only(
        &base,
        elem,
        &["theme", "aria_label", "click", "on_click", "nav", "replace"],
        paths,
    )
}

/// Toggleable ghost toolbar icon button (`tool_button_toggle(SidebarLeft, active = @open.get(), aria_label = "...", @click = ...)`).
pub(super) fn emit_tool_button_toggle(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let kind_arg = elem.pos_args.first().ok_or_else(|| {
        DslError::new(
            elem.span.line,
            elem.span.col,
            "`tool_button_toggle` requires an `Icon` as 1st argument",
        )
    })?;
    let kind_rust = match kind_arg {
        ArgExpr::Static(v) => emit_icon_arg(v, elem.span, paths)?,
        ArgExpr::Reactive(e) => e.clone(),
    };
    let aria = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "aria_label") {
        emit_prop_static_expr(p, paths)?
    } else {
        String::from("\"Toggle\"")
    };
    let active_closure = if let Some(p) = find_prop(elem, "active") {
        match &p.kind {
            PropKind::Reactive(expr) => {
                paths.wrap_closure(&format!("move || {{ {expr} }}"), expr, &[])
            }
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, p.span, paths)?;
                paths.wrap_closure(&format!("move || {{ {expr} }}"), &expr, &[])
            }
            PropKind::EventShort { .. } => {
                return Err(DslError::new(
                    p.span.line,
                    p.span.col,
                    "`active` cannot be an event handler",
                ));
            }
        }
    } else {
        String::from("|| false")
    };
    let click = extract_click_closure(elem, paths)?;
    let base = format!(
        "{}::tool_button_toggle({theme_expr}, {kind_rust}, {aria}, {active_closure}, {click})",
        paths.ui
    );
    emit_props_only(
        &base,
        elem,
        &[
            "theme",
            "aria_label",
            "active",
            "click",
            "on_click",
            "nav",
            "replace",
        ],
        paths,
    )
}

/// Crisp 1px themed hairline separator: `hairline()` (horizontal) or `hairline(vertical)`.
pub(super) fn emit_hairline(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let is_vertical = matches!(
        elem.pos_args.first(),
        Some(ArgExpr::Static(Value::Ident(id))) if id == "vertical" || id == "v"
    ) || find_prop(elem, "vertical")
        .is_some_and(|p| matches!(p.kind, PropKind::Static(Value::Bool(true))));

    let alpha_suffix = if let Some(p) = find_prop(elem, "alpha") {
        let a = emit_prop_f32(p)?;
        format!(".with_alpha({a})")
    } else {
        String::new()
    };

    let geom = if is_vertical {
        format!("{}::col().w(1.0_f32).h_full()", paths.core)
    } else {
        format!("{}::row().w_full().h(1.0_f32)", paths.core)
    };
    let base = format!(
        "{{ let __hl_t = {theme_expr}; {geom}.bind_bg(move || __hl_t.get().border_subtle{alpha_suffix}) }}"
    );
    emit_props_only(&base, elem, &["theme", "vertical", "alpha"], paths)
}

pub(super) fn emit_badge(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = elem
        .pos_args
        .first()
        .map(|a| emit_arg_static(a, elem.span, paths))
        .transpose()?
        .unwrap_or_else(|| String::from("\"\""));
    let accent = if let Some(p) = find_prop(elem, "accent") {
        emit_prop_static_expr(p, paths)?
    } else if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else {
        String::from("false")
    };
    let base = format!("{}::badge({theme_expr}, {label}, {accent})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "accent"], paths)
}

pub(super) fn emit_checkbox(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = require_pos_arg(elem, 0, "checkbox label", paths)?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "checked").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`checkbox` requires a `Signal<bool>` (2nd arg or `checked = sig`)",
        ));
    };
    let base = format!("{}::checkbox({theme_expr}, {label}, {sig})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "checked", "value"], paths)
}

pub(super) fn emit_switch(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = require_pos_arg(elem, 0, "switch label", paths)?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "on").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`switch` requires a `Signal<bool>` (2nd arg or `on = sig`)",
        ));
    };
    let base = format!("{}::switch({theme_expr}, {label}, {sig})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "on", "value"], paths)
}

pub(super) fn emit_slider(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = require_pos_arg(elem, 0, "slider label", paths)?;
    let min = find_prop(elem, "min")
        .map(emit_prop_f32)
        .transpose()?
        .unwrap_or_else(|| String::from("0.0_f32"));
    let max = find_prop(elem, "max")
        .map(emit_prop_f32)
        .transpose()?
        .unwrap_or_else(|| String::from("100.0_f32"));
    let step = find_prop(elem, "step")
        .map(emit_prop_f32)
        .transpose()?
        .unwrap_or_else(|| String::from("1.0_f32"));
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`slider` requires a `Signal<f32>` (2nd arg or `value = sig`)",
        ));
    };
    let base = format!(
        "{}::slider({theme_expr}, {label}, {min}, {max}, {step}, {sig})",
        paths.ui
    );
    emit_with_props_and_children(
        &base,
        elem,
        &["theme", "min", "max", "step", "value"],
        paths,
    )
}

pub(super) fn emit_progress(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let sig = if let Some(a) = elem.pos_args.first() {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`progress` requires a `Signal<f32>`",
        ));
    };
    let base = format!("{}::progress({theme_expr}, {sig})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "value"], paths)
}

pub(super) fn emit_progress_ring(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let sig = if let Some(a) = elem.pos_args.first() {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`progress_ring` requires a `Signal<f32>`",
        ));
    };
    let base = format!("{}::progress_ring({theme_expr}, {sig})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "value"], paths)
}

pub(super) fn emit_divider(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = if let Some(a) = elem.pos_args.first() {
        let s = emit_arg_static(a, elem.span, paths)?;
        format!("::core::option::Option::Some({s})")
    } else if let Some(p) = find_prop(elem, "label") {
        let s = emit_prop_static_expr(p, paths)?;
        format!("::core::option::Option::Some({s})")
    } else {
        String::from("::core::option::Option::None")
    };
    let base = format!("{}::divider({theme_expr}, {label})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme", "label"], paths)
}

pub(super) fn emit_kbd(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let keys = require_pos_arg(elem, 0, "kbd shortcut label", paths)?;
    let base = format!("{}::kbd({theme_expr}, {keys})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme"], paths)
}

pub(super) fn emit_search_input(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let placeholder = require_pos_arg(elem, 0, "search_input placeholder", paths)?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "query").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`search_input` requires a `Signal<String>`",
        ));
    };
    let base = format!(
        "{}::search_input({theme_expr}, {placeholder}, {sig})",
        paths.ui
    );
    emit_with_props_and_children(&base, elem, &["theme", "query", "value"], paths)
}

pub(super) fn emit_chip(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let label = require_pos_arg(elem, 0, "chip label", paths)?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span, paths)?
    } else if let Some(p) = find_prop(elem, "selected") {
        emit_prop_static_expr(p, paths)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`chip` requires a `Signal<bool>`",
        ));
    };
    let base = format!(
        "{}::chip({theme_expr}, {label}, {sig}, ::core::option::Option::None)",
        paths.ui
    );
    emit_with_props_and_children(&base, elem, &["theme", "selected"], paths)
}

pub(super) fn emit_scroll_area(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let inner = if elem.children.len() == 1 {
        emit_root_stmt(&elem.children[0], paths)?
    } else {
        let mut body = format!("{{ let mut __s = {}::col().w_full(); ", paths.core);
        emit_child_stmts(&elem.children, "__s", &mut body, paths)?;
        body.push_str("__s }");
        body
    };
    let base = format!("{}::scroll_area({inner})", paths.ui);
    emit_props_only(&base, elem, &[], paths)
}
