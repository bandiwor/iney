//! Zero-cost Rust code generator lowering [`DslFile`] AST directly into `iney-core` / `iney-ui` builder calls.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, DslFile, ElementNode, Prop, PropKind, SpanInfo, Stmt, Value};
use crate::color::emit_color_expr;

/// Generates a complete Rust expression (evaluating to `::iney_core::View`) for a parsed `.iney` file.
pub fn generate_file(file: &DslFile, track_abs_path: Option<&str>) -> Result<String, DslError> {
    if file.items.is_empty() {
        return Err(DslError::new(
            1,
            1,
            "empty `.iney` file: expected at least one root UI node",
        ));
    }

    let body = if file.items.len() == 1 {
        emit_root_stmt(&file.items[0])?
    } else {
        // Multiple top-level nodes are implicitly wrapped in a root vertical column.
        let mut out = String::from("{ let mut __v = ::iney_core::col().w_full(); ");
        emit_child_stmts(&file.items, "__v", &mut out)?;
        out.push_str("__v }");
        out
    };

    if let Some(abs_path) = track_abs_path {
        let escaped = format!("{abs_path:?}");
        Ok(format!(
            "{{ const _: &[u8] = ::core::include_bytes!({escaped}); {body} }}"
        ))
    } else {
        Ok(body)
    }
}

fn emit_root_stmt(stmt: &Stmt) -> Result<String, DslError> {
    match stmt {
        Stmt::Element(elem) => emit_element(elem),
        Stmt::ViewExpr { code, .. } => Ok(format!("({code})")),
        Stmt::When {
            cond,
            children,
            span,
        } => emit_when(cond, children, *span),
        Stmt::If {
            cond,
            then_branch,
            else_branch,
            span,
        } => {
            if then_branch.len() == 1 && else_branch.len() == 1 {
                let t = emit_root_stmt(&then_branch[0])?;
                let e = emit_root_stmt(&else_branch[0])?;
                Ok(format!("if ({cond}) {{ {t} }} else {{ {e} }}"))
            } else {
                Err(DslError::new(
                    span.line,
                    span.col,
                    "top-level `if` must have an `else` branch with a single root View (or wrap inside `col`)",
                ))
            }
        }
        Stmt::For { span, .. } => Err(DslError::new(
            span.line,
            span.col,
            "top-level `for` must be nested inside a container such as `col`, `row`, or `grid`",
        )),
    }
}

fn emit_when(cond: &str, children: &[Stmt], span: SpanInfo) -> Result<String, DslError> {
    if children.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            "`when` block must contain at least one indented child",
        ));
    }
    if children.len() == 1
        && matches!(
            children[0],
            Stmt::Element(_) | Stmt::ViewExpr { .. } | Stmt::When { .. }
        )
    {
        let inner = emit_root_stmt(&children[0])?;
        return Ok(format!("({inner}).visible_when(move || ({cond}))"));
    }
    let mut out =
        format!("{{ let mut __v = ::iney_core::col().w_full().visible_when(move || ({cond})); ");
    emit_child_stmts(children, "__v", &mut out)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_child_stmts(stmts: &[Stmt], var: &str, out: &mut String) -> Result<(), DslError> {
    for stmt in stmts {
        match stmt {
            Stmt::Element(elem) => {
                let expr = emit_element(elem)?;
                let _ = write!(out, "{var} = {var}.child({expr}); ");
            }
            Stmt::ViewExpr { code, .. } => {
                let _ = write!(out, "{var} = {var}.child({code}); ");
            }
            Stmt::When {
                cond,
                children,
                span,
            } => {
                let expr = emit_when(cond, children, *span)?;
                let _ = write!(out, "{var} = {var}.child({expr}); ");
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let _ = write!(out, "if ({cond}) {{ ");
                emit_child_stmts(then_branch, var, out)?;
                out.push_str("} ");
                if !else_branch.is_empty() {
                    out.push_str("else { ");
                    emit_child_stmts(else_branch, var, out)?;
                    out.push_str("} ");
                }
            }
            Stmt::For {
                pat,
                iter,
                children,
                ..
            } => {
                let _ = write!(out, "for {pat} in {iter} {{ ");
                emit_child_stmts(children, var, out)?;
                out.push_str("} ");
            }
        }
    }
    Ok(())
}

fn emit_element(elem: &ElementNode) -> Result<String, DslError> {
    match elem.tag.as_str() {
        // ---- Core layout & primitive nodes (work without `iney-ui`) ----
        "col" => emit_with_props_and_children("::iney_core::col()", elem, &[]),
        "row" => emit_with_props_and_children("::iney_core::row()", elem, &[]),
        "stack" => emit_with_props_and_children("::iney_core::stack()", elem, &[]),
        "grid" => emit_with_props_and_children("::iney_core::grid()", elem, &[]),
        "scroll" | "scroll_y" => emit_with_props_and_children("::iney_core::scroll_y()", elem, &[]),
        "spacer" => {
            emit_with_props_and_children("::iney_core::row().flex_grow(1.0_f32)", elem, &[])
        }
        "text" => emit_text(elem),
        "text_input" => emit_text_input(elem),
        "image" => emit_image(elem),

        // ---- `iney-ui` themed components ----
        "card" => emit_card(elem),
        "button" => emit_button(elem),
        "async_button" => emit_async_button(elem),
        "action_button" => emit_action_button(elem),
        "icon_button" => emit_icon_button(elem),
        "badge" => emit_badge(elem),
        "checkbox" => emit_checkbox(elem),
        "switch" => emit_switch(elem),
        "slider" => emit_slider(elem),
        "progress" => emit_progress(elem),
        "progress_ring" => emit_progress_ring(elem),
        "divider" => emit_divider(elem),
        "kbd" => emit_kbd(elem),
        "search_input" => emit_search_input(elem),
        "chip" => emit_chip(elem),
        "scroll_area" => emit_scroll_area(elem),

        // ---- Custom user Rust component (`my_widget(a, b, padding=8px)`) ----
        _ => emit_custom_component(elem),
    }
}

fn emit_text(elem: &ElementNode) -> Result<String, DslError> {
    let base = match elem.pos_args.first() {
        Some(ArgExpr::Static(val)) => {
            let expr = emit_value_as_rust(val, elem.span)?;
            format!("::iney_core::text({expr})")
        }
        Some(ArgExpr::Reactive(expr)) => {
            format!("::iney_core::text_reactive(move || {{ {expr} }})")
        }
        None => {
            if let Some(p) = find_prop(elem, "value").or_else(|| find_prop(elem, "text")) {
                match &p.kind {
                    PropKind::Static(val) => {
                        let expr = emit_value_as_rust(val, p.span)?;
                        format!("::iney_core::text({expr})")
                    }
                    PropKind::Reactive(expr) => {
                        format!("::iney_core::text_reactive(move || {{ {expr} }})")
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
                String::from("::iney_core::text(\"\")")
            }
        }
    };
    emit_with_props_and_children(&base, elem, &["value", "text"])
}

fn emit_text_input(elem: &ElementNode) -> Result<String, DslError> {
    let placeholder = if let Some(arg) = elem.pos_args.first() {
        emit_arg_static(arg, elem.span)?
    } else if let Some(p) = find_prop(elem, "placeholder") {
        emit_prop_static_expr(p)?
    } else {
        String::from("\"\"")
    };
    let mut base = format!("::iney_core::text_input({placeholder})");
    if let Some(p) = find_prop(elem, "value") {
        match &p.kind {
            PropKind::Reactive(expr) => {
                let _ = write!(base, ".bind_text(move || {{ {expr} }})");
            }
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, p.span)?;
                let _ = write!(base, ".bind_text(move || {{ ({expr}).to_owned() }})");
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
    emit_with_props_and_children(&base, elem, &["placeholder", "value"])
}

fn emit_image(elem: &ElementNode) -> Result<String, DslError> {
    let base = if let Some(arg) = elem.pos_args.first() {
        match arg {
            ArgExpr::Static(val) => {
                let expr = emit_value_as_rust(val, elem.span)?;
                format!("::iney_core::image_canvas({expr})")
            }
            ArgExpr::Reactive(sig) => {
                format!("::iney_core::image_canvas(({sig}).get_untracked()).bind_image({sig})")
            }
        }
    } else if let Some(src) = find_prop(elem, "src") {
        match &src.kind {
            PropKind::Static(val) => {
                let expr = emit_value_as_rust(val, src.span)?;
                format!("::iney_core::image_canvas({expr})")
            }
            PropKind::Reactive(sig) => {
                format!("::iney_core::image_canvas(({sig}).get_untracked()).bind_image({sig})")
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
    emit_with_props_and_children(&base, elem, &["src"])
}

fn emit_card(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let title_expr = if let Some(arg) = elem.pos_args.first() {
        let s = emit_arg_static(arg, elem.span)?;
        format!("::core::option::Option::Some({s})")
    } else if let Some(p) = find_prop(elem, "title") {
        let s = emit_prop_static_expr(p)?;
        format!("::core::option::Option::Some({s})")
    } else {
        String::from("::core::option::Option::None")
    };

    // Build inner body column carrying `gap` (default 10px) and all children.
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

    let mut body = format!("{{ let mut __body = ::iney_core::col().w_full().gap({gap_expr}); ");
    emit_child_stmts(&elem.children, "__body", &mut body)?;
    body.push_str("__body }");

    let base = format!("::iney_ui::card({theme_expr}, {title_expr}, {body})");
    emit_props_only(&base, elem, &["theme", "title", "gap"])
}

fn emit_button(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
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
        Some(p) => emit_button_variant(p)?,
        None => String::from("::iney_ui::ButtonVariant::Primary"),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p)?,
        None => String::from("::iney_ui::ButtonSize::Md"),
    };
    let async_click = extract_async_click_closure(elem)?;
    let click_closure = extract_click_closure(elem)?;

    // Fast themed `iney_ui::button(...)` / `iney_ui::async_button(...)` path whenever no
    // child-label styling, surface-binding override, reactive label, or nested children exist.
    // Properties like `rounded`, `padding`, `p`, `px`, `py`, `w`, `h`, `aria_label`, `visible`,
    // `disabled`, `opacity` chain directly on the returned `View` while preserving `variant`,
    // `size`, hover/active states, border, and default accessible name!
    if !needs_custom_button {
        let label_expr = match elem.pos_args.first() {
            Some(ArgExpr::Static(v)) => emit_value_as_rust(v, elem.span)?,
            Some(ArgExpr::Reactive(_)) => unreachable!("checked above"),
            None => String::from("\"\""),
        };
        if let Some(async_handler) = async_click {
            let loading_label = extract_loading_label_opt(elem)?;
            let base = format!(
                "::iney_ui::async_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {async_handler})"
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
                ],
            );
        }
        let base = format!(
            "::iney_ui::button({theme_expr}, {label_expr}, {variant_expr}, {size_expr}, {click_closure})"
        );
        return emit_props_only(
            &base,
            elem,
            &["theme", "variant", "size", "click", "on_click"],
        );
    }

    emit_custom_button(
        elem,
        &theme_expr,
        &variant_expr,
        &size_expr,
        &click_closure,
        async_click.as_deref(),
    )
}

fn emit_async_button(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label_expr = match elem.pos_args.first() {
        Some(arg) => emit_arg_static(arg, elem.span)?,
        None => String::from("\"\""),
    };
    let loading_label = extract_loading_label_opt(elem)?;
    let variant_expr = match find_prop(elem, "variant") {
        Some(p) => emit_button_variant(p)?,
        None => String::from("::iney_ui::ButtonVariant::Primary"),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p)?,
        None => String::from("::iney_ui::ButtonSize::Md"),
    };
    let handler = if let Some(h) = extract_async_click_closure(elem)? {
        h
    } else if let Some(p) = find_prop(elem, "click")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        format!("move || async move {{ {body}; }}")
    } else {
        String::from("|| async {}")
    };
    let base = format!(
        "::iney_ui::async_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {handler})"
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
    )
}

fn emit_action_button(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label_expr = match elem.pos_args.first() {
        Some(arg) => emit_arg_static(arg, elem.span)?,
        None => String::from("\"\""),
    };
    let loading_label = extract_loading_label_opt(elem)?;
    let variant_expr = match find_prop(elem, "variant") {
        Some(p) => emit_button_variant(p)?,
        None => String::from("::iney_ui::ButtonVariant::Primary"),
    };
    let size_expr = match find_prop(elem, "size") {
        Some(p) => emit_button_size(p)?,
        None => String::from("::iney_ui::ButtonSize::Md"),
    };
    let action_expr = if let Some(p) = find_prop(elem, "action") {
        emit_prop_static_expr(p)?
    } else {
        require_pos_arg(elem, 1, "AsyncAction handle")?
    };
    let base = format!(
        "::iney_ui::action_button({theme_expr}, {label_expr}, {loading_label}, {variant_expr}, {size_expr}, {action_expr})"
    );
    emit_props_only(
        &base,
        elem,
        &["theme", "variant", "size", "loading_label", "action"],
    )
}

fn emit_custom_button(
    elem: &ElementNode,
    theme_expr: &str,
    variant_expr: &str,
    size_expr: &str,
    click_closure: &str,
    async_click: Option<&str>,
) -> Result<String, DslError> {
    let mut base = String::from(
        "::iney_core::row().gap(6.0_f32).align_center().justify_center().cursor(::iney_platform::CursorShape::Pointer).role(::iney_core::Role::Button).focusable(true)",
    );

    // Preserve exact `iney_ui::button` metrics, variant colors, border, and accessible name
    // for every property not explicitly overridden by the caller!
    let has_all_pad = find_prop(elem, "padding").is_some() || find_prop(elem, "p").is_some();
    if !has_all_pad && find_prop(elem, "px").is_none() {
        base.push_str(".px(__btn_px)");
    }
    if !has_all_pad && find_prop(elem, "py").is_none() {
        base.push_str(".py(__btn_py)");
    }
    if find_prop(elem, "rounded").is_none() && find_prop(elem, "radius").is_none() {
        let _ = write!(base, ".rounded(({theme_expr}).get_untracked().radius_md)");
    }
    if find_prop(elem, "bg").is_none() {
        let _ = write!(
            base,
            ".bind_bg(move || __btn_variant.bg(&({theme_expr}).get()))"
        );
    }
    if find_prop(elem, "hover_bg").is_none() && find_prop(elem, "bg").is_none() {
        let _ = write!(
            base,
            ".bind_hover_bg(move || __btn_variant.hover_bg(&({theme_expr}).get()))"
        );
    }
    if find_prop(elem, "active_bg").is_none() && find_prop(elem, "bg").is_none() {
        let _ = write!(
            base,
            ".bind_active_bg(move || __btn_variant.active_bg(&({theme_expr}).get()))"
        );
    }
    if find_prop(elem, "border").is_none() {
        let _ = write!(
            base,
            ".bind_style_from(move || __btn_variant.border(&({theme_expr}).get()), |(w, c), s| {{ s.border_width = w; s.border_color = c; }})"
        );
    }
    if find_prop(elem, "focus_ring").is_none() {
        let _ = write!(
            base,
            ".bind_focus_ring(move || ({theme_expr}).get().focus_ring)"
        );
    }

    let static_label_expr = match elem.pos_args.first() {
        Some(ArgExpr::Static(val)) => Some(emit_value_as_rust(val, elem.span)?),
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

    // Apply user's container props (excluding `color`, `font_size`, `font_weight` which style the label!).
    let container_with_props = emit_props_only(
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
            "loading_label",
            "color",
            "font_size",
            "font_weight",
            "font_family",
        ],
    )?;

    let mut out = format!(
        "{{ let __btn_variant: ::iney_ui::ButtonVariant = {variant_expr}; \
           let (__btn_px, __btn_py, __btn_font_sz) = ({size_expr}).metrics(); \
           let _ = (__btn_variant, __btn_px, __btn_py, __btn_font_sz); "
    );
    if let Some(expr) = &static_label_expr {
        let _ = write!(
            out,
            "let __btn_label = ::std::string::String::from({expr}); "
        );
    }
    let _ = write!(out, "let mut __v = {container_with_props}; ");

    // Build optional label child with explicit `color` / `font_size` / `font_weight` or variant/size defaults.
    if let Some(arg) = elem.pos_args.first() {
        let mut lbl = match arg {
            ArgExpr::Static(_) => String::from("::iney_core::text(__btn_label)"),
            ArgExpr::Reactive(expr) => {
                format!("::iney_core::text_reactive(move || {{ {expr} }})")
            }
        };
        lbl.push_str(".text_wrap(::iney_text::TextWrap::NoWrap)");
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
            let expr = emit_prop_static_expr(ff)?;
            let _ = write!(lbl, ".font_family({expr})");
        }
        if let Some(col_prop) = find_prop(elem, "color") {
            match &col_prop.kind {
                PropKind::Static(val) => {
                    let c = emit_color_expr(val, col_prop.span)?;
                    let _ = write!(lbl, ".text_color({c})");
                }
                PropKind::Reactive(expr) => {
                    let _ = write!(lbl, ".bind_text_color(move || {{ {expr} }})");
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
            let _ = write!(
                lbl,
                ".bind_text_color(move || __btn_variant.text_color(&({theme_expr}).get()))"
            );
        }
        let _ = write!(out, "__v = __v.child({lbl}); ");
    }

    emit_child_stmts(&elem.children, "__v", &mut out)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_icon_button(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let glyph = elem
        .pos_args
        .first()
        .map(|a| emit_arg_static(a, elem.span))
        .transpose()?
        .unwrap_or_else(|| String::from("\"\""));
    let aria = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "aria_label") {
        emit_prop_static_expr(p)?
    } else {
        glyph.clone()
    };
    let click = extract_click_closure(elem)?;
    let base = format!("::iney_ui::icon_button({theme_expr}, {glyph}, {aria}, {click})");
    emit_with_props_and_children(&base, elem, &["theme", "aria_label", "click", "on_click"])
}

fn emit_badge(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = elem
        .pos_args
        .first()
        .map(|a| emit_arg_static(a, elem.span))
        .transpose()?
        .unwrap_or_else(|| String::from("\"\""));
    let accent = if let Some(p) = find_prop(elem, "accent") {
        emit_prop_static_expr(p)?
    } else if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else {
        String::from("false")
    };
    let base = format!("::iney_ui::badge({theme_expr}, {label}, {accent})");
    emit_with_props_and_children(&base, elem, &["theme", "accent"])
}

fn emit_checkbox(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = require_pos_arg(elem, 0, "checkbox label")?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "checked").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`checkbox` requires a `Signal<bool>` (2nd arg or `checked = sig`)",
        ));
    };
    let base = format!("::iney_ui::checkbox({theme_expr}, {label}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "checked", "value"])
}

fn emit_switch(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = require_pos_arg(elem, 0, "switch label")?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "on").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`switch` requires a `Signal<bool>` (2nd arg or `on = sig`)",
        ));
    };
    let base = format!("::iney_ui::switch({theme_expr}, {label}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "on", "value"])
}

fn emit_slider(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = require_pos_arg(elem, 0, "slider label")?;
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
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`slider` requires a `Signal<f32>` (2nd arg or `value = sig`)",
        ));
    };
    let base = format!("::iney_ui::slider({theme_expr}, {label}, {min}, {max}, {step}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "min", "max", "step", "value"])
}

fn emit_progress(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let sig = if let Some(a) = elem.pos_args.first() {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`progress` requires a `Signal<f32>`",
        ));
    };
    let base = format!("::iney_ui::progress({theme_expr}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "value"])
}

fn emit_progress_ring(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let sig = if let Some(a) = elem.pos_args.first() {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "value") {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`progress_ring` requires a `Signal<f32>`",
        ));
    };
    let base = format!("::iney_ui::progress_ring({theme_expr}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "value"])
}

fn emit_divider(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = if let Some(a) = elem.pos_args.first() {
        let s = emit_arg_static(a, elem.span)?;
        format!("::core::option::Option::Some({s})")
    } else if let Some(p) = find_prop(elem, "label") {
        let s = emit_prop_static_expr(p)?;
        format!("::core::option::Option::Some({s})")
    } else {
        String::from("::core::option::Option::None")
    };
    let base = format!("::iney_ui::divider({theme_expr}, {label})");
    emit_with_props_and_children(&base, elem, &["theme", "label"])
}

fn emit_kbd(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let keys = require_pos_arg(elem, 0, "kbd shortcut label")?;
    let base = format!("::iney_ui::kbd({theme_expr}, {keys})");
    emit_with_props_and_children(&base, elem, &["theme"])
}

fn emit_search_input(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let placeholder = require_pos_arg(elem, 0, "search_input placeholder")?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "query").or_else(|| find_prop(elem, "value")) {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`search_input` requires a `Signal<String>`",
        ));
    };
    let base = format!("::iney_ui::search_input({theme_expr}, {placeholder}, {sig})");
    emit_with_props_and_children(&base, elem, &["theme", "query", "value"])
}

fn emit_chip(elem: &ElementNode) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem)?;
    let label = require_pos_arg(elem, 0, "chip label")?;
    let sig = if let Some(a) = elem.pos_args.get(1) {
        emit_arg_static(a, elem.span)?
    } else if let Some(p) = find_prop(elem, "selected") {
        emit_prop_static_expr(p)?
    } else {
        return Err(DslError::new(
            elem.span.line,
            elem.span.col,
            "`chip` requires a `Signal<bool>`",
        ));
    };
    let base =
        format!("::iney_ui::chip({theme_expr}, {label}, {sig}, ::core::option::Option::None)");
    emit_with_props_and_children(&base, elem, &["theme", "selected"])
}

fn emit_scroll_area(elem: &ElementNode) -> Result<String, DslError> {
    let inner = if elem.children.len() == 1 {
        emit_root_stmt(&elem.children[0])?
    } else {
        let mut body = String::from("{ let mut __s = ::iney_core::col().w_full(); ");
        emit_child_stmts(&elem.children, "__s", &mut body)?;
        body.push_str("__s }");
        body
    };
    let base = format!("::iney_ui::scroll_area({inner})");
    emit_props_only(&base, elem, &[])
}

fn emit_custom_component(elem: &ElementNode) -> Result<String, DslError> {
    let mut args = Vec::with_capacity(elem.pos_args.len());
    for arg in &elem.pos_args {
        match arg {
            ArgExpr::Static(val) => args.push(emit_value_as_rust(val, elem.span)?),
            ArgExpr::Reactive(expr) => args.push(format!("move || {{ {expr} }}")),
        }
    }
    let base = format!("{}({})", elem.tag, args.join(", "));
    emit_with_props_and_children(&base, elem, &[])
}

fn emit_with_props_and_children(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
) -> Result<String, DslError> {
    let styled = emit_props_only(base, elem, consumed)?;
    if elem.children.is_empty() {
        return Ok(styled);
    }
    let mut out = format!("{{ let mut __v = {styled}; ");
    emit_child_stmts(&elem.children, "__v", &mut out)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_props_only(base: &str, elem: &ElementNode, consumed: &[&str]) -> Result<String, DslError> {
    let mut out = base.to_owned();
    for prop in &elem.props {
        if consumed.contains(&prop.name.as_str()) {
            continue;
        }
        apply_prop(&mut out, prop)?;
    }
    Ok(out)
}

fn apply_prop(out: &mut String, prop: &Prop) -> Result<(), DslError> {
    let name = prop.name.as_str();
    match &prop.kind {
        PropKind::EventShort { params, body } => match name {
            "click" => {
                let _ = write!(out, ".on_click(move || {{ {body}; }})");
                Ok(())
            }
            "click_async" => {
                let _ = write!(out, ".on_click_async(move || async move {{ {body}; }})");
                Ok(())
            }
            "hover" => {
                let p = params.first().map_or("_", String::as_str);
                let _ = write!(out, ".on_hover(move |{p}| {{ {body}; }})");
                Ok(())
            }
            "change" | "text_change" => {
                let p = params.first().map_or("_", String::as_str);
                let _ = write!(out, ".on_text_change(move |{p}| {{ {body}; }})");
                Ok(())
            }
            "submit" => {
                let p = params.first().map_or("_", String::as_str);
                let _ = write!(out, ".on_submit(move |{p}| {{ {body}; }})");
                Ok(())
            }
            "submit_async" => {
                let p = params.first().map_or("_", String::as_str);
                let _ = write!(
                    out,
                    ".on_submit_async(move |{p}: String| async move {{ {body}; }})"
                );
                Ok(())
            }
            "blur" => {
                let _ = write!(out, ".on_blur(move || {{ {body}; }})");
                Ok(())
            }
            "dismiss" => {
                let _ = write!(out, ".on_dismiss(move || {{ {body}; }})");
                Ok(())
            }
            "key" => {
                let p0 = params.first().map_or("_", String::as_str);
                let p1 = params.get(1).map_or("_", String::as_str);
                let _ = write!(out, ".on_key(move |{p0}, {p1}| {{ {body} }})");
                Ok(())
            }
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!(
                    "unknown short event `@{other}` (supported: @click, @click_async, @hover, @change, @submit, @submit_async, @blur, @dismiss, @key)"
                ),
            )),
        },

        PropKind::Reactive(expr) => match name {
            "bg" => {
                let _ = write!(out, ".bind_bg(move || {{ {expr} }})");
                Ok(())
            }
            "hover_bg" => {
                let _ = write!(out, ".bind_hover_bg(move || {{ {expr} }})");
                Ok(())
            }
            "active_bg" => {
                let _ = write!(out, ".bind_active_bg(move || {{ {expr} }})");
                Ok(())
            }
            "color" => {
                let _ = write!(out, ".bind_text_color(move || {{ {expr} }})");
                Ok(())
            }
            "focus_ring" => {
                let _ = write!(out, ".bind_focus_ring(move || {{ {expr} }})");
                Ok(())
            }
            "opacity" => {
                let _ = write!(out, ".bind_opacity(move || {{ {expr} }})");
                Ok(())
            }
            "transform" => {
                let _ = write!(out, ".bind_transform(move || {{ {expr} }})");
                Ok(())
            }
            "visible" => {
                let _ = write!(out, ".visible_when(move || {{ {expr} }})");
                Ok(())
            }
            "disabled" => {
                let _ = write!(out, ".bind_disabled(move || {{ {expr} }})");
                Ok(())
            }
            "cursor" => {
                let _ = write!(out, ".bind_cursor(move || {{ {expr} }})");
                Ok(())
            }
            "w" | "width" => {
                let _ = write!(out, ".bind_width(move || {{ {expr} }})");
                Ok(())
            }
            "h" | "height" => {
                let _ = write!(out, ".bind_height(move || {{ {expr} }})");
                Ok(())
            }
            "border" => {
                // Allow `border = @(1px, theme.get().border)` OR `border = @theme.get().border` (1px default).
                if let Some((w_expr, c_expr)) = split_reactive_border(expr, prop.span)? {
                    let _ = write!(out, ".bind_border({w_expr}, move || {{ {c_expr} }})");
                } else {
                    let _ = write!(out, ".bind_border(1.0_f32, move || {{ {expr} }})");
                }
                Ok(())
            }
            "text" => {
                let _ = write!(out, ".bind_text(move || {{ {expr} }})");
                Ok(())
            }
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!("property `{other}` does not support `@` reactive binding"),
            )),
        },

        PropKind::Static(val) => apply_static_prop(out, name, val, prop.span),
    }
}

fn apply_static_prop(
    out: &mut String,
    name: &str,
    val: &Value,
    span: SpanInfo,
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
                let _ = write!(out, ".padding(::iney_math::Edges::new({t}, {r}, {b}, {l}))");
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
        "m" | "margin" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let v = emit_f32(&items[0], span)?;
                let h = emit_f32(&items[1], span)?;
                let _ = write!(out, ".margin(::iney_math::Edges::symmetric({v}, {h}))");
            }
            Value::Tuple(items) if items.len() == 4 => {
                let t = emit_f32(&items[0], span)?;
                let r = emit_f32(&items[1], span)?;
                let b = emit_f32(&items[2], span)?;
                let l = emit_f32(&items[3], span)?;
                let _ = write!(out, ".margin(::iney_math::Edges::new({t}, {r}, {b}, {l}))");
            }
            _ => {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".margin(::iney_math::Edges::all({f}))");
            }
        },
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
            let a = match val {
                Value::Ident(s) => match s.as_str() {
                    "start" => "::iney_core::Align::Start",
                    "center" => "::iney_core::Align::Center",
                    "end" => "::iney_core::Align::End",
                    "stretch" => "::iney_core::Align::Stretch",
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
            let _ = write!(out, ".align({a})");
        }
        "justify" => {
            let j = match val {
                Value::Ident(s) => match s.as_str() {
                    "start" => "::iney_core::Justify::Start",
                    "center" => "::iney_core::Justify::Center",
                    "end" => "::iney_core::Justify::End",
                    "between" | "space_between" => "::iney_core::Justify::SpaceBetween",
                    "around" | "space_around" => "::iney_core::Justify::SpaceAround",
                    "evenly" | "space_evenly" => "::iney_core::Justify::SpaceEvenly",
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
            let _ = write!(out, ".justify({j})");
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
            let ov = match val {
                Value::Ident(s) => match s.as_str() {
                    "visible" => "::iney_core::Overflow::Visible",
                    "clip" | "hidden" => "::iney_core::Overflow::Clip",
                    "scroll_y" => "::iney_core::Overflow::ScrollY",
                    "scroll_x" => "::iney_core::Overflow::ScrollX",
                    "scroll" | "scroll_both" => "::iney_core::Overflow::ScrollBoth",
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
            let _ = write!(out, ".overflow({ov})");
        }

        // ---- Colors & Decoration ----
        "bg" => {
            let c = emit_color_expr(val, span)?;
            let _ = write!(out, ".bg({c})");
        }
        "hover_bg" => {
            let c = emit_color_expr(val, span)?;
            let _ = write!(out, ".hover_bg({c})");
        }
        "active_bg" => {
            let c = emit_color_expr(val, span)?;
            let _ = write!(out, ".active_bg({c})");
        }
        "color" => {
            let c = emit_color_expr(val, span)?;
            let _ = write!(out, ".text_color({c})");
        }
        "focus_ring" => {
            let c = emit_color_expr(val, span)?;
            let _ = write!(out, ".focus_ring({c})");
        }
        "border" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let w = emit_f32(&items[0], span)?;
                let c = emit_color_expr(&items[1], span)?;
                let _ = write!(out, ".border({w}, {c})");
            }
            _ => {
                let c = emit_color_expr(val, span)?;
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
                let c = emit_color_expr(&items[2], span)?;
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
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".visible({expr})");
        }
        "cursor" => {
            let c = match val {
                Value::Ident(s) => match s.as_str() {
                    "default" => "::iney_platform::CursorShape::Default",
                    "pointer" => "::iney_platform::CursorShape::Pointer",
                    "text" => "::iney_platform::CursorShape::Text",
                    "grab" => "::iney_platform::CursorShape::Grab",
                    "grabbing" => "::iney_platform::CursorShape::Grabbing",
                    "ew_resize" => "::iney_platform::CursorShape::EwResize",
                    "ns_resize" => "::iney_platform::CursorShape::NsResize",
                    "nwse_resize" => "::iney_platform::CursorShape::NwseResize",
                    "nesw_resize" => "::iney_platform::CursorShape::NeswResize",
                    "move" => "::iney_platform::CursorShape::Move",
                    "not_allowed" => "::iney_platform::CursorShape::NotAllowed",
                    "wait" => "::iney_platform::CursorShape::Wait",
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
            let _ = write!(out, ".cursor({c})");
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
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".font_family({expr})");
        }
        "text_wrap" => {
            let tw = match val {
                Value::Ident(s) => match s.as_str() {
                    "wrap" => "::iney_text::TextWrap::Wrap",
                    "nowrap" => "::iney_text::TextWrap::NoWrap",
                    "balance" => "::iney_text::TextWrap::Balance",
                    "pretty" => "::iney_text::TextWrap::Pretty",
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
            let _ = write!(out, ".text_wrap({tw})");
        }
        "trim_text_box" => {
            if matches!(val, Value::Bool(true)) {
                out.push_str(".trim_text_box()");
            }
        }

        // ---- Accessibility & Events (direct handler functions/closures) ----
        "role" => {
            let r = match val {
                Value::Ident(s) => match s.as_str() {
                    "button" => "::iney_core::Role::Button",
                    "link" => "::iney_core::Role::Link",
                    "dialog" => "::iney_core::Role::Dialog",
                    "menu" => "::iney_core::Role::Menu",
                    "list" => "::iney_core::Role::List",
                    "list_item" => "::iney_core::Role::ListItem",
                    "tab" => "::iney_core::Role::Tab",
                    "tooltip" => "::iney_core::Role::Tooltip",
                    "generic" => "::iney_core::Role::Generic",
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
            let _ = write!(out, ".role({r})");
        }
        "aria_label" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".aria_label({expr})");
        }
        "focusable" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".focusable({expr})");
        }
        "disabled" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".disabled({expr})");
        }
        "on_click" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_click({expr})");
        }
        "on_click_async" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_click_async({expr})");
        }
        "on_hover" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_hover({expr})");
        }
        "on_text_change" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_text_change({expr})");
        }
        "on_submit" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_submit({expr})");
        }
        "on_submit_async" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_submit_async({expr})");
        }
        "on_blur" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_blur({expr})");
        }
        "on_dismiss" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_dismiss({expr})");
        }
        "on_key" => {
            let expr = emit_value_as_rust(val, span)?;
            let _ = write!(out, ".on_key({expr})");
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

// ---- Helper extractors ----

fn find_prop<'a>(elem: &'a ElementNode, name: &str) -> Option<&'a Prop> {
    elem.props.iter().find(|p| p.name == name)
}

fn extract_theme_expr(elem: &ElementNode) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "theme") {
        emit_prop_static_expr(p)
    } else {
        Ok(String::from("theme"))
    }
}

fn extract_click_closure(elem: &ElementNode) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "click")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(format!("move || {{ {body}; }}"));
    }
    if let Some(p) = find_prop(elem, "on_click") {
        return emit_prop_static_expr(p);
    }
    Ok(String::from("|| {}"))
}

fn extract_async_click_closure(elem: &ElementNode) -> Result<Option<String>, DslError> {
    if let Some(p) = find_prop(elem, "click_async")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(Some(format!("move || async move {{ {body}; }}")));
    }
    if let Some(p) = find_prop(elem, "on_click_async") {
        return Ok(Some(emit_prop_static_expr(p)?));
    }
    Ok(None)
}

fn extract_loading_label_opt(elem: &ElementNode) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "loading_label") {
        let expr = emit_prop_static_expr(p)?;
        Ok(format!(
            "::std::option::Option::Some(::std::string::String::from({expr}))"
        ))
    } else {
        Ok(String::from("::std::option::Option::None"))
    }
}

fn require_pos_arg(elem: &ElementNode, idx: usize, desc: &str) -> Result<String, DslError> {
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
    emit_arg_static(arg, elem.span)
}

fn emit_arg_static(arg: &ArgExpr, span: SpanInfo) -> Result<String, DslError> {
    match arg {
        ArgExpr::Static(val) => emit_value_as_rust(val, span),
        ArgExpr::Reactive(expr) => Ok(expr.clone()),
    }
}

fn emit_prop_static_expr(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(val) => emit_value_as_rust(val, prop.span),
        PropKind::Reactive(expr) => Ok(expr.clone()),
        PropKind::EventShort { .. } => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("unexpected event handler for `{}`", prop.name),
        )),
    }
}

fn emit_value_as_rust(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
        Value::StringLit(s) => Ok(format!("{s:?}")),
        Value::Px(n) | Value::Number(n) => {
            let f = *n as f32;
            Ok(format!("{f:?}_f32"))
        }
        Value::Percent(pct) => {
            let ratio = (*pct / 100.0) as f32;
            Ok(format!("::iney_core::Length::Percent({ratio:?}_f32)"))
        }
        Value::HexColor(_) => emit_color_expr(val, span),
        Value::Bool(b) => Ok(if *b {
            String::from("true")
        } else {
            String::from("false")
        }),
        Value::Ident(id) | Value::RustExpr(id) => Ok(id.clone()),
        Value::Tuple(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                parts.push(emit_value_as_rust(item, span)?);
            }
            Ok(format!("({})", parts.join(", ")))
        }
    }
}

fn emit_f32(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
        Value::Px(n) | Value::Number(n) => {
            let f = *n as f32;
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

fn emit_prop_f32(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_f32(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be a static numeric/px value", prop.name),
        )),
    }
}

fn emit_u16(val: &Value, span: SpanInfo) -> Result<String, DslError> {
    match val {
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

fn emit_prop_u16(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_u16(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be a static weight", prop.name),
        )),
    }
}

fn emit_button_variant(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => match s.as_str() {
            "primary" => Ok(String::from("::iney_ui::ButtonVariant::Primary")),
            "secondary" => Ok(String::from("::iney_ui::ButtonVariant::Secondary")),
            "ghost" => Ok(String::from("::iney_ui::ButtonVariant::Ghost")),
            "danger" => Ok(String::from("::iney_ui::ButtonVariant::Danger")),
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!(
                    "unknown button variant `{other}` (expected primary, secondary, ghost, danger)"
                ),
            )),
        },
        PropKind::Static(Value::RustExpr(expr)) => Ok(expr.clone()),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            "expected button variant (`primary`, `secondary`, `ghost`, `danger`)",
        )),
    }
}

fn emit_button_size(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => match s.as_str() {
            "sm" => Ok(String::from("::iney_ui::ButtonSize::Sm")),
            "md" => Ok(String::from("::iney_ui::ButtonSize::Md")),
            "lg" => Ok(String::from("::iney_ui::ButtonSize::Lg")),
            other => Err(DslError::new(
                prop.span.line,
                prop.span.col,
                format!("unknown button size `{other}` (expected sm, md, lg)"),
            )),
        },
        PropKind::Static(Value::RustExpr(expr)) => Ok(expr.clone()),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            "expected button size (`sm`, `md`, `lg`)",
        )),
    }
}

fn split_reactive_border(expr: &str, span: SpanInfo) -> Result<Option<(String, String)>, DslError> {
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
