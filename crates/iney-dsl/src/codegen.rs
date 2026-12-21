//! Zero-cost Rust code generator lowering [`DslFile`] AST directly into `iney-core` / `iney-ui`
//! builder calls with configurable crate path hygiene, scoped context resolution, `@t(...)` i18n
//! shortcuts, `@nav` router shortcuts, and static `Component` + named `slot` compilation.

use std::fmt::Write as _;

use crate::ast::{ArgExpr, DslError, DslFile, ElementNode, Prop, PropKind, SpanInfo, Stmt, Value};
use crate::color::emit_color_expr;
use crate::parser::{
    find_top_level_assign, is_single_balanced_group, is_valid_ident, split_top_level,
};

/// Target Rust module paths used by generated code.
///
/// Direct `iney-dsl` invocations use [`CratePaths::direct`] (`::iney_core`, `::iney_ui`, ...).
/// Facade wrappers such as `iney::ui!` use [`CratePaths::with_root`] so users depending only on
/// `iney` never need internal sub-crates in their `Cargo.toml`.
#[derive(Debug, Clone)]
pub struct CratePaths {
    pub core: String,
    pub ui: String,
    pub math: String,
    pub platform: String,
    pub text: String,
    pub reactive: String,
    pub i18n: String,
    pub router: String,
}

impl Default for CratePaths {
    fn default() -> Self {
        Self::direct()
    }
}

impl CratePaths {
    /// Direct workspace sub-crate paths (`::iney_core`, `::iney_ui`, ...).
    pub fn direct() -> Self {
        Self {
            core: String::from("::iney_core"),
            ui: String::from("::iney_ui"),
            math: String::from("::iney_math"),
            platform: String::from("::iney_platform"),
            text: String::from("::iney_text"),
            reactive: String::from("::iney_reactive"),
            i18n: String::from("::iney_i18n"),
            router: String::from("::iney_router"),
        }
    }

    /// Rooted paths under a facade module such as `__INEY_ROOT_SENTINEL__` or `::iney::__private`.
    pub fn with_root(root: &str) -> Self {
        let r = root.trim().trim_end_matches("::");
        Self {
            core: format!("{r}::core"),
            ui: format!("{r}::ui"),
            math: format!("{r}::math"),
            platform: format!("{r}::platform"),
            text: format!("{r}::text"),
            reactive: format!("{r}::reactive"),
            i18n: format!("{r}::i18n"),
            router: format!("{r}::router"),
        }
    }
}

/// Generates a complete Rust expression (evaluating to `View`) for a parsed `.iney` file.
pub fn generate_file(
    file: &DslFile,
    track_abs_path: Option<&str>,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if file.items.is_empty() {
        return Err(DslError::new(
            1,
            1,
            "empty `.iney` file: expected at least one root UI node",
        ));
    }

    let body = if file.items.len() == 1 {
        emit_root_stmt(&file.items[0], paths)?
    } else {
        // Multiple top-level nodes are implicitly wrapped in a root vertical column.
        let mut out = format!("{{ let mut __v = {}::col().w_full(); ", paths.core);
        emit_child_stmts(&file.items, "__v", &mut out, paths)?;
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

fn emit_root_stmt(stmt: &Stmt, paths: &CratePaths) -> Result<String, DslError> {
    match stmt {
        Stmt::Element(elem) => emit_element(elem, paths),
        Stmt::ViewExpr { code, .. } => Ok(format!("{}::Component::render({code})", paths.core)),
        Stmt::When {
            cond,
            children,
            span,
        } => emit_when(cond, children, *span, paths),
        Stmt::If {
            cond,
            then_branch,
            else_branch,
            span,
        } => {
            if then_branch.len() == 1 && else_branch.len() == 1 {
                let t = emit_root_stmt(&then_branch[0], paths)?;
                let e = emit_root_stmt(&else_branch[0], paths)?;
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
        Stmt::Slot { name, span, .. } => Err(DslError::new(
            span.line,
            span.col,
            format!("`slot {name}` can only be used as a direct child of a custom component"),
        )),
    }
}

fn emit_when(
    cond: &str,
    children: &[Stmt],
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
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
        let inner = emit_root_stmt(&children[0], paths)?;
        return Ok(format!("({inner}).visible_when(move || ({cond}))"));
    }
    let mut out = format!(
        "{{ let mut __v = {}::col().w_full().visible_when(move || ({cond})); ",
        paths.core
    );
    emit_child_stmts(children, "__v", &mut out, paths)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_child_stmts(
    stmts: &[Stmt],
    var: &str,
    out: &mut String,
    paths: &CratePaths,
) -> Result<(), DslError> {
    for stmt in stmts {
        match stmt {
            Stmt::Element(elem) => {
                let expr = emit_element(elem, paths)?;
                let _ = write!(out, "{var} = {var}.child({expr}); ");
            }
            Stmt::ViewExpr { code, .. } => {
                let _ = write!(
                    out,
                    "{var} = {var}.child({}::Component::render({code})); ",
                    paths.core
                );
            }
            Stmt::When {
                cond,
                children,
                span,
            } => {
                let expr = emit_when(cond, children, *span, paths)?;
                let _ = write!(out, "{var} = {var}.child({expr}); ");
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let _ = write!(out, "if ({cond}) {{ ");
                emit_child_stmts(then_branch, var, out, paths)?;
                out.push_str("} ");
                if !else_branch.is_empty() {
                    out.push_str("else { ");
                    emit_child_stmts(else_branch, var, out, paths)?;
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
                emit_child_stmts(children, var, out, paths)?;
                out.push_str("} ");
            }
            Stmt::Slot { name, span, .. } => {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!(
                        "`slot {name}` can only be used as a direct child of a custom component"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn emit_element(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    match elem.tag.as_str() {
        // ---- Core layout & primitive nodes (work without `iney-ui`) ----
        "col" => emit_with_props_and_children(&format!("{}::col()", paths.core), elem, &[], paths),
        "row" => emit_with_props_and_children(&format!("{}::row()", paths.core), elem, &[], paths),
        "stack" => {
            emit_with_props_and_children(&format!("{}::stack()", paths.core), elem, &[], paths)
        }
        "grid" => {
            emit_with_props_and_children(&format!("{}::grid()", paths.core), elem, &[], paths)
        }
        "scroll" | "scroll_y" => {
            emit_with_props_and_children(&format!("{}::scroll_y()", paths.core), elem, &[], paths)
        }
        "scroll_x" => {
            emit_with_props_and_children(&format!("{}::scroll_x()", paths.core), elem, &[], paths)
        }
        "spacer" => emit_with_props_and_children(
            &format!("{}::row().flex_grow(1.0_f32)", paths.core),
            elem,
            &[],
            paths,
        ),
        "text" => emit_text(elem, paths),
        "text_input" => emit_text_input(elem, paths),
        "image" => emit_image(elem, paths),
        "virtual_list" => emit_virtual_list(elem, paths),
        "modal" => emit_modal(elem, paths),
        "popover" => emit_popover(elem, paths),

        // ---- `iney-ui` themed components ----
        "card" => emit_card(elem, paths),
        "button" => emit_button(elem, paths),
        "async_button" => emit_async_button(elem, paths),
        "action_button" => emit_action_button(elem, paths),
        "icon_button" => emit_icon_button(elem, paths),
        "badge" => emit_badge(elem, paths),
        "checkbox" => emit_checkbox(elem, paths),
        "switch" => emit_switch(elem, paths),
        "slider" => emit_slider(elem, paths),
        "progress" => emit_progress(elem, paths),
        "progress_ring" => emit_progress_ring(elem, paths),
        "divider" => emit_divider(elem, paths),
        "kbd" => emit_kbd(elem, paths),
        "search_input" => emit_search_input(elem, paths),
        "chip" => emit_chip(elem, paths),
        "scroll_area" => emit_scroll_area(elem, paths),

        // ---- Custom user Rust component (`MyCard(title = "A")` or `my_widget(a, b)`) ----
        _ => emit_custom_component(elem, paths),
    }
}

// ---- Core primitives ----

fn emit_text(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_text_input(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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
    emit_with_props_and_children(&base, elem, &["placeholder", "value"], paths)
}

fn emit_image(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_virtual_list(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_modal(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_popover(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

// ---- `iney-ui` themed components ----

fn emit_card(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_async_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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
        format!("move || async move {{ {body}; }}")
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

fn emit_action_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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
           let (__btn_px, __btn_py, __btn_font_sz) = ({size_expr}).metrics(); \
           let _ = (__btn_theme, __btn_variant, __btn_px, __btn_py, __btn_font_sz); ",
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
            lbl.push_str(".bind_text_color(move || __btn_variant.text_color(&__btn_theme.get()))");
        }
        let _ = write!(out, "__v = __v.child({lbl}); ");
    }

    emit_child_stmts(&elem.children, "__v", &mut out, paths)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_icon_button(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_badge(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_checkbox(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_switch(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_slider(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_progress(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_progress_ring(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_divider(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_kbd(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    let theme_expr = extract_theme_expr(elem, paths)?;
    let keys = require_pos_arg(elem, 0, "kbd shortcut label", paths)?;
    let base = format!("{}::kbd({theme_expr}, {keys})", paths.ui);
    emit_with_props_and_children(&base, elem, &["theme"], paths)
}

fn emit_search_input(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_chip(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_scroll_area(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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

// ---- Static Custom Components (`#[component]`, named props, named slots, legacy fn) ----

fn is_pascal_case_tag(tag: &str) -> bool {
    tag.rsplit("::")
        .next()
        .and_then(|seg| seg.chars().next())
        .is_some_and(|ch| ch.is_ascii_uppercase())
}

fn emit_custom_component(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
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
                    if params.is_empty() {
                        let _ = write!(base, ".{method}(move || {{ {body}; }})");
                    } else {
                        let p = params.join(", ");
                        let _ = write!(base, ".{method}(move |{p}| {{ {body}; }})");
                    }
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
                    Stmt::Element(_) | Stmt::ViewExpr { .. } | Stmt::When { .. }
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
                | "click_async"
                | "hover"
                | "change"
                | "text_change"
                | "submit"
                | "submit_async"
                | "blur"
                | "dismiss"
                | "key"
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
                | "p"
                | "padding"
                | "px"
                | "py"
                | "m"
                | "margin"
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
                | "focus_ring"
                | "border"
                | "rounded"
                | "radius"
                | "shadow"
                | "opacity"
                | "visible"
                | "cursor"
                | "font_size"
                | "font_weight"
                | "font_family"
                | "text_wrap"
                | "trim_text_box"
                | "role"
                | "aria_label"
                | "focusable"
                | "disabled"
                | "on_click"
                | "on_click_async"
                | "on_hover"
                | "on_text_change"
                | "on_submit"
                | "on_submit_async"
                | "on_blur"
                | "on_dismiss"
                | "on_key"
        ),
    }
}

fn emit_with_props_and_children(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    let styled = emit_props_only(base, elem, consumed, paths)?;
    if elem.children.is_empty() {
        return Ok(styled);
    }
    let mut out = format!("{{ let mut __v = {styled}; ");
    emit_child_stmts(&elem.children, "__v", &mut out, paths)?;
    out.push_str("__v }");
    Ok(out)
}

fn emit_props_only(
    base: &str,
    elem: &ElementNode,
    consumed: &[&str],
    paths: &CratePaths,
) -> Result<String, DslError> {
    let mut out = base.to_owned();
    for prop in &elem.props {
        if consumed.contains(&prop.name.as_str()) {
            continue;
        }
        apply_prop(&mut out, prop, paths)?;
    }
    Ok(out)
}

fn apply_prop(out: &mut String, prop: &Prop, paths: &CratePaths) -> Result<(), DslError> {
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
                    "unknown short event `@{other}` (supported: @click, @click_async, @nav, @replace, @hover, @change, @submit, @submit_async, @blur, @dismiss, @key)"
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
                if let Some((w_expr, c_expr)) = split_reactive_border(expr, prop.span)? {
                    let _ = write!(out, ".bind_border({w_expr}, move || {{ {c_expr} }})");
                } else {
                    let _ = write!(out, ".bind_border(1.0_f32, move || {{ {expr} }})");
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
        "m" | "margin" => match val {
            Value::Tuple(items) if items.len() == 2 => {
                let v = emit_f32(&items[0], span)?;
                let h = emit_f32(&items[1], span)?;
                let _ = write!(out, ".margin({}::Edges::symmetric({v}, {h}))", paths.math);
            }
            Value::Tuple(items) if items.len() == 4 => {
                let t = emit_f32(&items[0], span)?;
                let r = emit_f32(&items[1], span)?;
                let b = emit_f32(&items[2], span)?;
                let l = emit_f32(&items[3], span)?;
                let _ = write!(
                    out,
                    ".margin({}::Edges::new({t}, {r}, {b}, {l}))",
                    paths.math
                );
            }
            _ => {
                let f = emit_f32(val, span)?;
                let _ = write!(out, ".margin({}::Edges::all({f}))", paths.math);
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
                    "tooltip" => "Tooltip",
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

// ---- Scoped context shortcuts (`@t(...)`, `@nav`, implicit `Theme`) ----

/// Lowers a reactive expression `expr` (already stripped of leading `@`) into a `Fn() -> ...`
/// closure expression.
///
/// Recognizes the zero-boilerplate i18n shortcut `t("key")` / `t("key", n = count.get(), ...)`
/// and resolves `I18n` from scoped context **once** at build time (0 ns lookup on updates).
fn emit_reactive_closure(
    expr: &str,
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if let Some(i18n_closure) = try_emit_i18n_shortcut(expr, span, paths)? {
        return Ok(i18n_closure);
    }
    Ok(format!("move || {{ {expr} }}"))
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

    let key_expr = parts[0];
    if parts.len() == 1 {
        return Ok(Some(format!(
            "{{ let __i18n = {reactive}::use_context::<{i18n}::I18n>(); \
                move || {{ __i18n.t({key_expr}) }} }}",
            reactive = paths.reactive,
            i18n = paths.i18n,
        )));
    }

    let arg_count = parts.len() - 1;
    let mut args_builder = format!("{}::Args::with_capacity({arg_count}_usize)", paths.i18n);
    for arg_item in &parts[1..] {
        if let Some(eq_idx) = find_top_level_assign(arg_item) {
            let lhs = arg_item[..eq_idx].trim();
            let rhs = arg_item[eq_idx + 1..].trim();
            if !is_valid_ident(lhs) || rhs.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("invalid `@t(...)` argument `{arg_item}` (expected `name = expr`)"),
                ));
            }
            let _ = write!(args_builder, ".with({lhs:?}, {rhs})");
        } else if let Some((lhs, rhs)) = arg_item.split_once("=>") {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            if lhs.is_empty() || rhs.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("invalid `@t(...)` argument `{arg_item}`"),
                ));
            }
            let _ = write!(args_builder, ".with({lhs}, {rhs})");
        } else {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("expected named argument `name = expr` in `@t(...)`, found `{arg_item}`"),
            ));
        }
    }

    Ok(Some(format!(
        "{{ let __i18n = {reactive}::use_context::<{i18n}::I18n>(); \
            move || {{ __i18n.t_args({key_expr}, &{args_builder}) }} }}",
        reactive = paths.reactive,
        i18n = paths.i18n,
    )))
}

/// Emits a zero-lookup click closure backed by `use_context::<Router>()` captured once at build time.
///
/// Supports `@nav = "/settings"`, `@nav = back`, `@nav = forward`, and `@replace = "/home"`.
fn emit_router_nav_closure(target_expr: &str, replace: bool, paths: &CratePaths) -> String {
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
    format!(
        "{{ let __router = {reactive}::use_context::<{router}::Router>(); \
            move || {{ {call} }} }}",
        reactive = paths.reactive,
        router = paths.router,
    )
}

// ---- Helper extractors ----

fn find_prop<'a>(elem: &'a ElementNode, name: &str) -> Option<&'a Prop> {
    elem.props.iter().find(|p| p.name == name)
}

fn extract_theme_expr(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "theme") {
        emit_prop_static_expr(p, paths)
    } else {
        Ok(format!(
            "{}::use_context::<{}::Theme>()",
            paths.reactive, paths.ui
        ))
    }
}

fn extract_click_closure(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "click")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(format!("move || {{ {body}; }}"));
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

fn extract_async_click_closure(
    elem: &ElementNode,
    paths: &CratePaths,
) -> Result<Option<String>, DslError> {
    if let Some(p) = find_prop(elem, "click_async")
        && let PropKind::EventShort { body, .. } = &p.kind
    {
        return Ok(Some(format!("move || async move {{ {body}; }}")));
    }
    if let Some(p) = find_prop(elem, "on_click_async") {
        return Ok(Some(emit_prop_static_expr(p, paths)?));
    }
    Ok(None)
}

fn extract_loading_label_opt(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    if let Some(p) = find_prop(elem, "loading_label") {
        let expr = emit_prop_static_expr(p, paths)?;
        Ok(format!(
            "::std::option::Option::Some(::std::string::String::from({expr}))"
        ))
    } else {
        Ok(String::from("::std::option::Option::None"))
    }
}

fn require_pos_arg(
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

fn emit_arg_static(arg: &ArgExpr, span: SpanInfo, paths: &CratePaths) -> Result<String, DslError> {
    match arg {
        ArgExpr::Static(val) => emit_value_as_rust(val, span, paths),
        ArgExpr::Reactive(expr) => Ok(expr.clone()),
    }
}

fn emit_prop_static_expr(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_value_as_rust(val: &Value, span: SpanInfo, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_f32(val: &Value, span: SpanInfo) -> Result<String, DslError> {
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

fn emit_usize(val: &Value, span: SpanInfo) -> Result<String, DslError> {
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

fn emit_prop_usize(prop: &Prop) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(v) => emit_usize(v, prop.span),
        _ => Err(DslError::new(
            prop.span.line,
            prop.span.col,
            format!("`{}` must be an integer expression", prop.name),
        )),
    }
}

fn emit_u16(val: &Value, span: SpanInfo) -> Result<String, DslError> {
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

fn emit_anchor_placement(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
    match &prop.kind {
        PropKind::Static(Value::Ident(s)) => {
            let variant = match s.as_str() {
                "bottom" | "bottom_start" => "BottomStart",
                "bottom_end" => "BottomEnd",
                "top" | "top_start" => "TopStart",
                "top_end" => "TopEnd",
                "right" | "right_start" => "RightStart",
                "left" | "left_start" => "LeftStart",
                other => {
                    return Err(DslError::new(
                        prop.span.line,
                        prop.span.col,
                        format!(
                            "unknown popover placement `{other}` (expected bottom_start, bottom_end, top_start, top_end, right_start, left_start)"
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

fn emit_button_variant(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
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

fn emit_button_size(prop: &Prop, paths: &CratePaths) -> Result<String, DslError> {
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
