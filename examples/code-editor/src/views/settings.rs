//! Interactive searchable IDE Settings window (`Ctrl+,` or Activity Bar gear icon):
//! live full-text filtering across settings & plugins, category navigation, global UI scale
//! controls (`75%–200%`), OKLCH theme/accent selectors, editor switches, modular plugin toggles,
//! and SQLite workspace database status.

use std::cell::Cell;

use iney::core::{SpringConfig, use_entry_spring};
use iney::prelude::*;
use iney::ui::slider_with_format;

use crate::workspace::{DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE, Workspace};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsCategory {
    All,
    Appearance,
    Editor,
    Plugins,
    Storage,
}

const ACCENT_PRESETS: &[(&str, f32)] = &[
    ("Blue", 255.0),
    ("Violet", 290.0),
    ("Emerald", 155.0),
    ("Amber", 65.0),
    ("Rose", 15.0),
];

const UI_SCALE_PRESETS: &[f32] = &[0.85, 1.0, 1.15, 1.25, 1.5];

fn matches_query(
    query: &str,
    active_cat: SettingsCategory,
    item_cat: SettingsCategory,
    title: &str,
    desc: &str,
    extra_keywords: &str,
) -> bool {
    let q = query.trim().to_lowercase();
    if !q.is_empty() {
        return title.to_lowercase().contains(&q)
            || desc.to_lowercase().contains(&q)
            || extra_keywords.to_lowercase().contains(&q);
    }
    active_cat == SettingsCategory::All || active_cat == item_cat
}

#[allow(clippy::too_many_arguments)]
fn setting_row(
    theme: Theme,
    title_key: &'static str,
    desc_key: &'static str,
    keywords: &'static str,
    item_cat: SettingsCategory,
    cat_sig: Signal<SettingsCategory>,
    query_sig: Signal<String>,
    i18n_opt: Option<I18n>,
    control: View,
) -> View {
    let i18n_vis = i18n_opt.clone();
    let i18n_title = i18n_opt.clone();
    let i18n_desc = i18n_opt;

    row()
        .w_full()
        .p(12.0)
        .gap(16.0)
        .rounded(9.0)
        .align_center()
        .justify_between()
        .visible_when(move || {
            if let Some(ref i) = i18n_vis {
                let _ = i.locale();
            }
            let q = query_sig.get();
            let c = cat_sig.get();
            matches_query(&q, c, item_cat, &t(title_key), &t(desc_key), keywords)
        })
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            col()
                .flex_grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_title {
                            let _ = i.locale();
                        }
                        t(title_key)
                    })
                    .font_size(13.0)
                    .font_weight(600)
                    .bind_text_color(move || theme.get().text),
                )
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_desc {
                            let _ = i.locale();
                        }
                        t(desc_key)
                    })
                    .font_size(11.5)
                    .bind_text_color(move || theme.get().text_muted),
                ),
        )
        .child(control)
}

fn pill_button(
    theme: Theme,
    label: impl Into<String>,
    is_active: impl Fn() -> bool + 'static,
    on_click: impl Fn() + 'static,
) -> View {
    let label_str = label.into();
    let active_rc: std::rc::Rc<dyn Fn() -> bool> = std::rc::Rc::new(is_active);
    let a1 = std::rc::Rc::clone(&active_rc);
    let a2 = std::rc::Rc::clone(&active_rc);
    let a3 = std::rc::Rc::clone(&active_rc);
    let a4 = active_rc;

    row()
        .h(26.0)
        .px(10.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(label_str.clone())
        .bind_bg(move || {
            let t = theme.get();
            if a1() { t.accent } else { t.surface_elevated }
        })
        .bind_hover_bg(move || {
            let t = theme.get();
            if a2() {
                t.accent_hover
            } else {
                t.surface_hover
            }
        })
        .bind_border(1.0, move || {
            let t = theme.get();
            if a3() { t.accent } else { t.border_subtle }
        })
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .child(
            text(label_str)
                .font_size(11.5)
                .font_weight(600)
                .trim_text_box()
                .bind_text_color(move || {
                    let t = theme.get();
                    if a4() { t.accent_fg } else { t.text }
                }),
        )
}

#[allow(clippy::too_many_lines)]
pub fn build_settings_modal(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let open = ws.settings_open;
    let query = ws.settings_query;
    let search_focus = ws.settings_focus;
    let active_cat = create_signal(SettingsCategory::All);
    let i18n_opt = ctx.i18n().cloned();
    let ui_scale_sig = ctx.ui_scale();

    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    // ---- Header with icon, title, live search bar, and close button ----
    let i18n_hdr = i18n_opt.clone();
    let header = row()
        .w_full()
        .gap(12.0)
        .align_center()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .align_center()
                .child(icon_colored(Icon::Settings, 16.0, move || {
                    theme.get().accent
                }))
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_hdr {
                            let _ = i.locale();
                        }
                        t("settings.title")
                    })
                    .font_size(15.5)
                    .font_weight(700)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
                ),
        )
        .child(
            row()
                .w(290.0)
                .h(32.0)
                .px(9.0)
                .gap(6.0)
                .rounded(8.0)
                .align_center()
                .bind_bg(move || theme.get().bg)
                .bind_border(1.0, move || theme.get().border_subtle)
                .child(icon_muted(theme, Icon::Search, 13.5))
                .child(
                    text_input("Search settings & plugins...")
                        .focus_handle(search_focus)
                        .autofocus(true)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .font_size(12.5)
                        .trim_text_box()
                        .clip()
                        .aria_label("Search settings")
                        .bind_text(move || query.get())
                        .bind_text_color(move || theme.get().text)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_text_change(move |txt| query.set(txt.to_owned())),
                )
                .child(
                    row()
                        .w(18.0)
                        .h(18.0)
                        .rounded(4.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Clear settings search")
                        .visible_when(move || !query.with(String::is_empty))
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .on_click(move || query.set(String::new()))
                        .child(icon_muted(theme, Icon::Close, 10.0)),
                ),
        )
        .child(
            row()
                .w(28.0)
                .h(28.0)
                .rounded(7.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Close settings")
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || open.set(false))
                .child(icon_muted(theme, Icon::Close, 13.0)),
        );

    // ---- Left category rail ----
    let categories = [
        (SettingsCategory::All, "settings.cat_all", Icon::Sliders),
        (
            SettingsCategory::Appearance,
            "settings.cat_appearance",
            Icon::Sun,
        ),
        (SettingsCategory::Editor, "settings.cat_editor", Icon::Code),
        (
            SettingsCategory::Plugins,
            "settings.cat_plugins",
            Icon::Puzzle,
        ),
        (
            SettingsCategory::Storage,
            "settings.cat_storage",
            Icon::Database,
        ),
    ];

    let mut nav_col = col()
        .w(170.0)
        .h_full()
        .p(6.0)
        .gap(3.0)
        .rounded(10.0)
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || theme.get().border_subtle);

    for (cat, lbl_key, ico) in categories {
        let i18n_nav = i18n_opt.clone();
        nav_col = nav_col.child(
            row()
                .w_full()
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .rounded(7.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(lbl_key)
                .bind_bg(move || {
                    let t = theme.get();
                    if active_cat.get() == cat && query.with(String::is_empty) {
                        t.accent.with_alpha(if t.scheme == ColorScheme::Dark {
                            0.16
                        } else {
                            0.12
                        })
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_focus_ring(move || theme.get().focus_ring)
                .on_click(move || {
                    query.set(String::new());
                    active_cat.set(cat);
                })
                .child(icon_colored(ico, 14.0, move || {
                    let t = theme.get();
                    if active_cat.get() == cat {
                        t.accent
                    } else {
                        t.text_muted
                    }
                }))
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_nav {
                            let _ = i.locale();
                        }
                        t(lbl_key)
                    })
                    .font_size(12.5)
                    .font_weight(560)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if active_cat.get() == cat {
                            t.text
                        } else {
                            t.text_muted
                        }
                    }),
                ),
        );
    }

    // ---- Appearance controls ----

    // 1. Global UI Scale control (`75%..=200%` slider + quick preset buttons + reset)
    let ctx_scale_minus = ctx.clone();
    let ctx_scale_plus = ctx.clone();
    let ctx_scale_slider = ctx.clone();
    let mut scale_presets_row = row().gap(4.0).align_center();
    for &preset in UI_SCALE_PRESETS {
        let ctx_p = ctx.clone();
        scale_presets_row = scale_presets_row.child(pill_button(
            theme,
            format!("{:.0}%", preset * 100.0),
            move || (ui_scale_sig.get() - preset).abs() < 0.02,
            move || ctx_p.set_ui_scale(preset),
        ));
    }

    let ui_scale_control = col()
        .w(270.0)
        .gap(6.0)
        .align(Align::End)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .align_center()
                .child(
                    row()
                        .w(24.0)
                        .h(24.0)
                        .rounded(6.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Decrease UI scale")
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_border(1.0, move || theme.get().border_subtle)
                        .on_click(move || {
                            let cur = ctx_scale_minus.ui_scale().get_untracked();
                            ctx_scale_minus.set_ui_scale(((cur - 0.05) * 20.0).round() / 20.0);
                        })
                        .child(icon_muted(theme, Icon::Minus, 12.0)),
                )
                .child(row().flex_grow(1.0).min_w(0.0).child(slider_with_format(
                    theme,
                    "Scale",
                    MIN_UI_SCALE,
                    MAX_UI_SCALE,
                    0.05,
                    ui_scale_sig,
                    |v| format!("{:.0}%", v * 100.0),
                )))
                .child(
                    row()
                        .w(24.0)
                        .h(24.0)
                        .rounded(6.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Increase UI scale")
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_border(1.0, move || theme.get().border_subtle)
                        .on_click(move || {
                            let cur = ctx_scale_plus.ui_scale().get_untracked();
                            ctx_scale_plus.set_ui_scale(((cur + 0.05) * 20.0).round() / 20.0);
                        })
                        .child(icon_muted(theme, Icon::Plus, 12.0)),
                ),
        )
        .child(scale_presets_row);

    // Sync slider drag writes into WindowManager command queue cleanly.
    let last_synced_scale = Cell::new(ui_scale_sig.get_untracked());
    create_effect(move || {
        let s = ui_scale_sig.get();
        if (last_synced_scale.get() - s).abs() > 1e-4 {
            last_synced_scale.set(s);
            ctx_scale_slider.set_ui_scale(s);
        }
    });

    // 2. Theme mode buttons
    let hue_sig = ws.accent_hue;
    let theme_control = row()
        .gap(5.0)
        .align_center()
        .child(pill_button(
            theme,
            "Dark",
            move || {
                let t = theme.get();
                t.scheme == ColorScheme::Dark && !t.high_contrast
            },
            move || {
                let cur = theme.get_untracked();
                theme.set(
                    ThemeTokens::dark_with_hue(hue_sig.get_untracked(), false)
                        .with_reduced_motion(cur.reduced_motion),
                );
            },
        ))
        .child(pill_button(
            theme,
            "Light",
            move || {
                let t = theme.get();
                t.scheme == ColorScheme::Light && !t.high_contrast
            },
            move || {
                let cur = theme.get_untracked();
                theme.set(
                    ThemeTokens::light_with_hue(hue_sig.get_untracked(), false)
                        .with_reduced_motion(cur.reduced_motion),
                );
            },
        ))
        .child(pill_button(
            theme,
            "Contrast",
            move || theme.get().high_contrast,
            move || {
                let cur = theme.get_untracked();
                theme.set(
                    ThemeTokens::dark_with_hue(hue_sig.get_untracked(), true)
                        .with_reduced_motion(cur.reduced_motion),
                );
            },
        ));

    // 3. Accent hue swatches
    let mut accent_control = row().gap(6.0).align_center();
    for &(name, hue) in ACCENT_PRESETS {
        let swatch_color = Color::oklch(0.68, 0.16, hue);
        accent_control = accent_control.child(
            row()
                .w(24.0)
                .h(24.0)
                .rounded(12.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Accent {name}"))
                .bg(swatch_color)
                .bind_border(2.0, move || {
                    if (hue_sig.get() - hue).abs() < 1.0 {
                        theme.get().text
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .on_click(move || {
                    hue_sig.set(hue);
                    let cur = theme.get_untracked();
                    let next = match cur.scheme {
                        ColorScheme::Dark => ThemeTokens::dark_with_hue(hue, cur.high_contrast),
                        ColorScheme::Light => ThemeTokens::light_with_hue(hue, cur.high_contrast),
                    };
                    theme.set(next.with_reduced_motion(cur.reduced_motion));
                }),
        );
    }

    // 4. Language switch (English, Русский + dynamically loaded Locale Pack plugins!)
    let ws_lang = ws.clone();
    let i18n_lang = i18n_opt.clone();
    let lang_control = dynamic_view(
        move || ws_lang.ext_plugins.active_extra_locales(),
        move |extra_locales| {
            let mut langs: Vec<(String, String)> = vec![
                (String::from("en"), String::from("English")),
                (String::from("ru"), String::from("Русский")),
            ];
            for (code, lbl) in extra_locales {
                if !langs.iter().any(|(c, _)| c == &code) {
                    langs.push((code, lbl));
                }
            }
            let mut strip = row().gap(5.0).flex_wrap().align_center();
            for (code, label) in langs {
                let i18n_chk = i18n_lang.clone();
                let i18n_set = i18n_lang.clone();
                let code_chk = code.clone();
                let code_set = code;
                strip = strip.child(pill_button(
                    theme,
                    label,
                    move || {
                        i18n_chk
                            .as_ref()
                            .is_some_and(|i| i.locale().as_str().starts_with(code_chk.as_str()))
                    },
                    move || {
                        if let Some(ref i) = i18n_set {
                            i.set_locale(code_set.as_str());
                        }
                    },
                ));
            }
            strip
        },
    );

    // 5. Reduced motion toggle
    let reduced_sig = create_signal(theme.get_untracked().reduced_motion);
    create_effect(move || {
        let target = reduced_sig.get();
        let cur = theme.get_untracked();
        if cur.reduced_motion != target {
            theme.set(cur.with_reduced_motion(target));
        }
    });
    let reduced_control = switch(theme, "", reduced_sig);

    // ---- Editor controls ----
    let font_sig = ws.editor_font_size;
    let font_control = row()
        .w(240.0)
        .gap(6.0)
        .align_center()
        .child(row().flex_grow(1.0).min_w(0.0).child(slider_with_format(
            theme,
            "Font",
            MIN_FONT_SIZE,
            MAX_FONT_SIZE,
            0.5,
            font_sig,
            |v| format!("{v:.1}px"),
        )))
        .child(pill_button(
            theme,
            "Reset",
            move || (font_sig.get() - DEFAULT_FONT_SIZE).abs() < 0.1,
            move || font_sig.set(DEFAULT_FONT_SIZE),
        ));

    let tab_sig = ws.tab_spaces;
    let tab_control = row()
        .gap(5.0)
        .align_center()
        .child(pill_button(
            theme,
            "2",
            move || tab_sig.get() == 2,
            move || tab_sig.set(2),
        ))
        .child(pill_button(
            theme,
            "4",
            move || tab_sig.get() == 4,
            move || tab_sig.set(4),
        ))
        .child(pill_button(
            theme,
            "8",
            move || tab_sig.get() == 8,
            move || tab_sig.set(8),
        ));

    let minimap_control = switch(theme, "", ws.show_minimap);
    let auto_close_control = switch(theme, "", ws.auto_close_pairs);
    let vim_mode_control = switch(theme, "", ws.vim_mode);
    let format_on_save_control = switch(theme, "", ws.format_on_save);
    let search_open_control = switch(theme, "", ws.search_in_open_buffers);
    let search_disk_control = switch(theme, "", ws.search_in_project);

    // ---- Assemble scrollable settings rows ----
    let mut list_col = col()
        .w_full()
        .gap(8.0)
        .padding(Edges::new(0.0, 4.0, 8.0, 0.0));

    list_col = list_col
        .child(setting_row(
            theme,
            "settings.ui_scale_title",
            "settings.ui_scale_desc",
            "scale zoom dpi size ui масштаб размер",
            SettingsCategory::Appearance,
            active_cat,
            query,
            i18n_opt.clone(),
            ui_scale_control,
        ))
        .child(setting_row(
            theme,
            "settings.theme_title",
            "settings.theme_desc",
            "theme dark light contrast color тема светлая темная",
            SettingsCategory::Appearance,
            active_cat,
            query,
            i18n_opt.clone(),
            theme_control,
        ))
        .child(setting_row(
            theme,
            "settings.accent_title",
            "settings.accent_desc",
            "accent hue color palette акцент цвет",
            SettingsCategory::Appearance,
            active_cat,
            query,
            i18n_opt.clone(),
            accent_control,
        ))
        .child(setting_row(
            theme,
            "settings.language_title",
            "settings.language_desc",
            "language locale i18n russian english язык русский",
            SettingsCategory::Appearance,
            active_cat,
            query,
            i18n_opt.clone(),
            lang_control,
        ))
        .child(setting_row(
            theme,
            "settings.reduced_motion_title",
            "settings.reduced_motion_desc",
            "animation motion spring reduced анимация",
            SettingsCategory::Appearance,
            active_cat,
            query,
            i18n_opt.clone(),
            reduced_control,
        ))
        .child(setting_row(
            theme,
            "settings.font_size_title",
            "settings.font_size_desc",
            "font size code editor zoom шрифт",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            font_control,
        ))
        .child(setting_row(
            theme,
            "settings.tab_size_title",
            "settings.tab_size_desc",
            "tab spaces indent width табуляция отступ",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            tab_control,
        ))
        .child(setting_row(
            theme,
            "settings.minimap_title",
            "settings.minimap_desc",
            "minimap overview scrollbar миникарта",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            minimap_control,
        ))
        .child(setting_row(
            theme,
            "settings.auto_close_title",
            "settings.auto_close_desc",
            "brackets quotes pairs auto close скобки кавычки",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            auto_close_control,
        ))
        .child(setting_row(
            theme,
            "settings.vim_mode_title",
            "settings.vim_mode_desc",
            "vim nvim modal normal insert visual command alt+v вим режим",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            vim_mode_control,
        ))
        .child(setting_row(
            theme,
            "settings.format_on_save_title",
            "settings.format_on_save_desc",
            "format save lsp rustfmt prettier post save форматирование сохранение",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            format_on_save_control,
        ))
        .child(setting_row(
            theme,
            "settings.search_open_title",
            "settings.search_open_desc",
            "search open buffers tabs поиск вкладки",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            search_open_control,
        ))
        .child(setting_row(
            theme,
            "settings.search_disk_title",
            "settings.search_disk_desc",
            "search workspace disk files поиск файлы",
            SettingsCategory::Editor,
            active_cat,
            query,
            i18n_opt.clone(),
            search_disk_control,
        ));

    // ---- Link to VS Code–style Extensions Manager for user/runtime plugins ----
    let ws_ext_link = ws.clone();
    let i18n_ext_vis = i18n_opt.clone();
    let i18n_ext_lbl = i18n_opt.clone();
    list_col = list_col.child(
        row()
            .w_full()
            .p(12.0)
            .gap(12.0)
            .rounded(9.0)
            .align_center()
            .justify_between()
            .visible_when(move || {
                if let Some(ref i) = i18n_ext_vis {
                    let _ = i.locale();
                }
                let q = query.get();
                let c = active_cat.get();
                matches_query(
                    &q,
                    c,
                    SettingsCategory::Plugins,
                    &t("ext.title"),
                    "Extensions Manager Rhai Liquid Glass Icons LSP",
                    "extensions plugins liquid glass lsp rhai icons расширения плагины",
                )
            })
            .bind_bg(move || theme.get().accent.with_alpha(0.10))
            .bind_border(1.0, move || theme.get().accent.with_alpha(0.32))
            .child(
                row()
                    .gap(8.0)
                    .align_center()
                    .child(icon_colored(Icon::Puzzle, 15.0, move || theme.get().accent))
                    .child(
                        text("Extensions · Rhai · Skins · Icons · LSP")
                            .font_size(12.5)
                            .font_weight(650)
                            .bind_text_color(move || theme.get().text),
                    ),
            )
            .child(
                row()
                    .h(28.0)
                    .px(12.0)
                    .rounded(7.0)
                    .align_center()
                    .justify_center()
                    .cursor(CursorShape::Pointer)
                    .role(Role::Button)
                    .aria_label("Open Extensions Manager")
                    .bind_bg(move || theme.get().accent)
                    .bind_hover_bg(move || theme.get().accent_hover)
                    .on_click(move || ws_ext_link.open_extensions())
                    .child(
                        text_reactive(move || {
                            if let Some(ref i) = i18n_ext_lbl {
                                let _ = i.locale();
                            }
                            t("ext.manage_in_extensions")
                        })
                        .font_size(11.5)
                        .font_weight(650)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().accent_fg),
                    ),
            ),
    );

    // ---- Dynamic Plugins section driven directly from `PluginRegistry` ----
    for plugin in ws.plugins.entries() {
        let meta = plugin.meta;
        let p_enabled = plugin.enabled;
        let i18n_vis = i18n_opt.clone();
        let i18n_name = i18n_opt.clone();
        let i18n_desc = i18n_opt.clone();
        list_col = list_col.child(
            row()
                .w_full()
                .p(12.0)
                .gap(12.0)
                .rounded(9.0)
                .align_center()
                .justify_between()
                .visible_when(move || {
                    if let Some(ref i) = i18n_vis {
                        let _ = i.locale();
                    }
                    let q = query.get();
                    let c = active_cat.get();
                    matches_query(
                        &q,
                        c,
                        SettingsCategory::Plugins,
                        &t(meta.name_key),
                        &t(meta.desc_key),
                        meta.id,
                    )
                })
                .bind_bg(move || theme.get().bg)
                .bind_border(1.0, move || theme.get().border_subtle)
                .child(
                    row()
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .gap(10.0)
                        .align_center()
                        .child(
                            row()
                                .w(30.0)
                                .h(30.0)
                                .rounded(8.0)
                                .align_center()
                                .justify_center()
                                .bind_bg(move || theme.get().surface_elevated)
                                .child(icon_colored(meta.icon, 15.0, move || {
                                    if p_enabled.get() {
                                        theme.get().accent
                                    } else {
                                        theme.get().text_muted
                                    }
                                })),
                        )
                        .child(
                            col()
                                .flex_grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    text_reactive(move || {
                                        if let Some(ref i) = i18n_name {
                                            let _ = i.locale();
                                        }
                                        t(meta.name_key)
                                    })
                                    .font_size(13.0)
                                    .font_weight(600)
                                    .bind_text_color(move || theme.get().text),
                                )
                                .child(
                                    text_reactive(move || {
                                        if let Some(ref i) = i18n_desc {
                                            let _ = i.locale();
                                        }
                                        t(meta.desc_key)
                                    })
                                    .font_size(11.5)
                                    .bind_text_color(move || theme.get().text_muted),
                                ),
                        ),
                )
                .child(switch(theme, "", p_enabled)),
        );
    }

    // ---- Storage & SQLite section ----
    let ws_db = ws.clone();
    let sqlite_badge = row()
        .px(10.0)
        .py(6.0)
        .rounded(7.0)
        .gap(6.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(icon_colored(Icon::Database, 13.5, move || {
            theme.get().success
        }))
        .child(
            text_reactive(move || {
                if !open.get() {
                    return String::new();
                }
                let recents = ws_db.recent_projects_count();
                let pinned = ws_db.pinned_count();
                format!("WAL · {recents} projects · {pinned} pinned")
            })
            .font_size(11.5)
            .font_family("monospace")
            .trim_text_box()
            .bind_text_color(move || theme.get().text),
        );

    list_col = list_col.child(setting_row(
        theme,
        "settings.sqlite_title",
        "settings.sqlite_desc",
        "sqlite database db storage wal recent pinned база данных",
        SettingsCategory::Storage,
        active_cat,
        query,
        i18n_opt.clone(),
        sqlite_badge,
    ));

    // Empty-search feedback row when query matches zero settings or plugins
    let static_meta: &'static [(&'static str, &'static str, &'static str)] = &[
        (
            "settings.ui_scale_title",
            "settings.ui_scale_desc",
            "scale zoom dpi size ui масштаб размер",
        ),
        (
            "settings.theme_title",
            "settings.theme_desc",
            "theme dark light contrast color тема светлая темная",
        ),
        (
            "settings.accent_title",
            "settings.accent_desc",
            "accent hue color palette акцент цвет",
        ),
        (
            "settings.language_title",
            "settings.language_desc",
            "language locale i18n russian english язык русский",
        ),
        (
            "settings.reduced_motion_title",
            "settings.reduced_motion_desc",
            "animation motion spring reduced анимация",
        ),
        (
            "settings.font_size_title",
            "settings.font_size_desc",
            "font size code editor zoom шрифт",
        ),
        (
            "settings.tab_size_title",
            "settings.tab_size_desc",
            "tab spaces indent width табуляция отступ",
        ),
        (
            "settings.minimap_title",
            "settings.minimap_desc",
            "minimap overview scrollbar миникарта",
        ),
        (
            "settings.auto_close_title",
            "settings.auto_close_desc",
            "brackets quotes pairs auto close скобки кавычки",
        ),
        (
            "settings.vim_mode_title",
            "settings.vim_mode_desc",
            "vim nvim modal normal insert visual command alt+v вим режим",
        ),
        (
            "settings.format_on_save_title",
            "settings.format_on_save_desc",
            "format save lsp rustfmt prettier post save форматирование сохранение",
        ),
        (
            "settings.search_open_title",
            "settings.search_open_desc",
            "search open buffers tabs поиск вкладки",
        ),
        (
            "settings.search_disk_title",
            "settings.search_disk_desc",
            "search workspace disk files поиск файлы",
        ),
        (
            "settings.sqlite_title",
            "settings.sqlite_desc",
            "sqlite database db storage wal recent pinned база данных",
        ),
    ];
    let plugin_metas: Vec<(&'static str, &'static str, &'static str)> = ws
        .plugins
        .entries()
        .iter()
        .map(|p| (p.meta.name_key, p.meta.desc_key, p.meta.id))
        .collect();
    let i18n_empty_vis = i18n_opt.clone();
    let i18n_empty_txt = i18n_opt.clone();
    list_col = list_col.child(
        row()
            .w_full()
            .py(32.0)
            .align_center()
            .justify_center()
            .visible_when(move || {
                if let Some(ref i) = i18n_empty_vis {
                    let _ = i.locale();
                }
                let q = query.get();
                if q.trim().is_empty() {
                    return false;
                }
                let any_static = static_meta.iter().any(|&(tk, dk, kw)| {
                    matches_query(
                        &q,
                        SettingsCategory::All,
                        SettingsCategory::All,
                        &t(tk),
                        &t(dk),
                        kw,
                    )
                });
                let any_plugin = plugin_metas.iter().any(|&(tk, dk, id)| {
                    matches_query(
                        &q,
                        SettingsCategory::All,
                        SettingsCategory::Plugins,
                        &t(tk),
                        &t(dk),
                        id,
                    )
                });
                !any_static && !any_plugin
            })
            .child(
                text_reactive(move || {
                    if let Some(ref i) = i18n_empty_txt {
                        let _ = i.locale();
                    }
                    t("settings.no_results")
                })
                .font_size(13.0)
                .bind_text_color(move || theme.get().text_muted),
            ),
    );

    // ---- Footer with Reset Defaults + Close ----
    let ws_reset = ws.clone();
    let ctx_reset = ctx.clone();
    let i18n_reset = i18n_opt.clone();
    let i18n_close = i18n_opt;

    let footer = row()
        .w_full()
        .align_center()
        .justify_between()
        .child(
            row()
                .h(32.0)
                .px(12.0)
                .rounded(7.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Reset default settings")
                .bind_bg(move || theme.get().surface_elevated)
                .bind_hover_bg(move || theme.get().surface_hover)
                .bind_border(1.0, move || theme.get().border_subtle)
                .on_click(move || {
                    ctx_reset.set_ui_scale(DEFAULT_UI_SCALE);
                    ws_reset.editor_font_size.set(DEFAULT_FONT_SIZE);
                    ws_reset.tab_spaces.set(4);
                    ws_reset.show_minimap.set(true);
                    ws_reset.auto_close_pairs.set(true);
                    ws_reset.vim_mode.set(false);
                    ws_reset.format_on_save.set(false);
                    ws_reset.accent_hue.set(255.0);
                    reduced_sig.set(false);
                    for p in ws_reset.plugins.entries() {
                        p.enabled.set(p.meta.default_enabled);
                    }
                    theme.set(ThemeTokens::dark(false));
                    if let Some(toasts) = ctx_reset.toasts() {
                        toasts.info(t("toast.settings_reset"));
                    }
                })
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_reset {
                            let _ = i.locale();
                        }
                        t("settings.reset_all")
                    })
                    .font_size(12.0)
                    .font_weight(600)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
                ),
        )
        .child(
            row()
                .h(32.0)
                .px(16.0)
                .rounded(7.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label("Done settings")
                .bind_bg(move || theme.get().accent)
                .bind_hover_bg(move || theme.get().accent_hover)
                .on_click(move || open.set(false))
                .child(
                    text_reactive(move || {
                        if let Some(ref i) = i18n_close {
                            let _ = i.locale();
                        }
                        t("settings.close")
                    })
                    .font_size(12.5)
                    .font_weight(600)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().accent_fg),
                ),
        );

    let settings_modal = modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .bind_modal_scrim(move || {
            let scrim = theme.get().scrim;
            let p = entry.get().clamp(0.0, 1.0);
            scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
        })
        .bind_opacity(move || 0.86 + 0.14 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * 6.0)
            }
        })
        .on_dismiss(move || open.set(false))
        .w(800.0)
        .max_w(880.0)
        .h(560.0)
        .p(14.0)
        .gap(12.0)
        .rounded(12.0);
    bind_skin_surface(
        settings_modal,
        theme,
        SurfaceRole::Modal,
        |t| t.surface,
        |t| (1.0, t.border),
        Some(12.0),
        |_| {
            Some(iney::core::ShadowStyle {
                color: Color::BLACK.with_alpha(0.50),
                blur_radius: 32.0,
                spread: 0.0,
                offset: Point::new(0.0, 12.0),
            })
        },
    )
    .child(header)
    .child(
        row()
            .w_full()
            .h(1.0)
            .bind_bg(move || theme.get().border_subtle),
    )
    .child(
        row()
            .w_full()
            .flex_grow(1.0)
            .min_h(0.0)
            .gap(12.0)
            .child(nav_col)
            .child(
                scroll_y()
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .child(list_col),
            ),
    )
    .child(
        row()
            .w_full()
            .h(1.0)
            .bind_bg(move || theme.get().border_subtle),
    )
    .child(footer)
}
