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

/// Security policy governing which external deep-link URI schemes and hosts are accepted by
/// [`crate::Router::open_url`] and [`crate::TypedRouter::open_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepLinkPolicy {
    /// Allowed URI schemes (case-insensitive, e.g. `["iney", "https"]`).
    /// When empty, explicit `scheme://` URIs are accepted except dangerous web-execution schemes
    /// (`javascript`, `vbscript`, `data`, `file`).
    pub allowed_schemes: Vec<String>,
    /// Allowed hosts for `http`/`https` deep links (case-insensitive, e.g. `["app.iney.dev"]`).
    /// When empty, any host is permitted for allowed `http`/`https` schemes.
    pub allowed_hosts: Vec<String>,
    /// Whether bare app-relative paths (e.g. `"/chat/42"`) without a URI scheme are accepted.
    pub allow_relative_paths: bool,
}

impl Default for DeepLinkPolicy {
    fn default() -> Self {
        Self {
            allowed_schemes: Vec::new(),
            allowed_hosts: Vec::new(),
            allow_relative_paths: true,
        }
    }
}

impl DeepLinkPolicy {
    /// Creates a strict allowlist policy permitting only the specified URI schemes
    /// (case-insensitive) and rejecting bare relative paths unless enabled via
    /// [`Self::allow_relative_paths`].
    pub fn allow_schemes<I, S>(schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            allowed_schemes: schemes.into_iter().map(Into::into).collect(),
            allowed_hosts: Vec::new(),
            allow_relative_paths: false,
        }
    }

    /// Restricts `http`/`https` deep links to the specified hosts (case-insensitive).
    pub fn with_allowed_hosts<I, S>(mut self, hosts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Configures whether bare app-relative paths (`"/settings"`) are allowed without a scheme.
    pub const fn allow_relative_paths(mut self, allow: bool) -> Self {
        self.allow_relative_paths = allow;
        self
    }

    /// Validates `uri` against this policy and returns the parsed [`RouteLocation`] if allowed.
    pub fn parse_allowed(&self, uri: &str) -> Option<RouteLocation> {
        let trimmed = uri.trim();
        if trimmed.is_empty() || trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
            return None;
        }
        if let Some((scheme, rest)) = split_leading_scheme(trimmed) {
            if self.allowed_schemes.is_empty() {
                if scheme.eq_ignore_ascii_case("javascript")
                    || scheme.eq_ignore_ascii_case("vbscript")
                    || scheme.eq_ignore_ascii_case("data")
                    || scheme.eq_ignore_ascii_case("file")
                {
                    return None;
                }
            } else if !self
                .allowed_schemes
                .iter()
                .any(|s| s.eq_ignore_ascii_case(scheme))
            {
                return None;
            }
            if (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                && !self.allowed_hosts.is_empty()
            {
                let authority = match rest.find(['/', '?', '#']) {
                    Some(idx) => &rest[..idx],
                    None => rest,
                };
                if authority.contains('@') {
                    return None;
                }
                let host = extract_authority_host(authority)?;
                if !self
                    .allowed_hosts
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(host))
                {
                    return None;
                }
            }
            return Some(RouteLocation::parse(trimmed));
        }

        // Reject opaque scheme URIs like `javascript:alert(1)` or `data:text/html,...`.
        let head = match trimmed.find(['/', '?', '#']) {
            Some(idx) => &trimmed[..idx],
            None => trimmed,
        };
        if head.contains(':') {
            return None;
        }
        if !self.allow_relative_paths {
            return None;
        }
        Some(RouteLocation::parse(trimmed))
    }
}

fn extract_authority_host(authority: &str) -> Option<&str> {
    if authority.is_empty() {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let end = after_open.find(']')?;
        let host = &after_open[..end];
        (!host.is_empty()).then_some(host)
    } else {
        let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
        (!host.is_empty()).then_some(host)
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
    ///
    /// Static segments are canonically percent-decoded at compile time so encoded patterns
    /// (e.g. `"/my%20notes"`) match both their own [`Self::as_str`] and decoded paths consistently.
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
                segments.push(Segment::Static(percent_decode(part, false)));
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
