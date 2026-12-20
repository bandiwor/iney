//! Pre-compiled ICU-inspired message AST, parser, typed argument bag, and zero-reparse formatter.
//!
//! Supported syntax:
//! - Simple interpolation: `"Hello, {name}!"`
//! - Formatted placeholders: `"{count, number}"`, `"{ratio, percent}"`, `"{price, currency, USD}"`,
//!   `"{size, bytes}"`, `"{age, relative}"`
//! - Cardinal plurals (with exact matches `=0`, `offset:N`, and `#` substitution):
//!   `"{count, plural, =0 {Нет файлов} one {# файл} few {# файла} many {# файлов} other {# файла}}"`
//! - Ordinal plurals:
//!   `"{rank, selectordinal, one {#st} two {#nd} few {#rd} other {#th}}"`
//! - Select / enum / gender branching (arbitrarily nested!):
//!   `"{gender, select, male {Он ответил} female {Она ответила} other {Ответили}}"`
//! - Shared term references (Fluent-style): `"Welcome to {@app_name}!"`
//! - Escaped braces: `"{{literal}}"` or `"\{literal\}"`

use std::borrow::Cow;
use std::fmt;

use crate::format::{
    RelativeStyle, format_bytes, format_currency, format_float, format_int, format_percent,
    format_relative_time,
};
use crate::locale::LocaleId;
use crate::plural::{
    CustomPluralFn, PluralCategory, PluralKind, PluralOperands, select_cardinal, select_ordinal,
};

/// Typed interpolation argument passed when formatting a localized message.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgValue<'a> {
    Str(Cow<'a, str>),
    Int(i64),
    Uint(u64),
    Float(f64),
    Bool(bool),
}

impl ArgValue<'_> {
    pub fn as_str(&self) -> Cow<'_, str> {
        match self {
            Self::Str(s) => Cow::Borrowed(s.as_ref()),
            Self::Int(v) => Cow::Owned(v.to_string()),
            Self::Uint(v) => Cow::Owned(v.to_string()),
            Self::Float(v) => Cow::Owned(v.to_string()),
            Self::Bool(v) => Cow::Borrowed(if *v { "true" } else { "false" }),
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Uint(v) => i64::try_from(*v).ok(),
            Self::Float(v) if v.is_finite() => Some(*v as i64),
            Self::Str(s) => s.trim().parse::<i64>().ok(),
            Self::Float(_) | Self::Bool(_) => None,
        }
    }

    /// Returns an exact integer value only when the argument has zero fractional part
    /// (used for ICU exact `=N` plural matching so `0.5` never matches `=0`).
    pub fn as_exact_i64(&self) -> Option<i64> {
        const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
        match self {
            Self::Int(v) => Some(*v),
            Self::Uint(v) => i64::try_from(*v).ok(),
            Self::Float(v)
                if v.is_finite()
                    && v.fract() == 0.0
                    && *v >= i64::MIN as f64
                    && *v < TWO_POW_63 =>
            {
                Some(*v as i64)
            }
            Self::Str(s) => {
                let trimmed = s.trim();
                if let Ok(iv) = trimmed.parse::<i64>() {
                    Some(iv)
                } else if let Ok(fv) = trimmed.parse::<f64>()
                    && fv.is_finite()
                    && fv.fract() == 0.0
                    && fv >= i64::MIN as f64
                    && fv < TWO_POW_63
                {
                    Some(fv as i64)
                } else {
                    None
                }
            }
            Self::Float(_) | Self::Bool(_) => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(v) => Some(*v),
            Self::Int(v) if *v >= 0 => Some(*v as u64),
            Self::Float(v) if v.is_finite() && *v >= 0.0 => Some(*v as u64),
            Self::Str(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Uint(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            Self::Str(s) => s.trim().parse::<f64>().ok(),
            Self::Bool(_) => None,
        }
    }

    pub fn to_plural_operands(&self) -> PluralOperands {
        match self {
            Self::Int(v) => PluralOperands::from_i64(*v),
            Self::Uint(v) => PluralOperands::from_u64(*v),
            Self::Float(v) => PluralOperands::from_f64(*v),
            Self::Str(s) => {
                PluralOperands::from_decimal_str(s).unwrap_or_else(|| PluralOperands::from_u64(0))
            }
            Self::Bool(b) => PluralOperands::from_u64(u64::from(*b)),
        }
    }
}

impl<'a> From<&'a str> for ArgValue<'a> {
    fn from(v: &'a str) -> Self {
        Self::Str(Cow::Borrowed(v))
    }
}

impl<'a> From<&'a String> for ArgValue<'a> {
    fn from(v: &'a String) -> Self {
        Self::Str(Cow::Borrowed(v.as_str()))
    }
}

impl From<String> for ArgValue<'_> {
    fn from(v: String) -> Self {
        Self::Str(Cow::Owned(v))
    }
}

impl<'a> From<Cow<'a, str>> for ArgValue<'a> {
    fn from(v: Cow<'a, str>) -> Self {
        Self::Str(v)
    }
}

impl From<i32> for ArgValue<'_> {
    fn from(v: i32) -> Self {
        Self::Int(i64::from(v))
    }
}

impl From<i64> for ArgValue<'_> {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<isize> for ArgValue<'_> {
    fn from(v: isize) -> Self {
        Self::Int(v as i64)
    }
}

impl From<u32> for ArgValue<'_> {
    fn from(v: u32) -> Self {
        Self::Uint(u64::from(v))
    }
}

impl From<u64> for ArgValue<'_> {
    fn from(v: u64) -> Self {
        Self::Uint(v)
    }
}

impl From<usize> for ArgValue<'_> {
    fn from(v: usize) -> Self {
        Self::Uint(v as u64)
    }
}

impl From<f32> for ArgValue<'_> {
    fn from(v: f32) -> Self {
        Self::Float(f64::from(v))
    }
}

impl From<f64> for ArgValue<'_> {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl From<bool> for ArgValue<'_> {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

/// Compact named argument list for message formatting (zero hashing overhead).
#[derive(Debug, Clone, Default)]
pub struct Args<'a> {
    entries: Vec<(&'a str, ArgValue<'a>)>,
}

impl<'a> Args<'a> {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
        }
    }

    pub fn with(mut self, key: &'a str, value: impl Into<ArgValue<'a>>) -> Self {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: &'a str, value: impl Into<ArgValue<'a>>) {
        let val = value.into();
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            *existing = val;
        } else {
            self.entries.push((key, val));
        }
    }

    pub fn get(&self, key: &str) -> Option<&ArgValue<'a>> {
        self.entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Ergonomic macro for constructing [`Args`] cleanly:
/// `i18n_args!("name" => "Кира", "count" => 5)`.
#[macro_export]
macro_rules! i18n_args {
    () => {
        $crate::Args::new()
    };
    ($($k:expr => $v:expr),+ $(,)?) => {{
        let mut _args = $crate::Args::new();
        $(
            _args.set($k, $v);
        )+
        _args
    }};
}

/// Formatting specifier for a simple placeholder (`{val, number}`, `{price, currency, EUR}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarFormat {
    Plain,
    Number,
    Percent,
    Bytes,
    Currency(String),
    Relative(RelativeStyle),
}

/// Compiled node inside a [`MessageTemplate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageNode {
    Literal(String),
    Var {
        name: String,
        format: VarFormat,
    },
    TermRef(String),
    Hash,
    Plural {
        var: String,
        kind: PluralKind,
        offset: i64,
        exact: Vec<(i64, Vec<Self>)>,
        branches: Vec<(PluralCategory, Vec<Self>)>,
        fallback_idx: Option<usize>,
    },
    Select {
        var: String,
        branches: Vec<(String, Vec<Self>)>,
        fallback_idx: Option<usize>,
    },
}

/// Syntax error produced while compiling a message template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageParseError {
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for MessageParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "message syntax error at byte {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for MessageParseError {}

/// Pre-compiled localization message template (parsed once, formatted repeatedly at O(nodes)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageTemplate {
    nodes: Vec<MessageNode>,
    has_dynamic: bool,
}

/// Callback resolving `@term` references during message formatting.
pub type TermResolver<'a> = &'a dyn Fn(&str) -> Option<&'a MessageTemplate>;

/// Runtime evaluation options passed to [`MessageTemplate::format`].
pub struct FormatContext<'a> {
    pub locale: &'a LocaleId,
    pub bidi_isolate: bool,
    pub custom_cardinal: Option<&'a CustomPluralFn>,
    pub custom_ordinal: Option<&'a CustomPluralFn>,
    pub term_resolver: Option<TermResolver<'a>>,
}

impl fmt::Debug for FormatContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormatContext")
            .field("locale", self.locale)
            .field("bidi_isolate", &self.bidi_isolate)
            .finish_non_exhaustive()
    }
}

const MAX_TEMPLATE_BYTES: usize = 64 * 1024;
const MAX_AST_DEPTH: usize = 16;
const MAX_AST_NODES: usize = 4_096;

impl MessageTemplate {
    /// Compiles a message pattern string into a reusable AST while enforcing defensive size,
    /// nesting-depth, and node-count budgets.
    pub fn parse(source: &str) -> Result<Self, MessageParseError> {
        if source.len() > MAX_TEMPLATE_BYTES {
            return Err(MessageParseError {
                offset: MAX_TEMPLATE_BYTES,
                message: format!(
                    "message template exceeds maximum length ({} > {MAX_TEMPLATE_BYTES} bytes)",
                    source.len()
                ),
            });
        }
        let mut parser = Parser::new(source);
        let nodes = parser.parse_nodes(false, false)?;
        if !parser.is_eof() {
            return Err(parser.err("unexpected closing '}'"));
        }
        let has_dynamic = nodes.iter().any(|n| !matches!(n, MessageNode::Literal(_)));
        Ok(Self { nodes, has_dynamic })
    }

    /// Creates a plain literal template without parsing braces.
    pub fn literal(text: impl Into<String>) -> Self {
        Self {
            nodes: vec![MessageNode::Literal(text.into())],
            has_dynamic: false,
        }
    }

    /// Fast path: if the template is a pure static literal, returns it with zero allocation.
    pub fn as_static_str(&self) -> Option<&str> {
        if !self.has_dynamic {
            if let [MessageNode::Literal(s)] = self.nodes.as_slice() {
                return Some(s.as_str());
            }
            if self.nodes.is_empty() {
                return Some("");
            }
        }
        None
    }

    /// Returns a sorted deduplicated list of variable placeholder names referenced by this template.
    pub fn referenced_vars(&self) -> Vec<String> {
        let mut vars = Vec::new();
        collect_vars(&self.nodes, &mut vars);
        vars.sort();
        vars.dedup();
        vars
    }

    /// Formats the compiled template into a `String`.
    pub fn format(&self, ctx: &FormatContext<'_>, args: &Args<'_>) -> String {
        if let Some(static_str) = self.as_static_str() {
            return static_str.to_owned();
        }
        let mut out = String::with_capacity(32);
        eval_nodes(&self.nodes, ctx, args, None, 0, &mut out);
        out
    }
}

fn collect_vars(nodes: &[MessageNode], out: &mut Vec<String>) {
    for node in nodes {
        match node {
            MessageNode::Var { name, .. } => out.push(name.clone()),
            MessageNode::Plural {
                var,
                exact,
                branches,
                ..
            } => {
                out.push(var.clone());
                for (_, body) in exact {
                    collect_vars(body, out);
                }
                for (_, body) in branches {
                    collect_vars(body, out);
                }
            }
            MessageNode::Select { var, branches, .. } => {
                out.push(var.clone());
                for (_, body) in branches {
                    collect_vars(body, out);
                }
            }
            MessageNode::Literal(_) | MessageNode::TermRef(_) | MessageNode::Hash => {}
        }
    }
}

const MAX_TERM_DEPTH: usize = 8;

fn eval_nodes(
    nodes: &[MessageNode],
    ctx: &FormatContext<'_>,
    args: &Args<'_>,
    plural_hash: Option<&str>,
    depth: usize,
    out: &mut String,
) {
    let isolate = ctx.bidi_isolate && ctx.locale.is_rtl();
    for node in nodes {
        match node {
            MessageNode::Literal(s) => out.push_str(s),
            MessageNode::Hash => {
                if let Some(h) = plural_hash {
                    push_maybe_isolated(out, h, isolate);
                } else {
                    out.push('#');
                }
            }
            MessageNode::TermRef(term_key) => {
                if depth < MAX_TERM_DEPTH
                    && let Some(resolver) = ctx.term_resolver
                    && let Some(term_tpl) = resolver(term_key)
                {
                    eval_nodes(&term_tpl.nodes, ctx, args, plural_hash, depth + 1, out);
                } else {
                    out.push('{');
                    out.push('@');
                    out.push_str(term_key);
                    out.push('}');
                }
            }
            MessageNode::Var { name, format } => {
                if let Some(val) = args.get(name) {
                    let formatted = format_arg(ctx.locale, val, format);
                    push_maybe_isolated(out, &formatted, isolate);
                } else {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            }
            MessageNode::Plural {
                var,
                kind,
                offset,
                exact,
                branches,
                fallback_idx,
            } => {
                let raw_val = args.get(var);
                let exact_int = raw_val.and_then(ArgValue::as_exact_i64);

                // Exact value match (`=0`, `=1`, ...) checks the ORIGINAL value before `offset`.
                if let Some(ev) = exact_int
                    && let Some((_, body)) = exact.iter().find(|(k, _)| *k == ev)
                {
                    let hash_str = format_int(ctx.locale, ev.saturating_sub(*offset));
                    eval_nodes(body, ctx, args, Some(&hash_str), depth, out);
                    continue;
                }

                // Adjusted numeric value for CLDR category selection & `#` substitution.
                let (operands, hash_str) = match raw_val {
                    Some(ArgValue::Int(v)) => {
                        let adj = v.saturating_sub(*offset);
                        (PluralOperands::from_i64(adj), format_int(ctx.locale, adj))
                    }
                    Some(ArgValue::Uint(v)) if *offset == 0 => {
                        let op = PluralOperands::from_u64(*v);
                        let s = i64::try_from(*v)
                            .map_or_else(|_| v.to_string(), |iv| format_int(ctx.locale, iv));
                        (op, s)
                    }
                    Some(val) => {
                        let adj = val.as_f64().unwrap_or(0.0) - *offset as f64;
                        let op = if *offset == 0 {
                            val.to_plural_operands()
                        } else {
                            PluralOperands::from_f64(adj)
                        };
                        let s = if adj.fract() == 0.0 && adj.abs() <= i64::MAX as f64 {
                            format_int(ctx.locale, adj as i64)
                        } else {
                            format_float(ctx.locale, adj, 0, 4)
                        };
                        (op, s)
                    }
                    None => (PluralOperands::from_u64(0), format_int(ctx.locale, 0)),
                };

                let cat = match kind {
                    PluralKind::Cardinal => ctx
                        .custom_cardinal
                        .map_or_else(|| select_cardinal(ctx.locale, operands), |f| f(operands)),
                    PluralKind::Ordinal => ctx
                        .custom_ordinal
                        .map_or_else(|| select_ordinal(ctx.locale, operands), |f| f(operands)),
                };

                let chosen = branches
                    .iter()
                    .find(|(c, _)| *c == cat)
                    .or_else(|| fallback_idx.and_then(|idx| branches.get(idx)))
                    .map_or(&[][..], |(_, body)| body.as_slice());
                eval_nodes(chosen, ctx, args, Some(&hash_str), depth, out);
            }
            MessageNode::Select {
                var,
                branches,
                fallback_idx,
            } => {
                let key = args
                    .get(var)
                    .map_or(Cow::Borrowed("other"), ArgValue::as_str);
                let chosen = branches
                    .iter()
                    .find(|(k, _)| k == key.as_ref())
                    .or_else(|| fallback_idx.and_then(|idx| branches.get(idx)))
                    .map_or(&[][..], |(_, body)| body.as_slice());
                eval_nodes(chosen, ctx, args, plural_hash, depth, out);
            }
        }
    }
}

fn push_maybe_isolated(out: &mut String, s: &str, isolate: bool) {
    if isolate {
        out.push('\u{2068}'); // Unicode FSI (First Strong Isolate)
        out.push_str(s);
        out.push('\u{2069}'); // Unicode PDI (Pop Directional Isolate)
    } else {
        out.push_str(s);
    }
}

fn format_arg<'a>(locale: &LocaleId, val: &'a ArgValue<'a>, fmt: &VarFormat) -> Cow<'a, str> {
    match fmt {
        VarFormat::Plain => match val {
            ArgValue::Str(s) => Cow::Borrowed(s.as_ref()),
            ArgValue::Int(v) => Cow::Owned(format_int(locale, *v)),
            ArgValue::Uint(v) => Cow::Owned(
                i64::try_from(*v).map_or_else(|_| v.to_string(), |iv| format_int(locale, iv)),
            ),
            ArgValue::Float(v) => Cow::Owned(format_float(locale, *v, 0, 4)),
            ArgValue::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
        },
        VarFormat::Number => match val {
            ArgValue::Int(v) => Cow::Owned(format_int(locale, *v)),
            ArgValue::Uint(v) => Cow::Owned(
                i64::try_from(*v).map_or_else(|_| v.to_string(), |iv| format_int(locale, iv)),
            ),
            _ => val.as_f64().map_or_else(
                || val.as_str(),
                |f| Cow::Owned(format_float(locale, f, 0, 4)),
            ),
        },
        VarFormat::Percent => val.as_f64().map_or_else(
            || val.as_str(),
            |r| Cow::Owned(format_percent(locale, r, 1)),
        ),
        VarFormat::Bytes => val
            .as_u64()
            .map_or_else(|| val.as_str(), |b| Cow::Owned(format_bytes(locale, b))),
        VarFormat::Currency(code) => val.as_f64().map_or_else(
            || val.as_str(),
            |amt| Cow::Owned(format_currency(locale, amt, code)),
        ),
        VarFormat::Relative(style) => val.as_i64().map_or_else(
            || val.as_str(),
            |secs| Cow::Owned(format_relative_time(locale, secs, *style)),
        ),
    }
}

// ---- Recursive-descent Message Parser ----

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    node_count: usize,
}

impl<'a> Parser<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
            node_count: 0,
        }
    }

    fn count_node(&mut self) -> Result<(), MessageParseError> {
        self.node_count += 1;
        if self.node_count > MAX_AST_NODES {
            return Err(self.err(format!(
                "message template exceeds maximum AST node budget ({MAX_AST_NODES})"
            )));
        }
        Ok(())
    }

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

    fn err(&self, msg: impl Into<String>) -> MessageParseError {
        MessageParseError {
            offset: self.pos,
            message: msg.into(),
        }
    }

    fn parse_nodes(
        &mut self,
        stop_at_brace: bool,
        in_plural: bool,
    ) -> Result<Vec<MessageNode>, MessageParseError> {
        let mut nodes = Vec::new();
        let mut lit = String::new();

        let flush_lit = |buf: &mut String, out: &mut Vec<MessageNode>| {
            if !buf.is_empty() {
                out.push(MessageNode::Literal(std::mem::take(buf)));
            }
        };

        while let Some(ch) = self.peek() {
            match ch {
                '\\' => {
                    self.bump();
                    if let Some(esc) = self.bump() {
                        lit.push(esc);
                    } else {
                        lit.push('\\');
                    }
                }
                '{' => {
                    // `{{` escapes a literal `{`.
                    if self.rest().starts_with("{{") {
                        self.pos += 2;
                        lit.push('{');
                        continue;
                    }
                    if !lit.is_empty() {
                        self.count_node()?;
                        flush_lit(&mut lit, &mut nodes);
                    }
                    let node = self.parse_placeholder(in_plural)?;
                    self.count_node()?;
                    nodes.push(node);
                }
                '}' => {
                    if !stop_at_brace && self.rest().starts_with("}}") {
                        self.pos += 2;
                        lit.push('}');
                        continue;
                    }
                    if stop_at_brace {
                        break;
                    }
                    return Err(self.err("unmatched closing '}'"));
                }
                '#' if in_plural => {
                    if !lit.is_empty() {
                        self.count_node()?;
                        flush_lit(&mut lit, &mut nodes);
                    }
                    self.bump();
                    self.count_node()?;
                    nodes.push(MessageNode::Hash);
                }
                _ => {
                    self.bump();
                    lit.push(ch);
                }
            }
        }

        if !lit.is_empty() {
            self.count_node()?;
            flush_lit(&mut lit, &mut nodes);
        }
        Ok(nodes)
    }

    fn parse_placeholder(&mut self, in_plural: bool) -> Result<MessageNode, MessageParseError> {
        // Consume `{`.
        self.bump();
        self.skip_ws();

        // Term reference: `{@app_name}`
        if self.peek() == Some('@') {
            self.bump();
            let term = self.read_ident()?;
            self.skip_ws();
            if self.bump() != Some('}') {
                return Err(self.err("expected '}' after term reference"));
            }
            return Ok(MessageNode::TermRef(term));
        }

        let name = self.read_ident()?;
        self.skip_ws();

        match self.peek() {
            Some('}') => {
                self.bump();
                Ok(MessageNode::Var {
                    name,
                    format: VarFormat::Plain,
                })
            }
            Some(',') => {
                self.bump();
                self.skip_ws();
                let kind = self.read_ident()?;
                self.skip_ws();

                match kind.as_str() {
                    "number" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Number,
                        })
                    }
                    "percent" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Percent,
                        })
                    }
                    "bytes" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Bytes,
                        })
                    }
                    "relative" => {
                        let style = if self.peek() == Some(',') {
                            self.bump();
                            self.skip_ws();
                            let s = self.read_ident()?;
                            self.skip_ws();
                            if s.eq_ignore_ascii_case("short") {
                                RelativeStyle::Short
                            } else {
                                RelativeStyle::Long
                            }
                        } else {
                            RelativeStyle::Long
                        };
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Relative(style),
                        })
                    }
                    "currency" => {
                        let code = if self.peek() == Some(',') {
                            self.bump();
                            self.skip_ws();
                            let c = self.read_ident()?;
                            self.skip_ws();
                            c
                        } else {
                            String::from("USD")
                        };
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Currency(code),
                        })
                    }
                    "plural" => self.parse_plural(name, PluralKind::Cardinal),
                    "selectordinal" => self.parse_plural(name, PluralKind::Ordinal),
                    "select" => self.parse_select(name, in_plural),
                    other => Err(self.err(format!("unknown placeholder formatter `{other}`"))),
                }
            }
            _ => Err(self.err("expected '}' or ',' in placeholder")),
        }
    }

    fn parse_plural(
        &mut self,
        var: String,
        kind: PluralKind,
    ) -> Result<MessageNode, MessageParseError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before plural branches"));
        }
        self.skip_ws();

        let mut offset = 0_i64;
        if self.rest().starts_with("offset:") {
            self.pos += "offset:".len();
            self.skip_ws();
            let raw_num = self.read_token_until_ws_or_brace();
            offset = raw_num
                .parse::<i64>()
                .map_err(|_| self.err(format!("invalid plural offset `{raw_num}`")))?;
            self.skip_ws();
        }

        let mut exact = Vec::new();
        let mut branches = Vec::new();
        let mut fallback_idx = None;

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
            self.skip_ws();
            if self.bump() != Some('{') {
                self.depth -= 1;
                return Err(self.err(format!("expected '{{' after plural selector `{selector}`")));
            }
            let body = match self.parse_nodes(true, true) {
                Ok(b) => b,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated plural branch body"));
            }
            self.skip_ws();

            if let Some(exact_str) = selector.strip_prefix('=') {
                let n = exact_str.parse::<i64>().map_err(|_| {
                    self.depth -= 1;
                    self.err(format!("invalid exact plural match `{selector}`"))
                })?;
                exact.push((n, body));
            } else if let Some(cat) = PluralCategory::parse(&selector) {
                if cat == PluralCategory::Other {
                    fallback_idx = Some(branches.len());
                }
                branches.push((cat, body));
            } else {
                self.depth -= 1;
                return Err(self.err(format!("invalid plural category `{selector}`")));
            }
        }
        self.depth -= 1;

        self.expect_close_brace()?;
        let fallback_idx = fallback_idx.or_else(|| branches.len().checked_sub(1));

        Ok(MessageNode::Plural {
            var,
            kind,
            offset,
            exact,
            branches,
            fallback_idx,
        })
    }

    fn parse_select(
        &mut self,
        var: String,
        in_plural: bool,
    ) -> Result<MessageNode, MessageParseError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before select branches"));
        }
        self.skip_ws();

        let mut branches = Vec::new();
        let mut fallback_idx = None;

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
            let body = match self.parse_nodes(true, in_plural) {
                Ok(b) => b,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated select branch body"));
            }
            self.skip_ws();

            if key == "other" {
                fallback_idx = Some(branches.len());
            }
            branches.push((key, body));
        }
        self.depth -= 1;

        self.expect_close_brace()?;
        let fallback_idx = fallback_idx.or_else(|| branches.len().checked_sub(1));

        Ok(MessageNode::Select {
            var,
            branches,
            fallback_idx,
        })
    }

    fn expect_close_brace(&mut self) -> Result<(), MessageParseError> {
        self.skip_ws();
        if self.bump() == Some('}') {
            Ok(())
        } else {
            Err(self.err("expected closing '}'"))
        }
    }

    fn read_ident(&mut self) -> Result<String, MessageParseError> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                self.pos += ch.len_utf8();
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
            self.pos += ch.len_utf8();
        }
        self.src[start..self.pos].to_owned()
    }
}
