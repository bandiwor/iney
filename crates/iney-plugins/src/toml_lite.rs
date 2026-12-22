//! Minimal zero-dependency TOML parser supporting plugin manifests, `skin.toml`, and `icons.toml`.
//!
//! Supports tables (`[a.b]`), array-of-tables (`[[items]]`), strings (basic, literal, multiline),
//! integers, floats, booleans, inline arrays `[...]`, inline tables `{ k = v }`, and `# comments`.

use std::collections::BTreeMap;

/// Parsed TOML value node.
#[derive(Debug, Clone, PartialEq)]
pub enum TomlValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<Self>),
    Table(BTreeMap<String, Self>),
}

impl TomlValue {
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_table(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Table(m) => Some(m),
            _ => None,
        }
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.as_table()?.get(key)
    }

    /// Traverses a dotted path like `"surfaces.dark.modal"`.
    #[must_use]
    pub fn get_path(&self, dotted: &str) -> Option<&Self> {
        let mut cur = self;
        for seg in dotted.split('.') {
            cur = cur.get(seg)?;
        }
        Some(cur)
    }
}

/// Parses a TOML document into a root [`TomlValue::Table`].
pub fn parse_toml(src: &str) -> Result<TomlValue, String> {
    let mut root = BTreeMap::<String, TomlValue>::new();
    let mut current_path: Vec<PathStep> = Vec::new();

    let lines: Vec<&str> = src.lines().collect();
    let mut line_idx = 0_usize;

    while line_idx < lines.len() {
        let raw_line = lines[line_idx];
        let trimmed = strip_comment_outside_strings(raw_line).trim().to_owned();
        line_idx += 1;
        if trimmed.is_empty() {
            continue;
        }

        // [[array.of.tables]]
        if trimmed.starts_with("[[") && trimmed.ends_with("]]") {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            let keys = parse_key_path(inner)?;
            if keys.is_empty() {
                return Err(format!("line {line_idx}: empty array-of-tables header"));
            }
            let idx = ensure_array_table(&mut root, &keys)?;
            current_path = keys[..keys.len() - 1]
                .iter()
                .cloned()
                .map(PathStep::Key)
                .collect();
            current_path.push(PathStep::ArrayElem(keys[keys.len() - 1].clone(), idx));
            continue;
        }

        // [table.header]
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            let keys = parse_key_path(inner)?;
            if keys.is_empty() {
                return Err(format!("line {line_idx}: empty table header"));
            }
            ensure_table_path(&mut root, &keys)?;
            current_path = keys.into_iter().map(PathStep::Key).collect();
            continue;
        }

        // key = value (accumulate multi-line arrays / inline tables / multiline strings)
        let mut full_stmt = trimmed;
        while needs_continuation(&full_stmt) && line_idx < lines.len() {
            let next_part = strip_comment_outside_strings(lines[line_idx])
                .trim()
                .to_owned();
            line_idx += 1;
            if !next_part.is_empty() {
                full_stmt.push(' ');
                full_stmt.push_str(&next_part);
            }
        }

        let Some(eq_pos) = find_top_level_eq(&full_stmt) else {
            return Err(format!(
                "line {line_idx}: expected `key = value`, got `{full_stmt}`"
            ));
        };
        let key_part = full_stmt[..eq_pos].trim();
        let val_part = full_stmt[eq_pos + 1..].trim();
        let key_path = parse_key_path(key_part)?;
        if key_path.is_empty() {
            return Err(format!("line {line_idx}: empty key"));
        }
        let value = parse_value(val_part).map_err(|e| format!("line {line_idx}: {e}"))?;
        let target_table = resolve_table_mut(&mut root, &current_path)?;
        insert_nested(target_table, &key_path, value)?;
    }

    Ok(TomlValue::Table(root))
}

#[derive(Debug, Clone)]
enum PathStep {
    Key(String),
    ArrayElem(String, usize),
}

fn strip_comment_outside_strings(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_double = false;
    let mut in_single = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'#' => return &line[..i],
                _ => {}
            }
        }
        i += 1;
    }
    line
}

fn needs_continuation(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut brackets = 0_i32;
    let mut braces = 0_i32;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'[' => brackets += 1,
                b']' => brackets -= 1,
                b'{' => braces += 1,
                b'}' => braces -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    brackets > 0 || braces > 0
}

fn find_top_level_eq(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut in_double = false;
    let mut in_single = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'=' => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn parse_key_path(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let (s, next) = parse_quoted_str(raw, i)?;
            out.push(s);
            i = next;
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b'.' && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push(raw[start..i].to_owned());
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() {
            if bytes[i] == b'.' {
                i += 1;
            } else {
                return Err(format!("unexpected character in key `{raw}`"));
            }
        }
    }
    Ok(out)
}

fn parse_quoted_str(s: &str, start: usize) -> Result<(String, usize), String> {
    let bytes = s.as_bytes();
    let quote = bytes[start];
    if quote == b'\'' {
        let mut i = start + 1;
        while i < bytes.len() && bytes[i] != b'\'' {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(String::from("unterminated single-quoted string"));
        }
        return Ok((s[start + 1..i].to_owned(), i + 1));
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let ch = s[i..].chars().next().ok_or("eof")?;
        if ch == '"' {
            return Ok((out, i + 1));
        }
        if ch == '\\' {
            i += 1;
            let esc = s[i..].chars().next().ok_or("unterminated escape")?;
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
            i += esc.len_utf8();
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err(String::from("unterminated double-quoted string"))
}

fn parse_value(raw: &str) -> Result<TomlValue, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(String::from("empty value"));
    }
    if s.starts_with('"') || s.starts_with('\'') {
        let (v, end) = parse_quoted_str(s, 0)?;
        if !s[end..].trim().is_empty() {
            return Err(format!("trailing characters after string: `{}`", &s[end..]));
        }
        return Ok(TomlValue::Str(v));
    }
    if s == "true" {
        return Ok(TomlValue::Bool(true));
    }
    if s == "false" {
        return Ok(TomlValue::Bool(false));
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            return Ok(TomlValue::Array(Vec::new()));
        }
        let parts = split_top_level_commas(inner);
        let mut items = Vec::with_capacity(parts.len());
        for part in parts {
            let p = part.trim();
            if !p.is_empty() {
                items.push(parse_value(p)?);
            }
        }
        return Ok(TomlValue::Array(items));
    }
    if s.starts_with('{') && s.ends_with('}') {
        let inner = s[1..s.len() - 1].trim();
        let mut map = BTreeMap::new();
        if !inner.is_empty() {
            for part in split_top_level_commas(inner) {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let eq = find_top_level_eq(p)
                    .ok_or_else(|| format!("invalid inline table entry `{p}`"))?;
                let kp = parse_key_path(p[..eq].trim())?;
                let v = parse_value(p[eq + 1..].trim())?;
                insert_nested(&mut map, &kp, v)?;
            }
        }
        return Ok(TomlValue::Table(map));
    }
    let cleaned = s.replace('_', "");
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
        && let Ok(v) = i64::from_str_radix(hex, 16)
    {
        return Ok(TomlValue::Int(v));
    }
    if let Ok(iv) = cleaned.parse::<i64>() {
        return Ok(TomlValue::Int(iv));
    }
    if let Ok(fv) = cleaned.parse::<f64>() {
        return Ok(TomlValue::Float(fv));
    }
    Err(format!("invalid TOML value `{s}`"))
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut depth = 0_i32;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                b',' if depth == 0 => {
                    parts.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    parts.push(&s[start..]);
    parts
}

fn ensure_table_path(
    root: &mut BTreeMap<String, TomlValue>,
    keys: &[String],
) -> Result<(), String> {
    let mut cur = root;
    for k in keys {
        let entry = cur
            .entry(k.clone())
            .or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        match entry {
            TomlValue::Table(m) => cur = m,
            TomlValue::Array(arr) => {
                let Some(TomlValue::Table(m)) = arr.last_mut() else {
                    return Err(format!("key `{k}` is not a table"));
                };
                cur = m;
            }
            _ => return Err(format!("key `{k}` conflicts with non-table value")),
        }
    }
    Ok(())
}

fn ensure_array_table(
    root: &mut BTreeMap<String, TomlValue>,
    keys: &[String],
) -> Result<usize, String> {
    let mut cur = root;
    for k in &keys[..keys.len() - 1] {
        let entry = cur
            .entry(k.clone())
            .or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        match entry {
            TomlValue::Table(m) => cur = m,
            TomlValue::Array(arr) => {
                let Some(TomlValue::Table(m)) = arr.last_mut() else {
                    return Err(format!("key `{k}` is not a table"));
                };
                cur = m;
            }
            _ => return Err(format!("key `{k}` conflicts with non-table value")),
        }
    }
    let last = &keys[keys.len() - 1];
    let entry = cur
        .entry(last.clone())
        .or_insert_with(|| TomlValue::Array(Vec::new()));
    let TomlValue::Array(arr) = entry else {
        return Err(format!("key `{last}` is not an array of tables"));
    };
    arr.push(TomlValue::Table(BTreeMap::new()));
    Ok(arr.len() - 1)
}

fn resolve_table_mut<'a>(
    root: &'a mut BTreeMap<String, TomlValue>,
    path: &[PathStep],
) -> Result<&'a mut BTreeMap<String, TomlValue>, String> {
    let mut cur = root;
    for step in path {
        match step {
            PathStep::Key(k) => {
                let entry = cur
                    .entry(k.clone())
                    .or_insert_with(|| TomlValue::Table(BTreeMap::new()));
                match entry {
                    TomlValue::Table(m) => cur = m,
                    TomlValue::Array(arr) => {
                        let Some(TomlValue::Table(m)) = arr.last_mut() else {
                            return Err(format!("key `{k}` is not a table"));
                        };
                        cur = m;
                    }
                    _ => return Err(format!("key `{k}` is not a table")),
                }
            }
            PathStep::ArrayElem(k, idx) => {
                let Some(TomlValue::Array(arr)) = cur.get_mut(k) else {
                    return Err(format!("missing array table `{k}`"));
                };
                let Some(TomlValue::Table(m)) = arr.get_mut(*idx) else {
                    return Err(format!("invalid array table index `{k}[{idx}]`"));
                };
                cur = m;
            }
        }
    }
    Ok(cur)
}

fn insert_nested(
    table: &mut BTreeMap<String, TomlValue>,
    keys: &[String],
    value: TomlValue,
) -> Result<(), String> {
    let mut cur = table;
    for k in &keys[..keys.len() - 1] {
        let entry = cur
            .entry(k.clone())
            .or_insert_with(|| TomlValue::Table(BTreeMap::new()));
        let TomlValue::Table(m) = entry else {
            return Err(format!("dotted key `{k}` is not a table"));
        };
        cur = m;
    }
    cur.insert(keys[keys.len() - 1].clone(), value);
    Ok(())
}
