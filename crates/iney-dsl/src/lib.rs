//! `iney-dsl` — zero-dependency, compile-time Sass-style indentation UI DSL for `iney`.
//!
//! Compiles `.iney` screen files directly into static `iney-core` / `iney-ui` builder Rust code
//! at compile time: **0 runtime parser, 0 extra allocations, 0 ns overhead vs hand-written Rust**.
//!
//! # Syntax Highlights
//! - Indentation hierarchy (Sass/Pug style)
//! - Pixel & percent units: `5px`, `12.5px`, `100%`, `padding = (8px, 16px)`
//! - Compile-time linear `const Color` literals: `#fff`, `#1e293b`, `#3b82f6cc`, `transparent`, `oklch(...)`
//! - Explicit static (`=`) vs reactive (`= @expr`) bindings so static props never allocate closures
//! - Short auto-wrapped events (`@click = count.set(0)`, `@hover(h) = hovered.set(h)`) and direct handlers (`on_click = save`)
//! - Control flow (`when cond`, `if / else`, `for item in list`) and arbitrary custom Rust components

mod ast;
mod codegen;
mod color;
mod parser;

use std::path::PathBuf;

use proc_macro::{Span, TokenStream, TokenTree};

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
        Err(msg) => return compile_err(&msg),
    };

    let resolved = resolve_dsl_path(&rel_path);
    let source = match std::fs::read_to_string(&resolved) {
        Ok(s) => s,
        Err(e) => {
            return compile_err(&format!(
                "include_ui!: failed to read `{}` (resolved `{}`): {e}",
                rel_path,
                resolved.display()
            ));
        }
    };

    let ast = match parser::parse_dsl(&source) {
        Ok(f) => f,
        Err(e) => return compile_err(&format!("{}:{e}", resolved.display())),
    };

    let abs_display = resolved.to_string_lossy().into_owned();
    let rust_code = match codegen::generate_file(&ast, Some(&abs_display)) {
        Ok(code) => code,
        Err(e) => return compile_err(&format!("{}:{e}", resolved.display())),
    };

    match rust_code.parse::<TokenStream>() {
        Ok(ts) => ts,
        Err(e) => compile_err(&format!(
            "include_ui!: internal codegen produced invalid Rust tokens in `{}`: {e}\n--- generated ---\n{rust_code}",
            resolved.display()
        )),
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
    let raw = lit.to_string();
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Ok(inner.replace("\\\\", "\\").replace("\\\"", "\""))
    } else if let Some(inner) = raw.strip_prefix("r#\"").and_then(|s| s.strip_suffix("\"#")) {
        Ok(inner.to_owned())
    } else if let Some(inner) = raw.strip_prefix("r\"").and_then(|s| s.strip_suffix('"')) {
        Ok(inner.to_owned())
    } else {
        Err(format!(
            "include_ui! expects a string literal path, found `{raw}`"
        ))
    }
}

fn compile_err(msg: &str) -> TokenStream {
    format!("::core::compile_error!({msg:?});")
        .parse()
        .expect("compile_error tokens")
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
