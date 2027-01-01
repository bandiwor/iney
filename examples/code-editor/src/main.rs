//! **Iney Studio** — Modular native Rust code editor & IDE built atop `iney::prelude::*`,
//! reusable `.iney` components (`include_component!`), `.iney` templates (`include_ui!`),
//! `code_editor`, `file_dialog`, `tab_bar`, `tree_view_flat`, `resizable_split_collapsible`,
//! `DockTree`, `I18n`, `KvStore`, and Multi-Window tab detaching.
//!
//! Run live:
//!   `cargo run --release -p iney-code-editor`
//!   `cargo run --release -p iney-code-editor -- path/to/file.rs`
//!   `cargo run --release -p iney-code-editor -- path/to/project_dir`

mod actions;
mod components;
mod context_menus;
mod fs_io;
mod lsp_bridge;
mod plugins;
mod terminal;
#[cfg(test)]
mod tests;
mod views;
mod workspace;

use std::path::PathBuf;

use iney::include_locales;
use iney::prelude::*;
use iney::storage::KvStore;

use crate::views::{
    build_ide_workspace, build_status_bar, build_titlebar_center, build_titlebar_right,
};
use crate::workspace::{MAX_FONT_SIZE, MIN_FONT_SIZE, Workspace};

const STUDIO_DB_MIGRATIONS: &[Migration] = &[Migration::new(
    1,
    "create_recent_projects_and_pinned_tabs",
    "CREATE TABLE IF NOT EXISTS recent_projects (\
            path TEXT PRIMARY KEY, \
            opened_at INTEGER NOT NULL\
        );\
        CREATE TABLE IF NOT EXISTS pinned_tabs (\
            workspace TEXT NOT NULL, \
            tab_id TEXT NOT NULL, \
            PRIMARY KEY (workspace, tab_id)\
        );",
)];

pub(crate) fn build_app(
    initial_dir: Option<PathBuf>,
    initial_files: Vec<PathBuf>,
    in_memory_storage: bool,
) -> App {
    let locales = include_locales!("locales/");
    let app = App::new("dev.iney.code-editor")
        .title("Iney Studio")
        .subtitle("Native Rust IDE")
        .size(1340.0, 840.0)
        .min_size(840.0, 560.0)
        .theme(ThemeMode::System);
    let app = if in_memory_storage {
        app.storage_in_memory().database_in_memory()
    } else {
        app.storage_auto().database_auto("studio.sqlite3")
    };
    app.database_migrations(STUDIO_DB_MIGRATIONS)
        .i18n(move |i| i.catalog(locales).default_locale("en"))
        .provide_with(move |ctx| {
            let user_plugins_dir = if in_memory_storage {
                let seq = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos());
                Some(std::env::temp_dir().join(format!(
                    "iney_studio_test_plugins_{}_{seq}",
                    std::process::id()
                )))
            } else {
                ctx.app_dirs().map(|d| d.config_dir.join("plugins"))
            };
            let ws = Workspace::new_with_plugin_dir(initial_dir, initial_files, user_plugins_dir);
            if let Some(db) = ctx.db() {
                ws.attach_database(db.clone());
            }
            if let Some(store) = ctx.storage() {
                hydrate_preferences(&ws, ctx, store);
                persist_preferences(&ws, ctx, store);
            }
            ws.attach_runtime_plugins(ctx);
            ws
        })
        .shell(
            Shell::desktop()
                .with_titlebar_center(build_titlebar_center)
                .with_titlebar_right(build_titlebar_right)
                .with_footer(build_status_bar),
        )
}

fn parse_cli_targets() -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut dir: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    for raw in std::env::args_os().skip(1) {
        let p = PathBuf::from(raw);
        if p.is_dir() {
            dir = Some(p);
        } else if p.is_file() {
            files.push(p);
        }
    }
    (dir, files)
}

fn main() -> iney::Result<()> {
    let (initial_dir, initial_files) = parse_cli_targets();
    build_app(initial_dir, initial_files, false).run_view(build_ide_workspace)?;
    Ok(())
}

fn hydrate_preferences(ws: &Workspace, ctx: &AppContext, store: &KvStore) {
    if let Some(w) = store.get::<f64>("sidebar_width") {
        ws.sidebar_width.set((w as f32).clamp(180.0, 460.0));
    }
    if let Some(h) = store.get::<f64>("bottom_height") {
        ws.bottom_height.set((h as f32).clamp(110.0, 560.0));
    }
    if let Some(m) = store.get::<bool>("show_minimap") {
        ws.show_minimap.set(m);
    }
    if let Some(ac) = store.get::<bool>("auto_close_pairs") {
        ws.auto_close_pairs.set(ac);
    }
    if let Some(vm) = store.get::<bool>("vim_mode") {
        ws.vim_mode.set(vm);
    }
    if let Some(fos) = store.get::<bool>("format_on_save") {
        ws.format_on_save.set(fos);
    }
    if let Some(ts) = store.get::<i64>("tab_spaces") {
        ws.tab_spaces.set((ts as usize).clamp(2, 8));
    }
    if let Some(fsz) = store.get::<f64>("editor_font_size") {
        ws.editor_font_size
            .set((fsz as f32).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE));
    }
    if let Some(scale) = store.get::<f64>("ui_scale") {
        ctx.set_ui_scale((scale as f32).clamp(MIN_UI_SCALE, MAX_UI_SCALE));
    }
    for entry in ws.plugins.entries() {
        let key = format!("plugin.{}", entry.meta.id);
        if let Some(en) = store.get::<bool>(&key) {
            entry.enabled.set(en);
        }
    }
    if let Some(raw) = store.get::<String>("ext_plugins.enabled") {
        let mut map = std::collections::HashMap::new();
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.to_owned(), v == "1");
            }
        }
        ws.ext_plugins.import_enabled_states(map);
    }
}

fn persist_preferences(ws: &Workspace, ctx: &AppContext, store: &KvStore) {
    let persist_f32 = |key: &'static str, sig: Signal<f32>, store: KvStore| {
        watch(
            move || f64::from(sig.get()),
            move |v| store.set_deferred(key, &v),
        );
    };
    let persist_bool = |key: &'static str, sig: Signal<bool>, store: KvStore| {
        watch(move || sig.get(), move |v| store.set_deferred(key, &v));
    };

    persist_f32("sidebar_width", ws.sidebar_width, store.clone());
    persist_f32("bottom_height", ws.bottom_height, store.clone());
    persist_bool("show_minimap", ws.show_minimap, store.clone());
    persist_bool("auto_close_pairs", ws.auto_close_pairs, store.clone());
    persist_bool("vim_mode", ws.vim_mode, store.clone());
    persist_bool("format_on_save", ws.format_on_save, store.clone());
    persist_f32("editor_font_size", ws.editor_font_size, store.clone());
    persist_f32("ui_scale", ctx.ui_scale(), store.clone());
    {
        let ts_sig = ws.tab_spaces;
        let st = store.clone();
        watch(
            move || ts_sig.get() as i64,
            move |v| st.set_deferred("tab_spaces", &v),
        );
    }
    for entry in ws.plugins.entries() {
        let key = format!("plugin.{}", entry.meta.id);
        let en_sig = entry.enabled;
        let st = store.clone();
        watch(move || en_sig.get(), move |v| st.set_deferred(&key, &v));
    }
    {
        let ext_mgr = ws.ext_plugins.clone();
        let st = store.clone();
        watch(
            move || ext_mgr.revision.get(),
            move |_| {
                let mut pairs: Vec<String> = ext_mgr
                    .export_enabled_states()
                    .into_iter()
                    .map(|(k, v)| format!("{k}={}", i32::from(v)))
                    .collect();
                pairs.sort();
                st.set_deferred("ext_plugins.enabled", &pairs.join("\n"));
            },
        );
    }
}
