//! Path pattern matching (`:param`, `*wildcard`), query string parsing, and deep-link URLs.

use std::fmt;
use std::str::FromStr;

/// Parsed query string parameters (`?tab=media&sort=desc`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueryParams {
    pairs: Vec<(String, String)>,
}

impl QueryParams {
    pub const fn new() -> Self {
        Self { pairs: Vec::new() }
    }

    /// Parses raw query string (with or without leading `?`), percent-decoding keys and values.
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.strip_prefix('?').unwrap_or(raw);
        if trimmed.is_empty() {
            return Self::new();
        }
        let mut pairs = Vec::new();
        for part in trimmed.split('&') {
            if part.is_empty() {
                continue;
            }
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            pairs.push((percent_decode(k, true), percent_decode(v, true)));
        }
        Self { pairs }
    }

    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some((_, existing)) = self.pairs.iter_mut().find(|(k, _)| k == &key) {
            *existing = value;
        } else {
            self.pairs.push((key, value));
        }
    }

    pub fn push(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.pairs.push((key.into(), value.into()));
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.pairs
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn get_parsed<T: FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Encodes query parameters as `k1=v1&k2=v2` (without leading `?`).
    pub fn encode(&self) -> String {
        let mut out = String::new();
        for (i, (k, v)) in self.pairs.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(&percent_encode(k));
            if !v.is_empty() {
                out.push('=');
                out.push_str(&percent_encode(v));
            }
        }
        out
    }
}

/// Extracted path parameters from matching a [`RoutePattern`] (e.g. `:chat_id` -> `"42"`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RouteParams {
    entries: Vec<(String, String)>,
}

impl RouteParams {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn get_parsed<T: FromStr>(&self, name: &str) -> Option<T> {
        self.get(name)?.parse().ok()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

/// Normalized route location (`path` + `query` + optional `#hash`), supporting deep-link URIs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLocation {
    pub path: String,
    pub query: QueryParams,
    pub hash: Option<String>,
}

impl RouteLocation {
    /// Parses a path (`"/chat/42?tab=media#bottom"`) or deep-link URI
    /// (`"iney://chat/42?tab=media"`, `"https://app.iney.dev/video/abc?t=30"`).
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();

        // Strip leading URI scheme + authority (`iney://chat/42` or `https://host/chat/42`).
        // Only recognize a valid RFC 3986 scheme at the very start (before `/`, `?`, or `#`)
        // so query values like `/preview?url=https://example.org/a` are never misparsed.
        let without_scheme = if let Some((scheme, rest)) = split_leading_scheme(trimmed) {
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                match rest.find(['/', '?', '#']) {
                    Some(idx) => &rest[idx..],
                    None => "/",
                }
            } else {
                rest
            }
        } else {
            trimmed
        };

        let (before_hash, hash) =
            without_scheme
                .split_once('#')
                .map_or((without_scheme, None), |(left, right)| {
                    let decoded = percent_decode(right, false);
                    (left, (!decoded.is_empty()).then_some(decoded))
                });

        let (raw_path, query) = before_hash
            .split_once('?')
            .map_or((before_hash, QueryParams::new()), |(left, right)| {
                (left, QueryParams::parse(right))
            });

        let path = normalize_path(raw_path);
        Self { path, query, hash }
    }

    pub fn new(path: impl AsRef<str>) -> Self {
        Self::parse(path.as_ref())
    }

    pub fn with_query(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.set(key, value);
        self
    }

    pub fn with_hash(mut self, hash: impl Into<String>) -> Self {
        let h = hash.into();
        self.hash = (!h.is_empty()).then_some(h);
        self
    }

    /// Serializes back to canonical URI form (`"/chat/42?tab=media#bottom"`).
    pub fn to_uri_string(&self) -> String {
        let mut out = self.path.clone();
        if !self.query.is_empty() {
            out.push('?');
            out.push_str(&self.query.encode());
        }
        if let Some(h) = &self.hash {
            out.push('#');
            out.push_str(&percent_encode(h));
        }
        out
    }
}

impl Default for RouteLocation {
    fn default() -> Self {
        Self {
            path: String::from("/"),
            query: QueryParams::new(),
            hash: None,
        }
    }
}

impl fmt::Display for RouteLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_uri_string())
    }
}

impl From<&str> for RouteLocation {
    fn from(s: &str) -> Self {
        Self::parse(s)
    }
}

impl From<String> for RouteLocation {
    fn from(s: String) -> Self {
        Self::parse(&s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Static(String),
    Param(String),
    Wildcard(String),
}

/// Pre-compiled route pattern supporting static segments, `:param`, and `*wildcard` catch-alls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePattern {
    raw: String,
    segments: Vec<Segment>,
    specificity: u32,
}

impl RoutePattern {
    /// Compiles a route pattern (e.g. `"/"`, `"/chat/:id"`, `"/files/*path"`).
    pub fn compile(pattern: &str) -> Self {
        let norm = normalize_path(pattern);
        let mut segments = Vec::new();
        let mut specificity = 0_u32;

        let mut has_wildcard = false;
        for part in norm.split('/').filter(|s| !s.is_empty()) {
            if let Some(name) = part.strip_prefix(':') {
                segments.push(Segment::Param(name.to_owned()));
                specificity += 10;
            } else if let Some(name) = part.strip_prefix('*') {
                segments.push(Segment::Wildcard(if name.is_empty() {
                    String::from("rest")
                } else {
                    name.to_owned()
                }));
                specificity += 1;
                has_wildcard = true;
                break;
            } else {
                segments.push(Segment::Static(part.to_owned()));
                specificity += 100;
            }
        }

        // Exact routes (including root `/`) outrank trailing `*wildcard` routes with an empty tail.
        if segments.is_empty() {
            specificity = 105;
        } else if !has_wildcard {
            specificity += 5;
        }

        Self {
            raw: norm,
            segments,
            specificity,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Higher score wins when multiple routes match (static > `:param` > `*wildcard`).
    pub const fn specificity(&self) -> u32 {
        self.specificity
    }

    /// Attempts to match a normalized path, returning extracted [`RouteParams`] on match.
    pub fn matches(&self, path: &str) -> Option<RouteParams> {
        let norm = normalize_path(path);
        let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
        let mut params = RouteParams::new();

        for (idx, seg) in self.segments.iter().enumerate() {
            match seg {
                Segment::Static(expected) => {
                    let actual = *parts.get(idx)?;
                    if percent_decode(actual, false) != *expected {
                        return None;
                    }
                }
                Segment::Param(name) => {
                    let actual = *parts.get(idx)?;
                    params
                        .entries
                        .push((name.clone(), percent_decode(actual, false)));
                }
                Segment::Wildcard(name) => {
                    let rest = if idx < parts.len() {
                        parts[idx..]
                            .iter()
                            .map(|p| percent_decode(p, false))
                            .collect::<Vec<_>>()
                            .join("/")
                    } else {
                        String::new()
                    };
                    params.entries.push((name.clone(), rest));
                    return Some(params);
                }
            }
        }

        if parts.len() == self.segments.len() {
            Some(params)
        } else {
            None
        }
    }
}

fn split_leading_scheme(s: &str) -> Option<(&str, &str)> {
    let sep = s.find("://")?;
    let scheme = &s[..sep];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some((scheme, &s[sep + 3..]))
}

/// Normalizes a route path: ensures leading `/`, collapses duplicate `//`, removes trailing `/` (except `/`).
pub fn normalize_path(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        String::from("/")
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn percent_decode(s: &str, plus_as_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0_usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
