//! Mini native desktop app built with `iney-dsl` (`.iney` + inline `ui!`), `iney-router`,
//! `iney-storage`, `iney-i18n`, and `iney-ui`.
//!
//! Features persisted across restarts via `iney-storage` (XDG `AppDirs` + atomic JSON `KvStore` + LRU `DiskCache`):
//! - Active theme (`Light`/`Dark`), active language (`RU`/`EN`), task counter, preferences, and `RouterSnapshot`!
//! - Multi-screen animated navigation via `iney-router` (`/` Workspace, `/task/:id?tab=...`, `/settings`).
//!
//! Run live:
//!   `cargo run --release -p iney-dsl-demo`

use std::sync::{Arc, OnceLock};

use iney_core::{ImageFrame, PerfTelemetry, Scene, View};
use iney_dsl::{include_ui, ui};
use iney_i18n::{Catalog, LocaleId, format_bytes, i18n_args};
use iney_math::{Color, Size};
use iney_platform::WindowConfig;
use iney_reactive::{Signal, create_effect, create_signal};
use iney_router::{
    RouteLocation, RoutePanel, RoutePattern, Router, RouterSnapshot, TransitionKind,
    router_outlet_dynamic,
};
use iney_storage::{AppDirs, DiskCache, KvStore, persisted_signal};
use iney_ui::{
    FileDialogConfig, FileDialogResult, FileFilter, FileSelectionMode, Theme, ThemeTokens,
    file_dialog, titlebar,
};

const EN_STRINGS: &str = r#"{
    "hero": {
        "title": "iney-dsl Mini Workspace",
        "subtitle": "Sass-style .iney + inline ui! + iney-router + iney-storage — 0 B DSL overhead."
    },
    "stat": {
        "tasks": "Active Tasks",
        "tasks_hint": "Persisted & CLDR plural",
        "files": "Attached Files",
        "files_hint": "Via file_dialog",
        "frame": "Frame Time",
        "frame_hint": "Live telemetry"
    },
    "task": {
        "title": "Task Detail & Deep Links",
        "subtitle": "Demonstrates dynamic :id path params, ?query strings, and Back/Forward spring transitions."
    },
    "storage": {
        "title": "Local Storage & Disk Cache",
        "subtitle": "Atomic JSON KvStore + schema migrations + bounded LRU DiskCache persisted to XDG dirs."
    },
    "tasks_status": "{n, plural, =0 {No tasks queued yet} one {# task in your queue} other {# tasks in your queue}}",
    "milestone": "Sprint ready! Tags:",
    "footer": {
        "hint": "closes modal overlays"
    }
}"#;

const RU_STRINGS: &str = r#"{
    "hero": {
        "title": "Мини-пространство iney-dsl",
        "subtitle": "Sass .iney + инлайн ui! + iney-router + iney-storage — 0 Б оверхеда DSL."
    },
    "stat": {
        "tasks": "Активные задачи",
        "tasks_hint": "На диске + CLDR",
        "files": "Прикреплено файлов",
        "files_hint": "Через file_dialog",
        "frame": "Время кадра",
        "frame_hint": "Живая телеметрия"
    },
    "task": {
        "title": "Карточка задачи и Deep Links",
        "subtitle": "Динамический параметр :id, query-строка ?tab и пружинные переходы Назад/Вперёд."
    },
    "storage": {
        "title": "Хранилище и дисковый кэш",
        "subtitle": "Атомарный JSON KvStore, миграции схемы и LRU DiskCache в системных XDG-каталогах."
    },
    "tasks_status": "{n, plural, =0 {Пока нет задач в очереди} one {# задача в очереди} few {# задачи в очереди} many {# задач в очереди} other {# задачи в очереди}}",
    "milestone": "Спринт готов! Теги:",
    "footer": {
        "hint": "закрывает модальные окна"
    }
}"#;

fn catalog() -> &'static Catalog {
    static CAT: OnceLock<Catalog> = OnceLock::new();
    CAT.get_or_init(|| {
        let mut cat = Catalog::new("en-US");
        cat.add_json_str("en-US", None, EN_STRINGS).expect("en");
        cat.add_json_str("ru-RU", None, RU_STRINGS).expect("ru");
        cat
    })
}

fn tr(loc: Signal<LocaleId>, key: &str) -> String {
    catalog().translate(&loc.get(), key)
}

fn tr_tasks(loc: Signal<LocaleId>, count: i32) -> String {
    catalog().translate_args(&loc.get(), "tasks_status", &i18n_args!("n" => count))
}

fn format_cache_size(loc: Signal<LocaleId>, bytes: u64) -> String {
    format_bytes(&loc.get(), bytes)
}

fn active_task_id(loc: &RouteLocation) -> String {
    let pat = RoutePattern::compile("/task/:id");
    pat.matches(&loc.path)
        .and_then(|p| p.get("id").map(|id| format!("#{id}")))
        .unwrap_or_else(|| String::from("—"))
}

fn active_task_tab(loc: &RouteLocation) -> String {
    loc.query
        .get("tab")
        .map_or_else(|| String::from("overview"), ToOwned::to_owned)
}

fn inline_macro_pill(theme: Theme) -> View {
    ui! {
        row(
            padding = (3px, 8px),
            rounded = 999px,
            align = center,
            bg = @theme.get().surface_elevated,
            border = @(1px, theme.get().border_subtle)
        )
            text("ui! + .iney", font_size = 11px, font_weight = 650, font_family = "monospace", color = @theme.get().text_muted)
    }
}

fn stat_tile(
    theme: Theme,
    loc: Signal<LocaleId>,
    label_key: &'static str,
    hint_key: &'static str,
    accent_dot: Color,
    value_fn: impl Fn() -> String + 'static,
) -> View {
    include_ui!("ui/stat_tile.iney")
}

fn next_transition(cur: TransitionKind) -> TransitionKind {
    let all = TransitionKind::ALL;
    let idx = all.iter().position(|&k| k == cur).unwrap_or(0);
    all[(idx + 1) % all.len()]
}

fn build_transition_picker(
    theme: Theme,
    transition_key: Signal<String>,
    transition_sig: Signal<TransitionKind>,
) -> View {
    let mut pills = iney_core::row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .align_center();
    for &kind in TransitionKind::ALL {
        let lbl = kind.label();
        let key = kind.as_key();
        let aria = format!("Transition {key}");
        let pill = ui! {
            row(
                padding = (6px, 10px),
                rounded = 8px,
                align = center,
                cursor = pointer,
                role = button,
                aria_label = aria,
                bg = @if transition_sig.get() == kind { theme.get().accent } else { theme.get().surface },
                hover_bg = @if transition_sig.get() == kind { theme.get().accent_hover } else { theme.get().surface_hover },
                border = @(1px, if transition_sig.get() == kind { theme.get().accent } else { theme.get().border_subtle }),
                @click = transition_key.set(key.to_owned())
            )
                text(
                    lbl,
                    font_size = 12px,
                    font_weight = 600,
                    text_wrap = nowrap,
                    trim_text_box = true,
                    color = @if transition_sig.get() == kind { theme.get().accent_fg } else { theme.get().text }
                )
        };
        pills = pills.child(pill);
    }
    pills
}

fn build_nav_bar(
    theme: Theme,
    theme_dark: Signal<bool>,
    lang_tag: Signal<String>,
    transition_key: Signal<String>,
    transition_sig: Signal<TransitionKind>,
    router: &Router,
) -> View {
    let r_back = router.clone();
    let r_back_op = router.clone();
    let r_fwd = router.clone();
    let r_fwd_op = router.clone();
    let r_ws = router.clone();
    let r_task = router.clone();
    let r_set = router.clone();
    let loc_sig = router.location_signal();

    let nav_tab = |label: &'static str,
                   aria: &'static str,
                   match_prefix: &'static str,
                   on_go: Box<dyn Fn()>| {
        ui! {
            row(
                padding = (6px, 11px),
                rounded = 8px,
                align = center,
                cursor = pointer,
                role = button,
                aria_label = aria,
                bg = @if is_route_active(&loc_sig.get().path, match_prefix) { theme.get().accent } else { theme.get().surface_elevated },
                hover_bg = @if is_route_active(&loc_sig.get().path, match_prefix) { theme.get().accent_hover } else { theme.get().surface_hover },
                border = @(1px, if is_route_active(&loc_sig.get().path, match_prefix) { theme.get().accent } else { theme.get().border_subtle }),
                on_click = on_go
            )
                text(
                    label,
                    font_size = 12px,
                    font_weight = 600,
                    text_wrap = nowrap,
                    trim_text_box = true,
                    color = @if is_route_active(&loc_sig.get().path, match_prefix) { theme.get().accent_fg } else { theme.get().text }
                )
        }
    };

    let tab_ws = nav_tab(
        "Workspace",
        "Nav Workspace",
        "/",
        Box::new(move || {
            let _ = r_ws.push("/");
        }),
    );
    let tab_task = nav_tab(
        "Task #42",
        "Nav Task",
        "/task",
        Box::new(move || {
            let _ = r_task.push("/task/42?tab=details");
        }),
    );
    let tab_set = nav_tab(
        "Storage",
        "Nav Storage",
        "/settings",
        Box::new(move || {
            let _ = r_set.push("/settings");
        }),
    );

    ui! {
        row(
            w = 100%,
            padding = (8px, 14px),
            gap = 8px,
            flex_wrap = true,
            align = center,
            justify = between,
            bg = @theme.get().surface,
            border = @(1px, theme.get().border_subtle)
        )
            row(gap = 6px, flex_wrap = true, align = center)
                icon_button("←", "History back", opacity = @if r_back_op.can_back() { 1.0_f32 } else { 0.38_f32 }, @click = { let _ = r_back.back(); })
                icon_button("→", "History forward", opacity = @if r_fwd_op.can_forward() { 1.0_f32 } else { 0.38_f32 }, @click = { let _ = r_fwd.forward(); })
                @view tab_ws
                @view tab_task
                @view tab_set

            row(gap = 6px, align = center)
                row(
                    padding = (6px, 10px),
                    rounded = 8px,
                    align = center,
                    cursor = pointer,
                    role = button,
                    aria_label = "Cycle transition",
                    bg = @theme.get().surface_elevated,
                    hover_bg = @theme.get().surface_hover,
                    border = @(1px, theme.get().border_subtle),
                    @click = transition_key.set(next_transition(transition_sig.get_untracked()).as_key().to_owned())
                )
                    text(@format!("FX: {}", transition_sig.get().label()), font_size = 11.5px, font_weight = 650, text_wrap = nowrap, trim_text_box = true, color = @theme.get().accent)
                button("RU", variant = secondary, size = sm, aria_label = "Lang RU", @click = lang_tag.set(String::from("ru-RU")))
                button("EN", variant = secondary, size = sm, aria_label = "Lang EN", @click = lang_tag.set(String::from("en-US")))
                button("Theme", variant = secondary, size = sm, aria_label = "Toggle Theme", @click = { theme_dark.update(|d| *d = !*d); })
    }
}

fn is_route_active(path: &str, prefix: &str) -> bool {
    if prefix == "/" {
        path == "/"
    } else {
        path == prefix || path.starts_with(&format!("{prefix}/"))
    }
}

fn spark_icon_frame() -> ImageFrame {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            let dx = f32::from(x) - 7.5;
            let dy = f32::from(y) - 7.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist < 5.8 {
                let t = (1.0 - dist / 5.8).clamp(0.0, 1.0);
                rgba.extend_from_slice(&[
                    (190.0 + 65.0 * t) as u8,
                    (225.0 + 30.0 * t) as u8,
                    255,
                    255,
                ]);
            } else {
                rgba.extend_from_slice(&[37, 99, 235, 255]);
            }
        }
    }
    ImageFrame {
        width: 16,
        height: 16,
        rgba: Arc::from(rgba),
    }
}

fn build_app_with_storage(
    telemetry: Signal<PerfTelemetry>,
    scene: &Scene,
    store: KvStore,
    cache: DiskCache,
    storage_path_label: String,
) -> View {
    // Run forward schema migration once (v0 -> v1).
    let _ = store.migrate(1, |_from, _s| Ok(()));
    let schema_ver = store.schema_version();

    // Persisted reactive preferences (`iney-storage::persisted_signal`)!
    let theme_dark = persisted_signal(&store, "ui.dark", true);
    let lang_tag = persisted_signal(&store, "ui.locale", String::from("ru-RU"));
    let transition_key = persisted_signal(&store, "ui.transition", String::from("slide_fade"));
    let tasks = persisted_signal(&store, "workspace.tasks", 2_i32);
    let autosave = persisted_signal(&store, "prefs.autosave", true);
    let vulkan_on = persisted_signal(&store, "prefs.vulkan", true);
    let target_pct = persisted_signal(&store, "prefs.target_pct", 75.0_f32);

    let initial_tokens = if theme_dark.get_untracked() {
        ThemeTokens::dark_with_hue(255.0, false)
    } else {
        ThemeTokens::light_with_hue(255.0, false)
    };
    let theme = Theme::new(initial_tokens);
    create_effect(move || {
        let dark = theme_dark.get();
        let next = if dark {
            ThemeTokens::dark_with_hue(255.0, false)
        } else {
            ThemeTokens::light_with_hue(255.0, false)
        };
        theme.set(next);
    });

    let lang = create_signal(LocaleId::from(lang_tag.get_untracked().as_str()));
    create_effect(move || {
        lang.set(LocaleId::from(lang_tag.get().as_str()));
    });

    let transition_sig = create_signal(
        TransitionKind::from_key(&transition_key.get_untracked()).unwrap_or_default(),
    );
    create_effect(move || {
        transition_sig.set(TransitionKind::from_key(&transition_key.get()).unwrap_or_default());
    });

    let target_ratio = create_signal((target_pct.get_untracked() / 100.0).clamp(0.0, 1.0));
    create_effect(move || target_ratio.set((target_pct.get() / 100.0).clamp(0.0, 1.0)));

    // Multi-screen `iney-router` with history restored & auto-saved in `KvStore`!
    let router = Router::new("/");
    router
        .route("workspace", "/")
        .route("task_detail", "/task/:id")
        .route("settings", "/settings")
        .fallback("workspace");

    if let (Some(entries), Some(index)) = (
        store.get::<Vec<String>>("nav.entries"),
        store.get::<usize>("nav.index"),
    ) {
        router.restore(&RouterSnapshot { entries, index });
    }
    {
        let r_persist = router.clone();
        let store_nav = store.clone();
        create_effect(move || {
            let _ = r_persist.nav_seq();
            let snap = r_persist.snapshot();
            let _ = store_nav.set("nav.entries", &snap.entries);
            let _ = store_nav.set("nav.index", &snap.index);
        });
    }

    let loc_sig = router.location_signal();

    // Live DiskCache telemetry signals.
    let cache_entries = create_signal(cache.entry_count());
    let cache_bytes = create_signal(cache.total_bytes());
    let cache_seq = create_signal(1_u64);

    // File picker modal state.
    let picker_open = create_signal(false);
    let picker_cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .title("Attach Project Files")
            .filters([
                FileFilter::extensions("Rust & DSL", ["rs", "toml", "iney"]),
                FileFilter::all(),
            ]),
    );
    let attached_count = create_signal(0_usize);
    let attached_summary = create_signal(String::from("No files attached"));
    let spark_icon = spark_icon_frame();
    let tags = ["Rust", "Wayland", "Vulkan", "Zero-Cost"];

    // ---- Screen 1: Workspace (`/`) ----
    let r_open_42 = router.clone();
    let open_task_42 = move || {
        let _ = r_open_42.push("/task/42?tab=details");
    };
    let reset_all = move || {
        tasks.set(0);
        attached_count.set(0);
        attached_summary.set(String::from("No files attached"));
    };
    let workspace_view = include_ui!("ui/workspace.iney");

    // ---- Screen 2: Task Detail (`/task/:id?tab=...`) ----
    let r_t_back = router.clone();
    let r_t_7 = router.clone();
    let r_t_42 = router.clone();
    let r_t_99 = router.clone();
    let r_t_set = router.clone();
    let go_back = move || {
        let _ = r_t_back.back();
    };
    let open_task_7 = move || {
        let _ = r_t_7.push("iney://task/7?tab=files");
    };
    let open_task_42_notes = move || {
        let _ = r_t_42.push("iney://task/42?tab=notes");
    };
    let open_task_99 = move || {
        let _ = r_t_99.push("iney://task/99?tab=activity");
    };
    let open_settings = move || {
        let _ = r_t_set.push("/settings");
    };
    let task_detail_view = include_ui!("ui/task_detail.iney");

    // ---- Screen 3: Storage & Cache (`/settings`) ----
    let c_write = cache.clone();
    let write_cache_blob = move || {
        let idx = cache_seq.get_untracked();
        cache_seq.set(idx + 1);
        let key = format!("preview/snapshot-{idx}.bin");
        let payload = vec![(idx & 0xff) as u8; 4096];
        let _ = c_write.put(&key, &payload, None);
        cache_entries.set(c_write.entry_count());
        cache_bytes.set(c_write.total_bytes());
    };
    let c_clear = cache;
    let clear_disk_cache = move || {
        let _ = c_clear.clear();
        cache_entries.set(c_clear.entry_count());
        cache_bytes.set(c_clear.total_bytes());
    };
    let s_reset = store;
    let reset_storage = move || {
        let _ = s_reset.clear();
        tasks.set(2);
        theme_dark.set(true);
        lang_tag.set(String::from("ru-RU"));
        transition_key.set(String::from("slide_fade"));
        autosave.set(true);
        vulkan_on.set(true);
        target_pct.set(75.0);
    };
    let transition_picker_view = build_transition_picker(theme, transition_key, transition_sig);
    let settings_view = include_ui!("ui/settings.iney");

    // ---- Shell Chrome & Animated Outlet ----
    let titlebar_view = titlebar(
        theme,
        "iney-dsl Mini Example",
        Some(String::from("Sass .iney • Router • Storage")),
        None,
        None,
        scene.decoration_mode(),
        scene.window_commands(),
    );

    let nav_bar_view = build_nav_bar(
        theme,
        theme_dark,
        lang_tag,
        transition_key,
        transition_sig,
        &router,
    );

    let outlet_view = router_outlet_dynamic(
        &router,
        move || transition_sig.get(),
        move || theme.get().reduced_motion,
        vec![
            RoutePanel::new("workspace", workspace_view),
            RoutePanel::new("task_detail", task_detail_view),
            RoutePanel::new("settings", settings_view),
        ],
    );

    let picker_view = file_dialog(theme, picker_cfg, picker_open, move |result| {
        if let FileDialogResult::Selected(paths) = result {
            let count = paths.len();
            attached_count.set(count);
            attached_summary.set(format!("{count} file(s) attached"));
        }
    });

    include_ui!("ui/app.iney")
}

fn build_app(telemetry: Signal<PerfTelemetry>, scene: &Scene) -> View {
    let dirs = AppDirs::for_app("dev.iney.dsl-demo");
    let _ = dirs.ensure_all();
    let cfg_path = dirs.config_file("settings.json");
    let store = KvStore::open_json(&cfg_path).unwrap_or_else(|_| KvStore::in_memory());
    let cache = DiskCache::open(&dirs.cache_dir, 4 * 1024 * 1024).expect("open disk cache");
    let path_label = cfg_path.display().to_string();
    build_app_with_storage(telemetry, scene, store, cache, path_label)
}

fn main() -> std::io::Result<()> {
    let config = WindowConfig {
        title: String::from("iney-dsl — Mini Workspace Example"),
        app_id: String::from("dev.iney.dsl-demo"),
        size: Size::new(880.0, 680.0),
        min_size: Some(Size::new(380.0, 480.0)),
        prefer_client_decorations: true,
        transparent: false,
        max_fps: None,
    };

    #[cfg(target_os = "linux")]
    {
        let stats =
            iney_core::app::desktop::run_window(config, ThemeTokens::dark(false).bg, build_app)?;
        println!(
            "[iney-dsl-demo] backend={} | RSS={:.2} MB | frame={:.2} ms | draws={} | instances={}",
            stats.backend, stats.rss_mb, stats.frame_ms, stats.draw_calls, stats.instances
        );
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Desktop runner currently implemented for Linux Wayland",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_core::{HeadlessApp, Role, reset_animations};
    use iney_reactive::reset_runtime;

    fn click_button(app: &mut HeadlessApp, label: &str) {
        let id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some(label)
            })
            .map_or_else(|| panic!("missing button {label}"), |(id, _)| id);
        app.click(app.scene().node_rect(id).center());
        for _ in 0..35 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("frame after click");
    }

    #[test]
    fn dsl_mini_example_routes_screens_persists_state_across_restart_and_renders_pngs() {
        let tmp = std::env::temp_dir().join(format!("iney-dsl-demo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dirs = AppDirs::in_root(&tmp);
        dirs.ensure_all().expect("ensure dirs");
        let cfg_path = dirs.config_file("settings.json");

        // ---- Session 1: Add task -> inspect Task #42 -> open Storage -> write cache blob -> switch EN & Light ----
        {
            reset_runtime();
            reset_animations();
            let store = KvStore::open_json(&cfg_path).expect("open kv");
            let cache = DiskCache::open(&dirs.cache_dir, 2 * 1024 * 1024).expect("open cache");
            let path_label = cfg_path.display().to_string();

            let mut app =
                HeadlessApp::new(880, 680, 1.0, ThemeTokens::dark(false).bg, move |t, s| {
                    build_app_with_storage(t, s, store.clone(), cache.clone(), path_label.clone())
                });
            app.render_frame().expect("frame 0");

            // 1. Add task (2 -> 3) revealing milestone banner on Workspace Dark RU.
            click_button(&mut app, "Add task button");
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-workspace-dark.png"))
                .expect("save workspace dark");

            // 2. Push `/task/42?tab=details` via router button and save snapshot!
            click_button(&mut app, "Open task 42");
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-task.png"))
                .expect("save task screen");

            // 3. Navigate to `/settings` (`Storage`), write a 4 KB DiskCache blob, pick Depth transition, switch EN + Light!
            click_button(&mut app, "Jump to storage");
            click_button(&mut app, "Write cache blob");
            click_button(&mut app, "Transition depth_push");
            click_button(&mut app, "Lang EN");
            click_button(&mut app, "Toggle Theme");
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-storage-light.png"))
                .expect("save storage light");
        }

        // ---- Session 2 (simulated app restart!): verify KvStore + RouterSnapshot + DiskCache survived! ----
        {
            let reopened = KvStore::open_json(&cfg_path).expect("reopen kv");
            assert_eq!(reopened.schema_version(), 1);
            assert_eq!(reopened.get::<i32>("workspace.tasks"), Some(3));
            assert_eq!(reopened.get::<bool>("ui.dark"), Some(false));
            assert_eq!(
                reopened.get::<String>("ui.locale").as_deref(),
                Some("en-US")
            );
            assert_eq!(
                reopened.get::<String>("ui.transition").as_deref(),
                Some("depth_push")
            );
            let nav_entries: Vec<String> = reopened.get("nav.entries").expect("nav entries");
            assert_eq!(nav_entries.last().map(String::as_str), Some("/settings"));

            let cache_reopened =
                DiskCache::open(&dirs.cache_dir, 2 * 1024 * 1024).expect("reopen cache");
            assert_eq!(cache_reopened.entry_count(), 1);
            assert!(cache_reopened.total_bytes() >= 4096);
        }

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(catalog().audit(&LocaleId::new("en-US")).is_clean());
    }
}
