//! Zero-cost Rust code generator lowering [`DslFile`] AST directly into `iney-core` / `iney-ui`
//! builder calls with configurable crate path hygiene, scoped context resolution, `@t(...)` i18n
//! shortcuts, `@nav` router shortcuts, pure `.iney` components, and static `Component` + `slot`
//! compilation.

mod auto_capture;
mod components;
mod core_nodes;
mod props;
mod ui_widgets;
mod values;

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::ast::{DslError, DslFile, ElementNode, SpanInfo, Stmt};
pub(crate) use auto_capture::extract_component_param_idents;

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
    pub(super) shared_captures: HashSet<String>,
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
            shared_captures: HashSet::new(),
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
            shared_captures: HashSet::new(),
        }
    }

    pub(super) fn with_shared_captures(&self, shared: HashSet<String>) -> Self {
        let mut next = self.clone();
        next.shared_captures = shared;
        next
    }

    pub(super) fn wrap_closure(
        &self,
        closure_code: &str,
        body_expr: &str,
        shadowed: &[&str],
    ) -> String {
        auto_capture::wrap_with_captures(closure_code, body_expr, shadowed, &self.shared_captures)
    }
}

/// Generates a complete Rust expression (evaluating to `View`) for a parsed `.iney` file.
pub fn generate_file(
    file: &DslFile,
    track_abs_path: Option<&str>,
    paths: &CratePaths,
) -> Result<String, DslError> {
    generate_file_with_params(file, track_abs_path, paths, &[])
}

/// Generates a complete Rust expression for a parsed `.iney` file or `include_component!` body,
/// automatically cloning any shared local `let` bindings or component parameters captured by
/// multiple reactive/event closures.
pub fn generate_file_with_params(
    file: &DslFile,
    track_abs_path: Option<&str>,
    paths: &CratePaths,
    param_names: &[String],
) -> Result<String, DslError> {
    let shared = auto_capture::collect_shared_bindings(&file.items, param_names);
    let scoped = paths.with_shared_captures(shared);
    let paths = &scoped;
    if file.items.is_empty() {
        return Err(DslError::new(
            1,
            1,
            "empty `.iney` file: expected at least one root UI node",
        ));
    }

    // Separate leading `let ... = ...` setup bindings from the UI tree items.
    let mut let_prefix = String::new();
    let mut first_ui = 0_usize;
    while let Some(Stmt::Let { code, .. }) = file.items.get(first_ui) {
        let _ = write!(let_prefix, "{code}; ");
        first_ui += 1;
    }
    let ui_items = &file.items[first_ui..];
    if ui_items.is_empty() {
        let span = file
            .items
            .last()
            .map_or(SpanInfo { line: 1, col: 1 }, stmt_span);
        return Err(DslError::new(
            span.line,
            span.col,
            "`.iney` block contains only `let` bindings and no root UI node",
        ));
    }

    let ui_body = if ui_items.len() == 1 {
        emit_root_stmt(&ui_items[0], paths)?
    } else {
        // Multiple top-level nodes are implicitly wrapped in a root vertical column.
        let mut out = format!("{{ let mut __v = {}::col().w_full(); ", paths.core);
        emit_child_stmts(ui_items, "__v", &mut out, paths)?;
        out.push_str("__v }");
        out
    };

    let body = if let_prefix.is_empty() {
        ui_body
    } else {
        format!("{{ {let_prefix}{ui_body} }}")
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

fn stmt_span(stmt: &Stmt) -> SpanInfo {
    match stmt {
        Stmt::Element(e) => e.span,
        Stmt::When { span, .. }
        | Stmt::If { span, .. }
        | Stmt::For { span, .. }
        | Stmt::Slot { span, .. }
        | Stmt::ViewExpr { span, .. }
        | Stmt::ChildrenExpr { span, .. }
        | Stmt::Let { span, .. } => *span,
    }
}

pub(super) fn emit_root_stmt(stmt: &Stmt, paths: &CratePaths) -> Result<String, DslError> {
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
        Stmt::ChildrenExpr { span, .. } => Err(DslError::new(
            span.line,
            span.col,
            "`@children` must be placed inside a container such as `col` or `row`",
        )),
        Stmt::Let { span, .. } => Err(DslError::new(
            span.line,
            span.col,
            "`let` binding must precede a UI node inside a block",
        )),
    }
}

pub(super) fn emit_when(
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
    let cond_closure = paths.wrap_closure(&format!("move || ({cond})"), cond, &[]);
    if children.len() == 1
        && matches!(
            children[0],
            Stmt::Element(_) | Stmt::ViewExpr { .. } | Stmt::When { .. }
        )
    {
        let inner = emit_root_stmt(&children[0], paths)?;
        return Ok(format!("({inner}).visible_when({cond_closure})"));
    }
    let mut out = format!(
        "{{ let mut __v = {}::col().w_full().visible_when({cond_closure}); ",
        paths.core
    );
    emit_child_stmts(children, "__v", &mut out, paths)?;
    out.push_str("__v }");
    Ok(out)
}

pub(super) fn emit_child_stmts(
    stmts: &[Stmt],
    var: &str,
    out: &mut String,
    paths: &CratePaths,
) -> Result<(), DslError> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { code, .. } => {
                let _ = write!(out, "{code}; ");
            }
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
            Stmt::ChildrenExpr { code, .. } => {
                let _ = write!(out, "{var} = {var}.children({code}); ");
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
        "col" => {
            props::emit_with_props_and_children(&format!("{}::col()", paths.core), elem, &[], paths)
        }
        "row" => {
            props::emit_with_props_and_children(&format!("{}::row()", paths.core), elem, &[], paths)
        }
        "stack" => props::emit_with_props_and_children(
            &format!("{}::stack()", paths.core),
            elem,
            &[],
            paths,
        ),
        "grid" => props::emit_with_props_and_children(
            &format!("{}::grid()", paths.core),
            elem,
            &[],
            paths,
        ),
        "scroll" | "scroll_y" => props::emit_with_props_and_children(
            &format!("{}::scroll_y()", paths.core),
            elem,
            &[],
            paths,
        ),
        "scroll_x" => props::emit_with_props_and_children(
            &format!("{}::scroll_x()", paths.core),
            elem,
            &[],
            paths,
        ),
        "spacer" => props::emit_with_props_and_children(
            &format!("{}::row().flex_grow(1.0_f32)", paths.core),
            elem,
            &[],
            paths,
        ),
        "text" => core_nodes::emit_text(elem, paths),
        "text_input" => core_nodes::emit_text_input(elem, paths),
        "image" => core_nodes::emit_image(elem, paths),
        "virtual_list" => core_nodes::emit_virtual_list(elem, paths),
        "modal" => core_nodes::emit_modal(elem, paths),
        "popover" => core_nodes::emit_popover(elem, paths),

        // ---- `iney-ui` themed components ----
        "card" => ui_widgets::emit_card(elem, paths),
        "button" => ui_widgets::emit_button(elem, paths),
        "async_button" => ui_widgets::emit_async_button(elem, paths),
        "action_button" => ui_widgets::emit_action_button(elem, paths),
        "icon_button" => ui_widgets::emit_icon_button(elem, paths),
        "icon" => ui_widgets::emit_icon(elem, paths),
        "tool_button" => ui_widgets::emit_tool_button(elem, paths),
        "tool_button_toggle" => ui_widgets::emit_tool_button_toggle(elem, paths),
        "hairline" => ui_widgets::emit_hairline(elem, paths),
        "badge" => ui_widgets::emit_badge(elem, paths),
        "checkbox" => ui_widgets::emit_checkbox(elem, paths),
        "switch" => ui_widgets::emit_switch(elem, paths),
        "slider" => ui_widgets::emit_slider(elem, paths),
        "progress" => ui_widgets::emit_progress(elem, paths),
        "progress_ring" => ui_widgets::emit_progress_ring(elem, paths),
        "divider" => ui_widgets::emit_divider(elem, paths),
        "kbd" => ui_widgets::emit_kbd(elem, paths),
        "search_input" => ui_widgets::emit_search_input(elem, paths),
        "chip" => ui_widgets::emit_chip(elem, paths),
        "scroll_area" => ui_widgets::emit_scroll_area(elem, paths),

        // ---- Custom user Rust or `.iney` component (`MyCard(...)` or `my_widget(...)`) ----
        _ => components::emit_custom_component(elem, paths),
    }
}
