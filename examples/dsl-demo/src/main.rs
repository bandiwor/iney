//! Mini native desktop app built with `iney-dsl` (`.iney` Sass-style screens).
//!
//! Demonstrates zero-cost compile-time `.iney` compilation, nested reusable `.iney` components,
//! hex colors (`#fff`, `#2563eb`, `#16a34a24`), pixel/percent units (`5px`, `100%`), reactive `@`
//! bindings, `@click` handlers, `when` / `for`, `iney-i18n` CLDR plurals, and `file_dialog`.
//!
//! Run live:
//!   `cargo run --release -p iney-dsl-demo`

use std::sync::{Arc, OnceLock};

use iney_core::{ImageFrame, PerfTelemetry, Scene, View};
use iney_dsl::{include_ui, ui};
use iney_i18n::{Catalog, LocaleId, i18n_args};
use iney_math::{Color, Size};
use iney_platform::WindowConfig;
use iney_reactive::{Signal, create_effect, create_signal};
use iney_ui::{
    FileDialogConfig, FileDialogResult, FileFilter, FileSelectionMode, Theme, ThemeTokens,
    file_dialog, titlebar,
};

const EN_STRINGS: &str = r#"{
    "hero": {
        "title": "iney-dsl Mini Workspace",
        "subtitle": "Written in Sass-style .iney files — compiled to pure static Rust with 0 B overhead."
    },
    "stat": {
        "tasks": "Active Tasks",
        "tasks_hint": "CLDR pluralized",
        "files": "Attached Files",
        "files_hint": "Via file_dialog",
        "frame": "Frame Time",
        "frame_hint": "Live telemetry"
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
        "subtitle": "Экран описан на Sass-подобном .iney — компилируется в чистый Rust с 0 Б оверхеда."
    },
    "stat": {
        "tasks": "Активные задачи",
        "tasks_hint": "CLDR-плюрализация",
        "files": "Прикреплено файлов",
        "files_hint": "Через file_dialog",
        "frame": "Время кадра",
        "frame_hint": "Живая телеметрия"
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

fn build_app(telemetry: Signal<PerfTelemetry>, scene: &Scene) -> View {
    let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
    let loc = create_signal(LocaleId::new("ru-RU"));
    let tasks = create_signal(2_i32);
    let autosave = create_signal(true);
    let vulkan_on = create_signal(true);
    let target_pct = create_signal(75.0_f32);
    let target_ratio = create_signal(0.75_f32);
    create_effect(move || target_ratio.set((target_pct.get() / 100.0).clamp(0.0, 1.0)));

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

    let reset_all = move || {
        tasks.set(0);
        attached_count.set(0);
        attached_summary.set(String::from("No files attached"));
    };

    let titlebar_view = titlebar(
        theme,
        "iney-dsl Mini Example",
        Some(String::from("Sass .iney • Zero-Cost")),
        None,
        None,
        scene.decoration_mode(),
        scene.window_commands(),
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

fn main() -> std::io::Result<()> {
    let config = WindowConfig {
        title: String::from("iney-dsl — Mini Workspace Example"),
        app_id: String::from("dev.iney.dsl-demo"),
        size: Size::new(860.0, 660.0),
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

    #[test]
    fn dsl_mini_example_renders_dark_and_light_and_handles_clicks() {
        reset_runtime();
        reset_animations();

        let mut app = HeadlessApp::new(860, 660, 1.0, ThemeTokens::dark(false).bg, build_app);
        app.render_frame().expect("frame 0");

        // Click "Add Task" button -> tasks reaches 3 -> reveals `when tasks.get() >= 3` banner!
        let add_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Add task button")
            })
            .map(|(id, _)| id)
            .expect("Add task button");
        app.click(app.scene().node_rect(add_id).center());
        app.render_frame().expect("after add task");

        let dark_png = std::env::temp_dir().join("iney-dsl-example-dark.png");
        app.save_png(&dark_png).expect("save dark png");
        assert!(dark_png.exists());

        // Switch language to EN and toggle Light theme!
        for label in ["Lang EN", "Toggle Theme"] {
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
            app.render_frame().expect("after button click");
        }

        let light_png = std::env::temp_dir().join("iney-dsl-example-light.png");
        app.save_png(&light_png).expect("save light png");
        assert!(light_png.exists());

        // Verify i18n catalog audit is 100% clean!
        assert!(catalog().audit(&LocaleId::new("en-US")).is_clean());
    }
}
