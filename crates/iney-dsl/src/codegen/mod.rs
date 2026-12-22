//! Zero-cost Rust code generator lowering [`DslFile`] AST directly into `iney-core` / `iney-ui`
//! builder calls with configurable crate path hygiene, single-hoisted `Theme` context, Sass
//! `$token` variables, `state`/`signal`/`computed`/`memo` reactive sugar, reactive `@for`/`@if`/
//! `@match`, `@t(...)` i18n shortcuts, `@nav` router shortcuts, pure `.iney` components, and
//! static `Component` + `slot` compilation.

mod auto_capture;
mod components;
mod core_nodes;
mod props;
mod sugar;
mod ui_widgets;
mod values;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::ast::{DslError, DslFile, ElementNode, SpanInfo, Stmt};
use crate::parser::{find_top_level_assign, is_valid_ident, split_top_level};
pub(crate) use sugar::{ComponentParamInfo, extract_component_param_info};

/// Target Rust module paths and lexical codegen context used by generated code.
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
    pub(super) reactive_env: HashMap<String, sugar::BindingKind>,
    pub(super) has_hoisted_theme: bool,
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
            reactive_env: HashMap::new(),
            has_hoisted_theme: false,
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
            reactive_env: HashMap::new(),
            has_hoisted_theme: false,
        }
    }

    pub(super) fn with_context(
        &self,
        shared: HashSet<String>,
        reactive_env: HashMap<String, sugar::BindingKind>,
        has_hoisted_theme: bool,
    ) -> Self {
        let mut next = self.clone();
        next.shared_captures = shared;
        next.reactive_env = reactive_env;
        next.has_hoisted_theme = has_hoisted_theme;
        next
    }

    pub(super) fn without_reactive_names(&self, shadowed: &[String]) -> Self {
        if shadowed.is_empty() {
            return self.clone();
        }
        let mut next = self.clone();
        for name in shadowed {
            next.reactive_env.remove(name);
        }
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
    generate_file_with_params(file, track_abs_path, paths, &ComponentParamInfo::default())
}

/// Generates a complete Rust expression for a parsed `.iney` file or `include_component!` body,
/// automatically cloning shared bindings, wrapping shared `impl Fn` params in `Rc`, hoisting
/// `Theme` context once when needed, and lowering reactive/Sass sugar with zero runtime overhead.
pub(crate) fn generate_file_with_params(
    file: &DslFile,
    track_abs_path: Option<&str>,
    paths: &CratePaths,
    param_info: &ComponentParamInfo,
) -> Result<String, DslError> {
    if file.items.is_empty() {
        return Err(DslError::new(
            1,
            1,
            "empty `.iney` file: expected at least one root UI node",
        ));
    }

    let plan =
        auto_capture::analyze_captures(&file.items, &param_info.cloneable, &param_info.fn_params);
    let reactive_env = sugar::collect_reactive_env(&file.items, &param_info.reactive);
    let needs_theme = sugar::stmts_need_hoisted_theme(&file.items);
    let scoped = paths.with_context(plan.shared, reactive_env, needs_theme);
    let paths = &scoped;

    let mut prefix = String::new();
    if needs_theme {
        let _ = write!(
            prefix,
            "let __theme: {ui}::Theme = {reactive}::use_context::<{ui}::Theme>(); ",
            ui = paths.ui,
            reactive = paths.reactive,
        );
    }
    for fn_param in &plan.rc_wrap_params {
        let _ = write!(prefix, "let {fn_param} = ::std::rc::Rc::new({fn_param}); ");
    }

    // Separate leading setup bindings (`let`, `state`, `signal`, `computed`, `memo`) from UI items.
    let mut first_ui = 0_usize;
    while let Some(stmt) = file.items.get(first_ui) {
        if !emit_binding_stmt(stmt, &mut prefix, paths)? {
            break;
        }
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
            "`.iney` block contains only bindings and no root UI node",
        ));
    }

    let ui_body = if ui_items.len() == 1 {
        emit_root_stmt(&ui_items[0], paths)?
    } else {
        let mut out = format!("{{ let mut __v = {}::col().w_full(); ", paths.core);
        emit_child_stmts(ui_items, "__v", &mut out, paths)?;
        out.push_str("__v }");
        out
    };

    let body = if prefix.is_empty() {
        ui_body
    } else {
        format!("{{ {prefix}{ui_body} }}")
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

pub(super) fn emit_binding_stmt(
    stmt: &Stmt,
    out: &mut String,
    paths: &CratePaths,
) -> Result<bool, DslError> {
    match stmt {
        Stmt::Let { code, .. } => {
            let _ = write!(out, "{code}; ");
            Ok(true)
        }
        Stmt::State { name, ty, init, .. } => {
            if let Some(ty_str) = ty {
                let _ = write!(
                    out,
                    "let {name}: {r}::Signal<{ty_str}> = {r}::create_signal({init}); ",
                    r = paths.reactive,
                );
            } else {
                let _ = write!(
                    out,
                    "let {name} = {r}::create_signal({init}); ",
                    r = paths.reactive,
                );
            }
            Ok(true)
        }
        Stmt::SignalBind { name, expr, .. } => {
            let _ = write!(out, "let {name} = {expr}; ");
            Ok(true)
        }
        Stmt::Computed { name, expr, span } => {
            let res =
                sugar::rewrite_expr(expr, sugar::RewriteMode::Reactive, false, &[], *span, paths)?;
            let body = sugar::format_body_with_theme(&res, sugar::RewriteMode::Reactive);
            let cl = paths.wrap_closure(&format!("move || {{ {body} }}"), &res.code, &[]);
            let _ = write!(out, "let {name} = {cl}; ");
            Ok(true)
        }
        Stmt::Memo { name, expr, span } => {
            let res =
                sugar::rewrite_expr(expr, sugar::RewriteMode::Reactive, false, &[], *span, paths)?;
            let body = sugar::format_body_with_theme(&res, sugar::RewriteMode::Reactive);
            let cl = paths.wrap_closure(&format!("move || {{ {body} }}"), &res.code, &[]);
            let _ = write!(out, "let {name} = {}::create_memo({cl}); ", paths.reactive);
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn stmt_span(stmt: &Stmt) -> SpanInfo {
    match stmt {
        Stmt::Element(e) => e.span,
        Stmt::When { span, .. }
        | Stmt::If { span, .. }
        | Stmt::ReactiveIf { span, .. }
        | Stmt::ReactiveMatch { span, .. }
        | Stmt::For { span, .. }
        | Stmt::ReactiveFor { span, .. }
        | Stmt::Slot { span, .. }
        | Stmt::ViewExpr { span, .. }
        | Stmt::ChildrenExpr { span, .. }
        | Stmt::Let { span, .. }
        | Stmt::State { span, .. }
        | Stmt::SignalBind { span, .. }
        | Stmt::Computed { span, .. }
        | Stmt::Memo { span, .. } => *span,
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
        Stmt::ReactiveIf {
            cond,
            is_if_let,
            then_branch,
            else_branch,
            span,
        } => emit_reactive_if(cond, *is_if_let, then_branch, else_branch, *span, paths),
        Stmt::ReactiveMatch {
            scrutinee,
            arms,
            span,
        } => emit_reactive_match(scrutinee, arms, *span, paths),
        Stmt::For { span, .. } | Stmt::ReactiveFor { span, .. } => Err(DslError::new(
            span.line,
            span.col,
            "top-level `for` / `@for` must be nested inside a container such as `col`, `row`, or `scroll_y`",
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
        Stmt::Let { span, .. }
        | Stmt::State { span, .. }
        | Stmt::SignalBind { span, .. }
        | Stmt::Computed { span, .. }
        | Stmt::Memo { span, .. } => Err(DslError::new(
            span.line,
            span.col,
            "binding statement must precede a UI node inside a block",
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
    let res = sugar::rewrite_expr(cond, sugar::RewriteMode::Reactive, false, &[], span, paths)?;
    let cond_closure = if res.used_theme {
        let body = sugar::format_body_with_theme(&res, sugar::RewriteMode::Reactive);
        paths.wrap_closure(
            &format!(
                "move || {{ let __t = __theme.get(); {core}::IntoReactive::<bool>::resolve_reactive({expr}) }}",
                core = paths.core,
                expr = res.code,
            ),
            &body,
            &[],
        )
    } else if res.code == cond
        && (cond.contains("==")
            || cond.contains("!=")
            || cond.contains('<')
            || cond.contains('>')
            || cond.contains("&&")
            || cond.contains("||")
            || cond.starts_with('!'))
    {
        paths.wrap_closure(&format!("move || ({})", res.code), &res.code, &[])
    } else {
        paths.wrap_closure(
            &format!(
                "move || {core}::IntoReactive::<bool>::resolve_reactive({expr})",
                core = paths.core,
                expr = res.code,
            ),
            &res.code,
            &[],
        )
    };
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

/// Emits a block of statements evaluating to a single `View` (supporting leading bindings).
pub(super) fn emit_branch_view(
    stmts: &[Stmt],
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if stmts.is_empty() {
        return Ok(format!("{}::row().visible(false)", paths.core));
    }
    let mut prefix = String::new();
    let mut idx = 0_usize;
    while let Some(stmt) = stmts.get(idx) {
        if !emit_binding_stmt(stmt, &mut prefix, paths)? {
            break;
        }
        idx += 1;
    }
    let rest = &stmts[idx..];
    if rest.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            "branch contains only bindings and no UI node",
        ));
    }
    let view_expr = if rest.len() == 1
        && !matches!(
            rest[0],
            Stmt::For { .. } | Stmt::ReactiveFor { .. } | Stmt::ChildrenExpr { .. }
        ) {
        emit_root_stmt(&rest[0], paths)?
    } else {
        let mut out = format!("{{ let mut __v = {}::col().w_full(); ", paths.core);
        emit_child_stmts(rest, "__v", &mut out, paths)?;
        out.push_str("__v }");
        out
    };
    if prefix.is_empty() {
        Ok(view_expr)
    } else {
        Ok(format!("{{ {prefix}{view_expr} }}"))
    }
}

/// Emits a block of statements evaluating to `Vec<View>` (used by `@for` item and `empty` bodies).
fn emit_stmts_as_vec(stmts: &[Stmt], paths: &CratePaths) -> Result<String, DslError> {
    if stmts.len() == 1
        && matches!(
            stmts[0],
            Stmt::Element(_)
                | Stmt::ViewExpr { .. }
                | Stmt::When { .. }
                | Stmt::ReactiveIf { .. }
                | Stmt::ReactiveMatch { .. }
        )
    {
        let expr = emit_root_stmt(&stmts[0], paths)?;
        return Ok(format!("::std::vec![{expr}]"));
    }
    let mut out = String::from(
        "{ #[allow(clippy::vec_init_then_push)] let mut __items_out = ::std::vec::Vec::new(); ",
    );
    for stmt in stmts {
        if emit_binding_stmt(stmt, &mut out, paths)? {
            continue;
        }
        match stmt {
            Stmt::Element(elem) => {
                let expr = emit_element(elem, paths)?;
                let _ = write!(out, "__items_out.push({expr}); ");
            }
            Stmt::ViewExpr { code, .. } => {
                let _ = write!(
                    out,
                    "__items_out.push({}::Component::render({code})); ",
                    paths.core
                );
            }
            Stmt::ChildrenExpr { code, .. } => {
                let _ = write!(out, "__items_out.extend({code}); ");
            }
            Stmt::When {
                cond,
                children,
                span,
            } => {
                let expr = emit_when(cond, children, *span, paths)?;
                let _ = write!(out, "__items_out.push({expr}); ");
            }
            Stmt::ReactiveIf {
                cond,
                is_if_let,
                then_branch,
                else_branch,
                span,
            } => {
                let expr =
                    emit_reactive_if(cond, *is_if_let, then_branch, else_branch, *span, paths)?;
                let _ = write!(out, "__items_out.push({expr}); ");
            }
            Stmt::ReactiveMatch {
                scrutinee,
                arms,
                span,
            } => {
                let expr = emit_reactive_match(scrutinee, arms, *span, paths)?;
                let _ = write!(out, "__items_out.push({expr}); ");
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let t = emit_stmts_as_vec(then_branch, paths)?;
                let _ = write!(out, "if ({cond}) {{ __items_out.extend({t}); }} ");
                if !else_branch.is_empty() {
                    let e = emit_stmts_as_vec(else_branch, paths)?;
                    let _ = write!(out, "else {{ __items_out.extend({e}); }} ");
                }
            }
            Stmt::For {
                pat,
                iter,
                children,
                ..
            } => {
                let body = emit_stmts_as_vec(children, paths)?;
                let _ = write!(
                    out,
                    "for {pat} in {iter} {{ __items_out.extend({body}); }} "
                );
            }
            Stmt::ReactiveFor { span, .. } => {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    "nested `@for` must be placed inside a container element (e.g. `col` or `row`)",
                ));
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
            Stmt::Let { .. }
            | Stmt::State { .. }
            | Stmt::SignalBind { .. }
            | Stmt::Computed { .. }
            | Stmt::Memo { .. } => unreachable!("handled above"),
        }
    }
    out.push_str("__items_out }");
    Ok(out)
}

pub(super) struct ReactiveForSpec<'a> {
    pub(super) pat: &'a str,
    pub(super) iter: &'a str,
    pub(super) guard: Option<&'a str>,
    pub(super) children: &'a [Stmt],
    pub(super) empty: &'a [Stmt],
    pub(super) span: SpanInfo,
}

pub(super) fn emit_reactive_for_attach(
    target_var: &str,
    spec: &ReactiveForSpec<'_>,
    out: &mut String,
    paths: &CratePaths,
) -> Result<(), DslError> {
    let ReactiveForSpec {
        pat,
        iter,
        guard,
        children,
        empty,
        span,
    } = *spec;
    if children.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            "`@for` block must contain at least one indented child",
        ));
    }

    let iter_res =
        sugar::rewrite_expr(iter, sugar::RewriteMode::Reactive, false, &[], span, paths)?;
    let iter_body = sugar::format_body_with_theme(&iter_res, sugar::RewriteMode::Reactive);
    let deps_raw = format!(
        "move || {{ #[allow(clippy::useless_conversion)] ::core::iter::IntoIterator::into_iter({iter_block}).collect::<::std::vec::Vec<_>>() }}",
        iter_block = if iter_res.used_theme {
            format!("{{ {iter_body} }}")
        } else {
            iter_body
        }
    );
    let deps_cl = paths.wrap_closure(&deps_raw, &iter_res.code, &[]);

    let pat_idents = extract_pattern_idents(pat);
    let body_paths = paths.without_reactive_names(&pat_idents);

    // Check if body is a clean single View (possibly after local bindings) for zero-extra-Vec map.
    let mut bind_count = 0_usize;
    while bind_count < children.len()
        && matches!(
            children[bind_count],
            Stmt::Let { .. }
                | Stmt::State { .. }
                | Stmt::SignalBind { .. }
                | Stmt::Computed { .. }
                | Stmt::Memo { .. }
        )
    {
        bind_count += 1;
    }
    let single_view_item = children.len() == bind_count + 1
        && matches!(
            children[bind_count],
            Stmt::Element(_)
                | Stmt::ViewExpr { .. }
                | Stmt::When { .. }
                | Stmt::ReactiveIf { .. }
                | Stmt::ReactiveMatch { .. }
        );

    let map_code = if single_view_item {
        let item_view = emit_branch_view(children, span, &body_paths)?;
        format!("__iney_items.into_iter().map(|{pat}| {item_view}).collect()")
    } else {
        let item_vec = emit_stmts_as_vec(children, &body_paths)?;
        format!("__iney_items.into_iter().flat_map(|{pat}| {item_vec}).collect()")
    };

    let render_body = if empty.is_empty() {
        map_code
    } else {
        let empty_vec = emit_stmts_as_vec(empty, paths)?;
        format!("if __iney_items.is_empty() {{ return {empty_vec}; }} {map_code}")
    };

    let mut shadowed_owned: Vec<String> = vec![String::from("__iney_items")];
    shadowed_owned.extend(pat_idents);
    let mut inner_decls = HashSet::new();
    auto_capture::collect_declared_bindings(children, &mut inner_decls);
    auto_capture::collect_declared_bindings(empty, &mut inner_decls);
    shadowed_owned.extend(inner_decls);
    let shadowed_refs: Vec<&str> = shadowed_owned.iter().map(String::as_str).collect();

    let render_raw = format!("move |__iney_items: ::std::vec::Vec<_>| {{ {render_body} }}");
    let render_cl = paths.wrap_closure(&render_raw, &render_body, &shadowed_refs);

    if let Some(guard_expr) = guard {
        let guard_res = sugar::rewrite_expr(
            guard_expr,
            sugar::RewriteMode::Reactive,
            false,
            &[],
            span,
            paths,
        )?;
        let guard_inner = if guard_res.used_theme {
            format!(
                "let __t = __theme.get(); {}::IntoReactive::<bool>::resolve_reactive({})",
                paths.core, guard_res.code
            )
        } else {
            format!(
                "{}::IntoReactive::<bool>::resolve_reactive({})",
                paths.core, guard_res.code
            )
        };
        let guard_cl = paths.wrap_closure(
            &format!("move || {{ {guard_inner} }}"),
            &guard_res.code,
            &[],
        );
        let _ = write!(
            out,
            "{target_var} = {target_var}.bind_children_when({guard_cl}, {deps_cl}, {render_cl}); "
        );
    } else {
        let _ = write!(
            out,
            "{target_var} = {target_var}.bind_children({deps_cl}, {render_cl}); "
        );
    }

    Ok(())
}

fn emit_reactive_if(
    cond: &str,
    is_if_let: bool,
    then_branch: &[Stmt],
    else_branch: &[Stmt],
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    if is_if_let {
        let rest = cond.trim().strip_prefix("let ").ok_or_else(|| {
            DslError::new(span.line, span.col, "expected `@if let <pat> = <expr>`")
        })?;
        let Some(eq_idx) = find_top_level_assign(rest) else {
            return Err(DslError::new(
                span.line,
                span.col,
                "expected `@if let <pat> = <expr>`",
            ));
        };
        let pat = rest[..eq_idx].trim();
        let scrutinee = rest[eq_idx + 1..].trim();
        let scrut_res = sugar::rewrite_expr(
            scrutinee,
            sugar::RewriteMode::Reactive,
            false,
            &[],
            span,
            paths,
        )?;
        let scrut_body = sugar::format_body_with_theme(&scrut_res, sugar::RewriteMode::Reactive);
        let deps_cl =
            paths.wrap_closure(&format!("move || {{ {scrut_body} }}"), &scrut_res.code, &[]);

        let pat_idents = extract_pattern_idents(pat);
        let then_paths = paths.without_reactive_names(&pat_idents);
        let then_view = emit_branch_view(then_branch, span, &then_paths)?;
        let else_view = emit_branch_view(else_branch, span, paths)?;
        let render_body =
            format!("if let {pat} = __iney_val {{ {then_view} }} else {{ {else_view} }}");
        let mut shadowed_owned: Vec<String> = vec![String::from("__iney_val")];
        shadowed_owned.extend(pat_idents);
        let mut inner_decls = HashSet::new();
        auto_capture::collect_declared_bindings(then_branch, &mut inner_decls);
        auto_capture::collect_declared_bindings(else_branch, &mut inner_decls);
        shadowed_owned.extend(inner_decls);
        let shadowed_refs: Vec<&str> = shadowed_owned.iter().map(String::as_str).collect();
        let render_cl = paths.wrap_closure(
            &format!("move |__iney_val| {{ {render_body} }}"),
            &render_body,
            &shadowed_refs,
        );
        return Ok(format!(
            "{}::dynamic_view({deps_cl}, {render_cl})",
            paths.core
        ));
    }

    // Flatten pure-boolean `@if ... else if ... else ...` into a single `u8` discriminator
    // passed to `dynamic_view_eq` so unchanged branches never rebuild!
    let mut cond_branches: Vec<(&str, &[Stmt], SpanInfo)> = vec![(cond, then_branch, span)];
    let mut cur_else = else_branch;
    let mut trailing_if_let = false;
    while cur_else.len() == 1 {
        if let Stmt::ReactiveIf {
            cond: next_cond,
            is_if_let: next_let,
            then_branch: next_then,
            else_branch: next_else,
            span: next_span,
        } = &cur_else[0]
        {
            if *next_let {
                trailing_if_let = true;
                break;
            }
            cond_branches.push((next_cond, next_then, *next_span));
            cur_else = next_else;
        } else {
            break;
        }
    }

    if cond_branches.len() == 1 && !trailing_if_let {
        let (c, stmts, bspan) = cond_branches[0];
        let cres = sugar::rewrite_expr(c, sugar::RewriteMode::Reactive, false, &[], bspan, paths)?;
        let deps_body = if cres.used_theme {
            format!(
                "let __t = __theme.get(); {}::IntoReactive::<bool>::resolve_reactive({})",
                paths.core, cres.code
            )
        } else {
            format!(
                "{}::IntoReactive::<bool>::resolve_reactive({})",
                paths.core, cres.code
            )
        };
        let deps_cl = paths.wrap_closure(&format!("move || {{ {deps_body} }}"), &cres.code, &[]);
        let then_view = emit_branch_view(stmts, bspan, paths)?;
        let else_view = emit_branch_view(cur_else, span, paths)?;
        let mut inner_decls = HashSet::new();
        auto_capture::collect_declared_bindings(stmts, &mut inner_decls);
        auto_capture::collect_declared_bindings(cur_else, &mut inner_decls);
        let mut shadowed_owned: Vec<String> = vec![String::from("__iney_cond")];
        shadowed_owned.extend(inner_decls);
        let shadowed_refs: Vec<&str> = shadowed_owned.iter().map(String::as_str).collect();
        let render_body = format!("if __iney_cond {{ {then_view} }} else {{ {else_view} }}");
        let render_cl = paths.wrap_closure(
            &format!("move |__iney_cond: bool| {{ {render_body} }}"),
            &render_body,
            &shadowed_refs,
        );
        return Ok(format!(
            "{}::dynamic_view_eq({deps_cl}, {render_cl})",
            paths.core
        ));
    }

    let mut deps_expr = String::new();
    let mut deps_used_theme = false;
    let mut deps_raw_refs = String::new();
    for (idx, (c, _, bspan)) in cond_branches.iter().enumerate() {
        let cres = sugar::rewrite_expr(c, sugar::RewriteMode::Reactive, false, &[], *bspan, paths)?;
        deps_used_theme |= cres.used_theme;
        deps_raw_refs.push(' ');
        deps_raw_refs.push_str(&cres.code);
        if idx > 0 {
            deps_expr.push_str(" else ");
        }
        let _ = write!(
            deps_expr,
            "if {}::IntoReactive::<bool>::resolve_reactive({}) {{ {idx}_u8 }}",
            paths.core, cres.code
        );
    }
    let fallback_idx = cond_branches.len();
    let _ = write!(deps_expr, " else {{ {fallback_idx}_u8 }}");
    let deps_body = if deps_used_theme {
        format!("let __t = __theme.get(); {deps_expr}")
    } else {
        deps_expr
    };
    let deps_cl = paths.wrap_closure(&format!("move || {{ {deps_body} }}"), &deps_raw_refs, &[]);

    let mut match_arms = String::new();
    for (idx, (_, stmts, bspan)) in cond_branches.iter().enumerate() {
        let v = emit_branch_view(stmts, *bspan, paths)?;
        let _ = write!(match_arms, "{idx}_u8 => {{ {v} }}, ");
    }
    let else_view = if trailing_if_let {
        emit_root_stmt(&cur_else[0], paths)?
    } else {
        emit_branch_view(cur_else, span, paths)?
    };
    let _ = write!(match_arms, "_ => {{ {else_view} }}");
    let mut inner_decls = HashSet::new();
    for (_, stmts, _) in &cond_branches {
        auto_capture::collect_declared_bindings(stmts, &mut inner_decls);
    }
    auto_capture::collect_declared_bindings(cur_else, &mut inner_decls);
    let mut shadowed_owned: Vec<String> = vec![String::from("__iney_branch")];
    shadowed_owned.extend(inner_decls);
    let shadowed_refs: Vec<&str> = shadowed_owned.iter().map(String::as_str).collect();
    let render_body = format!("match __iney_branch {{ {match_arms} }}");
    let render_cl = paths.wrap_closure(
        &format!("move |__iney_branch: u8| {{ {render_body} }}"),
        &render_body,
        &shadowed_refs,
    );

    Ok(format!(
        "{}::dynamic_view_eq({deps_cl}, {render_cl})",
        paths.core
    ))
}

fn emit_reactive_match(
    scrutinee: &str,
    arms: &[(String, Vec<Stmt>, SpanInfo)],
    span: SpanInfo,
    paths: &CratePaths,
) -> Result<String, DslError> {
    let scrut_res = sugar::rewrite_expr(
        scrutinee,
        sugar::RewriteMode::Reactive,
        false,
        &[],
        span,
        paths,
    )?;
    let scrut_body = sugar::format_body_with_theme(&scrut_res, sugar::RewriteMode::Reactive);
    let deps_cl = paths.wrap_closure(&format!("move || {{ {scrut_body} }}"), &scrut_res.code, &[]);

    let mut arms_code = String::new();
    let mut shadowed_owned: Vec<String> = vec![String::from("__iney_m")];
    let mut inner_decls = HashSet::new();
    for (pat, body, arm_span) in arms {
        let pat_idents = extract_pattern_idents(pat);
        let arm_paths = paths.without_reactive_names(&pat_idents);
        let view_expr = emit_branch_view(body, *arm_span, &arm_paths)?;
        let _ = write!(arms_code, "{pat} => {{ {view_expr} }}, ");
        shadowed_owned.extend(pat_idents);
        auto_capture::collect_declared_bindings(body, &mut inner_decls);
    }
    shadowed_owned.extend(inner_decls);
    let shadowed_refs: Vec<&str> = shadowed_owned.iter().map(String::as_str).collect();
    let render_body = format!("match __iney_m {{ {arms_code} }}");
    let render_cl = paths.wrap_closure(
        &format!("move |__iney_m| {{ {render_body} }}"),
        &render_body,
        &shadowed_refs,
    );
    Ok(format!(
        "{}::dynamic_view({deps_cl}, {render_cl})",
        paths.core
    ))
}

fn extract_pattern_idents(pat: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_pat_idents_rec(pat.trim(), &mut out);
    out
}

fn collect_pat_idents_rec(p: &str, out: &mut Vec<String>) {
    let p = p
        .trim()
        .trim_start_matches('&')
        .trim_start_matches("mut ")
        .trim_start_matches("ref ")
        .trim();
    if is_valid_ident(p) && p != "_" && !p.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        out.push(p.to_owned());
        return;
    }
    if let Some(open) = p.find('(')
        && p.ends_with(')')
    {
        let inner = &p[open + 1..p.len() - 1];
        for part in split_top_level(inner, ',') {
            collect_pat_idents_rec(part, out);
        }
    }
}

pub(super) fn emit_child_stmts(
    stmts: &[Stmt],
    var: &str,
    out: &mut String,
    paths: &CratePaths,
) -> Result<(), DslError> {
    for stmt in stmts {
        if emit_binding_stmt(stmt, out, paths)? {
            continue;
        }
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
            Stmt::ReactiveIf {
                cond,
                is_if_let,
                then_branch,
                else_branch,
                span,
            } => {
                let expr =
                    emit_reactive_if(cond, *is_if_let, then_branch, else_branch, *span, paths)?;
                let _ = write!(out, "{var} = {var}.child({expr}); ");
            }
            Stmt::ReactiveMatch {
                scrutinee,
                arms,
                span,
            } => {
                let expr = emit_reactive_match(scrutinee, arms, *span, paths)?;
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
            Stmt::ReactiveFor {
                pat,
                iter,
                guard,
                children,
                empty,
                span,
            } => {
                // When sibling children exist in the enclosing block, host `@for` inside a
                // full-width column child; when `@for` is the sole child of a container,
                // `props::emit_with_props_and_children` attaches it directly with zero wrapper!
                let mut inner = format!("{{ let mut __rf = {}::col().w_full(); ", paths.core);
                emit_reactive_for_attach(
                    "__rf",
                    &ReactiveForSpec {
                        pat,
                        iter,
                        guard: guard.as_deref(),
                        children,
                        empty,
                        span: *span,
                    },
                    &mut inner,
                    paths,
                )?;
                inner.push_str("__rf }");
                let _ = write!(out, "{var} = {var}.child({inner}); ");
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
            Stmt::Let { .. }
            | Stmt::State { .. }
            | Stmt::SignalBind { .. }
            | Stmt::Computed { .. }
            | Stmt::Memo { .. } => unreachable!("handled above"),
        }
    }
    Ok(())
}

fn emit_element(elem: &ElementNode, paths: &CratePaths) -> Result<String, DslError> {
    match elem.tag.as_str() {
        // ---- Core layout & primitive nodes (work without `iney-ui`) ----
        "col" => props::emit_with_props_and_children_flags(
            &format!("{}::col()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "row" => props::emit_with_props_and_children_flags(
            &format!("{}::row()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "stack" => props::emit_with_props_and_children_flags(
            &format!("{}::stack()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "grid" => props::emit_with_props_and_children_flags(
            &format!("{}::grid()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "scroll" | "scroll_y" => props::emit_with_props_and_children_flags(
            &format!("{}::scroll_y()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "scroll_x" => props::emit_with_props_and_children_flags(
            &format!("{}::scroll_x()", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "spacer" => props::emit_with_props_and_children_flags(
            &format!("{}::row().flex_grow(1.0_f32)", paths.core),
            elem,
            &[],
            0,
            paths,
        ),
        "text" => core_nodes::emit_text(elem, paths),
        "rich_text" => core_nodes::emit_rich_text(elem, paths),
        "text_input" => core_nodes::emit_text_input(elem, paths),
        "image" => core_nodes::emit_image(elem, paths),
        "virtual_list" => core_nodes::emit_virtual_list(elem, paths),
        "modal" => core_nodes::emit_modal(elem, paths),
        "popover" => core_nodes::emit_popover(elem, paths),

        // ---- `iney-ui` themed components ----
        "pressable" => ui_widgets::emit_pressable(elem, paths),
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
        "tab_bar" => ui_widgets::emit_tab_bar(elem, paths),
        "tree_view" => ui_widgets::emit_tree_view(elem, paths, false),
        "tree_view_flat" => ui_widgets::emit_tree_view(elem, paths, true),
        "code_editor" => ui_widgets::emit_code_editor(elem, paths),
        "split" => ui_widgets::emit_split(elem, paths),
        "breadcrumb" => ui_widgets::emit_breadcrumb(elem, paths),
        "command_palette" => ui_widgets::emit_command_palette(elem, paths),
        "file_dialog" => ui_widgets::emit_file_dialog(elem, paths),
        "context_menu" => ui_widgets::emit_context_menu(elem, paths),

        // ---- Custom user Rust or `.iney` component (`MyCard(...)` or `my_widget(...)`) ----
        _ => components::emit_custom_component(elem, paths),
    }
}
