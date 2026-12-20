//! `iney-dsl` — zero-dependency, compile-time Sass-style indentation UI DSL for `iney`.
//!
//! Provides two macros backed by the same zero-cost compiler:
//! - [`ui!`]: write Sass-style indented screens directly inline in `.rs` files (no quotes, no `{}`)
//! - [`include_ui!`]: compile external `.iney` screen files with automatic Cargo change tracking
//!
//! Both compile directly into static `iney-core` / `iney-ui` builder calls at build time:
//! **0 runtime parser, 0 extra allocations, 0 ns overhead vs hand-written Rust**.
//!
//! # Syntax Highlights
//! - Indentation hierarchy (Sass/Pug style)
//! - Pixel & percent units: `5px`, `12.5px`, `5.px`, `100%`, `padding = (8px, 16px)`
//! - Compile-time linear `const Color` literals: `#fff`, `#1e293b`, `"#2563eb"`, `transparent`, `oklch(...)`
//! - Explicit static (`=`) vs reactive (`= @expr`) bindings so static props never allocate closures
//! - Short auto-wrapped events (`@click = count.set(0)`, `@hover(h) = hovered.set(h)`) and direct handlers (`on_click = save`)
//! - Control flow (`when cond`, `if / else`, `for item in list`) and arbitrary custom Rust components

mod ast;
mod codegen;
mod color;
mod parser;
mod tokens;

use std::path::PathBuf;

use proc_macro::{Group, Span, TokenStream, TokenTree};

/// Compiles inline Sass-style indented UI directly inside a `.rs` file into a zero-cost `iney_core::View`.
///
/// Reconstructs exact line/column indentation from Rust `Span` coordinates (Rust 1.88+), or accepts
/// a single raw string literal `ui!(r#" ... "#)` as a fallback for `macro_rules!` contexts.
///
/// ```ignore
/// let view = iney_dsl::ui! {
///     card(title = "Profile", gap = 12px)
///         button("Some text", bg = "#2563eb", color = #fff, padding = 5px, @click = count.update(|c| *c += 1))
///             image(icon, size = 16px)
///         button("Btn2", variant = secondary, on_click = reset)
/// };
/// ```
#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    let raw_tokens: Vec<TokenTree> = input.into_iter().collect();
    if raw_tokens.is_empty() {
        return compile_err_at(
            Span::call_site(),
            "ui!: expected at least one UI node inside `ui! { ... }`",
        );
    }

    // Optional raw-string mode: `ui!(r#" ... "#)`
    if raw_tokens.len() == 1
        && let TokenTree::Literal(lit) = &raw_tokens[0]
        && let Ok(src) = decode_string_literal(&lit.to_string())
    {
        return compile_dsl_source(&src, None, lit.span(), None);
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

    let rust_code = match codegen::generate_file(&ast, None) {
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

    match rust_code.parse::<TokenStream>() {
        Ok(ts) => ts,
        Err(e) => compile_err_at(
            Span::call_site(),
            &format!(
                "ui!: internal codegen produced invalid Rust tokens: {e}\n--- generated ---\n{rust_code}"
            ),
        ),
    }
}

/// Compiles a Sass-style `.iney` file at compile time into a zero-cost `iney_core::View`.
///
/// Paths are resolved relative to the calling `.rs` file first, then relative to `CARGO_MANIFEST_DIR`.
/// Edits to the `.iney` file automatically trigger Cargo recompilation via `include_bytes!`.
///
/// ```ignore
/// let view = iney_dsl::include_ui!("screens/profile.iney");
/// ```
#[proc_macro]
pub fn include_ui(input: TokenStream) -> TokenStream {
    let rel_path = match extract_single_string_literal(input) {
        Ok(p) => p,
        Err(msg) => return compile_err_at(Span::call_site(), &msg),
    };

    let resolved = resolve_dsl_path(&rel_path);
    let source = match std::fs::read_to_string(&resolved) {
        Ok(s) => s,
        Err(e) => {
            return compile_err_at(
                Span::call_site(),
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
        Span::call_site(),
        Some(&abs_display),
    )
}

fn compile_dsl_source(
    source: &str,
    track_abs_path: Option<&str>,
    err_span: Span,
    label: Option<&str>,
) -> TokenStream {
    let prefix = label.unwrap_or("ui!");
    let ast = match parser::parse_dsl(source) {
        Ok(f) => f,
        Err(e) => return compile_err_at(err_span, &format!("{prefix}:{e}")),
    };
    let rust_code = match codegen::generate_file(&ast, track_abs_path) {
        Ok(code) => code,
        Err(e) => return compile_err_at(err_span, &format!("{prefix}:{e}")),
    };
    match rust_code.parse::<TokenStream>() {
        Ok(ts) => ts,
        Err(e) => compile_err_at(
            err_span,
            &format!(
                "{prefix}: internal codegen produced invalid Rust tokens: {e}\n--- generated ---\n{rust_code}"
            ),
        ),
    }
}

fn resolve_dsl_path(rel: &str) -> PathBuf {
    let rel_path = PathBuf::from(rel);
    if rel_path.is_absolute() {
        return rel_path;
    }

    // 1. Prefer relative to the calling `.rs` file (e.g. `include_ui!("home.iney")`).
    if let Some(caller_file) = Span::call_site().local_file()
        && let Some(parent) = caller_file.parent()
    {
        let candidate = parent.join(&rel_path);
        if candidate.is_file() {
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

fn extract_single_string_literal(input: TokenStream) -> Result<String, String> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    if tokens.len() != 1 {
        return Err(String::from(
            "include_ui! expects a single file path string literal, e.g. include_ui!(\"screens/home.iney\")",
        ));
    }
    let TokenTree::Literal(lit) = &tokens[0] else {
        return Err(String::from(
            "include_ui! expects a string literal path, e.g. include_ui!(\"screens/home.iney\")",
        ));
    };
    decode_string_literal(&lit.to_string())
        .map_err(|raw| format!("include_ui! expects a string literal path, found `{raw}`"))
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

fn compile_err_at(span: Span, msg: &str) -> TokenStream {
    let ts: TokenStream = format!("::core::compile_error!({msg:?});")
        .parse()
        .expect("compile_error tokens");
    set_span_recursive(ts, span)
}

fn set_span_recursive(stream: TokenStream, span: Span) -> TokenStream {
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
        let rust = codegen::generate_file(&ast, None).expect("generate rust");
        assert!(rust.contains("::iney_ui::card("));
        assert!(rust.contains("::iney_math::Color::WHITE"));
        assert!(rust.contains(".p(5.0_f32)"));
        assert!(rust.contains("::iney_core::image_canvas(icon)"));
        assert!(rust.contains(".on_click(move || { count.update(|c| *c += 1); })"));
        assert!(rust.contains("::iney_ui::ButtonVariant::Secondary"));
        assert!(rust.contains(", reset)"));
        assert!(rust.contains(
            "::iney_core::text_reactive(move || { format!(\"Count: {}\", count.get()) })"
        ));
        assert!(rust.contains(".bind_text_color(move || { theme.get().text })"));
        assert!(rust.contains(".visible_when(move || (count.get() > 0))"));
        assert!(rust.contains("for tag in &tags"));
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
        let err = codegen::generate_file(&ast, None).expect_err("must reject unknown prop");
        assert_eq!(err.span.line, 1);
        assert!(err.message.contains("not_a_real_prop"));
    }
}
