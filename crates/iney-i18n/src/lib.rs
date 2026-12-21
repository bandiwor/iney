//! `iney-i18n` — fast, zero-external-dependency, reactive-first internationalization for `iney`.
//!
//! # Capabilities
//! - **BCP 47 Locale Engine** ([`LocaleId`], [`TextDirection`], [`negotiate_locale`]):
//!   canonical parsing (BCP 47 + POSIX), automatic fallback chains, OS locale detection,
//!   and automatic LTR/RTL direction inference.
//! - **Unicode CLDR Pluralization** ([`PluralCategory`], [`PluralOperands`], [`select_cardinal`],
//!   [`select_ordinal`]): accurate cardinal & ordinal rules for East/West/South Slavic (`ru`, `uk`,
//!   `pl`, `cs`, `sr`, ...), Arabic (all 6 categories), Hebrew, Romance, Germanic, Baltic, Celtic,
//!   and East Asian languages, plus custom rule hooks.
//! - **Pre-compiled ICU/Fluent-style Message Engine** ([`MessageTemplate`], [`Args`], [`i18n_args!`]):
//!   arbitrary nested `plural` / `selectordinal` / `select`, exact matches (`=0`), `offset:N`,
//!   `#` substitution, typed formatters (`number`, `percent`, `currency`, `bytes`, `relative`),
//!   shared `@term` references, and optional `BiDi` isolation (`FSI`/`PDI`) in RTL locales.
//! - **Locale-Aware Formatters** ([`format_int`], [`format_float`], [`format_percent`],
//!   [`format_currency`], [`format_bytes`], [`format_list`], [`format_relative_time`]).
//! - **Zero-Dep Loaders & QA Tools** ([`Catalog`], [`MessageBundle`], [`AuditReport`],
//!   [`pseudo_localize`]): nested JSON & Fluent/INI loaders, hot-reloading, missing-key policies,
//!   and CI translation completeness/placeholder auditing.
//! - **Fine-Grained Reactive Integration** (`feature = "reactive"`, enabled by default):
//!   [`I18n`] & [`ScopedI18n`] powered by `iney-reactive` signals for instant live locale switching.

pub mod catalog;
pub mod format;
pub mod locale;
pub mod message;
pub mod parser;
pub mod plural;
#[cfg(feature = "reactive")]
pub mod reactive;
#[cfg(test)]
mod tests;

pub use catalog::{
    AuditReport, Catalog, I18nError, LocaleAudit, MessageBundle, MessageCompileError,
    MissingKeyCallback, MissingKeyPolicy, SharedCatalog, pseudo_localize,
};
pub use format::{
    ListStyle, NumberSymbols, RelativeStyle, format_bytes, format_currency, format_float,
    format_int, format_list, format_percent, format_relative_time,
};
pub use locale::{LocaleId, LocaleParseError, TextDirection, negotiate_locale};
pub use message::{
    ArgValue, Args, BranchIndex, FormatContext, MessageNode, MessageParseError, MessageTemplate,
    TermResolver, VarFormat,
};
pub use parser::{ResourceParseError, parse_json_messages, parse_kv_messages};
pub use plural::{
    CustomPluralFn, PluralCategory, PluralKind, PluralOperands, select_cardinal, select_ordinal,
};
#[cfg(feature = "reactive")]
pub use reactive::{I18n, ScopedI18n};
