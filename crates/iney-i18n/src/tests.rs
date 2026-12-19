//! Comprehensive tests covering locale negotiation, CLDR plurals, message AST, formatters,
//! JSON/KV loaders, catalog auditing, pseudo-localization, and reactive signal propagation.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    Catalog, ListStyle, LocaleId, MissingKeyPolicy, PluralCategory, PluralOperands, RelativeStyle,
    TextDirection, format_bytes, format_currency, format_float, format_int, format_list,
    format_percent, format_relative_time, i18n_args, negotiate_locale, parse_json_messages,
    parse_kv_messages, pseudo_localize, select_cardinal, select_ordinal,
};

static DIR_SEQ: AtomicU64 = AtomicU64::new(1);

#[test]
fn locale_parsing_canonicalization_fallbacks_rtl_and_negotiation() {
    let ru = LocaleId::parse("ru_RU.UTF-8").expect("parse ru_RU.UTF-8");
    assert_eq!(ru.as_str(), "ru-RU");
    assert_eq!(ru.language(), "ru");
    assert_eq!(ru.region(), Some("RU"));
    assert_eq!(ru.direction(), TextDirection::Ltr);
    assert_eq!(ru.native_name(), "Русский");

    let sr = LocaleId::parse("sr_RS@latin").expect("parse sr_RS@latin");
    assert_eq!(sr.as_str(), "sr-Latn-RS");
    assert_eq!(sr.script(), Some("Latn"));
    let chain: Vec<String> = sr
        .fallback_chain()
        .into_iter()
        .map(|l| l.to_string())
        .collect();
    assert_eq!(chain, vec!["sr-Latn-RS", "sr-Latn", "sr-RS", "sr"]);

    let he = LocaleId::parse("iw-IL").expect("legacy iw -> he");
    assert_eq!(he.as_str(), "he-IL");
    assert!(he.is_rtl());

    let ar = LocaleId::new("ar-SA");
    assert!(ar.is_rtl());
    assert_eq!(ar.native_name(), "العربية");

    let posix_c = LocaleId::parse("C").expect("POSIX C");
    assert_eq!(posix_c.as_str(), "en");

    assert!(LocaleId::parse("").is_err());
    assert!(LocaleId::parse("1234").is_err());

    let avail = vec![
        LocaleId::new("en-US"),
        LocaleId::new("ru"),
        LocaleId::new("zh-Hans-CN"),
    ];
    let default = LocaleId::new("en-US");
    assert_eq!(
        negotiate_locale(&[LocaleId::new("ru-BY")], &avail, &default),
        LocaleId::new("ru")
    );
    assert_eq!(
        negotiate_locale(&[LocaleId::new("zh-Hans")], &avail, &default),
        LocaleId::new("zh-Hans-CN")
    );
    assert_eq!(
        negotiate_locale(&[LocaleId::new("fr-FR")], &avail, &default),
        LocaleId::new("en-US")
    );
}

#[test]
fn cldr_cardinal_and_ordinal_plural_rules_match_unicode_spec() {
    let ru = LocaleId::new("ru-RU");
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(0)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(1)),
        PluralCategory::One
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(2)),
        PluralCategory::Few
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(4)),
        PluralCategory::Few
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(5)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(11)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(12)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(14)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(21)),
        PluralCategory::One
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(22)),
        PluralCategory::Few
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_u64(25)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ru, PluralOperands::from_f64(1.5)),
        PluralCategory::Other
    );

    // Polish: 1 -> One, 21 -> Many (unlike Russian!).
    let pl = LocaleId::new("pl");
    assert_eq!(
        select_cardinal(&pl, PluralOperands::from_u64(1)),
        PluralCategory::One
    );
    assert_eq!(
        select_cardinal(&pl, PluralOperands::from_u64(21)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&pl, PluralOperands::from_u64(22)),
        PluralCategory::Few
    );

    // Arabic: all 6 CLDR categories!
    let ar = LocaleId::new("ar-SA");
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(0)),
        PluralCategory::Zero
    );
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(1)),
        PluralCategory::One
    );
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(2)),
        PluralCategory::Two
    );
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(5)),
        PluralCategory::Few
    );
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(11)),
        PluralCategory::Many
    );
    assert_eq!(
        select_cardinal(&ar, PluralOperands::from_u64(100)),
        PluralCategory::Other
    );

    // English ordinals: 1st, 2nd, 3rd, 4th, 11th, 12th, 13th, 21st, 22nd, 23rd.
    let en = LocaleId::new("en-US");
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(1)),
        PluralCategory::One
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(2)),
        PluralCategory::Two
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(3)),
        PluralCategory::Few
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(4)),
        PluralCategory::Other
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(11)),
        PluralCategory::Other
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(21)),
        PluralCategory::One
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(22)),
        PluralCategory::Two
    );
    assert_eq!(
        select_ordinal(&en, PluralOperands::from_u64(23)),
        PluralCategory::Few
    );

    // Japanese: no plural inflection.
    let ja = LocaleId::new("ja-JP");
    assert_eq!(
        select_cardinal(&ja, PluralOperands::from_u64(1)),
        PluralCategory::Other
    );
    assert_eq!(
        select_cardinal(&ja, PluralOperands::from_u64(5)),
        PluralCategory::Other
    );
}

#[test]
fn locale_formatters_handle_numbers_currency_percent_bytes_lists_and_relative_time() {
    let en = LocaleId::new("en-US");
    let ru = LocaleId::new("ru-RU");
    let de = LocaleId::new("de-DE");
    let hi = LocaleId::new("hi-IN");
    let ja = LocaleId::new("ja-JP");

    assert_eq!(format_int(&en, 1_234_567), "1,234,567");
    assert_eq!(format_int(&ru, 1_234_567), "1\u{00A0}234\u{00A0}567");
    assert_eq!(format_int(&de, 1_234_567), "1.234.567");
    assert_eq!(format_int(&hi, 1_234_567), "12,34,567");

    assert_eq!(format_float(&en, 1234.5, 2, 2), "1,234.50");
    assert_eq!(format_float(&ru, 1234.5, 2, 2), "1\u{00A0}234,50");

    assert_eq!(format_percent(&en, 0.845, 1), "84.5%");
    assert_eq!(format_percent(&ru, 0.845, 1), "84,5\u{00A0}%");

    assert_eq!(format_currency(&en, 1299.5, "USD"), "$1,299.50");
    assert_eq!(
        format_currency(&ru, 1299.5, "RUB"),
        "1\u{00A0}299,50\u{00A0}₽"
    );
    assert_eq!(format_currency(&de, 49.99, "EUR"), "49,99\u{00A0}€");
    assert_eq!(format_currency(&ja, 1500.0, "JPY"), "¥1,500");

    assert_eq!(format_bytes(&en, 2048), "2.0 KB");
    assert_eq!(format_bytes(&ru, 2048), "2,0 КБ");

    assert_eq!(
        format_list(&en, &["Rust", "Wayland", "Vulkan"], ListStyle::And),
        "Rust, Wayland, and Vulkan"
    );
    assert_eq!(
        format_list(&ru, &["Rust", "Wayland", "Vulkan"], ListStyle::And),
        "Rust, Wayland и Vulkan"
    );
    assert_eq!(
        format_list(&ja, &["Rust", "Wayland", "Vulkan"], ListStyle::And),
        "Rust、Wayland、Vulkan"
    );

    assert_eq!(
        format_relative_time(&en, 0, RelativeStyle::Long),
        "just now"
    );
    assert_eq!(
        format_relative_time(&ru, 0, RelativeStyle::Long),
        "только что"
    );
    assert_eq!(
        format_relative_time(&ru, -180, RelativeStyle::Long),
        "3 минуты назад"
    );
    assert_eq!(
        format_relative_time(&ru, 300, RelativeStyle::Long),
        "через 5 минут"
    );
    assert_eq!(
        format_relative_time(&ru, -86_400, RelativeStyle::Long),
        "вчера"
    );
    assert_eq!(
        format_relative_time(&en, 86_400, RelativeStyle::Long),
        "tomorrow"
    );
    assert_eq!(
        format_relative_time(&ru, -7200, RelativeStyle::Short),
        "2 ч назад"
    );
}

#[test]
fn message_templates_support_nesting_offset_terms_escaping_and_bidi_isolation() {
    let mut cat = Catalog::new("en-US");
    cat.add_message("en", "@app", "iney").unwrap();
    cat.add_message("en", "welcome", "Welcome to {@app}, {{ {user} }}!")
        .unwrap();
    cat.add_message(
        "ru",
        "unread",
        "{gender, select, \
            male {{name} отправил {count, plural, =0 {0 сообщений} one {# сообщение} few {# сообщения} many {# сообщений} other {# сообщения}}} \
            female {{name} отправила {count, plural, =0 {0 сообщений} one {# сообщение} few {# сообщения} many {# сообщений} other {# сообщения}}} \
            other {{count, plural, =0 {Нет новых сообщений} one {# новое сообщение} few {# новых сообщения} many {# новых сообщений} other {# новых сообщения}}}}",
    )
    .unwrap();
    cat.add_message(
        "en",
        "party",
        "{count, plural, offset:1 =0 {Nobody came} =1 {{host} is here} one {{host} and # other} other {{host} and # others}}",
    )
    .unwrap();
    cat.add_message(
        "en",
        "rank",
        "You finished {place, selectordinal, one {#st} two {#nd} few {#rd} other {#th}} ({size, bytes}, {price, currency, USD})!",
    )
    .unwrap();
    cat.add_message("ar", "hello", "مرحباً {user}").unwrap();

    let en_us = LocaleId::new("en-US");
    let ru_ru = LocaleId::new("ru-RU");
    let ar_sa = LocaleId::new("ar-SA");

    // Fallback `en-US` -> `en`, `@app` term expansion, `{{` / `}}` literal braces!
    assert_eq!(
        cat.translate_args(&en_us, "welcome", &i18n_args!("user" => "Kira")),
        "Welcome to iney, { Kira }!"
    );

    // Nested select + Russian CLDR plural.
    assert_eq!(
        cat.translate_args(
            &ru_ru,
            "unread",
            &i18n_args!("gender" => "female", "name" => "Анна", "count" => 3)
        ),
        "Анна отправила 3 сообщения"
    );
    assert_eq!(
        cat.translate_args(
            &ru_ru,
            "unread",
            &i18n_args!("gender" => "male", "name" => "Кирилл", "count" => 21)
        ),
        "Кирилл отправил 21 сообщение"
    );
    assert_eq!(
        cat.translate_args(
            &ru_ru,
            "unread",
            &i18n_args!("gender" => "other", "count" => 0)
        ),
        "Нет новых сообщений"
    );

    // ICU `offset:1` plural!
    assert_eq!(
        cat.translate_args(&en_us, "party", &i18n_args!("count" => 2, "host" => "Alex")),
        "Alex and 1 other"
    );
    assert_eq!(
        cat.translate_args(&en_us, "party", &i18n_args!("count" => 5, "host" => "Alex")),
        "Alex and 4 others"
    );

    // Ordinals + formatted bytes + currency.
    assert_eq!(
        cat.translate_args(
            &en_us,
            "rank",
            &i18n_args!("place" => 23, "size" => 4096_u64, "price" => 9.99)
        ),
        "You finished 23rd (4.0 KB, $9.99)!"
    );

    // BiDi isolation in RTL locale (`FSI` + arg + `PDI`).
    assert_eq!(
        cat.translate_args(&ar_sa, "hello", &i18n_args!("user" => "Kira")),
        "مرحباً \u{2068}Kira\u{2069}"
    );
}

#[test]
fn json_kv_parsers_directory_loader_missing_policy_pseudo_and_audit() {
    let json = r#"{
        "@brand": "iney",
        "nav": {
            "save": "Save \uD83D\uDE80",
            "greeting": "Hi, {name}!"
        }
    }"#;
    let parsed_json = parse_json_messages(json).expect("parse nested json");
    assert_eq!(parsed_json.len(), 3);
    assert!(
        parsed_json
            .iter()
            .any(|(k, v)| k == "nav.save" && v == "Save 🚀")
    );

    let kv = r"
        # Comment
        @brand = iney

        [nav]
        save = Сохранить
          на диск
        greeting = Привет, {username}!
        extra_only_ru = Лишний ключ
    ";
    let parsed_kv = parse_kv_messages(kv).expect("parse kv");
    assert!(
        parsed_kv
            .iter()
            .any(|(k, v)| k == "nav.save" && v == "Сохранить\nна диск")
    );

    // Test directory loader on disk + audit report!
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("iney-i18n-dir-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("ru")).expect("mkdir ru");
    fs::write(tmp.join("en.json"), json).expect("write en.json");
    fs::write(tmp.join("ru/common.ftl"), kv).expect("write ru/common.ftl");

    let mut cat = Catalog::new("en").with_missing_policy(MissingKeyPolicy::BracketedKey);
    cat.load_dir(&tmp).expect("load_dir");
    let _ = fs::remove_dir_all(&tmp);

    assert_eq!(cat.translate(&LocaleId::new("en"), "nav.save"), "Save 🚀");
    assert_eq!(
        cat.translate(&LocaleId::new("ru"), "nav.save"),
        "Сохранить\nна диск"
    );
    assert_eq!(
        cat.translate(&LocaleId::new("ru"), "missing.key"),
        "⟦missing.key⟧"
    );

    // Audit detects extra key + placeholder mismatch (`{name}` vs `{username}`).
    let report = cat.audit(&LocaleId::new("en"));
    assert!(!report.is_clean());
    let ru_audit = report
        .locales
        .iter()
        .find(|a| a.locale == LocaleId::new("ru"))
        .expect("ru audit");
    assert_eq!(ru_audit.extra_keys, vec!["nav.extra_only_ru"]);
    assert_eq!(ru_audit.placeholder_mismatches.len(), 1);
    assert_eq!(ru_audit.placeholder_mismatches[0].0, "nav.greeting");

    // Custom missing-key callback + pseudo-localization.
    cat.set_missing_policy(MissingKeyPolicy::Custom(Arc::new(|loc, key| {
        format!("MISSING({loc}:{key})")
    })));
    assert_eq!(
        cat.translate(&LocaleId::new("en"), "x.y"),
        "MISSING(en:x.y)"
    );
    let pseudo = pseudo_localize("Save File");
    assert!(pseudo.starts_with('[') && pseudo.ends_with(']') && pseudo.len() > "Save File".len());
}

#[cfg(feature = "reactive")]
#[test]
fn reactive_i18n_updates_effects_on_locale_switch_hot_reload_and_pseudo_toggle() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::I18n;
    use iney_reactive::{create_effect, reset_runtime};

    reset_runtime();
    let mut cat = Catalog::new("en-US");
    cat.add_json_str(
        "en-US",
        None,
        r#"{"dialog": {"title": "Open File"}, "items": "{n, plural, one {# item} other {# items}}"}"#,
    )
    .unwrap();
    cat.add_json_str(
        "ru-RU",
        None,
        r#"{"dialog": {"title": "Открыть файл"}, "items": "{n, plural, one {# элемент} few {# элемента} many {# элементов} other {# элемента}}"}"#,
    )
    .unwrap();

    let i18n = I18n::new(cat);
    let scoped = i18n.scope("dialog");
    let observed = Rc::new(RefCell::new(Vec::<String>::new()));

    {
        let obs = Rc::clone(&observed);
        let sc = scoped.clone();
        create_effect(move || {
            obs.borrow_mut().push(sc.t("title"));
        });
    }

    assert_eq!(observed.borrow().as_slice(), &["Open File"]);

    // Live locale switch propagates immediately!
    i18n.set_locale("ru-RU");
    assert_eq!(observed.borrow().as_slice(), &["Open File", "Открыть файл"]);
    assert_eq!(i18n.t_args("items", &i18n_args!("n" => 22)), "22 элемента");

    // Hot-reload a translation override at runtime!
    i18n.load_json_str("ru-RU", Some("dialog"), r#"{"title": "Выбрать файл"}"#)
        .expect("hot reload");
    assert_eq!(
        observed.borrow().last().map(String::as_str),
        Some("Выбрать файл")
    );

    // Toggle pseudo-localization live!
    i18n.set_pseudo_locale(true);
    let latest = observed.borrow().last().cloned().unwrap();
    assert!(latest.starts_with('[') && latest.ends_with(']'));
}
