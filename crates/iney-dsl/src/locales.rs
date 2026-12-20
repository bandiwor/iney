//! Zero-dependency compile-time `include_locales!` compiler & validator.
//!
//! Discovers locale resources in a directory (matching `iney_i18n::Catalog::load_dir`),
//! parses JSON / KV bundles at compile time, validates ICU/Fluent message syntax and
//! placeholder/key parity across locales, and emits `include_str!`-tracked `Catalog`
//! construction code with automatic Cargo recompilation on edits.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const MAX_TEMPLATE_BYTES: usize = 64 * 1024;
const MAX_AST_DEPTH: usize = 16;
const MAX_AST_NODES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResourceFormat {
    Json,
    Kv,
}

#[derive(Debug, Clone)]
struct DiscoveredFile {
    locale: String,
    namespace: Option<String>,
    format: ResourceFormat,
    abs_path: PathBuf,
}

/// Validates all locale bundles in `dir` at compile time and returns a Rust expression
/// constructing `{i18n_path}::Catalog` backed by `::core::include_str!`.
pub fn compile_locales_dir(
    dir: &Path,
    explicit_default: Option<&str>,
    strict: bool,
    i18n_path: &str,
) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!(
            "include_locales!: directory `{}` does not exist or is not a directory",
            dir.display()
        ));
    }

    let files = discover_locale_files(dir)?;
    if files.is_empty() {
        return Err(format!(
            "include_locales!: no locale files (*.json, *.ftl, *.i18n, *.properties, *.ini) found in `{}`",
            dir.display()
        ));
    }

    // locale -> (key -> sorted placeholder set)
    let mut locales_vars: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();

    for file in &files {
        let src = std::fs::read_to_string(&file.abs_path).map_err(|e| {
            format!(
                "include_locales!: failed to read `{}`: {e}",
                file.abs_path.display()
            )
        })?;
        let pairs = match file.format {
            ResourceFormat::Json => parse_json_messages(&src).map_err(|e| {
                format!(
                    "include_locales!: JSON parse error in `{}`: {e}",
                    file.abs_path.display()
                )
            })?,
            ResourceFormat::Kv => parse_kv_messages(&src).map_err(|e| {
                format!(
                    "include_locales!: KV parse error in `{}`: {e}",
                    file.abs_path.display()
                )
            })?,
        };

        let entry = locales_vars.entry(file.locale.clone()).or_default();
        for (k, pattern) in pairs {
            let full_key = match &file.namespace {
                Some(ns) if !ns.is_empty() && !k.starts_with('@') => format!("{ns}.{k}"),
                _ => k,
            };
            let vars = validate_message_template(&pattern).map_err(|e| {
                format!(
                    "include_locales!: invalid message in `{}` [{}] `{full_key}`: {e}",
                    file.abs_path.display(),
                    file.locale
                )
            })?;
            if !full_key.starts_with('@') {
                entry.insert(full_key, vars);
            }
        }
    }

    let available: Vec<String> = locales_vars.keys().cloned().collect();
    let default_locale = if let Some(req) = explicit_default {
        if let Some(matched) = available.iter().find(|l| l.eq_ignore_ascii_case(req)) {
            matched.clone()
        } else {
            return Err(format!(
                "include_locales!: default locale `{req}` not found in `{}` (available: {})",
                dir.display(),
                available.join(", ")
            ));
        }
    } else if let Some(en) = available
        .iter()
        .find(|l| l.eq_ignore_ascii_case("en") || l.eq_ignore_ascii_case("en-US"))
    {
        en.clone()
    } else {
        available[0].clone()
    };

    // Audit every other locale against the base/default locale.
    let base_keys = &locales_vars[&default_locale];
    for (locale, keys) in &locales_vars {
        if locale == &default_locale {
            continue;
        }
        let mut missing = Vec::new();
        for (key, expected_vars) in base_keys {
            match keys.get(key) {
                None => missing.push(key.as_str()),
                Some(actual_vars) if actual_vars != expected_vars => {
                    return Err(format!(
                        "include_locales!: placeholder mismatch for key `{key}` in locale `{locale}` \
                         (expected `{default_locale}` placeholders {expected_vars:?}, found {actual_vars:?})"
                    ));
                }
                Some(_) => {}
            }
        }
        if strict && !missing.is_empty() {
            let preview: Vec<&str> = missing.iter().take(6).copied().collect();
            let suffix = if missing.len() > 6 {
                format!(" (+{} more)", missing.len() - 6)
            } else {
                String::new()
            };
            return Err(format!(
                "include_locales!: locale `{locale}` is missing {} key(s) present in `{default_locale}`: {}{suffix} \
                 (add the missing translations or pass `strict = false`)",
                missing.len(),
                preview.join(", ")
            ));
        }
    }

    // Emit zero-runtime-scan Catalog builder with `include_str!` Cargo change tracking.
    let mut out = format!("{{ let mut __cat = {i18n_path}::Catalog::new({default_locale:?}); ");
    for file in &files {
        let abs = file.abs_path.to_string_lossy().into_owned();
        let ns_expr = match &file.namespace {
            Some(ns) => format!("::core::option::Option::Some({ns:?})"),
            None => String::from("::core::option::Option::None"),
        };
        let method = match file.format {
            ResourceFormat::Json => "add_json_str",
            ResourceFormat::Kv => "add_kv_str",
        };
        let _ = write!(
            out,
            "__cat.{method}({loc:?}, {ns_expr}, ::core::include_str!({abs:?}))\
             .expect(\"compile-time validated locale bundle\"); ",
            loc = file.locale,
        );
    }
    out.push_str("__cat }");
    Ok(out)
}

fn discover_locale_files(dir: &Path) -> Result<Vec<DiscoveredFile>, String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| {
            format!(
                "include_locales!: failed to read dir `{}`: {e}",
                dir.display()
            )
        })?
        .filter_map(|e| e.ok().map(|ent| ent.path()))
        .collect();
    entries.sort();

    let mut out = Vec::new();
    for path in entries {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if !is_valid_locale_tag(name) {
                continue;
            }
            let mut subs: Vec<PathBuf> = std::fs::read_dir(&path)
                .map_err(|e| {
                    format!(
                        "include_locales!: failed to read subdir `{}`: {e}",
                        path.display()
                    )
                })?
                .filter_map(|e| e.ok().map(|ent| ent.path()))
                .collect();
            subs.sort();
            for sub in subs {
                if sub.is_file()
                    && let Some(format) = detect_format(&sub)
                {
                    let ns = sub
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| *s != "common" && *s != "messages")
                        .map(ToOwned::to_owned);
                    let abs_path = sub.canonicalize().unwrap_or(sub);
                    out.push(DiscoveredFile {
                        locale: name.to_owned(),
                        namespace: ns,
                        format,
                        abs_path,
                    });
                }
            }
        } else if path.is_file()
            && let Some(format) = detect_format(&path)
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && is_valid_locale_tag(stem)
        {
            let locale = stem.to_owned();
            let abs_path = path.canonicalize().unwrap_or(path);
            out.push(DiscoveredFile {
                locale,
                namespace: None,
                format,
                abs_path,
            });
        }
    }
    Ok(out)
}

fn detect_format(path: &Path) -> Option<ResourceFormat> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("json") {
        Some(ResourceFormat::Json)
    } else if ext.eq_ignore_ascii_case("ftl")
        || ext.eq_ignore_ascii_case("i18n")
        || ext.eq_ignore_ascii_case("properties")
        || ext.eq_ignore_ascii_case("ini")
    {
        Some(ResourceFormat::Kv)
    } else {
        None
    }
}

fn is_valid_locale_tag(tag: &str) -> bool {
    let mut parts = tag.split(['-', '_']);
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

// =========================================================================
// Minimal zero-dependency JSON & KV message parsers (matching `iney-i18n`)
// =========================================================================

fn parse_json_messages(src: &str) -> Result<Vec<(String, String)>, String> {
    let mut p = JsonParser::new(src);
    p.skip_ws();
    let mut out = Vec::new();
    p.parse_object("", &mut out)?;
    p.skip_ws();
    if !p.is_eof() {
        return Err(p.err("unexpected trailing characters after JSON root object"));
    }
    Ok(out)
}

struct JsonParser<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> JsonParser<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn err(&self, msg: impl Into<String>) -> String {
        format!("line {}:{}: {}", self.line, self.col, msg.into())
    }

    fn parse_object(
        &mut self,
        prefix: &str,
        out: &mut Vec<(String, String)>,
    ) -> Result<(), String> {
        if self.bump() != Some('{') {
            return Err(self.err("expected '{'"));
        }
        self.skip_ws();
        if self.peek() == Some('}') {
            self.bump();
            return Ok(());
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump() != Some(':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.skip_ws();
            let full_key = if prefix.is_empty() || key.starts_with('@') {
                key
            } else {
                format!("{prefix}.{key}")
            };
            match self.peek() {
                Some('{') => self.parse_object(&full_key, out)?,
                Some('"') => {
                    let val = self.parse_string()?;
                    out.push((full_key, val));
                }
                _ => {
                    return Err(self.err(format!(
                        "expected string or nested object for key `{full_key}`"
                    )));
                }
            }
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.bump();
                    self.skip_ws();
                    if self.peek() == Some('}') {
                        self.bump();
                        break;
                    }
                }
                Some('}') => {
                    self.bump();
                    break;
                }
                _ => return Err(self.err("expected ',' or '}' in JSON object")),
            }
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some('"') {
            return Err(self.err("expected '\"'"));
        }
        let mut s = String::new();
        while let Some(ch) = self.bump() {
            match ch {
                '"' => return Ok(s),
                '\\' => {
                    let esc = self
                        .bump()
                        .ok_or_else(|| self.err("unterminated escape sequence"))?;
                    match esc {
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        '/' => s.push('/'),
                        'b' => s.push('\u{0008}'),
                        'f' => s.push('\u{000C}'),
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err(self.err("expected low surrogate \\uXXXX"));
                                }
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.err("invalid low surrogate"));
                                }
                                let cp = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let c = char::from_u32(cp)
                                    .ok_or_else(|| self.err("invalid unicode scalar"))?;
                                s.push(c);
                            } else {
                                let c = char::from_u32(u32::from(code))
                                    .ok_or_else(|| self.err("invalid unicode escape"))?;
                                s.push(c);
                            }
                        }
                        other => return Err(self.err(format!("invalid JSON escape `\\{other}`"))),
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(self.err("unescaped control character in JSON string"));
                }
                c => s.push(c),
            }
        }
        Err(self.err("unterminated JSON string literal"))
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut val = 0_u16;
        for _ in 0..4 {
            let ch = self
                .bump()
                .ok_or_else(|| self.err("incomplete \\uXXXX escape"))?;
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| self.err(format!("invalid hex digit `{ch}` in \\uXXXX")))?;
            val = (val << 4) | (digit as u16);
        }
        Ok(val)
    }
}

fn parse_kv_messages(src: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut section: Option<String> = None;
    let mut prev_key_indent: Option<usize> = None;

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed_end = raw_line.trim_end_matches(['\r', ' ', '\t']);
        let trimmed = trimmed_end.trim_start();
        let indent = trimmed_end.len() - trimmed.len();

        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if let Some(key_indent) = prev_key_indent
            && indent > key_indent
            && !(trimmed.starts_with('[') && trimmed.ends_with(']'))
            && let Some((_, prev_val)) = out.last_mut()
        {
            if !prev_val.is_empty() {
                prev_val.push('\n');
            }
            prev_val.push_str(trimmed);
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let sec = trimmed[1..trimmed.len() - 1].trim();
            section = if sec.is_empty() {
                None
            } else {
                Some(sec.to_owned())
            };
            prev_key_indent = None;
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            return Err(format!(
                "line {line_no}: expected `key = value`, found `{trimmed}`"
            ));
        };
        let key_part = lhs.trim();
        if key_part.is_empty() {
            return Err(format!("line {line_no}: empty translation key before `=`"));
        }
        let full_key = if key_part.starts_with('@') {
            key_part.to_owned()
        } else if let Some(sec) = &section {
            format!("{sec}.{key_part}")
        } else {
            key_part.to_owned()
        };
        out.push((full_key, rhs.trim().to_owned()));
        prev_key_indent = Some(indent);
    }
    Ok(out)
}

// =========================================================================
// Compile-time ICU / Fluent template validator (matching `iney-i18n`)
// =========================================================================

/// Validates an ICU/Fluent template string and returns its sorted, deduplicated placeholder names.
pub fn validate_message_template(src: &str) -> Result<Vec<String>, String> {
    if src.len() > MAX_TEMPLATE_BYTES {
        return Err(format!(
            "message template exceeds maximum length ({} > {MAX_TEMPLATE_BYTES} bytes)",
            src.len()
        ));
    }
    let mut v = IcuValidator {
        src,
        pos: 0,
        depth: 0,
        nodes: 0,
        vars: BTreeSet::new(),
    };
    v.parse_nodes(false, false)?;
    if !v.is_eof() {
        return Err(v.err("unexpected closing '}'"));
    }
    Ok(v.vars.into_iter().collect())
}

struct IcuValidator<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    nodes: usize,
    vars: BTreeSet<String>,
}

impl<'a> IcuValidator<'a> {
    const fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn err(&self, msg: impl Into<String>) -> String {
        format!("byte {}: {}", self.pos, msg.into())
    }

    fn count_node(&mut self) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_AST_NODES {
            return Err(self.err(format!(
                "message template exceeds maximum AST node budget ({MAX_AST_NODES})"
            )));
        }
        Ok(())
    }

    fn parse_nodes(&mut self, stop_at_brace: bool, in_plural: bool) -> Result<(), String> {
        let mut has_lit = false;
        while let Some(ch) = self.peek() {
            match ch {
                '\\' => {
                    self.bump();
                    let _ = self.bump();
                    has_lit = true;
                }
                '{' => {
                    if self.rest().starts_with("{{") {
                        self.pos += 2;
                        has_lit = true;
                        continue;
                    }
                    if has_lit {
                        self.count_node()?;
                        has_lit = false;
                    }
                    self.parse_placeholder(in_plural)?;
                    self.count_node()?;
                }
                '}' => {
                    if !stop_at_brace && self.rest().starts_with("}}") {
                        self.pos += 2;
                        has_lit = true;
                        continue;
                    }
                    if stop_at_brace {
                        break;
                    }
                    return Err(self.err("unmatched closing '}'"));
                }
                '#' if in_plural => {
                    if has_lit {
                        self.count_node()?;
                        has_lit = false;
                    }
                    self.bump();
                    self.count_node()?;
                }
                _ => {
                    self.bump();
                    has_lit = true;
                }
            }
        }
        if has_lit {
            self.count_node()?;
        }
        Ok(())
    }

    fn parse_placeholder(&mut self, in_plural: bool) -> Result<(), String> {
        self.bump(); // '{'
        self.skip_ws();
        if self.peek() == Some('@') {
            self.bump();
            let _ = self.read_ident()?;
            self.skip_ws();
            return self.expect_close_brace();
        }
        let name = self.read_ident()?;
        self.vars.insert(name);
        self.skip_ws();

        match self.peek() {
            Some('}') => {
                self.bump();
                Ok(())
            }
            Some(',') => {
                self.bump();
                self.skip_ws();
                let kind = self.read_ident()?;
                self.skip_ws();
                match kind.as_str() {
                    "number" | "percent" | "bytes" => self.expect_close_brace(),
                    "relative" | "currency" => {
                        if self.peek() == Some(',') {
                            self.bump();
                            self.skip_ws();
                            let _ = self.read_ident()?;
                            self.skip_ws();
                        }
                        self.expect_close_brace()
                    }
                    "plural" | "selectordinal" => self.parse_plural(),
                    "select" => self.parse_select(in_plural),
                    other => Err(self.err(format!("unknown placeholder formatter `{other}`"))),
                }
            }
            _ => Err(self.err("expected '}' or ',' in placeholder")),
        }
    }

    fn parse_plural(&mut self) -> Result<(), String> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before plural branches"));
        }
        self.skip_ws();
        if self.rest().starts_with("offset:") {
            self.pos += "offset:".len();
            self.skip_ws();
            let raw_num = self.read_token_until_ws_or_brace();
            raw_num
                .parse::<i64>()
                .map_err(|_| self.err(format!("invalid plural offset `{raw_num}`")))?;
            self.skip_ws();
        }

        let mut count = 0_usize;
        self.depth += 1;
        while !self.is_eof() && self.peek() != Some('}') {
            self.skip_ws();
            if self.peek() == Some('}') {
                break;
            }
            let selector = self.read_token_until_ws_or_brace();
            if selector.is_empty() {
                self.depth -= 1;
                return Err(self.err("expected plural branch selector"));
            }
            if let Some(exact) = selector.strip_prefix('=') {
                exact.parse::<i64>().map_err(|_| {
                    self.depth -= 1;
                    self.err(format!("invalid exact plural match `{selector}`"))
                })?;
            } else if !matches!(
                selector.as_str(),
                "zero" | "one" | "two" | "few" | "many" | "other"
            ) {
                self.depth -= 1;
                return Err(self.err(format!("invalid plural category `{selector}`")));
            }
            self.skip_ws();
            if self.bump() != Some('{') {
                self.depth -= 1;
                return Err(self.err(format!("expected '{{' after plural selector `{selector}`")));
            }
            if let Err(e) = self.parse_nodes(true, true) {
                self.depth -= 1;
                return Err(e);
            }
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated plural branch body"));
            }
            count += 1;
            self.skip_ws();
        }
        self.depth -= 1;
        if count == 0 {
            return Err(self.err("plural placeholder must declare at least one branch"));
        }
        self.expect_close_brace()
    }

    fn parse_select(&mut self, in_plural: bool) -> Result<(), String> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before select branches"));
        }
        self.skip_ws();

        let mut count = 0_usize;
        self.depth += 1;
        while !self.is_eof() && self.peek() != Some('}') {
            self.skip_ws();
            if self.peek() == Some('}') {
                break;
            }
            let key = self.read_token_until_ws_or_brace();
            if key.is_empty() {
                self.depth -= 1;
                return Err(self.err("expected select branch key"));
            }
            self.skip_ws();
            if self.bump() != Some('{') {
                self.depth -= 1;
                return Err(self.err(format!("expected '{{' after select key `{key}`")));
            }
            if let Err(e) = self.parse_nodes(true, in_plural) {
                self.depth -= 1;
                return Err(e);
            }
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated select branch body"));
            }
            count += 1;
            self.skip_ws();
        }
        self.depth -= 1;
        if count == 0 {
            return Err(self.err("select placeholder must declare at least one branch"));
        }
        self.expect_close_brace()
    }

    fn expect_close_brace(&mut self) -> Result<(), String> {
        self.skip_ws();
        if self.bump() == Some('}') {
            Ok(())
        } else {
            Err(self.err("expected '}'"))
        }
    }

    fn read_ident(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
                self.bump();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected identifier"));
        }
        Ok(self.src[start..self.pos].to_owned())
    }

    fn read_token_until_ws_or_brace(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '{' || ch == '}' {
                break;
            }
            self.bump();
        }
        self.src[start..self.pos].to_owned()
    }
}
