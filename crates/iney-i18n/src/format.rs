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
    let mut buf = [0u8; 20];
    let mut n = value.unsigned_abs();
    let mut start = buf.len();
    if n == 0 {
        start -= 1;
        buf[start] = b'0';
    } else {
        while n > 0 {
            start -= 1;
            buf[start] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    let digits = &buf[start..];
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    push_grouped_ascii_digits(&mut out, digits, sym.group, sym.indian_grouping);
    out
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

    // Trim trailing zeros while preserving at least `min_f` digits.
    let mut frac_len = frac_part.len();
    while frac_len > min_f && frac_part.as_bytes()[frac_len - 1] == b'0' {
        frac_len -= 1;
    }

    let mut out = String::with_capacity(int_part.len() + int_part.len() / 3 + frac_len + 3);
    if neg {
        out.push('-');
    }
    push_grouped_ascii_digits(
        &mut out,
        int_part.as_bytes(),
        sym.group,
        sym.indian_grouping,
    );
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

#[derive(Debug, Clone, Copy)]
enum RelativeLang {
    En,
    Ru,
    Uk,
    De,
    Fr,
    Es,
    Ar,
    Ja,
    Zh,
}

impl RelativeLang {
    fn from_language(lang: &str) -> Self {
        match lang {
            "ru" => Self::Ru,
            "uk" => Self::Uk,
            "de" => Self::De,
            "fr" => Self::Fr,
            "es" => Self::Es,
            "ar" => Self::Ar,
            "ja" => Self::Ja,
            "zh" => Self::Zh,
            _ => Self::En,
        }
    }
}

/// Formats a relative duration in seconds (`< 0` = past, `> 0` = future) using CLDR plural rules.
///
/// Unsupported locales fall back atomically to English for the entire phrase so languages are
/// never mixed within a single output string.
///
/// Examples:
/// - `en`: `0` -> `"just now"`, `-180` -> `"3 minutes ago"`, `+3600` -> `"in 1 hour"`
/// - `ru`: `0` -> `"только что"`, `-180` -> `"3 минуты назад"`, `+3600` -> `"через 1 час"`
pub fn format_relative_time(locale: &LocaleId, delta_seconds: i64, style: RelativeStyle) -> String {
    let lang = RelativeLang::from_language(locale.language());
    let abs = delta_seconds.unsigned_abs();
    if abs < 15 {
        return String::from(match lang {
            RelativeLang::Ru => "только что",
            RelativeLang::Uk => "щойно",
            RelativeLang::De => "gerade eben",
            RelativeLang::Fr => "à l'instant",
            RelativeLang::Es => "ahora mismo",
            RelativeLang::Ar => "الآن",
            RelativeLang::Ja => "たった今",
            RelativeLang::Zh => "刚刚",
            RelativeLang::En => "just now",
        });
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
        return String::from(match (lang, is_future) {
            (RelativeLang::Ru, false) => "вчера",
            (RelativeLang::Ru | RelativeLang::Uk, true) => "завтра",
            (RelativeLang::Uk, false) => "учора",
            (RelativeLang::De, false) => "gestern",
            (RelativeLang::De, true) => "morgen",
            (RelativeLang::Fr, false) => "hier",
            (RelativeLang::Fr, true) => "demain",
            (RelativeLang::Es, false) => "ayer",
            (RelativeLang::Es, true) => "mañana",
            (RelativeLang::Ar, false) => "أمس",
            (RelativeLang::Ar, true) => "غداً",
            (RelativeLang::Ja, false) => "昨日",
            (RelativeLang::Ja, true) => "明日",
            (RelativeLang::Zh, false) => "昨天",
            (RelativeLang::Zh, true) => "明天",
            (RelativeLang::En, false) => "yesterday",
            (RelativeLang::En, true) => "tomorrow",
        });
    }

    let plural_locale = if matches!(lang, RelativeLang::En) {
        LocaleId::new("en")
    } else {
        locale.clone()
    };
    let cat = select_cardinal(&plural_locale, PluralOperands::from_u64(value));
    let num = format_int(locale, value as i64);
    let unit_str = localize_time_unit(lang, unit, cat, style);

    match (lang, is_future) {
        (RelativeLang::Ru | RelativeLang::Uk, true) => format!("через {num} {unit_str}"),
        (RelativeLang::Ru, false) => format!("{num} {unit_str} назад"),
        (RelativeLang::Uk, false) => format!("{num} {unit_str} тому"),
        (RelativeLang::De | RelativeLang::En, true) => format!("in {num} {unit_str}"),
        (RelativeLang::De, false) => format!("vor {num} {unit_str}"),
        (RelativeLang::Fr, true) => format!("dans {num} {unit_str}"),
        (RelativeLang::Fr, false) => format!("il y a {num} {unit_str}"),
        (RelativeLang::Es, true) => format!("dentro de {num} {unit_str}"),
        (RelativeLang::Es, false) => format!("hace {num} {unit_str}"),
        (RelativeLang::Ar, true) => format!("خلال {num} {unit_str}"),
        (RelativeLang::Ar, false) => format!("منذ {num} {unit_str}"),
        (RelativeLang::Ja, true) => format!("{num}{unit_str}後"),
        (RelativeLang::Ja | RelativeLang::Zh, false) => format!("{num}{unit_str}前"),
        (RelativeLang::Zh, true) => format!("{num}{unit_str}后"),
        (RelativeLang::En, false) => format!("{num} {unit_str} ago"),
    }
}

#[allow(clippy::too_many_lines)]
const fn localize_time_unit(
    lang: RelativeLang,
    unit: TimeUnit,
    cat: PluralCategory,
    style: RelativeStyle,
) -> &'static str {
    if matches!(style, RelativeStyle::Short) {
        return match lang {
            RelativeLang::Ru => match unit {
                TimeUnit::Second => "с",
                TimeUnit::Minute => "мин",
                TimeUnit::Hour => "ч",
                TimeUnit::Day => "дн",
                TimeUnit::Week => "нед",
                TimeUnit::Month => "мес",
                TimeUnit::Year => "г",
            },
            RelativeLang::Uk => match unit {
                TimeUnit::Second => "с",
                TimeUnit::Minute => "хв",
                TimeUnit::Hour => "год",
                TimeUnit::Day => "дн",
                TimeUnit::Week => "тиж",
                TimeUnit::Month => "міс",
                TimeUnit::Year => "р",
            },
            RelativeLang::De => match unit {
                TimeUnit::Second => "Sek.",
                TimeUnit::Minute => "Min.",
                TimeUnit::Hour => "Std.",
                TimeUnit::Day => "T.",
                TimeUnit::Week => "Wo.",
                TimeUnit::Month => "Mon.",
                TimeUnit::Year => "J.",
            },
            RelativeLang::Fr => match unit {
                TimeUnit::Second => "s",
                TimeUnit::Minute => "min",
                TimeUnit::Hour => "h",
                TimeUnit::Day => "j",
                TimeUnit::Week => "sem.",
                TimeUnit::Month => "m.",
                TimeUnit::Year => "a",
            },
            RelativeLang::Es => match unit {
                TimeUnit::Second => "s",
                TimeUnit::Minute => "min",
                TimeUnit::Hour => "h",
                TimeUnit::Day => "d",
                TimeUnit::Week => "sem.",
                TimeUnit::Month => "m",
                TimeUnit::Year => "a",
            },
            RelativeLang::Ja => match unit {
                TimeUnit::Second => "秒",
                TimeUnit::Minute => "分",
                TimeUnit::Hour => "時間",
                TimeUnit::Day => "日",
                TimeUnit::Week => "週",
                TimeUnit::Month => "か月",
                TimeUnit::Year => "年",
            },
            RelativeLang::Zh => match unit {
                TimeUnit::Second => "秒",
                TimeUnit::Minute => "分钟",
                TimeUnit::Hour => "小时",
                TimeUnit::Day => "天",
                TimeUnit::Week => "周",
                TimeUnit::Month => "个月",
                TimeUnit::Year => "年",
            },
            RelativeLang::Ar => match unit {
                TimeUnit::Second => "ث",
                TimeUnit::Minute => "د",
                TimeUnit::Hour => "س",
                TimeUnit::Day => "ي",
                TimeUnit::Week => "أ",
                TimeUnit::Month => "ش",
                TimeUnit::Year => "سنة",
            },
            RelativeLang::En => match unit {
                TimeUnit::Second => "s",
                TimeUnit::Minute => "min",
                TimeUnit::Hour => "h",
                TimeUnit::Day => "d",
                TimeUnit::Week => "wk",
                TimeUnit::Month => "mo",
                TimeUnit::Year => "yr",
            },
        };
    }

    match lang {
        // Russian (accusative/genitive forms matching "через X ..." & "X ... назад").
        RelativeLang::Ru => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "секунду",
            (TimeUnit::Second, PluralCategory::Few) => "секунды",
            (TimeUnit::Second, _) => "секунд",
            (TimeUnit::Minute, PluralCategory::One) => "минуту",
            (TimeUnit::Minute, PluralCategory::Few) => "минуты",
            (TimeUnit::Minute, _) => "минут",
            (TimeUnit::Hour, PluralCategory::One) => "час",
            (TimeUnit::Hour, PluralCategory::Few) => "часа",
            (TimeUnit::Hour, _) => "часов",
            (TimeUnit::Day, PluralCategory::One) => "день",
            (TimeUnit::Day, PluralCategory::Few) => "дня",
            (TimeUnit::Day, _) => "дней",
            (TimeUnit::Week, PluralCategory::One) => "неделю",
            (TimeUnit::Week, PluralCategory::Few) => "недели",
            (TimeUnit::Week, _) => "недель",
            (TimeUnit::Month, PluralCategory::One) => "месяц",
            (TimeUnit::Month, PluralCategory::Few) => "месяца",
            (TimeUnit::Month, _) => "месяцев",
            (TimeUnit::Year, PluralCategory::One) => "год",
            (TimeUnit::Year, PluralCategory::Few) => "года",
            (TimeUnit::Year, _) => "лет",
        },
        // Ukrainian (accusative/genitive forms matching "через X ..." & "X ... тому").
        RelativeLang::Uk => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "секунду",
            (TimeUnit::Second, PluralCategory::Few) => "секунди",
            (TimeUnit::Second, _) => "секунд",
            (TimeUnit::Minute, PluralCategory::One) => "хвилину",
            (TimeUnit::Minute, PluralCategory::Few) => "хвилини",
            (TimeUnit::Minute, _) => "хвилин",
            (TimeUnit::Hour, PluralCategory::One) => "годину",
            (TimeUnit::Hour, PluralCategory::Few) => "години",
            (TimeUnit::Hour, _) => "годин",
            (TimeUnit::Day, PluralCategory::One) => "день",
            (TimeUnit::Day, PluralCategory::Few) => "дні",
            (TimeUnit::Day, _) => "днів",
            (TimeUnit::Week, PluralCategory::One) => "тиждень",
            (TimeUnit::Week, PluralCategory::Few) => "тижні",
            (TimeUnit::Week, _) => "тижнів",
            (TimeUnit::Month, PluralCategory::One) => "місяць",
            (TimeUnit::Month, PluralCategory::Few) => "місяці",
            (TimeUnit::Month, _) => "місяців",
            (TimeUnit::Year, PluralCategory::One) => "рік",
            (TimeUnit::Year, PluralCategory::Few) => "роки",
            (TimeUnit::Year, _) => "років",
        },
        // German.
        RelativeLang::De => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "Sekunde",
            (TimeUnit::Second, _) => "Sekunden",
            (TimeUnit::Minute, PluralCategory::One) => "Minute",
            (TimeUnit::Minute, _) => "Minuten",
            (TimeUnit::Hour, PluralCategory::One) => "Stunde",
            (TimeUnit::Hour, _) => "Stunden",
            (TimeUnit::Day, PluralCategory::One) => "Tag",
            (TimeUnit::Day, _) => "Tagen",
            (TimeUnit::Week, PluralCategory::One) => "Woche",
            (TimeUnit::Week, _) => "Wochen",
            (TimeUnit::Month, PluralCategory::One) => "Monat",
            (TimeUnit::Month, _) => "Monaten",
            (TimeUnit::Year, PluralCategory::One) => "Jahr",
            (TimeUnit::Year, _) => "Jahren",
        },
        // French.
        RelativeLang::Fr => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "seconde",
            (TimeUnit::Second, _) => "secondes",
            (TimeUnit::Minute, PluralCategory::One) => "minute",
            (TimeUnit::Minute, _) => "minutes",
            (TimeUnit::Hour, PluralCategory::One) => "heure",
            (TimeUnit::Hour, _) => "heures",
            (TimeUnit::Day, PluralCategory::One) => "jour",
            (TimeUnit::Day, _) => "jours",
            (TimeUnit::Week, PluralCategory::One) => "semaine",
            (TimeUnit::Week, _) => "semaines",
            (TimeUnit::Month, _) => "mois",
            (TimeUnit::Year, PluralCategory::One) => "an",
            (TimeUnit::Year, _) => "ans",
        },
        // Spanish.
        RelativeLang::Es => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "segundo",
            (TimeUnit::Second, _) => "segundos",
            (TimeUnit::Minute, PluralCategory::One) => "minuto",
            (TimeUnit::Minute, _) => "minutos",
            (TimeUnit::Hour, PluralCategory::One) => "hora",
            (TimeUnit::Hour, _) => "horas",
            (TimeUnit::Day, PluralCategory::One) => "día",
            (TimeUnit::Day, _) => "días",
            (TimeUnit::Week, PluralCategory::One) => "semana",
            (TimeUnit::Week, _) => "semanas",
            (TimeUnit::Month, PluralCategory::One) => "mes",
            (TimeUnit::Month, _) => "meses",
            (TimeUnit::Year, PluralCategory::One) => "año",
            (TimeUnit::Year, _) => "años",
        },
        // Arabic.
        RelativeLang::Ar => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::Few) => "ثوانٍ",
            (TimeUnit::Second, _) => "ثانية",
            (TimeUnit::Minute, PluralCategory::Few) => "دقائق",
            (TimeUnit::Minute, _) => "دقيقة",
            (TimeUnit::Hour, PluralCategory::Few) => "ساعات",
            (TimeUnit::Hour, _) => "ساعة",
            (TimeUnit::Day, PluralCategory::One) => "يوم",
            (TimeUnit::Day, PluralCategory::Few) => "أيام",
            (TimeUnit::Day, _) => "يوماً",
            (TimeUnit::Week, PluralCategory::One) => "أسبوع",
            (TimeUnit::Week, PluralCategory::Few) => "أسابيع",
            (TimeUnit::Week, _) => "أسبوعاً",
            (TimeUnit::Month, PluralCategory::One) => "شهر",
            (TimeUnit::Month, PluralCategory::Few) => "أشهر",
            (TimeUnit::Month, _) => "شهراً",
            (TimeUnit::Year, PluralCategory::Few) => "سنوات",
            (TimeUnit::Year, _) => "سنة",
        },
        // Japanese.
        RelativeLang::Ja => match unit {
            TimeUnit::Second => "秒",
            TimeUnit::Minute => "分",
            TimeUnit::Hour => "時間",
            TimeUnit::Day => "日",
            TimeUnit::Week => "週間",
            TimeUnit::Month => "か月",
            TimeUnit::Year => "年",
        },
        // Chinese.
        RelativeLang::Zh => match unit {
            TimeUnit::Second => "秒",
            TimeUnit::Minute => "分钟",
            TimeUnit::Hour => "小时",
            TimeUnit::Day => "天",
            TimeUnit::Week => "周",
            TimeUnit::Month => "个月",
            TimeUnit::Year => "年",
        },
        // English.
        RelativeLang::En => match (unit, cat) {
            (TimeUnit::Second, PluralCategory::One) => "second",
            (TimeUnit::Second, _) => "seconds",
            (TimeUnit::Minute, PluralCategory::One) => "minute",
            (TimeUnit::Minute, _) => "minutes",
            (TimeUnit::Hour, PluralCategory::One) => "hour",
            (TimeUnit::Hour, _) => "hours",
            (TimeUnit::Day, PluralCategory::One) => "day",
            (TimeUnit::Day, _) => "days",
            (TimeUnit::Week, PluralCategory::One) => "week",
            (TimeUnit::Week, _) => "weeks",
            (TimeUnit::Month, PluralCategory::One) => "month",
            (TimeUnit::Month, _) => "months",
            (TimeUnit::Year, PluralCategory::One) => "year",
            (TimeUnit::Year, _) => "years",
        },
    }
}

fn push_grouped_ascii_digits(out: &mut String, digits: &[u8], sep: char, indian: bool) {
    let len = digits.len();
    if len <= 3 {
        for &b in digits {
            out.push(char::from(b));
        }
        return;
    }
    for (idx, &b) in digits.iter().enumerate() {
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
        out.push(char::from(b));
    }
}
