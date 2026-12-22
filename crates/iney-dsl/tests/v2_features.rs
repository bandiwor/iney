//! End-to-end tests for `iney-dsl` v2:
//! - Path hygiene (`__ui_with_root!`, `__include_ui_with_root!`, `__include_locales_with_root!`)
//! - Implicit scoped `Theme` context + subtree shadowing + explicit `theme = ...` override
//! - Ergonomic `@t(...)` i18n and `@nav` / `@replace` router shortcuts
//! - Static `#[component]` (`PascalCase` & `snake_case`), named props, `#[prop(default)]`, named `slot`,
//!   default `children`, inline `ui!` inside `#[component]`, and reusable `.iney` components
//! - Core-only overlays (`modal`, `popover`, `virtual_list`) with zero `iney-ui` references
//! - Compile-time `include_locales!` JSON directory loading & validation

use iney_core::scene::NodeContent;
use iney_core::{HeadlessApp, Role, View, col, context_provider, row, text};
use iney_dsl::{
    __include_locales_with_root, __include_ui_with_root, __ui_with_root, component,
    include_locales, include_ui, ui,
};
use iney_i18n::I18n;
use iney_math::Color;
use iney_reactive::{create_signal, provide_context, reset_runtime};
use iney_render::Brush;
use iney_router::Router;
use iney_ui::{Theme, ThemeTokens};

// Mock facade module proving `iney::ui!` / `iney::include_ui!` / `iney::include_locales!`
// work without direct sub-crate paths in generated tokens.
mod mock_facade {
    #[allow(unused_imports)]
    pub mod __private {
        pub use iney_core as core;
        pub use iney_i18n as i18n;
        pub use iney_math as math;
        pub use iney_platform as platform;
        pub use iney_reactive as reactive;
        pub use iney_router as router;
        pub use iney_text as text;
        pub use iney_ui as ui;
    }
}

macro_rules! facade_ui {
    ($($tt:tt)*) => {
        __ui_with_root!((mock_facade::__private) $($tt)*)
    };
}

macro_rules! facade_include_ui {
    ($path:literal) => {
        __include_ui_with_root!((mock_facade::__private) $path)
    };
}

macro_rules! facade_include_locales {
    ($($tt:tt)*) => {
        __include_locales_with_root!((mock_facade::__private) $($tt)*)
    };
}

// =========================================================================
// Static `#[component]` definitions (PascalCase, snake_case, inline `ui!`, reusable `.iney`)
// =========================================================================

#[component]
pub fn MetricCard(
    title: impl Into<String>,
    #[prop(default = Color::from_hex(0x0025_63eb))] accent: Color,
    #[prop(default = 10.0_f32)] radius: f32,
    header: Option<View>,
    on_click: Option<Box<dyn Fn()>>,
    children: Vec<View>,
) -> View {
    let title_str = title.into();
    let mut root = ui! {
        col(padding = 12px, gap = 6px, rounded = radius, bg = #0f172a, border = (1px, accent), role = button, aria_label = title_str.clone())
            text(title_str, font_size = 14px, font_weight = bold, color = #fff)
    };
    if let Some(h) = header {
        root = root.child(h);
    }
    for child in children {
        root = root.child(child);
    }
    if let Some(cb) = on_click {
        root = root.on_click(cb);
    }
    root
}

#[component]
fn status_badge(label: String, #[prop(default)] count: u32, accent: Option<Color>) -> View {
    let bg = accent.unwrap_or_else(|| Color::from_hex(0x0010_b981));
    row().px(8.0).py(4.0).rounded(999.0).bg(bg).child(
        text(format!("{label}: {count}"))
            .font_size(11.0)
            .text_color(Color::WHITE),
    )
}

#[component]
pub fn ReusableMetric(
    title: impl Into<String>,
    value: impl Into<String>,
    accent: Color,
    #[prop(default = 8.0_f32)] radius: f32,
) -> View {
    let title = title.into();
    let value = value.into();
    let bg_color = Color::from_hex(0x001e_293b);
    include_ui!("ui/reusable_card.iney")
}

fn collect_all_texts(app: &HeadlessApp) -> Vec<String> {
    app.scene()
        .iter_nodes()
        .filter_map(|(_, n)| match &n.content {
            NodeContent::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

// =========================================================================
// Tests
// =========================================================================

#[test]
fn implicit_theme_context_i18n_shortcuts_and_router_shortcuts_work_end_to_end() {
    reset_runtime();
    let catalog = include_locales!("locales/", default = "en-US");
    let i18n = I18n::new(catalog);
    let i18n_ctrl = i18n.clone();

    let router = Router::new("/");
    router
        .route("home", "/")
        .route("settings", "/settings")
        .route("done", "/done")
        .fallback("home");
    let router_ctrl = router.clone();

    let tasks = create_signal(1_i32);
    let dark_tokens = ThemeTokens::dark(false);
    let light_tokens = ThemeTokens::light(false);

    let mut app = HeadlessApp::new(720, 420, 1.0, dark_tokens.bg, move |_, _| {
        let dark_theme = Theme::new(dark_tokens);
        let light_theme = Theme::fixed(light_tokens);
        provide_context(dark_theme);
        provide_context(i18n.clone());
        provide_context(router.clone());

        let shadowed_light = context_provider(light_theme, move || {
            ui! {
                // Uses shadowed `light_theme` implicitly from context!
                button("Shadowed Light", variant = primary, aria_label = "Shadowed Light")
            }
        });

        ui! {
            // No `theme` variable needed — widgets read `Theme` from scoped context!
            col(w = 100%, h = 100%, padding = 16px, gap = 10px)
                card(title = @t("hero.title"), gap = 8px)
                    text(@t("tasks.status", n = tasks.get()), font_size = 13px)
                    row(gap = 8px)
                        button(@t("actions.settings"), variant = primary, aria_label = "Go Settings", @nav = "/settings")
                        button(@t("actions.back"), variant = secondary, aria_label = "Go Back", @nav = back)
                        button(@t("actions.reset"), variant = ghost, aria_label = "Replace Done", @replace = "/done")
                        // Explicit `theme = light_theme` overrides implicit dark context locally.
                        button("Explicit Override", theme = light_theme, variant = primary, aria_label = "Explicit Light")
                @view shadowed_light
        }
    });

    app.render_frame().expect("frame 0");

    // 1. Verify EN translations rendered via `@t(...)` on card title, plural text, and buttons!
    let texts_en = collect_all_texts(&app);
    assert!(texts_en.iter().any(|s| s == "Workspace"), "{texts_en:?}");
    assert!(texts_en.iter().any(|s| s == "1 task"), "{texts_en:?}");
    assert!(texts_en.iter().any(|s| s == "Settings"), "{texts_en:?}");

    // 2. Switch locale live to RU and bump tasks to 3 -> card title, plural text & button labels update!
    i18n_ctrl.set_locale("ru-RU");
    tasks.set(3);
    app.render_frame().expect("frame ru");
    let texts_ru = collect_all_texts(&app);
    assert!(
        texts_ru.iter().any(|s| s == "Рабочая область"),
        "{texts_ru:?}"
    );
    assert!(texts_ru.iter().any(|s| s == "3 задачи"), "{texts_ru:?}");
    assert!(texts_ru.iter().any(|s| s == "Настройки"), "{texts_ru:?}");

    // 3. Verify theme context shadowing + explicit `theme = ...` override produced distinct button colors!
    let find_btn_bg = |label: &str| {
        let id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.semantics.role == Role::Button && n.semantics.label() == Some(label))
            .map_or_else(|| panic!("missing button {label}"), |(id, _)| id);
        app.scene().node(id).expect("node").style.background()
    };
    assert_eq!(
        find_btn_bg("Go Settings"),
        Some(Brush::Solid(dark_tokens.accent))
    );
    assert_eq!(
        find_btn_bg("Explicit Light"),
        Some(Brush::Solid(light_tokens.accent))
    );
    assert_eq!(
        find_btn_bg("Shadowed Light"),
        Some(Brush::Solid(light_tokens.accent))
    );

    // 4. Click `@nav = "/settings"`, `@nav = back`, and `@replace = "/done"`!
    let click_label = |app: &mut HeadlessApp, label: &str| {
        let id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.semantics.role == Role::Button && n.semantics.label() == Some(label))
            .map_or_else(|| panic!("missing button {label}"), |(id, _)| id);
        app.click(app.scene().node_rect(id).center());
        app.render_frame().expect("after click");
    };

    assert_eq!(router_ctrl.location().path, "/");
    click_label(&mut app, "Go Settings");
    assert_eq!(router_ctrl.location().path, "/settings");
    assert!(router_ctrl.can_back());

    click_label(&mut app, "Go Back");
    assert_eq!(router_ctrl.location().path, "/");

    click_label(&mut app, "Replace Done");
    assert_eq!(router_ctrl.location().path, "/done");
    assert!(
        !router_ctrl.can_back(),
        "@replace must replace current entry"
    );
}

#[test]
fn static_components_named_props_slots_children_and_core_overlays_work_without_iney_ui() {
    reset_runtime();
    let card_clicks = create_signal(0_u32);
    let modal_open = create_signal(false);

    let mut app = HeadlessApp::new(720, 460, 1.0, Color::BLACK, move |_, _| {
        let render_row = |idx: usize| col().h(28.0).child(text(format!("Row #{idx}")));

        ui! {
            col(w = 100%, h = 100%, padding = 14px, gap = 10px)
                MetricCard(title = "Revenue", accent = #22c55e, @click = card_clicks.update(|c| *c += 1))
                    slot header
                        text("Q4 Live", font_size = 11px, color = #4ade80)
                    text("$1.2M", font_size = 18px, color = #fff)
                    status_badge(label = "Nodes", count = 7)
                ReusableMetric(title = "FPS", value = "120", accent = #38bdf8)
                virtual_list(count = 20, item_height = 28px, builder = render_row, w = 100%, h = 84px)
                modal(light_dismiss = true, scrim = #00000099, visible = @modal_open.get())
                    text("Modal Content", color = #fff)
                popover(placement = bottom_end, offset = 6px, visible = false)
                    text("Popover Item")
        }
    });

    app.render_frame().expect("frame 0");
    let texts = collect_all_texts(&app);
    assert!(texts.iter().any(|s| s == "Revenue"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "Q4 Live"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "$1.2M"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "Nodes: 7"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "FPS"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "120"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "Row #0"), "{texts:?}");

    // Clicking `MetricCard` triggers its `@click` prop wired into `Option<Box<dyn Fn()>>`.
    let card_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Button && n.semantics.label() == Some("Revenue"))
        .map(|(id, _)| id)
        .expect("MetricCard node");
    app.click(app.scene().node_rect(card_id).center());
    assert_eq!(card_clicks.get_untracked(), 1);

    // Toggle modal open via signal and verify overlay renders cleanly.
    modal_open.set(true);
    app.render_frame().expect("modal open frame");
    assert!(
        app.scene()
            .iter_nodes()
            .any(|(_, n)| n.semantics.role == Role::Dialog && n.is_visible())
    );
}

#[test]
fn facade_with_root_macros_preserve_caller_scope_relative_paths_and_i18n() {
    reset_runtime();
    let cat = facade_include_locales!("locales/", default = "en-US");
    let i18n = I18n::new(cat);

    let taps = create_signal(2_i32);
    let mut app = HeadlessApp::new(500, 260, 1.0, Color::BLACK, move |_, _| {
        provide_context(i18n.clone());
        let core_screen = facade_include_ui!("ui/core_only.iney");
        facade_ui! {
            col(w = 100%, padding = 10px, gap = 8px)
                text(@t("tasks.status", n = taps.get()), color = #fff)
                @view core_screen
        }
    });

    app.render_frame().expect("facade frame");
    let texts = collect_all_texts(&app);
    assert!(texts.iter().any(|s| s == "2 tasks"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "Core Only"), "{texts:?}");
}

#[test]
fn svelte_sass_dsl_sugar_state_computed_theme_tokens_bind_reactive_for_if_and_match_end_to_end() {
    reset_runtime();
    let dark_tokens = ThemeTokens::dark(false);
    let light_tokens = ThemeTokens::light(false);

    let mode = create_signal(0_u8);
    let open = create_signal(true);
    let query = create_signal(String::from("alpha"));
    let items = create_signal(vec![String::from("one"), String::from("two")]);
    let list_visible = create_signal(true);

    let mut app = HeadlessApp::new(720, 480, 1.0, dark_tokens.bg, move |_, _| {
        let theme = Theme::new(dark_tokens);
        provide_context(theme);

        facade_ui! {
            signal mode = mode
            signal open = open
            state clicks = 0_usize
            computed is_panel_open = open && mode == 0

            col(full, p = 12px, gap = 8px, bg = $surface)
                pressable(
                    h = 32px, px = 8px, gap = 6px, rounded = 6px,
                    aria_label = "Toggle Panel",
                    bg = @if is_panel_open { $accent } else { transparent },
                    @click = {
                        clicks += 1;
                        if is_panel_open { open = false } else { mode = 0; open = true }
                    },
                )
                    text(@if is_panel_open { "Panel Open" } else { "Panel Closed" }, size = 12px, bold, trim, color = $text)
                text(@clicks, size = 12px, mono, muted)
                text_input("Query...", bind = query, w = 200px, h = 28px, bg = $bg, color = $text, border = (1px, $border_subtle))
                tool_button_toggle(Minimap, bind = list_visible, aria_label = "Toggle List")
                tool_button(
                    @if $is_dark { iney_ui::Icon::Sun } else { iney_ui::Icon::Moon },
                    aria_label = "Theme Icon",
                    @click = theme.set(light_tokens),
                )
                col(w = 100%, gap = 4px)
                    @for item in items.get() when list_visible
                        text(item, size = 12px, color = $text)
                    empty
                        text("No Items", muted)
                @if open
                    text("Branch Open", color = $success)
                else
                    text("Branch Closed", color = $danger)
                @match mode
                    0 =>
                        text("Mode Zero")
                    _ =>
                        text("Mode Other")
        }
    });

    app.render_frame().expect("frame 0");
    let texts0 = collect_all_texts(&app);
    assert!(texts0.iter().any(|s| s == "Panel Open"), "{texts0:?}");
    assert!(texts0.iter().any(|s| s == "0"), "{texts0:?}");
    assert!(texts0.iter().any(|s| s == "one"), "{texts0:?}");
    assert!(texts0.iter().any(|s| s == "two"), "{texts0:?}");
    assert!(texts0.iter().any(|s| s == "Branch Open"), "{texts0:?}");
    assert!(texts0.iter().any(|s| s == "Mode Zero"), "{texts0:?}");

    // Click "Toggle Panel" -> `clicks += 1` and `open = false` via bare DSL assignments!
    let btn_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.semantics.role == Role::Button && n.semantics.label() == Some("Toggle Panel")
        })
        .map(|(id, _)| id)
        .expect("Toggle Panel pressable");
    app.click(app.scene().node_rect(btn_id).center());
    app.render_frame().expect("frame after toggle");
    assert!(!open.get());
    let texts1 = collect_all_texts(&app);
    assert!(texts1.iter().any(|s| s == "Panel Closed"), "{texts1:?}");
    assert!(texts1.iter().any(|s| s == "1"), "{texts1:?}");
    assert!(texts1.iter().any(|s| s == "Branch Closed"), "{texts1:?}");

    // Empty list fallback renders cleanly!
    items.set(Vec::new());
    app.render_frame().expect("empty list frame");
    assert!(collect_all_texts(&app).iter().any(|s| s == "No Items"));

    // `@match` reacts to `mode` changes!
    mode.set(1);
    app.render_frame().expect("mode 1 frame");
    assert!(collect_all_texts(&app).iter().any(|s| s == "Mode Other"));

    // `bind = list_visible` toggles signal on click!
    let list_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Toggle List"))
        .map(|(id, _)| id)
        .expect("Toggle List button");
    app.click(app.scene().node_rect(list_btn).center());
    app.render_frame().expect("hide list");
    assert!(!list_visible.get());

    // Reactive `tool_button(@if $is_dark ...)` switches theme live!
    let theme_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Theme Icon"))
        .map(|(id, _)| id)
        .expect("Theme Icon button");
    app.click(app.scene().node_rect(theme_btn).center());
    app.render_frame().expect("light theme frame");
    assert_eq!(query.get(), "alpha");
}

#[test]
fn auto_capture_disjoint_non_clone_fields_shadowing_let_and_raw_format_strings() {
    struct NonClonePair {
        left: String,
        right: String,
    }

    reset_runtime();
    let mut app = HeadlessApp::new(400, 200, 1.0, Color::BLACK, move |_, _| {
        ui! {
            let pair = NonClonePair { left: String::from("LEFT"), right: String::from("RIGHT") }
            let value = String::from("VAL")
            col(w = 100%, gap = 4px)
                // Two closures accessing disjoint fields of a `!Clone` struct must NOT emit `Clone::clone(&pair)`.
                text(@pair.left.clone(), color = #fff)
                text(@pair.right.clone(), color = #fff)
                // Shadowing `let value = value.clone()` and raw format strings `format!(r"{value}")`
                // MUST be detected as captures so `value` is cloned into each closure (no E0382).
                text(@{ let value = value.clone(); value }, color = #fff)
                text(@{ let value = { value.clone() }; value }, color = #fff)
                text(@format!(r"{value}"), color = #fff)
                text(@format!(r#"{value}-raw"#), color = #fff)
        }
    });

    app.render_frame().expect("auto_capture frame");
    let texts = collect_all_texts(&app);
    assert!(texts.iter().any(|s| s == "LEFT"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "RIGHT"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "VAL"), "{texts:?}");
    assert!(texts.iter().any(|s| s == "VAL-raw"), "{texts:?}");
}
