//! Progressive application builder ([`App`]), scoped runtime context ([`AppContext`]),
//! and optional native desktop chrome ([`Shell`]).

mod builders;
mod context;
mod shell;

use std::cell::RefCell;
use std::io;
#[cfg(feature = "storage")]
use std::num::NonZeroU64;
#[cfg(any(feature = "storage", feature = "db"))]
use std::path::PathBuf;
#[cfg(feature = "router")]
use std::rc::Rc;
use std::sync::Arc;

use iney_core::app::App as CoreApp;
pub use iney_core::app::{
    DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, PerfTelemetry, WindowHandle, WindowManager,
};
use iney_core::{HeadlessApp, Scene, View};
#[cfg(feature = "db")]
use iney_db::{Database, DbConfig, Migration};
#[cfg(feature = "i18n")]
use iney_i18n::{Catalog, I18n};
use iney_math::{Color, OptColor, Size};
#[cfg(feature = "ui")]
use iney_platform::{ColorScheme, SystemPreferences};
pub use iney_platform::{WindowConfig, WindowId, WindowKind};
#[cfg(any(feature = "ui", all(feature = "router", feature = "storage")))]
use iney_reactive::create_effect;
use iney_reactive::{ScopeId, Signal, current_scope, on_cleanup, provide_context, use_context};
#[cfg(all(feature = "router", feature = "storage"))]
use iney_router::RouterSnapshot;
#[cfg(feature = "router")]
use iney_router::{RoutePanel, Router, router_outlet_dynamic};
use iney_runtime::Executor;
#[cfg(feature = "storage")]
use iney_storage::{AppDirs, DiskCache, KvStore};
#[cfg(feature = "ui")]
use iney_ui::{Theme, ThemeMode, ThemeTokens};

use crate::testing::TestApp;

#[cfg(feature = "i18n")]
pub use builders::I18nBuilder;
#[cfg(feature = "router")]
pub use builders::RoutesBuilder;
pub use context::AppContext;
pub use shell::Shell;
#[cfg(feature = "ui")]
pub use shell::ToastController;
#[cfg(feature = "i18n")]
pub use shell::t;

type SetupFn = Box<dyn FnOnce(&AppContext)>;
type ShutdownFn = Box<dyn FnOnce()>;
type ViewBuilderFn = Box<dyn FnOnce(&AppContext) -> View>;

#[cfg(feature = "storage")]
enum StorageMode {
    None,
    Auto,
    InDir(PathBuf),
    InMemory,
    Custom(KvStore),
}

#[cfg(feature = "db")]
enum DatabaseMode {
    None,
    Auto(String),
    Path(PathBuf, DbConfig),
    InMemory,
    Custom(Database),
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
    clear_color: OptColor,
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
    disk_cache_bytes: Option<NonZeroU64>,
    #[cfg(feature = "db")]
    database: DatabaseMode,
    #[cfg(feature = "db")]
    db_migrations: Vec<Migration>,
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
            clear_color: OptColor::NONE,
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
            #[cfg(feature = "db")]
            database: DatabaseMode::None,
            #[cfg(feature = "db")]
            db_migrations: Vec::new(),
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
        self.clear_color = OptColor::some(color);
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
        let clamped = if max_bytes == 0 { 1 } else { max_bytes };
        self.disk_cache_bytes = NonZeroU64::new(clamped);
        self
    }

    /// Opens a persistent WAL SQLite [`Database`] inside the OS data directory for this app
    /// (e.g. `app.database_auto("workspace.sqlite3")`) and registers automatic WAL checkpointing on shutdown.
    #[cfg(feature = "db")]
    pub fn database_auto(mut self, filename: impl Into<String>) -> Self {
        self.database = DatabaseMode::Auto(filename.into());
        self
    }

    /// Opens a persistent WAL SQLite [`Database`] at an explicit filesystem path.
    #[cfg(feature = "db")]
    pub fn database_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.database = DatabaseMode::Path(path.into(), DbConfig::default());
        self
    }

    /// Opens a persistent SQLite [`Database`] at `path` with custom [`DbConfig`].
    #[cfg(feature = "db")]
    pub fn database_with_config(mut self, path: impl Into<PathBuf>, config: DbConfig) -> Self {
        self.database = DatabaseMode::Path(path.into(), config);
        self
    }

    /// Opens an isolated in-memory SQLite [`Database`] (ideal for headless tests and previews).
    #[cfg(feature = "db")]
    pub fn database_in_memory(mut self) -> Self {
        self.database = DatabaseMode::InMemory;
        self
    }

    /// Installs a pre-opened [`Database`] handle into `AppContext` and root reactive context.
    #[cfg(feature = "db")]
    pub fn database(mut self, db: Database) -> Self {
        self.database = DatabaseMode::Custom(db);
        self
    }

    /// Registers forward SQL [`Migration`]s executed atomically before the UI mounts.
    #[cfg(feature = "db")]
    pub fn database_migrations(mut self, migrations: impl Into<Vec<Migration>>) -> Self {
        self.db_migrations.extend(migrations.into());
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
        if let Some(c) = self.clear_color.get() {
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

        #[cfg(feature = "db")]
        let database = init_database(&self.config.app_id, &mut self.database, &self.db_migrations)?;

        Ok(PrevalidatedSubsystems {
            #[cfg(feature = "i18n")]
            i18n_builder,
            #[cfg(feature = "storage")]
            storage,
            #[cfg(feature = "storage")]
            app_dirs,
            #[cfg(feature = "storage")]
            disk_cache,
            #[cfg(feature = "db")]
            database,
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
            #[cfg(feature = "db")]
            handles.database,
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

        #[cfg(feature = "ui")]
        let toasts = if matches!(self.shell.kind, shell::ShellKind::Desktop(_)) {
            let ctrl = ToastController::new();
            provide_context(ctrl);
            Some(ctrl)
        } else {
            None
        };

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

        #[cfg(feature = "db")]
        let database = {
            if let Some(ref db) = pre.database {
                provide_context(db.clone());
                let db_close = db.clone();
                on_cleanup(move || {
                    let _ = db_close.checkpoint_wal();
                });
            }
            pre.database
        };

        #[cfg(feature = "i18n")]
        let i18n = pre.i18n_builder.map(|b| {
            let ctrl = b.build().expect("prevalidated i18n builder");
            provide_context(ctrl.clone());
            ctrl
        });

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
            #[cfg(feature = "db")]
            database: database.clone(),
            #[cfg(feature = "router")]
            router: router.clone(),
            #[cfg(feature = "router")]
            outlet: Rc::new(RefCell::new(None)),
        };

        for setup in self.setup_hooks {
            setup(&ctx);
        }
        for hook in self.shutdown_hooks {
            on_cleanup(hook);
        }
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
            #[cfg(feature = "db")]
            database,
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
    #[cfg(feature = "db")]
    database: Option<Database>,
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
    #[cfg(feature = "db")]
    database: Option<Database>,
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
    disk_cache_bytes: Option<NonZeroU64>,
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
        Some(DiskCache::open(&cache_dir, max_bytes.get()).map_err(io::Error::other)?)
    } else {
        None
    };

    Ok((store, dirs, cache))
}

#[cfg(feature = "db")]
fn init_database(
    app_id: &str,
    mode: &mut DatabaseMode,
    migrations: &[Migration],
) -> io::Result<Option<Database>> {
    let taken = std::mem::replace(mode, DatabaseMode::None);
    let db = match taken {
        DatabaseMode::None => return Ok(None),
        DatabaseMode::Auto(filename) => {
            Database::open_app_db(app_id, &filename).map_err(io::Error::other)?
        }
        DatabaseMode::Path(path, cfg) => {
            Database::open_with_config(path, cfg).map_err(io::Error::other)?
        }
        DatabaseMode::InMemory => Database::open_in_memory().map_err(io::Error::other)?,
        DatabaseMode::Custom(db) => db,
    };
    if !migrations.is_empty() {
        db.migrate(migrations).map_err(io::Error::other)?;
    }
    Ok(Some(db))
}
