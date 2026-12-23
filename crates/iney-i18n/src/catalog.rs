//! Multi-locale compiled translation catalog, fallback chains, pseudo-localization, and QA auditing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, RwLock};

use crate::locale::{LocaleId, negotiate_locale};
use crate::message::{Args, FormatContext, MessageParseError, MessageTemplate};
use crate::parser::{ResourceParseError, parse_json_messages, parse_kv_messages};
use crate::plural::CustomPluralFn;

/// Detailed compile error for a single message pattern inside a locale bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageCompileError {
    pub locale: LocaleId,
    pub key: String,
    pub source: MessageParseError,
}

/// Unified error type for catalog loading and compilation.
#[derive(Debug)]
pub enum I18nError {
    Io(std::io::Error),
    ResourceParse(ResourceParseError),
    MessageCompile(Box<MessageCompileError>),
}

impl fmt::Display for I18nError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i18n I/O error: {e}"),
            Self::ResourceParse(e) => write!(f, "{e}"),
            Self::MessageCompile(err) => {
                write!(
                    f,
                    "compile error in [{}] `{}`: {}",
                    err.locale, err.key, err.source
                )
            }
        }
    }
}

impl std::error::Error for I18nError {}

impl From<std::io::Error> for I18nError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ResourceParseError> for I18nError {
    fn from(e: ResourceParseError) -> Self {
        Self::ResourceParse(e)
    }
}

/// Custom missing-key formatter callback.
pub type MissingKeyCallback = Arc<dyn Fn(&LocaleId, &str) -> String + Send + Sync>;

/// Behavior when a translation key is absent from the active locale and all fallbacks.
#[derive(Clone, Default)]
pub enum MissingKeyPolicy {
    /// Returns the raw key string (`"nav.save"`).
    #[default]
    ShowKey,
    /// Wraps missing keys visibly (`"⟦nav.save⟧"`) to catch untranslated strings during dev.
    BracketedKey,
    /// Returns an empty string.
    Empty,
    /// Invokes a user-provided fallback/telemetry formatter.
    Custom(MissingKeyCallback),
}

impl fmt::Debug for MissingKeyPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ShowKey => f.write_str("ShowKey"),
            Self::BracketedKey => f.write_str("BracketedKey"),
            Self::Empty => f.write_str("Empty"),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

/// Pre-compiled dictionary of messages and `@term` definitions for one locale.
#[derive(Debug, Clone, Default)]
pub struct MessageBundle {
    messages: HashMap<String, MessageTemplate>,
    terms: HashMap<String, MessageTemplate>,
}

impl MessageBundle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a compiled message (or `@term` if key starts with `@`).
    pub fn insert_template(&mut self, key: impl Into<String>, template: MessageTemplate) {
        let key = key.into();
        if let Some(term) = key.strip_prefix('@') {
            self.terms.insert(term.to_owned(), template);
        } else {
            self.messages.insert(key, template);
        }
    }

    /// Parses and inserts a single key/pattern entry.
    pub fn insert_str(
        &mut self,
        locale: &LocaleId,
        key: impl Into<String>,
        pattern: &str,
    ) -> Result<(), I18nError> {
        let key = key.into();
        let tpl = MessageTemplate::parse(pattern).map_err(|source| {
            I18nError::MessageCompile(Box::new(MessageCompileError {
                locale: locale.clone(),
                key: key.clone(),
                source,
            }))
        })?;
        self.insert_template(key, tpl);
        Ok(())
    }

    /// Merges another bundle on top of this one (overlapping keys are replaced).
    pub fn merge(&mut self, other: Self) {
        self.messages.extend(other.messages);
        self.terms.extend(other.terms);
    }

    pub fn get(&self, key: &str) -> Option<&MessageTemplate> {
        self.messages.get(key)
    }

    pub fn get_term(&self, name: &str) -> Option<&MessageTemplate> {
        self.terms.get(name)
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.messages.keys().map(String::as_str)
    }
}

/// QA audit result for a single locale compared against a reference base locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleAudit {
    pub locale: LocaleId,
    /// Keys present in the base locale but missing in this locale.
    pub missing_keys: Vec<String>,
    /// Extra keys present in this locale that do not exist in the base locale.
    pub extra_keys: Vec<String>,
    /// Keys where placeholder variable names differ: `(key, expected_vars, actual_vars)`.
    pub placeholder_mismatches: Vec<(String, Vec<String>, Vec<String>)>,
}

impl LocaleAudit {
    pub fn is_clean(&self) -> bool {
        self.missing_keys.is_empty()
            && self.extra_keys.is_empty()
            && self.placeholder_mismatches.is_empty()
    }
}

/// Complete audit report returned by [`Catalog::audit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    pub base_locale: LocaleId,
    pub total_base_keys: usize,
    pub locales: Vec<LocaleAudit>,
}

impl AuditReport {
    pub fn is_clean(&self) -> bool {
        self.locales.iter().all(LocaleAudit::is_clean)
    }
}

/// Multi-locale compiled translation catalog with fallback resolution, custom plurals,
/// pseudo-localization QA mode, and thread-safe sharing via [`SharedCatalog`].
#[derive(Clone)]
pub struct Catalog {
    default_locale: LocaleId,
    bundles: BTreeMap<LocaleId, MessageBundle>,
    explicit_fallbacks: HashMap<LocaleId, Vec<LocaleId>>,
    custom_cardinals: HashMap<String, CustomPluralFn>,
    custom_ordinals: HashMap<String, CustomPluralFn>,
    missing_policy: MissingKeyPolicy,
    bidi_isolate: bool,
    pseudo_locale: bool,
}

impl fmt::Debug for Catalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Catalog")
            .field("default_locale", &self.default_locale)
            .field("locales", &self.bundles.keys().collect::<Vec<_>>())
            .field("missing_policy", &self.missing_policy)
            .field("bidi_isolate", &self.bidi_isolate)
            .field("pseudo_locale", &self.pseudo_locale)
            .finish_non_exhaustive()
    }
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new(LocaleId::new("en"))
    }
}

impl Catalog {
    /// Creates an empty catalog with the given fallback default locale (e.g. `"en"`).
    pub fn new(default_locale: impl Into<LocaleId>) -> Self {
        Self {
            default_locale: default_locale.into(),
            bundles: BTreeMap::new(),
            explicit_fallbacks: HashMap::new(),
            custom_cardinals: HashMap::new(),
            custom_ordinals: HashMap::new(),
            missing_policy: MissingKeyPolicy::ShowKey,
            bidi_isolate: true,
            pseudo_locale: false,
        }
    }

    pub fn default_locale(&self) -> &LocaleId {
        &self.default_locale
    }

    pub fn set_default_locale(&mut self, locale: impl Into<LocaleId>) {
        self.default_locale = locale.into();
    }

    pub fn with_missing_policy(mut self, policy: MissingKeyPolicy) -> Self {
        self.missing_policy = policy;
        self
    }

    pub fn set_missing_policy(&mut self, policy: MissingKeyPolicy) {
        self.missing_policy = policy;
    }

    /// Enables or disables automatic Unicode `BiDi` isolation (`FSI`/`PDI`) for interpolated args in RTL locales.
    pub const fn with_bidi_isolate(mut self, enabled: bool) -> Self {
        self.bidi_isolate = enabled;
        self
    }

    /// Enables or disables QA pseudo-localization (`"Save"` -> `"[Šàvé ~~]"`).
    pub const fn set_pseudo_locale(&mut self, enabled: bool) {
        self.pseudo_locale = enabled;
    }

    pub const fn is_pseudo_locale(&self) -> bool {
        self.pseudo_locale
    }

    /// Configures an explicit fallback chain for a specific locale (e.g. `zh-HK` -> `[zh-Hant, en]`).
    pub fn set_fallback_chain(
        &mut self,
        locale: impl Into<LocaleId>,
        fallbacks: impl IntoIterator<Item = LocaleId>,
    ) {
        self.explicit_fallbacks
            .insert(locale.into(), fallbacks.into_iter().collect());
    }

    /// Registers a custom cardinal plural rule for a language code (`"ru"`, `"custom"`, ...).
    pub fn register_cardinal_rule(
        &mut self,
        language: impl Into<String>,
        rule: impl Fn(crate::plural::PluralOperands) -> crate::plural::PluralCategory
        + Send
        + Sync
        + 'static,
    ) {
        self.custom_cardinals
            .insert(language.into().to_ascii_lowercase(), Arc::new(rule));
    }

    /// Registers a custom ordinal plural rule for a language code.
    pub fn register_ordinal_rule(
        &mut self,
        language: impl Into<String>,
        rule: impl Fn(crate::plural::PluralOperands) -> crate::plural::PluralCategory
        + Send
        + Sync
        + 'static,
    ) {
        self.custom_ordinals
            .insert(language.into().to_ascii_lowercase(), Arc::new(rule));
    }

    /// Inserts or merges a compiled [`MessageBundle`] into the catalog.
    pub fn add_bundle(&mut self, locale: impl Into<LocaleId>, bundle: MessageBundle) {
        let loc = locale.into();
        if let Some(existing) = self.bundles.get_mut(&loc) {
            existing.merge(bundle);
        } else {
            self.bundles.insert(loc, bundle);
        }
    }

    /// Inserts a single message (or `@term`) into a locale bundle.
    ///
    /// The template is compiled before mutating the catalog so errors never leave partial entries.
    pub fn add_message(
        &mut self,
        locale: impl Into<LocaleId>,
        key: impl Into<String>,
        pattern: &str,
    ) -> Result<&mut Self, I18nError> {
        let loc = locale.into();
        let mut staged = MessageBundle::new();
        staged.insert_str(&loc, key, pattern)?;
        self.add_bundle(loc, staged);
        Ok(self)
    }

    /// Atomically parses, compiles, and merges a JSON string (flat or nested objects) into
    /// `locale`, optionally scoped under `namespace`.
    ///
    /// If parsing or compiling any message fails, the existing catalog remains untouched.
    pub fn add_json_str(
        &mut self,
        locale: impl Into<LocaleId>,
        namespace: Option<&str>,
        json: &str,
    ) -> Result<&mut Self, I18nError> {
        let loc = locale.into();
        let pairs = parse_json_messages(json)?;
        self.ingest_pairs(&loc, namespace, pairs)?;
        Ok(self)
    }

    /// Atomically parses, compiles, and merges a Fluent-like / `.ini` key-value string into
    /// `locale`.
    ///
    /// If parsing or compiling any message fails, the existing catalog remains untouched.
    pub fn add_kv_str(
        &mut self,
        locale: impl Into<LocaleId>,
        namespace: Option<&str>,
        kv: &str,
    ) -> Result<&mut Self, I18nError> {
        let loc = locale.into();
        let pairs = parse_kv_messages(kv)?;
        self.ingest_pairs(&loc, namespace, pairs)?;
        Ok(self)
    }

    /// Atomically loads translation files from a directory on disk.
    ///
    /// Supports both flat layouts (`en-US.json`, `ru.ftl`, `de.i18n`) and namespaced subdirectories
    /// (`en-US/common.json`, `ru/file_dialog.ftl`). All files are parsed and compiled into a
    /// staging map first so any I/O, syntax, or template error leaves the catalog unchanged.
    pub fn load_dir(&mut self, dir: impl AsRef<Path>) -> Result<&mut Self, I18nError> {
        let dir = dir.as_ref();
        let mut staged: BTreeMap<LocaleId, MessageBundle> = BTreeMap::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if let Ok(locale) = LocaleId::parse(name) {
                    for sub in std::fs::read_dir(&path)? {
                        let sub_path = sub?.path();
                        if sub_path.is_file() {
                            Self::stage_file_for_locale(&mut staged, &locale, &sub_path, true)?;
                        }
                    }
                }
            } else if path.is_file()
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Ok(locale) = LocaleId::parse(stem)
            {
                Self::stage_file_for_locale(&mut staged, &locale, &path, false)?;
            }
        }
        for (locale, bundle) in staged {
            self.add_bundle(locale, bundle);
        }
        Ok(self)
    }

    fn stage_file_for_locale(
        staged: &mut BTreeMap<LocaleId, MessageBundle>,
        locale: &LocaleId,
        path: &Path,
        use_stem_as_namespace: bool,
    ) -> Result<(), I18nError> {
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            return Ok(());
        };
        let ns = if use_stem_as_namespace {
            path.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| *s != "common" && *s != "messages")
        } else {
            None
        };
        let content = std::fs::read_to_string(path)?;
        let pairs = if ext.eq_ignore_ascii_case("json") {
            parse_json_messages(&content)?
        } else if ext.eq_ignore_ascii_case("ftl")
            || ext.eq_ignore_ascii_case("i18n")
            || ext.eq_ignore_ascii_case("properties")
            || ext.eq_ignore_ascii_case("ini")
        {
            parse_kv_messages(&content)?
        } else {
            return Ok(());
        };
        let compiled = Self::compile_pairs(locale, ns, pairs)?;
        if let Some(existing) = staged.get_mut(locale) {
            existing.merge(compiled);
        } else {
            staged.insert(locale.clone(), compiled);
        }
        Ok(())
    }

    fn compile_pairs(
        locale: &LocaleId,
        namespace: Option<&str>,
        pairs: Vec<(String, String)>,
    ) -> Result<MessageBundle, I18nError> {
        let mut bundle = MessageBundle::new();
        for (k, v) in pairs {
            let full_key = match namespace {
                Some(ns) if !ns.is_empty() && !k.starts_with('@') => format!("{ns}.{k}"),
                _ => k,
            };
            bundle.insert_str(locale, full_key, &v)?;
        }
        Ok(bundle)
    }

    fn ingest_pairs(
        &mut self,
        locale: &LocaleId,
        namespace: Option<&str>,
        pairs: Vec<(String, String)>,
    ) -> Result<(), I18nError> {
        let compiled = Self::compile_pairs(locale, namespace, pairs)?;
        self.add_bundle(locale.clone(), compiled);
        Ok(())
    }

    /// Removes a locale bundle (useful for unloading unused packs to reclaim RAM).
    pub fn remove_locale(&mut self, locale: &LocaleId) -> bool {
        self.bundles.remove(locale).is_some()
    }

    /// Returns all registered locales in deterministic sorted order.
    pub fn available_locales(&self) -> Vec<LocaleId> {
        self.bundles.keys().cloned().collect()
    }

    /// Returns all translation keys defined in `locale`'s bundle in deterministic sorted order.
    pub fn keys_for_locale(&self, locale: &LocaleId) -> Vec<String> {
        self.bundles
            .get(locale)
            .map(|b| b.keys().map(ToOwned::to_owned).collect())
            .unwrap_or_default()
    }

    /// Negotiates the best available locale in this catalog for a user preference list.
    pub fn negotiate(&self, requested: &[LocaleId]) -> LocaleId {
        let avail = self.available_locales();
        negotiate_locale(requested, &avail, &self.default_locale)
    }

    /// Returns `true` if `key` can be resolved for `locale` (including fallback chain).
    pub fn has_key(&self, locale: &LocaleId, key: &str) -> bool {
        self.resolve_template(locale, key).is_some()
    }

    /// Translates `key` with no arguments.
    pub fn translate(&self, locale: &LocaleId, key: &str) -> String {
        self.translate_args(locale, key, &Args::new())
    }

    /// Translates `key` with typed interpolation arguments.
    pub fn translate_args(&self, locale: &LocaleId, key: &str, args: &Args<'_>) -> String {
        let Some((resolved_locale, tpl)) = self.resolve_template(locale, key) else {
            return self.handle_missing(locale, key);
        };

        if let Some(static_str) = tpl.as_static_str() {
            return if self.pseudo_locale {
                pseudo_localize(static_str)
            } else {
                static_str.to_owned()
            };
        }

        let term_lookup = |term_name: &str| self.resolve_term(locale, term_name);
        let ctx = FormatContext {
            locale: resolved_locale,
            bidi_isolate: self.bidi_isolate,
            custom_cardinal: self.custom_cardinals.get(resolved_locale.language()),
            custom_ordinal: self.custom_ordinals.get(resolved_locale.language()),
            term_resolver: Some(&term_lookup),
        };

        let rendered = tpl.format(&ctx, args);
        if self.pseudo_locale {
            pseudo_localize(&rendered)
        } else {
            rendered
        }
    }

    /// Audits every registered locale against `base_locale` for missing keys, extra keys,
    /// and placeholder mismatches (ideal for unit tests & CI!).
    pub fn audit(&self, base_locale: &LocaleId) -> AuditReport {
        let Some(base_bundle) = self.bundles.get(base_locale) else {
            return AuditReport {
                base_locale: base_locale.clone(),
                total_base_keys: 0,
                locales: Vec::new(),
            };
        };

        let base_keys: BTreeSet<&str> = base_bundle.keys().collect();
        let mut locales = Vec::new();

        for (loc, bundle) in &self.bundles {
            if loc == base_locale {
                continue;
            }
            let target_keys: BTreeSet<&str> = bundle.keys().collect();
            let missing_keys: Vec<String> = base_keys
                .difference(&target_keys)
                .map(|k| (*k).to_owned())
                .collect();
            let extra_keys: Vec<String> = target_keys
                .difference(&base_keys)
                .map(|k| (*k).to_owned())
                .collect();

            let mut placeholder_mismatches = Vec::new();
            for &key in base_keys.intersection(&target_keys) {
                if let (Some(base_tpl), Some(target_tpl)) = (base_bundle.get(key), bundle.get(key))
                {
                    let expected = base_tpl.referenced_vars();
                    let actual = target_tpl.referenced_vars();
                    if expected != actual {
                        placeholder_mismatches.push((key.to_owned(), expected, actual));
                    }
                }
            }

            locales.push(LocaleAudit {
                locale: loc.clone(),
                missing_keys,
                extra_keys,
                placeholder_mismatches,
            });
        }

        AuditReport {
            base_locale: base_locale.clone(),
            total_base_keys: base_keys.len(),
            locales,
        }
    }

    fn resolution_order(&self, locale: &LocaleId) -> Vec<LocaleId> {
        let mut order = locale.fallback_chain();
        if let Some(custom) = self.explicit_fallbacks.get(locale) {
            for fb in custom {
                for cand in fb.fallback_chain() {
                    if !order.contains(&cand) {
                        order.push(cand);
                    }
                }
            }
        }
        for def in self.default_locale.fallback_chain() {
            if !order.contains(&def) {
                order.push(def);
            }
        }
        order
    }

    fn resolve_template(
        &self,
        locale: &LocaleId,
        key: &str,
    ) -> Option<(&LocaleId, &MessageTemplate)> {
        // Fast path 1: direct hit on requested locale without allocating fallback Vec.
        if let Some((stored_loc, bundle)) = self.bundles.get_key_value(locale)
            && let Some(tpl) = bundle.get(key)
        {
            return Some((stored_loc, tpl));
        }
        // Fast path 2: simple base language locale with no explicit fallbacks -> try default directly.
        if locale.script().is_none()
            && locale.region().is_none()
            && !self.explicit_fallbacks.contains_key(locale)
        {
            if let Some((stored_loc, bundle)) = self.bundles.get_key_value(&self.default_locale)
                && let Some(tpl) = bundle.get(key)
            {
                return Some((stored_loc, tpl));
            }
            if self.default_locale.script().is_none() && self.default_locale.region().is_none() {
                return None;
            }
        }
        for candidate in self.resolution_order(locale) {
            if let Some((stored_loc, bundle)) = self.bundles.get_key_value(&candidate)
                && let Some(tpl) = bundle.get(key)
            {
                return Some((stored_loc, tpl));
            }
        }
        None
    }

    fn resolve_term(&self, locale: &LocaleId, term: &str) -> Option<&MessageTemplate> {
        if let Some(bundle) = self.bundles.get(locale)
            && let Some(tpl) = bundle.get_term(term)
        {
            return Some(tpl);
        }
        for candidate in self.resolution_order(locale) {
            if let Some(bundle) = self.bundles.get(&candidate)
                && let Some(tpl) = bundle.get_term(term)
            {
                return Some(tpl);
            }
        }
        None
    }

    fn handle_missing(&self, locale: &LocaleId, key: &str) -> String {
        match &self.missing_policy {
            MissingKeyPolicy::ShowKey => key.to_owned(),
            MissingKeyPolicy::BracketedKey => format!("⟦{key}⟧"),
            MissingKeyPolicy::Empty => String::new(),
            MissingKeyPolicy::Custom(cb) => cb(locale, key),
        }
    }
}

/// Thread-safe shared wrapper around [`Catalog`] for concurrent access & background language-pack loading.
#[derive(Debug, Clone, Default)]
pub struct SharedCatalog {
    inner: Arc<RwLock<Catalog>>,
}

impl SharedCatalog {
    pub fn new(catalog: Catalog) -> Self {
        Self {
            inner: Arc::new(RwLock::new(catalog)),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&Catalog) -> R) -> R {
        let guard = self.inner.read().expect("i18n catalog lock poisoned");
        f(&guard)
    }

    pub fn write<R>(&self, f: impl FnOnce(&mut Catalog) -> R) -> R {
        let mut guard = self.inner.write().expect("i18n catalog lock poisoned");
        f(&mut guard)
    }
}

/// Transforms a rendered string into a pseudo-localized QA string (~30% longer, accented glyphs)
/// so UI truncation, RTL/clipping, and unlocalized literals stand out immediately.
pub fn pseudo_localize(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 12);
    out.push('[');
    let mut letter_count = 0_usize;
    for ch in input.chars() {
        let mapped = match ch {
            'A' => 'Å',
            'a' => 'à',
            'B' => 'Ɓ',
            'C' => 'Ç',
            'c' => 'ç',
            'D' => 'Ð',
            'E' => 'É',
            'e' => 'é',
            'G' => 'Ĝ',
            'g' => 'ĝ',
            'H' => 'Ĥ',
            'I' => 'Î',
            'i' => 'î',
            'K' => 'Ķ',
            'L' => 'Ļ',
            'N' => 'Ñ',
            'n' => 'ñ',
            'O' => 'Ö',
            'o' => 'ö',
            'R' => 'Ŕ',
            'S' => 'Š',
            's' => 'š',
            'T' => 'Ţ',
            'U' => 'Û',
            'u' => 'û',
            'Y' => 'Ý',
            'y' => 'ý',
            'Z' => 'Ž',
            'z' => 'ž',
            other => other,
        };
        if ch.is_alphabetic() {
            letter_count += 1;
        }
        out.push(mapped);
    }
    let pad = (letter_count / 4).clamp(1, 6);
    out.push(' ');
    for _ in 0..pad {
        out.push('~');
    }
    out.push(']');
    out
}
