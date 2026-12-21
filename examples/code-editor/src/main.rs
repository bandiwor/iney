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
mod analyzer;
mod components;
mod fs_io;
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
        app.storage_in_memory()
    } else {
        app.storage_auto()
    };
    app.i18n(move |i| i.catalog(locales).default_locale("en"))
        .provide_with(move |ctx| {
            let ws = Workspace::new(initial_dir, initial_files);
            if let Some(store) = ctx.storage() {
                hydrate_preferences(&ws, store);
                persist_preferences(&ws, store.clone());
            }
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

fn hydrate_preferences(ws: &Workspace, store: &KvStore) {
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
    if let Some(fsz) = store.get::<f64>("editor_font_size") {
        ws.editor_font_size
            .set((fsz as f32).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE));
    }
}

fn persist_preferences(ws: &Workspace, store: KvStore) {
    let sw = ws.sidebar_width;
    let bh = ws.bottom_height;
    let mm = ws.show_minimap;
    let ac = ws.auto_close_pairs;
    let fsz = ws.editor_font_size;

    let first_sw = std::cell::Cell::new(true);
    let store_sw = store.clone();
    create_effect(move || {
        let v = f64::from(sw.get());
        if !first_sw.replace(false) {
            store_sw.set_deferred("sidebar_width", &v);
        }
    });
    let first_bh = std::cell::Cell::new(true);
    let store_bh = store.clone();
    create_effect(move || {
        let v = f64::from(bh.get());
        if !first_bh.replace(false) {
            store_bh.set_deferred("bottom_height", &v);
        }
    });
    let first_mm = std::cell::Cell::new(true);
    let store_mm = store.clone();
    create_effect(move || {
        let v = mm.get();
        if !first_mm.replace(false) {
            store_mm.set_deferred("show_minimap", &v);
        }
    });
    let first_ac = std::cell::Cell::new(true);
    let store_ac = store.clone();
    create_effect(move || {
        let v = ac.get();
        if !first_ac.replace(false) {
            store_ac.set_deferred("auto_close_pairs", &v);
        }
    });
    let first_fsz = std::cell::Cell::new(true);
    create_effect(move || {
        let v = f64::from(fsz.get());
        if !first_fsz.replace(false) {
            store.set_deferred("editor_font_size", &v);
        }
    });
}
