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

mod args;
mod eval;
mod parser;

use std::fmt;
use std::num::NonZeroU32;

use crate::format::RelativeStyle;
use crate::locale::LocaleId;
use crate::plural::{CustomPluralFn, PluralCategory, PluralKind};

pub use args::{ArgValue, Args};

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

/// Compact 0-based branch index stored as `idx + 1` in `NonZeroU32` so `Option<BranchIndex>` is
/// 4 bytes instead of `Option<usize>`'s 16 bytes (shrinking [`MessageNode`] from `104 B` to `88 B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BranchIndex(NonZeroU32);

impl BranchIndex {
    #[inline]
    pub const fn new(index: usize) -> Option<Self> {
        if index >= u32::MAX as usize {
            return None;
        }
        match NonZeroU32::new((index as u32) + 1) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    #[inline]
    pub const fn get(self) -> usize {
        (self.0.get() - 1) as usize
    }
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
        fallback_idx: Option<BranchIndex>,
    },
    Select {
        var: String,
        branches: Vec<(String, Vec<Self>)>,
        fallback_idx: Option<BranchIndex>,
    },
}

const _: () = {
    assert!(size_of::<Option<BranchIndex>>() == 4);
    assert!(size_of::<MessageNode>() == 88);
};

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

impl MessageTemplate {
    /// Compiles a message pattern string into a reusable AST while enforcing defensive size,
    /// nesting-depth, and node-count budgets.
    pub fn parse(source: &str) -> Result<Self, MessageParseError> {
        let nodes = parser::parse_template_nodes(source)?;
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
        eval::eval_nodes(&self.nodes, ctx, args, None, 0, &mut out);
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
