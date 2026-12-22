//! Live multi-window desktop application runner (Linux Wayland + Windows Win32, Vulkan 1.3+ with
//! automatic CPU fallback) and deterministic multi-window [`HeadlessApp`] test harness.

mod headless;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) mod runner;
mod window_manager;
#[cfg(target_os = "windows")]
mod windows;

use std::io;
use std::sync::Arc;

use iney_math::{Color, Size};
use iney_platform::{WindowConfig, WindowId};
use iney_reactive::{ScopeId, Signal, dispose_scope};
use iney_runtime::{Executor, set_background_executor};

use crate::builder::View;
use crate::scene::Scene;

pub use headless::HeadlessApp;
pub(crate) use window_manager::WindowManagerCmd;
pub use window_manager::{
    DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, WindowBuilderFn, WindowHandle, WindowManager,
    WindowOpenRequest,
};

/// High-level desktop application builder supporting pluggable background async executors.
///
/// The UI-thread `LocalExecutor` always drives local UI tasks (`spawn_local`, `on_click_async`,
/// `create_resource`), while an optional custom [`Executor`] (such as Tokio or Smol) can be
/// installed via [`App::executor`] for background `Send` tasks (`iney_runtime::spawn`).
pub struct App {
    config: WindowConfig,
    clear_color: Color,
    executor: Option<Arc<dyn Executor>>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("config", &self.config)
            .field("clear_color", &self.clear_color)
            .field("has_custom_executor", &self.executor.is_some())
            .finish()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        Self {
            config: WindowConfig::default(),
            clear_color: Color::from_hex(0x000F_121A),
            executor: None,
        }
    }

    pub fn config(mut self, config: WindowConfig) -> Self {
        self.config = config;
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.config.title = title.into();
        self
    }

    pub fn app_id(mut self, app_id: impl Into<String>) -> Self {
        self.config.app_id = app_id.into();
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
        self.clear_color = color;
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

    /// Configures a custom background async executor (e.g. Tokio or Smol adapter) used by
    /// `iney_runtime::spawn` and `iney_runtime::spawn_blocking`.
    pub fn executor<E: Executor + 'static>(mut self, executor: E) -> Self {
        self.executor = Some(Arc::new(executor));
        self
    }

    /// Installs an already-`Arc`-wrapped background async executor.
    pub fn executor_arc(mut self, executor: Arc<dyn Executor>) -> Self {
        self.executor = Some(executor);
        self
    }

    /// Launches the live desktop application window using a simple `FnOnce() -> View` UI builder.
    pub fn run(self, build: impl FnOnce() -> View) -> io::Result<PerfTelemetry> {
        self.run_with_telemetry(move |_, _| build())
    }

    /// Launches the live desktop application window with access to live [`PerfTelemetry`] and
    /// the root [`Scene`].
    pub fn run_with_telemetry(
        self,
        build: impl FnOnce(Signal<PerfTelemetry>, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        self.run_with_setup(
            move |_win_id, telemetry, _scene| telemetry,
            move |telemetry, scene| build(telemetry, scene),
        )
    }

    /// Launches the live multi-window desktop application with explicit separation between:
    /// - `setup_root`: runs inside the shared root reactive scope (contexts provided here are
    ///   automatically inherited by the primary window and all secondary windows opened via
    ///   [`WindowManager`]);
    /// - `build_primary`: runs inside the primary window's isolated child reactive scope.
    pub fn run_with_setup<S>(
        self,
        setup_root: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> S,
        build_primary: impl FnOnce(S, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        if let Some(exec) = self.executor {
            set_background_executor(exec);
        }
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            desktop::run_window_with_setup(self.config, self.clear_color, setup_root, build_primary)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (setup_root, build_primary);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "live desktop runner is supported on Linux Wayland and Windows Win32",
            ))
        }
    }
}

/// Live performance & memory metrics exposed to HUDs and benchmarks.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PerfTelemetry {
    pub rss_mb: f32,
    pub frame_ms: f32,
    pub fps: f32,
    pub draw_calls: u32,
    pub instances: u32,
    pub live_nodes: usize,
    pub dirty_nodes: u32,
    pub backend: &'static str,
}

/// Reads current process Resident Set Size (RSS) in MiB on Linux via `/proc/self/statm`.
pub fn current_rss_mb() -> f32 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/proc/self/statm")
            && let Some(rss_pages_str) = content.split_whitespace().nth(1)
            && let Ok(pages) = rss_pages_str.parse::<u64>()
        {
            // SAFETY: sysconf(_SC_PAGESIZE) has no safety preconditions.
            let page_sz = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
            return ((pages * page_sz) as f32) / (1024.0 * 1024.0);
        }
    }
    0.0
}

/// RAII guard disposing a dedicated per-app reactive [`ScopeId`] on drop (including early errors
/// or panics during startup).
pub(crate) struct AppScopeGuard(Option<ScopeId>);

impl AppScopeGuard {
    pub(crate) const fn new(scope: ScopeId) -> Self {
        Self(Some(scope))
    }

    pub(crate) fn into_scope(mut self) -> ScopeId {
        let Some(id) = self.0.take() else {
            unreachable!()
        };
        id
    }
}

impl Drop for AppScopeGuard {
    fn drop(&mut self) {
        if let Some(scope) = self.0.take() {
            dispose_scope(scope);
        }
    }
}

/// Live desktop application host supporting Linux Wayland (`io_uring`/`epoll` + Vulkan DMA-BUF /
/// SHM / CPU) and Windows Win32 (`MsgWaitForMultipleObjectsEx` + Vulkan `VK_KHR_win32_surface` /
/// GDI fallback), with shared multi-window event routing and `0.0%` idle CPU usage.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod desktop {
    use std::io;

    use iney_math::Color;
    use iney_platform::{WindowConfig, WindowId};
    use iney_reactive::Signal;

    use super::{PerfTelemetry, Scene, View, runner};

    /// Runs a live native desktop application window (Linux Wayland or Windows Win32) with `0.0%`
    /// idle CPU usage, native vsync/swapchain presentation, multi-window support via
    /// [`super::WindowManager`], and automatic CPU fallback.
    ///
    /// Environment overrides:
    /// - `INEY_BACKEND=cpu` — force the software CPU fallback (`wl_shm` on Linux, GDI on Windows).
    /// - `INEY_MAX_FPS=60` — cap active rendering to at most N FPS (on top of vsync).
    /// - `INEY_MAX_FRAMES=N` — render `N` frames and exit cleanly (for live benchmarks).
    pub fn run_window(
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(Signal<PerfTelemetry>, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        run_window_with_setup(
            config,
            clear_color,
            move |_win_id, telemetry, _scene| telemetry,
            move |telemetry, scene| build(telemetry, scene),
        )
    }

    /// Runs a live native desktop application separating shared `root_scope` setup from the
    /// primary window's isolated `Scene` and child `ScopeId`.
    pub fn run_window_with_setup<S>(
        config: WindowConfig,
        clear_color: Color,
        setup_root: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> S,
        build_primary: impl FnOnce(S, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        #[cfg(target_os = "linux")]
        {
            let host = super::linux::WaylandHost::connect(&config)?;
            runner::run_desktop_loop(host, config, clear_color, setup_root, build_primary)
        }
        #[cfg(target_os = "windows")]
        {
            let host = super::windows::Win32Host::new(&config)?;
            runner::run_desktop_loop(host, config, clear_color, setup_root, build_primary)
        }
    }
}
