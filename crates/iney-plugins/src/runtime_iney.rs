//! Runtime `.iney` template parser & native `View` compiler for user plugins.
//!
//! Parses a plugin's `.iney` file **once** on load into a compact [`RuntimeTemplate`] AST, then
//! mounts real `iney-core` / `iney-ui` scene nodes wired directly to fine-grained
//! [`PluginStateStore`] `Signal<PluginValue>` handles and [`Theme`] tokens — achieving near-native
//! retained-mode performance with zero per-frame template parsing or virtual DOM diffing.

use std::collections::BTreeMap;
use std::rc::Rc;

use iney_core::{
    Align, Justify, Role, View, col, dynamic_view, row, scroll_y, text, text_reactive,
};
use iney_math::Color;
use iney_platform::CursorShape;
use iney_text::TextWrap;
use iney_ui::{
    ButtonSize, ButtonVariant, Icon, Theme, ThemeTokens, WidgetSlotProps, badge, button, divider,
    icon_by_name,
};

use crate::manifest::parse_color;
use crate::value::{PluginStateStore, PluginValue};

/// Callback invoked when a runtime `.iney` element triggers `@click = "action"` or `"action(arg)"`.
pub type ActionDispatcher = Rc<dyn Fn(&str, &str)>;

/// Parsed runtime `.iney` document ready to be instantiated into native `iney-core` `View` trees.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeTemplate {
    pub roots: Vec<RtNode>,
}

/// One node in a parsed runtime `.iney` template.
#[derive(Debug, Clone, PartialEq)]
pub enum RtNode {
    Element {
        tag: String,
        positional: Vec<String>,
        props: BTreeMap<String, String>,
        flags: Vec<String>,
        click_action: Option<String>,
        children: Vec<Self>,
    },
    If {
        condition: String,
        children: Vec<Self>,
    },
    For {
        var: String,
        list_expr: String,
        children: Vec<Self>,
        empty: Vec<Self>,
    },
}

impl RuntimeTemplate {
    /// Parses an indentation-based runtime `.iney` template string.
    pub fn parse(src: &str) -> Result<Self, String> {
        let mut lines: Vec<(usize, String)> = Vec::new();
        for raw in src.lines() {
            let stripped = strip_line_comment(raw);
            let trimmed = stripped.trim();
            if trimmed.is_empty() {
                continue;
            }
            let indent = raw.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            lines.push((indent, trimmed.to_owned()));
        }
        let mut cursor = 0_usize;
        let roots = parse_block(&lines, &mut cursor, 0)?;
        Ok(Self { roots })
    }

    /// Instantiates this template as a native `View` bound to `theme`, `state`, and `on_action`.
    #[must_use]
    pub fn mount(
        &self,
        theme: Theme,
        state: &PluginStateStore,
        on_action: &ActionDispatcher,
        props: &BTreeMap<String, PluginValue>,
    ) -> View {
        let locals = props.clone();
        if self.roots.len() == 1 {
            mount_node(&self.roots[0], theme, state, on_action, &locals)
        } else {
            let mut root = col().w_full().gap(6.0);
            for n in &self.roots {
                root = root.child(mount_node(n, theme, state, on_action, &locals));
            }
            root
        }
    }

    /// Compiles this template into a [`WidgetSlotProps`] override builder suitable for
    /// registering in `iney_ui::WidgetRegistry`.
    #[must_use]
    pub fn mount_widget_override(
        &self,
        theme: Theme,
        state: &PluginStateStore,
        on_action: &ActionDispatcher,
        slot_props: WidgetSlotProps,
    ) -> View {
        let mut props_map = BTreeMap::new();
        match slot_props {
            WidgetSlotProps::Button {
                label,
                variant,
                size,
            } => {
                props_map.insert(String::from("label"), PluginValue::Str(label));
                props_map.insert(
                    String::from("variant"),
                    PluginValue::Str(format!("{variant:?}").to_ascii_lowercase()),
                );
                props_map.insert(
                    String::from("size"),
                    PluginValue::Str(format!("{size:?}").to_ascii_lowercase()),
                );
            }
            WidgetSlotProps::Badge { label, .. } => {
                props_map.insert(String::from("label"), PluginValue::Str(label));
            }
            WidgetSlotProps::Switch { label, checked } => {
                props_map.insert(String::from("label"), PluginValue::Str(label));
                props_map.insert(
                    String::from("checked"),
                    PluginValue::Bool(checked.get_untracked()),
                );
            }
            WidgetSlotProps::Custom { name, props } => {
                props_map.insert(String::from("name"), PluginValue::Str(name));
                for (k, v) in props {
                    props_map.insert(k, PluginValue::Str(v));
                }
            }
        }
        self.mount(theme, state, on_action, &props_map)
    }
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
        } else if bytes[i] == b'"' {
            in_str = true;
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn parse_block(
    lines: &[(usize, String)],
    cursor: &mut usize,
    min_indent: usize,
) -> Result<Vec<RtNode>, String> {
    let mut out = Vec::new();
    while *cursor < lines.len() {
        let (indent, ref text_line) = lines[*cursor];
        if indent < min_indent {
            break;
        }
        if text_line == "empty" {
            break;
        }
        *cursor += 1;

        if let Some(cond) = text_line.strip_prefix("@if ") {
            let children = if *cursor < lines.len() && lines[*cursor].0 > indent {
                let child_indent = lines[*cursor].0;
                parse_block(lines, cursor, child_indent)?
            } else {
                Vec::new()
            };
            out.push(RtNode::If {
                condition: cond.trim().to_owned(),
                children,
            });
            continue;
        }

        if let Some(rest) = text_line.strip_prefix("@for ") {
            let Some((var, expr)) = rest.split_once(" in ") else {
                return Err(format!("invalid `@for` syntax: `{text_line}`"));
            };
            let children = if *cursor < lines.len() && lines[*cursor].0 > indent {
                let child_indent = lines[*cursor].0;
                parse_block(lines, cursor, child_indent)?
            } else {
                Vec::new()
            };
            let empty = if *cursor < lines.len()
                && lines[*cursor].0 == indent
                && lines[*cursor].1 == "empty"
            {
                *cursor += 1;
                if *cursor < lines.len() && lines[*cursor].0 > indent {
                    let empty_indent = lines[*cursor].0;
                    parse_block(lines, cursor, empty_indent)?
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            out.push(RtNode::For {
                var: var.trim().to_owned(),
                list_expr: expr.trim().to_owned(),
                children,
                empty,
            });
            continue;
        }

        let (tag, positional, props, flags, click_action) = parse_element_header(text_line)?;
        let children = if *cursor < lines.len() && lines[*cursor].0 > indent {
            let child_indent = lines[*cursor].0;
            parse_block(lines, cursor, child_indent)?
        } else {
            Vec::new()
        };
        out.push(RtNode::Element {
            tag,
            positional,
            props,
            flags,
            click_action,
            children,
        });
    }
    Ok(out)
}

#[allow(clippy::type_complexity)]
fn parse_element_header(
    line: &str,
) -> Result<
    (
        String,
        Vec<String>,
        BTreeMap<String, String>,
        Vec<String>,
        Option<String>,
    ),
    String,
> {
    let Some(open_paren) = line.find('(') else {
        return Ok((
            line.trim().to_owned(),
            Vec::new(),
            BTreeMap::new(),
            Vec::new(),
            None,
        ));
    };
    let close_paren = line
        .rfind(')')
        .ok_or_else(|| format!("unclosed `(` in runtime .iney line `{line}`"))?;
    let tag = line[..open_paren].trim().to_owned();
    let args_str = line[open_paren + 1..close_paren].trim();
    let mut positional = Vec::new();
    let mut props = BTreeMap::new();
    let mut flags = Vec::new();
    let mut click_action = None;

    if !args_str.is_empty() {
        for raw_arg in split_args(args_str) {
            let arg = raw_arg.trim();
            if arg.is_empty() {
                continue;
            }
            if let Some(eq_idx) = find_top_eq(arg) {
                let key = arg[..eq_idx].trim();
                let val = arg[eq_idx + 1..].trim();
                if key == "@click" {
                    click_action = Some(unquote(val));
                } else {
                    props.insert(key.to_owned(), val.to_owned());
                }
            } else if arg.starts_with('"')
                || arg.starts_with('@')
                || arg.starts_with('$')
                || arg.contains('.')
            {
                positional.push(arg.to_owned());
            } else if is_known_flag(arg) {
                flags.push(arg.to_owned());
            } else {
                positional.push(arg.to_owned());
            }
        }
    }
    Ok((tag, positional, props, flags, click_action))
}

fn is_known_flag(s: &str) -> bool {
    matches!(
        s,
        "full"
            | "w_full"
            | "h_full"
            | "grow"
            | "clip"
            | "wrap"
            | "mono"
            | "muted"
            | "semibold"
            | "bold"
            | "trim"
            | "ellipsis"
            | "nowrap"
            | "accent"
            | "vertical"
            | "horizontal"
    )
}

fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    let mut in_str = false;
    let mut paren = 0_i32;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'(' | b'[' => paren += 1,
                b')' | b']' => paren -= 1,
                b',' if paren == 0 => {
                    out.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn find_top_eq(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut paren = 0_i32;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'(' => paren += 1,
                b')' => paren -= 1,
                b'=' if paren == 0 => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\n", "\n")
            .replace("\\\\", "\\")
    } else {
        s.to_owned()
    }
}

fn eval_expr(
    expr: &str,
    state: &PluginStateStore,
    locals: &BTreeMap<String, PluginValue>,
) -> PluginValue {
    let e = expr.trim().strip_prefix('@').unwrap_or(expr.trim()).trim();
    if e.len() >= 2 && e.starts_with('"') && e.ends_with('"') {
        return PluginValue::Str(unquote(e));
    }
    if let Some(neg) = e.strip_prefix('!') {
        return PluginValue::Bool(!eval_expr(neg, state, locals).is_truthy());
    }
    if let Some(key) = e.strip_prefix("state.") {
        return resolve_dotted(&state.get(key.split('.').next().unwrap_or(key)), key);
    }
    if let Some(key) = e.strip_prefix("props.") {
        return locals.get(key).cloned().unwrap_or(PluginValue::Null);
    }
    let mut parts = e.split('.');
    if let Some(root_var) = parts.next()
        && let Some(val) = locals.get(root_var)
    {
        let mut cur = val;
        for seg in parts {
            if let Some(next) = cur.get_field(seg) {
                cur = next;
            } else {
                return PluginValue::Null;
            }
        }
        return cur.clone();
    }
    if e == "true" {
        return PluginValue::Bool(true);
    }
    if e == "false" {
        return PluginValue::Bool(false);
    }
    PluginValue::Str(e.to_owned())
}

fn resolve_dotted(root: &PluginValue, full_path: &str) -> PluginValue {
    let mut parts = full_path.split('.');
    let _ = parts.next(); // root key already fetched
    let mut cur = root;
    for seg in parts {
        if let Some(next) = cur.get_field(seg) {
            cur = next;
        } else {
            return PluginValue::Null;
        }
    }
    cur.clone()
}

fn resolve_theme_color(expr: &str, t: &ThemeTokens) -> Color {
    let s = expr.trim().strip_prefix('@').unwrap_or(expr.trim());
    match s {
        "$bg" => t.bg,
        "$surface" => t.surface,
        "$surface_elevated" => t.surface_elevated,
        "$surface_hover" => t.surface_hover,
        "$surface_active" => t.surface_active,
        "$border" => t.border,
        "$border_subtle" => t.border_subtle,
        "$text" => t.text,
        "$text_muted" => t.text_muted,
        "$accent" => t.accent,
        "$accent_hover" => t.accent_hover,
        "$accent_fg" => t.accent_fg,
        "$focus_ring" => t.focus_ring,
        "$danger" => t.danger,
        "$danger_fg" => t.danger_fg,
        "$success" => t.success,
        "$success_fg" => t.success_fg,
        "$warning" => t.warning,
        "transparent" => Color::TRANSPARENT,
        other => parse_color(other).unwrap_or(t.text),
    }
}

fn parse_px(raw: &str) -> Option<f32> {
    raw.trim()
        .strip_suffix("px")
        .unwrap_or(raw.trim())
        .parse::<f32>()
        .ok()
}

fn parse_action_call(
    raw: &str,
    state: &PluginStateStore,
    locals: &BTreeMap<String, PluginValue>,
) -> (String, String) {
    let s = raw.trim();
    if let Some(lp) = s.find('(')
        && let Some(rp) = s.rfind(')')
    {
        let name = s[..lp].trim().to_owned();
        let arg_expr = s[lp + 1..rp].trim();
        let arg_val = eval_expr(arg_expr, state, locals).to_display_string();
        return (name, arg_val);
    }
    (s.to_owned(), String::new())
}

fn mount_node(
    node: &RtNode,
    theme: Theme,
    state: &PluginStateStore,
    on_action: &ActionDispatcher,
    locals: &BTreeMap<String, PluginValue>,
) -> View {
    match node {
        RtNode::If {
            condition,
            children,
        } => {
            let cond = condition.clone();
            let st = state.clone();
            let loc = locals.clone();
            let mut wrapper = col()
                .w_full()
                .gap(4.0)
                .visible_when(move || eval_expr(&cond, &st, &loc).is_truthy());
            for ch in children {
                wrapper = wrapper.child(mount_node(ch, theme, state, on_action, locals));
            }
            wrapper
        }
        RtNode::For {
            var,
            list_expr,
            children,
            empty,
        } => {
            let expr = list_expr.clone();
            let var_name = var.clone();
            let st_deps = state.clone();
            let st_render = state.clone();
            let loc_deps = locals.clone();
            let loc_render = locals.clone();
            let body_nodes = children.clone();
            let empty_nodes = empty.clone();
            let disp = Rc::clone(on_action);
            dynamic_view(
                move || eval_expr(&expr, &st_deps, &loc_deps),
                move |list_val| {
                    let items = list_val.as_list().unwrap_or(&[]);
                    if items.is_empty() {
                        let mut c = col().w_full().gap(4.0);
                        for en in &empty_nodes {
                            c = c.child(mount_node(en, theme, &st_render, &disp, &loc_render));
                        }
                        return c;
                    }
                    let mut c = col().w_full().gap(4.0);
                    for item in items {
                        let mut item_locals = loc_render.clone();
                        item_locals.insert(var_name.clone(), item.clone());
                        for bn in &body_nodes {
                            c = c.child(mount_node(bn, theme, &st_render, &disp, &item_locals));
                        }
                    }
                    c
                },
            )
            .w_full()
        }
        RtNode::Element {
            tag,
            positional,
            props,
            flags,
            click_action,
            children,
        } => {
            let mut v = match tag.as_str() {
                "row" | "pressable" => row(),
                "scroll_y" => scroll_y(),
                "divider" | "hairline" => {
                    if flags.iter().any(|f| f == "vertical") {
                        row()
                            .w(1.0)
                            .h_full()
                            .bind_bg(move || theme.get().border_subtle)
                    } else {
                        divider(theme, None)
                    }
                }
                "text" => {
                    let expr = positional.first().cloned().unwrap_or_default();
                    let is_reactive =
                        expr.starts_with('@') || expr.contains("state.") || expr.contains("props.");
                    let mut tv = if is_reactive {
                        let st = state.clone();
                        let loc = locals.clone();
                        let expr_c = expr.clone();
                        text_reactive(move || eval_expr(&expr_c, &st, &loc).to_display_string())
                    } else {
                        let resolved = eval_expr(&expr, state, locals).to_display_string();
                        text(resolved)
                    };
                    if let Some(sz) = props
                        .get("size")
                        .or_else(|| props.get("font_size"))
                        .and_then(|s| parse_px(s))
                    {
                        tv = tv.font_size(sz);
                    } else {
                        tv = tv.font_size(12.5);
                    }
                    if flags.iter().any(|f| f == "bold") {
                        tv = tv.font_weight(700);
                    } else if flags.iter().any(|f| f == "semibold") {
                        tv = tv.font_weight(600);
                    } else if let Some(w) = props.get("weight").and_then(|s| s.parse::<u16>().ok())
                    {
                        tv = tv.font_weight(w);
                    }
                    if flags.iter().any(|f| f == "mono") {
                        tv = tv.font_family("monospace");
                    }
                    if flags.iter().any(|f| f == "trim") {
                        tv = tv.trim_text_box();
                    }
                    if flags.iter().any(|f| f == "ellipsis") {
                        tv = tv.text_wrap(TextWrap::Ellipsis);
                    } else if flags.iter().any(|f| f == "nowrap") {
                        tv = tv.text_wrap(TextWrap::NoWrap);
                    }
                    if let Some(col_expr) = props.get("color").cloned() {
                        tv = tv
                            .bind_text_color(move || resolve_theme_color(&col_expr, &theme.get()));
                    } else if flags.iter().any(|f| f == "muted") {
                        tv = tv.bind_text_color(move || theme.get().text_muted);
                    } else {
                        tv = tv.bind_text_color(move || theme.get().text);
                    }
                    tv
                }
                "icon" => {
                    let icon_name = positional
                        .first()
                        .map_or_else(|| String::from("Puzzle"), |s| unquote(s));
                    let sz = props.get("size").and_then(|s| parse_px(s)).unwrap_or(14.0);
                    let col_expr = props.get("color").cloned();
                    let muted = flags.iter().any(|f| f == "muted");
                    icon_by_name(theme, icon_name, Icon::Puzzle, sz, move || {
                        let t = theme.get();
                        if let Some(ref c) = col_expr {
                            resolve_theme_color(c, &t)
                        } else if muted {
                            t.text_muted
                        } else {
                            t.text
                        }
                    })
                }
                "badge" => {
                    let expr = positional.first().cloned().unwrap_or_default();
                    let label = eval_expr(&expr, state, locals).to_display_string();
                    let is_accent = flags.iter().any(|f| f == "accent")
                        || props.get("variant").is_some_and(|v| v == "accent");
                    badge(theme, label, is_accent)
                }
                "button" => {
                    let expr = positional.first().cloned().unwrap_or_default();
                    let label = eval_expr(&expr, state, locals).to_display_string();
                    let variant = match props.get("variant").map(String::as_str) {
                        Some("primary") => ButtonVariant::Primary,
                        Some("ghost") => ButtonVariant::Ghost,
                        Some("danger") => ButtonVariant::Danger,
                        _ => ButtonVariant::Secondary,
                    };
                    let size = match props.get("size").map(String::as_str) {
                        Some("lg") => ButtonSize::Lg,
                        Some("md") => ButtonSize::Md,
                        _ => ButtonSize::Sm,
                    };
                    let act = click_action.clone();
                    let disp = Rc::clone(on_action);
                    let st = state.clone();
                    let loc = locals.clone();
                    button(theme, label, variant, size, move || {
                        if let Some(ref raw) = act {
                            let (a, arg) = parse_action_call(raw, &st, &loc);
                            disp(&a, &arg);
                        }
                    })
                }
                _ => col(),
            };

            // Apply common layout/visual props cleanly for containers and elements.
            v = apply_common_props(v, tag, theme, props, flags);

            // Wire `@click` on non-button elements (e.g. `row`, `pressable`, `col`).
            if tag != "button"
                && let Some(ref raw_act) = *click_action
            {
                let raw_c = raw_act.clone();
                let disp = Rc::clone(on_action);
                let st = state.clone();
                let loc = locals.clone();
                v = v
                    .cursor(CursorShape::Pointer)
                    .role(Role::Button)
                    .bind_focus_ring(move || theme.get().focus_ring)
                    .on_click(move || {
                        let (a, arg) = parse_action_call(&raw_c, &st, &loc);
                        disp(&a, &arg);
                    });
            }

            for ch in children {
                v = v.child(mount_node(ch, theme, state, on_action, locals));
            }
            v
        }
    }
}

fn apply_common_props(
    mut v: View,
    tag: &str,
    theme: Theme,
    props: &BTreeMap<String, String>,
    flags: &[String],
) -> View {
    for flag in flags {
        match flag.as_str() {
            "full" => v = v.w_full().h_full(),
            "w_full" => v = v.w_full(),
            "h_full" => v = v.h_full(),
            "grow" => v = v.flex_grow(1.0).min_w(0.0).min_h(0.0),
            "clip" => v = v.clip(),
            "wrap" => v = v.flex_wrap(),
            _ => {}
        }
    }

    if let Some(w) = props.get("w") {
        if w == "100%" || w == "full" {
            v = v.w_full();
        } else if let Some(px) = parse_px(w) {
            v = v.w(px);
        }
    }
    if let Some(h) = props.get("h") {
        if h == "100%" || h == "full" {
            v = v.h_full();
        } else if let Some(px) = parse_px(h) {
            v = v.h(px);
        }
    }
    if let Some(p) = props.get("p").and_then(|s| parse_px(s)) {
        v = v.p(p);
    }
    if let Some(px) = props.get("px").and_then(|s| parse_px(s)) {
        v = v.px(px);
    }
    if let Some(py) = props.get("py").and_then(|s| parse_px(s)) {
        v = v.py(py);
    }
    if let Some(g) = props.get("gap").and_then(|s| parse_px(s)) {
        v = v.gap(g);
    }
    if let Some(r) = props.get("rounded").and_then(|s| parse_px(s)) {
        v = v.rounded(r);
    }
    if let Some(a) = props.get("align") {
        v = match a.as_str() {
            "center" => v.align(Align::Center),
            "end" => v.align(Align::End),
            "stretch" => v.align(Align::Stretch),
            _ => v.align(Align::Start),
        };
    }
    if let Some(j) = props.get("justify") {
        v = match j.as_str() {
            "center" => v.justify(Justify::Center),
            "end" => v.justify(Justify::End),
            "between" | "space_between" => v.justify(Justify::SpaceBetween),
            _ => v.justify(Justify::Start),
        };
    }
    if tag != "button"
        && let Some(bg_expr) = props.get("bg").cloned()
    {
        v = v.bind_bg(move || resolve_theme_color(&bg_expr, &theme.get()));
    }
    if let Some(hbg_expr) = props.get("hover_bg").cloned() {
        v = v.bind_hover_bg(move || resolve_theme_color(&hbg_expr, &theme.get()));
    }
    if let Some(b_expr) = props.get("border").cloned() {
        v = v.bind_border(1.0, move || resolve_theme_color(&b_expr, &theme.get()));
    }
    if let Some(blur_px) = props.get("backdrop_blur").and_then(|s| parse_px(s)) {
        let tint = props
            .get("backdrop_tint")
            .and_then(|s| parse_color(s))
            .unwrap_or_else(|| Color::from_srgb(0.15, 0.20, 0.32, 0.30));
        v = v.backdrop_blur(blur_px, tint);
    }
    if let Some(al) = props.get("aria_label") {
        v = v.aria_label(unquote(al));
    }
    v
}
