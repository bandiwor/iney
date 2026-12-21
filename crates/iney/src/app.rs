//! Progressive application builder ([`App`]), scoped runtime context ([`AppContext`]),
//! and optional native desktop chrome ([`Shell`]).

use std::cell::RefCell;
use std::io;
#[cfg(feature = "storage")]
use std::path::PathBuf;
#[cfg(feature = "router")]
use std::rc::Rc;
use std::sync::Arc;

use iney_core::app::App as CoreApp;
pub use iney_core::app::{PerfTelemetry, WindowHandle, WindowManager};
#[cfg(feature = "ui")]
use iney_core::col;
use iney_core::{HeadlessApp, PatchQueue, Scene, View, WindowCommandQueue};
#[cfg(feature = "i18n")]
use iney_i18n::{Catalog, I18n, LocaleId, MissingKeyPolicy};
use iney_math::{Color, Size};
#[cfg(feature = "ui")]
use iney_platform::ColorScheme;
use iney_platform::{DecorationMode, SystemPreferences};
pub use iney_platform::{WindowConfig, WindowId, WindowKind};
#[cfg(any(feature = "ui", all(feature = "router", feature = "storage")))]
use iney_reactive::create_effect;
#[cfg(feature = "ui")]
use iney_reactive::create_signal;
use iney_reactive::{ScopeId, Signal, current_scope, on_cleanup, provide_context, use_context};
#[cfg(all(feature = "router", feature = "storage"))]
use iney_router::RouterSnapshot;
#[cfg(feature = "router")]
use iney_router::{DeepLinkPolicy, RoutePanel, Router, TransitionKind, router_outlet_dynamic};
use iney_runtime::Executor;
#[cfg(feature = "storage")]
use iney_storage::{AppDirs, DiskCache, KvStore};
#[cfg(feature = "ui")]
use iney_ui::{
    Theme, ThemeMode, ThemeTokens, ToastItem, ToastTone, titlebar, toast_banner, toast_layer,
};

use crate::testing::TestApp;

type SetupFn = Box<dyn FnOnce(&AppContext)>;
type ShutdownFn = Box<dyn FnOnce()>;
type ViewBuilderFn = Box<dyn FnOnce(&AppContext) -> View>;
#[cfg(feature = "ui")]
type SlotBuilderFn = ViewBuilderFn;
#[cfg(feature = "ui")]
type ShortcutFn = Box<dyn Fn(iney_platform::Key, iney_platform::Modifiers) -> bool>;
#[cfg(feature = "router")]
type ScreenBuilderFn = ViewBuilderFn;
#[cfg(feature = "router")]
type TransitionSignalFn = Box<dyn FnOnce(&AppContext) -> Signal<TransitionKind>>;

/// Translates `key` reactively using the active [`I18n`] instance from scoped context.
#[cfg(feature = "i18n")]
pub fn t(key: &str) -> String {
    use_context::<I18n>().t(key)
}

/// Reactive toast notification controller automatically provided in context by [`Shell::desktop`].
#[cfg(feature = "ui")]
#[derive(Debug, Clone, Copy)]
pub struct ToastController {
    current: Signal<Option<ToastItem>>,
    next_id: Signal<u64>,
}

#[cfg(feature = "ui")]
impl ToastController {
    pub fn new() -> Self {
        Self {
            current: create_signal(None),
            next_id: create_signal(1),
        }
    }

    /// Underlying reactive toast signal for custom toast layers.
    pub const fn signal(self) -> Signal<Option<ToastItem>> {
        self.current
    }

    /// Displays a toast notification with the given `tone` and `message`.
    pub fn push(self, tone: ToastTone, message: impl Into<String>) {
        let id = self.next_id.get_untracked();
        self.next_id.set(id.wrapping_add(1));
        self.current.set(Some(ToastItem {
            id,
            message: message.into(),
            tone,
        }));
    }

    pub fn info(self, message: impl Into<String>) {
        self.push(ToastTone::Info, message);
    }

    pub fn success(self, message: impl Into<String>) {
        self.push(ToastTone::Success, message);
    }

    pub fn warning(self, message: impl Into<String>) {
        self.push(ToastTone::Warning, message);
    }

    pub fn danger(self, message: impl Into<String>) {
        self.push(ToastTone::Danger, message);
    }

    /// Dismisses any visible toast banner immediately.
    pub fn dismiss(self) {
        self.current.set(None);
    }
}

#[cfg(feature = "ui")]
impl Default for ToastController {
    fn default() -> Self {
        Self::new()
    }
}

/// Optional application window shell wrapping the root view.
///
/// Use [`Shell::none`] for complete custom chrome (0 extra nodes) or [`Shell::desktop`] (requires
/// the `ui` feature) for an out-of-the-box themed background, adaptive CSD/SSD titlebar, and
/// floating toast layer.
pub struct Shell {
    kind: ShellKind,
}

enum ShellKind {
    None,
    #[cfg(feature = "ui")]
    Desktop(DesktopShellConfig),
}

#[cfg(feature = "ui")]
struct DesktopShellConfig {
    show_titlebar: bool,
    subtitle: Option<String>,
    titlebar_center: Option<SlotBuilderFn>,
    titlebar_right: Option<SlotBuilderFn>,
    header: Option<SlotBuilderFn>,
    footer: Option<SlotBuilderFn>,
    shortcuts: Option<ShortcutFn>,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ShellKind::None => f.write_str("Shell::None"),
            #[cfg(feature = "ui")]
            ShellKind::Desktop(cfg) => f
                .debug_struct("Shell::Desktop")
                .field("show_titlebar", &cfg.show_titlebar)
                .field("subtitle", &cfg.subtitle)
                .finish_non_exhaustive(),
        }
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::none()
    }
}

impl Shell {
    /// Raw root view with zero shell wrapper nodes (0 B overhead).
    pub const fn none() -> Self {
        Self {
            kind: ShellKind::None,
        }
    }

    /// Standard native desktop shell: themed background, adaptive CSD/SSD `titlebar`,
    /// content region, and floating `toast_layer` with [`ToastController`] in context.
    #[cfg(feature = "ui")]
    pub const fn desktop() -> Self {
        Self {
            kind: ShellKind::Desktop(DesktopShellConfig {
                show_titlebar: true,
                subtitle: None,
                titlebar_center: None,
                titlebar_right: None,
                header: None,
                footer: None,
                shortcuts: None,
            }),
        }
    }

    /// Sets an optional subtitle shown in the desktop titlebar.
    #[cfg(feature = "ui")]
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.subtitle = Some(subtitle.into());
        }
        self
    }

    /// Inserts a custom view inside the center slot of the desktop CSD titlebar (e.g. a Quick Open
    /// command palette trigger pill or workspace search bar).
    #[cfg(feature = "ui")]
    pub fn with_titlebar_center(
        mut self,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.titlebar_center = Some(Box::new(build));
        }
        self
    }

    /// Inserts custom controls on the right side of the desktop CSD titlebar (before window controls).
    #[cfg(feature = "ui")]
    pub fn with_titlebar_right(
        mut self,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.titlebar_right = Some(Box::new(build));
        }
        self
    }

    /// Registers a window-wide keyboard shortcut handler (`Ctrl+P`, `Ctrl+S`, `Ctrl+F`, etc.)
    /// active even when no widget currently holds focus or when an unhandled combo bubbles out
    /// of a text field.
    #[cfg(feature = "ui")]
    pub fn with_shortcuts(
        mut self,
        f: impl Fn(iney_platform::Key, iney_platform::Modifiers) -> bool + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.shortcuts = Some(Box::new(f));
        }
        self
    }

    /// Hides the built-in CSD titlebar while keeping themed background and toast layer.
    #[cfg(feature = "ui")]
    pub fn without_titlebar(mut self) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.show_titlebar = false;
        }
        self
    }

    /// Inserts a persistent header/navigation bar below the titlebar and above the main view.
    #[cfg(feature = "ui")]
    pub fn with_header(mut self, build: impl FnOnce(&AppContext) -> View + 'static) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.header = Some(Box::new(build));
        }
        self
    }

    /// Inserts a persistent footer/status bar below the main view.
    #[cfg(feature = "ui")]
    pub fn with_footer(mut self, build: impl FnOnce(&AppContext) -> View + 'static) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.footer = Some(Box::new(build));
        }
        self
    }

    /// Wraps `content` in this shell's window chrome (can also be reused inside child windows).
    #[allow(unused_variables)]
    pub fn wrap(self, ctx: &AppContext, content: View) -> View {
        match self.kind {
            ShellKind::None => content,
            #[cfg(feature = "ui")]
            ShellKind::Desktop(cfg) => {
                let theme = ctx.theme();
                let toasts = ctx.toasts().unwrap_or_default();
                let mut root = col().w_full().h_full().bind_bg(move || theme.get().bg);

                if cfg.show_titlebar {
                    let sub = cfg
                        .subtitle
                        .or_else(|| ctx.subtitle().map(ToOwned::to_owned));
                    let center = cfg.titlebar_center.map(|f| f(ctx));
                    let right = cfg.titlebar_right.map(|f| f(ctx));
                    root = root.child(titlebar(
                        theme,
                        ctx.title(),
                        sub,
                        center,
                        right,
                        ctx.decoration_mode(),
                        ctx.window_commands(),
                    ));
                }
                if let Some(header_fn) = cfg.header {
                    root = root.child(header_fn(ctx));
                }
                root = root.child(
                    col()
                        .w_full()
                        .flex_grow(1.0)
                        .min_h(0.0)
                        .clip()
                        .child(content),
                );
                if let Some(footer_fn) = cfg.footer {
                    root = root.child(footer_fn(ctx));
                }
                let mut shell_view = toast_layer(root, toast_banner(theme, toasts.signal()));
                if let Some(sc) = cfg.shortcuts {
                    shell_view = shell_view.on_shortcut(sc);
                }
                shell_view
            }
        }
    }
}

/// Declarative localization builder passed to [`App::i18n`].
#[cfg(feature = "i18n")]
pub struct I18nBuilder {
    catalog: Catalog,
    initial_locale: Option<LocaleId>,
    use_system_locale: bool,
    error: Option<String>,
}

#[cfg(feature = "i18n")]
impl std::fmt::Debug for I18nBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("I18nBuilder")
            .field("catalog", &self.catalog)
            .field("initial_locale", &self.initial_locale)
            .field("use_system_locale", &self.use_system_locale)
            .field("has_error", &self.error.is_some())
            .finish()
    }
}

#[cfg(feature = "i18n")]
impl Default for I18nBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "i18n")]
impl I18nBuilder {
    pub fn new() -> Self {
        Self {
            catalog: Catalog::new("en-US"),
            initial_locale: None,
            use_system_locale: false,
            error: None,
        }
    }

    /// Replaces the underlying [`Catalog`] (e.g. from compile-time `include_locales!("locales/")`).
    pub fn catalog(mut self, catalog: Catalog) -> Self {
        self.catalog = catalog;
        self
    }

    /// Sets the fallback default locale (e.g. `"en-US"`).
    pub fn default_locale(mut self, locale: impl Into<LocaleId>) -> Self {
        self.catalog.set_default_locale(locale);
        self
    }

    /// Selects an explicit initial active locale on startup.
    pub fn initial_locale(mut self, locale: impl Into<LocaleId>) -> Self {
        self.initial_locale = Some(locale.into());
        self.use_system_locale = false;
        self
    }

    /// Automatically negotiates the initial locale from OS system preferences.
    pub const fn from_system_locale(mut self) -> Self {
        self.use_system_locale = true;
        self
    }

    /// Adds a JSON translation bundle for `locale` (flat or nested JSON objects).
    pub fn json(mut self, locale: impl Into<LocaleId>, json: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_json_str(locale, None, json)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Adds a namespaced JSON translation bundle for `locale`.
    pub fn json_ns(mut self, locale: impl Into<LocaleId>, namespace: &str, json: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_json_str(locale, Some(namespace), json)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Adds a Fluent-style / `.ini` key-value translation bundle for `locale`.
    pub fn kv(mut self, locale: impl Into<LocaleId>, kv: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_kv_str(locale, None, kv)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Loads translation files from a directory on disk at runtime (useful for plugins/hot-reload).
    pub fn load_dir(mut self, dir: impl AsRef<std::path::Path>) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.load_dir(dir)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Configures missing-key fallback display behavior.
    pub fn missing_policy(mut self, policy: MissingKeyPolicy) -> Self {
        self.catalog.set_missing_policy(policy);
        self
    }

    /// Enables QA pseudo-localization across all translated strings.
    pub const fn pseudo_locale(mut self, enabled: bool) -> Self {
        self.catalog.set_pseudo_locale(enabled);
        self
    }

    fn build(self) -> io::Result<I18n> {
        if let Some(err) = self.error {
            return Err(io::Error::new(io::ErrorKind::InvalidData, err));
        }
        let i18n = if self.use_system_locale {
            I18n::from_system(self.catalog)
        } else if let Some(init) = self.initial_locale {
            I18n::with_locale(self.catalog, init)
        } else {
            I18n::new(self.catalog)
        };
        Ok(i18n)
    }
}

/// Declarative screen router builder passed to [`App::routes`].
#[cfg(feature = "router")]
pub struct RoutesBuilder {
    initial_path: String,
    transition: TransitionKind,
    transition_signal: Option<Signal<TransitionKind>>,
    transition_signal_factory: Option<TransitionSignalFn>,
    persist_history_key: Option<String>,
    deep_link_policy: Option<DeepLinkPolicy>,
    fallback: Option<String>,
    screens: Vec<RouteScreenSpec>,
}

#[cfg(feature = "router")]
struct RouteScreenSpec {
    name: &'static str,
    pattern: String,
    builder: ScreenBuilderFn,
}

#[cfg(feature = "router")]
impl std::fmt::Debug for RoutesBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutesBuilder")
            .field("initial_path", &self.initial_path)
            .field("transition", &self.transition)
            .field("screen_count", &self.screens.len())
            .field("fallback", &self.fallback)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "router")]
impl Default for RoutesBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "router")]
impl RoutesBuilder {
    pub fn new() -> Self {
        Self {
            initial_path: String::from("/"),
            transition: TransitionKind::SlideFade,
            transition_signal: None,
            transition_signal_factory: None,
            persist_history_key: None,
            deep_link_policy: None,
            fallback: None,
            screens: Vec::new(),
        }
    }

    /// Sets the initial route path (default `"/"`).
    pub fn initial(mut self, path: impl Into<String>) -> Self {
        self.initial_path = path.into();
        self
    }

    /// Selects the animated transition style between screens (default `SlideFade`).
    pub const fn transition(mut self, kind: TransitionKind) -> Self {
        self.transition = kind;
        self
    }

    /// Drives the active screen transition dynamically from a reactive signal.
    pub const fn transition_signal(mut self, sig: Signal<TransitionKind>) -> Self {
        self.transition_signal = Some(sig);
        self
    }

    /// Resolves a dynamic transition signal from [`AppContext`] / scoped DI at mount time.
    pub fn transition_signal_with(
        mut self,
        factory: impl FnOnce(&AppContext) -> Signal<TransitionKind> + 'static,
    ) -> Self {
        self.transition_signal_factory = Some(Box::new(factory));
        self
    }

    /// Restricts external deep-link URI schemes and hosts handled by `Router::open_url`.
    pub fn deep_link_policy(mut self, policy: DeepLinkPolicy) -> Self {
        self.deep_link_policy = Some(policy);
        self
    }

    /// Persists and restores router navigation history under `key` when storage is enabled.
    pub fn persist_history(mut self, key: impl Into<String>) -> Self {
        self.persist_history_key = Some(key.into());
        self
    }

    /// Registers a named route pattern and screen builder closure.
    pub fn screen(
        mut self,
        name: &'static str,
        pattern: impl Into<String>,
        build: impl FnOnce() -> View + 'static,
    ) -> Self {
        self.screens.push(RouteScreenSpec {
            name,
            pattern: pattern.into(),
            builder: Box::new(move |_| build()),
        });
        self
    }

    /// Registers a named route pattern with direct access to [`AppContext`].
    pub fn screen_ctx(
        mut self,
        name: &'static str,
        pattern: impl Into<String>,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        self.screens.push(RouteScreenSpec {
            name,
            pattern: pattern.into(),
            builder: Box::new(build),
        });
        self
    }

    /// Sets the fallback route name matched when an unknown path is navigated to.
    pub fn fallback(mut self, name: impl Into<String>) -> Self {
        self.fallback = Some(name.into());
        self
    }
}

/// Live application context handed to `.provide_with(...)`, `.on_start(...)`, `.screen_ctx(...)`,
/// `.run_view(...)`, [`AppContext::open_window`], and [`Shell`] slot builders.
#[derive(Clone)]
pub struct AppContext {
    window_id: WindowId,
    windows: WindowManager,
    app_id: String,
    title: String,
    subtitle: Option<String>,
    telemetry: Signal<PerfTelemetry>,
    patches: PatchQueue,
    decoration_mode: DecorationMode,
    window_commands: WindowCommandQueue,
    preferences: SystemPreferences,
    #[cfg(feature = "ui")]
    theme: Theme,
    #[cfg(feature = "ui")]
    toasts: Option<ToastController>,
    #[cfg(feature = "i18n")]
    i18n: Option<I18n>,
    #[cfg(feature = "storage")]
    storage: Option<KvStore>,
    #[cfg(feature = "storage")]
    app_dirs: Option<AppDirs>,
    #[cfg(feature = "storage")]
    disk_cache: Option<DiskCache>,
    #[cfg(feature = "router")]
    router: Option<Router>,
    #[cfg(feature = "router")]
    outlet: Rc<RefCell<Option<View>>>,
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
        let toasts = self.toasts;
        #[cfg(feature = "i18n")]
        let i18n = self.i18n.clone();
        #[cfg(feature = "storage")]
        let storage = self.storage.clone();
        #[cfg(feature = "storage")]
        let app_dirs = self.app_dirs.clone();
        #[cfg(feature = "storage")]
        let disk_cache = self.disk_cache.clone();
        #[cfg(feature = "router")]
        let router = self.router.clone();

        self.windows
            .open_window(config, clear_color, move |child_id, telemetry, scene| {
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

    /// Active [`ToastController`] when [`Shell::desktop`] is configured.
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

    /// Configured [`Router`], if `.routes(...)` was enabled.
    #[cfg(feature = "router")]
    pub fn router(&self) -> Option<&Router> {
        self.router.as_ref()
    }

    /// Takes the animated router outlet [`View`] constructed from `.routes(...)` so custom layouts
    /// in [`App::run_view`] can place it beside a custom sidebar, nav bar, or split pane.
    #[cfg(feature = "router")]
    pub fn take_outlet(&self) -> Option<View> {
        self.outlet.borrow_mut().take()
    }
}

#[cfg(feature = "storage")]
enum StorageMode {
    None,
    Auto,
    InDir(PathBuf),
    InMemory,
    Custom(KvStore),
}

/// Unified multi-tier application builder for `iney`.
///
/// Works seamlessly across all four abstraction tiers:
/// - **Quick start:** `.theme(...).i18n(...).storage_auto().routes(...).shell(Shell::desktop()).run()`
/// - **Flexible architecture:** `.provide(...).on_start(...).run_view(|ctx| ...)`
/// - **Custom UI without `iney-ui`:** `default-features = false, features = ["dsl"]` + `.run_view(...)`
/// - **Deterministic testing:** `app.into_headless(w, h)` runs the exact same setup in [`TestApp`].
pub struct App {
    config: WindowConfig,
    subtitle: Option<String>,
    clear_color: Option<Color>,
    executor: Option<Arc<dyn Executor>>,
    shell: Shell,
    setup_hooks: Vec<SetupFn>,
    start_hooks: Vec<SetupFn>,
    shutdown_hooks: Vec<ShutdownFn>,
    #[cfg(feature = "ui")]
    theme_mode: ThemeMode,
    #[cfg(feature = "ui")]
    accent_hue: f32,
    #[cfg(feature = "ui")]
    fixed_tokens: Option<ThemeTokens>,
    #[cfg(feature = "i18n")]
    i18n: Option<I18nBuilder>,
    #[cfg(feature = "storage")]
    storage: StorageMode,
    #[cfg(feature = "storage")]
    disk_cache_bytes: Option<u64>,
    #[cfg(feature = "router")]
    routes: Option<RoutesBuilder>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("config", &self.config)
            .field("shell", &self.shell)
            .finish_non_exhaustive()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new("dev.iney.app")
    }
}

impl App {
    /// Creates a new application builder identified by reverse-DNS `app_id` (e.g. `"dev.example.notes"`).
    pub fn new(app_id: impl Into<String>) -> Self {
        let config = WindowConfig {
            app_id: app_id.into(),
            ..WindowConfig::default()
        };
        Self {
            config,
            subtitle: None,
            clear_color: None,
            executor: None,
            shell: Shell::none(),
            setup_hooks: Vec::new(),
            start_hooks: Vec::new(),
            shutdown_hooks: Vec::new(),
            #[cfg(feature = "ui")]
            theme_mode: ThemeMode::System,
            #[cfg(feature = "ui")]
            accent_hue: 255.0,
            #[cfg(feature = "ui")]
            fixed_tokens: None,
            #[cfg(feature = "i18n")]
            i18n: None,
            #[cfg(feature = "storage")]
            storage: StorageMode::None,
            #[cfg(feature = "storage")]
            disk_cache_bytes: None,
            #[cfg(feature = "router")]
            routes: None,
        }
    }

    // ---- Window configuration ----

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.config.title = title.into();
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.config.size = Size::new(width, height);
        self
    }

    pub fn min_size(mut self, width: f32, height: f32) -> Self {
        self.config.min_size = Some(Size::new(width, height));
        self
    }

    pub fn clear_color(mut self, color: Color) -> Self {
        self.clear_color = Some(color);
        self
    }

    pub fn max_fps(mut self, fps: Option<u32>) -> Self {
        self.config.max_fps = fps;
        self
    }

    pub fn transparent(mut self, transparent: bool) -> Self {
        self.config.transparent = transparent;
        self
    }

    pub fn prefer_client_decorations(mut self, prefer: bool) -> Self {
        self.config.prefer_client_decorations = prefer;
        self
    }

    pub fn window_config(mut self, config: WindowConfig) -> Self {
        self.config = config;
        self
    }

    /// Configures a custom background async [`Executor`] (e.g. Tokio or Smol adapter).
    pub fn executor<E: Executor + 'static>(mut self, executor: E) -> Self {
        self.executor = Some(Arc::new(executor));
        self
    }

    /// Installs an already-`Arc`-wrapped background async [`Executor`].
    pub fn executor_arc(mut self, executor: Arc<dyn Executor>) -> Self {
        self.executor = Some(executor);
        self
    }

    /// Selects the window chrome [`Shell`] (e.g. [`Shell::desktop`] or [`Shell::none`]).
    pub fn shell(mut self, shell: Shell) -> Self {
        self.shell = shell;
        self
    }

    // ---- Dependency Injection & Lifecycle Hooks ----

    /// Provides a typed value `T` in the root reactive context before screens mount.
    pub fn provide<T: 'static>(mut self, value: T) -> Self {
        self.setup_hooks.push(Box::new(move |_| {
            provide_context(value);
        }));
        self
    }

    /// Lazily constructs and provides a typed service `T` using [`AppContext`] (with access to
    /// storage, i18n, router, and theme) before screens mount.
    pub fn provide_with<T: 'static>(
        mut self,
        factory: impl FnOnce(&AppContext) -> T + 'static,
    ) -> Self {
        self.setup_hooks.push(Box::new(move |ctx| {
            let value = factory(ctx);
            provide_context(value);
        }));
        self
    }

    /// Registers a startup hook invoked inside the app reactive scope before the UI renders.
    pub fn on_start(mut self, hook: impl FnOnce(&AppContext) + 'static) -> Self {
        self.start_hooks.push(Box::new(hook));
        self
    }

    /// Registers a shutdown hook invoked automatically when the window closes or `TestApp` drops.
    pub fn on_shutdown(mut self, hook: impl FnOnce() + 'static) -> Self {
        self.shutdown_hooks.push(Box::new(hook));
        self
    }

    // ---- Optional Subsystems (Pay Only for What You Use) ----

    /// Configures OKLCH theme mode (`System`, `Dark`, or `Light`).
    ///
    /// `ThemeMode::System` automatically synchronizes OS color scheme, high-contrast, and
    /// reduced-motion changes live with 0% idle CPU.
    #[cfg(feature = "ui")]
    pub const fn theme(mut self, mode: ThemeMode) -> Self {
        self.theme_mode = mode;
        self.fixed_tokens = None;
        self
    }

    /// Sets the OKLCH accent hue (`0.0..360.0` degrees) used for generated dark/light themes.
    #[cfg(feature = "ui")]
    pub const fn accent_hue(mut self, hue: f32) -> Self {
        self.accent_hue = hue;
        self
    }

    /// Installs custom fixed [`ThemeTokens`] instead of automatic mode derivation.
    #[cfg(feature = "ui")]
    pub const fn theme_tokens(mut self, tokens: ThemeTokens) -> Self {
        self.fixed_tokens = Some(tokens);
        self
    }

    /// Configures internationalization bundles, default/system locale, and policies.
    #[cfg(feature = "i18n")]
    pub fn i18n(mut self, configure: impl FnOnce(I18nBuilder) -> I18nBuilder) -> Self {
        let base = self.i18n.take().unwrap_or_default();
        self.i18n = Some(configure(base));
        self
    }

    /// Direct shorthand for providing a pre-built or compile-time [`Catalog`]
    /// (e.g. `.catalog(include_locales!("locales/"))`).
    #[cfg(feature = "i18n")]
    pub fn catalog(self, catalog: Catalog) -> Self {
        self.i18n(move |b| b.catalog(catalog))
    }

    /// Enables automatic platform-standard XDG `AppDirs`, JSON `KvStore`, and auto-flush on exit.
    #[cfg(feature = "storage")]
    pub fn storage_auto(mut self) -> Self {
        self.storage = StorageMode::Auto;
        self
    }

    /// Enables file-backed `AppDirs` + JSON `KvStore` rooted under `root` (ideal for tests and
    /// portable apps) with automatic flush on exit.
    #[cfg(feature = "storage")]
    pub fn storage_in_dir(mut self, root: impl Into<PathBuf>) -> Self {
        self.storage = StorageMode::InDir(root.into());
        self
    }

    /// Enables an in-memory `KvStore` with zero disk I/O.
    #[cfg(feature = "storage")]
    pub fn storage_in_memory(mut self) -> Self {
        self.storage = StorageMode::InMemory;
        self
    }

    /// Installs a user-configured [`KvStore`] (e.g. binary `INYS` format or custom migrations)
    /// and registers automatic flush on shutdown.
    #[cfg(feature = "storage")]
    pub fn storage(mut self, store: KvStore) -> Self {
        self.storage = StorageMode::Custom(store);
        self
    }

    /// Opens a bounded LRU [`DiskCache`] (in bytes) alongside storage and provides it in context.
    #[cfg(feature = "storage")]
    pub const fn disk_cache(mut self, max_bytes: u64) -> Self {
        self.disk_cache_bytes = Some(max_bytes);
        self
    }

    /// Configures declarative screens, transitions, deep-link policies, and optional history persistence.
    #[cfg(feature = "router")]
    pub fn routes(mut self, configure: impl FnOnce(RoutesBuilder) -> RoutesBuilder) -> Self {
        let base = self.routes.take().unwrap_or_default();
        self.routes = Some(configure(base));
        self
    }

    // ---- Execution & Deterministic Headless Testing ----

    /// Runs the configured desktop application using its `.routes(...)` screens.
    #[cfg(feature = "router")]
    pub fn run(self) -> io::Result<()> {
        self.run_with_stats().map(|_| ())
    }

    /// Runs the configured desktop application using `.routes(...)` and returns final [`PerfTelemetry`].
    #[cfg(feature = "router")]
    pub fn run_with_stats(self) -> io::Result<PerfTelemetry> {
        if self.routes.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "App::run() requires `.routes(...)` — or call `App::run_view(|ctx| ...)` for a custom root view",
            ));
        }
        self.run_inner(None)
    }

    /// Runs the desktop application with a custom root view builder receiving [`AppContext`].
    pub fn run_view(self, build: impl FnOnce(&AppContext) -> View + 'static) -> io::Result<()> {
        self.run_view_with_stats(build).map(|_| ())
    }

    /// Runs the desktop application with a custom root view builder and returns final [`PerfTelemetry`].
    pub fn run_view_with_stats(
        self,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> io::Result<PerfTelemetry> {
        self.run_inner(Some(Box::new(build)))
    }

    /// Launches this exact [`App`] configuration in deterministic headless mode (`CpuRenderer`)
    /// using its `.routes(...)` screens.
    #[cfg(feature = "router")]
    pub fn into_headless(self, width: u32, height: u32) -> io::Result<TestApp> {
        if self.routes.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "App::into_headless() requires `.routes(...)` — or call `App::into_headless_view(...)`",
            ));
        }
        self.into_headless_inner(width, height, None)
    }

    /// Launches this exact [`App`] configuration in deterministic headless mode with a custom root view.
    pub fn into_headless_view(
        self,
        width: u32,
        height: u32,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> io::Result<TestApp> {
        self.into_headless_inner(width, height, Some(Box::new(build)))
    }

    fn resolve_initial_clear_color(&self) -> Color {
        if let Some(c) = self.clear_color {
            return c;
        }
        #[cfg(feature = "ui")]
        {
            if let Some(tokens) = self.fixed_tokens {
                return tokens.bg;
            }
            match self.theme_mode {
                ThemeMode::Light => ThemeTokens::light_with_hue(self.accent_hue, false).bg,
                ThemeMode::Dark | ThemeMode::System => {
                    ThemeTokens::dark_with_hue(self.accent_hue, false).bg
                }
            }
        }
        #[cfg(not(feature = "ui"))]
        {
            Color::from_hex(0x000F_121A)
        }
    }

    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    fn prevalidate(&mut self) -> io::Result<PrevalidatedSubsystems> {
        #[cfg(feature = "i18n")]
        let i18n_builder = self.i18n.take();
        #[cfg(feature = "i18n")]
        if let Some(ref b) = i18n_builder
            && let Some(ref err) = b.error
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, err.clone()));
        }

        #[cfg(feature = "storage")]
        let (storage, app_dirs, disk_cache) = init_storage(
            &self.config.app_id,
            &mut self.storage,
            self.disk_cache_bytes,
        )?;

        Ok(PrevalidatedSubsystems {
            #[cfg(feature = "i18n")]
            i18n_builder,
            #[cfg(feature = "storage")]
            storage,
            #[cfg(feature = "storage")]
            app_dirs,
            #[cfg(feature = "storage")]
            disk_cache,
        })
    }

    fn run_inner(mut self, custom_build: Option<ViewBuilderFn>) -> io::Result<PerfTelemetry> {
        let pre = self.prevalidate()?;
        let clear_color = self.resolve_initial_clear_color();
        let mut core_app = CoreApp::new()
            .config(self.config.clone())
            .clear_color(clear_color);
        if let Some(exec) = self.executor.take() {
            core_app = core_app.executor_arc(exec);
        }
        core_app.run_with_setup(
            move |window_id, telemetry, scene| {
                self.setup_root_scope(pre, window_id, telemetry, scene)
            },
            move |(mounted, _handles), scene| mounted.build_primary_view(scene, custom_build),
        )
    }

    #[allow(unused_variables)]
    fn into_headless_inner(
        mut self,
        width: u32,
        height: u32,
        custom_build: Option<ViewBuilderFn>,
    ) -> io::Result<TestApp> {
        let pre = self.prevalidate()?;
        let clear_color = self.resolve_initial_clear_color();
        if let Some(exec) = self.executor.take() {
            iney_runtime::set_background_executor(exec);
        }

        let captured = RefCell::new(None::<CapturedHandles>);
        let headless = HeadlessApp::new_with_setup(
            width,
            height,
            1.0,
            clear_color,
            |window_id, telemetry, scene| {
                let (mounted, handles) = self.setup_root_scope(pre, window_id, telemetry, scene);
                *captured.borrow_mut() = Some(handles);
                mounted
            },
            |mounted, scene| mounted.build_primary_view(scene, custom_build),
        );
        let handles = captured.into_inner().expect("setup_root_scope ran");
        Ok(TestApp::from_parts(
            headless,
            handles.root_scope,
            handles.windows,
            #[cfg(feature = "ui")]
            handles.theme,
            #[cfg(feature = "i18n")]
            handles.i18n,
            #[cfg(feature = "router")]
            handles.router,
            #[cfg(feature = "storage")]
            handles.storage,
        ))
    }

    #[allow(unused_variables, clippy::needless_pass_by_value)]
    fn setup_root_scope(
        self,
        pre: PrevalidatedSubsystems,
        window_id: WindowId,
        telemetry: Signal<PerfTelemetry>,
        scene: &Scene,
    ) -> (MountedAppState, CapturedHandles) {
        let prefs = scene.preferences();
        let windows = use_context::<WindowManager>();

        // 1. Theme (feature = "ui") with live OS preference synchronization for ThemeMode::System.
        #[cfg(feature = "ui")]
        let theme = {
            let initial_tokens = self
                .fixed_tokens
                .unwrap_or_else(|| tokens_for_mode(self.theme_mode, self.accent_hue, prefs));
            let theme = Theme::new(initial_tokens);
            provide_context(theme);
            if self.fixed_tokens.is_none() && self.theme_mode == ThemeMode::System {
                let prefs_sig = scene.preferences_signal();
                let hue = self.accent_hue;
                create_effect(move || {
                    let next_prefs = prefs_sig.get();
                    theme.set(tokens_for_mode(ThemeMode::System, hue, next_prefs));
                });
            }
            theme
        };

        // 2. ToastController when Shell::Desktop is active.
        #[cfg(feature = "ui")]
        let toasts = if matches!(self.shell.kind, ShellKind::Desktop(_)) {
            let ctrl = ToastController::new();
            provide_context(ctrl);
            Some(ctrl)
        } else {
            None
        };

        // 3. Storage contexts + automatic flush on root scope disposal.
        #[cfg(feature = "storage")]
        let (storage, app_dirs, disk_cache) = {
            if let Some(ref store) = pre.storage {
                provide_context(store.clone());
                let store_flush = store.clone();
                on_cleanup(move || {
                    let _ = store_flush.flush();
                });
            }
            if let Some(ref dirs) = pre.app_dirs {
                provide_context(dirs.clone());
            }
            if let Some(ref cache) = pre.disk_cache {
                provide_context(cache.clone());
            }
            (pre.storage, pre.app_dirs, pre.disk_cache)
        };

        // 4. I18n context (already prevalidated so `build()` cannot fail).
        #[cfg(feature = "i18n")]
        let i18n = pre.i18n_builder.map(|b| {
            let ctrl = b.build().expect("prevalidated i18n builder");
            provide_context(ctrl.clone());
            ctrl
        });

        // 5. Router + route definitions + optional persisted navigation history.
        #[cfg(feature = "router")]
        let (router, route_spec) = match self.routes {
            Some(spec) => {
                let router = Router::new(spec.initial_path.clone());
                if let Some(policy) = spec.deep_link_policy.clone() {
                    router.set_deep_link_policy(policy);
                }
                for s in &spec.screens {
                    router.route(s.name, &s.pattern);
                }
                if let Some(ref fb) = spec.fallback {
                    router.fallback(fb.clone());
                }

                #[cfg(feature = "storage")]
                if let (Some(key), Some(store)) = (&spec.persist_history_key, &storage) {
                    let entries_key = format!("{key}.entries");
                    let index_key = format!("{key}.index");
                    if let (Some(entries), Some(index)) = (
                        store.get::<Vec<String>>(&entries_key),
                        store.get::<usize>(&index_key),
                    ) {
                        router.restore(&RouterSnapshot { entries, index });
                    }
                    let r_persist = router.clone();
                    let s_persist = store.clone();
                    create_effect(move || {
                        let _ = r_persist.nav_seq();
                        let snap = r_persist.snapshot();
                        let _ = s_persist.set(&entries_key, &snap.entries);
                        let _ = s_persist.set(&index_key, &snap.index);
                    });
                }

                provide_context(router.clone());
                (Some(router), Some(spec))
            }
            None => (None, None),
        };

        // 6. Build AppContext and run user `.provide(...)` / `.provide_with(...)` hooks in root_scope
        //    so ALL secondary windows inherit these services automatically!
        let ctx = AppContext {
            window_id,
            windows,
            app_id: self.config.app_id,
            title: self.config.title,
            subtitle: self.subtitle,
            telemetry,
            patches: scene.patches(),
            decoration_mode: scene.decoration_mode(),
            window_commands: scene.window_commands(),
            preferences: prefs,
            #[cfg(feature = "ui")]
            theme,
            #[cfg(feature = "ui")]
            toasts,
            #[cfg(feature = "i18n")]
            i18n: i18n.clone(),
            #[cfg(feature = "storage")]
            storage: storage.clone(),
            #[cfg(feature = "storage")]
            app_dirs,
            #[cfg(feature = "storage")]
            disk_cache,
            #[cfg(feature = "router")]
            router: router.clone(),
            #[cfg(feature = "router")]
            outlet: Rc::new(RefCell::new(None)),
        };

        for setup in self.setup_hooks {
            setup(&ctx);
        }

        // 7. Register shutdown hooks inside `root_scope` so they run on app exit and `TestApp` drop.
        for hook in self.shutdown_hooks {
            on_cleanup(hook);
        }

        // 8. Run startup hooks now that all root contexts are installed.
        for start in self.start_hooks {
            start(&ctx);
        }

        let handles = CapturedHandles {
            root_scope: current_scope(),
            windows: ctx.windows(),
            #[cfg(feature = "ui")]
            theme: Some(theme),
            #[cfg(feature = "i18n")]
            i18n,
            #[cfg(feature = "router")]
            router: router.clone(),
            #[cfg(feature = "storage")]
            storage,
        };
        let mounted = MountedAppState {
            ctx,
            shell: self.shell,
            #[cfg(feature = "router")]
            router,
            #[cfg(feature = "router")]
            route_spec,
        };
        (mounted, handles)
    }
}

struct MountedAppState {
    ctx: AppContext,
    shell: Shell,
    #[cfg(feature = "router")]
    router: Option<Router>,
    #[cfg(feature = "router")]
    route_spec: Option<RoutesBuilder>,
}

impl MountedAppState {
    #[allow(unused_variables)]
    fn build_primary_view(self, scene: &Scene, custom_build: Option<ViewBuilderFn>) -> View {
        // 9. Build animated route outlet inside the primary window's child scope.
        #[cfg(feature = "router")]
        if let (Some(router_ref), Some(spec)) = (&self.router, self.route_spec) {
            let mut panels = Vec::with_capacity(spec.screens.len());
            for screen in spec.screens {
                let view = (screen.builder)(&self.ctx);
                panels.push(RoutePanel::new(screen.name, view));
            }
            let transition_kind = spec.transition;
            let transition_sig = spec
                .transition_signal
                .or_else(|| spec.transition_signal_factory.map(|f| f(&self.ctx)));
            #[cfg(feature = "ui")]
            let reduced_fn = {
                let theme = self.ctx.theme;
                move || theme.get().reduced_motion
            };
            #[cfg(not(feature = "ui"))]
            let reduced_fn = {
                let prefs_sig = scene.preferences_signal();
                move || prefs_sig.get().reduced_motion
            };
            let outlet_view = router_outlet_dynamic(
                router_ref,
                move || transition_sig.map_or(transition_kind, Signal::get),
                reduced_fn,
                panels,
            );
            *self.ctx.outlet.borrow_mut() = Some(outlet_view);
        }

        // 10. Build root content view (either custom `run_view` or the routes outlet) and apply Shell.
        let content = if let Some(build_fn) = custom_build {
            build_fn(&self.ctx)
        } else {
            #[cfg(feature = "router")]
            {
                self.ctx
                    .take_outlet()
                    .expect("App::run() pre-checked routes configuration")
            }
            #[cfg(not(feature = "router"))]
            {
                unreachable!(
                    "App::run_view always supplies custom_build when router feature is off"
                )
            }
        };

        self.shell.wrap(&self.ctx, content)
    }
}

struct PrevalidatedSubsystems {
    #[cfg(feature = "i18n")]
    i18n_builder: Option<I18nBuilder>,
    #[cfg(feature = "storage")]
    storage: Option<KvStore>,
    #[cfg(feature = "storage")]
    app_dirs: Option<AppDirs>,
    #[cfg(feature = "storage")]
    disk_cache: Option<DiskCache>,
}

struct CapturedHandles {
    root_scope: ScopeId,
    windows: WindowManager,
    #[cfg(feature = "ui")]
    theme: Option<Theme>,
    #[cfg(feature = "i18n")]
    i18n: Option<I18n>,
    #[cfg(feature = "router")]
    router: Option<Router>,
    #[cfg(feature = "storage")]
    storage: Option<KvStore>,
}

#[cfg(feature = "ui")]
fn tokens_for_mode(mode: ThemeMode, hue: f32, prefs: SystemPreferences) -> ThemeTokens {
    let dark = match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => matches!(prefs.color_scheme, ColorScheme::Dark),
    };
    let tokens = if dark {
        ThemeTokens::dark_with_hue(hue, prefs.high_contrast)
    } else {
        ThemeTokens::light_with_hue(hue, prefs.high_contrast)
    };
    tokens.with_reduced_motion(prefs.reduced_motion)
}

#[cfg(feature = "storage")]
fn init_storage(
    app_id: &str,
    mode: &mut StorageMode,
    disk_cache_bytes: Option<u64>,
) -> io::Result<(Option<KvStore>, Option<AppDirs>, Option<DiskCache>)> {
    let taken = std::mem::replace(mode, StorageMode::None);
    let (store, dirs) = match taken {
        StorageMode::None => (None, None),
        StorageMode::Auto => {
            let dirs = AppDirs::for_app(app_id);
            let _ = dirs.ensure_all();
            let cfg_path = dirs.config_file("settings.json");
            let store = KvStore::open_json(&cfg_path).unwrap_or_else(|_| KvStore::in_memory());
            (Some(store), Some(dirs))
        }
        StorageMode::InDir(root) => {
            let dirs = AppDirs::in_root(&root);
            dirs.ensure_all()?;
            let cfg_path = dirs.config_file("settings.json");
            let store = KvStore::open_json(&cfg_path).map_err(io::Error::other)?;
            (Some(store), Some(dirs))
        }
        StorageMode::InMemory => (Some(KvStore::in_memory()), None),
        StorageMode::Custom(store) => (Some(store), None),
    };

    let cache = if let Some(max_bytes) = disk_cache_bytes {
        let cache_dir = dirs.as_ref().map_or_else(
            || AppDirs::for_app(app_id).cache_dir,
            |d| d.cache_dir.clone(),
        );
        let _ = std::fs::create_dir_all(&cache_dir);
        Some(DiskCache::open(&cache_dir, max_bytes).map_err(io::Error::other)?)
    } else {
        None
    };

    Ok((store, dirs, cache))
}
