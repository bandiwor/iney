//! `iney-dsl` — zero-dependency, compile-time Sass-style indentation UI DSL, static component
//! macro, and compile-time locale validator for `iney`.
//!
//! Provides four compile-time macros backed by zero external dependencies:
//! - [`ui!`]: write Sass-style indented screens directly inline in `.rs` files (no quotes, no `{}`)
//! - [`include_ui!`]: compile external `.iney` screen files with automatic Cargo change tracking
//! - [`component`]: generate zero-cost, monomorphized `Component` builders with named props & slots
//! - [`include_locales!`]: parse, validate, and embed JSON/KV locale catalogs at compile time
//!
//! All compile directly into static `iney-core` / `iney-ui` builder calls at build time:
//! **0 runtime DSL parser, 0 extra allocations, 0 ns overhead vs hand-written Rust**.

mod ast;
mod codegen;
mod color;
mod component;
mod locales;
mod parser;
mod tokens;

use std::path::PathBuf;

use proc_macro::{Delimiter, Group, Span, TokenStream, TokenTree};

use crate::codegen::CratePaths;

const ROOT_SENTINEL: &str = "__INEY_ROOT_SENTINEL__";

/// Compiles inline Sass-style indented UI directly inside a `.rs` file into a zero-cost `View`.
///
/// Reconstructs exact line/column indentation from Rust `Span` coordinates, or accepts a single
/// raw string literal `ui!(r#" ... "#)` as a fallback for `macro_rules!` contexts.
#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    expand_ui_impl(input, &CratePaths::direct(), None)
}

/// Facade entrypoint used by `iney::ui!` so user crates depending only on `iney` never need
/// direct dependencies on internal `iney-*` sub-crates.
#[doc(hidden)]
#[proc_macro]
pub fn __ui_with_root(input: TokenStream) -> TokenStream {
    let (root_tokens, rest) = match split_root_prefix(input, "__ui_with_root!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };
    expand_ui_impl(
        rest,
        &CratePaths::with_root(ROOT_SENTINEL),
        Some(&root_tokens),
    )
}

/// Compiles a Sass-style `.iney` file at compile time into a zero-cost `View`.
///
/// Paths are resolved relative to the calling `.rs` file first, then relative to `CARGO_MANIFEST_DIR`.
/// Edits to the `.iney` file automatically trigger Cargo recompilation via `include_bytes!`.
#[proc_macro]
pub fn include_ui(input: TokenStream) -> TokenStream {
    expand_include_ui_impl(input, &CratePaths::direct(), None)
}

/// Facade entrypoint used by `iney::include_ui!`.
#[doc(hidden)]
#[proc_macro]
pub fn __include_ui_with_root(input: TokenStream) -> TokenStream {
    let (root_tokens, rest) = match split_root_prefix(input, "__include_ui_with_root!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };
    expand_include_ui_impl(
        rest,
        &CratePaths::with_root(ROOT_SENTINEL),
        Some(&root_tokens),
    )
}

/// Compiles one or more reusable `component Name(params...)` definitions directly from a `.iney`
/// file into zero-cost static `Component` builders usable from both Rust and other `.iney` files.
///
/// Paths resolve relative to the calling `.rs` file first, then `CARGO_MANIFEST_DIR`.
/// Edits automatically trigger Cargo recompilation via `include_bytes!`.
#[proc_macro]
pub fn include_component(input: TokenStream) -> TokenStream {
    expand_include_component_impl(input, &CratePaths::direct(), None)
}

/// Facade entrypoint used by `iney::include_component!`.
#[doc(hidden)]
#[proc_macro]
pub fn __include_component_with_root(input: TokenStream) -> TokenStream {
    let (root_tokens, rest) = match split_root_prefix(input, "__include_component_with_root!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };
    expand_include_component_impl(
        rest,
        &CratePaths::with_root(ROOT_SENTINEL),
        Some(&root_tokens),
    )
}

/// Parses, validates, and embeds a directory of JSON / KV translation bundles into an
/// `iney_i18n::Catalog` at compile time.
///
/// Supports optional configuration:
/// - `include_locales!("locales/")`
/// - `include_locales!("locales/", default = "en-US")`
/// - `include_locales!("locales/", default = "en-US", strict = false)`
///
/// At `cargo check` time, validates JSON/KV syntax, ICU message syntax & security budgets,
/// cross-locale placeholder consistency, and (when `strict = true`, the default) key completeness
/// against the default locale. All discovered files are tracked via `include_str!`.
#[proc_macro]
pub fn include_locales(input: TokenStream) -> TokenStream {
    expand_include_locales_impl(input, &CratePaths::direct(), None)
}

/// Facade entrypoint used by `iney::include_locales!`.
#[doc(hidden)]
#[proc_macro]
pub fn __include_locales_with_root(input: TokenStream) -> TokenStream {
    let (root_tokens, rest) = match split_root_prefix(input, "__include_locales_with_root!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };
    expand_include_locales_impl(
        rest,
        &CratePaths::with_root(ROOT_SENTINEL),
        Some(&root_tokens),
    )
}

/// Generates a zero-cost static `Component` builder for a `fn(...) -> View`.
///
/// The original function stays callable from Rust with positional arguments, while a companion
/// `<Name>::builder()` + `impl Component for <Name>Builder` lets the component be used with named
/// props, `#[prop(default)]`, `#[prop(into)]`, named `slot <name>` blocks, and `children: Vec<View>`
/// both in Rust and inside `ui!` / `.iney` screens with zero dynamic dispatch.
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    component::expand_component(attr, item, "::iney_core")
}

/// Facade attribute re-exported by `iney` as `#[iney::component]`.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn __component_iney(attr: TokenStream, item: TokenStream) -> TokenStream {
    component::expand_component(attr, item, "::iney::__private::core")
}

// =========================================================================
// Shared macro expansion helpers
// =========================================================================

fn expand_ui_impl(
    input: TokenStream,
    paths: &CratePaths,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    let raw_tokens: Vec<TokenTree> = input.into_iter().collect();
    if raw_tokens.is_empty() {
        return compile_err_at(
            Span::call_site(),
            "ui!: expected at least one UI node inside `ui! { ... }`",
        );
    }

    let user_span = raw_tokens[0].span();

    // Optional raw-string mode: `ui!(r#" ... "#)`
    if raw_tokens.len() == 1
        && let Some(TokenTree::Literal(lit)) = unwrap_invisible(&raw_tokens[0])
        && let Ok(src) = decode_string_literal(&lit.to_string())
    {
        return compile_dsl_source(&src, None, lit.span(), None, paths, root_tokens);
    }

    let reconstructed = tokens::reconstruct_from_tokens(raw_tokens.into_iter().collect());
    let ast = match parser::parse_dsl(&reconstructed.text) {
        Ok(f) => f,
        Err(e) => {
            let err_span = reconstructed.span_for_dsl_line(e.span.line);
            let src_line = reconstructed.base_line + e.span.line.saturating_sub(1);
            return compile_err_at(
                err_span,
                &format!("ui! syntax error (line {src_line}): {}", e.message),
            );
        }
    };

    let rust_code = match codegen::generate_file(&ast, None, paths) {
        Ok(code) => code,
        Err(e) => {
            let err_span = reconstructed.span_for_dsl_line(e.span.line);
            let src_line = reconstructed.base_line + e.span.line.saturating_sub(1);
            return compile_err_at(
                err_span,
                &format!("ui! error (line {src_line}): {}", e.message),
            );
        }
    };

    finalize_generated_tokens(&rust_code, user_span, "ui!", root_tokens)
}

fn expand_include_ui_impl(
    input: TokenStream,
    paths: &CratePaths,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    let (rel_path, lit_span) = match extract_single_string_literal(input, "include_ui!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };

    let resolved = resolve_dsl_path(&rel_path, lit_span, false);
    let source = match std::fs::read_to_string(&resolved) {
        Ok(s) => s,
        Err(e) => {
            return compile_err_at(
                lit_span,
                &format!(
                    "include_ui!: failed to read `{}` (resolved `{}`): {e}",
                    rel_path,
                    resolved.display()
                ),
            );
        }
    };

    let abs_display = resolved.to_string_lossy().into_owned();
    compile_dsl_source(
        &source,
        Some(&abs_display),
        lit_span,
        Some(&abs_display),
        paths,
        root_tokens,
    )
}

fn expand_include_component_impl(
    input: TokenStream,
    paths: &CratePaths,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    let (rel_path, lit_span) = match extract_single_string_literal(input, "include_component!") {
        Ok(pair) => pair,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };

    let resolved = resolve_dsl_path(&rel_path, lit_span, false);
    let source = match std::fs::read_to_string(&resolved) {
        Ok(s) => s,
        Err(e) => {
            return compile_err_at(
                lit_span,
                &format!(
                    "include_component!: failed to read `{}` (resolved `{}`): {e}",
                    rel_path,
                    resolved.display()
                ),
            );
        }
    };

    let abs_display = resolved.to_string_lossy().into_owned();
    let defs = match parser::parse_component_file(&source) {
        Ok(d) => d,
        Err(e) => return compile_err_at(lit_span, &format!("{abs_display}:{e}")),
    };

    let mut out_tokens: Vec<TokenTree> = Vec::new();
    let track_item = format!("const _: &[u8] = ::core::include_bytes!({abs_display:?});");
    match track_item.parse::<TokenStream>() {
        Ok(ts) => out_tokens.extend(set_span_recursive(ts, lit_span)),
        Err(e) => {
            return compile_err_at(
                lit_span,
                &format!("include_component!: internal tracking token error: {e}"),
            );
        }
    }

    for def in defs {
        let param_info = codegen::extract_component_param_info(&def.params);
        let body_file = ast::DslFile { items: def.body };
        let body_rust =
            match codegen::generate_file_with_params(&body_file, None, paths, &param_info) {
                Ok(code) => code,
                Err(e) => return compile_err_at(lit_span, &format!("{abs_display}:{e}")),
            };
        let vis = if def.vis.is_empty() {
            String::new()
        } else {
            format!("{} ", def.vis)
        };
        let fn_src = format!(
            "{vis}fn {}({}) -> {}::View {{ {body_rust} }}",
            def.name, def.params, paths.core
        );
        let fn_ts = match fn_src.parse::<TokenStream>() {
            Ok(ts) => ts,
            Err(e) => {
                return compile_err_at(
                    lit_span,
                    &format!(
                        "{abs_display}:{}: invalid component signature or body: {e}\n--- generated ---\n{fn_src}",
                        def.span.line
                    ),
                );
            }
        };
        let expanded = match component::expand_component_fn(fn_ts, &paths.core) {
            Ok(ts) => ts,
            Err((_span, msg)) => {
                return compile_err_at(
                    lit_span,
                    &format!("{abs_display}:{}: {msg}", def.span.line),
                );
            }
        };
        let final_ts = if let Some(root) = root_tokens {
            rewrite_tokens_with_root(expanded, lit_span, root)
        } else {
            set_span_recursive(expanded, lit_span)
        };
        out_tokens.extend(final_ts);
    }

    out_tokens.into_iter().collect()
}

fn expand_include_locales_impl(
    input: TokenStream,
    paths: &CratePaths,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    let args = match parse_include_locales_args(input) {
        Ok(parsed) => parsed,
        Err((span, msg)) => return compile_err_at(span, &msg),
    };

    let resolved = resolve_dsl_path(&args.rel_dir, args.lit_span, true);
    let rust_code = match locales::compile_locales_dir(
        &resolved,
        args.default_locale.as_deref(),
        args.strict,
        &paths.i18n,
    ) {
        Ok(code) => code,
        Err(msg) => return compile_err_at(args.lit_span, &msg),
    };

    finalize_generated_tokens(&rust_code, args.lit_span, "include_locales!", root_tokens)
}

fn compile_dsl_source(
    source: &str,
    track_abs_path: Option<&str>,
    err_span: Span,
    label: Option<&str>,
    paths: &CratePaths,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    let prefix = label.unwrap_or("ui!");
    let ast = match parser::parse_dsl(source) {
        Ok(f) => f,
        Err(e) => return compile_err_at(err_span, &format!("{prefix}:{e}")),
    };
    let rust_code = match codegen::generate_file(&ast, track_abs_path, paths) {
        Ok(code) => code,
        Err(e) => return compile_err_at(err_span, &format!("{prefix}:{e}")),
    };
    finalize_generated_tokens(&rust_code, err_span, prefix, root_tokens)
}

fn finalize_generated_tokens(
    rust_code: &str,
    user_span: Span,
    prefix: &str,
    root_tokens: Option<&TokenStream>,
) -> TokenStream {
    match rust_code.parse::<TokenStream>() {
        Ok(ts) => {
            if let Some(root) = root_tokens {
                rewrite_tokens_with_root(ts, user_span, root)
            } else {
                ts
            }
        }
        Err(e) => compile_err_at(
            user_span,
            &format!(
                "{prefix}: internal codegen produced invalid Rust tokens: {e}\n--- generated ---\n{rust_code}"
            ),
        ),
    }
}

fn split_root_prefix(
    input: TokenStream,
    macro_name: &str,
) -> Result<(TokenStream, TokenStream), (Span, String)> {
    let mut iter = input.into_iter();
    let Some(first) = iter.next() else {
        return Err((
            Span::call_site(),
            format!("{macro_name}: expected leading `($root)` crate path group"),
        ));
    };
    let TokenTree::Group(group) = first else {
        return Err((
            first.span(),
            format!("{macro_name}: expected parenthesized root path `($root)`"),
        ));
    };
    if group.delimiter() != Delimiter::Parenthesis {
        return Err((
            group.span(),
            format!("{macro_name}: expected parenthesized root path `($root)`"),
        ));
    }
    Ok((group.stream(), iter.collect()))
}

/// Replaces every [`ROOT_SENTINEL`] identifier with `root_tokens` (preserving `$crate` hygiene)
/// and stamps `user_span` onto every other generated token so caller locals resolve cleanly.
fn rewrite_tokens_with_root(
    stream: TokenStream,
    user_span: Span,
    root_tokens: &TokenStream,
) -> TokenStream {
    let mut out = Vec::new();
    for mut tt in stream {
        match &mut tt {
            TokenTree::Ident(id) if id.to_string() == ROOT_SENTINEL => {
                out.extend(root_tokens.clone());
            }
            TokenTree::Group(g) => {
                let mut rebuilt = Group::new(
                    g.delimiter(),
                    rewrite_tokens_with_root(g.stream(), user_span, root_tokens),
                );
                rebuilt.set_span(user_span);
                out.push(TokenTree::Group(rebuilt));
            }
            _ => {
                tt.set_span(user_span);
                out.push(tt);
            }
        }
    }
    out.into_iter().collect()
}

fn resolve_dsl_path(rel: &str, path_span: Span, expect_dir: bool) -> PathBuf {
    let rel_path = PathBuf::from(rel);
    if rel_path.is_absolute() {
        return rel_path;
    }

    let matches_kind = |p: &PathBuf| if expect_dir { p.is_dir() } else { p.is_file() };

    // 1. Prefer relative to the user's literal token file (works through `iney::include_ui!` wrappers!).
    if let Some(caller_file) = path_span
        .local_file()
        .or_else(|| Span::call_site().local_file())
        && let Some(parent) = caller_file.parent()
    {
        let candidate = parent.join(&rel_path);
        if matches_kind(&candidate) {
            return candidate.canonicalize().unwrap_or(candidate);
        }
    }

    // 2. Fall back to `CARGO_MANIFEST_DIR` (e.g. `include_ui!("src/screens/home.iney")`).
    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let candidate = PathBuf::from(manifest_dir).join(&rel_path);
        return candidate.canonicalize().unwrap_or(candidate);
    }

    rel_path
}

fn unwrap_invisible(tt: &TokenTree) -> Option<TokenTree> {
    let mut cur = tt.clone();
    loop {
        match cur {
            TokenTree::Group(g) if g.delimiter() == Delimiter::None => {
                let mut inner = g.stream().into_iter();
                let first = inner.next()?;
                if inner.next().is_some() {
                    return None;
                }
                cur = first;
            }
            other => return Some(other),
        }
    }
}

fn extract_single_string_literal(
    input: TokenStream,
    macro_name: &str,
) -> Result<(String, Span), (Span, String)> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    if tokens.len() != 1 {
        let span = tokens.first().map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            format!(
                "{macro_name} expects a single file path string literal, e.g. {macro_name}(\"screens/home.iney\")"
            ),
        ));
    }
    let Some(TokenTree::Literal(lit)) = unwrap_invisible(&tokens[0]) else {
        return Err((
            tokens[0].span(),
            format!(
                "{macro_name} expects a string literal path, e.g. {macro_name}(\"screens/home.iney\")"
            ),
        ));
    };
    decode_string_literal(&lit.to_string())
        .map(|s| (s, lit.span()))
        .map_err(|raw| {
            (
                lit.span(),
                format!("{macro_name} expects a string literal path, found `{raw}`"),
            )
        })
}

struct LocalesMacroArgs {
    rel_dir: String,
    lit_span: Span,
    default_locale: Option<String>,
    strict: bool,
}

fn parse_include_locales_args(input: TokenStream) -> Result<LocalesMacroArgs, (Span, String)> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    if tokens.is_empty() {
        return Err((
            Span::call_site(),
            String::from(
                "include_locales! expects a directory path string literal, e.g. include_locales!(\"locales/\")",
            ),
        ));
    }

    let Some(TokenTree::Literal(dir_lit)) = unwrap_invisible(&tokens[0]) else {
        return Err((
            tokens[0].span(),
            String::from("include_locales! first argument must be a directory path string literal"),
        ));
    };
    let dir_str = decode_string_literal(&dir_lit.to_string()).map_err(|raw| {
        (
            dir_lit.span(),
            format!("include_locales! first argument must be a string literal, found `{raw}`"),
        )
    })?;

    let mut default_locale: Option<String> = None;
    let mut strict = true;
    let mut i = 1_usize;

    while i < tokens.len() {
        // Expect separating `,`
        if !matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == ',') {
            return Err((
                tokens[i].span(),
                String::from("include_locales!: expected `,` before option"),
            ));
        }
        i += 1;
        if i >= tokens.len() {
            break; // trailing comma
        }
        let TokenTree::Ident(key) = &tokens[i] else {
            return Err((
                tokens[i].span(),
                String::from("include_locales!: expected option name (`default` or `strict`)"),
            ));
        };
        let key_name = key.to_string();
        let key_span = key.span();
        i += 1;
        if !matches!(tokens.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
            return Err((
                key_span,
                format!("include_locales!: expected `=` after `{key_name}`"),
            ));
        }
        i += 1;
        let Some(val_tok) = tokens.get(i) else {
            return Err((
                key_span,
                format!("include_locales!: expected value after `{key_name} =`"),
            ));
        };
        match key_name.as_str() {
            "default" => {
                let TokenTree::Literal(lit) = val_tok else {
                    return Err((
                        val_tok.span(),
                        String::from(
                            "include_locales!: `default` expects a locale string literal, e.g. `default = \"en-US\"`",
                        ),
                    ));
                };
                let loc = decode_string_literal(&lit.to_string()).map_err(|raw| {
                    (
                        lit.span(),
                        format!("include_locales!: invalid `default` literal `{raw}`"),
                    )
                })?;
                default_locale = Some(loc);
            }
            "strict" => {
                let TokenTree::Ident(b) = val_tok else {
                    return Err((
                        val_tok.span(),
                        String::from("include_locales!: `strict` expects `true` or `false`"),
                    ));
                };
                match b.to_string().as_str() {
                    "true" => strict = true,
                    "false" => strict = false,
                    other => {
                        return Err((
                            b.span(),
                            format!(
                                "include_locales!: `strict` expects `true` or `false`, found `{other}`"
                            ),
                        ));
                    }
                }
            }
            other => {
                return Err((
                    key_span,
                    format!(
                        "include_locales!: unknown option `{other}` (supported: `default`, `strict`)"
                    ),
                ));
            }
        }
        i += 1;
    }

    Ok(LocalesMacroArgs {
        rel_dir: dir_str,
        lit_span: dir_lit.span(),
        default_locale,
        strict,
    })
}

fn decode_string_literal(raw: &str) -> Result<String, String> {
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Ok(inner.replace("\\\\", "\\").replace("\\\"", "\""))
    } else if let Some(rest) = raw.strip_prefix('r') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        let after_hashes = &rest[hashes..];
        let suffix = format!("\"{}", "#".repeat(hashes));
        if let Some(inner) = after_hashes
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix(&suffix))
        {
            Ok(inner.to_owned())
        } else {
            Err(raw.to_owned())
        }
    } else {
        Err(raw.to_owned())
    }
}

pub(crate) fn compile_err_at(span: Span, msg: &str) -> TokenStream {
    let ts: TokenStream = format!("::core::compile_error!({msg:?});")
        .parse()
        .expect("compile_error tokens");
    set_span_recursive(ts, span)
}

pub(crate) fn set_span_recursive(stream: TokenStream, span: Span) -> TokenStream {
    stream
        .into_iter()
        .map(|mut tt| {
            match &mut tt {
                TokenTree::Group(g) => {
                    let mut rebuilt =
                        Group::new(g.delimiter(), set_span_recursive(g.stream(), span));
                    rebuilt.set_span(span);
                    *g = rebuilt;
                }
                _ => tt.set_span(span),
            }
            tt
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_lowers_sass_style_dsl_with_hex_colors_px_reactive_and_events() {
        let src = r#"
// Screen header & buttons
card(title = "Profile", gap = 12px)
    button("Some text", color = #fff, bg = #2563eb, padding = 5px, @click = count.update(|c| *c += 1))
        image(icon, size = 18px, rounded = 4px)
    button("Btn2", variant = secondary, on_click = reset)
    text(@format!("Count: {}", count.get()), color = @theme.get().text)
    when count.get() > 0
        row(gap = 6px, flex_wrap = true)
            for tag in &tags
                badge(tag, accent = true)
"#;
        let ast = parser::parse_dsl(src).expect("parse dsl");
        let rust =
            codegen::generate_file(&ast, None, &CratePaths::direct()).expect("generate rust");
        assert!(rust.contains("::iney_ui::card("));
        assert!(rust.contains("::iney_reactive::use_context::<::iney_ui::Theme>()"));
        assert!(rust.contains("::iney_math::Color::WHITE"));
        assert!(rust.contains(".p(5.0_f32)"));
        assert!(rust.contains("::iney_core::image_canvas(icon)"));
        assert!(rust.contains(".on_click(move || { count.update(|c| *c += 1); })"));
        assert!(rust.contains("::iney_ui::ButtonVariant::Secondary"));
        assert!(rust.contains(", reset)"));
        assert!(rust.contains("format!(\"Count: {}\", count.get())"));
        assert!(rust.contains(".bind_text_color(move || {"));
        assert!(rust.contains("theme.get().text"));
        assert!(rust.contains(".visible_when(move || (count.get() > 0))"));
        assert!(rust.contains("for tag in &tags"));
    }

    #[test]
    fn core_primitives_and_custom_components_emit_zero_iney_ui_references() {
        let src = r#"
col(w = 100%, gap = 8px)
    modal(light_dismiss = true, scrim = #00000080)
        MyCard(title = "Revenue", accent = #2563eb, count = 42)
            slot header
                text("Q4", font_weight = bold)
            text("Body")
    popover(placement = bottom_end, offset = 8px)
        text("Menu")
"#;
        let ast = parser::parse_dsl(src).expect("parse core + custom");
        let rust = codegen::generate_file(&ast, None, &CratePaths::with_root("facade"))
            .expect("generate facade");
        assert!(!rust.contains("iney_ui"), "must never mention iney_ui");
        assert!(
            !rust.contains("facade::ui"),
            "must never mention facade::ui"
        );
        assert!(rust.contains("facade::core::modal_dialog(true,"));
        assert!(rust.contains("facade::core::popover("));
        assert!(rust.contains("facade::core::AnchorPlacement::BottomEnd"));
        assert!(rust.contains("MyCard::builder().title(\"Revenue\")"));
        assert!(rust.contains(".count(42)"));
        assert!(rust.contains(".header(facade::core::text(\"Q4\")"));
        assert!(rust.contains("facade::core::Component::render("));
    }

    #[test]
    fn i18n_and_router_shortcuts_capture_context_once_outside_closures() {
        let src = r#"
col(gap = 8px)
    text(@t("hero.title"))
    text(@t("tasks_status", n = count.get()))
    button(@t("nav.settings"), variant = secondary, @nav = "/settings")
    row(@nav = back)
        text("Back")
"#;
        let ast = parser::parse_dsl(src).expect("parse shortcuts");
        let rust = codegen::generate_file(&ast, None, &CratePaths::direct()).expect("codegen");
        assert!(rust.contains("let __i18n = ::iney_reactive::use_context::<::iney_i18n::I18n>();"));
        assert!(rust.contains("__i18n.t(\"hero.title\")"));
        assert!(rust.contains("__i18n.t_args(\"tasks_status\", &::iney_i18n::Args::with_capacity(1_usize).with(\"n\", count.get()))"));
        assert!(
            rust.contains(
                "let __router = ::iney_reactive::use_context::<::iney_router::Router>();"
            )
        );
        assert!(rust.contains("__router.push(\"/settings\")"));
        assert!(rust.contains("__router.back()"));
    }

    #[test]
    fn compile_time_color_parser_converts_hex_to_linear_and_rejects_invalid() {
        let ok3 = color::parse_hex_rgba8("#fff", ast::SpanInfo::default()).expect("#fff");
        assert_eq!(ok3, [255, 255, 255, 255]);
        let ok4 = color::parse_hex_rgba8("#f088", ast::SpanInfo::default()).expect("#f088");
        assert_eq!(ok4, [255, 0, 136, 136]);
        let ok8 = color::parse_hex_rgba8("#1e293b80", ast::SpanInfo::default()).expect("#1e293b80");
        assert_eq!(ok8, [0x1e, 0x29, 0x3b, 0x80]);

        assert!(color::parse_hex_rgba8("#zzz", ast::SpanInfo::default()).is_err());
        assert!(color::parse_hex_rgba8("#12345", ast::SpanInfo::default()).is_err());
    }

    #[test]
    fn rejects_invalid_indentation_and_unknown_props_with_line_numbers() {
        let bad_indent = "col\n    text(\"a\")\n  text(\"b\")\n";
        let err = parser::parse_dsl(bad_indent).expect_err("must reject misaligned dedent");
        assert_eq!(err.span.line, 3);

        let bad_prop = "col(not_a_real_prop = 5px)\n";
        let ast = parser::parse_dsl(bad_prop).expect("parse");
        let err = codegen::generate_file(&ast, None, &CratePaths::direct())
            .expect_err("must reject unknown prop");
        assert_eq!(err.span.line, 1);
        assert!(err.message.contains("not_a_real_prop"));
    }

    #[test]
    fn compile_time_locale_validator_catches_bad_icu_missing_keys_and_placeholder_mismatches() {
        // 1. ICU validator catches unmatched braces, unknown formatters, bad plural categories.
        assert_eq!(
            locales::validate_message_template(
                "Hello {name}, {n, plural, one {# item} other {# items}}"
            )
            .expect("valid icu"),
            vec![String::from("n"), String::from("name")]
        );
        assert!(locales::validate_message_template("Broken {unclosed").is_err());
        assert!(locales::validate_message_template("Bad {x, bogus}").is_err());
        assert!(locales::validate_message_template("{n, plural, weird {#}}").is_err());

        // 2. Directory audit catches placeholder mismatches and missing keys in strict mode.
        let tmp =
            std::env::temp_dir().join(format!("iney-dsl-locales-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");

        std::fs::write(
            tmp.join("en-US.json"),
            r#"{ "greeting": "Hi {user}", "count": "{n, plural, one {# item} other {# items}}" }"#,
        )
        .expect("write en");
        std::fs::write(
            tmp.join("ru-RU.json"),
            r#"{ "greeting": "Привет, {wrong_name}", "count": "{n, plural, one {#} other {#}}" }"#,
        )
        .expect("write ru mismatch");

        let mismatch_err = locales::compile_locales_dir(&tmp, Some("en-US"), true, "::iney_i18n")
            .expect_err("must reject placeholder mismatch");
        assert!(mismatch_err.contains("placeholder mismatch"));

        // Missing key rejected when strict = true, allowed when strict = false.
        std::fs::write(
            tmp.join("ru-RU.json"),
            r#"{ "greeting": "Привет, {user}" }"#,
        )
        .expect("write ru partial");
        let missing_err = locales::compile_locales_dir(&tmp, Some("en-US"), true, "::iney_i18n")
            .expect_err("must reject missing key in strict mode");
        assert!(missing_err.contains("missing 1 key"));
        assert!(locales::compile_locales_dir(&tmp, Some("en-US"), false, "::iney_i18n").is_ok());

        // Full valid directory succeeds and emits include_str! calls.
        std::fs::write(
            tmp.join("ru-RU.json"),
            r#"{ "greeting": "Привет, {user}", "count": "{n, plural, one {# элемент} few {# элемента} many {# элементов} other {# элементов}}" }"#,
        )
        .expect("write ru complete");
        let code = locales::compile_locales_dir(&tmp, Some("en-US"), true, "::iney_i18n")
            .expect("valid locales");
        assert!(code.contains("::iney_i18n::Catalog::new(\"en-US\")"));
        assert!(code.contains("::core::include_str!"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_reusable_iney_components_let_bindings_children_and_vector_icons() {
        let src = r#"
pub component PanelBox(
    #[prop(into)] title: String,
    children: Vec<View>,
)
    let theme = use_context::<Theme>()
    col(w = 100%, gap = 6px, bg = @theme.get().surface)
        row(px = 10px, h = 32px, align = center, justify = between)
            icon(Search, size = 14px, muted = true)
            text(title, font_size = 12px, trim_text_box = true)
            tool_button(Close, aria_label = "Close", @click = {})
        hairline()
        col(grow = 1)
            @children children
"#;
        let defs = parser::parse_component_file(src).expect("parse component file");
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].vis, "pub");
        assert_eq!(defs[0].name, "PanelBox");
        assert!(defs[0].params.contains("#[prop(into)] title: String"));

        let rust = codegen::generate_file(
            &ast::DslFile {
                items: defs[0].body.clone(),
            },
            None,
            &CratePaths::direct(),
        )
        .expect("codegen component body");
        assert!(rust.contains("let theme = use_context::<Theme>();"));
        assert!(rust.contains("::iney_ui::icon_muted("));
        assert!(rust.contains("::iney_ui::Icon::Search"));
        assert!(rust.contains("::iney_ui::tool_button("));
        assert!(rust.contains("::iney_ui::Icon::Close"));
        assert!(rust.contains("border_subtle"));
        assert!(rust.contains(".children(children)"));
    }

    #[test]
    fn lowers_declarative_tooltips_with_shortcuts_and_centered_placements() {
        let src = r#"
row(gap = 8px)
    tool_button(Save, aria_label = "Save", tooltip = @t("actions.save"), tooltip_shortcut = "Ctrl+S", tooltip_placement = right, @click = {})
    button("Run", tooltip = "Execute task", tooltip_placement = bottom, @click = {})
"#;
        let ast = parser::parse_dsl(src).expect("parse tooltip dsl");
        let rust = codegen::generate_file(&ast, None, &CratePaths::direct()).expect("codegen");
        assert!(rust.contains("::iney_ui::with_tooltip_reactive("));
        assert!(rust.contains("::iney_ui::with_tooltip_config("));
        assert!(rust.contains("::iney_core::AnchorPlacement::Right"));
        assert!(rust.contains("::iney_core::AnchorPlacement::Bottom"));
        assert!(rust.contains(".shortcut(\"Ctrl+S\")"));
    }

    #[test]
    fn auto_capture_clones_shared_bindings_and_moves_single_use_closures() {
        let src = r#"
let ws = use_context::<Workspace>()
let one_shot = make_non_clone_fn()
col(gap = 4px)
    text(@ws.title(), color = @ws.color())
    button("Go", @click = ws.run())
    text(@one_shot())
"#;
        let ast = parser::parse_dsl(src).expect("parse auto-capture");
        let rust = codegen::generate_file(&ast, None, &CratePaths::direct()).expect("codegen");
        // `ws` is shared across 3 closures -> auto-cloned with `#[allow(clippy::clone_on_copy)]`.
        assert_eq!(
            rust.matches("let ws = ::core::clone::Clone::clone(&ws);")
                .count(),
            3
        );
        // `one_shot` is only used in 1 closure -> moved directly without requiring `Clone`.
        assert!(!rust.contains("Clone::clone(&one_shot)"));
        assert!(rust.contains("one_shot()"));
    }

    #[test]
    fn reactive_sugar_state_computed_sass_theme_and_bare_assignments_lower_cleanly() {
        let src = r#"
pub component ActivityBtn(
    mode: Signal<SidebarMode>,
    open: Signal<bool>,
    target: SidebarMode,
    count: impl Fn() -> usize + 'static,
)
    state hovered = false
    computed active = open && mode == target

    pressable(
        w = 43px, h = 38px, justify = between,
        @hover(h) = hovered = h,
        @click = if active { open = false } else { mode = target; open = true },
    )
        row(w = 2px, h = 20px, bg = @if active { $accent } else { transparent })
        row(size = 32px, center, bg = @if active { $accent } else if hovered { $surface_hover } else { transparent })
            text(@format!("{}", count()), size = 11px, mono, trim, muted)
            text(@format!("{}", count()), color = $text)
"#;
        let defs = parser::parse_component_file(src).expect("parse component");
        let param_info = codegen::extract_component_param_info(&defs[0].params);
        let rust = codegen::generate_file_with_params(
            &ast::DslFile {
                items: defs[0].body.clone(),
            },
            None,
            &CratePaths::direct(),
            &param_info,
        )
        .expect("codegen");

        // Single hoisted `Theme` lookup at top of component!
        assert_eq!(
            rust.matches("::iney_reactive::use_context::<::iney_ui::Theme>()")
                .count(),
            1
        );
        // Shared `impl Fn` param automatically wrapped in `Rc::new`!
        assert!(rust.contains("let count = ::std::rc::Rc::new(count);"));
        // `state` and `computed` lowered to zero-cost signal + closure.
        assert!(rust.contains("let hovered = ::iney_reactive::create_signal(false);"));
        assert!(rust.contains("open.get() && mode.get() == target"));
        // Bare signal assignment & untracked computed check in event handlers!
        assert!(rust.contains("hovered.set(h)"));
        assert!(rust.contains("::iney_reactive::untrack(&active)"));
        assert!(rust.contains("open.set(false)"));
        assert!(rust.contains("mode.set(target); open.set(true)"));
        // Sass `$token` & `transparent` lowered cleanly.
        assert!(rust.contains("let __t = __theme.get();"));
        assert!(rust.contains("__t.accent"));
        assert!(rust.contains("__t.surface_hover"));
        assert!(rust.contains("::iney_math::Color::TRANSPARENT"));
        // Flag shorthands lowered.
        assert!(rust.contains(".align_center().justify_center()"));
        assert!(rust.contains(".font_family(\"monospace\")"));
        assert!(rust.contains(".trim_text_box()"));
    }

    #[test]
    fn reactive_for_if_match_and_unknown_theme_token_diagnostics() {
        let src = r#"
state count = 0_usize
state items = Vec::<String>::new()
col(full, bg = $bg)
    @for item in items when count > 0
        text(item, size = 12px, color = $text)
    empty
        text("Empty", muted)
    @if count == 0
        text("Zero")
    else
        text(@count)
"#;
        let ast = parser::parse_dsl(src).expect("parse reactive flow");
        let rust = codegen::generate_file(&ast, None, &CratePaths::direct()).expect("codegen");
        assert!(rust.contains(".bind_children_when("));
        assert!(rust.contains("if __iney_items.is_empty()"));
        assert!(rust.contains("::iney_core::dynamic_view_eq("));

        let bad = "col(bg = $not_a_real_token)";
        let bad_ast = parser::parse_dsl(bad).expect("parse bad token");
        let err = codegen::generate_file(&bad_ast, None, &CratePaths::direct())
            .expect_err("unknown $token must error");
        assert!(
            err.message
                .contains("unknown theme token `$not_a_real_token`")
        );
    }
}
