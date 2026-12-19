//! BCP 47 / Unicode locale identifiers, fallback chains, OS locale discovery, and script direction.

use std::fmt;
use std::str::FromStr;

/// Bi-directional layout & text direction for a locale/script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextDirection {
    #[default]
    Ltr,
    Rtl,
}

impl TextDirection {
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }
}

/// Error returned when parsing a malformed BCP 47 locale tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleParseError {
    pub input: String,
    pub reason: &'static str,
}

impl fmt::Display for LocaleParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid locale `{}`: {}", self.input, self.reason)
    }
}

impl std::error::Error for LocaleParseError {}

/// Canonicalized BCP 47 locale identifier (`language[-Script][-REGION][-variant]*`).
///
/// Accepts both hyphen (`zh-Hans-CN`, `ru-RU`) and underscore/POSIX (`ru_RU.UTF-8`, `sr_Latn_RS@latin`)
/// inputs and canonicalizes casing automatically (`ru-RU`, `zh-Hans-CN`, `en-US`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocaleId {
    language: String,
    script: Option<String>,
    region: Option<String>,
    variants: Vec<String>,
    canonical: String,
}

impl LocaleId {
    /// Parses a BCP 47 or POSIX locale string into a canonical `LocaleId`.
    pub fn parse(raw: &str) -> Result<Self, LocaleParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LocaleParseError {
                input: raw.to_owned(),
                reason: "empty locale tag",
            });
        }

        // Strip POSIX encoding (`.UTF-8`) and modifier (`@euro`, `@latin`) while preserving
        // well-known POSIX script modifiers if no explicit script subtag is present.
        let (base_with_enc, modifier) = trimmed
            .split_once('@')
            .map_or((trimmed, None), |(left, right)| (left, Some(right.trim())));
        let base = base_with_enc
            .split_once('.')
            .map_or(base_with_enc, |(left, _)| left);

        // Normalize POSIX `C` / `POSIX` neutral locale to `en`.
        if base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
            return Self::parse("en");
        }

        let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
        let Some(lang_raw) = parts.next() else {
            return Err(LocaleParseError {
                input: raw.to_owned(),
                reason: "missing primary language subtag",
            });
        };
        if !(2..=3).contains(&lang_raw.len()) || !lang_raw.bytes().all(|b| b.is_ascii_alphabetic())
        {
            return Err(LocaleParseError {
                input: raw.to_owned(),
                reason: "primary language must be 2-3 ASCII letters",
            });
        }

        // Canonicalize legacy ISO 639-1 aliases (`iw` -> `he`, `in` -> `id`, `ji` -> `yi`).
        let language = match lang_raw.to_ascii_lowercase().as_str() {
            "iw" => String::from("he"),
            "in" => String::from("id"),
            "ji" => String::from("yi"),
            other => other.to_owned(),
        };

        let mut script: Option<String> = None;
        let mut region: Option<String> = None;
        let mut variants: Vec<String> = Vec::new();

        for subtag in parts {
            if subtag.len() == 1 {
                // Stop before BCP 47 extension singletons (`u-...`, `t-...`, `x-...`).
                break;
            }
            if script.is_none()
                && region.is_none()
                && subtag.len() == 4
                && subtag.bytes().all(|b| b.is_ascii_alphabetic())
            {
                let mut chars = subtag.chars();
                let mut s = String::with_capacity(4);
                if let Some(first) = chars.next() {
                    s.push(first.to_ascii_uppercase());
                }
                for ch in chars {
                    s.push(ch.to_ascii_lowercase());
                }
                script = Some(s);
            } else if region.is_none()
                && ((subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()))
                    || (subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit())))
            {
                region = Some(subtag.to_ascii_uppercase());
            } else if (4..=8).contains(&subtag.len())
                && subtag.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                variants.push(subtag.to_ascii_lowercase());
            } else {
                return Err(LocaleParseError {
                    input: raw.to_owned(),
                    reason: "invalid BCP 47 subtag",
                });
            }
        }

        // Map common POSIX `@modifier` scripts when no script subtag was supplied.
        if script.is_none()
            && let Some(m) = modifier
        {
            if m.eq_ignore_ascii_case("latin") {
                script = Some(String::from("Latn"));
            } else if m.eq_ignore_ascii_case("cyrillic") {
                script = Some(String::from("Cyrl"));
            }
        }

        variants.sort();
        variants.dedup();

        let canonical =
            format_canonical(&language, script.as_deref(), region.as_deref(), &variants);
        Ok(Self {
            language,
            script,
            region,
            variants,
            canonical,
        })
    }

    /// Panicking constructor for well-known static locale literals (`LocaleId::new("ru-RU")`).
    pub fn new(tag: &str) -> Self {
        Self::parse(tag).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Canonical BCP 47 string representation (`"en-US"`, `"zh-Hans-CN"`, `"ru"`).
    pub fn as_str(&self) -> &str {
        &self.canonical
    }

    /// Primary ISO 639 language subtag (`"en"`, `"ru"`, `"ar"`, `"zh"`).
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Optional ISO 15924 script subtag (`"Latn"`, `"Cyrl"`, `"Hans"`, `"Arab"`).
    pub fn script(&self) -> Option<&str> {
        self.script.as_deref()
    }

    /// Optional ISO 3166-1 / UN M.49 region subtag (`"US"`, `"RU"`, `"419"`).
    pub fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }

    /// Optional canonicalized variant subtags.
    pub fn variants(&self) -> &[String] {
        &self.variants
    }

    /// Returns just the primary language locale (`en-US` -> `en`).
    pub fn language_only(&self) -> Self {
        Self {
            language: self.language.clone(),
            script: None,
            region: None,
            variants: Vec::new(),
            canonical: self.language.clone(),
        }
    }

    /// Returns the BCP 47 fallback resolution chain from most-specific to least-specific.
    ///
    /// Example: `zh-Hans-SG` -> `["zh-Hans-SG", "zh-Hans", "zh-SG", "zh"]`.
    pub fn fallback_chain(&self) -> Vec<Self> {
        let mut chain = Vec::with_capacity(4);
        chain.push(self.clone());

        if !self.variants.is_empty() {
            let without_variants = Self::from_parts(
                &self.language,
                self.script.as_deref(),
                self.region.as_deref(),
                &[],
            );
            if !chain.contains(&without_variants) {
                chain.push(without_variants);
            }
        }
        if self.script.is_some() && self.region.is_some() {
            let lang_script = Self::from_parts(&self.language, self.script.as_deref(), None, &[]);
            if !chain.contains(&lang_script) {
                chain.push(lang_script);
            }
            let lang_region = Self::from_parts(&self.language, None, self.region.as_deref(), &[]);
            if !chain.contains(&lang_region) {
                chain.push(lang_region);
            }
        }
        let lang_only = self.language_only();
        if !chain.contains(&lang_only) {
            chain.push(lang_only);
        }
        chain
    }

    /// Infers the writing direction (`Ltr` or `Rtl`) from script or language subtag.
    pub fn direction(&self) -> TextDirection {
        if let Some(script) = self.script.as_deref() {
            return match script {
                "Arab" | "Hebr" | "Syrc" | "Thaa" | "Nkoo" | "Adlm" | "Mand" | "Samr" => {
                    TextDirection::Rtl
                }
                _ => TextDirection::Ltr,
            };
        }
        match self.language.as_str() {
            "ar" | "he" | "fa" | "ur" | "ps" | "yi" | "dv" | "sd" | "ug" | "ckb" | "syr"
            | "nqo" => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        }
    }

    /// Convenience predicate returning `true` for RTL locales (`ar`, `he`, `fa`, `ur`, ...).
    pub fn is_rtl(&self) -> bool {
        self.direction().is_rtl()
    }

    /// Returns a human-friendly native autonym for common locales (falls back to BCP 47 tag).
    pub fn native_name(&self) -> &str {
        match (
            self.language.as_str(),
            self.script.as_deref(),
            self.region.as_deref(),
        ) {
            ("en", _, Some("GB")) => "English (UK)",
            ("en", _, Some("US")) => "English (US)",
            ("en", _, _) => "English",
            ("ru", _, _) => "Русский",
            ("uk", _, _) => "Українська",
            ("be", _, _) => "Беларуская",
            ("de", _, _) => "Deutsch",
            ("fr", _, _) => "Français",
            ("es", _, _) => "Español",
            ("it", _, _) => "Italiano",
            ("pt", _, Some("BR")) => "Português (Brasil)",
            ("pt", _, _) => "Português",
            ("pl", _, _) => "Polski",
            ("cs", _, _) => "Čeština",
            ("nl", _, _) => "Nederlands",
            ("sv", _, _) => "Svenska",
            ("tr", _, _) => "Türkçe",
            ("ar", _, _) => "العربية",
            ("he", _, _) => "עברית",
            ("fa", _, _) => "فارسی",
            ("hi", _, _) => "हिन्दी",
            ("ja", _, _) => "日本語",
            ("ko", _, _) => "한국어",
            ("zh", Some("Hant"), _) | ("zh", _, Some("TW" | "HK" | "MO")) => "繁體中文",
            ("zh", _, _) => "简体中文",
            _ => &self.canonical,
        }
    }

    /// Detects the primary OS / environment locale (`LC_ALL`, `LC_MESSAGES`, `LANG`, `LANGUAGE`).
    /// Falls back cleanly to `"en-US"` if the environment is unset or `"C"`.
    pub fn system() -> Self {
        Self::system_preferred()
            .into_iter()
            .next()
            .unwrap_or_else(|| Self::new("en-US"))
    }

    /// Detects the ordered list of preferred OS locales from POSIX/desktop environment variables.
    pub fn system_preferred() -> Vec<Self> {
        let mut out = Vec::new();
        let mut push_unique = |raw: &str| {
            if let Ok(loc) = Self::parse(raw)
                && !out.contains(&loc)
            {
                out.push(loc);
            }
        };

        // `LANGUAGE` on Linux/GNU holds a colon-separated priority list (`ru_RU:uk:en`).
        if let Ok(list) = std::env::var("LANGUAGE") {
            for item in list.split(':') {
                if !item.trim().is_empty() {
                    push_unique(item);
                }
            }
        }
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key)
                && !val.trim().is_empty()
            {
                push_unique(&val);
            }
        }
        if out.is_empty() {
            out.push(Self::new("en-US"));
        }
        out
    }

    fn from_parts(
        language: &str,
        script: Option<&str>,
        region: Option<&str>,
        variants: &[String],
    ) -> Self {
        let canonical = format_canonical(language, script, region, variants);
        Self {
            language: language.to_owned(),
            script: script.map(ToOwned::to_owned),
            region: region.map(ToOwned::to_owned),
            variants: variants.to_vec(),
            canonical,
        }
    }
}

impl Default for LocaleId {
    fn default() -> Self {
        Self::new("en")
    }
}

impl fmt::Display for LocaleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical)
    }
}

impl FromStr for LocaleId {
    type Err = LocaleParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl From<&str> for LocaleId {
    fn from(s: &str) -> Self {
        Self::parse(s).unwrap_or_default()
    }
}

/// Negotiates the best available locale given an ordered user preference list.
///
/// Matching priority per requested locale:
/// 1. Exact canonical match (`ru-RU` == `ru-RU`)
/// 2. Any tag in the requested fallback chain (`ru-RU` -> `ru`)
/// 3. Available locale sharing the same `(language, script)` (e.g. requested `zh-Hans`, available `zh-Hans-CN`)
/// 4. Available locale sharing the same primary `language` (e.g. requested `en-GB`, available `en-US`)
/// 5. Provided `default` locale.
pub fn negotiate_locale(
    requested: &[LocaleId],
    available: &[LocaleId],
    default: &LocaleId,
) -> LocaleId {
    for req in requested {
        // 1 & 2: exact + fallback chain.
        for candidate in req.fallback_chain() {
            if let Some(found) = available.iter().find(|a| *a == &candidate) {
                return found.clone();
            }
        }
        // 3: same language + script.
        if let Some(req_script) = req.script()
            && let Some(found) = available
                .iter()
                .find(|a| a.language() == req.language() && a.script() == Some(req_script))
        {
            return found.clone();
        }
        // 4: same language.
        if let Some(found) = available.iter().find(|a| a.language() == req.language()) {
            return found.clone();
        }
    }
    default.clone()
}

fn format_canonical(
    language: &str,
    script: Option<&str>,
    region: Option<&str>,
    variants: &[String],
) -> String {
    let mut out = String::with_capacity(16);
    out.push_str(language);
    if let Some(sc) = script {
        out.push('-');
        out.push_str(sc);
    }
    if let Some(reg) = region {
        out.push('-');
        out.push_str(reg);
    }
    for v in variants {
        out.push('-');
        out.push_str(v);
    }
    out
}
