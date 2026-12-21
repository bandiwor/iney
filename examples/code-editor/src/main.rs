//! **Iney Studio** — Modular native Rust code editor & IDE built atop `iney::prelude::*`,
//! reusable `.iney` components (`include_component!`), `.iney` templates (`include_ui!`),
//! `code_editor`, `tab_bar`, `tree_view_flat`, `resizable_split_collapsible`, `DockTree`,
//! `I18n`, `KvStore`, and Multi-Window tab detaching.
//!
//! Run live: `cargo run --release -p iney-code-editor`

mod actions;
mod analyzer;
mod components;
mod starter_files;
#[cfg(test)]
mod tests;
mod views;
mod workspace;

use iney::include_locales;
use iney::prelude::*;
use iney::storage::KvStore;

use crate::views::{
    build_ide_workspace, build_status_bar, build_titlebar_center, build_titlebar_right,
};
use crate::workspace::Workspace;

pub(crate) fn build_app(include_disk_files: bool, in_memory_storage: bool) -> App {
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
            let ws = Workspace::new(include_disk_files);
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

fn main() -> iney::Result<()> {
    build_app(true, false).run_view(build_ide_workspace)?;
    Ok(())
}

fn hydrate_preferences(ws: &Workspace, store: &KvStore) {
    if let Some(w) = store.get::<f64>("sidebar_width") {
        ws.sidebar_width.set((w as f32).clamp(180.0, 460.0));
    }
    if let Some(h) = store.get::<f64>("bottom_height") {
        ws.bottom_height.set((h as f32).clamp(110.0, 380.0));
    }
    if let Some(m) = store.get::<bool>("show_minimap") {
        ws.show_minimap.set(m);
    }
}

fn persist_preferences(ws: &Workspace, store: KvStore) {
    let sw = ws.sidebar_width;
    let bh = ws.bottom_height;
    let mm = ws.show_minimap;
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
    create_effect(move || {
        let v = mm.get();
        if !first_mm.replace(false) {
            store.set_deferred("show_minimap", &v);
        }
    });
}
