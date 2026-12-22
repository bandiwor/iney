//! Multi-tier integration tests for the flagship `iney` crate covering every feature profile:
//! - `--no-default-features` (core engine only: zero-cost parity & lifecycle hooks)
//! - `--no-default-features --features dsl` (Level 3 custom UI without `iney-ui`)
//! - default (`ui`, `dsl`, `router`, `i18n`, `storage`: Level 1 quick start & Level 2 custom layout)

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use iney::prelude::*;
use iney::testing::{HeadlessApp, has_active_animations, reset_animations};

#[test]
fn core_only_tier4_and_shell_none_have_zero_overhead_vs_raw_core() {
    iney::reactive::reset_runtime();
    reset_animations();

    let started = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let s_start = Arc::clone(&started);
    let s_shut = Arc::clone(&shutdown);

    // 1. Build via `iney::App` with `Shell::none()`.
    let app_nodes;
    let app_stats;
    {
        let mut test_app = App::new("dev.iney.parity")
            .title("Parity")
            .clear_color(Color::BLACK)
            .provide(42_u32)
            .on_start(move |_| {
                assert_eq!(use_context::<u32>(), 42);
                s_start.store(true, Ordering::SeqCst);
            })
            .on_shutdown(move || {
                s_shut.store(true, Ordering::SeqCst);
            })
            .shell(Shell::none())
            .into_headless_view(400, 200, |_| {
                col()
                    .w_full()
                    .p(12.0)
                    .gap(8.0)
                    .bg(Color::from_hex(0x000f_172a))
                    .child(
                        text("Zero Overhead")
                            .font_size(14.0)
                            .text_color(Color::WHITE),
                    )
            })
            .expect("into_headless_view");

        assert!(started.load(Ordering::SeqCst));
        assert!(!shutdown.load(Ordering::SeqCst));
        app_stats = test_app.render_frame().expect("app frame");
        app_nodes = test_app.scene().live_node_count();
        assert!(!has_active_animations());
        assert!(test_app.has_text("Zero Overhead"));
    }
    assert!(
        shutdown.load(Ordering::SeqCst),
        "on_shutdown must run automatically when TestApp drops"
    );

    // 2. Build identical tree via raw `iney::core::HeadlessApp`.
    iney::reactive::reset_runtime();
    reset_animations();
    let mut raw = HeadlessApp::new(400, 200, 1.0, Color::BLACK, |_, _| {
        col()
            .w_full()
            .p(12.0)
            .gap(8.0)
            .bg(Color::from_hex(0x000f_172a))
            .child(
                text("Zero Overhead")
                    .font_size(14.0)
                    .text_color(Color::WHITE),
            )
    });
    let raw_stats = raw.render_frame().expect("raw frame");

    assert_eq!(app_nodes, raw.scene().live_node_count());
    assert_eq!(app_stats.draw_calls, raw_stats.draw_calls);
    assert_eq!(app_stats.instances, raw_stats.instances);
}

#[cfg(feature = "dsl")]
#[test]
fn tier3_custom_ui_works_without_iney_ui_using_component_macro_and_headless_primitives() {
    #[derive(Clone, Copy)]
    struct BrandTokens {
        surface: Color,
        accent: Color,
        ink: Color,
    }

    #[component]
    fn BrandCard(
        title: impl Into<String>,
        #[prop(default = 10.0_f32)] radius: f32,
        header: Option<View>,
        children: Vec<View>,
    ) -> View {
        let tokens = use_context::<BrandTokens>();
        let heading = title.into();
        let mut root = ui! {
            col(w = 100%, padding = 12px, gap = 8px, rounded = radius, bg = tokens.surface, border = (1px, tokens.accent))
                text(heading, font_size = 15px, font_weight = bold, color = tokens.ink)
        };
        if let Some(h) = header {
            root = root.child(h);
        }
        for c in children {
            root = root.child(c);
        }
        root
    }

    iney::reactive::reset_runtime();
    reset_animations();
    let taps = create_signal(0_u32);
    let name_sig = create_signal(String::new());
    let validation = FieldValidation::for_signal(name_sig, |s| {
        if s.trim().is_empty() {
            Some(String::from("Required"))
        } else {
            None
        }
    });
    assert!(!validation.is_invalid());
    validation.mark_blurred();
    assert!(validation.is_invalid());
    name_sig.set(String::from("ok"));
    assert!(!validation.is_invalid());

    let mut app = App::new("dev.iney.custom-ui-test")
        .clear_color(Color::BLACK)
        .provide(BrandTokens {
            surface: Color::from_hex(0x0011_1827),
            accent: Color::from_hex(0x0038_bdf8),
            ink: Color::WHITE,
        })
        .into_headless_view(520, 260, move |_| {
            ui! {
                col(w = 100%, h = 100%, padding = 14px, gap = 10px)
                    BrandCard(title = "Custom Design System")
                        slot header
                            text("Zero iney-ui", font_size = 11px, color = #38bdf8)
                        row(padding = 6px, rounded = 6px, bg = "#2563eb", role = button, aria_label = "Custom Tap", @click = taps.update(|n| *n += 1))
                            text(@format!("Taps: {}", taps.get()), font_size = 12px, color = #fff)
            }
        })
        .expect("custom ui headless");

    app.render_frame().expect("frame 0");
    assert!(app.has_text("Custom Design System"));
    assert!(app.has_text("Zero iney-ui"));
    assert!(app.has_text("Taps: 0"));

    assert!(app.click_button("Custom Tap"));
    assert_eq!(taps.get_untracked(), 1);
    assert!(app.has_text("Taps: 1"));
}

#[cfg(all(
    feature = "ui",
    feature = "dsl",
    feature = "router",
    feature = "i18n",
    feature = "storage"
))]
#[test]
fn tier1_quick_start_app_routes_persists_syncs_os_theme_and_switches_locales() {
    use std::sync::atomic::AtomicUsize;

    let tmp = std::env::temp_dir().join(format!("iney-facade-tier1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);

    let shutdown_runs = Arc::new(AtomicUsize::new(0));
    let shut_cap = Arc::clone(&shutdown_runs);

    // ---- Session 1: boot via Level 1 declarative App API ----
    {
        iney::reactive::reset_runtime();
        reset_animations();

        let mut app = App::new("dev.example.notes")
            .title("Notes")
            .subtitle("Tier 1")
            .size(720.0, 420.0)
            .theme(ThemeMode::System)
            .catalog(include_locales!("locales/", default = "en-US"))
            .storage_in_dir(&tmp)
            .provide_with(|ctx| {
                let store = ctx.storage().expect("storage").clone();
                persisted_signal(&store, "notes.count", 2_i32)
            })
            .routes(|r| {
                r.transition(TransitionKind::SlideFade)
                    .persist_history("nav.history")
                    .screen("home", "/", || {
                        let note_count = use_context::<Signal<i32>>();
                        let toasts = use_context::<ToastController>();
                        include_ui!("ui/home.iney")
                    })
                    .screen("settings", "/settings", || include_ui!("ui/settings.iney"))
                    .fallback("home")
            })
            .shell(Shell::desktop())
            .on_shutdown(move || {
                shut_cap.fetch_add(1, Ordering::SeqCst);
            })
            .into_headless(720, 420)
            .expect("tier1 headless");

        app.render_frame().expect("frame 0");

        // 1. Clean compile-time i18n catalog audit + initial EN rendering!
        assert!(app.audit_translations("en-US").expect("audit").is_clean());
        assert!(app.has_text("Notes Home"));
        assert!(app.has_text("2 notes"));
        // Persist a mutated counter so Session 2 verifies KvStore auto-flush on drop.
        app.storage()
            .expect("storage")
            .set("notes.count", &5_i32)
            .expect("persist notes.count");

        // 2. Live OS SystemPreferences change (Dark -> Light + HighContrast + ReducedMotion) auto-syncs Theme!
        let theme = app.theme().expect("theme");
        assert_eq!(theme.get_untracked().scheme, ColorScheme::Dark);
        app.set_preferences(SystemPreferences {
            color_scheme: ColorScheme::Light,
            high_contrast: true,
            reduced_motion: true,
            ..SystemPreferences::default()
        });
        app.render_frame().expect("after light prefs");
        assert_eq!(theme.get_untracked().scheme, ColorScheme::Light);
        assert!(theme.get_untracked().high_contrast);
        assert!(theme.get_untracked().reduced_motion);

        // 3. Live locale switch EN -> RU updates `.iney` screens immediately!
        app.i18n().expect("i18n").set_locale("ru-RU");
        app.render_frame().expect("after ru switch");
        assert!(app.has_text("Заметки"));
        assert!(app.has_text("2 заметки"));

        // 4. Trigger toast notification via `Shell::desktop()` ToastController!
        assert!(app.click_button("Notify"));
        assert!(app.has_text("Saved!"));

        // 5. Navigate to `/settings` via `@nav = "/settings"` (persisted automatically to KvStore)!
        assert!(app.click_button("Open Settings"));
        assert_eq!(app.router().expect("router").location().path, "/settings");
        assert!(app.has_text("Настройки приложения"));
    }

    assert_eq!(shutdown_runs.load(Ordering::SeqCst), 1);

    // ---- Session 2: simulated restart restores persisted router history from KvStore! ----
    {
        iney::reactive::reset_runtime();
        reset_animations();

        let mut app2 = App::new("dev.example.notes")
            .title("Notes")
            .theme(ThemeMode::Dark)
            .catalog(include_locales!("locales/", default = "en-US"))
            .storage_in_dir(&tmp)
            .provide_with(|ctx| {
                let store = ctx.storage().expect("storage").clone();
                persisted_signal(&store, "notes.count", 0_i32)
            })
            .routes(|r| {
                r.persist_history("nav.history")
                    .screen("home", "/", || {
                        let note_count = use_context::<Signal<i32>>();
                        let toasts = use_context::<ToastController>();
                        include_ui!("ui/home.iney")
                    })
                    .screen("settings", "/settings", || include_ui!("ui/settings.iney"))
                    .fallback("home")
            })
            .shell(Shell::desktop())
            .into_headless(720, 420)
            .expect("session 2 headless");

        app2.render_frame().expect("session 2 frame");
        assert_eq!(
            app2.router().expect("router").location().path,
            "/settings",
            "persisted router history must restore last visited route across restart"
        );
        assert!(app2.click_button("Back Home"));
        assert_eq!(app2.router().expect("router").location().path, "/");
        assert!(app2.has_text("5 notes"));
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(all(feature = "ui", feature = "i18n"))]
#[test]
fn multi_window_child_and_modal_inherit_theme_i18n_and_dispose_independently() {
    use std::sync::atomic::AtomicUsize;

    #[derive(Clone)]
    struct AppCounter(Signal<u32>);

    iney::reactive::reset_runtime();
    reset_animations();

    let child_cleanups = Arc::new(AtomicUsize::new(0));
    let child_clean_cap = Arc::clone(&child_cleanups);
    let root_shutdowns = Arc::new(AtomicUsize::new(0));
    let root_shut_cap = Arc::clone(&root_shutdowns);
    let child_handle_slot: std::rc::Rc<std::cell::RefCell<Option<WindowHandle>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let child_handle_cap = std::rc::Rc::clone(&child_handle_slot);

    {
        let mut app = App::new("dev.example.multiwin")
            .title("Main Studio")
            .theme(ThemeMode::Dark)
            .i18n(|b| {
                b.default_locale("en-US")
                    .json("en-US", r#"{"inspector": "Inspector", "bump": "Bump +1"}"#)
                    .json(
                        "ru-RU",
                        r#"{"inspector": "Инспектор", "bump": "Увеличить +1"}"#,
                    )
            })
            .provide_with(|_| AppCounter(create_signal(1_u32)))
            .on_shutdown(move || {
                root_shut_cap.fetch_add(1, Ordering::SeqCst);
            })
            .shell(Shell::desktop())
            .into_headless_view(640, 420, move |ctx| {
                let counter = use_context::<AppCounter>();
                let theme = ctx.theme();
                let ctx_open = ctx.clone();
                let child_clean = Arc::clone(&child_clean_cap);
                let handle_cap = std::rc::Rc::clone(&child_handle_cap);

                col()
                    .w_full()
                    .h_full()
                    .p(16.0)
                    .gap(12.0)
                    .child(text_reactive(move || {
                        format!("Main count: {}", counter.0.get())
                    }))
                    .child(
                        button(
                            theme,
                            "Open Inspector",
                            ButtonVariant::Primary,
                            ButtonSize::Md,
                            move || {
                                let child_clean = Arc::clone(&child_clean);
                                let handle = ctx_open.open_utility_window(
                                    "Inspector",
                                    Size::new(320.0, 220.0),
                                    move |child| {
                                        // Child AppContext inherits Theme, I18n, and root AppCounter!
                                        let inherited_theme = child.theme();
                                        let inherited_counter = use_context::<AppCounter>();
                                        let inherited_i18n =
                                            child.i18n().expect("child inherits i18n").clone();
                                        let child_close = child.clone();
                                        on_cleanup(move || {
                                            child_clean.fetch_add(1, Ordering::SeqCst);
                                        });
                                        col()
                                            .w_full()
                                            .h_full()
                                            .p(12.0)
                                            .gap(8.0)
                                            .child(text_reactive(move || {
                                                inherited_i18n.t("inspector")
                                            }))
                                            .child(text_reactive(move || {
                                                format!(
                                                    "Child count: {}",
                                                    inherited_counter.0.get()
                                                )
                                            }))
                                            .child(
                                                button(
                                                    inherited_theme,
                                                    "Bump",
                                                    ButtonVariant::Primary,
                                                    ButtonSize::Sm,
                                                    move || {
                                                        inherited_counter.0.update(|v| *v += 1);
                                                    },
                                                )
                                                .aria_label("Bump"),
                                            )
                                            .child(
                                                button(
                                                    inherited_theme,
                                                    "Close Child",
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Sm,
                                                    move || {
                                                        child_close.close_self();
                                                    },
                                                )
                                                .aria_label("Close Child"),
                                            )
                                    },
                                );
                                *handle_cap.borrow_mut() = Some(handle);
                            },
                        )
                        .aria_label("Open Inspector"),
                    )
            })
            .expect("multiwin headless");

        app.render_all_windows().expect("initial frame");
        assert_eq!(app.window_count(), 1);
        assert!(app.has_text("Main count: 1"));

        // 1. Open utility child window from primary UI button.
        assert!(app.click_button("Open Inspector"));
        app.render_all_windows().expect("both windows");
        assert_eq!(app.window_count(), 2);

        let handle = child_handle_slot
            .borrow()
            .clone()
            .expect("child handle populated");
        let child_id = handle.id().expect("child window id");
        assert!(app.has_text_in(child_id, "Inspector"));
        assert!(app.has_text_in(child_id, "Child count: 1"));

        // 2. Switching locale in root updates the child window reactively!
        app.i18n().expect("i18n").set_locale("ru-RU");
        app.render_all_windows().expect("after locale switch");
        assert!(app.has_text_in(child_id, "Инспектор"));

        // 3. Clicking button inside child window mutates shared state visible in primary window!
        assert!(app.click_button_in(child_id, "Bump"));
        assert!(app.has_text("Main count: 2"));
        assert!(app.has_text_in(child_id, "Child count: 2"));

        // 4. Closing child window disposes ONLY child's reactive scope; root shutdown hasn't fired!
        assert!(app.click_button_in(child_id, "Close Child"));
        assert_eq!(app.window_count(), 1);
        assert!(!handle.is_open());
        assert_eq!(child_cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(root_shutdowns.load(Ordering::SeqCst), 0);
    }

    assert_eq!(root_shutdowns.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "ui")]
#[test]
fn toast_auto_dismisses_and_stays_isolated_per_window() {
    use std::time::{Duration, Instant};

    iney::reactive::reset_runtime();
    reset_animations();

    let mut app = App::new("dev.example.toast_iso")
        .title("Main Window")
        .theme(ThemeMode::Dark)
        .shell(Shell::desktop())
        .into_headless_view(800, 500, move |ctx| {
            let theme = ctx.theme();
            let ctx_open = ctx.clone();
            let toasts = ctx.toasts().expect("desktop shell provides toasts");
            col().w_full().h_full().p(16.0).gap(8.0).child(
                button(
                    theme,
                    "Pop Child",
                    ButtonVariant::Primary,
                    ButtonSize::Md,
                    move || {
                        let _ = ctx_open.open_utility_window(
                            "Child Window",
                            Size::new(400.0, 300.0),
                            |child_ctx| {
                                let t = child_ctx.theme();
                                Shell::desktop().wrap(
                                    child_ctx,
                                    col().w_full().h_full().child(
                                        text("Child body").bind_text_color(move || t.get().text),
                                    ),
                                )
                            },
                        );
                        toasts.push_with_duration(
                            ToastTone::Info,
                            "Parent-only transient toast",
                            Some(Duration::from_millis(30)),
                        );
                    },
                )
                .aria_label("Pop Child"),
            )
        })
        .expect("toast headless");

    app.render_frame().expect("frame 0");
    assert!(app.click_button("Pop Child"));
    app.render_all_windows().expect("both windows");
    assert_eq!(app.window_count(), 2);
    let child_win = app.window_ids()[1];

    // Toast appears ONLY in the primary window, never duplicated into the child window!
    assert!(app.has_text("Parent-only transient toast"));
    assert!(
        !app.has_text_in(child_win, "Parent-only transient toast"),
        "child window must own an isolated ToastController"
    );

    // Wait for the 30ms auto-dismiss timer to expire and verify the toast disappears cleanly!
    let deadline = Instant::now() + Duration::from_secs(2);
    while app.has_text("Parent-only transient toast") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        let _ = app.render_all_windows();
    }
    assert!(
        !app.has_text("Parent-only transient toast"),
        "transient toast must auto-dismiss once its timer expires"
    );
}

#[cfg(feature = "ui")]
#[test]
fn global_ui_scale_updates_viewport_and_scale_factor_across_windows() {
    iney::reactive::reset_runtime();
    reset_animations();

    let mut app = App::new("dev.example.ui_scale")
        .title("Scale Test")
        .theme(ThemeMode::Dark)
        .into_headless_view(1000, 600, |ctx| {
            let scale = ctx.ui_scale();
            let ctx_up = ctx.clone();
            let ctx_child = ctx.clone();
            let theme = ctx.theme();
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(8.0)
                .child(text_reactive(move || {
                    format!("Scale: {:.0}%", scale.get() * 100.0)
                }))
                .child(
                    button(
                        theme,
                        "Scale 125%",
                        ButtonVariant::Primary,
                        ButtonSize::Md,
                        move || ctx_up.set_ui_scale(1.25),
                    )
                    .aria_label("Scale 125%"),
                )
                .child(
                    button(
                        theme,
                        "Spawn Child",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || {
                            let _ = ctx_child.open_utility_window(
                                "Scaled Child",
                                Size::new(400.0, 300.0),
                                |c| {
                                    let s = c.ui_scale();
                                    col().w_full().h_full().child(text_reactive(move || {
                                        format!("Child scale: {:.0}%", s.get() * 100.0)
                                    }))
                                },
                            );
                        },
                    )
                    .aria_label("Spawn Child"),
                )
        })
        .expect("scale headless");

    app.render_all_windows().expect("frame 0");
    assert!(app.has_text("Scale: 100%"));
    assert!((app.scene().scale_factor() - 1.0).abs() < 1e-4);

    assert!(app.click_button("Spawn Child"));
    app.render_all_windows().expect("with child");
    assert_eq!(app.window_count(), 2);

    assert!(app.click_button("Scale 125%"));
    app.render_all_windows().expect("after 125% scale");
    assert!(app.has_text("Scale: 125%"));
    assert!((app.scene().scale_factor() - 1.25).abs() < 1e-4);
    assert!((app.scene().viewport().width - 800.0).abs() < 0.5);
    assert!((app.scene().viewport().height - 480.0).abs() < 0.5);

    let child_id = app.window_ids()[1];
    assert!(app.has_text_in(child_id, "Child scale: 125%"));
}

#[cfg(all(feature = "ui", feature = "db"))]
#[test]
fn app_sqlite_database_migrations_and_live_query_integration() {
    use iney::db::{Migration, SelectQuery, sql_params};

    const MIGRATIONS: &[Migration] = &[Migration::new(
        1,
        "create_notes",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);",
    )];

    iney::reactive::reset_runtime();
    reset_animations();

    let mut app = App::new("dev.example.db_app")
        .title("DB App")
        .theme(ThemeMode::Dark)
        .database_in_memory()
        .database_migrations(MIGRATIONS)
        .into_headless_view(600, 400, |ctx| {
            let db = ctx.db().expect("SQLite database configured").clone();
            let live = db.live_query_sync(&["notes"], |conn| {
                conn.query_map("SELECT body FROM notes ORDER BY id ASC", &[], |r| {
                    r.get::<String>(0)
                })
            });
            let db_add = db.clone();
            let theme = ctx.theme();
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(8.0)
                .child(text_reactive(move || {
                    let count = live.data.with(|opt| opt.as_ref().map_or(0, Vec::len));
                    format!("Rows: {count}")
                }))
                .child(
                    button(
                        theme,
                        "Insert Note",
                        ButtonVariant::Primary,
                        ButtonSize::Md,
                        move || {
                            let _ = db_add.execute_on(
                                &["notes"],
                                "INSERT INTO notes (body) VALUES (?1)",
                                &sql_params!["hello sqlite"],
                            );
                        },
                    )
                    .aria_label("Insert Note"),
                )
        })
        .expect("db app headless");

    app.render_frame().expect("db frame 0");
    assert!(app.has_text("Rows: 0"));
    assert!(app.click_button("Insert Note"));
    app.render_frame().expect("db frame 1");
    assert!(app.has_text("Rows: 1"));

    let db = app.db().expect("TestApp::db()");
    let bodies: Vec<(String,)> = db
        .select(&SelectQuery::from("notes").columns(&["body"]))
        .expect("select notes");
    assert_eq!(bodies, vec![(String::from("hello sqlite"),)]);
}
