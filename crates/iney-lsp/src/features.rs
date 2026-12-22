//! LSP language feature providers: completion, hover, signatureHelp, inlayHint,
//! definition, references, rename, documentSymbol, workspaceSymbol, documentColor,
//! foldingRange, and codeAction.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;

use crate::analyzer::{
    CallArgKind, CursorContext, DocumentAnalysis, LocalBindingKind, active_call_arg_index,
    is_valid_ident,
};
use crate::catalog::{
    BARE_FLAGS, COMMON_PROPS, ICONS, KEYWORDS, SHORT_EVENTS, TAGS, THEME_TOKENS, TagCategory,
    find_event, find_flag, find_icon, find_keyword, find_prop, find_tag, find_theme_token,
};
use crate::json::JsonValue;
use crate::lexer::TokenKind;
use crate::protocol::{Position, Range, path_to_uri};
use crate::workspace::{WorkspaceIndex, collect_iney_files};

// LSP CompletionItemKind constants
const KIND_FUNCTION: u32 = 3;
const KIND_FIELD: u32 = 5;
const KIND_VARIABLE: u32 = 6;
const KIND_CLASS: u32 = 7;
const KIND_PROPERTY: u32 = 10;
const KIND_VALUE: u32 = 12;
const KIND_KEYWORD: u32 = 14;
const KIND_SNIPPET: u32 = 15;
const KIND_COLOR: u32 = 16;
const KIND_ENUM_MEMBER: u32 = 20;
const KIND_CONSTANT: u32 = 21;
const KIND_EVENT: u32 = 23;

// =========================================================================
// Completion (`textDocument/completion`)
// =========================================================================

pub fn completion(
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    pos: Position,
) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);
    let ctx = analysis.cursor_context(src, offset);
    let mut items: Vec<JsonValue> = Vec::new();

    match ctx {
        CursorContext::InsideI18nString {
            prefix,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            for (key, locales) in &workspace.locales.translations {
                if !needle.is_empty() && !key.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let primary = locales.first().map_or("", |(_, v)| v.as_str());
                let mut doc = format!("**i18n** `{key}`\n\n");
                for (loc, val) in locales {
                    let _ = writeln!(doc, "- `{loc}`: \"{val}\"");
                }
                items.push(make_item(
                    key,
                    KIND_VALUE,
                    primary,
                    &doc,
                    key,
                    false,
                    Some(range),
                    &format!("0_{key}"),
                ));
            }
        }

        CursorContext::ThemeToken {
            prefix,
            dollar_start,
            replace_end,
        } => {
            let range = analysis.lines.span_to_range(src, dollar_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            for tok in THEME_TOKENS {
                if !needle.is_empty() && !tok.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let label = format!("${}", tok.name);
                let doc = format!(
                    "```rust\n{}: {}\n```\n{}\n\nExpands to `{}` (zero-cost reactive binding).",
                    label, tok.rust_type, tok.summary, tok.expansion
                );
                let kind = if tok.is_color {
                    KIND_COLOR
                } else {
                    KIND_CONSTANT
                };
                items.push(make_item(
                    &label,
                    kind,
                    tok.rust_type,
                    &doc,
                    &label,
                    false,
                    Some(range),
                    &format!("0_{}", tok.name),
                ));
            }
        }

        CursorContext::IconPath {
            prefix,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            for ic in ICONS {
                if !needle.is_empty() && !ic.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                items.push(make_item(
                    ic.name,
                    KIND_ENUM_MEMBER,
                    "Icon",
                    &format!("`Icon::{}`\n\n{}", ic.name, ic.summary),
                    ic.name,
                    false,
                    Some(range),
                    &format!("0_{}", ic.name),
                ));
            }
        }

        CursorContext::AtTrigger {
            prefix,
            at_start,
            replace_end,
            in_element_tag,
            at_statement_start,
        } => {
            let range = analysis.lines.span_to_range(src, at_start, replace_end);
            let needle = prefix.to_ascii_lowercase();

            if let Some(tag_name) = in_element_tag {
                // Widget-specific events first!
                if let Some(ts) = find_tag(&tag_name) {
                    for ev in ts.extra_events {
                        if !needle.is_empty() && !ev.name.to_ascii_lowercase().contains(&needle) {
                            continue;
                        }
                        let label = format!("@{}", ev.name);
                        items.push(make_item(
                            &label,
                            KIND_EVENT,
                            ev.signature,
                            ev.summary,
                            ev.snippet,
                            true,
                            Some(range),
                            &format!("0_{}", ev.name),
                        ));
                    }
                }
                for ev in SHORT_EVENTS {
                    if !needle.is_empty() && !ev.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    let label = format!("@{}", ev.name);
                    items.push(make_item(
                        &label,
                        KIND_EVENT,
                        ev.signature,
                        ev.summary,
                        ev.snippet,
                        true,
                        Some(range),
                        &format!("1_{}", ev.name),
                    ));
                }
            } else if at_statement_start {
                for kw in KEYWORDS.iter().filter(|k| k.is_directive) {
                    let short = kw.name.trim_start_matches('@');
                    if !needle.is_empty() && !short.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        kw.name,
                        KIND_KEYWORD,
                        "directive",
                        kw.summary,
                        kw.snippet,
                        true,
                        Some(range),
                        &format!("0_{short}"),
                    ));
                }
            } else {
                // Inside reactive value `@...` (`text(@...)`, `bg = @...`, `visible = @...`)
                let reactive_snippets = [
                    (
                        "@t",
                        "@t(\"key\")",
                        "Reactive i18n lookup.",
                        "@t(\"${1:key}\")$0",
                    ),
                    (
                        "@if",
                        "@if cond { a } else { b }",
                        "Reactive inline conditional expression.",
                        "@if ${1:cond} { $2 } else { $3 }$0",
                    ),
                    (
                        "@match",
                        "@match val { ... }",
                        "Reactive inline match expression.",
                        "@match ${1:val} {\n    ${2:_} => $3,\n}$0",
                    ),
                ];
                for (lbl, detail, doc, snip) in reactive_snippets {
                    let short = lbl.trim_start_matches('@');
                    if !needle.is_empty() && !short.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        lbl,
                        KIND_SNIPPET,
                        detail,
                        doc,
                        snip,
                        true,
                        Some(range),
                        &format!("0_{short}"),
                    ));
                }
                // Local bindings right after `@`!
                for b in analysis.bindings_at_line(pos.line) {
                    if !needle.is_empty() && !b.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    let label = format!("@{}", b.name);
                    let detail = b.ty.as_deref().unwrap_or(b.kind.label());
                    items.push(make_item(
                        &label,
                        KIND_VARIABLE,
                        detail,
                        &format!("Reactive read of `{}` (`{}`).", b.name, b.kind.label()),
                        &label,
                        false,
                        Some(range),
                        &format!("1_{}", b.name),
                    ));
                }
            }
        }

        CursorContext::PropValue {
            tag,
            prop,
            prefix,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            let prop_spec = find_prop(Some(&tag), &prop);

            if let Some(ps) = prop_spec {
                // Enum values first!
                for &(val, doc) in ps.enum_values {
                    if !needle.is_empty() && !val.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        val,
                        KIND_ENUM_MEMBER,
                        ps.value_type,
                        doc,
                        val,
                        false,
                        Some(range),
                        &format!("0_{val}"),
                    ));
                }
                // Color props -> `$theme` color tokens + `transparent`!
                if ps.is_color {
                    for tok in THEME_TOKENS.iter().filter(|t| t.is_color) {
                        let label = format!("${}", tok.name);
                        if !needle.is_empty() && !tok.name.to_ascii_lowercase().contains(&needle) {
                            continue;
                        }
                        items.push(make_item(
                            &label,
                            KIND_COLOR,
                            "Theme Color",
                            tok.summary,
                            &label,
                            false,
                            Some(range),
                            &format!("1_{}", tok.name),
                        ));
                    }
                    if needle.is_empty() || "transparent".contains(&needle) {
                        items.push(make_item(
                            "transparent",
                            KIND_COLOR,
                            "Color::TRANSPARENT",
                            "Fully transparent color (`Color::TRANSPARENT`).",
                            "transparent",
                            false,
                            Some(range),
                            "1_z_transparent",
                        ));
                    }
                }
                // Reactive props -> offer `@if` and `@t` helpers.
                if ps.supports_reactive && needle.is_empty() {
                    if prop == "tooltip" || prop == "title" || prop == "text" {
                        items.push(make_item(
                            "@t(\"...\")",
                            KIND_SNIPPET,
                            "Reactive i18n string",
                            "Localized string from `locales/*.json`.",
                            "@t(\"${1:key}\")",
                            true,
                            Some(range),
                            "2_at_t",
                        ));
                    }
                    items.push(make_item(
                        "@if ... { ... } else { ... }",
                        KIND_SNIPPET,
                        "Reactive conditional",
                        "Reactive inline conditional binding.",
                        "@if ${1:cond} { $2 } else { $3 }",
                        true,
                        Some(range),
                        "2_at_if",
                    ));
                }
            }

            // Radius props -> `$radius_*` tokens.
            if matches!(prop.as_str(), "rounded" | "radius") {
                for tok in THEME_TOKENS
                    .iter()
                    .filter(|t| t.name.starts_with("radius_"))
                {
                    let label = format!("${}", tok.name);
                    if !needle.is_empty() && !tok.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        &label,
                        KIND_CONSTANT,
                        "f32",
                        tok.summary,
                        &label,
                        false,
                        Some(range),
                        &format!("0_{}", tok.name),
                    ));
                }
            }

            // Always offer local bindings in scope.
            push_local_binding_completions(
                analysis,
                pos.line,
                &needle,
                Some(range),
                "3_",
                &mut items,
            );
        }

        CursorContext::ElementFirstIconArg {
            prefix,
            replace_start,
            replace_end,
            ..
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            for ic in ICONS {
                if !needle.is_empty() && !ic.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                items.push(make_item(
                    ic.name,
                    KIND_ENUM_MEMBER,
                    "Icon",
                    &format!("`iney_ui::Icon::{}`\n\n{}", ic.name, ic.summary),
                    ic.name,
                    false,
                    Some(range),
                    &format!("0_{}", ic.name),
                ));
            }
            push_local_binding_completions(
                analysis,
                pos.line,
                &needle,
                Some(range),
                "1_",
                &mut items,
            );
        }

        CursorContext::ElementPropOrFlag {
            tag,
            prefix,
            used_props,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();

            if let Some(ts) = find_tag(&tag) {
                // 1. Widget-specific props first
                for p in ts.specific_props {
                    if used_props.contains(p.name) {
                        continue;
                    }
                    if !needle.is_empty() && !p.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        p.name,
                        KIND_PROPERTY,
                        p.value_type,
                        &format!("**`{}`** on `{}`\n\n{}", p.name, ts.name, p.summary),
                        p.snippet,
                        true,
                        Some(range),
                        &format!("0_{}", p.name),
                    ));
                }
                // 2. Widget-specific extra flags
                for &fl in ts.extra_flags {
                    if used_props.contains(fl) {
                        continue;
                    }
                    if !needle.is_empty() && !fl.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        fl,
                        KIND_ENUM_MEMBER,
                        "flag",
                        &format!("Bare flag `{fl}` on `{}`.", ts.name),
                        fl,
                        false,
                        Some(range),
                        &format!("0_flag_{fl}"),
                    ));
                }
                // 3. Common props
                for p in COMMON_PROPS {
                    if used_props.contains(p.name)
                        || ts.specific_props.iter().any(|sp| sp.name == p.name)
                    {
                        continue;
                    }
                    if !needle.is_empty() && !p.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    let reactive_note = if p.supports_reactive {
                        "\n\nSupports `@reactive` binding."
                    } else {
                        ""
                    };
                    items.push(make_item(
                        p.name,
                        KIND_PROPERTY,
                        p.value_type,
                        &format!("{}{reactive_note}", p.summary),
                        p.snippet,
                        true,
                        Some(range),
                        &format!("1_{}", p.name),
                    ));
                }
                // 4. Bare flags
                for fl in BARE_FLAGS {
                    if used_props.contains(fl.name) {
                        continue;
                    }
                    if !needle.is_empty() && !fl.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        fl.name,
                        KIND_ENUM_MEMBER,
                        "bare flag",
                        &format!("{}\n\nExpands to `{}`.", fl.summary, fl.expansion),
                        fl.name,
                        false,
                        Some(range),
                        &format!("2_{}", fl.name),
                    ));
                }
                // 5. Short events (widget-specific + common)
                for ev in ts.extra_events.iter().chain(SHORT_EVENTS.iter()) {
                    let label = format!("@{}", ev.name);
                    if used_props.contains(&label) {
                        continue;
                    }
                    if !needle.is_empty() && !ev.name.to_ascii_lowercase().contains(&needle) {
                        continue;
                    }
                    items.push(make_item(
                        &label,
                        KIND_EVENT,
                        ev.signature,
                        ev.summary,
                        ev.snippet,
                        true,
                        Some(range),
                        &format!("3_{}", ev.name),
                    ));
                }
            } else {
                // Custom component: offer its exact declared parameters!
                let comp_params = analysis
                    .components
                    .iter()
                    .find(|c| c.name == tag)
                    .map(|c| c.params.as_slice())
                    .or_else(|| workspace.components.get(&tag).map(|c| c.params.as_slice()));

                if let Some(params) = comp_params {
                    for p in params {
                        if used_props.contains(&p.name) || p.name == "children" {
                            continue;
                        }
                        if !needle.is_empty() && !p.name.to_ascii_lowercase().contains(&needle) {
                            continue;
                        }
                        let req = if p.has_default { " (optional)" } else { "" };
                        items.push(make_item(
                            &p.name,
                            KIND_FIELD,
                            &format!("{}{req}", p.ty),
                            &format!("Parameter `{}: {}` of component `{tag}`.", p.name, p.ty),
                            &format!("{} = $0", p.name),
                            true,
                            Some(range),
                            &format!("0_{}", p.name),
                        ));
                    }
                }
                // Also offer common `@click` etc. and local bindings.
                push_local_binding_completions(
                    analysis,
                    pos.line,
                    &needle,
                    Some(range),
                    "2_",
                    &mut items,
                );
            }
        }

        CursorContext::StatementStart {
            prefix,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();

            // 1. Built-in tags
            for t in TAGS {
                if !needle.is_empty() && !t.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let cat = match t.category {
                    TagCategory::Core => "iney-core",
                    TagCategory::Ui => "iney-ui",
                };
                let doc = format!(
                    "```iney\n{}\n```\n{}\n\n**Example:**\n```iney\n{}\n```",
                    t.signature, t.summary, t.example
                );
                items.push(make_item(
                    t.name,
                    KIND_FUNCTION,
                    cat,
                    &doc,
                    t.snippet,
                    true,
                    Some(range),
                    &format!("0_{}", t.name),
                ));
            }

            // 2. Workspace & local custom components
            let mut seen_comp = BTreeMap::new();
            for (name, sym) in &workspace.components {
                seen_comp.insert(
                    name.clone(),
                    (sym.signature(), sym.doc.clone(), sym.params.clone()),
                );
            }
            for c in &analysis.components {
                let sig = format!(
                    "{}component {}({})",
                    if c.vis.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", c.vis)
                    },
                    c.name,
                    c.params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, p.ty))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                seen_comp.insert(c.name.clone(), (sig, String::new(), c.params.clone()));
            }
            for (name, (sig, doc, params)) in seen_comp {
                if !needle.is_empty() && !name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                // Build smart snippet filling required params!
                let req_params: Vec<&str> = params
                    .iter()
                    .filter(|p| !p.has_default && p.name != "children")
                    .map(|p| p.name.as_str())
                    .collect();
                let snip = if req_params.is_empty() {
                    format!("{name}($1)$0")
                } else {
                    let fields: Vec<String> = req_params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{p} = ${{{}:{p}}}", i + 1))
                        .collect();
                    format!("{name}({})$0", fields.join(", "))
                };
                let md = if doc.is_empty() {
                    format!("```iney\n{sig}\n```")
                } else {
                    format!("```iney\n{sig}\n```\n{doc}")
                };
                items.push(make_item(
                    &name,
                    KIND_CLASS,
                    "component",
                    &md,
                    &snip,
                    true,
                    Some(range),
                    &format!("1_{name}"),
                ));
            }

            // 3. Keywords & `@directives`
            for kw in KEYWORDS {
                if !needle.is_empty() && !kw.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                items.push(make_item(
                    kw.name,
                    KIND_KEYWORD,
                    if kw.is_directive {
                        "directive"
                    } else {
                        "keyword"
                    },
                    kw.summary,
                    kw.snippet,
                    true,
                    Some(range),
                    &format!("2_{}", kw.name),
                ));
            }
        }

        CursorContext::Expression {
            prefix,
            replace_start,
            replace_end,
        } => {
            let range = analysis
                .lines
                .span_to_range(src, replace_start, replace_end);
            let needle = prefix.to_ascii_lowercase();
            push_local_binding_completions(
                analysis,
                pos.line,
                &needle,
                Some(range),
                "0_",
                &mut items,
            );

            for tok in THEME_TOKENS {
                let label = format!("${}", tok.name);
                if !needle.is_empty() && !tok.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                items.push(make_item(
                    &label,
                    if tok.is_color {
                        KIND_COLOR
                    } else {
                        KIND_CONSTANT
                    },
                    tok.rust_type,
                    tok.summary,
                    &label,
                    false,
                    Some(range),
                    &format!("1_{}", tok.name),
                ));
            }

            for &(kw, doc) in &[
                ("transparent", "Transparent `Color::TRANSPARENT`."),
                ("true", "Boolean `true`."),
                ("false", "Boolean `false`."),
                (
                    "use_context",
                    "Read scoped reactive context `use_context::<T>()`.",
                ),
                ("create_signal", "Create a new reactive `Signal<T>`."),
            ] {
                if !needle.is_empty() && !kw.contains(&needle) {
                    continue;
                }
                items.push(make_item(
                    kw,
                    KIND_KEYWORD,
                    "expr",
                    doc,
                    kw,
                    false,
                    Some(range),
                    &format!("2_{kw}"),
                ));
            }
        }
    }

    JsonValue::object([
        ("isIncomplete", JsonValue::Bool(false)),
        ("items", JsonValue::Array(items)),
    ])
}

fn push_local_binding_completions(
    analysis: &DocumentAnalysis,
    line: u32,
    needle: &str,
    range: Option<Range>,
    sort_prefix: &str,
    items: &mut Vec<JsonValue>,
) {
    let mut seen = std::collections::HashSet::new();
    for b in analysis.bindings_at_line(line) {
        if !seen.insert(b.name.as_str()) {
            continue;
        }
        if !needle.is_empty() && !b.name.to_ascii_lowercase().contains(needle) {
            continue;
        }
        let detail = b.ty.as_deref().unwrap_or(b.kind.label());
        let doc = format!("Local `{}` (`{}`)", b.name, b.kind.label());
        items.push(make_item(
            &b.name,
            KIND_VARIABLE,
            detail,
            &doc,
            &b.name,
            false,
            range,
            &format!("{sort_prefix}{}", b.name),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn make_item(
    label: &str,
    kind: u32,
    detail: &str,
    doc_md: &str,
    insert_text: &str,
    is_snippet: bool,
    replace_range: Option<Range>,
    sort_text: &str,
) -> JsonValue {
    let mut entries: Vec<(&'static str, JsonValue)> = vec![
        ("label", JsonValue::str(label)),
        ("kind", JsonValue::u32(kind)),
        ("detail", JsonValue::str(detail)),
        (
            "documentation",
            JsonValue::object([
                ("kind", JsonValue::str("markdown")),
                ("value", JsonValue::str(doc_md)),
            ]),
        ),
        ("sortText", JsonValue::str(sort_text)),
        (
            "insertTextFormat",
            JsonValue::u32(if is_snippet { 2 } else { 1 }),
        ),
    ];
    if let Some(range) = replace_range {
        entries.push((
            "textEdit",
            JsonValue::object([
                ("range", range.to_json()),
                ("newText", JsonValue::str(insert_text)),
            ]),
        ));
    } else {
        entries.push(("insertText", JsonValue::str(insert_text)));
    }
    JsonValue::object(entries)
}

// =========================================================================
// Hover (`textDocument/hover`)
// =========================================================================

pub fn hover(
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    pos: Position,
) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);

    // 1. Inside an i18n key string `@t("key")` or `t("key")`?
    if let Some(iref) = analysis
        .i18n_refs
        .iter()
        .find(|r| offset >= r.quote_start && offset <= r.key_end + 1)
    {
        let mut md = format!("### i18n `{}`\n", iref.key);
        if let Some(entries) = workspace.locales.translations.get(&iref.key) {
            for (loc, val) in entries {
                let _ = writeln!(md, "- **`{loc}`**: \"{val}\"");
            }
        } else {
            md.push_str("\n*Key not found in workspace `locales/*.json`.*");
        }
        return make_hover(
            &md,
            Some(
                analysis
                    .lines
                    .span_to_range(src, iref.key_start, iref.key_end),
            ),
        );
    }

    // Locate token under cursor.
    let Some(tok) = token_at_offset(&analysis.tokens, offset) else {
        return JsonValue::Null;
    };
    let text = tok.slice(src);
    let tok_range = analysis.lines.span_to_range(src, tok.start, tok.end);

    // 2. `$theme` token
    if tok.kind == TokenKind::ThemeToken {
        let name = &text[1..];
        if let Some(spec) = find_theme_token(name) {
            let md = format!(
                "```rust\n${}: {}\n```\n{}\n\nExpands to `{}` (auto-hoisted reactive `Theme` binding).",
                spec.name, spec.rust_type, spec.summary, spec.expansion
            );
            return make_hover(&md, Some(tok_range));
        }
    }

    // 3. `@event` or `@directive`
    if tok.kind == TokenKind::AtIdent {
        let name = &text[1..];
        if let Some(kw) = find_keyword(text) {
            let md = format!("```iney\n{}\n```\n{}", kw.name, kw.summary);
            return make_hover(&md, Some(tok_range));
        }
        let enclosing_tag = analysis
            .enclosing_element_call(tok.start)
            .map(|e| e.tag.as_str());
        if let Some(ev) = find_event(enclosing_tag, name) {
            let md = format!("```iney\n{}\n```\n{}", ev.signature, ev.summary);
            return make_hover(&md, Some(tok_range));
        }
    }

    // 4. Inside an element call: check prop name, bare flag, or Icon arg!
    if let Some(elem) = analysis.enclosing_element_call(tok.start) {
        let tag_spec = find_tag(&elem.tag);
        for arg in &elem.args {
            match arg {
                CallArgKind::NamedProp {
                    name,
                    name_start,
                    name_end,
                    ..
                } if tok.start >= *name_start && tok.end <= *name_end => {
                    if let Some(ps) = find_prop(tag_spec.map(|t| t.name), name) {
                        let mut md =
                            format!("```iney\n{name}: {}\n```\n{}", ps.value_type, ps.summary);
                        if ps.supports_reactive {
                            md.push_str("\n\nSupports `@reactive` binding.");
                        }
                        if !ps.enum_values.is_empty() {
                            let vals: Vec<&str> = ps.enum_values.iter().map(|&(v, _)| v).collect();
                            let _ = write!(md, "\n\n**Values:** `{}`", vals.join("`, `"));
                        }
                        return make_hover(&md, Some(tok_range));
                    }
                    // Custom component parameter hover!
                    if let Some(comp) = workspace.components.get(&elem.tag)
                        && let Some(p) = comp.params.iter().find(|p| p.name == *name)
                    {
                        let md = format!(
                            "```rust\n{}: {}\n```\nParameter of component `{}`.",
                            p.name, p.ty, comp.name
                        );
                        return make_hover(&md, Some(tok_range));
                    }
                }
                CallArgKind::Positional {
                    start,
                    end,
                    bare_ident: Some(id),
                    ..
                } if tok.start >= *start && tok.end <= *end => {
                    if tag_spec.is_some_and(|t| t.first_arg_is_icon)
                        && let Some(ic) = find_icon(id)
                    {
                        let md =
                            format!("```rust\niney_ui::Icon::{}\n```\n{}", ic.name, ic.summary);
                        return make_hover(&md, Some(tok_range));
                    }
                    if let Some(fl) = find_flag(id) {
                        let md = format!(
                            "```iney\n{} (bare flag)\n```\n{}\n\nExpands to `{}`.",
                            fl.name, fl.summary, fl.expansion
                        );
                        return make_hover(&md, Some(tok_range));
                    }
                }
                _ => {}
            }
        }
    }

    // 5. Built-in tag hover (only if hovering on tag identifier)
    if analysis
        .elements
        .iter()
        .any(|e| tok.start == e.tag_start && tok.end == e.tag_end)
        && let Some(ts) = find_tag(text)
    {
        let cat = match ts.category {
            TagCategory::Core => "iney-core",
            TagCategory::Ui => "iney-ui",
        };
        let md = format!(
            "```iney\n{}\n```\n*({cat})* — {}\n\n```iney\n{}\n```",
            ts.signature, ts.summary, ts.example
        );
        return make_hover(&md, Some(tok_range));
    }

    // 6. Custom component hover (workspace or local)
    if let Some(sym) = workspace.components.get(text) {
        let mut md = format!("```iney\n{}\n```", sym.signature());
        if !sym.doc.is_empty() {
            let _ = write!(md, "\n\n{}", sym.doc);
        }
        if let Some(fname) = sym.file.file_name().and_then(|s| s.to_str()) {
            let _ = write!(md, "\n\n*Defined in `{fname}:{}`*", sym.line + 1);
        }
        return make_hover(&md, Some(tok_range));
    }
    if let Some(c) = analysis.components.iter().find(|c| c.name == text) {
        let params: Vec<String> = c
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, p.ty))
            .collect();
        let md = format!(
            "```iney\n{}component {}({})\n```",
            if c.vis.is_empty() {
                String::new()
            } else {
                format!("{} ", c.vis)
            },
            c.name,
            params.join(", ")
        );
        return make_hover(&md, Some(tok_range));
    }

    // 7. Local binding hover
    if let Some(b) = analysis
        .bindings_at_line(pos.line)
        .into_iter()
        .rev()
        .find(|b| b.name == text)
    {
        let sugar_note = match b.kind {
            LocalBindingKind::State | LocalBindingKind::Signal | LocalBindingKind::ParamSignal => {
                "\n\nReactive sugar: bare reads track in `@...`, bare writes (`x = v`) call `.set(v)` in events."
            }
            LocalBindingKind::Computed => {
                "\n\nZero-cost derived closure: bare reads invoke `name()` in reactive expressions and `untrack(&name)` in events."
            }
            LocalBindingKind::Memo | LocalBindingKind::ParamReadSignal => {
                "\n\nRead-only reactive value: bare reads call `.get()` in `@...` and `.get_untracked()` in events."
            }
            _ => "",
        };
        let ty_str =
            b.ty.as_deref()
                .map_or_else(String::new, |t| format!(": {t}"));
        let md = format!(
            "```rust\n{}{ty_str}\n```\n*{}* (declared on line {}){sugar_note}",
            b.name,
            b.kind.label(),
            b.decl_line + 1
        );
        return make_hover(&md, Some(tok_range));
    }

    // 8. `Icon` variant hover (`Icon::Search`)
    if let Some(ic) = find_icon(text) {
        let md = format!("```rust\niney_ui::Icon::{}\n```\n{}", ic.name, ic.summary);
        return make_hover(&md, Some(tok_range));
    }

    // 9. Keyword / built-in tag fallback hover
    if let Some(kw) = find_keyword(text) {
        let md = format!("```iney\n{}\n```\n{}", kw.name, kw.summary);
        return make_hover(&md, Some(tok_range));
    }
    if let Some(ts) = find_tag(text) {
        let md = format!("```iney\n{}\n```\n{}", ts.signature, ts.summary);
        return make_hover(&md, Some(tok_range));
    }
    if let Some(fl) = find_flag(text) {
        let md = format!(
            "```iney\n{} (bare flag)\n```\n{}\n\nExpands to `{}`.",
            fl.name, fl.summary, fl.expansion
        );
        return make_hover(&md, Some(tok_range));
    }
    if text == "transparent" {
        return make_hover(
            "```rust\niney_math::Color::TRANSPARENT\n```\nFully transparent color keyword in reactive `.iney` color expressions.",
            Some(tok_range),
        );
    }

    JsonValue::Null
}

fn make_hover(markdown: &str, range: Option<Range>) -> JsonValue {
    let mut entries = vec![(
        "contents",
        JsonValue::object([
            ("kind", JsonValue::str("markdown")),
            ("value", JsonValue::str(markdown)),
        ]),
    )];
    if let Some(r) = range {
        entries.push(("range", r.to_json()));
    }
    JsonValue::object(entries)
}

// =========================================================================
// Signature Help (`textDocument/signatureHelp`)
// =========================================================================

pub fn signature_help(
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    pos: Position,
) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);
    let Some(elem) = analysis.enclosing_element_call(offset) else {
        return JsonValue::Null;
    };
    let (arg_idx, named_prop) = active_call_arg_index(src, elem, offset);

    // 1. Custom component signature help (exact parameters!)
    let custom_params = analysis
        .components
        .iter()
        .find(|c| c.name == elem.tag)
        .map(|c| (c.name.as_str(), c.params.as_slice(), ""))
        .or_else(|| {
            workspace
                .components
                .get(&elem.tag)
                .map(|c| (c.name.as_str(), c.params.as_slice(), c.doc.as_str()))
        });

    if let Some((name, params, doc)) = custom_params {
        let param_labels: Vec<String> = params
            .iter()
            .map(|p| {
                let opt = if p.has_default { "?" } else { "" };
                format!("{}{opt}: {}", p.name, p.ty)
            })
            .collect();
        let label = format!("{name}({})", param_labels.join(", "));
        let active_param = named_prop
            .as_deref()
            .and_then(|np| params.iter().position(|p| p.name == np))
            .unwrap_or_else(|| arg_idx.min(params.len().saturating_sub(1)));

        let params_json: Vec<JsonValue> = param_labels
            .iter()
            .zip(params.iter())
            .map(|(lbl, p)| {
                JsonValue::object([
                    ("label", JsonValue::str(lbl)),
                    (
                        "documentation",
                        JsonValue::str(format!("Parameter `{}` of type `{}`.", p.name, p.ty)),
                    ),
                ])
            })
            .collect();

        return JsonValue::object([
            (
                "signatures",
                JsonValue::Array(vec![JsonValue::object([
                    ("label", JsonValue::str(label)),
                    (
                        "documentation",
                        JsonValue::object([
                            ("kind", JsonValue::str("markdown")),
                            ("value", JsonValue::str(doc)),
                        ]),
                    ),
                    ("parameters", JsonValue::Array(params_json)),
                ])]),
            ),
            ("activeSignature", JsonValue::u32(0)),
            ("activeParameter", JsonValue::u32(active_param as u32)),
        ]);
    }

    // 2. Built-in tag signature help
    if let Some(ts) = find_tag(&elem.tag) {
        let mut param_items: Vec<(String, String)> = Vec::new();
        for p in ts.pos_params {
            param_items.push((p.label.to_owned(), p.doc.to_owned()));
        }
        for p in ts.specific_props {
            param_items.push((
                format!("{}: {}", p.name, p.value_type),
                p.summary.to_owned(),
            ));
        }
        let active_param = named_prop
            .as_deref()
            .and_then(|np| {
                param_items
                    .iter()
                    .position(|(lbl, _)| lbl.starts_with(&format!("{np}:")))
            })
            .unwrap_or_else(|| arg_idx.min(param_items.len().saturating_sub(1)));

        let label = if param_items.is_empty() {
            ts.signature.to_owned()
        } else {
            let joined: Vec<&str> = param_items.iter().map(|(l, _)| l.as_str()).collect();
            format!("{}({})", ts.name, joined.join(", "))
        };
        let params_json: Vec<JsonValue> = param_items
            .iter()
            .map(|(l, d)| {
                JsonValue::object([
                    ("label", JsonValue::str(l)),
                    ("documentation", JsonValue::str(d)),
                ])
            })
            .collect();

        return JsonValue::object([
            (
                "signatures",
                JsonValue::Array(vec![JsonValue::object([
                    ("label", JsonValue::str(label)),
                    (
                        "documentation",
                        JsonValue::object([
                            ("kind", JsonValue::str("markdown")),
                            ("value", JsonValue::str(ts.summary)),
                        ]),
                    ),
                    ("parameters", JsonValue::Array(params_json)),
                ])]),
            ),
            ("activeSignature", JsonValue::u32(0)),
            ("activeParameter", JsonValue::u32(active_param as u32)),
        ]);
    }

    JsonValue::Null
}

// =========================================================================
// Inlay Hints (`textDocument/inlayHint`)
// =========================================================================

pub fn inlay_hints(
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    range: Option<Range>,
) -> JsonValue {
    let mut hints = Vec::new();

    // 1. Live translation previews after `@t("key")` / `t("key")`
    for iref in &analysis.i18n_refs {
        if let Some(r) = range
            && (iref.line < r.start.line || iref.line > r.end.line)
        {
            continue;
        }
        if let Some(preview) = workspace.locales.primary_preview(&iref.key) {
            let clipped = truncate_chars(preview, 28);
            let pos = analysis.lines.offset_to_position(src, iref.call_end);
            hints.push(JsonValue::object([
                ("position", pos.to_json()),
                ("label", JsonValue::str(format!(" «{clipped}»"))),
                ("kind", JsonValue::u32(2)),
                ("paddingLeft", JsonValue::Bool(false)),
                ("paddingRight", JsonValue::Bool(false)),
            ]));
        }
    }

    // 2. Reactive binding kind hints (`state x` -> `: Signal`, `computed y` -> `: Computed`)
    for b in &analysis.bindings {
        if b.ty.is_some() {
            continue;
        }
        if let Some(r) = range
            && (b.decl_line < r.start.line || b.decl_line > r.end.line)
        {
            continue;
        }
        if let Some(lbl) = b.kind.inlay_label() {
            let pos = analysis.lines.offset_to_position(src, b.name_end);
            hints.push(JsonValue::object([
                ("position", pos.to_json()),
                ("label", JsonValue::str(lbl)),
                ("kind", JsonValue::u32(1)),
                ("paddingLeft", JsonValue::Bool(false)),
                ("paddingRight", JsonValue::Bool(true)),
            ]));
        }
    }

    JsonValue::Array(hints)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_owned()
    } else {
        let prefix: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

// =========================================================================
// Go-to-Definition (`textDocument/definition`)
// =========================================================================

pub fn definition(
    uri: &str,
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    pos: Position,
) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);

    // 1. Inside `@t("key")` / `t("key")` -> jump to `locales/*.json`!
    if let Some(iref) = analysis
        .i18n_refs
        .iter()
        .find(|r| offset >= r.quote_start && offset <= r.key_end + 1)
        && let Some(loc) = workspace.locales.locations.get(&iref.key)
    {
        return JsonValue::object([
            ("uri", JsonValue::str(path_to_uri(&loc.file))),
            (
                "range",
                Range::new(
                    Position::new(loc.line, loc.col_start),
                    Position::new(loc.line, loc.col_end),
                )
                .to_json(),
            ),
        ]);
    }

    let Some(tok) = token_at_offset(&analysis.tokens, offset) else {
        return JsonValue::Null;
    };
    let word = tok.slice(src);

    // 2. Local component definition in same file
    if let Some(c) = analysis.components.iter().find(|c| c.name == word) {
        return JsonValue::object([
            ("uri", JsonValue::str(uri)),
            (
                "range",
                analysis
                    .lines
                    .span_to_range(src, c.name_start, c.name_end)
                    .to_json(),
            ),
        ]);
    }

    // 3. Workspace component definition (`.iney` or Rust `#[component]`)
    if let Some(sym) = workspace.components.get(word) {
        return JsonValue::object([
            ("uri", JsonValue::str(path_to_uri(&sym.file))),
            (
                "range",
                Range::new(
                    Position::new(sym.line, sym.col_start),
                    Position::new(sym.line, sym.col_end),
                )
                .to_json(),
            ),
        ]);
    }

    // 4. Local binding (`state`, `signal`, `computed`, `memo`, `let`, component param, loop var)
    if let Some(b) = analysis
        .bindings_at_line(pos.line)
        .into_iter()
        .rev()
        .find(|b| b.name == word)
    {
        return JsonValue::object([
            ("uri", JsonValue::str(uri)),
            (
                "range",
                analysis
                    .lines
                    .span_to_range(src, b.name_start, b.name_end)
                    .to_json(),
            ),
        ]);
    }

    JsonValue::Null
}

// =========================================================================
// References (`textDocument/references`)
// =========================================================================

pub fn references<S: std::hash::BuildHasher>(
    uri: &str,
    src: &str,
    analysis: &DocumentAnalysis,
    workspace: &WorkspaceIndex,
    open_buffers: &HashMap<PathBuf, String, S>,
    pos: Position,
) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);
    let Some(tok) = token_at_offset(&analysis.tokens, offset) else {
        return JsonValue::Array(Vec::new());
    };
    let word = tok.slice(src);
    if !is_valid_ident(word) {
        return JsonValue::Array(Vec::new());
    }

    let mut locs = Vec::new();

    // If it's a custom component, search across all workspace `.iney` files!
    if workspace.components.contains_key(word) || analysis.components.iter().any(|c| c.name == word)
    {
        let mut files = collect_iney_files(&workspace.crate_root);
        for path in open_buffers.keys() {
            if path.extension().is_some_and(|e| e == "iney") && !files.contains(path) {
                files.push(path.clone());
            }
        }
        for path in files {
            let content_owned;
            let content = if let Some(buf) = open_buffers.get(&path) {
                buf.as_str()
            } else if let Ok(disk) = std::fs::read_to_string(&path) {
                content_owned = disk;
                content_owned.as_str()
            } else {
                continue;
            };
            let line_idx = crate::protocol::LineIndex::new(content);
            let file_uri = path_to_uri(&path);
            for t in crate::lexer::lex(content) {
                if t.kind == TokenKind::Ident && t.slice(content) == word {
                    locs.push(JsonValue::object([
                        ("uri", JsonValue::str(&file_uri)),
                        (
                            "range",
                            line_idx.span_to_range(content, t.start, t.end).to_json(),
                        ),
                    ]));
                }
            }
        }
        return JsonValue::Array(locs);
    }

    // Otherwise search local binding occurrences within its scope in the current document.
    if let Some(binding) = analysis
        .bindings_at_line(pos.line)
        .into_iter()
        .rev()
        .find(|b| b.name == word)
    {
        for t in &analysis.tokens {
            if t.kind == TokenKind::Ident
                && t.slice(src) == word
                && t.line >= binding.scope_start_line
                && t.line <= binding.scope_end_line
            {
                locs.push(JsonValue::object([
                    ("uri", JsonValue::str(uri)),
                    (
                        "range",
                        analysis.lines.span_to_range(src, t.start, t.end).to_json(),
                    ),
                ]));
            }
        }
    }

    JsonValue::Array(locs)
}

// =========================================================================
// Rename (`textDocument/prepareRename` & `textDocument/rename`)
// =========================================================================

pub fn prepare_rename(src: &str, analysis: &DocumentAnalysis, pos: Position) -> JsonValue {
    let offset = analysis.lines.position_to_offset(src, pos);
    let Some(tok) = token_at_offset(&analysis.tokens, offset) else {
        return JsonValue::Null;
    };
    let word = tok.slice(src);
    let is_local = analysis
        .bindings_at_line(pos.line)
        .iter()
        .any(|b| b.name == word);
    if !is_local {
        return JsonValue::Null;
    }
    JsonValue::object([
        (
            "range",
            analysis
                .lines
                .span_to_range(src, tok.start, tok.end)
                .to_json(),
        ),
        ("placeholder", JsonValue::str(word)),
    ])
}

pub fn rename(
    uri: &str,
    src: &str,
    analysis: &DocumentAnalysis,
    pos: Position,
    new_name: &str,
) -> JsonValue {
    if !is_valid_ident(new_name) {
        return JsonValue::Null;
    }
    let offset = analysis.lines.position_to_offset(src, pos);
    let Some(tok) = token_at_offset(&analysis.tokens, offset) else {
        return JsonValue::Null;
    };
    let word = tok.slice(src);
    let Some(binding) = analysis
        .bindings_at_line(pos.line)
        .into_iter()
        .rev()
        .find(|b| b.name == word)
    else {
        return JsonValue::Null;
    };

    let mut edits = Vec::new();
    for (idx, t) in analysis.tokens.iter().enumerate() {
        if t.kind == TokenKind::Ident
            && t.slice(src) == word
            && t.line >= binding.scope_start_line
            && t.line <= binding.scope_end_line
        {
            // Skip struct field access `.word` and named element prop `word = ...` (unless it's the declaration itself!).
            let prev_is_dot = idx > 0 && analysis.tokens[idx - 1].kind == TokenKind::Dot;
            let is_prop_key = analysis.elements.iter().any(|e| {
                e.args.iter().any(|a| {
                    matches!(a, CallArgKind::NamedProp { name_start, .. } if *name_start == t.start)
                })
            });
            if prev_is_dot || is_prop_key {
                continue;
            }
            edits.push(JsonValue::object([
                (
                    "range",
                    analysis.lines.span_to_range(src, t.start, t.end).to_json(),
                ),
                ("newText", JsonValue::str(new_name)),
            ]));
        }
    }

    let mut changes = BTreeMap::new();
    changes.insert(uri.to_owned(), JsonValue::Array(edits));
    JsonValue::object([("changes", JsonValue::Object(changes))])
}

// =========================================================================
// Document Symbols & Workspace Symbols
// =========================================================================

pub fn document_symbols(src: &str, analysis: &DocumentAnalysis) -> JsonValue {
    let mut symbols = Vec::new();

    if analysis.components.is_empty() {
        for b in &analysis.bindings {
            let sel = analysis.lines.span_to_range(src, b.name_start, b.name_end);
            symbols.push(JsonValue::object([
                ("name", JsonValue::str(&b.name)),
                (
                    "detail",
                    JsonValue::str(b.ty.as_deref().unwrap_or(b.kind.label())),
                ),
                ("kind", JsonValue::u32(13)),
                ("range", sel.to_json()),
                ("selectionRange", sel.to_json()),
            ]));
        }
        for elem in analysis.elements.iter().filter(|e| e.indent == 0) {
            let sel = analysis
                .lines
                .span_to_range(src, elem.tag_start, elem.tag_end);
            let full = Range::new(
                Position::new(elem.line, 0),
                Position::new(
                    elem.end_line,
                    analysis.lines.line_text(src, elem.end_line).len() as u32,
                ),
            );
            symbols.push(JsonValue::object([
                ("name", JsonValue::str(&elem.tag)),
                ("kind", JsonValue::u32(19)), // Object
                ("range", full.to_json()),
                ("selectionRange", sel.to_json()),
            ]));
        }
    } else {
        for comp in &analysis.components {
            let mut children = Vec::new();
            for b in &analysis.bindings {
                if b.decl_line >= comp.start_line && b.decl_line <= comp.end_line {
                    let kind = match b.kind {
                        LocalBindingKind::Computed | LocalBindingKind::Memo => 12, // Function
                        _ => 13,                                                   // Variable
                    };
                    let sel = analysis.lines.span_to_range(src, b.name_start, b.name_end);
                    children.push(JsonValue::object([
                        ("name", JsonValue::str(&b.name)),
                        (
                            "detail",
                            JsonValue::str(b.ty.as_deref().unwrap_or(b.kind.label())),
                        ),
                        ("kind", JsonValue::u32(kind)),
                        ("range", sel.to_json()),
                        ("selectionRange", sel.to_json()),
                    ]));
                }
            }
            let sel = analysis
                .lines
                .span_to_range(src, comp.name_start, comp.name_end);
            let full = Range::new(
                Position::new(comp.start_line, 0),
                Position::new(
                    comp.end_line,
                    analysis.lines.line_text(src, comp.end_line).len() as u32,
                ),
            );
            let detail = comp
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, p.ty))
                .collect::<Vec<_>>()
                .join(", ");
            symbols.push(JsonValue::object([
                ("name", JsonValue::str(&comp.name)),
                ("detail", JsonValue::str(format!("({detail})"))),
                ("kind", JsonValue::u32(5)), // Class
                ("range", full.to_json()),
                ("selectionRange", sel.to_json()),
                ("children", JsonValue::Array(children)),
            ]));
        }
    }

    JsonValue::Array(symbols)
}

pub fn workspace_symbols(workspace: &WorkspaceIndex, query: &str) -> JsonValue {
    let q = query.to_ascii_lowercase();
    let mut out = Vec::new();
    for sym in workspace.components.values() {
        if !q.is_empty() && !sym.name.to_ascii_lowercase().contains(&q) {
            continue;
        }
        out.push(JsonValue::object([
            ("name", JsonValue::str(&sym.name)),
            ("kind", JsonValue::u32(5)), // Class
            (
                "location",
                JsonValue::object([
                    ("uri", JsonValue::str(path_to_uri(&sym.file))),
                    (
                        "range",
                        Range::new(
                            Position::new(sym.line, sym.col_start),
                            Position::new(sym.line, sym.col_end),
                        )
                        .to_json(),
                    ),
                ]),
            ),
        ]));
    }
    JsonValue::Array(out)
}

// =========================================================================
// Document Colors & Color Presentations
// =========================================================================

pub fn document_colors(src: &str, analysis: &DocumentAnalysis) -> JsonValue {
    let items: Vec<JsonValue> = analysis
        .colors
        .iter()
        .map(|c| {
            JsonValue::object([
                (
                    "range",
                    analysis.lines.span_to_range(src, c.start, c.end).to_json(),
                ),
                (
                    "color",
                    JsonValue::object([
                        ("red", JsonValue::Float(c.rgba.0)),
                        ("green", JsonValue::Float(c.rgba.1)),
                        ("blue", JsonValue::Float(c.rgba.2)),
                        ("alpha", JsonValue::Float(c.rgba.3)),
                    ]),
                ),
            ])
        })
        .collect();
    JsonValue::Array(items)
}

pub fn color_presentations(r: f64, g: f64, b: f64, a: f64, range: Range) -> JsonValue {
    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let ai = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    let hex = if ai == 255 {
        format!("#{ri:02x}{gi:02x}{bi:02x}")
    } else {
        format!("#{ri:02x}{gi:02x}{bi:02x}{ai:02x}")
    };
    JsonValue::Array(vec![JsonValue::object([
        ("label", JsonValue::str(&hex)),
        (
            "textEdit",
            JsonValue::object([
                ("range", range.to_json()),
                ("newText", JsonValue::str(&hex)),
            ]),
        ),
    ])])
}

// =========================================================================
// Folding Ranges & Code Actions
// =========================================================================

pub fn folding_ranges(analysis: &DocumentAnalysis) -> JsonValue {
    let items: Vec<JsonValue> = analysis
        .folding_ranges
        .iter()
        .map(|&(start, end)| {
            JsonValue::object([
                ("startLine", JsonValue::u32(start)),
                ("endLine", JsonValue::u32(end)),
            ])
        })
        .collect();
    JsonValue::Array(items)
}

pub fn code_actions(
    uri: &str,
    src: &str,
    analysis: &DocumentAnalysis,
    req_range: Range,
) -> JsonValue {
    let mut actions = Vec::new();
    for d in &analysis.diagnostics {
        let Some(qf) = &d.quick_fix else {
            continue;
        };
        let dr = analysis.diag_range(src, d);
        if dr.end < req_range.start || dr.start > req_range.end {
            continue;
        }
        let mut changes = BTreeMap::new();
        changes.insert(
            uri.to_owned(),
            JsonValue::Array(vec![JsonValue::object([
                ("range", dr.to_json()),
                ("newText", JsonValue::str(&qf.replacement)),
            ])]),
        );
        actions.push(JsonValue::object([
            ("title", JsonValue::str(&qf.title)),
            ("kind", JsonValue::str("quickfix")),
            ("isPreferred", JsonValue::Bool(true)),
            (
                "edit",
                JsonValue::object([("changes", JsonValue::Object(changes))]),
            ),
        ]));
    }
    JsonValue::Array(actions)
}

fn token_at_offset(tokens: &[crate::lexer::Token], offset: usize) -> Option<crate::lexer::Token> {
    // Prefer exact token containing `offset`, or token ending right at `offset`.
    for tok in tokens {
        if tok.kind == TokenKind::Newline {
            continue;
        }
        if offset >= tok.start && offset < tok.end {
            return Some(*tok);
        }
    }
    for tok in tokens {
        if tok.kind == TokenKind::Newline {
            continue;
        }
        if offset == tok.end && tok.start < tok.end {
            return Some(*tok);
        }
    }
    None
}
