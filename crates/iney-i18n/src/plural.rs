//! Unicode CLDR cardinal and ordinal plural rules with exact plural operands.
//!
//! Covers East/West/South Slavic (`ru`, `uk`, `be`, `pl`, `cs`, `sk`, `sr`, `hr`, `bs`, `sl`),
//! Germanic/Romance (`en`, `de`, `nl`, `sv`, `da`, `nb`, `fr`, `es`, `it`, `pt`, `ro`),
//! Semitic (`ar` all 6 categories, `he`), Baltic (`lt`, `lv`), Celtic (`cy`, `ga`),
//! East Asian & Turkic (`ja`, `zh`, `ko`, `vi`, `th`, `tr`), plus custom rule extensibility.

use std::sync::Arc;

use crate::locale::LocaleId;

/// The 6 Unicode CLDR plural categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl PluralCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "zero" => Some(Self::Zero),
            "one" => Some(Self::One),
            "two" => Some(Self::Two),
            "few" => Some(Self::Few),
            "many" => Some(Self::Many),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Whether pluralization evaluates cardinal quantities (`5 files`) or ordinals (`3rd place`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluralKind {
    Cardinal,
    Ordinal,
}

/// CLDR Plural Operands (UTS #35 Section 5.1).
///
/// - `n`: absolute numeric value (`f64`)
/// - `i`: integer digits of `n` (`u64`)
/// - `v`: count of visible fraction digits, including trailing zeros (`usize`)
/// - `w`: count of visible fraction digits, excluding trailing zeros (`usize`)
/// - `f`: visible fractional digits as an integer, including trailing zeros (`u64`)
/// - `t`: visible fractional digits as an integer, excluding trailing zeros (`u64`)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PluralOperands {
    pub n: f64,
    pub i: u64,
    pub v: usize,
    pub w: usize,
    pub f: u64,
    pub t: u64,
}

impl PluralOperands {
    pub fn from_i64(value: i64) -> Self {
        let abs = value.unsigned_abs();
        Self {
            n: abs as f64,
            i: abs,
            v: 0,
            w: 0,
            f: 0,
            t: 0,
        }
    }

    pub fn from_u64(value: u64) -> Self {
        Self {
            n: value as f64,
            i: value,
            v: 0,
            w: 0,
            f: 0,
            t: 0,
        }
    }

    /// Parses exact operands from a floating-point value (preserving visible fraction digits).
    pub fn from_f64(value: f64) -> Self {
        if !value.is_finite() {
            return Self::from_u64(0);
        }
        let abs = value.abs();
        if abs.fract() == 0.0 && abs <= u64::MAX as f64 {
            return Self::from_u64(abs as u64);
        }
        // Format without scientific notation up to 6 fractional digits, stripping trailing zeros.
        let formatted = format!("{abs:.6}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        Self::from_decimal_str(trimmed).unwrap_or_else(|| Self::from_u64(abs as u64))
    }

    /// Parses exact CLDR operands from a decimal string (`"1.50"` -> `i=1, v=2, w=1, f=50, t=5`).
    #[allow(clippy::many_single_char_names)]
    pub fn from_decimal_str(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_start_matches(['+', '-']);
        if s.is_empty() {
            return None;
        }
        let n = s.parse::<f64>().ok()?.abs();
        let (int_part, frac_part) = s.split_once('.').map_or((s, ""), |(l, r)| (l, r));
        let i = if int_part.is_empty() {
            0
        } else {
            int_part.parse::<u64>().ok()?
        };
        let v = frac_part.len();
        let frac_trimmed = frac_part.trim_end_matches('0');
        let w = frac_trimmed.len();
        let f = if frac_part.is_empty() {
            0
        } else {
            frac_part.parse::<u64>().unwrap_or(0)
        };
        let t = if frac_trimmed.is_empty() {
            0
        } else {
            frac_trimmed.parse::<u64>().unwrap_or(0)
        };
        Some(Self { n, i, v, w, f, t })
    }

    /// Returns `true` when the operand equals the exact integer `target` (zero non-zero fractional digits).
    pub const fn is_exact(self, target: u64) -> bool {
        self.i == target && self.t == 0
    }
}

/// Extensible custom plural rule callback (`Fn(PluralOperands) -> PluralCategory`).
pub type CustomPluralFn = Arc<dyn Fn(PluralOperands) -> PluralCategory + Send + Sync>;

/// Selects the Unicode CLDR **cardinal** plural category for a locale and numeric operand.
#[allow(clippy::many_single_char_names)]
pub fn select_cardinal(locale: &LocaleId, op: PluralOperands) -> PluralCategory {
    let i = op.i;
    let v = op.v;
    let f = op.f;
    let t = op.t;
    let i10 = i % 10;
    let i100 = i % 100;

    match locale.language() {
        // East Slavic: Russian, Ukrainian, Belarusian (CLDR: one, few, many, other).
        "ru" | "uk" | "be" => {
            if v == 0 && i10 == 1 && i100 != 11 {
                PluralCategory::One
            } else if v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100) {
                PluralCategory::Few
            } else if v == 0 && (i10 == 0 || (5..=9).contains(&i10) || (11..=14).contains(&i100)) {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Polish (CLDR: one, few, many, other).
        "pl" => {
            if i == 1 && v == 0 {
                PluralCategory::One
            } else if v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100) {
                PluralCategory::Few
            } else if v == 0
                && ((i != 1 && (0..=1).contains(&i10))
                    || (5..=9).contains(&i10)
                    || (12..=14).contains(&i100))
            {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Czech & Slovak (CLDR: one, few, many, other).
        "cs" | "sk" => {
            if i == 1 && v == 0 {
                PluralCategory::One
            } else if (2..=4).contains(&i) && v == 0 {
                PluralCategory::Few
            } else if v != 0 {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Bosnian / Croatian / Serbian (CLDR: one, few, other).
        "bs" | "hr" | "sr" => {
            let f10 = f % 10;
            let f100 = f % 100;
            if (v == 0 && i10 == 1 && i100 != 11) || (f10 == 1 && f100 != 11) {
                PluralCategory::One
            } else if (v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100))
                || ((2..=4).contains(&f10) && !(12..=14).contains(&f100))
            {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }

        // Slovenian (CLDR: one, two, few, other).
        "sl" => {
            if v == 0 && i100 == 1 {
                PluralCategory::One
            } else if v == 0 && i100 == 2 {
                PluralCategory::Two
            } else if v != 0 || (3..=4).contains(&i100) {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }

        // Arabic (CLDR: all 6 categories — zero, one, two, few, many, other).
        "ar" => {
            if op.is_exact(0) {
                PluralCategory::Zero
            } else if op.is_exact(1) {
                PluralCategory::One
            } else if op.is_exact(2) {
                PluralCategory::Two
            } else if v == 0 && (3..=10).contains(&i100) {
                PluralCategory::Few
            } else if v == 0 && (11..=99).contains(&i100) {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Hebrew (CLDR: one, two, other).
        "he" => {
            if i == 1 && v == 0 {
                PluralCategory::One
            } else if i == 2 && v == 0 {
                PluralCategory::Two
            } else {
                PluralCategory::Other
            }
        }

        // French & Catalan/Italian/Spanish/Portuguese (CLDR modern: one, many, other).
        "fr" => {
            if i == 0 || i == 1 {
                PluralCategory::One
            } else if i != 0 && i.is_multiple_of(1_000_000) && v == 0 {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }
        "es" | "pt" | "it" | "ca" => {
            if locale.language() == "pt" && locale.region() == Some("BR") {
                if i == 0 || i == 1 {
                    return PluralCategory::One;
                }
            } else if (locale.language() == "es" && op.is_exact(1))
                || (locale.language() != "es" && i == 1 && v == 0)
            {
                return PluralCategory::One;
            }
            if i != 0 && i.is_multiple_of(1_000_000) && v == 0 {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Hindi / Persian / Bengali / Armenian (`i = 0 or n = 1` -> one).
        "hi" | "fa" | "bn" | "hy" | "gu" | "kn" | "mr" | "zu" => {
            if i == 0 || op.is_exact(1) {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }

        // Lithuanian (CLDR: one, few, many, other).
        "lt" => {
            if i10 == 1 && !(11..=19).contains(&i100) {
                PluralCategory::One
            } else if (2..=9).contains(&i10) && !(11..=19).contains(&i100) {
                PluralCategory::Few
            } else if f != 0 {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Latvian (CLDR: zero, one, other).
        "lv" => {
            if i10 == 0 || (11..=19).contains(&i100) || (v == 2 && (11..=19).contains(&(f % 100))) {
                PluralCategory::Zero
            } else if (i10 == 1 && i100 != 11) || (f % 10 == 1 && (v != 2 || f % 100 != 11)) {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }

        // Romanian (CLDR: one, few, other).
        "ro" | "mo" => {
            if i == 1 && v == 0 {
                PluralCategory::One
            } else if v != 0 || op.is_exact(0) || (i != 1 && (1..=19).contains(&i100)) {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }

        // Welsh (CLDR: all 6 categories).
        "cy" => {
            if op.is_exact(0) {
                PluralCategory::Zero
            } else if op.is_exact(1) {
                PluralCategory::One
            } else if op.is_exact(2) {
                PluralCategory::Two
            } else if op.is_exact(3) {
                PluralCategory::Few
            } else if op.is_exact(6) {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Irish (CLDR: one, two, few, many, other).
        "ga" => {
            if op.is_exact(1) {
                PluralCategory::One
            } else if op.is_exact(2) {
                PluralCategory::Two
            } else if v == 0 && (3..=6).contains(&i) {
                PluralCategory::Few
            } else if v == 0 && (7..=10).contains(&i) {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }

        // Icelandic & Macedonian (`t == 0 && i%10 == 1 && i%100 != 11`).
        "is" | "mk" => {
            if (t == 0 && i10 == 1 && i100 != 11) || (t != 0 && t % 10 == 1 && t % 100 != 11) {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }

        // East & Southeast Asian languages without grammatical plural inflection.
        "ja" | "zh" | "ko" | "vi" | "th" | "id" | "ms" | "lo" | "km" | "my" | "bo" | "dz" => {
            PluralCategory::Other
        }

        // Turkish / Azerbaijani / Georgian / Hungarian / Greek / Bulgarian (`n == 1`).
        "tr" | "az" | "ka" | "hu" | "el" | "bg" | "kk" | "uz" | "ky" | "sq" => {
            if op.is_exact(1) {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }

        // Default Germanic / English / Dutch / Scandinavian / Finnish / Estonian (`i == 1 && v == 0`).
        _ => {
            if i == 1 && v == 0 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
    }
}

/// Selects the Unicode CLDR **ordinal** plural category (`1st`, `2nd`, `3rd`, `4th`, ...).
pub fn select_ordinal(locale: &LocaleId, op: PluralOperands) -> PluralCategory {
    let n = op.i;
    let n10 = n % 10;
    let n100 = n % 100;

    match locale.language() {
        // English: 1st, 2nd, 3rd, 4th, 11th, 12th, 13th, 21st...
        "en" => {
            if n10 == 1 && n100 != 11 {
                PluralCategory::One
            } else if n10 == 2 && n100 != 12 {
                PluralCategory::Two
            } else if n10 == 3 && n100 != 13 {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }
        // Ukrainian: 3-й / 23-й (`few`), all others `other`.
        "uk" => {
            if n10 == 3 && n100 != 13 {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }
        // Belarusian: 2, 3, 22, 23 (`few`), excluding 12, 13.
        "be" => {
            if (n10 == 2 || n10 == 3) && n100 != 12 && n100 != 13 {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }
        // French / Swedish / Catalan / Hungarian / Italian / Georgian / Kazakh.
        "fr" | "ga" | "hy" | "ro" => {
            if n == 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
        "sv" => {
            if (n10 == 1 || n10 == 2) && n100 != 11 && n100 != 12 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
        "it" => {
            if matches!(n, 8 | 11 | 80 | 800) {
                PluralCategory::Many
            } else {
                PluralCategory::Other
            }
        }
        "hu" => {
            if n == 1 || n == 5 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
        "cy" => match n {
            0 | 7 | 8 | 9 => PluralCategory::Zero,
            1 => PluralCategory::One,
            2 => PluralCategory::Two,
            3 | 4 => PluralCategory::Few,
            5 | 6 => PluralCategory::Many,
            _ => PluralCategory::Other,
        },
        // Russian, German, Spanish, Japanese, Chinese, Arabic, Polish, etc. use uniform ordinal (`other`).
        _ => PluralCategory::Other,
    }
}
