//! Locale-aware formatting for numbers, percentages, currencies, byte sizes, lists, and relative time.

use crate::locale::LocaleId;
use crate::plural::{PluralCategory, PluralOperands, select_cardinal};

/// Grouping and decimal conventions for a locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberSymbols {
    pub decimal: char,
    pub group: char,
    pub percent_space: bool,
    pub currency_prefix: bool,
    pub currency_space: bool,
    pub indian_grouping: bool,
}

impl NumberSymbols {
    pub fn for_locale(locale: &LocaleId) -> Self {
        let lang = locale.language();
        let region = locale.region();

        let indian_grouping =
            matches!(lang, "hi" | "bn" | "gu" | "kn" | "mr" | "ta" | "te") || region == Some("IN");

        match lang {
            "ru" | "uk" | "be" | "pl" | "cs" | "sk" | "sv" | "fi" | "nb" | "nn" | "et" | "lv"
            | "lt" | "bg" | "kk" | "fr" => Self {
                decimal: ',',
                group: '\u{00A0}',
                percent_space: true,
                currency_prefix: false,
                currency_space: true,
                indian_grouping: false,
            },
            "de" | "es" | "it" | "pt" | "nl" | "da" | "tr" | "el" | "ro" | "sr" | "hr" | "sl"
            | "bs" | "id" | "vi" => {
                let prefix = matches!(lang, "nl" | "pt" | "tr" | "id")
                    || (lang == "es" && matches!(region, Some("MX" | "AR" | "CO" | "CL" | "419")));
                Self {
                    decimal: ',',
                    group: '.',
                    percent_space: matches!(lang, "de" | "el" | "ro"),
                    currency_prefix: prefix,
                    currency_space: !matches!(lang, "tr" | "id"),
                    indian_grouping: false,
                }
            }
            "ar" => Self {
                decimal: '.',
                group: ',',
                percent_space: false,
                currency_prefix: false,
                currency_space: true,
                indian_grouping: false,
            },
            "ja" | "zh" | "ko" | "th" | "he" => Self {
                decimal: '.',
                group: ',',
                percent_space: false,
                currency_prefix: true,
                currency_space: false,
                indian_grouping: false,
            },
            _ => Self {
                decimal: '.',
                group: ',',
                percent_space: false,
                currency_prefix: true,
                currency_space: false,
                indian_grouping,
            },
        }
    }
}

/// Formats a signed 64-bit integer with locale-appropriate thousands separators.
pub fn format_int(locale: &LocaleId, value: i64) -> String {
    let sym = NumberSymbols::for_locale(locale);
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let grouped = group_digits(&digits, sym.group, sym.indian_grouping);
    if neg { format!("-{grouped}") } else { grouped }
}

/// Formats a floating-point number with locale decimal/group separators and bounded precision.
pub fn format_float(locale: &LocaleId, value: f64, min_frac: usize, max_frac: usize) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let sym = NumberSymbols::for_locale(locale);
    let max_f = max_frac.min(12);
    let min_f = min_frac.min(max_f);
    let neg = value.is_sign_negative() && value != 0.0;
    let abs = value.abs();

    let raw = format!("{abs:.max_f$}");
    let (int_part, frac_part) = raw
        .split_once('.')
        .map_or((raw.as_str(), ""), |(l, r)| (l, r));
    let grouped_int = group_digits(int_part, sym.group, sym.indian_grouping);

    // Trim trailing zeros while preserving at least `min_f` digits.
    let mut frac_len = frac_part.len();
    while frac_len > min_f && frac_part.as_bytes()[frac_len - 1] == b'0' {
        frac_len -= 1;
    }

    let mut out = String::with_capacity(grouped_int.len() + frac_len + 2);
    if neg {
        out.push('-');
    }
    out.push_str(&grouped_int);
    if frac_len > 0 {
        out.push(sym.decimal);
        out.push_str(&frac_part[..frac_len]);
    }
    out
}

/// Formats a ratio (`0.845` -> `"84.5%"` in `en`, `"84,5\u{00A0}%"` in `ru`/`fr`).
pub fn format_percent(locale: &LocaleId, ratio: f64, max_frac: usize) -> String {
    let sym = NumberSymbols::for_locale(locale);
    let num = format_float(locale, ratio * 100.0, 0, max_frac);
    if sym.percent_space {
        format!("{num}\u{00A0}%")
    } else {
        format!("{num}%")
    }
}

/// Formats a monetary amount using ISO 4217 currency code (`USD`, `EUR`, `RUB`, `JPY`, ...).
pub fn format_currency(locale: &LocaleId, amount: f64, code: &str) -> String {
    let sym = NumberSymbols::for_locale(locale);
    let upper = code.trim().to_ascii_uppercase();
    let (glyph, decimals) = match upper.as_str() {
        "USD" => ("$", 2),
        "EUR" => ("€", 2),
        "RUB" => ("₽", 2),
        "GBP" => ("£", 2),
        "UAH" => ("₴", 2),
        "JPY" => ("¥", 0),
        "CNY" => ("¥", 2),
        "KRW" => ("₩", 0),
        "TRY" => ("₺", 2),
        "INR" => ("₹", 2),
        "ILS" => ("₪", 2),
        "PLN" => ("zł", 2),
        "SAR" => ("SAR", 2),
        "AED" => ("AED", 2),
        "CHF" => ("CHF", 2),
        "BTC" => ("₿", 4),
        _ => (upper.as_str(), 2),
    };

    let neg = amount.is_sign_negative() && amount != 0.0;
    let abs_num = format_float(locale, amount.abs(), decimals, decimals);
    let sep = if sym.currency_space
        || glyph.len() > 3
        || glyph.bytes().all(|b| b.is_ascii_alphabetic())
    {
        "\u{00A0}"
    } else {
        ""
    };
    let sign = if neg { "-" } else { "" };

    if sym.currency_prefix {
        format!("{sign}{glyph}{sep}{abs_num}")
    } else {
        format!("{sign}{abs_num}{sep}{glyph}")
    }
}

/// Formats a byte count using locale-aware units (`"2.0 KB"` in `en`, `"2,0 КБ"` in `ru`).
pub fn format_bytes(locale: &LocaleId, bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let units: [&str; 5] = match locale.language() {
        "ru" | "uk" | "be" => ["Б", "КБ", "МБ", "ГБ", "ТБ"],
        "fr" => ["o", "Ko", "Mo", "Go", "To"],
        "ar" => ["بايت", "ك.ب", "م.ب", "ج.ب", "ت.ب"],
        _ => ["B", "KB", "MB", "GB", "TB"],
    };

    let val = bytes as f64;
    if bytes < 1024 {
        return format!("{} {}", format_int(locale, bytes as i64), units[0]);
    }
    let mut scaled = val / KB;
    let mut unit_idx = 1_usize;
    while scaled >= KB && unit_idx + 1 < units.len() {
        scaled /= KB;
        unit_idx += 1;
    }
    let digits = usize::from(scaled < 100.0);
    format!(
        "{} {}",
        format_float(locale, scaled, digits, digits),
        units[unit_idx]
    )
}

/// Conjunction style for [`format_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ListStyle {
    #[default]
    And,
    Or,
    Narrow,
}

/// Formats a slice of items into a grammatically natural localized list.
pub fn format_list(locale: &LocaleId, items: &[&str], style: ListStyle) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [a, b] => {
            let pair = match (locale.language(), style) {
                (_, ListStyle::Narrow) => ", ",
                ("ru", ListStyle::And) => " и ",
                ("ru", ListStyle::Or) => " или ",
                ("uk", ListStyle::And) => " та ",
                ("uk", ListStyle::Or) => " або ",
                ("de", ListStyle::And) => " und ",
                ("de", ListStyle::Or) => " oder ",
                ("fr", ListStyle::And) => " et ",
                ("fr" | "pt", ListStyle::Or) => " ou ",
                ("es", ListStyle::And) => " y ",
                ("es" | "it", ListStyle::Or) => " o ",
                ("it" | "pt", ListStyle::And) => " e ",
                ("pl", ListStyle::And) => " i ",
                ("pl", ListStyle::Or) => " lub ",
                ("ar", ListStyle::And) => " و",
                ("ar", ListStyle::Or) => " أو ",
                ("ja", ListStyle::And) => "と",
                ("ja", ListStyle::Or) => "または",
                ("zh", ListStyle::And) => "和",
                ("zh", ListStyle::Or) => "或",
                (_, ListStyle::And) => " and ",
                (_, ListStyle::Or) => " or ",
            };
            format!("{a}{pair}{b}")
        }
        many => {
            let mid_sep = match locale.language() {
                "ja" | "zh" => "、",
                "ar" => "، ",
                _ => ", ",
            };
            let end_sep = match (locale.language(), style) {
                ("ja" | "zh", ListStyle::Narrow) | ("ja", ListStyle::And) => "、",
                (_, ListStyle::Narrow) => ", ",
                ("ru", ListStyle::And) => " и ",
                ("ru", ListStyle::Or) => " или ",
                ("uk", ListStyle::And) => " та ",
                ("uk", ListStyle::Or) => " або ",
                ("de", ListStyle::And) => " und ",
                ("de", ListStyle::Or) => " oder ",
                ("fr", ListStyle::And) => " et ",
                ("fr" | "pt", ListStyle::Or) => " ou ",
                ("es", ListStyle::And) => " y ",
                ("es" | "it", ListStyle::Or) => " o ",
                ("it" | "pt", ListStyle::And) => " e ",
                ("pl", ListStyle::And) => " i ",
                ("pl", ListStyle::Or) => " lub ",
                ("ar", ListStyle::And) => "، و",
                ("ar", ListStyle::Or) => "، أو ",
                ("ja", ListStyle::Or) => "、または",
                ("zh", ListStyle::And) => "和",
                ("zh", ListStyle::Or) => "或",
                ("en", ListStyle::And) => ", and ",
                ("en", ListStyle::Or) => ", or ",
                (_, ListStyle::And) => " and ",
                (_, ListStyle::Or) => " or ",
            };
            let last = many.len() - 1;
            let mut out = String::new();
            for (i, item) in many.iter().enumerate() {
                if i > 0 {
                    out.push_str(if i == last { end_sep } else { mid_sep });
                }
                out.push_str(item);
            }
            out
        }
    }
}

/// Verbosity for [`format_relative_time`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RelativeStyle {
    #[default]
    Long,
    Short,
}

#[derive(Debug, Clone, Copy)]
enum TimeUnit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

/// Formats a relative duration in seconds (`< 0` = past, `> 0` = future) using CLDR plural rules.
///
/// Examples:
/// - `en`: `0` -> `"just now"`, `-180` -> `"3 minutes ago"`, `+3600` -> `"in 1 hour"`
/// - `ru`: `0` -> `"только что"`, `-180` -> `"3 минуты назад"`, `+3600` -> `"через 1 час"`
pub fn format_relative_time(locale: &LocaleId, delta_seconds: i64, style: RelativeStyle) -> String {
    let abs = delta_seconds.unsigned_abs();
    if abs < 15 {
        return match locale.language() {
            "ru" => String::from("только что"),
            "uk" => String::from("щойно"),
            "de" => String::from("gerade eben"),
            "fr" => String::from("à l'instant"),
            "es" => String::from("ahora mismo"),
            "ar" => String::from("الآن"),
            "ja" => String::from("たった今"),
            "zh" => String::from("刚刚"),
            _ => String::from("just now"),
        };
    }

    let is_future = delta_seconds > 0;
    let (value, unit) = if abs < 60 {
        (abs, TimeUnit::Second)
    } else if abs < 3_600 {
        (abs / 60, TimeUnit::Minute)
    } else if abs < 86_400 {
        (abs / 3_600, TimeUnit::Hour)
    } else if abs < 604_800 {
        (abs / 86_400, TimeUnit::Day)
    } else if abs < 2_592_000 {
        (abs / 604_800, TimeUnit::Week)
    } else if abs < 31_536_000 {
        (abs / 2_592_000, TimeUnit::Month)
    } else {
        (abs / 31_536_000, TimeUnit::Year)
    };

    // Natural "yesterday" / "tomorrow" in Long style when exactly 1 day away.
    if matches!(style, RelativeStyle::Long) && matches!(unit, TimeUnit::Day) && value == 1 {
        return match (locale.language(), is_future) {
            ("ru", false) => String::from("вчера"),
            ("ru" | "uk", true) => String::from("завтра"),
            ("uk", false) => String::from("учора"),
            ("de", false) => String::from("gestern"),
            ("de", true) => String::from("morgen"),
            ("fr", false) => String::from("hier"),
            ("fr", true) => String::from("demain"),
            ("es", false) => String::from("ayer"),
            ("es", true) => String::from("mañana"),
            ("ar", false) => String::from("أمس"),
            ("ar", true) => String::from("غداً"),
            ("ja", false) => String::from("昨日"),
            ("ja", true) => String::from("明日"),
            ("zh", false) => String::from("昨天"),
            ("zh", true) => String::from("明天"),
            (_, false) => String::from("yesterday"),
            (_, true) => String::from("tomorrow"),
        };
    }

    let cat = select_cardinal(locale, PluralOperands::from_u64(value));
    let num = format_int(locale, value as i64);
    let unit_str = localize_time_unit(locale.language(), unit, cat, style);

    match (locale.language(), is_future) {
        ("ru" | "uk", true) => format!("через {num} {unit_str}"),
        ("ru", false) => format!("{num} {unit_str} назад"),
        ("uk", false) => format!("{num} {unit_str} тому"),
        ("de", false) => format!("vor {num} {unit_str}"),
        ("fr", true) => format!("dans {num} {unit_str}"),
        ("fr", false) => format!("il y a {num} {unit_str}"),
        ("es", true) => format!("dentro de {num} {unit_str}"),
        ("es", false) => format!("hace {num} {unit_str}"),
        ("ar", true) => format!("خلال {num} {unit_str}"),
        ("ar", false) => format!("منذ {num} {unit_str}"),
        ("ja", true) => format!("{num}{unit_str}後"),
        ("ja" | "zh", false) => format!("{num}{unit_str}前"),
        ("zh", true) => format!("{num}{unit_str}后"),
        (_, true) => format!("in {num} {unit_str}"),
        (_, false) => format!("{num} {unit_str} ago"),
    }
}

fn localize_time_unit(
    lang: &str,
    unit: TimeUnit,
    cat: PluralCategory,
    style: RelativeStyle,
) -> &'static str {
    if matches!(style, RelativeStyle::Short) {
        return match (lang, unit) {
            ("ru" | "uk", TimeUnit::Second) => "с",
            ("ru" | "uk", TimeUnit::Minute) => "мин",
            ("ru", TimeUnit::Hour) => "ч",
            ("uk", TimeUnit::Hour) => "год",
            ("ru" | "uk", TimeUnit::Day) => "дн",
            ("ru", TimeUnit::Week) => "нед",
            ("uk", TimeUnit::Week) => "тиж",
            ("ru", TimeUnit::Month) => "мес",
            ("uk", TimeUnit::Month) => "міс",
            ("ru", TimeUnit::Year) => "г",
            ("uk", TimeUnit::Year) => "р",
            ("de", TimeUnit::Second) => "Sek.",
            ("de", TimeUnit::Minute) => "Min.",
            ("de", TimeUnit::Hour) => "Std.",
            ("de", TimeUnit::Day) => "T.",
            ("de", TimeUnit::Week) => "Wo.",
            ("de", TimeUnit::Month) => "Mon.",
            ("de", TimeUnit::Year) => "J.",
            ("ja" | "zh", TimeUnit::Second) => "秒",
            ("ja", TimeUnit::Minute) => "分",
            ("ja", TimeUnit::Hour) => "時間",
            ("ja", TimeUnit::Day) => "日",
            ("ja", TimeUnit::Week) => "週",
            ("ja", TimeUnit::Month) => "か月",
            ("ja" | "zh", TimeUnit::Year) => "年",
            ("zh", TimeUnit::Minute) => "分钟",
            ("zh", TimeUnit::Hour) => "小时",
            ("zh", TimeUnit::Day) => "天",
            ("zh", TimeUnit::Week) => "周",
            ("zh", TimeUnit::Month) => "个月",
            ("ar", TimeUnit::Second) => "ث",
            ("ar", TimeUnit::Minute) => "د",
            ("ar", TimeUnit::Hour) => "س",
            ("ar", TimeUnit::Day) => "ي",
            ("ar", TimeUnit::Week) => "أ",
            ("ar", TimeUnit::Month) => "ش",
            ("ar", TimeUnit::Year) => "سنة",
            (_, TimeUnit::Second) => "s",
            (_, TimeUnit::Minute) => "min",
            (_, TimeUnit::Hour) => "h",
            (_, TimeUnit::Day) => "d",
            (_, TimeUnit::Week) => "wk",
            (_, TimeUnit::Month) => "mo",
            (_, TimeUnit::Year) => "yr",
        };
    }

    match (lang, unit, cat) {
        // Russian (accusative/genitive forms matching "через X ..." & "X ... назад").
        ("ru", TimeUnit::Second, PluralCategory::One) => "секунду",
        ("ru", TimeUnit::Second, PluralCategory::Few) => "секунды",
        ("ru", TimeUnit::Second, _) => "секунд",
        ("ru", TimeUnit::Minute, PluralCategory::One) => "минуту",
        ("ru", TimeUnit::Minute, PluralCategory::Few) => "минуты",
        ("ru", TimeUnit::Minute, _) => "минут",
        ("ru", TimeUnit::Hour, PluralCategory::One) => "час",
        ("ru", TimeUnit::Hour, PluralCategory::Few) => "часа",
        ("ru", TimeUnit::Hour, _) => "часов",
        ("ru", TimeUnit::Day, PluralCategory::One) => "день",
        ("ru", TimeUnit::Day, PluralCategory::Few) => "дня",
        ("ru", TimeUnit::Day, _) => "дней",
        ("ru", TimeUnit::Week, PluralCategory::One) => "неделю",
        ("ru", TimeUnit::Week, PluralCategory::Few) => "недели",
        ("ru", TimeUnit::Week, _) => "недель",
        ("ru", TimeUnit::Month, PluralCategory::One) => "месяц",
        ("ru", TimeUnit::Month, PluralCategory::Few) => "месяца",
        ("ru", TimeUnit::Month, _) => "месяцев",
        ("ru", TimeUnit::Year, PluralCategory::One) => "год",
        ("ru", TimeUnit::Year, PluralCategory::Few) => "года",
        ("ru", TimeUnit::Year, _) => "лет",

        // German.
        ("de", TimeUnit::Second, PluralCategory::One) => "Sekunde",
        ("de", TimeUnit::Second, _) => "Sekunden",
        ("de", TimeUnit::Minute, PluralCategory::One) => "Minute",
        ("de", TimeUnit::Minute, _) => "Minuten",
        ("de", TimeUnit::Hour, PluralCategory::One) => "Stunde",
        ("de", TimeUnit::Hour, _) => "Stunden",
        ("de", TimeUnit::Day, PluralCategory::One) => "Tag",
        ("de", TimeUnit::Day, _) => "Tagen",
        ("de", TimeUnit::Week, PluralCategory::One) => "Woche",
        ("de", TimeUnit::Week, _) => "Wochen",
        ("de", TimeUnit::Month, PluralCategory::One) => "Monat",
        ("de", TimeUnit::Month, _) => "Monaten",
        ("de", TimeUnit::Year, PluralCategory::One) => "Jahr",
        ("de", TimeUnit::Year, _) => "Jahren",

        // Arabic.
        ("ar", TimeUnit::Second, PluralCategory::Few) => "ثوانٍ",
        ("ar", TimeUnit::Second, _) => "ثانية",
        ("ar", TimeUnit::Minute, PluralCategory::Few) => "دقائق",
        ("ar", TimeUnit::Minute, _) => "دقيقة",
        ("ar", TimeUnit::Hour, PluralCategory::Few) => "ساعات",
        ("ar", TimeUnit::Hour, _) => "ساعة",
        ("ar", TimeUnit::Day, PluralCategory::One) => "يوم",
        ("ar", TimeUnit::Day, PluralCategory::Few) => "أيام",
        ("ar", TimeUnit::Day, _) => "يوماً",
        ("ar", TimeUnit::Week, PluralCategory::One) => "أسبوع",
        ("ar", TimeUnit::Week, PluralCategory::Few) => "أسابيع",
        ("ar", TimeUnit::Week, _) => "أسبوعاً",
        ("ar", TimeUnit::Month, PluralCategory::One) => "شهر",
        ("ar", TimeUnit::Month, PluralCategory::Few) => "أشهر",
        ("ar", TimeUnit::Month, _) => "شهراً",
        ("ar", TimeUnit::Year, PluralCategory::Few) => "سنوات",
        ("ar", TimeUnit::Year, _) => "سنة",

        // Japanese & Chinese.
        ("ja" | "zh", TimeUnit::Second, _) => "秒",
        ("ja", TimeUnit::Minute, _) => "分",
        ("ja", TimeUnit::Hour, _) => "時間",
        ("ja", TimeUnit::Day, _) => "日",
        ("ja", TimeUnit::Week, _) => "週間",
        ("ja", TimeUnit::Month, _) => "か月",
        ("ja" | "zh", TimeUnit::Year, _) => "年",
        ("zh", TimeUnit::Minute, _) => "分钟",
        ("zh", TimeUnit::Hour, _) => "小时",
        ("zh", TimeUnit::Day, _) => "天",
        ("zh", TimeUnit::Week, _) => "周",
        ("zh", TimeUnit::Month, _) => "个月",

        // English / fallback.
        (_, TimeUnit::Second, PluralCategory::One) => "second",
        (_, TimeUnit::Second, _) => "seconds",
        (_, TimeUnit::Minute, PluralCategory::One) => "minute",
        (_, TimeUnit::Minute, _) => "minutes",
        (_, TimeUnit::Hour, PluralCategory::One) => "hour",
        (_, TimeUnit::Hour, _) => "hours",
        (_, TimeUnit::Day, PluralCategory::One) => "day",
        (_, TimeUnit::Day, _) => "days",
        (_, TimeUnit::Week, PluralCategory::One) => "week",
        (_, TimeUnit::Week, _) => "weeks",
        (_, TimeUnit::Month, PluralCategory::One) => "month",
        (_, TimeUnit::Month, _) => "months",
        (_, TimeUnit::Year, PluralCategory::One) => "year",
        (_, TimeUnit::Year, _) => "years",
    }
}

fn group_digits(digits: &str, sep: char, indian: bool) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_owned();
    }
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        let from_right = len - idx;
        if idx > 0 {
            let need_sep = if indian {
                from_right == 3 || (from_right > 3 && (from_right - 3).is_multiple_of(2))
            } else {
                from_right.is_multiple_of(3)
            };
            if need_sep {
                out.push(sep);
            }
        }
        out.push(ch);
    }
    out
}
