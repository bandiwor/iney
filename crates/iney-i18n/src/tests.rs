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

    // Failed hot-reload must be completely atomic: existing translations & revision stay intact.
    let before_count = observed.borrow().len();
    i18n.set_pseudo_locale(false);
    let after_unpseudo = observed.borrow().len();
    assert!(after_unpseudo > before_count);

    let err = i18n.load_json_str(
        "ru-RU",
        Some("dialog"),
        r#"{"title": "Черновик", "broken": "{unclosed"}"#,
    );
    assert!(err.is_err());
    assert_eq!(i18n.t("dialog.title"), "Выбрать файл");
    assert_eq!(
        observed.borrow().len(),
        after_unpseudo,
        "failed load_json_str must not bump reactive revision"
    );
}

#[test]
fn failed_catalog_loads_are_atomic_across_json_kv_and_dir() {
    let ru = LocaleId::new("ru");
    let mut cat = Catalog::new(ru.clone());
    cat.add_message(ru.clone(), "title", "Заголовок")
        .expect("seed title");

    // Failed JSON batch must not partially overwrite `title` or register a brand-new locale.
    assert!(
        cat.add_json_str(
            ru.clone(),
            None,
            r#"{"title": "Черновик", "footer": "{missing"}"#
        )
        .is_err()
    );
    assert_eq!(cat.translate(&ru, "title"), "Заголовок");

    let de = LocaleId::new("de");
    assert!(
        cat.add_kv_str(de.clone(), None, "a = ok\nb = {bad")
            .is_err()
    );
    assert!(
        !cat.available_locales().contains(&de),
        "failed load must not insert empty locale entry"
    );

    // Failed load_dir across multiple files must leave catalog completely unchanged.
    let tmp = std::env::temp_dir().join(format!("iney-i18n-atomic-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("mkdir");
    std::fs::write(tmp.join("ru.json"), r#"{"title": "Новый"}"#).expect("write ok");
    std::fs::write(tmp.join("fr.json"), r#"{"bad": "{broken"}"#).expect("write bad");
    assert!(cat.load_dir(&tmp).is_err());
    assert_eq!(cat.translate(&ru, "title"), "Заголовок");
    assert!(!cat.available_locales().contains(&LocaleId::new("fr")));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn phase2_i18n_fractional_exact_plural_nested_hash_and_relative_time() {
    let ru = LocaleId::new("ru");
    let en = LocaleId::new("en");

    // R2-14: fractional floats must NOT truncate and match exact `=0` / `=1` branches.
    let mut cat = Catalog::new(en.clone());
    cat.add_message(
        en.clone(),
        "hours",
        "{n, plural, =0 {none} =1 {exactly one} one {# hour} other {# hours}}",
    )
    .expect("compile hours");
    assert_eq!(
        cat.translate_args(&en, "hours", &i18n_args!("n" => 0.5_f64)),
        "0.5 hours"
    );
    assert_eq!(
        cat.translate_args(&en, "hours", &i18n_args!("n" => -0.5_f64)),
        "-0.5 hours"
    );
    assert_eq!(
        cat.translate_args(&en, "hours", &i18n_args!("n" => 1.5_f64)),
        "1.5 hours"
    );
    assert_eq!(
        cat.translate_args(&en, "hours", &i18n_args!("n" => 1.0_f64)),
        "exactly one"
    );
    assert_eq!(
        cat.translate_args(&en, "hours", &i18n_args!("n" => 0.0_f64)),
        "none"
    );

    // R2-15: `#` inside a `select` nested within a `plural` substitutes the outer plural count,
    // while `#` inside a top-level `select` remains a literal `#`.
    cat.add_message(
        ru.clone(),
        "media",
        "{n, plural, other {{kind, select, photo {# фото} other {# шт.}}}}",
    )
    .expect("compile nested plural+select");
    cat.add_message(en.clone(), "tag", "{kind, select, issue {#1} other {#2}}")
        .expect("compile top-level select");
    assert_eq!(
        cat.translate_args(&ru, "media", &i18n_args!("n" => 5, "kind" => "photo")),
        "5 фото"
    );
    assert_eq!(
        cat.translate_args(&ru, "media", &i18n_args!("n" => 5, "kind" => "doc")),
        "5 шт."
    );
    assert_eq!(
        cat.translate_args(&en, "tag", &i18n_args!("kind" => "issue")),
        "#1"
    );

    // R2-16: Ukrainian, French, Spanish relative time use localized units (never mixed languages),
    // and unsupported locales fall back atomically to English.
    let uk = LocaleId::new("uk");
    let fr = LocaleId::new("fr");
    let es = LocaleId::new("es");
    let de = LocaleId::new("de");
    let it = LocaleId::new("it");

    assert_eq!(
        format_relative_time(&uk, 7_200, RelativeStyle::Long),
        "через 2 години"
    );
    assert_eq!(
        format_relative_time(&uk, -3_600, RelativeStyle::Long),
        "1 годину тому"
    );
    assert_eq!(
        format_relative_time(&uk, -18_000, RelativeStyle::Long),
        "5 годин тому"
    );
    assert_eq!(
        format_relative_time(&uk, 120, RelativeStyle::Short),
        "через 2 хв"
    );
    assert_eq!(
        format_relative_time(&fr, 7_200, RelativeStyle::Long),
        "dans 2 heures"
    );
    assert_eq!(
        format_relative_time(&fr, -3_600, RelativeStyle::Long),
        "il y a 1 heure"
    );
    assert_eq!(
        format_relative_time(&es, 7_200, RelativeStyle::Long),
        "dentro de 2 horas"
    );
    assert_eq!(
        format_relative_time(&es, -3_600, RelativeStyle::Long),
        "hace 1 hora"
    );
    assert_eq!(
        format_relative_time(&de, 7_200, RelativeStyle::Long),
        "in 2 Stunden"
    );
    assert_eq!(
        format_relative_time(&it, 7_200, RelativeStyle::Long),
        "in 2 hours"
    );

    // S9: Nested `select` with `other` branches does NOT exponentially clone AST, and parser
    // rejects excessive nesting depth, oversized templates, and node-budget abuse cleanly.
    let nested_ok = format!(
        "{}leaf{}",
        "{k, select, other {".repeat(12),
        "}}".repeat(12)
    );
    let tpl_ok =
        crate::MessageTemplate::parse(&nested_ok).expect("12-deep nested select parses fast");
    let ctx = crate::FormatContext {
        locale: &en,
        bidi_isolate: false,
        custom_cardinal: None,
        custom_ordinal: None,
        term_resolver: None,
    };
    assert_eq!(tpl_ok.format(&ctx, &i18n_args!("k" => "x")), "leaf");

    let nested_too_deep = format!(
        "{}leaf{}",
        "{k, select, other {".repeat(24),
        "}}".repeat(24)
    );
    assert!(
        crate::MessageTemplate::parse(&nested_too_deep).is_err(),
        "depth > 16 must be rejected without exponential blowup"
    );

    let huge_template = "a".repeat(70 * 1024);
    assert!(
        crate::MessageTemplate::parse(&huge_template).is_err(),
        "template > 64 KiB must be rejected"
    );

    let many_vars = "{x}".repeat(5_000);
    assert!(
        crate::MessageTemplate::parse(&many_vars).is_err(),
        "node count > 4096 must be rejected"
    );
}
