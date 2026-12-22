//! Scoped runtime application context ([`AppContext`]) and multi-window spawning helpers.

#[cfg(feature = "router")]
use std::cell::RefCell;
#[cfg(feature = "router")]
use std::rc::Rc;

use iney_core::app::{PerfTelemetry, WindowHandle, WindowManager};
use iney_core::{PatchQueue, View, WindowCommandQueue};
#[cfg(feature = "db")]
use iney_db::Database;
#[cfg(feature = "i18n")]
use iney_i18n::I18n;
#[cfg(not(feature = "ui"))]
use iney_math::Color;
use iney_math::Size;
use iney_platform::{DecorationMode, SystemPreferences, WindowConfig, WindowId, WindowKind};
use iney_reactive::{Signal, provide_context};
#[cfg(feature = "router")]
use iney_router::Router;
#[cfg(feature = "storage")]
use iney_storage::{AppDirs, DiskCache, KvStore};
#[cfg(feature = "ui")]
use iney_ui::Theme;

#[cfg(feature = "ui")]
use super::ToastController;

/// Live application context handed to `.provide_with(...)`, `.on_start(...)`, `.screen_ctx(...)`,
/// `.run_view(...)`, [`AppContext::open_window`], and [`super::Shell`] slot builders.
#[derive(Clone)]
pub struct AppContext {
    pub(super) window_id: WindowId,
    pub(super) windows: WindowManager,
    pub(super) app_id: String,
    pub(super) title: String,
    pub(super) subtitle: Option<String>,
    pub(super) telemetry: Signal<PerfTelemetry>,
    pub(super) patches: PatchQueue,
    pub(super) decoration_mode: DecorationMode,
    pub(super) window_commands: WindowCommandQueue,
    pub(super) preferences: SystemPreferences,
    #[cfg(feature = "ui")]
    pub(super) theme: Theme,
    #[cfg(feature = "ui")]
    pub(super) toasts: Option<ToastController>,
    #[cfg(feature = "i18n")]
    pub(super) i18n: Option<I18n>,
    #[cfg(feature = "storage")]
    pub(super) storage: Option<KvStore>,
    #[cfg(feature = "storage")]
    pub(super) app_dirs: Option<AppDirs>,
    #[cfg(feature = "storage")]
    pub(super) disk_cache: Option<DiskCache>,
    #[cfg(feature = "db")]
    pub(super) database: Option<Database>,
    #[cfg(feature = "router")]
    pub(super) router: Option<Router>,
    #[cfg(feature = "router")]
    pub(super) outlet: Rc<RefCell<Option<View>>>,
}

impl std::fmt::Debug for AppContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppContext")
            .field("window_id", &self.window_id)
            .field("app_id", &self.app_id)
            .field("title", &self.title)
            .field("decoration_mode", &self.decoration_mode)
            .finish_non_exhaustive()
    }
}

impl AppContext {
    /// OS [`WindowId`] of the window associated with this context.
    pub const fn window_id(&self) -> WindowId {
        self.window_id
    }

    /// Multi-window manager handle for opening, retitling, or closing windows dynamically.
    pub fn windows(&self) -> WindowManager {
        self.windows.clone()
    }

    /// Global reactive UI scale factor (`0.75..=2.0`, default `1.0`) applied crisply at native
    /// vector/text resolution across all open windows.
    #[must_use]
    pub fn ui_scale(&self) -> Signal<f32> {
        self.windows.ui_scale()
    }

    /// Updates the global UI scale factor (`0.75..=2.0`) across all open windows.
    pub fn set_ui_scale(&self, scale: f32) {
        self.windows.set_ui_scale(scale);
    }

    /// Copies `text` to the OS clipboard (usable from context menus, buttons, and commands).
    pub fn copy_to_clipboard(&self, text: impl Into<String>) {
        self.windows.set_clipboard_text(text);
    }

    /// Triggers an OS clipboard paste into the currently focused editable control in this window.
    pub fn request_paste(&self) {
        self.windows.request_paste(self.window_id);
    }

    /// Opens a secondary OS window (child, utility palette, or modal dialog) sharing the app's
    /// GPU device, font/glyph atlas, `Theme`, `I18n`, `Storage`, `Router`, and all root-scoped
    /// contexts, while owning an isolated `Scene` and reactive `ScopeId`.
    pub fn open_window(
        &self,
        mut config: WindowConfig,
        build: impl FnOnce(&Self) -> View + 'static,
    ) -> WindowHandle {
        if config.app_id.is_empty() || config.app_id == "dev.iney.app" {
            config.app_id.clone_from(&self.app_id);
        }
        let child_title = config.title.clone();
        let app_id = self.app_id.clone();
        let windows = self.windows.clone();
        #[cfg(feature = "ui")]
        let theme = self.theme;
        #[cfg(feature = "ui")]
        let clear_color = theme.get_untracked().bg;
        #[cfg(not(feature = "ui"))]
        let clear_color = Color::from_hex(0x000F_121A);
        #[cfg(feature = "ui")]
        let has_toasts = self.toasts.is_some();
        #[cfg(feature = "i18n")]
        let i18n = self.i18n.clone();
        #[cfg(feature = "storage")]
        let storage = self.storage.clone();
        #[cfg(feature = "storage")]
        let app_dirs = self.app_dirs.clone();
        #[cfg(feature = "storage")]
        let disk_cache = self.disk_cache.clone();
        #[cfg(feature = "db")]
        let database = self.database.clone();
        #[cfg(feature = "router")]
        let router = self.router.clone();

        self.windows
            .open_window(config, clear_color, move |child_id, telemetry, scene| {
                // Give each secondary OS window its own isolated ToastController scoped to the
                // child window so notifications in the parent never duplicate onto child windows.
                #[cfg(feature = "ui")]
                let toasts = has_toasts.then(|| {
                    let ctrl = ToastController::new();
                    provide_context(ctrl);
                    ctrl
                });
                let child_ctx = Self {
                    window_id: child_id,
                    windows,
                    app_id,
                    title: child_title,
                    subtitle: None,
                    telemetry,
                    patches: scene.patches(),
                    decoration_mode: scene.decoration_mode(),
                    window_commands: scene.window_commands(),
                    preferences: scene.preferences(),
                    #[cfg(feature = "ui")]
                    theme,
                    #[cfg(feature = "ui")]
                    toasts,
                    #[cfg(feature = "i18n")]
                    i18n,
                    #[cfg(feature = "storage")]
                    storage,
                    #[cfg(feature = "storage")]
                    app_dirs,
                    #[cfg(feature = "storage")]
                    disk_cache,
                    #[cfg(feature = "db")]
                    database,
                    #[cfg(feature = "router")]
                    router,
                    #[cfg(feature = "router")]
                    outlet: Rc::new(RefCell::new(None)),
                };
                build(&child_ctx)
            })
    }

    /// Convenience helper opening a floating [`WindowKind::Utility`] window owned by this window.
    pub fn open_utility_window(
        &self,
        title: impl Into<String>,
        size: Size,
        build: impl FnOnce(&Self) -> View + 'static,
    ) -> WindowHandle {
        self.open_window(
            WindowConfig {
                title: title.into(),
                app_id: self.app_id.clone(),
                size,
                min_size: Some(Size::new(220.0, 140.0)),
                kind: WindowKind::Utility,
                parent: Some(self.window_id),
                ..WindowConfig::default()
            },
            build,
        )
    }

    /// Convenience helper opening a [`WindowKind::Modal`] dialog window owned by this window.
    pub fn open_modal_window(
        &self,
        title: impl Into<String>,
        size: Size,
        build: impl FnOnce(&Self) -> View + 'static,
    ) -> WindowHandle {
        self.open_window(
            WindowConfig {
                title: title.into(),
                app_id: self.app_id.clone(),
                size,
                min_size: Some(Size::new(260.0, 160.0)),
                kind: WindowKind::Modal,
                parent: Some(self.window_id),
                ..WindowConfig::default()
            },
            build,
        )
    }

    /// Closes the window identified by `id` (disposing its isolated reactive scope).
    pub fn close_window(&self, id: WindowId) {
        self.windows.close_window(id);
    }

    /// Closes the window represented by this [`AppContext`].
    pub fn close_self(&self) {
        self.windows.close_window(self.window_id);
    }

    /// Updates the native OS title of the window represented by this [`AppContext`].
    pub fn set_window_title(&self, title: impl Into<String>) {
        self.windows.set_title(self.window_id, title);
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn subtitle(&self) -> Option<&str> {
        self.subtitle.as_deref()
    }

    pub const fn telemetry(&self) -> Signal<PerfTelemetry> {
        self.telemetry
    }

    /// Direct access to the scene's `PatchQueue` for imperative node patches (Tier 4 escape hatch).
    pub fn patches(&self) -> PatchQueue {
        self.patches.clone()
    }

    pub const fn decoration_mode(&self) -> DecorationMode {
        self.decoration_mode
    }

    pub fn window_commands(&self) -> WindowCommandQueue {
        self.window_commands.clone()
    }

    pub const fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    /// Registers a typed service or state handle in the root reactive scope so any descendant
    /// screen or component can read it via `use_context::<T>()`.
    pub fn provide<T: 'static>(&self, value: T) {
        provide_context(value);
    }

    /// Active reactive [`Theme`] handle (automatically synced with OS when `ThemeMode::System`).
    #[cfg(feature = "ui")]
    pub const fn theme(&self) -> Theme {
        self.theme
    }

    /// Active [`ToastController`] when [`super::Shell::desktop`] is configured.
    #[cfg(feature = "ui")]
    pub const fn toasts(&self) -> Option<ToastController> {
        self.toasts
    }

    /// Configured reactive [`I18n`] controller, if `.i18n(...)` or `.catalog(...)` was enabled.
    #[cfg(feature = "i18n")]
    pub fn i18n(&self) -> Option<&I18n> {
        self.i18n.as_ref()
    }

    /// Configured persistent [`KvStore`], if storage was enabled.
    #[cfg(feature = "storage")]
    pub fn storage(&self) -> Option<&KvStore> {
        self.storage.as_ref()
    }

    /// Platform-standard application directories, if directory-backed storage was enabled.
    #[cfg(feature = "storage")]
    pub fn app_dirs(&self) -> Option<&AppDirs> {
        self.app_dirs.as_ref()
    }

    /// Bounded LRU [`DiskCache`], if `.disk_cache(...)` was configured.
    #[cfg(feature = "storage")]
    pub fn disk_cache(&self) -> Option<&DiskCache> {
        self.disk_cache.as_ref()
    }

    /// Configured SQLite [`Database`] handle, if `.database_*()` was enabled.
    #[cfg(feature = "db")]
    pub fn db(&self) -> Option<&Database> {
        self.database.as_ref()
    }

    /// Configured [`Router`], if `.routes(...)` was enabled.
    #[cfg(feature = "router")]
    pub fn router(&self) -> Option<&Router> {
        self.router.as_ref()
    }

    /// Takes the animated router outlet [`View`] constructed from `.routes(...)` so custom layouts
    /// in [`super::App::run_view`] can place it beside a custom sidebar, nav bar, or split pane.
    #[cfg(feature = "router")]
    pub fn take_outlet(&self) -> Option<View> {
        self.outlet.borrow_mut().take()
    }
}
