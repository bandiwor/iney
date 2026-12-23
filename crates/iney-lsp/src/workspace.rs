//! Workspace and crate-level indexer for custom components (`.iney` & `.rs`) and `locales/*.json`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use iney_i18n::Catalog;

/// Single parameter of a custom `.iney` or Rust `#[component]` function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentParam {
    pub name: String,
    pub ty: String,
    pub has_default: bool,
}

/// Indexed custom component definition from either a `.iney` or `.rs` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSymbol {
    pub name: String,
    pub vis: String,
    pub params: Vec<ComponentParam>,
    pub doc: String,
    pub file: PathBuf,
    pub line: u32,
    pub col_start: u32,
    pub col_end: u32,
    pub is_iney: bool,
}

impl ComponentSymbol {
    /// Formats a clean signature like `pub component ActivityBtn(kind: Icon, ...)`.
    pub fn signature(&self) -> String {
        let prefix = if self.is_iney {
            if self.vis.is_empty() {
                String::from("component ")
            } else {
                format!("{} component ", self.vis)
            }
        } else if self.vis.is_empty() {
            String::from("#[component] fn ")
        } else {
            format!("#[component] {} fn ", self.vis)
        };
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| {
                let opt = if p.has_default { "?" } else { "" };
                format!("{}{opt}: {}", p.name, p.ty)
            })
            .collect();
        format!("{prefix}{}({})", self.name, params.join(", "))
    }
}

/// Location of a translation key in a `locales/*.json` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLocation {
    pub file: PathBuf,
    pub line: u32,
    pub col_start: u32,
    pub col_end: u32,
}

/// Loaded i18n catalog for a project/crate root.
#[derive(Debug, Clone, Default)]
pub struct LocaleIndex {
    /// Key -> ordered list of `(locale_name, translated_text)` with English/default first.
    pub translations: BTreeMap<String, Vec<(String, String)>>,
    /// Key -> definition location in primary locale JSON file.
    pub locations: HashMap<String, KeyLocation>,
}

impl LocaleIndex {
    /// Returns the primary preview string for a key (English / default locale first).
    pub fn primary_preview(&self, key: &str) -> Option<&str> {
        self.translations
            .get(key)
            .and_then(|entries| entries.first())
            .map(|(_, val)| val.as_str())
    }

    /// Returns whether any locale keys were discovered.
    pub fn is_empty(&self) -> bool {
        self.translations.is_empty()
    }

    /// Flattens primary previews into a simple `key -> preview` map.
    pub fn primary_map(&self) -> BTreeMap<String, String> {
        self.translations
            .iter()
            .filter_map(|(k, v)| v.first().map(|(_, val)| (k.clone(), val.clone())))
            .collect()
    }
}

/// Combined workspace index scoped to a crate root (plus workspace fallback).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceIndex {
    pub components: BTreeMap<String, ComponentSymbol>,
    pub locales: LocaleIndex,
    pub crate_root: PathBuf,
}

impl WorkspaceIndex {
    /// Incrementally refreshes indexed components declared in a single `.iney` file without
    /// walking disk directories or re-parsing `locales/*.json`.
    pub fn update_iney_file(&mut self, file: &Path, src: &str) {
        self.components.retain(|_, sym| sym.file != file);
        for sym in parse_iney_components(file, src) {
            self.components.insert(sym.name.clone(), sym);
        }
    }
}

/// Finds the nearest crate/project root (directory with `Cargo.toml`, `locales/`, or `ui/`)
/// starting from `doc_path` and walking upward up to `workspace_root`.
pub fn resolve_crate_root(workspace_root: &Path, doc_path: Option<&Path>) -> PathBuf {
    if let Some(file) = doc_path {
        let mut dir = if file.is_dir() {
            file.to_path_buf()
        } else {
            file.parent()
                .map_or_else(|| workspace_root.to_path_buf(), Path::to_path_buf)
        };
        let mut fallback_ui: Option<PathBuf> = None;
        loop {
            if dir.join("Cargo.toml").is_file() {
                return dir;
            }
            if fallback_ui.is_none() && (dir.join("locales").is_dir() || dir.join("ui").is_dir()) {
                fallback_ui = Some(dir.clone());
            }
            if dir == workspace_root {
                break;
            }
            let Some(parent) = dir.parent() else {
                break;
            };
            if parent == dir {
                break;
            }
            dir = parent.to_path_buf();
        }
        if let Some(fb) = fallback_ui {
            return fb;
        }
    }
    workspace_root.to_path_buf()
}

/// Builds a [`WorkspaceIndex`] for the given crate root, overlaying any open in-memory `.iney` buffers.
pub fn index_workspace<S: std::hash::BuildHasher>(
    workspace_root: &Path,
    doc_path: Option<&Path>,
    open_buffers: &HashMap<PathBuf, String, S>,
) -> WorkspaceIndex {
    let crate_root = resolve_crate_root(workspace_root, doc_path);
    let mut components = BTreeMap::new();

    // Index crate root directories (`ui/`, `src/`, `tests/`).
    let mut scan_dirs = vec![
        crate_root.join("ui"),
        crate_root.join("src"),
        crate_root.join("tests"),
    ];
    if crate_root != workspace_root {
        scan_dirs.push(workspace_root.join("ui"));
    }

    let mut visited_files = HashSet::new();
    for root_dir in scan_dirs {
        collect_components_in_dir(&root_dir, &mut visited_files, &mut components, open_buffers);
    }

    // Overlay any open `.iney` buffers inside the crate root (even unsaved/new ones).
    for (path, text) in open_buffers {
        if path.extension().is_some_and(|e| e == "iney")
            && (path.starts_with(&crate_root) || path.starts_with(workspace_root))
        {
            for sym in parse_iney_components(path, text) {
                components.insert(sym.name.clone(), sym);
            }
        }
    }

    let mut locales = load_locales(&crate_root);
    if locales.is_empty() && crate_root != workspace_root {
        locales = load_locales(workspace_root);
    }

    WorkspaceIndex {
        components,
        locales,
        crate_root,
    }
}

/// Loads all default locale translation key -> preview pairs from `<root>/locales/`.
pub fn load_workspace_i18n_keys(workspace_root: &Path) -> BTreeMap<String, String> {
    load_locales(workspace_root).primary_map()
}

/// Scans `<workspace>/ui/` and `<workspace>/src/` for a component matching `component_name`.
pub fn find_component_definition(
    workspace_root: &Path,
    component_name: &str,
) -> Option<(PathBuf, u32, u32)> {
    let idx = index_workspace(workspace_root, None, &HashMap::new());
    idx.components
        .get(component_name)
        .map(|c| (c.file.clone(), c.line, c.col_start))
}

/// Loads all `locales/*.json` files in `root` into a [`LocaleIndex`].
pub fn load_locales(root: &Path) -> LocaleIndex {
    let locales_dir = root.join("locales");
    if !locales_dir.is_dir() {
        return LocaleIndex::default();
    }

    let mut json_files: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&locales_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                json_files.push((stem.to_owned(), path));
            }
        }
    }
    if json_files.is_empty() {
        return LocaleIndex::default();
    }

    // Sort so English (`en`, `en-US`, `en_US`) comes first, then alphabetical.
    json_files.sort_by(|(a, _), (b, _)| {
        let rank = |s: &str| {
            if s.eq_ignore_ascii_case("en") || s.eq_ignore_ascii_case("en-US") {
                0_u8
            } else if s.to_ascii_lowercase().starts_with("en") {
                1_u8
            } else {
                2_u8
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });

    let default_name = json_files[0].0.clone();
    let mut catalog = Catalog::new(default_name.as_str());
    let mut index = LocaleIndex::default();

    // Read each `locales/*.json` file ONCE for both Catalog compilation and exact line/col scan.
    for (locale_name, path) in &json_files {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let _ = catalog.add_json_str(locale_name.as_str(), None, &text);
        if let Ok(locale_id) = iney_i18n::LocaleId::parse(locale_name) {
            for key in catalog.keys_for_locale(&locale_id) {
                let val = catalog.translate(&locale_id, &key);
                index
                    .translations
                    .entry(key)
                    .or_default()
                    .push((locale_name.clone(), val));
            }
        }
        for (key, loc) in scan_json_key_locations(path, &text) {
            index.locations.entry(key).or_insert(loc);
        }
    }

    index
}

fn collect_components_in_dir<S: std::hash::BuildHasher>(
    dir: &Path,
    visited: &mut HashSet<PathBuf>,
    out: &mut BTreeMap<String, ComponentSymbol>,
    open_buffers: &HashMap<PathBuf, String, S>,
) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|s| s.to_str())
                    && matches!(name, "target" | ".git" | "node_modules")
                {
                    continue;
                }
                stack.push(path);
            } else if visited.insert(path.clone()) {
                let ext = path.extension().and_then(|s| s.to_str());
                if ext == Some("iney") {
                    let text_owned;
                    let text = if let Some(buf) = open_buffers.get(&path) {
                        buf.as_str()
                    } else if let Ok(disk) = std::fs::read_to_string(&path) {
                        text_owned = disk;
                        text_owned.as_str()
                    } else {
                        continue;
                    };
                    for sym in parse_iney_components(&path, text) {
                        out.insert(sym.name.clone(), sym);
                    }
                } else if ext == Some("rs")
                    && let Ok(disk) = std::fs::read_to_string(&path)
                {
                    for sym in parse_rust_components(&path, &disk) {
                        out.entry(sym.name.clone()).or_insert(sym);
                    }
                }
            }
        }
    }
}

/// Parses `[pub[(...)]] component Name(params...)` declarations from a `.iney` source string.
pub fn parse_iney_components(file: &Path, src: &str) -> Vec<ComponentSymbol> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut i = 0_usize;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim_start();
        let leading = raw.len() - trimmed.len();
        if leading == 0
            && let Some((vis, name, name_col, after_paren)) = try_parse_component_header_start(raw)
        {
            // Collect preceding `//` comments as doc string.
            let doc = collect_preceding_comments(&lines, i);

            // Accumulate parameter list across lines until balanced `)`.
            let mut param_buf = String::new();
            let mut depth = 1_i32;
            let mut rest = after_paren;
            let start_line = i;
            let mut cur_line = i;

            'gather: loop {
                let mut in_str = false;
                let mut esc = false;
                let bytes = rest.as_bytes();
                let mut j = 0;
                while j < bytes.len() {
                    let b = bytes[j];
                    if in_str {
                        if esc {
                            esc = false;
                        } else if b == b'\\' {
                            esc = true;
                        } else if b == b'"' {
                            in_str = false;
                        }
                        param_buf.push(b as char);
                        j += 1;
                        continue;
                    }
                    if b == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'/' {
                        break;
                    }
                    match b {
                        b'"' => {
                            in_str = true;
                            param_buf.push('"');
                        }
                        b'(' => {
                            depth += 1;
                            param_buf.push('(');
                        }
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break 'gather;
                            }
                            param_buf.push(')');
                        }
                        _ => param_buf.push(b as char),
                    }
                    j += 1;
                }
                cur_line += 1;
                if cur_line >= lines.len() {
                    break;
                }
                param_buf.push(' ');
                rest = lines[cur_line];
            }

            let params = parse_param_list(&param_buf);
            out.push(ComponentSymbol {
                name: name.to_owned(),
                vis: vis.to_owned(),
                params,
                doc,
                file: file.to_path_buf(),
                line: start_line as u32,
                col_start: name_col as u32,
                col_end: (name_col + name.len()) as u32,
                is_iney: true,
            });
            i = cur_line + 1;
            continue;
        }
        i += 1;
    }

    out
}

/// Parses `#[component]` / `#[iney::component]` functions AND plain `fn ... -> View`
/// UI helper functions from a `.rs` file.
pub fn parse_rust_components(file: &Path, src: &str) -> Vec<ComponentSymbol> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0_usize;

    while i < lines.len() {
        let l = lines[i];
        let trimmed = l.trim();
        let is_comp_attr = trimmed.starts_with("#[component")
            || trimmed.starts_with("#[iney::component")
            || trimmed.starts_with("#[iney_dsl::component");

        if is_comp_attr {
            let mut fn_line = i + 1;
            while fn_line < lines.len() && fn_line <= i + 8 {
                let lt = lines[fn_line].trim();
                if lt.starts_with('#') || lt.starts_with("//") || lt.is_empty() {
                    fn_line += 1;
                    continue;
                }
                if let Some(sym) = try_parse_rust_fn_at(file, &lines, fn_line, i, true)
                    && seen.insert(sym.name.clone())
                {
                    out.push(sym);
                }
                break;
            }
            i += 1;
            continue;
        }

        // Plain `fn helper(...) -> View` / `-> iney::View` / `-> iney_core::View`
        if !trimmed.starts_with("//")
            && !trimmed.starts_with('*')
            && trimmed.contains("fn ")
            && let Some(sym) = try_parse_rust_fn_at(file, &lines, i, i, false)
            && seen.insert(sym.name.clone())
        {
            out.push(sym);
        }

        i += 1;
    }

    out
}

fn try_parse_rust_fn_at(
    file: &Path,
    lines: &[&str],
    fn_line: usize,
    doc_anchor_line: usize,
    require_component_attr: bool,
) -> Option<ComponentSymbol> {
    let l = lines[fn_line];
    // Only top-level / module-level `fn ` (not inside impl/closure strings).
    let fn_pos = l.find("fn ")?;
    let before = l[..fn_pos].trim();
    if !before.is_empty()
        && !before
            .split_whitespace()
            .all(|w| w == "pub" || w.starts_with("pub(") || w == "async" || w == "const")
    {
        return None;
    }
    let after_fn = &l[fn_pos + 3..];
    let name_end = after_fn
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(after_fn.len());
    let name = &after_fn[..name_end];
    if name.is_empty() {
        return None;
    }
    let paren_rel = after_fn[name_end..].find('(')?;

    // Gather parameter list + return type suffix across lines until `{` or `;`.
    let mut param_buf = String::new();
    let mut ret_buf = String::new();
    let mut depth = 1_i32;
    let mut in_ret = false;
    let mut rest = &after_fn[name_end + paren_rel + 1..];
    let mut cl = fn_line;

    'gather: loop {
        for ch in rest.chars() {
            if in_ret {
                if ch == '{' || ch == ';' {
                    break 'gather;
                }
                ret_buf.push(ch);
            } else {
                match ch {
                    '(' => {
                        depth += 1;
                        param_buf.push('(');
                    }
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            in_ret = true;
                        } else {
                            param_buf.push(')');
                        }
                    }
                    c => param_buf.push(c),
                }
            }
        }
        cl += 1;
        if cl >= lines.len() || cl > fn_line + 24 {
            break;
        }
        if in_ret {
            ret_buf.push(' ');
        } else {
            param_buf.push(' ');
        }
        rest = lines[cl];
    }

    if !require_component_attr {
        let ret_ty = ret_buf.trim();
        let returns_view = ret_ty
            .strip_prefix("->")
            .map(str::trim)
            .is_some_and(|r| r == "View" || r.ends_with("::View"));
        if !returns_view {
            return None;
        }
    }

    let params = parse_param_list(&param_buf);
    let doc = collect_preceding_comments(lines, doc_anchor_line);
    let name_col = fn_pos + 3;
    Some(ComponentSymbol {
        name: name.to_owned(),
        vis: before.to_owned(),
        params,
        doc,
        file: file.to_path_buf(),
        line: fn_line as u32,
        col_start: name_col as u32,
        col_end: (name_col + name.len()) as u32,
        is_iney: false,
    })
}

/// Tries to parse the start of a `.iney` component header line:
/// supports `pub component Name(`, `pub(crate) component Name(`, `component Name(`, and legacy `component pub Name(`.
fn try_parse_component_header_start(line: &str) -> Option<(&str, &str, usize, &str)> {
    let mut pos = 0_usize;
    let mut vis = "";

    if let Some(after_pub) = line.strip_prefix("pub") {
        if let Some(close) = after_pub.strip_prefix('(').and_then(|s| s.find(')')) {
            vis = &line[..=(3 + 1 + close)];
            pos = vis.len();
        } else if after_pub.starts_with(char::is_whitespace) {
            vis = "pub";
            pos = 3;
        }
    }
    while pos < line.len() && line.as_bytes()[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if !line[pos..].starts_with("component") {
        return None;
    }
    pos += "component".len();
    if pos >= line.len() || !line.as_bytes()[pos].is_ascii_whitespace() {
        return None;
    }
    while pos < line.len() && line.as_bytes()[pos].is_ascii_whitespace() {
        pos += 1;
    }

    // Legacy `component pub Name(` form.
    if vis.is_empty()
        && let Some(after_pub) = line[pos..].strip_prefix("pub")
    {
        if let Some(close) = after_pub.strip_prefix('(').and_then(|s| s.find(')')) {
            let vlen = 3 + 1 + close + 1;
            vis = &line[pos..pos + vlen];
            pos += vlen;
            while pos < line.len() && line.as_bytes()[pos].is_ascii_whitespace() {
                pos += 1;
            }
        } else if after_pub.starts_with(char::is_whitespace) {
            vis = "pub";
            pos += 3;
            while pos < line.len() && line.as_bytes()[pos].is_ascii_whitespace() {
                pos += 1;
            }
        }
    }

    let name_start = pos;
    while pos < line.len()
        && (line.as_bytes()[pos].is_ascii_alphanumeric() || line.as_bytes()[pos] == b'_')
    {
        pos += 1;
    }
    let name = &line[name_start..pos];
    if name.is_empty() {
        return None;
    }
    while pos < line.len() && line.as_bytes()[pos].is_ascii_whitespace() {
        pos += 1;
    }
    let after_paren = line[pos..].strip_prefix('(')?;
    Some((vis, name, name_start, after_paren))
}

fn collect_preceding_comments(lines: &[&str], line_idx: usize) -> String {
    let mut comment_lines = Vec::new();
    let mut k = line_idx;
    while k > 0 {
        k -= 1;
        let t = lines[k].trim();
        if let Some(rest) = t.strip_prefix("///").or_else(|| t.strip_prefix("//")) {
            comment_lines.push(rest.trim());
        } else {
            break;
        }
    }
    comment_lines.reverse();
    comment_lines.join("\n")
}

/// Parses a comma-separated Rust parameter list (supporting `#[prop(...)]` attributes and generics).
pub fn parse_param_list(raw: &str) -> Vec<ComponentParam> {
    let mut out = Vec::new();
    for chunk in split_top_level_angles(raw, ',') {
        let mut s = chunk.trim();
        if s.is_empty() {
            continue;
        }
        let mut has_default = false;
        while s.starts_with("#[") {
            let Some(end) = find_matching_bracket(s, 1) else {
                break;
            };
            let attr = &s[..=end];
            if attr.contains("default") || attr.contains("optional") {
                has_default = true;
            }
            s = s[end + 1..].trim_start();
        }
        let Some((lhs, rhs)) = s.split_once(':') else {
            continue;
        };
        let name = lhs.trim().strip_prefix("mut ").unwrap_or(lhs.trim()).trim();
        if name.is_empty() {
            continue;
        }
        let ty = rhs.trim();
        if name == "children" || ty.starts_with("Option<") {
            has_default = true;
        }
        out.push(ComponentParam {
            name: name.to_owned(),
            ty: ty.to_owned(),
            has_default,
        });
    }
    out
}

fn find_matching_bracket(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = open_idx;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
        } else {
            match bytes[i] {
                b'"' => in_str = true,
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn split_top_level_angles(s: &str, delim: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0_usize;
    let mut paren = 0_i32;
    let mut angle = 0_i32;
    let mut in_str = false;
    let bytes = s.as_bytes();
    let mut i = 0_usize;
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
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => paren += 1,
            b')' | b']' | b'}' => paren -= 1,
            b'<' => angle += 1,
            b'>' => {
                // Skip `->` arrow in `impl Fn() -> String`.
                if i > 0 && bytes[i - 1] == b'-' {
                    i += 1;
                    continue;
                }
                if angle > 0 {
                    angle -= 1;
                }
            }
            _ if b == delim as u8 && paren == 0 && angle == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start <= s.len() {
        parts.push(&s[start..]);
    }
    parts
}

/// Scans a nested JSON locale file and maps dotted keys (`"sidebar.explorer"`) to their exact file location.
fn scan_json_key_locations(file: &Path, text: &str) -> Vec<(String, KeyLocation)> {
    let mut out = Vec::new();
    let mut path_stack: Vec<String> = Vec::new();
    let mut pending_key: Option<(String, u32, u32, u32)> = None;
    let mut line = 0_u32;
    let mut col = 0_u32;
    let bytes = text.as_bytes();
    let mut i = 0_usize;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                line += 1;
                col = 0;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => {
                col += 1;
                i += 1;
            }
            b'{' => {
                if let Some((k, _, _, _)) = pending_key.take() {
                    path_stack.push(k);
                }
                col += 1;
                i += 1;
            }
            b'}' => {
                pending_key = None;
                let _ = path_stack.pop();
                col += 1;
                i += 1;
            }
            b'"' => {
                let start_line = line;
                let start_col = col;
                i += 1;
                col += 1;
                let str_start = i;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        col += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        break;
                    }
                    let ch_len = utf8_char_len(bytes[i]);
                    let utf16_len = if ch_len == 4 { 2 } else { 1 };
                    i += ch_len;
                    col += utf16_len;
                }
                let val_str = std::str::from_utf8(&bytes[str_start..i.min(bytes.len())])
                    .unwrap_or("")
                    .to_owned();
                if i < bytes.len() && bytes[i] == b'"' {
                    i += 1;
                    col += 1;
                }
                let end_col = col;

                // Look ahead for `:` to decide whether this string is an object key or a string value.
                let mut look = i;
                while look < bytes.len() && matches!(bytes[look], b' ' | b'\t' | b'\r' | b'\n') {
                    look += 1;
                }
                if bytes.get(look) == Some(&b':') {
                    pending_key = Some((val_str, start_line, start_col, end_col));
                } else if let Some((k, kl, kcs, kce)) = pending_key.take() {
                    let full_key = if path_stack.is_empty() {
                        k
                    } else {
                        format!("{}.{k}", path_stack.join("."))
                    };
                    out.push((
                        full_key,
                        KeyLocation {
                            file: file.to_path_buf(),
                            line: kl,
                            col_start: kcs,
                            col_end: kce,
                        },
                    ));
                }
            }
            _ => {
                if b == b',' {
                    pending_key = None;
                }
                col += 1;
                i += 1;
            }
        }
    }

    out
}

const fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if first_byte < 0xE0 {
        2
    } else if first_byte < 0xF0 {
        3
    } else {
        4
    }
}

/// Finds all `.iney` files under `crate_root` (for cross-file references).
pub fn collect_iney_files(crate_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![crate_root.join("ui"), crate_root.join("src")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Some(n) = p.file_name().and_then(|s| s.to_str())
                    && matches!(n, "target" | ".git")
                {
                    continue;
                }
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "iney") {
                out.push(p);
            }
        }
    }
    out
}
