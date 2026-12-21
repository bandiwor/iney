//! Live multi-window desktop application runner (Linux Wayland + Windows Win32, Vulkan 1.3+ with
//! automatic CPU fallback) and deterministic multi-window [`HeadlessApp`] test harness.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod runner;
#[cfg(target_os = "windows")]
mod windows;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iney_math::{Color, Point, Size};
use iney_platform::{
    Key, Modifiers, MouseButton, SystemPreferences, TouchPhase, WindowConfig, WindowId,
};
use iney_reactive::{
    ScopeId, Signal, create_scope, create_signal, dispose_scope, drain_cross_thread_updates,
    provide_context, with_scope,
};
use iney_render::{CpuRenderer, DisplayList, FrameStats, RenderBackend};
use iney_runtime::{
    Executor, active_local_task_count, has_ready_local_tasks, next_local_timeout,
    set_background_executor, tick_local,
};
use iney_text::TextEngine;

use crate::builder::View;
use crate::scene::Scene;

/// Builder callback invoked inside a newly created child window's isolated reactive scope.
pub type WindowBuilderFn = Box<dyn FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> View>;

/// Request describing a secondary OS window (child, utility palette, or modal dialog) sharing the
/// application's GPU device, [`TextEngine`] / glyph atlas, and root reactive context.
pub struct WindowOpenRequest {
    pub config: WindowConfig,
    pub clear_color: Color,
    pub build: WindowBuilderFn,
}

impl std::fmt::Debug for WindowOpenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowOpenRequest")
            .field("config", &self.config)
            .field("clear_color", &self.clear_color)
            .finish_non_exhaustive()
    }
}

pub(crate) enum WindowManagerCmd {
    Open {
        slot: Rc<Cell<Option<WindowId>>>,
        request: WindowOpenRequest,
    },
    Close(WindowId),
    CloseHandle(Rc<Cell<Option<WindowId>>>),
    SetTitle(WindowId, String),
    SetTitleHandle(Rc<Cell<Option<WindowId>>>, String),
}

struct WindowManagerInner {
    queue: Vec<WindowManagerCmd>,
    open_windows: HashSet<WindowId>,
    primary_window: Option<WindowId>,
}

/// Shared handle automatically provided in the application's root reactive scope (`use_context::<WindowManager>()`)
/// for dynamically opening, retitling, and closing secondary OS windows.
#[derive(Clone)]
pub struct WindowManager {
    inner: Rc<RefCell<WindowManagerInner>>,
}

impl std::fmt::Debug for WindowManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("WindowManager")
            .field("primary_window", &inner.primary_window)
            .field("open_count", &inner.open_windows.len())
            .field("pending_cmds", &inner.queue.len())
            .finish()
    }
}

impl WindowManager {
    pub(crate) fn new(primary: WindowId) -> Self {
        let mut open = HashSet::new();
        open.insert(primary);
        Self {
            inner: Rc::new(RefCell::new(WindowManagerInner {
                queue: Vec::new(),
                open_windows: open,
                primary_window: Some(primary),
            })),
        }
    }

    /// Returns the primary application window's [`WindowId`].
    #[must_use]
    pub fn primary_window(&self) -> Option<WindowId> {
        self.inner.borrow().primary_window
    }

    /// Returns `true` if `id` currently corresponds to an open window.
    #[must_use]
    pub fn is_open(&self, id: WindowId) -> bool {
        self.inner.borrow().open_windows.contains(&id)
    }

    /// Number of currently open windows tracked by this host.
    #[must_use]
    pub fn open_count(&self) -> usize {
        self.inner.borrow().open_windows.len()
    }

    /// Queues creation of a new OS window (child, utility, or modal) sharing the app's GPU device,
    /// `TextEngine`, and root reactive context, with an isolated `Scene` and `ScopeId`.
    pub fn open_window(
        &self,
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> View + 'static,
    ) -> WindowHandle {
        let slot = Rc::new(Cell::new(None));
        self.inner.borrow_mut().queue.push(WindowManagerCmd::Open {
            slot: Rc::clone(&slot),
            request: WindowOpenRequest {
                config,
                clear_color,
                build: Box::new(build),
            },
        });
        WindowHandle {
            id: slot,
            manager: self.clone(),
        }
    }

    /// Requests closing the window identified by `id`.
    pub fn close_window(&self, id: WindowId) {
        self.inner
            .borrow_mut()
            .queue
            .push(WindowManagerCmd::Close(id));
    }

    /// Updates the native OS title bar text of `id`.
    pub fn set_title(&self, id: WindowId, title: impl Into<String>) {
        self.inner
            .borrow_mut()
            .queue
            .push(WindowManagerCmd::SetTitle(id, title.into()));
    }

    pub(crate) fn register_open(&self, id: WindowId) {
        self.inner.borrow_mut().open_windows.insert(id);
    }

    pub(crate) fn unregister_open(&self, id: WindowId) {
        self.inner.borrow_mut().open_windows.remove(&id);
    }

    pub(crate) fn drain_commands(&self, out: &mut Vec<WindowManagerCmd>) {
        out.append(&mut self.inner.borrow_mut().queue);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn has_pending_commands(&self) -> bool {
        !self.inner.borrow().queue.is_empty()
    }
}

/// Handle to a dynamically opened window returned by [`WindowManager::open_window`].
///
/// Its OS [`WindowId`] resolves as soon as the desktop loop or [`HeadlessApp`] creates the window
/// (before the window's first rendered frame). Methods like [`Self::close`] and [`Self::set_title`]
/// work immediately even if called in the same callback turn before the OS handle resolves.
#[derive(Clone)]
pub struct WindowHandle {
    id: Rc<Cell<Option<WindowId>>>,
    manager: WindowManager,
}

impl std::fmt::Debug for WindowHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowHandle")
            .field("id", &self.id.get())
            .finish_non_exhaustive()
    }
}

impl WindowHandle {
    /// Returns the OS [`WindowId`] once the host has created the window.
    #[must_use]
    pub fn id(&self) -> Option<WindowId> {
        self.id.get()
    }

    /// Returns `true` if this window has been created and is still open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.id.get().is_some_and(|id| self.manager.is_open(id))
    }

    /// Requests closing this window (disposing its isolated reactive scope and scene).
    pub fn close(&self) {
        if let Some(id) = self.id.get() {
            self.manager.close_window(id);
        } else {
            self.manager
                .inner
                .borrow_mut()
                .queue
                .push(WindowManagerCmd::CloseHandle(Rc::clone(&self.id)));
        }
    }

    /// Updates this window's native OS title.
    pub fn set_title(&self, title: impl Into<String>) {
        let title = title.into();
        if let Some(id) = self.id.get() {
            self.manager.set_title(id, title);
        } else {
            self.manager
                .inner
                .borrow_mut()
                .queue
                .push(WindowManagerCmd::SetTitleHandle(Rc::clone(&self.id), title));
        }
    }
}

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

struct HeadlessWindow {
    id: WindowId,
    config: WindowConfig,
    scene: Scene,
    /// Dedicated child reactive scope for this window (`None` when mounted directly in `root_scope`).
    scope: Option<ScopeId>,
    renderer: CpuRenderer,
    clear_color: Color,
}

/// Deterministic multi-window headless application host powered by `CpuRenderer` for fast
/// automated testing and PNG visual-regression snapshots without needing a display server or GPU.
///
/// Mirrors the live desktop multi-window architecture: all windows share ONE [`TextEngine`] /
/// glyph atlas and ONE root reactive context scope, while each window owns an isolated [`Scene`]
/// and [`ScopeId`].
pub struct HeadlessApp {
    primary_id: WindowId,
    windows: Vec<HeadlessWindow>,
    next_window_id: u32,
    text_engine: TextEngine,
    display_list: DisplayList,
    telemetry: Signal<PerfTelemetry>,
    root_scope: ScopeId,
    window_manager: WindowManager,
}

impl std::fmt::Debug for HeadlessApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessApp")
            .field("primary_id", &self.primary_id)
            .field("window_count", &self.windows.len())
            .field("scene", self.scene())
            .finish_non_exhaustive()
    }
}

impl Drop for HeadlessApp {
    fn drop(&mut self) {
        // Dispose child windows before primary window, and all windows before root_scope.
        while let Some(win) = self.windows.pop() {
            drop(win.scene);
            if let Some(scope) = win.scope {
                dispose_scope(scope);
            }
        }
        dispose_scope(self.root_scope);
    }
}

impl HeadlessApp {
    pub fn new(
        width: u32,
        height: u32,
        scale_factor: f32,
        clear_color: Color,
        build: impl FnOnce(Signal<PerfTelemetry>, &Scene) -> View,
    ) -> Self {
        let logical = Size::new(
            (width as f32) / scale_factor.max(0.5),
            (height as f32) / scale_factor.max(0.5),
        );
        let primary_id = WindowId(NonZeroU32::MIN);
        let window_manager = WindowManager::new(primary_id);
        let mut scene = Scene::new(logical, scale_factor);

        let (root_scope, ()) = create_scope(|_| {});
        let scope_guard = AppScopeGuard::new(root_scope);
        let telemetry = with_scope(root_scope, || {
            provide_context(window_manager.clone());
            let telemetry = create_signal(PerfTelemetry {
                backend: "CPU Headless",
                ..PerfTelemetry::default()
            });
            let view = build(telemetry, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
            telemetry
        });

        let config = WindowConfig {
            size: logical,
            ..WindowConfig::default()
        };
        let primary = HeadlessWindow {
            id: primary_id,
            config,
            scene,
            scope: None,
            renderer: CpuRenderer::new(width, height, scale_factor),
            clear_color,
        };

        Self {
            primary_id,
            windows: vec![primary],
            next_window_id: 2,
            text_engine: TextEngine::new(),
            display_list: DisplayList::default(),
            telemetry,
            root_scope: scope_guard.into_scope(),
            window_manager,
        }
    }

    /// Creates a multi-window headless host with explicit root-context setup (`setup_root` runs in
    /// the shared root reactive scope; `build_primary` runs in the primary window's child scope).
    pub fn new_with_setup<S>(
        width: u32,
        height: u32,
        scale_factor: f32,
        clear_color: Color,
        setup_root: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> S,
        build_primary: impl FnOnce(S, &Scene) -> View,
    ) -> Self {
        let logical = Size::new(
            (width as f32) / scale_factor.max(0.5),
            (height as f32) / scale_factor.max(0.5),
        );
        let primary_id = WindowId(NonZeroU32::MIN);
        let window_manager = WindowManager::new(primary_id);
        let mut scene = Scene::new(logical, scale_factor);

        let (root_scope, ()) = create_scope(|_| {});
        let root_guard = AppScopeGuard::new(root_scope);
        let (telemetry, state, primary_scope) = with_scope(root_scope, || {
            provide_context(window_manager.clone());
            let telemetry = create_signal(PerfTelemetry {
                backend: "CPU Headless",
                ..PerfTelemetry::default()
            });
            let state = setup_root(primary_id, telemetry, &scene);
            let (primary_scope, ()) = create_scope(|_| {});
            (telemetry, state, primary_scope)
        });
        let primary_guard = AppScopeGuard::new(primary_scope);
        scene.set_event_scope(primary_scope);
        with_scope(primary_scope, || {
            let view = build_primary(state, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
        });

        let config = WindowConfig {
            size: logical,
            ..WindowConfig::default()
        };
        let primary = HeadlessWindow {
            id: primary_id,
            config,
            scene,
            scope: Some(primary_guard.into_scope()),
            renderer: CpuRenderer::new(width, height, scale_factor),
            clear_color,
        };

        Self {
            primary_id,
            windows: vec![primary],
            next_window_id: 2,
            text_engine: TextEngine::new(),
            display_list: DisplayList::default(),
            telemetry,
            root_scope: root_guard.into_scope(),
            window_manager,
        }
    }

    #[inline]
    fn primary(&self) -> &HeadlessWindow {
        &self.windows[0]
    }

    #[inline]
    fn primary_mut(&mut self) -> &mut HeadlessWindow {
        &mut self.windows[0]
    }

    pub fn primary_window_id(&self) -> WindowId {
        self.primary_id
    }

    pub fn window_manager(&self) -> WindowManager {
        self.window_manager.clone()
    }

    pub fn window_ids(&self) -> Vec<WindowId> {
        self.windows.iter().map(|w| w.id).collect()
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn window_config(&self, id: WindowId) -> Option<&WindowConfig> {
        self.windows.iter().find(|w| w.id == id).map(|w| &w.config)
    }

    pub fn window_title(&self, id: WindowId) -> Option<&str> {
        self.window_config(id).map(|c| c.title.as_str())
    }

    pub fn window_scene(&self, id: WindowId) -> Option<&Scene> {
        self.windows.iter().find(|w| w.id == id).map(|w| &w.scene)
    }

    pub fn window_scene_mut(&mut self, id: WindowId) -> Option<&mut Scene> {
        self.windows
            .iter_mut()
            .find(|w| w.id == id)
            .map(|w| &mut w.scene)
    }

    pub fn window_renderer(&self, id: WindowId) -> Option<&CpuRenderer> {
        self.windows
            .iter()
            .find(|w| w.id == id)
            .map(|w| &w.renderer)
    }

    /// Synchronously opens a secondary headless window sharing `TextEngine` and root reactive
    /// context, with an isolated [`Scene`] and [`ScopeId`].
    pub fn open_window(
        &mut self,
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> View + 'static,
    ) -> WindowId {
        self.spawn_window_internal(WindowOpenRequest {
            config,
            clear_color,
            build: Box::new(build),
        })
    }

    fn spawn_window_internal(&mut self, req: WindowOpenRequest) -> WindowId {
        let raw = self.next_window_id.max(2);
        self.next_window_id = raw.wrapping_add(1).max(2);
        let id = WindowId(NonZeroU32::new(raw).expect("non-zero window id"));

        let scale = self.primary().scene.scale_factor();
        let prefs = self.primary().scene.preferences();
        let logical = req.config.size;
        let phys_w = (logical.width * scale).round().max(1.0) as u32;
        let phys_h = (logical.height * scale).round().max(1.0) as u32;

        let mut scene = Scene::new(logical, scale);
        scene.set_preferences(prefs);

        let (child_scope, ()) = with_scope(self.root_scope, || create_scope(|_| {}));
        let child_guard = AppScopeGuard::new(child_scope);
        scene.set_event_scope(child_scope);
        let telemetry = self.telemetry;
        with_scope(child_scope, || {
            let view = (req.build)(id, telemetry, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
        });

        self.window_manager.register_open(id);
        self.windows.push(HeadlessWindow {
            id,
            config: req.config,
            scene,
            scope: Some(child_guard.into_scope()),
            renderer: CpuRenderer::new(phys_w, phys_h, scale),
            clear_color: req.clear_color,
        });
        id
    }

    /// Closes a secondary headless window, dropping its [`Scene`] and disposing ONLY its isolated
    /// reactive [`ScopeId`]. Returns `false` if `id` is unknown or refers to the primary window.
    pub fn close_window(&mut self, id: WindowId) -> bool {
        if id == self.primary_id {
            return false;
        }
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return false;
        };
        let win = self.windows.remove(pos);
        self.window_manager.unregister_open(id);
        drop(win.scene);
        if let Some(scope) = win.scope {
            dispose_scope(scope);
        }
        true
    }

    /// Processes all queued [`WindowManager`] commands (opening/closing/retitling windows).
    pub fn process_window_commands(&mut self) -> usize {
        let mut cmds = Vec::new();
        self.window_manager.drain_commands(&mut cmds);
        let mut processed = 0;
        for cmd in cmds {
            processed += 1;
            match cmd {
                WindowManagerCmd::Open { slot, request } => {
                    let id = self.spawn_window_internal(request);
                    slot.set(Some(id));
                }
                WindowManagerCmd::Close(id) => {
                    let _ = self.close_window(id);
                }
                WindowManagerCmd::CloseHandle(slot) => {
                    if let Some(id) = slot.get() {
                        let _ = self.close_window(id);
                    }
                }
                WindowManagerCmd::SetTitle(id, title) => {
                    if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                        w.config.title = title;
                    }
                }
                WindowManagerCmd::SetTitleHandle(slot, title) => {
                    if let Some(id) = slot.get()
                        && let Some(w) = self.windows.iter_mut().find(|w| w.id == id)
                    {
                        w.config.title = title;
                    }
                }
            }
        }
        processed
    }

    pub fn scene(&self) -> &Scene {
        &self.primary().scene
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.primary_mut().scene
    }

    pub fn renderer(&self) -> &CpuRenderer {
        &self.primary().renderer
    }

    pub fn telemetry(&self) -> PerfTelemetry {
        self.telemetry.get_untracked()
    }

    pub fn set_preferences(&mut self, prefs: SystemPreferences) {
        for w in &mut self.windows {
            w.scene.set_preferences(prefs);
        }
    }

    /// Advances active spring and loop animations by `dt_secs` (for deterministic tests).
    pub fn step_animations(&mut self, dt_secs: f32) -> bool {
        crate::motion::tick_animations(dt_secs, self.primary().scene.preferences().reduced_motion)
    }

    /// Drains cross-thread signal updates and polls all ready local async tasks.
    pub fn tick_async(&mut self) -> usize {
        drain_cross_thread_updates();
        let polled = tick_local();
        drain_cross_thread_updates();
        polled
    }

    /// Pumps local async tasks and cross-thread signal updates until all active local tasks
    /// finish or `max_wait` elapses. Useful for deterministic headless async tests.
    pub fn wait_async(&mut self, max_wait: Duration) -> usize {
        let deadline = Instant::now() + max_wait;
        let mut total = 0;
        loop {
            total += self.tick_async();
            if active_local_task_count() == 0 && !has_ready_local_tasks() {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            if has_ready_local_tasks() {
                continue;
            }
            let remaining = deadline.saturating_duration_since(now);
            let step = next_local_timeout()
                .map_or(Duration::from_millis(2), |t| {
                    t.min(Duration::from_millis(5))
                })
                .min(remaining);
            if !step.is_zero() {
                std::thread::sleep(step);
            }
        }
        total
    }

    /// Pumps local async tasks until `pred()` returns `true` or `max_wait` elapses.
    pub fn wait_until(&mut self, max_wait: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + max_wait;
        loop {
            let _ = self.tick_async();
            if pred() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            if has_ready_local_tasks() {
                continue;
            }
            let remaining = deadline.saturating_duration_since(now);
            let step = next_local_timeout()
                .map_or(Duration::from_millis(2), |t| {
                    t.min(Duration::from_millis(5))
                })
                .min(remaining);
            if !step.is_zero() {
                std::thread::sleep(step);
            }
        }
    }

    /// Renders a specific window by [`WindowId`] using the shared [`TextEngine`].
    pub fn render_window(&mut self, id: WindowId) -> io::Result<FrameStats> {
        let start = Instant::now();
        let _ = self.tick_async();
        self.process_window_commands();
        let Some(idx) = self.windows.iter().position(|w| w.id == id) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown WindowId"));
        };
        let win = &mut self.windows[idx];
        win.scene.layout(&mut self.text_engine);
        self.display_list.clear(win.clear_color);
        win.scene
            .paint(&mut self.text_engine, &mut self.display_list);
        self.text_engine.try_sync_atlases(&mut win.renderer)?;
        let stats = win.renderer.render(&self.display_list)?;
        let elapsed_ms = start.elapsed().as_secs_f32() * 1000.0;
        let total_nodes: usize = self.windows.iter().map(|w| w.scene.live_node_count()).sum();
        let dirty_nodes = self.windows[idx].scene.last_dirty_node_count();
        self.telemetry.set(PerfTelemetry {
            rss_mb: current_rss_mb(),
            frame_ms: elapsed_ms,
            fps: if elapsed_ms > 0.01 {
                (1000.0 / elapsed_ms).min(999.0)
            } else {
                999.0
            },
            draw_calls: stats.draw_calls,
            instances: stats.instances,
            live_nodes: total_nodes,
            dirty_nodes,
            backend: "CPU Headless",
        });
        Ok(stats)
    }

    /// Renders the primary window (and processes any pending window manager commands).
    pub fn render_frame(&mut self) -> io::Result<FrameStats> {
        let primary = self.primary_id;
        self.render_window(primary)
    }

    /// Renders all open windows in deterministic order using the shared [`TextEngine`].
    pub fn render_all_windows(&mut self) -> io::Result<Vec<(WindowId, FrameStats)>> {
        self.process_window_commands();
        let ids: Vec<WindowId> = self.windows.iter().map(|w| w.id).collect();
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            let stats = self.render_window(id)?;
            results.push((id, stats));
        }
        Ok(results)
    }

    pub fn click(&mut self, pos: Point) {
        self.click_in(self.primary_id, pos);
    }

    /// Simulates a left-click at `pos` inside the specified window `id`.
    pub fn click_in(&mut self, id: WindowId, pos: Point) {
        if let Some(scene) = self.window_scene_mut(id) {
            scene.handle_pointer_move(pos);
            scene.handle_pointer_button(MouseButton::Left, true, pos);
            scene.handle_pointer_button(MouseButton::Left, false, pos);
        }
        self.process_window_commands();
    }

    /// Simulates a mouse drag from `from` to `to` (interpolating intermediate steps past drag threshold).
    pub fn drag(&mut self, from: Point, to: Point) {
        let scene = self.scene_mut();
        scene.handle_pointer_move(from);
        scene.handle_pointer_button(MouseButton::Left, true, from);
        let mid = Point::new(f32::midpoint(from.x, to.x), f32::midpoint(from.y, to.y));
        scene.handle_pointer_move(mid);
        scene.handle_pointer_move(to);
        scene.handle_pointer_button(MouseButton::Left, false, to);
    }

    pub fn file_drag_move(&mut self, pos: Point) {
        self.scene_mut().handle_file_drag_move(pos);
    }

    pub fn file_drag_leave(&mut self) {
        self.scene_mut().handle_file_drag_leave();
    }

    pub fn drop_files(&mut self, pos: Point, paths: &[PathBuf]) {
        self.scene_mut().handle_file_drop(pos, paths);
    }

    pub fn take_clipboard_write(&mut self) -> Option<String> {
        self.scene_mut().take_clipboard_write()
    }

    pub fn right_click(&mut self, pos: Point) {
        let scene = self.scene_mut();
        scene.handle_pointer_move(pos);
        scene.handle_pointer_button(MouseButton::Right, true, pos);
        scene.handle_pointer_button(MouseButton::Right, false, pos);
    }

    pub fn scroll(&mut self, pos: Point, delta_y: f32) {
        let scene = self.scene_mut();
        scene.handle_pointer_move(pos);
        scene.handle_scroll(0.0, delta_y);
    }

    pub fn touch(&mut self, touch_id: i32, phase: TouchPhase, pos: Point) {
        self.scene_mut().handle_touch(touch_id, phase, pos);
    }

    pub fn press_key(&mut self, key: Key, modifiers: Modifiers, text: Option<&str>) {
        self.scene_mut()
            .handle_key(key, true, modifiers, text, None);
    }

    pub fn type_text(&mut self, s: &str) {
        let scene = self.scene_mut();
        for ch in s.chars() {
            let mut buf = [0_u8; 4];
            let slice = ch.encode_utf8(&mut buf);
            let key = if ch == ' ' {
                Key::Space
            } else {
                Key::Character(ch)
            };
            scene.handle_key(key, true, Modifiers::default(), Some(slice), None);
        }
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.renderer().save_png(path)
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
