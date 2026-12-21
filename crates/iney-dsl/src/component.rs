//! Zero-dependency `#[component]` proc-macro attribute generating static, monomorphized
//! `Component` builders with named props, defaults, slots, and children support.
//!
//! Preserves original `TokenTree` spans on the annotated function body so inline `ui! { ... }`
//! blocks inside `#[component]` functions keep exact Sass line/column indentation!

use std::fmt::Write as _;

use proc_macro::{Delimiter, Group, Punct, Spacing, Span, TokenStream, TokenTree};

/// Expands `#[component]` directly on a synthesized `fn(...) -> View` `TokenStream` (used by
/// `include_component!` for pure `.iney` component files).
pub(crate) fn expand_component_fn(
    item: TokenStream,
    core_path: &str,
) -> Result<TokenStream, (Span, String)> {
    expand_inner(item, core_path)
}

/// Expands `#[component]` (or `#[component(core = ...)]`) on a `fn(...) -> View`.
pub fn expand_component(
    attr: TokenStream,
    item: TokenStream,
    default_core_path: &str,
) -> TokenStream {
    let core_path = match parse_core_path_attr(attr, default_core_path) {
        Ok(p) => p,
        Err((span, msg)) => return crate::compile_err_at(span, &msg),
    };

    match expand_inner(item, &core_path) {
        Ok(ts) => ts,
        Err((span, msg)) => crate::compile_err_at(span, &msg),
    }
}

fn parse_core_path_attr(
    attr: TokenStream,
    default_core_path: &str,
) -> Result<String, (Span, String)> {
    let tokens: Vec<TokenTree> = attr.into_iter().collect();
    if tokens.is_empty() {
        return Ok(default_core_path.to_owned());
    }
    if tokens.len() >= 3
        && let TokenTree::Ident(key) = &tokens[0]
        && key.to_string() == "core"
        && let TokenTree::Punct(eq) = &tokens[1]
        && eq.as_char() == '='
    {
        let path_str = tokens_to_string(&tokens[2..]).trim().to_owned();
        if !path_str.is_empty() {
            return Ok(path_str);
        }
    }
    let span = tokens.first().map_or_else(Span::call_site, TokenTree::span);
    Err((
        span,
        String::from(
            "#[component] expects either no arguments or `#[component(core = path::to::core)]`",
        ),
    ))
}

#[derive(Debug)]
enum PropDefault {
    None,
    Trait,
    Expr(String),
}

#[derive(Debug)]
struct ParsedParam {
    name: String,
    kind: ParamKind,
    default: PropDefault,
    use_into: bool,
}

#[derive(Debug)]
enum ParamKind {
    Children,
    Optional { inner_ty: String },
    OptionalString,
    OptionalView,
    OptionalBoxedFn { trait_sig: String },
    Into { inner_ty: String },
    ImplFn { trait_sig: String },
    View,
    Plain { ty: String },
}

fn expand_inner(item: TokenStream, core_path: &str) -> Result<TokenStream, (Span, String)> {
    let tokens: Vec<TokenTree> = item.into_iter().collect();
    let mut i = 0_usize;

    // 1. Collect leading outer attributes (`#[doc = ...]`, `#[allow(...)]`, ...).
    let mut fn_attrs = Vec::new();
    while i + 1 < tokens.len()
        && matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '#')
        && matches!(&tokens[i + 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket)
    {
        fn_attrs.push(tokens[i].clone());
        fn_attrs.push(tokens[i + 1].clone());
        i += 2;
    }

    // 2. Collect visibility (`pub`, `pub(crate)`, `pub(super)`, `pub(in ...)`).
    let vis_start = i;
    if i < tokens.len()
        && let TokenTree::Ident(id) = &tokens[i]
        && id.to_string() == "pub"
    {
        i += 1;
        if i < tokens.len()
            && matches!(&tokens[i], TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis)
        {
            i += 1;
        }
    }
    let vis_tokens = &tokens[vis_start..i];
    let vis_str = tokens_to_string(vis_tokens);

    // 3. Reject `async fn`; allow optional `const` / `unsafe`.
    let qual_start = i;
    while i < tokens.len() {
        let TokenTree::Ident(id) = &tokens[i] else {
            break;
        };
        let s = id.to_string();
        if s == "async" {
            return Err((
                id.span(),
                String::from("#[component] cannot be applied to an `async fn`"),
            ));
        }
        if s == "const" || s == "unsafe" {
            i += 1;
        } else {
            break;
        }
    }
    let qual_tokens = &tokens[qual_start..i];

    // 4. Expect `fn` keyword.
    let fn_tok = tokens.get(i).ok_or_else(|| {
        (
            Span::call_site(),
            String::from("#[component] can only be applied to a `fn` returning `View`"),
        )
    })?;
    if !matches!(fn_tok, TokenTree::Ident(id) if id.to_string() == "fn") {
        return Err((
            fn_tok.span(),
            String::from("#[component] can only be applied to a `fn` returning `View`"),
        ));
    }
    i += 1;

    // 5. Function name identifier.
    let Some(TokenTree::Ident(name_ident)) = tokens.get(i) else {
        let span = tokens.get(i).map_or_else(Span::call_site, TokenTree::span);
        return Err((span, String::from("#[component] expected function name")));
    };
    let fn_name = name_ident.to_string();
    let fn_name_span = name_ident.span();
    i += 1;

    // 6. Reject explicit generic parameter list `<...>` with a helpful message.
    if matches!(tokens.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '<') {
        return Err((
            tokens[i].span(),
            String::from(
                "#[component] does not yet support explicit `<T>` generics; use `impl Into<T>` / `impl Fn(...) + 'static` or implement `Component` directly",
            ),
        ));
    }

    // 7. Parameter list `(...)`.
    let Some(TokenTree::Group(params_group)) = tokens.get(i) else {
        let span = tokens.get(i).map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            String::from("#[component] expected function parameter list `(...)`"),
        ));
    };
    if params_group.delimiter() != Delimiter::Parenthesis {
        return Err((
            params_group.span(),
            String::from("#[component] expected `(...)` parameter list"),
        ));
    }
    let (cleaned_params_stream, parsed_params) = parse_params(params_group.stream())?;
    let mut cleaned_params_group = Group::new(Delimiter::Parenthesis, cleaned_params_stream);
    cleaned_params_group.set_span(params_group.span());
    i += 1;

    // 8. Remainder (return type `-> View` + function body `{ ... }`), preserved with original spans!
    let rest_tokens = &tokens[i..];

    // 9. Reassemble original function with `#[allow(non_snake_case, clippy::too_many_arguments)]`
    //    and stripped `#[prop(...)]` attributes, keeping exact original spans on the body!
    let mut output: Vec<TokenTree> = Vec::new();
    let allow_fn: TokenStream =
        "#[allow(non_snake_case, clippy::too_many_arguments, clippy::needless_pass_by_value)]"
            .parse()
            .expect("allow attr");
    output.extend(allow_fn);
    output.extend(fn_attrs);
    output.extend(vis_tokens.iter().cloned());
    output.extend(qual_tokens.iter().cloned());
    output.push(fn_tok.clone());
    output.push(TokenTree::Ident(name_ident.clone()));
    output.push(TokenTree::Group(cleaned_params_group));
    output.extend(rest_tokens.iter().cloned());

    // 10. Generate zero-cost companion struct + Builder + `impl Component for Builder`.
    let builder_code = generate_builder_code(&vis_str, &fn_name, &parsed_params, core_path);
    let builder_ts: TokenStream = builder_code.parse().map_err(|e| {
        (
            fn_name_span,
            format!(
                "#[component]: internal codegen produced invalid Rust tokens: {e}\n--- generated ---\n{builder_code}"
            ),
        )
    })?;
    output.extend(crate::set_span_recursive(builder_ts, fn_name_span));

    Ok(output.into_iter().collect())
}

fn parse_params(stream: TokenStream) -> Result<(TokenStream, Vec<ParsedParam>), (Span, String)> {
    let raw: Vec<TokenTree> = stream.into_iter().collect();
    let chunks = split_tokens_on_comma(&raw);
    let mut cleaned_all: Vec<TokenTree> = Vec::new();
    let mut params = Vec::new();

    for (idx, chunk) in chunks.into_iter().enumerate() {
        if chunk.is_empty() {
            continue;
        }
        if idx > 0 {
            cleaned_all.push(TokenTree::Punct(Punct::new(',', Spacing::Alone)));
        }
        let (cleaned_chunk, parsed) = parse_single_param(chunk)?;
        cleaned_all.extend(cleaned_chunk);
        params.push(parsed);
    }

    Ok((cleaned_all.into_iter().collect(), params))
}

fn parse_single_param(
    chunk: &[TokenTree],
) -> Result<(Vec<TokenTree>, ParsedParam), (Span, String)> {
    let mut i = 0_usize;
    let mut cleaned = Vec::new();
    let mut default = PropDefault::None;
    let mut use_into = false;

    // Parse parameter attributes; strip `#[prop(...)]`, keep all others.
    while i + 1 < chunk.len()
        && matches!(&chunk[i], TokenTree::Punct(p) if p.as_char() == '#')
        && let TokenTree::Group(g) = &chunk[i + 1]
        && g.delimiter() == Delimiter::Bracket
    {
        let inner: Vec<TokenTree> = g.stream().into_iter().collect();
        if matches!(inner.first(), Some(TokenTree::Ident(id)) if id.to_string() == "prop") {
            if let Some(TokenTree::Group(prop_g)) = inner.get(1)
                && prop_g.delimiter() == Delimiter::Parenthesis
            {
                parse_prop_attr(prop_g.stream(), &mut default, &mut use_into)?;
            } else {
                return Err((
                    g.span(),
                    String::from(
                        "expected `#[prop(default)]`, `#[prop(default = expr)]`, or `#[prop(into)]`",
                    ),
                ));
            }
        } else {
            cleaned.push(chunk[i].clone());
            cleaned.push(chunk[i + 1].clone());
        }
        i += 2;
    }

    // Remainder of parameter goes verbatim into cleaned function signature.
    cleaned.extend(chunk[i..].iter().cloned());

    // Optional `mut` binding modifier.
    if matches!(chunk.get(i), Some(TokenTree::Ident(id)) if id.to_string() == "mut") {
        i += 1;
    }

    let Some(TokenTree::Ident(param_ident)) = chunk.get(i) else {
        let span = chunk.get(i).map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            String::from("#[component] parameter must be a simple identifier `name: Type`"),
        ));
    };
    let name = param_ident.to_string();
    i += 1;

    if !matches!(chunk.get(i), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
        let span = chunk.get(i).map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            format!("#[component] expected `:` after parameter `{name}`"),
        ));
    }
    i += 1;

    let ty_tokens = &chunk[i..];
    if ty_tokens.is_empty() {
        return Err((
            param_ident.span(),
            format!("#[component] missing type for parameter `{name}`"),
        ));
    }

    let kind = classify_param_type(&name, ty_tokens);
    Ok((
        cleaned,
        ParsedParam {
            name,
            kind,
            default,
            use_into,
        },
    ))
}

fn parse_prop_attr(
    stream: TokenStream,
    default: &mut PropDefault,
    use_into: &mut bool,
) -> Result<(), (Span, String)> {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    for item in split_tokens_on_comma(&tokens) {
        if item.is_empty() {
            continue;
        }
        let Some(TokenTree::Ident(key)) = item.first() else {
            return Err((
                item[0].span(),
                String::from("expected option inside `#[prop(...)]`"),
            ));
        };
        match key.to_string().as_str() {
            "default" => {
                if item.len() == 1 {
                    *default = PropDefault::Trait;
                } else if matches!(item.get(1), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    let expr = tokens_to_string(&item[2..]).trim().to_owned();
                    if expr.is_empty() {
                        return Err((
                            key.span(),
                            String::from("expected expression after `default =`"),
                        ));
                    }
                    *default = PropDefault::Expr(expr);
                } else {
                    return Err((
                        key.span(),
                        String::from("expected `default` or `default = <expr>`"),
                    ));
                }
            }
            "into" => {
                *use_into = true;
            }
            "optional" => {
                // Allowed ergonomic alias for `Option<T>` parameters.
            }
            other => {
                return Err((
                    key.span(),
                    format!(
                        "unknown `#[prop(...)]` option `{other}` (supported: default, into, optional)"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn classify_param_type(name: &str, ty_tokens: &[TokenTree]) -> ParamKind {
    let ty_str = tokens_to_string(ty_tokens).trim().to_owned();

    // `children: Vec<View>` (or `Vec<...::View>`)
    if name == "children"
        && let Some(inner) = unwrap_generic_type(&ty_str, "Vec")
        && is_view_type(inner)
    {
        return ParamKind::Children;
    }

    // `Option<T>`
    if let Some(inner) = unwrap_generic_type(&ty_str, "Option") {
        if inner == "String" || inner.ends_with("::String") {
            return ParamKind::OptionalString;
        }
        if is_view_type(inner) {
            return ParamKind::OptionalView;
        }
        if let Some(dyn_inner) = unwrap_generic_type(inner, "Box")
            && let Some(trait_sig) = dyn_inner.trim().strip_prefix("dyn ")
            && trait_sig.trim_start().starts_with("Fn")
        {
            return ParamKind::OptionalBoxedFn {
                trait_sig: ensure_static_bound(trait_sig.trim()),
            };
        }
        return ParamKind::Optional {
            inner_ty: inner.to_owned(),
        };
    }

    // `impl Into<T>`
    if let Some(rest) = ty_str.strip_prefix("impl ") {
        let rest_trim = rest.trim();
        if let Some(inner) = unwrap_generic_type(rest_trim, "Into") {
            return ParamKind::Into {
                inner_ty: inner.to_owned(),
            };
        }
        if rest_trim.starts_with("Fn") {
            return ParamKind::ImplFn {
                trait_sig: ensure_static_bound(rest_trim),
            };
        }
    }

    // Plain `String` automatically gets `impl Into<String>` ergonomics!
    if ty_str == "String" || ty_str.ends_with("::String") {
        return ParamKind::Into { inner_ty: ty_str };
    }

    // Plain `View` accepts any `impl Component`!
    if is_view_type(&ty_str) {
        return ParamKind::View;
    }

    ParamKind::Plain { ty: ty_str }
}

fn is_view_type(ty: &str) -> bool {
    let t = ty.trim();
    t == "View" || t.ends_with("::View")
}

fn ensure_static_bound(sig: &str) -> String {
    if sig.contains("'static") {
        sig.to_owned()
    } else {
        format!("{sig} + 'static")
    }
}

/// Extracts `Inner` from `Wrapper<Inner>` or `some::path::Wrapper<Inner>`.
fn unwrap_generic_type<'a>(ty: &'a str, wrapper: &str) -> Option<&'a str> {
    let trimmed = ty.trim();
    let lt = trimmed.find('<')?;
    if !trimmed.ends_with('>') {
        return None;
    }
    let head = trimmed[..lt].trim();
    let last_seg = head.rsplit("::").next().unwrap_or(head).trim();
    if last_seg != wrapper {
        return None;
    }
    // Verify `<` matches the final `>` at depth 0.
    let mut depth = 0_i32;
    for (idx, ch) in trimmed[lt..].char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 && lt + idx + 1 != trimmed.len() {
                    return None;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    Some(trimmed[lt + 1..trimmed.len() - 1].trim())
}

fn generate_builder_code(
    vis: &str,
    fn_name: &str,
    params: &[ParsedParam],
    core_path: &str,
) -> String {
    let vis_prefix = if vis.trim().is_empty() {
        String::new()
    } else {
        format!("{} ", vis.trim())
    };
    let builder_name = format!("{fn_name}Builder");

    let mut out = String::new();

    // Companion zero-sized type (braced so it lives strictly in the type namespace and never
    // collides with `fn <Name>` in the value namespace!) so `<Name>::builder()` works seamlessly.
    let _ = writeln!(
        out,
        "#[derive(Debug, Clone, Copy)] #[allow(non_camel_case_types)] {vis_prefix}struct {fn_name} {{}}"
    );

    // Builder struct storing fields on the stack (zero heap overhead, fully inlinable).
    let _ = writeln!(
        out,
        "#[allow(non_camel_case_types, missing_debug_implementations)] {vis_prefix}struct {builder_name} {{"
    );
    for p in params {
        let field_ty = match &p.kind {
            ParamKind::Children => format!("::std::vec::Vec<{core_path}::View>"),
            ParamKind::Optional { inner_ty } => {
                format!("::core::option::Option<{inner_ty}>")
            }
            ParamKind::OptionalString => {
                String::from("::core::option::Option<::std::string::String>")
            }
            ParamKind::OptionalView | ParamKind::View => {
                format!("::core::option::Option<{core_path}::View>")
            }
            ParamKind::OptionalBoxedFn { trait_sig } | ParamKind::ImplFn { trait_sig } => {
                format!("::core::option::Option<::std::boxed::Box<dyn {trait_sig}>>")
            }
            ParamKind::Into { inner_ty } => format!("::core::option::Option<{inner_ty}>"),
            ParamKind::Plain { ty } => format!("::core::option::Option<{ty}>"),
        };
        let _ = writeln!(out, "    {}: {field_ty},", p.name);
    }
    out.push_str("}\n");

    // `impl <Name> { pub fn builder() -> <Name>Builder { ... } }`
    let _ = writeln!(out, "#[allow(dead_code)] impl {fn_name} {{");
    let _ = writeln!(
        out,
        "    #[must_use] {vis_prefix}fn builder() -> {builder_name} {{"
    );
    let _ = writeln!(out, "        {builder_name} {{");
    for p in params {
        let init = match &p.kind {
            ParamKind::Children => "::std::vec::Vec::new()",
            _ => "::core::option::Option::None",
        };
        let _ = writeln!(out, "            {}: {init},", p.name);
    }
    out.push_str("        }\n    }\n}\n");

    // Setters on `<Name>Builder`.
    let _ = writeln!(
        out,
        "#[allow(dead_code, clippy::wrong_self_convention)] impl {builder_name} {{"
    );
    for p in params {
        match &p.kind {
            ParamKind::Children => {
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn child(mut self, child: impl {core_path}::Component) -> Self {{ \
                        self.{name}.push({core_path}::Component::render(child)); \
                        self \
                    }}",
                    name = p.name,
                );
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn {name}(mut self, items: impl ::core::iter::IntoIterator<Item = {core_path}::View>) -> Self {{ \
                        self.{name}.extend(items); \
                        self \
                    }}",
                    name = p.name,
                );
            }
            ParamKind::OptionalString => {
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl ::core::convert::Into<::std::string::String>) -> Self {{ \
                        self.{name} = ::core::option::Option::Some(::core::convert::Into::into(value)); \
                        self \
                    }}",
                    name = p.name,
                );
            }
            ParamKind::OptionalView | ParamKind::View => {
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl {core_path}::Component) -> Self {{ \
                        self.{name} = ::core::option::Option::Some({core_path}::Component::render(value)); \
                        self \
                    }}",
                    name = p.name,
                );
            }
            ParamKind::OptionalBoxedFn { trait_sig } | ParamKind::ImplFn { trait_sig } => {
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl {trait_sig}) -> Self {{ \
                        self.{name} = ::core::option::Option::Some(::std::boxed::Box::new(value)); \
                        self \
                    }}",
                    name = p.name,
                );
            }
            ParamKind::Optional { inner_ty } => {
                if p.use_into {
                    let _ = writeln!(
                        out,
                        "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl ::core::convert::Into<{inner_ty}>) -> Self {{ \
                            self.{name} = ::core::option::Option::Some(::core::convert::Into::into(value)); \
                            self \
                        }}",
                        name = p.name,
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "    #[must_use] {vis_prefix}fn {name}(mut self, value: {inner_ty}) -> Self {{ \
                            self.{name} = ::core::option::Option::Some(value); \
                            self \
                        }}",
                        name = p.name,
                    );
                }
            }
            ParamKind::Into { inner_ty } => {
                let _ = writeln!(
                    out,
                    "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl ::core::convert::Into<{inner_ty}>) -> Self {{ \
                        self.{name} = ::core::option::Option::Some(::core::convert::Into::into(value)); \
                        self \
                    }}",
                    name = p.name,
                );
            }
            ParamKind::Plain { ty } => {
                if p.use_into {
                    let _ = writeln!(
                        out,
                        "    #[must_use] {vis_prefix}fn {name}(mut self, value: impl ::core::convert::Into<{ty}>) -> Self {{ \
                            self.{name} = ::core::option::Option::Some(::core::convert::Into::into(value)); \
                            self \
                        }}",
                        name = p.name,
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "    #[must_use] {vis_prefix}fn {name}(mut self, value: {ty}) -> Self {{ \
                            self.{name} = ::core::option::Option::Some(value); \
                            self \
                        }}",
                        name = p.name,
                    );
                }
            }
        }
    }
    out.push_str("}\n");

    // `impl Component for <Name>Builder`
    let _ = writeln!(out, "impl {core_path}::Component for {builder_name} {{");
    let _ = writeln!(out, "    fn render(self) -> {core_path}::View {{");
    let _ = writeln!(out, "        {fn_name}(");
    for p in params {
        let arg_expr = match &p.kind {
            ParamKind::Children => format!("self.{}", p.name),
            ParamKind::Optional { .. }
            | ParamKind::OptionalString
            | ParamKind::OptionalView
            | ParamKind::OptionalBoxedFn { .. } => match &p.default {
                PropDefault::None | PropDefault::Trait => format!("self.{}", p.name),
                PropDefault::Expr(def) => format!("self.{}.or_else(|| {{ {def} }})", p.name),
            },
            ParamKind::Into { .. } => match &p.default {
                PropDefault::None => format!(
                    "self.{name}.unwrap_or_else(|| ::core::panic!(\"component `{fn_name}` missing required prop `{name}`\"))",
                    name = p.name,
                ),
                PropDefault::Trait => format!("self.{}.unwrap_or_default()", p.name),
                PropDefault::Expr(def) => format!(
                    "self.{}.unwrap_or_else(|| ::core::convert::Into::into({{ {def} }}))",
                    p.name
                ),
            },
            ParamKind::ImplFn { .. } | ParamKind::View | ParamKind::Plain { .. } => {
                match &p.default {
                    PropDefault::None => format!(
                        "self.{name}.unwrap_or_else(|| ::core::panic!(\"component `{fn_name}` missing required prop `{name}`\"))",
                        name = p.name,
                    ),
                    PropDefault::Trait => format!("self.{}.unwrap_or_default()", p.name),
                    PropDefault::Expr(def) => {
                        if p.use_into {
                            format!(
                                "self.{}.unwrap_or_else(|| ::core::convert::Into::into({{ {def} }}))",
                                p.name
                            )
                        } else {
                            format!("self.{}.unwrap_or_else(|| {{ {def} }})", p.name)
                        }
                    }
                }
            }
        };
        let _ = writeln!(out, "            {arg_expr},");
    }
    out.push_str("        )\n    }\n}\n");

    out
}

fn split_tokens_on_comma(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    let mut parts = Vec::new();
    let mut start = 0_usize;
    let mut angle_depth = 0_i32;

    for (i, tt) in tokens.iter().enumerate() {
        if let TokenTree::Punct(p) = tt {
            match p.as_char() {
                '<' => angle_depth += 1,
                '>' if angle_depth > 0 => angle_depth -= 1,
                ',' if angle_depth == 0 => {
                    parts.push(&tokens[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    tokens.iter().cloned().collect::<TokenStream>().to_string()
}
