//! Lightweight zero-dependency JSON-RPC 2.0 Language Server (LSP) for `.iney` UI DSL files.
//!
//! Features:
//! - Real-time inline diagnostics (indentation errors, tabs, unclosed quotes, unknown tags/props,
//!   and missing `@t("...")` i18n keys verified against workspace `locales/*.json`);
//! - Context-aware autocomplete (`textDocument/completion`) for tags, properties, and `@t(...)` keys;
//! - Hover documentation (`textDocument/hover`) and live translation previews;
//! - Go-to-definition (`textDocument/definition`) from `PascalCase` custom component tags to
//!   `#[component]` Rust functions in workspace `src/*.rs` files.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use iney_i18n::Catalog;

/// Known built-in `.iney` element tags and concise hover descriptions.
pub const KNOWN_TAGS: &[(&str, &str)] = &[
    ("col", "Vertical flex column container (`iney_core::col`)."),
    ("row", "Horizontal flex row container (`iney_core::row`)."),
    ("stack", "Layered Z-stack container (`iney_core::stack`)."),
    ("grid", "CSS-like 2D grid container (`iney_core::grid`)."),
    ("view", "Generic layout box container (`iney_core::col`)."),
    ("spacer", "Flexible spacer that absorbs remaining space."),
    (
        "scroll_y",
        "Vertically scrollable container (`Overflow::ScrollY`).",
    ),
    (
        "scroll_x",
        "Horizontally scrollable container (`Overflow::ScrollX`).",
    ),
    ("text", "Static or reactive text label (`iney_core::text`)."),
    ("label", "Themed text label (`iney_ui::label`)."),
    (
        "rich_text",
        "Inline formatted text with links & spoilers (`iney_core::rich_text`).",
    ),
    (
        "text_input",
        "Single-line interactive text input with IME & undo/redo.",
    ),
    ("button", "Themed interactive button (`iney_ui::button`)."),
    (
        "icon",
        "Crisp vector icon rendered via `iney_ui::icon_view`.",
    ),
    (
        "icon_button",
        "Compact icon button (`iney_ui::icon_button`).",
    ),
    (
        "tool_button",
        "Compact vector toolbar icon button (`iney_ui::tool_button`).",
    ),
    (
        "tool_button_toggle",
        "Stateful vector toolbar toggle button (`iney_ui::tool_button_toggle`).",
    ),
    ("card", "Elevated surface card container (`iney_ui::card`)."),
    ("badge", "Compact status pill (`iney_ui::badge`)."),
    (
        "checkbox",
        "Boolean checkbox control (`iney_ui::checkbox`).",
    ),
    ("switch", "Toggle switch control (`iney_ui::switch`)."),
    ("slider", "Continuous numeric slider (`iney_ui::slider`)."),
    (
        "progress",
        "Determinate progress bar (`iney_ui::progress`).",
    ),
    (
        "divider",
        "Horizontal/vertical hair-line separator (`iney_ui::divider`).",
    ),
    (
        "hairline",
        "1px theme-aware horizontal or vertical separator (`iney_ui::hairline`).",
    ),
    ("kbd", "Keyboard shortcut keycap (`iney_ui::kbd`)."),
    ("tab_bar", "Themed tab strip (`iney_ui::tab_bar`)."),
    (
        "code_editor",
        "Native code editor widget (`iney_ui::code_editor`).",
    ),
    (
        "canvas",
        "Programmable GPU/vector canvas (`iney_core::canvas`).",
    ),
    (
        "image_canvas",
        "Live RGBA8 image/video texture surface (`iney_core::image_canvas`).",
    ),
    (
        "modal_dialog",
        "Top-layer focus-trapped modal dialog (`iney_core::modal_dialog`).",
    ),
    (
        "popover",
        "Anchor-positioned top-layer popover (`iney_core::popover`).",
    ),
    (
        "virtual_list",
        "O(visible) virtualized list for 100k+ items.",
    ),
    ("slot", "Named component slot placeholder."),
    (
        "component",
        "Declare a reusable pure-`.iney` component compiled via `include_component!`.",
    ),
    (
        "let",
        "Local Rust binding scoped to the surrounding `.iney` block.",
    ),
    ("if", "Conditional branch inside `.iney` template."),
    (
        "else",
        "Fallback branch for an `if` block inside `.iney` template.",
    ),
    ("for", "Iterative child loop inside `.iney` template."),
    ("match", "Pattern-matching branch inside `.iney` template."),
];

/// Known `.iney` property keys and hover docs.
pub const KNOWN_PROPS: &[(&str, &str)] = &[
    ("w", "Width (`px`, `%`, `full`, or Rust `Length`)."),
    ("h", "Height (`px`, `%`, `full`, or Rust `Length`)."),
    ("min_w", "Minimum layout width in logical pixels."),
    ("min_h", "Minimum layout height in logical pixels."),
    ("max_w", "Maximum layout width in logical pixels."),
    ("max_h", "Maximum layout height in logical pixels."),
    ("p", "Uniform padding around all 4 edges (`px`)."),
    ("px", "Horizontal left/right padding (`px`)."),
    ("py", "Vertical top/bottom padding (`px`)."),
    ("pt", "Top padding (`px`)."),
    ("pr", "Right padding (`px`)."),
    ("pb", "Bottom padding (`px`)."),
    ("pl", "Left padding (`px`)."),
    ("m", "Uniform margin around all 4 edges (`px`)."),
    ("mx", "Horizontal left/right margin (`px`)."),
    ("my", "Vertical top/bottom margin (`px`)."),
    ("mt", "Top margin (`px`)."),
    ("mr", "Right margin (`px`)."),
    ("mb", "Bottom margin (`px`)."),
    ("ml", "Left margin (`px`)."),
    ("gap", "Flex/grid spacing between children (`px`)."),
    ("flex_grow", "Flex grow factor (e.g. `1.0`)."),
    ("flex_shrink", "Flex shrink factor (e.g. `0.0`)."),
    (
        "align",
        "Cross-axis alignment (`start`, `center`, `end`, `stretch`).",
    ),
    (
        "justify",
        "Main-axis justification (`start`, `center`, `end`, `between`, `around`).",
    ),
    (
        "bg",
        "Background color (`#RRGGBB`, `oklch(...)`, or Rust `Color`/`Brush`).",
    ),
    ("color", "Text or icon foreground color."),
    ("border", "Border color and width."),
    ("rounded", "Corner border radius (`px`)."),
    ("opacity", "Node opacity (`0.0..=1.0`)."),
    (
        "hit_slop",
        "Expands pointer hit-testing bounds (`px` or `Edges`).",
    ),
    (
        "focus_handle",
        "Attaches a programmatic `FocusHandle` to the node.",
    ),
    (
        "text_align",
        "Horizontal text alignment (`left`, `center`, `right`).",
    ),
    (
        "role",
        "Accessibility semantic `Role` (e.g. `tab`, `tablist`, `toolbar`, `status`).",
    ),
    (
        "cursor",
        "Hover cursor shape (`pointer`, `text`, `col_resize`, etc.).",
    ),
    (
        "overflow",
        "Overflow behavior (`visible`, `hidden`, `scroll_y`, `scroll_x`).",
    ),
    (
        "size",
        "Font size (`px`), icon size, or button size (`sm`, `md`, `lg`).",
    ),
    ("weight", "Font weight (`400`, `500`, `600`, `700`)."),
    (
        "variant",
        "Button variant (`primary`, `secondary`, `ghost`, `danger`).",
    ),
    (
        "aria_label",
        "Accessible label exported to AT-SPI / UIA / NSAccessibility.",
    ),
    ("visible_when", "Reactive visibility closure `|| bool`."),
    ("on_click", "Click event handler closure."),
    ("on_submit", "Text submission event handler."),
    ("on_change", "Value/text change callback."),
    ("on_shortcut", "Keyboard shortcut handler closure."),
    (
        "@shortcut",
        "Keyboard shortcut directive (alias for `on_shortcut`).",
    ),
    ("bind_bg", "Reactive background color binding."),
    (
        "@nav",
        "Context router navigation shortcut (navigates to route path on click).",
    ),
    (
        "@children",
        "Splice a `Vec<View>` children expression directly into the parent container.",
    ),
];

/// Diagnostic produced by the `.iney` document analyzer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IneyDiagnostic {
    pub line: u32,
    pub col_start: u32,
    pub col_end: u32,
    pub severity: u8, // 1=Error, 2=Warning
    pub message: String,
}

/// Strips trailing `//` or `#` comments outside double-quoted string literals,
/// preserving `#[...]` Rust attributes.
fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
        if b == b'#' && bytes.get(i + 1) != Some(&b'[') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

/// Analyzes an `.iney` file for syntax, indentation, property, and `@t("...")` i18n issues.
#[must_use]
pub fn analyze_iney_document(
    source: &str,
    known_i18n_keys: Option<&BTreeMap<String, String>>,
) -> Vec<IneyDiagnostic> {
    let mut diags = Vec::new();
    let mut in_component_params = false;
    let mut paren_depth: i32 = 0;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx as u32;
        if raw_line.contains('\t') {
            diags.push(IneyDiagnostic {
                line: line_no,
                col_start: 0,
                col_end: raw_line.len() as u32,
                severity: 1,
                message: String::from("tabs are not allowed in .iney indentation; use 2 spaces"),
            });
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();
        let trimmed = raw_line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || (trimmed.starts_with('#') && !trimmed.starts_with("#["))
        {
            continue;
        }
        if !indent.is_multiple_of(2) {
            diags.push(IneyDiagnostic {
                line: line_no,
                col_start: 0,
                col_end: indent as u32,
                severity: 2,
                message: format!("odd indentation ({indent} spaces); expected a multiple of 2"),
            });
        }
        // Check balanced double quotes outside comments.
        let code_part = strip_line_comment(trimmed).trim_end();
        let mut in_str = false;
        let mut escaped = false;
        for ch in code_part.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' && in_str {
                escaped = true;
            } else if ch == '"' {
                in_str = !in_str;
            } else if !in_str {
                if ch == '(' {
                    paren_depth += 1;
                } else if ch == ')' {
                    paren_depth = paren_depth.saturating_sub(1);
                }
            }
        }
        if in_str {
            diags.push(IneyDiagnostic {
                line: line_no,
                col_start: indent as u32,
                col_end: raw_line.len() as u32,
                severity: 1,
                message: String::from("unterminated string literal"),
            });
        }

        // Skip validation for `component` header/parameter lists, `#[...]` attributes,
        // `let` bindings, and control-flow lines.
        let first_word = code_part
            .split(|c: char| c.is_whitespace() || c == '(' || c == ':')
            .next()
            .unwrap_or("");
        if first_word == "component" {
            in_component_params = paren_depth > 0;
            continue;
        }
        if in_component_params {
            if paren_depth == 0 {
                in_component_params = false;
            }
            continue;
        }
        if trimmed.starts_with("#[")
            || matches!(first_word, "let" | "if" | "else" | "for" | "match")
        {
            continue;
        }

        // Validate property or tag name.
        let single_colon = code_part.find(':').filter(|&pos| {
            let bytes = code_part.as_bytes();
            bytes.get(pos + 1) != Some(&b':') && (pos == 0 || bytes[pos - 1] != b':')
        });
        if let Some(colon_rel) = single_colon {
            let key = code_part[..colon_rel].trim();
            if !key.contains(' ')
                && !key.contains('"')
                && !key.contains('(')
                && !key.is_empty()
                && !KNOWN_PROPS.iter().any(|&(k, _)| k == key)
                && !key.starts_with("bind_")
                && !key.starts_with("on_")
                && !key.starts_with('@')
            {
                diags.push(IneyDiagnostic {
                    line: line_no,
                    col_start: indent as u32,
                    col_end: (indent + colon_rel) as u32,
                    severity: 2,
                    message: format!("unknown .iney property '{key}'"),
                });
            }
        } else {
            let tag = first_word;
            let is_custom_component = tag.as_bytes().first().is_some_and(u8::is_ascii_uppercase);
            if !tag.is_empty()
                && !is_custom_component
                && !tag.starts_with('@')
                && !KNOWN_TAGS.iter().any(|&(t, _)| t == tag)
            {
                diags.push(IneyDiagnostic {
                    line: line_no,
                    col_start: indent as u32,
                    col_end: (indent + tag.len()) as u32,
                    severity: 1,
                    message: format!("unknown .iney tag '{tag}' (custom components must start with an uppercase letter)"),
                });
            }
        }

        // Validate `@t("key")` references against loaded workspace locale catalog.
        if let Some(keys) = known_i18n_keys {
            let mut rest = code_part;
            let mut offset = indent;
            while let Some(pos) = rest.find("@t(\"") {
                let key_start = pos + 4;
                let after = &rest[key_start..];
                if let Some(key_end) = after.find('"') {
                    let key = &after[..key_end];
                    if !keys.contains_key(key) {
                        diags.push(IneyDiagnostic {
                            line: line_no,
                            col_start: (offset + key_start) as u32,
                            col_end: (offset + key_start + key_end) as u32,
                            severity: 1,
                            message: format!("missing i18n translation key '{key}'"),
                        });
                    }
                    let advance = key_start + key_end + 1;
                    offset += advance;
                    rest = &rest[advance..];
                } else {
                    break;
                }
            }
        }
    }
    diags
}

/// Loads all default locale translation key -> preview pairs from `<workspace>/locales/`.
#[must_use]
pub fn load_workspace_i18n_keys(workspace_root: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let locales_dir = workspace_root.join("locales");
    if !locales_dir.is_dir() {
        return map;
    }
    let mut catalog = Catalog::new("en-US");
    if catalog.load_dir(&locales_dir).is_err() {
        return map;
    }
    let default_locale = catalog.default_locale().clone();
    for key in catalog.keys_for_locale(&default_locale) {
        let preview = catalog.translate(&default_locale, &key);
        map.insert(key, preview);
    }
    map
}

/// Scans `<workspace>/ui/` and `<workspace>/src/` for pure-`.iney` `component Name`
/// declarations or `#[component]` Rust function definitions matching `component_name`.
#[must_use]
pub fn find_component_definition(
    workspace_root: &Path,
    component_name: &str,
) -> Option<(PathBuf, u32, u32)> {
    let mut stack = vec![workspace_root.join("src"), workspace_root.join("ui")];
    let rust_needle = format!("fn {component_name}");
    let iney_needles = [
        format!("component {component_name}"),
        format!("component pub {component_name}"),
        format!("component pub(crate) {component_name}"),
        format!("component pub(super) {component_name}"),
    ];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "iney")
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                for (line_idx, line) in text.lines().enumerate() {
                    for needle in &iney_needles {
                        if let Some(col) = line.find(needle) {
                            let name_col = col + needle.len() - component_name.len();
                            return Some((path, line_idx as u32, name_col as u32));
                        }
                    }
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                for (line_idx, line) in text.lines().enumerate() {
                    if let Some(col) = line.find(&rust_needle) {
                        return Some((path, line_idx as u32, col as u32));
                    }
                }
            }
        }
    }
    None
}

/// Stateful `.iney` LSP server processing JSON-RPC 2.0 messages over any `BufRead` + `Write`.
#[derive(Debug)]
pub struct IneyLspServer {
    workspace_root: PathBuf,
    documents: HashMap<String, String>,
    i18n_keys: BTreeMap<String, String>,
    shutdown_requested: bool,
}

impl IneyLspServer {
    #[must_use]
    pub fn new(workspace_root: PathBuf) -> Self {
        let i18n_keys = load_workspace_i18n_keys(&workspace_root);
        Self {
            workspace_root,
            documents: HashMap::new(),
            i18n_keys,
            shutdown_requested: false,
        }
    }

    /// Runs the JSON-RPC 2.0 stdio message loop until `exit` or EOF.
    pub fn run_stdio<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> io::Result<()> {
        while let Some(msg) = read_lsp_message(reader)? {
            let method = extract_json_string(&msg, "method");
            let id = extract_json_raw_id(&msg);

            match method.as_deref() {
                Some("initialize") => {
                    if let Some(root_uri) = extract_json_string(&msg, "rootUri")
                        && let Some(path) = root_uri.strip_prefix("file://")
                    {
                        self.workspace_root = PathBuf::from(path);
                        self.i18n_keys = load_workspace_i18n_keys(&self.workspace_root);
                    }
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true,\"definitionProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\"@\",\"\\\"\",\":\"]}}}},\"serverInfo\":{{\"name\":\"iney-lsp\",\"version\":\"0.1.0\"}}}}}}",
                        id.unwrap_or_else(|| String::from("null"))
                    );
                    write_lsp_message(writer, &resp)?;
                }
                Some("textDocument/didOpen" | "textDocument/didChange") => {
                    if let (Some(uri), Some(text)) = (
                        extract_json_string(&msg, "uri"),
                        extract_json_string(&msg, "text"),
                    ) {
                        self.documents.insert(uri.clone(), text);
                        self.publish_diagnostics(&uri, writer)?;
                    }
                }
                Some("textDocument/completion") => {
                    let uri = extract_json_string(&msg, "uri").unwrap_or_default();
                    let line = extract_json_u32(&msg, "line").unwrap_or(0);
                    let ch = extract_json_u32(&msg, "character").unwrap_or(0);
                    let items_json = self.build_completions_json(&uri, line, ch);
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{items_json}}}",
                        id.unwrap_or_else(|| String::from("null"))
                    );
                    write_lsp_message(writer, &resp)?;
                }
                Some("textDocument/hover") => {
                    let uri = extract_json_string(&msg, "uri").unwrap_or_default();
                    let line = extract_json_u32(&msg, "line").unwrap_or(0);
                    let ch = extract_json_u32(&msg, "character").unwrap_or(0);
                    let hover = self.build_hover_json(&uri, line, ch);
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{hover}}}",
                        id.unwrap_or_else(|| String::from("null"))
                    );
                    write_lsp_message(writer, &resp)?;
                }
                Some("textDocument/definition") => {
                    let uri = extract_json_string(&msg, "uri").unwrap_or_default();
                    let line = extract_json_u32(&msg, "line").unwrap_or(0);
                    let ch = extract_json_u32(&msg, "character").unwrap_or(0);
                    let def = self.build_definition_json(&uri, line, ch);
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{def}}}",
                        id.unwrap_or_else(|| String::from("null"))
                    );
                    write_lsp_message(writer, &resp)?;
                }
                Some("shutdown") => {
                    self.shutdown_requested = true;
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}",
                        id.unwrap_or_else(|| String::from("null"))
                    );
                    write_lsp_message(writer, &resp)?;
                }
                Some("exit") => break,
                _ => {
                    if let Some(req_id) = id {
                        let resp =
                            format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":null}}");
                        write_lsp_message(writer, &resp)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn publish_diagnostics<W: Write>(&self, uri: &str, writer: &mut W) -> io::Result<()> {
        let text = self.documents.get(uri).map_or("", String::as_str);
        let keys_opt = (!self.i18n_keys.is_empty()).then_some(&self.i18n_keys);
        let diags = analyze_iney_document(text, keys_opt);
        let mut arr = String::from("[");
        for (i, d) in diags.iter().enumerate() {
            if i > 0 {
                arr.push(',');
            }
            let _ = write!(
                arr,
                "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":{},\"source\":\"iney-lsp\",\"message\":{}}}",
                d.line,
                d.col_start,
                d.line,
                d.col_end,
                d.severity,
                quote_json(&d.message)
            );
        }
        arr.push(']');
        let notif = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":{arr}}}}}",
            quote_json(uri)
        );
        write_lsp_message(writer, &notif)
    }

    fn build_completions_json(&self, uri: &str, line: u32, ch: u32) -> String {
        let line_text = self
            .documents
            .get(uri)
            .and_then(|s| s.lines().nth(line as usize))
            .unwrap_or("");
        let prefix = &line_text[..(ch as usize).min(line_text.len())];

        let mut items = String::from("[");
        let mut first = true;
        if prefix.contains("@t(\"") {
            for (k, preview) in &self.i18n_keys {
                if !first {
                    items.push(',');
                }
                first = false;
                let _ = write!(
                    items,
                    "{{\"label\":{},\"kind\":12,\"detail\":{}}}",
                    quote_json(k),
                    quote_json(preview)
                );
            }
        } else {
            for &(tag, doc) in KNOWN_TAGS {
                if !first {
                    items.push(',');
                }
                first = false;
                let _ = write!(
                    items,
                    "{{\"label\":{},\"kind\":14,\"detail\":{}}}",
                    quote_json(tag),
                    quote_json(doc)
                );
            }
            for &(prop, doc) in KNOWN_PROPS {
                items.push(',');
                let _ = write!(
                    items,
                    "{{\"label\":{},\"kind\":10,\"detail\":{}}}",
                    quote_json(prop),
                    quote_json(doc)
                );
            }
        }
        items.push(']');
        items
    }

    fn build_hover_json(&self, uri: &str, line: u32, ch: u32) -> String {
        let Some(word) = self.word_at(uri, line, ch) else {
            return String::from("null");
        };
        if let Some(&(_, doc)) = KNOWN_TAGS.iter().find(|&&(t, _)| t == word) {
            return format!("{{\"contents\":{}}}", quote_json(doc));
        }
        if let Some(&(_, doc)) = KNOWN_PROPS.iter().find(|&&(p, _)| p == word) {
            return format!("{{\"contents\":{}}}", quote_json(doc));
        }
        if let Some(val) = self.i18n_keys.get(&word) {
            let msg = format!("i18n `{word}` = \"{val}\"");
            return format!("{{\"contents\":{}}}", quote_json(&msg));
        }
        String::from("null")
    }

    fn build_definition_json(&self, uri: &str, line: u32, ch: u32) -> String {
        let Some(word) = self.word_at(uri, line, ch) else {
            return String::from("null");
        };
        if !word.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            return String::from("null");
        }
        let Some((path, def_line, def_col)) =
            find_component_definition(&self.workspace_root, &word)
        else {
            return String::from("null");
        };
        let target_uri = format!("file://{}", path.display());
        format!(
            "{{\"uri\":{},\"range\":{{\"start\":{{\"line\":{def_line},\"character\":{def_col}}},\"end\":{{\"line\":{def_line},\"character\":{}}}}}}}",
            quote_json(&target_uri),
            def_col + word.len() as u32
        )
    }

    fn word_at(&self, uri: &str, line: u32, ch: u32) -> Option<String> {
        let line_text = self.documents.get(uri)?.lines().nth(line as usize)?;
        let bytes = line_text.as_bytes();
        let pos = (ch as usize).min(bytes.len());
        let is_word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'@');
        let mut start = pos;
        while start > 0 && is_word(bytes[start - 1]) {
            start -= 1;
        }
        let mut end = pos;
        while end < bytes.len() && is_word(bytes[end]) {
            end += 1;
        }
        (start < end).then(|| line_text[start..end].to_owned())
    }
}

/// Reads a single `Content-Length:` framed JSON-RPC 2.0 LSP message.
pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let n = reader.read_line(&mut header_line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = header_line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("Content-Length")
        {
            content_length = v.trim().parse::<usize>().ok();
        }
    }
    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;
    if len > 4 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LSP message exceeds 4 MiB safety limit",
        ));
    }
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body)?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 LSP body"))
}

/// Writes a single `Content-Length:` framed JSON-RPC 2.0 LSP message.
pub fn write_lsp_message<W: Write>(writer: &mut W, json_body: &str) -> io::Result<()> {
    write!(
        writer,
        "Content-Length: {}\r\n\r\n{}",
        json_body.len(),
        json_body
    )?;
    writer.flush()
}

fn quote_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Some(out);
        }
        if c == '\\' {
            match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
        } else {
            out.push(c);
        }
    }
    None
}

fn extract_json_u32(json: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn extract_json_raw_id(json: &str) -> Option<String> {
    let needle = "\"id\"";
    let start = json.find(needle)? + needle.len();
    let rest = json[start..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with('"') {
        let inner = extract_json_string(&json[start - needle.len()..], "id")?;
        Some(quote_json(&inner))
    } else {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then_some(digits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn lsp_server_handles_initialize_diagnostics_completion_hover_and_definition() {
        let ws = std::env::temp_dir().join(format!("iney_lsp_ws_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("locales")).expect("mkdir locales");
        std::fs::create_dir_all(ws.join("src")).expect("mkdir src");
        std::fs::write(
            ws.join("locales/en-US.json"),
            r#"{"home.title": "Home Screen"}"#,
        )
        .expect("write locale");
        std::fs::write(
            ws.join("src/components.rs"),
            "#[iney::component]\nfn StatusBadge() -> View { row() }\n",
        )
        .expect("write component");

        let mut input = Vec::new();
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///app/home.iney","text":"col\n  p: 16px\n  StatusBadge\n  text @t(\"missing.key\")\n  unknown_tag\n"}}}"#,
        ));
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///app/home.iney"},"position":{"line":3,"character":12}}}"#,
        ));
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///app/home.iney"},"position":{"line":0,"character":1}}}"#,
        ));
        input.extend_from_slice(&frame(
            r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///app/home.iney"},"position":{"line":2,"character":5}}}"#,
        ));
        input.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown"}"#));
        input.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","method":"exit"}"#));

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut server = IneyLspServer::new(ws.clone());
        server.run_stdio(&mut reader, &mut output).expect("run lsp");

        let out_str = String::from_utf8(output).expect("utf-8 lsp output");
        assert!(out_str.contains("iney-lsp"));
        assert!(out_str.contains("missing i18n translation key 'missing.key'"));
        assert!(out_str.contains("unknown .iney tag 'unknown_tag'"));
        assert!(out_str.contains("\"label\":\"home.title\""));
        assert!(out_str.contains("Vertical flex column container"));
        assert!(out_str.contains("components.rs"));

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn lsp_understands_iney_components_let_children_and_urls() {
        let ws = std::env::temp_dir().join(format!("iney_lsp_comp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("ui")).expect("mkdir ui");
        let comp_src = "\
component pub PanelHeader(
  title: &str,
  #[prop(default = true)]
  compact: bool,
  #[prop(default)]
  children: Vec<View>,
)
  let url = \"https://iney.dev\"
  row
    px: 8px
    icon(Icon::Search, 14.0, theme.fg)
    hairline(vertical)
    text(title)
    @children children
";
        std::fs::write(ws.join("ui/components.iney"), comp_src).expect("write components.iney");

        let diags = analyze_iney_document(comp_src, None);
        assert!(
            diags.is_empty(),
            "expected zero diagnostics, got: {diags:?}"
        );

        let def = find_component_definition(&ws, "PanelHeader").expect("find .iney component");
        assert!(def.0.ends_with("ui/components.iney"));
        assert_eq!(def.1, 0);

        let _ = std::fs::remove_dir_all(&ws);
    }
}
