//! Mini native desktop app built on the flagship `iney` crate (`.iney` + inline `ui!` +
//! compile-time `include_locales!` + `#[component]` + `iney::App` router & storage).
//!
//! Run live:
//!   `cargo run --release -p iney-dsl-demo`

use std::sync::Arc;

use iney::prelude::*;
use iney::router::RoutePattern;
use iney::ui::{FileDialogConfig, FileDialogResult, FileFilter, FileSelectionMode, file_dialog};

/// Persisted application preferences shared across all screens via `use_context::<DemoState>()`.
#[derive(Clone)]
struct DemoState {
    theme_dark: Signal<bool>,
    lang_tag: Signal<String>,
    transition_key: Signal<String>,
    transition_sig: Signal<TransitionKind>,
    tasks: Signal<i32>,
    autosave: Signal<bool>,
    vulkan_on: Signal<bool>,
    target_pct: Signal<f32>,
    target_ratio: Signal<f32>,
    picker_open: Signal<bool>,
    attached_count: Signal<usize>,
    attached_summary: Signal<String>,
    schema_ver: u32,
}

impl DemoState {
    fn from_context(ctx: &AppContext) -> Self {
        let store = ctx.storage().expect("storage enabled");
        let _ = store.migrate(1, |_from, _s| Ok(()));
        let schema_ver = store.schema_version();

        let theme_dark = persisted_signal(store, "ui.dark", true);
        let lang_tag = persisted_signal(store, "ui.locale", String::from("ru-RU"));
        let transition_key = persisted_signal(store, "ui.transition", String::from("slide_fade"));
        let tasks = persisted_signal(store, "workspace.tasks", 2_i32);
        let autosave = persisted_signal(store, "prefs.autosave", true);
        let vulkan_on = persisted_signal(store, "prefs.vulkan", true);
        let target_pct = persisted_signal(store, "prefs.target_pct", 75.0_f32);

        let theme = ctx.theme();
        create_effect(move || {
            let next = if theme_dark.get() {
                ThemeTokens::dark_with_hue(255.0, false)
            } else {
                ThemeTokens::light_with_hue(255.0, false)
            };
            theme.set(next);
        });

        let i18n = ctx.i18n().expect("i18n enabled").clone();
        create_effect(move || {
            i18n.set_locale(lang_tag.get().as_str());
        });

        let transition_sig = create_signal(
            TransitionKind::from_key(&transition_key.get_untracked()).unwrap_or_default(),
        );
        create_effect(move || {
            transition_sig.set(TransitionKind::from_key(&transition_key.get()).unwrap_or_default());
        });

        let target_ratio = create_signal((target_pct.get_untracked() / 100.0).clamp(0.0, 1.0));
        create_effect(move || target_ratio.set((target_pct.get() / 100.0).clamp(0.0, 1.0)));

        Self {
            theme_dark,
            lang_tag,
            transition_key,
            transition_sig,
            tasks,
            autosave,
            vulkan_on,
            target_pct,
            target_ratio,
            picker_open: create_signal(false),
            attached_count: create_signal(0_usize),
            attached_summary: create_signal(String::from("No files attached")),
            schema_ver,
        }
    }
}

#[component]
fn StatTile(
    label_key: &'static str,
    hint_key: &'static str,
    accent_dot: Color,
    value_fn: impl Fn() -> String + 'static,
) -> View {
    let theme = use_context::<Theme>();
    include_ui!("ui/stat_tile.iney")
}

fn active_task_id(loc: &RouteLocation) -> String {
    RoutePattern::compile("/task/:id")
        .matches(&loc.path)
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

fn next_transition(cur: TransitionKind) -> TransitionKind {
    let all = TransitionKind::ALL;
    let idx = all.iter().position(|&k| k == cur).unwrap_or(0);
    all[(idx + 1) % all.len()]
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

fn build_transition_picker(
    theme: Theme,
    transition_key: Signal<String>,
    transition_sig: Signal<TransitionKind>,
) -> View {
    let mut pills = row().w_full().gap(6.0).flex_wrap().align_center();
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

fn build_nav_bar(ctx: &AppContext, state: &DemoState) -> View {
    let theme = ctx.theme();
    let router = ctx.router().expect("router").clone();
    let loc_sig = router.location_signal();
    let r_back_op = router.clone();
    let r_fwd_op = router;
    let theme_dark = state.theme_dark;
    let lang_tag = state.lang_tag;
    let transition_key = state.transition_key;
    let transition_sig = state.transition_sig;

    let nav_tab = |label: &'static str,
                   aria: &'static str,
                   match_prefix: &'static str,
                   target: &'static str| {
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
                @nav = target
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

    let tab_ws = nav_tab("Workspace", "Nav Workspace", "/", "/");
    let tab_task = nav_tab("Task #42", "Nav Task", "/task", "/task/42?tab=details");
    let tab_set = nav_tab("Storage", "Nav Storage", "/settings", "/settings");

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
                icon_button("←", "History back", opacity = @if r_back_op.can_back() { 1.0_f32 } else { 0.38_f32 }, @nav = back)
                icon_button("→", "History forward", opacity = @if r_fwd_op.can_forward() { 1.0_f32 } else { 0.38_f32 }, @nav = forward)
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

fn configure_app(app: App) -> App {
    app.title("iney-dsl — Mini Workspace Example")
        .size(880.0, 680.0)
        .min_size(380.0, 480.0)
        .theme(ThemeMode::Dark)
        .accent_hue(255.0)
        .catalog(include_locales!("locales/", default = "en-US"))
        .disk_cache(4 * 1024 * 1024)
        .provide_with(DemoState::from_context)
        .routes(|r| {
            r.transition_signal_with(|_| use_context::<DemoState>().transition_sig)
                .persist_history("nav")
                .screen_ctx("workspace", "/", |ctx| {
                    let theme = ctx.theme();
                    let telemetry = ctx.telemetry();
                    let state = use_context::<DemoState>();
                    let tasks = state.tasks;
                    let autosave = state.autosave;
                    let vulkan_on = state.vulkan_on;
                    let target_pct = state.target_pct;
                    let target_ratio = state.target_ratio;
                    let picker_open = state.picker_open;
                    let attached_count = state.attached_count;
                    let attached_summary = state.attached_summary;
                    let spark_icon = spark_icon_frame();
                    let tags = ["Rust", "Wayland", "Vulkan", "Zero-Cost"];
                    let reset_all = move || {
                        tasks.set(0);
                        attached_count.set(0);
                        attached_summary.set(String::from("No files attached"));
                    };
                    include_ui!("ui/workspace.iney")
                })
                .screen_ctx("task_detail", "/task/:id", |ctx| {
                    let theme = ctx.theme();
                    let loc_sig = ctx.router().expect("router").location_signal();
                    include_ui!("ui/task_detail.iney")
                })
                .screen_ctx("settings", "/settings", |ctx| {
                    let theme = ctx.theme();
                    let i18n = ctx.i18n().expect("i18n").clone();
                    let state = use_context::<DemoState>();
                    let cache = ctx.disk_cache().expect("disk_cache").clone();
                    let store = ctx.storage().expect("storage").clone();
                    let schema_ver = state.schema_ver;
                    let cache_entries = create_signal(cache.entry_count());
                    let cache_bytes = create_signal(cache.total_bytes());
                    let cache_seq = create_signal(1_u64);
                    let storage_path_label = ctx.app_dirs().map_or_else(
                        || String::from("<memory>"),
                        |d| d.config_file("settings.json").display().to_string(),
                    );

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
                    let reset_state = state.clone();
                    let reset_storage = move || {
                        let _ = store.clear();
                        reset_state.tasks.set(2);
                        reset_state.theme_dark.set(true);
                        reset_state.lang_tag.set(String::from("ru-RU"));
                        reset_state.transition_key.set(String::from("slide_fade"));
                        reset_state.autosave.set(true);
                        reset_state.vulkan_on.set(true);
                        reset_state.target_pct.set(75.0);
                    };
                    let transition_picker_view =
                        build_transition_picker(theme, state.transition_key, state.transition_sig);
                    include_ui!("ui/settings.iney")
                })
                .fallback("workspace")
        })
}

fn build_shell(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let telemetry = ctx.telemetry();
    let state = use_context::<DemoState>();
    let loc_sig = ctx.router().expect("router").location_signal();

    let titlebar_view = titlebar(
        theme,
        "iney-dsl Mini Example",
        Some(String::from("Sass .iney • Router • Storage")),
        None,
        None,
        ctx.decoration_mode(),
        ctx.window_commands(),
    );
    let nav_bar_view = build_nav_bar(ctx, &state);
    let outlet_view = ctx.take_outlet().expect("routes outlet");

    let picker_cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .title("Attach Project Files")
            .filters([
                FileFilter::extensions("Rust & DSL", ["rs", "toml", "iney"]),
                FileFilter::all(),
            ]),
    );
    let attached_count = state.attached_count;
    let attached_summary = state.attached_summary;
    let picker_view = file_dialog(theme, picker_cfg, state.picker_open, move |result| {
        if let FileDialogResult::Selected(paths) = result {
            let count = paths.len();
            attached_count.set(count);
            attached_summary.set(format!("{count} file(s) attached"));
        }
    });

    include_ui!("ui/app.iney")
}

fn main() -> iney::Result<()> {
    let stats = configure_app(App::new("dev.iney.dsl-demo").storage_auto())
        .run_view_with_stats(build_shell)?;
    println!(
        "[iney-dsl-demo] backend={} | RSS={:.2} MB | frame={:.2} ms | draws={} | instances={}",
        stats.backend, stats.rss_mb, stats.frame_ms, stats.draw_calls, stats.instances
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsl_mini_example_routes_screens_persists_state_across_restart_and_renders_pngs() {
        let tmp = std::env::temp_dir().join(format!("iney-dsl-demo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        // ---- Session 1: Add task -> inspect Task #42 -> open Storage -> write cache blob -> switch EN & Light ----
        {
            iney::reactive::reset_runtime();
            iney::testing::reset_animations();

            let mut app = configure_app(App::new("dev.iney.dsl-demo").storage_in_dir(&tmp))
                .into_headless_view(880, 680, build_shell)
                .expect("session 1 headless");
            app.render_frame().expect("frame 0");
            assert!(app.audit_translations("en-US").expect("audit").is_clean());

            assert!(app.click_button("Add task button"));
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-workspace-dark.png"))
                .expect("save workspace dark");

            assert!(app.click_button("Open task 42"));
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-task.png"))
                .expect("save task screen");

            assert!(app.click_button("Jump to storage"));
            assert!(app.click_button("Write cache blob"));
            assert!(app.click_button("Transition depth_push"));
            assert!(app.click_button("Lang EN"));
            assert!(app.click_button("Toggle Theme"));
            app.save_png(std::env::temp_dir().join("iney-dsl-demo-storage-light.png"))
                .expect("save storage light");
        }

        // ---- Session 2 (simulated app restart!): verify KvStore + RouterSnapshot + DiskCache survived! ----
        {
            let dirs = AppDirs::in_root(&tmp);
            let reopened =
                KvStore::open_json(dirs.config_file("settings.json")).expect("reopen kv");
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
                DiskCache::open(&dirs.cache_dir, 4 * 1024 * 1024).expect("reopen cache");
            assert_eq!(cache_reopened.entry_count(), 1);
            assert!(cache_reopened.total_bytes() >= 4096);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
