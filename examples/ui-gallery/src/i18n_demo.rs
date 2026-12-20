//! Interactive showcase card for the reactive `iney-i18n` crate in `iney-ui-gallery`.

use iney::core::{View, col, grid, row, text, text_reactive};
use iney::i18n::{Catalog, I18n, ListStyle, RelativeStyle, i18n_args};
use iney::reactive::create_signal;
use iney::text::TextWrap;
use iney::ui::{ButtonSize, ButtonVariant, Theme, button, card, number_stepper, segmented_control};

const EN_JSON: &str = r#"{
    "@brand": "iney",
    "demo": {
        "heading": "Live Internationalization ({@brand}-i18n)",
        "greeting": "{gender, select, male {{user} sent {count, plural, =0 {no new messages} one {# new message} other {# new messages}} in {@brand}.} female {{user} sent {count, plural, =0 {no new messages} one {# new message} other {# new messages}} in {@brand}.} other {{count, plural, =0 {No unread messages} one {# unread message} other {# unread messages}} in {@brand}.}}",
        "ordinal": "Leaderboard: {rank, selectordinal, one {#st} two {#nd} few {#rd} other {#th}} place",
        "lbl_number": "Number",
        "lbl_currency": "Currency",
        "lbl_percent": "Progress",
        "lbl_bytes": "Package Size",
        "lbl_list": "Tech Stack",
        "lbl_relative": "Last Sync"
    }
}"#;

const RU_JSON: &str = r#"{
    "@brand": "iney",
    "demo": {
        "heading": "Живая интернационализация ({@brand}-i18n)",
        "greeting": "{gender, select, male {{user} отправил {count, plural, =0 {0 новых сообщений} one {# новое сообщение} few {# новых сообщения} many {# новых сообщений} other {# нового сообщения}} в {@brand}.} female {{user} отправила {count, plural, =0 {0 новых сообщений} one {# новое сообщение} few {# новых сообщения} many {# новых сообщений} other {# нового сообщения}} в {@brand}.} other {{count, plural, =0 {Нет непрочитанных сообщений} one {# непрочитанное сообщение} few {# непрочитанных сообщения} many {# непрочитанных сообщений} other {# непрочитанного сообщения}} в {@brand}.}}",
        "ordinal": "Рейтинг: {rank, selectordinal, other {#-е}} место",
        "lbl_number": "Число",
        "lbl_currency": "Валюта",
        "lbl_percent": "Прогресс",
        "lbl_bytes": "Размер пакета",
        "lbl_list": "Стек",
        "lbl_relative": "Синхронизация"
    }
}"#;

const DE_JSON: &str = r#"{
    "@brand": "iney",
    "demo": {
        "heading": "Live-Internationalisierung ({@brand}-i18n)",
        "greeting": "{gender, select, male {{user} hat {count, plural, =0 {keine neuen Nachrichten} one {# neue Nachricht} other {# neue Nachrichten}} in {@brand} gesendet.} female {{user} hat {count, plural, =0 {keine neuen Nachrichten} one {# neue Nachricht} other {# neue Nachrichten}} in {@brand} gesendet.} other {{count, plural, =0 {Keine ungelesenen Nachrichten} one {# ungelesene Nachricht} other {# ungelesene Nachrichten}} in {@brand}.}}",
        "ordinal": "Rangliste: {rank, selectordinal, other {#.}} Platz",
        "lbl_number": "Zahl",
        "lbl_currency": "Währung",
        "lbl_percent": "Fortschritt",
        "lbl_bytes": "Paketgröße",
        "lbl_list": "Tech-Stack",
        "lbl_relative": "Letzter Sync"
    }
}"#;

const AR_JSON: &str = r#"{
    "@brand": "iney",
    "demo": {
        "heading": "التدويل الفوري ({@brand}-i18n)",
        "greeting": "{gender, select, male {أرسل {user} {count, plural, zero {لا توجد رسائل} one {رسالة واحدة} two {رسالتين} few {# رسائل} many {# رسالة} other {# رسالة}} في {@brand}.} female {أرسلت {user} {count, plural, zero {لا توجد رسائل} one {رسالة واحدة} two {رسالتين} few {# رسائل} many {# رسالة} other {# رسالة}} في {@brand}.} other {{count, plural, zero {لا توجد رسائل غير مقروءة} one {رسالة واحدة غير مقروءة} two {رسالتان غير مقروءتين} few {# رسائل غير مقروءة} many {# رسالة غير مقروءة} other {# رسالة غير مقروءة}} في {@brand}.}}",
        "ordinal": "الترتيب: المركز {rank, selectordinal, other {#}}",
        "lbl_number": "الرقم",
        "lbl_currency": "العملة",
        "lbl_percent": "التقدم",
        "lbl_bytes": "الحجم",
        "lbl_list": "التقنيات",
        "lbl_relative": "آخر مزامنة"
    }
}"#;

const PL_JSON: &str = r#"{
    "@brand": "iney",
    "demo": {
        "heading": "Internacjonalizacja na żywo ({@brand}-i18n)",
        "greeting": "{gender, select, male {{user} wysłał {count, plural, =0 {0 nowych wiadomości} one {# nową wiadomość} few {# nowe wiadomości} many {# nowych wiadomości} other {# nowej wiadomości}} w {@brand}.} female {{user} wysłała {count, plural, =0 {0 nowych wiadomości} one {# nową wiadomość} few {# nowe wiadomości} many {# nowych wiadomości} other {# nowej wiadomości}} w {@brand}.} other {{count, plural, =0 {Brak nieprzeczytanych wiadomości} one {# nieprzeczytana wiadomość} few {# nieprzeczytane wiadomości} many {# nieprzeczytanych wiadomości} other {# nieprzeczytanej wiadomości}} w {@brand}.}}",
        "ordinal": "Ranking: {rank, selectordinal, other {#.}} miejsce",
        "lbl_number": "Liczba",
        "lbl_currency": "Waluta",
        "lbl_percent": "Postęp",
        "lbl_bytes": "Rozmiar pakietu",
        "lbl_list": "Stos",
        "lbl_relative": "Ostatnia sync."
    }
}"#;

/// Builds the 5-language demo catalog (`en-US`, `ru-RU`, `pl-PL`, `de-DE`, `ar-SA`).
pub fn build_demo_catalog() -> Catalog {
    let mut catalog = Catalog::new("en-US");
    catalog
        .add_json_str("en-US", None, EN_JSON)
        .expect("en-US json");
    catalog
        .add_json_str("ru-RU", None, RU_JSON)
        .expect("ru-RU json");
    catalog
        .add_json_str("pl-PL", None, PL_JSON)
        .expect("pl-PL json");
    catalog
        .add_json_str("de-DE", None, DE_JSON)
        .expect("de-DE json");
    catalog
        .add_json_str("ar-SA", None, AR_JSON)
        .expect("ar-SA json");
    catalog
}

/// Interactive `iney-i18n` card showcasing CLDR plurals, nested select, ordinals, RTL, and formatters.
pub fn build_i18n_card(theme: Theme) -> View {
    let i18n = I18n::with_locale(build_demo_catalog(), "ru-RU");
    let count = create_signal(3_i32);
    let gender_idx = create_signal(1_usize); // 0=male, 1=female, 2=other

    let lang_btn = |label: &'static str, tag: &'static str| {
        let h = i18n.clone();
        let loc_sig = i18n.locale_signal();
        row()
            .px(10.0)
            .py(6.0)
            .rounded(8.0)
            .align_center()
            .cursor(iney::platform::CursorShape::Pointer)
            .role(iney::core::Role::Button)
            .aria_label(format!("Locale {tag}"))
            .bind_hover_bg(move || {
                let t = theme.get();
                if loc_sig.get().as_str() == tag {
                    t.accent_hover
                } else {
                    t.surface_hover
                }
            })
            .bind_bg(move || {
                let t = theme.get();
                if loc_sig.get().as_str() == tag {
                    t.accent
                } else {
                    t.surface
                }
            })
            .bind_border(1.0, move || {
                let t = theme.get();
                if loc_sig.get().as_str() == tag {
                    t.accent
                } else {
                    t.border_subtle
                }
            })
            .on_click(move || h.set_locale(tag))
            .child(
                text(label)
                    .font_size(12.0)
                    .font_weight(600)
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if loc_sig.get().as_str() == tag {
                            t.accent_fg
                        } else {
                            t.text
                        }
                    }),
            )
    };

    let format_tile = |label_key: &'static str, value_fn: Box<dyn Fn() -> String>| {
        let scope = i18n.scope("demo");
        col()
            .p(10.0)
            .gap(4.0)
            .rounded(9.0)
            .bind_bg(move || theme.get().surface)
            .bind_border(1.0, move || theme.get().border_subtle)
            .child(
                text_reactive(scope.text(label_key))
                    .font_size(11.0)
                    .font_weight(650)
                    .bind_text_color(move || theme.get().text_muted),
            )
            .child(
                text_reactive(value_fn)
                    .font_size(13.0)
                    .font_family("monospace")
                    .font_weight(600)
                    .bind_text_color(move || theme.get().text),
            )
    };

    let i18n_heading = i18n.clone();
    let i18n_dir = i18n.clone();
    let i18n_pseudo = i18n.clone();
    let i18n_greet = i18n.clone();
    let i18n_ord = i18n.clone();
    let i18n_num = i18n.clone();
    let i18n_cur = i18n.clone();
    let i18n_pct = i18n.clone();
    let i18n_bytes = i18n.clone();
    let i18n_list = i18n.clone();
    let i18n_rel = i18n.clone();

    card(
        theme,
        None,
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .flex_wrap()
                    .align_center()
                    .justify_between()
                    .child(
                        text_reactive(move || i18n_heading.t("demo.heading"))
                            .font_size(15.0)
                            .font_weight(700)
                            .bind_text_color(move || theme.get().text),
                    )
                    .child(
                        row()
                            .px(9.0)
                            .py(4.0)
                            .rounded(999.0)
                            .bind_bg(move || {
                                let t = theme.get();
                                t.accent.mix_oklab(t.surface, 0.78)
                            })
                            .bind_border(1.0, move || theme.get().accent.with_alpha(0.45))
                            .child(
                                text_reactive(move || {
                                    let loc = i18n_dir.locale();
                                    let dir = loc.direction().as_str().to_ascii_uppercase();
                                    format!("{} • {dir}", loc.as_str())
                                })
                                .font_size(11.0)
                                .font_family("monospace")
                                .font_weight(700)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().accent),
                            ),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .flex_wrap()
                    .align_center()
                    .child(lang_btn("English", "en-US"))
                    .child(lang_btn("Русский", "ru-RU"))
                    .child(lang_btn("Polski", "pl-PL"))
                    .child(lang_btn("Deutsch", "de-DE"))
                    .child(lang_btn("العربية (RTL)", "ar-SA"))
                    .child(button(
                        theme,
                        "Pseudo-l10n",
                        ButtonVariant::Ghost,
                        ButtonSize::Sm,
                        move || i18n_pseudo.set_pseudo_locale(!i18n_pseudo.is_pseudo_locale()),
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .flex_wrap()
                    .align_center()
                    .justify_between()
                    .child(row().w(300.0).child(number_stepper(
                        theme,
                        "Count (CLDR Plural)",
                        count,
                        0,
                        25,
                        1,
                    )))
                    .child(segmented_control(
                        theme,
                        &["Male", "Female", "Other"],
                        gender_idx,
                    )),
            )
            .child(
                col()
                    .w_full()
                    .p(12.0)
                    .gap(6.0)
                    .rounded(10.0)
                    .bind_bg(move || theme.get().surface)
                    .bind_border(1.0, move || theme.get().border_subtle)
                    .child(
                        text_reactive(move || {
                            let n = count.get();
                            let (gender, user) = match gender_idx.get() {
                                0 => ("male", "Kira"),
                                1 => ("female", "Anna"),
                                _ => ("other", "Team"),
                            };
                            i18n_greet.t_args(
                                "demo.greeting",
                                &i18n_args!("gender" => gender, "user" => user, "count" => n),
                            )
                        })
                        .font_size(14.0)
                        .font_weight(600)
                        .bind_text_color(move || theme.get().text),
                    )
                    .child(
                        text_reactive(move || {
                            let rank = count.get().max(1);
                            i18n_ord.t_args("demo.ordinal", &i18n_args!("rank" => rank))
                        })
                        .font_size(12.5)
                        .bind_text_color(move || theme.get().text_muted),
                    ),
            )
            .child(
                grid()
                    .w_full()
                    .grid_auto_fit(290.0)
                    .gap(8.0)
                    .child(format_tile(
                        "lbl_number",
                        Box::new(move || i18n_num.format_float(1_234_567.89, 2, 2)),
                    ))
                    .child(format_tile(
                        "lbl_currency",
                        Box::new(move || {
                            let loc = i18n_cur.locale();
                            let code = match loc.language() {
                                "ru" => "RUB",
                                "pl" => "PLN",
                                "de" => "EUR",
                                "ar" => "SAR",
                                _ => "USD",
                            };
                            i18n_cur.format_currency(1299.5, code)
                        }),
                    ))
                    .child(format_tile(
                        "lbl_percent",
                        Box::new(move || i18n_pct.format_percent(0.845, 1)),
                    ))
                    .child(format_tile(
                        "lbl_bytes",
                        Box::new(move || i18n_bytes.format_bytes(5_033_165)),
                    ))
                    .child(format_tile(
                        "lbl_list",
                        Box::new(move || {
                            i18n_list.format_list(&["Rust", "Wayland", "Vulkan"], ListStyle::And)
                        }),
                    ))
                    .child(format_tile(
                        "lbl_relative",
                        Box::new(move || {
                            let mins = i64::from(count.get().max(1)) * -60;
                            i18n_rel.format_relative_time(mins, RelativeStyle::Long)
                        }),
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney::i18n::LocaleId;

    #[test]
    fn demo_catalog_passes_i18n_audit_with_zero_missing_keys_or_placeholder_mismatches() {
        let cat = build_demo_catalog();
        let report = cat.audit(&LocaleId::new("en-US"));
        assert!(
            report.is_clean(),
            "demo i18n catalog audit must be clean: {report:#?}"
        );
    }
}
