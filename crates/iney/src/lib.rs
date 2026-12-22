//! `iney` — native-first, zero-cost Rust GUI framework with progressive disclosure across four
//! seamless abstraction tiers:
//!
//! 1. **Quick start (`.iney` + JSON i18n + router + `Shell::desktop()`):** build a native desktop
//!    app in ~25–40 lines with automatic OS theme sync, persisted settings, and spring transitions.
//! 2. **Flexible application architecture:** custom layouts via [`App::run_view`], typed routing,
//!    async actions/resources, scoped DI (`ctx.provide(...)`), and pluggable async executors.
//! 3. **Custom UI / Design System (without `iney-ui`):** compile with
//!    `default-features = false, features = ["dsl"]` (or pure Rust without `dsl`), define your own
//!    tokens and static `#[component]` widgets atop `iney::core` + headless behavior primitives.
//! 4. **Engine / Pro / AAA:** direct zero-wrapper access to [`core`], [`render`], [`platform`],
//!    [`text`], [`runtime`], [`net`], [`audio`], and [`video`] — freely mixed on the same screen.
//!
//! Every tier lowers to the same flat `Scene` arena + `NodePatch` + `DisplayList` with **0.0% idle
//! CPU** and **zero tax for disabled Cargo features**.

pub mod app;
pub mod prelude;
pub mod testing;

/// Standard I/O result alias used by [`app::App::run`] and headless helpers.
pub type Result<T> = std::io::Result<T>;

// ---- Core engine layers (always available, zero wrappers) ----
pub use iney_core as core;
#[cfg(feature = "devtools")]
pub use iney_core::devtools;
pub use iney_math as math;
pub use iney_platform as platform;
pub use iney_reactive as reactive;
pub use iney_render as render;
pub use iney_runtime as runtime;
pub use iney_text as text;

// ---- Feature-gated subsystems (Pay Only for What You Use) ----
#[cfg(feature = "audio")]
pub use iney_audio as audio;
#[cfg(feature = "db")]
pub use iney_db as db;
#[cfg(feature = "dsl")]
pub use iney_dsl as dsl;
#[cfg(feature = "i18n")]
pub use iney_i18n as i18n;
#[cfg(feature = "net")]
pub use iney_net as net;
#[cfg(feature = "plugins")]
pub use iney_plugins as plugins;
#[cfg(feature = "router")]
pub use iney_router as router;
#[cfg(feature = "storage")]
pub use iney_storage as storage;
#[cfg(feature = "ui")]
pub use iney_ui as ui;
#[cfg(feature = "video")]
pub use iney_video as video;

/// Static zero-cost `#[component]` attribute macro generating a monomorphized `Component` builder.
#[cfg(feature = "dsl")]
pub use iney_dsl::__component_iney as component;

/// Internal macro hygiene surface used by `iney::ui!`, `iney::include_ui!`, `iney::include_locales!`,
/// and `#[iney::component]` so downstream crates depending only on `iney` never need direct
/// dependencies on internal sub-crates.
#[doc(hidden)]
pub mod __private {
    pub use iney_core as core;
    pub use iney_math as math;
    pub use iney_platform as platform;
    pub use iney_reactive as reactive;
    pub use iney_render as render;
    pub use iney_runtime as runtime;
    pub use iney_text as text;

    #[cfg(feature = "db")]
    pub use iney_db as db;
    #[cfg(feature = "dsl")]
    pub use iney_dsl as dsl;
    #[cfg(feature = "i18n")]
    pub use iney_i18n as i18n;
    #[cfg(feature = "plugins")]
    pub use iney_plugins as plugins;
    #[cfg(feature = "router")]
    pub use iney_router as router;
    #[cfg(feature = "storage")]
    pub use iney_storage as storage;
    #[cfg(feature = "ui")]
    pub use iney_ui as ui;
}

/// Compiles inline Sass-style indented UI directly inside a `.rs` file into a zero-cost `View`.
///
/// Works identically with full `iney` features or with `default-features = false, features = ["dsl"]`
/// (core primitives and custom `#[component]` widgets emit zero `iney-ui` references).
#[cfg(feature = "dsl")]
#[macro_export]
macro_rules! ui {
    ($($tt:tt)*) => {
        $crate::__private::dsl::__ui_with_root!(($crate::__private) $($tt)*)
    };
}

/// Compiles an external Sass-style `.iney` file at compile time into a zero-cost `View`.
///
/// Paths resolve relative to the calling `.rs` file first, then `CARGO_MANIFEST_DIR`.
/// Edits automatically trigger Cargo recompilation via `include_bytes!`.
#[cfg(feature = "dsl")]
#[macro_export]
macro_rules! include_ui {
    ($path:literal) => {
        $crate::__private::dsl::__include_ui_with_root!(($crate::__private) $path)
    };
}

/// Compiles one or more reusable `component Name(params...)` definitions from an external `.iney`
/// file into zero-cost static `Component` builders reusable across Rust and `.iney` templates.
#[cfg(feature = "dsl")]
#[macro_export]
macro_rules! include_component {
    ($path:literal) => {
        $crate::__private::dsl::__include_component_with_root!(($crate::__private) $path);
    };
}

/// Parses, validates, and embeds a directory of JSON / KV locale catalogs at compile time.
///
/// Validates JSON/KV syntax, ICU templates, placeholder consistency, and key completeness at
/// `cargo check` time, tracking every file via `include_str!`.
#[cfg(all(feature = "dsl", feature = "i18n"))]
#[macro_export]
macro_rules! include_locales {
    ($($tt:tt)*) => {
        $crate::__private::dsl::__include_locales_with_root!(($crate::__private) $($tt)*)
    };
}
