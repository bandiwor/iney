//! Live desktop application runner (Wayland + `io_uring` + Vulkan 1.3+ / CPU fallback)
//! and deterministic `HeadlessApp` test harness with real Linux RSS/FPS telemetry.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iney_math::{Color, Point, Size};
use iney_platform::{
    Key, Modifiers, MouseButton, PlatformBackend, PlatformEvent, SystemPreferences, TouchPhase,
    WindowConfig,
};
use iney_reactive::{
    ScopeId, Signal, create_scope, create_signal, dispose_scope, drain_cross_thread_updates,
    set_wake_callback, with_scope,
};
use iney_render::{CpuRenderer, DisplayList, FrameStats, RenderBackend};
use iney_runtime::{
    Executor, active_local_task_count, has_ready_local_tasks, next_local_timeout,
    set_background_executor, tick_local,
};
use iney_text::TextEngine;

use crate::builder::View;
use crate::scene::Scene;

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
        if let Some(exec) = self.executor {
            set_background_executor(exec);
        }
        #[cfg(target_os = "linux")]
        {
            desktop::run_window(self.config, self.clear_color, build)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = build;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "live desktop runner is currently implemented for Linux Wayland",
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
struct AppScopeGuard(Option<ScopeId>);

impl AppScopeGuard {
    const fn new(scope: ScopeId) -> Self {
        Self(Some(scope))
    }

    fn into_scope(mut self) -> ScopeId {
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

/// Deterministic headless application host powered by `CpuRenderer` for fast automated testing
/// and PNG visual-regression snapshots without needing a display server or GPU.
pub struct HeadlessApp {
    scene: Scene,
    text_engine: TextEngine,
    renderer: CpuRenderer,
    display_list: DisplayList,
    clear_color: Color,
    telemetry: Signal<PerfTelemetry>,
    app_scope: ScopeId,
}

impl std::fmt::Debug for HeadlessApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessApp")
            .field("scene", &self.scene)
            .finish_non_exhaustive()
    }
}

impl Drop for HeadlessApp {
    fn drop(&mut self) {
        dispose_scope(self.app_scope);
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
        let mut scene = Scene::new(logical, scale_factor);
        let (app_scope, ()) = create_scope(|_| {});
        let scope_guard = AppScopeGuard::new(app_scope);
        let telemetry = with_scope(app_scope, || {
            let telemetry = create_signal(PerfTelemetry {
                backend: "CPU Headless",
                ..PerfTelemetry::default()
            });
            let view = build(telemetry, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
            telemetry
        });

        Self {
            scene,
            text_engine: TextEngine::new(),
            renderer: CpuRenderer::new(width, height, scale_factor),
            display_list: DisplayList::default(),
            clear_color,
            telemetry,
            app_scope: scope_guard.into_scope(),
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    pub fn renderer(&self) -> &CpuRenderer {
        &self.renderer
    }

    pub fn telemetry(&self) -> PerfTelemetry {
        self.telemetry.get_untracked()
    }

    pub fn set_preferences(&mut self, prefs: SystemPreferences) {
        self.scene.set_preferences(prefs);
    }

    /// Advances active spring and loop animations by `dt_secs` (for deterministic tests).
    pub fn step_animations(&mut self, dt_secs: f32) -> bool {
        crate::motion::tick_animations(dt_secs, self.scene.preferences().reduced_motion)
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

    pub fn render_frame(&mut self) -> io::Result<FrameStats> {
        let start = Instant::now();
        let _ = self.tick_async();
        self.scene.layout(&mut self.text_engine);
        self.display_list.clear(self.clear_color);
        self.scene
            .paint(&mut self.text_engine, &mut self.display_list);
        self.text_engine.try_sync_atlases(&mut self.renderer)?;
        let stats = self.renderer.render(&self.display_list)?;
        let elapsed_ms = start.elapsed().as_secs_f32() * 1000.0;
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
            live_nodes: self.scene.live_node_count(),
            dirty_nodes: self.scene.last_dirty_node_count(),
            backend: "CPU Headless",
        });
        Ok(stats)
    }

    pub fn click(&mut self, pos: Point) {
        self.scene.handle_pointer_move(pos);
        self.scene
            .handle_pointer_button(MouseButton::Left, true, pos);
        self.scene
            .handle_pointer_button(MouseButton::Left, false, pos);
    }

    /// Simulates a mouse drag from `from` to `to` (interpolating intermediate steps past drag threshold).
    pub fn drag(&mut self, from: Point, to: Point) {
        self.scene.handle_pointer_move(from);
        self.scene
            .handle_pointer_button(MouseButton::Left, true, from);
        let mid = Point::new(f32::midpoint(from.x, to.x), f32::midpoint(from.y, to.y));
        self.scene.handle_pointer_move(mid);
        self.scene.handle_pointer_move(to);
        self.scene
            .handle_pointer_button(MouseButton::Left, false, to);
    }

    pub fn file_drag_move(&mut self, pos: Point) {
        self.scene.handle_file_drag_move(pos);
    }

    pub fn file_drag_leave(&mut self) {
        self.scene.handle_file_drag_leave();
    }

    pub fn drop_files(&mut self, pos: Point, paths: &[PathBuf]) {
        self.scene.handle_file_drop(pos, paths);
    }

    pub fn take_clipboard_write(&mut self) -> Option<String> {
        self.scene.take_clipboard_write()
    }

    pub fn right_click(&mut self, pos: Point) {
        self.scene.handle_pointer_move(pos);
        self.scene
            .handle_pointer_button(MouseButton::Right, true, pos);
        self.scene
            .handle_pointer_button(MouseButton::Right, false, pos);
    }

    pub fn scroll(&mut self, pos: Point, delta_y: f32) {
        self.scene.handle_pointer_move(pos);
        self.scene.handle_scroll(0.0, delta_y);
    }

    pub fn touch(&mut self, touch_id: i32, phase: TouchPhase, pos: Point) {
        self.scene.handle_touch(touch_id, phase, pos);
    }

    pub fn press_key(&mut self, key: Key, modifiers: Modifiers, text: Option<&str>) {
        self.scene.handle_key(key, true, modifiers, text, None);
    }

    pub fn type_text(&mut self, s: &str) {
        for ch in s.chars() {
            let mut buf = [0_u8; 4];
            let slice = ch.encode_utf8(&mut buf);
            let key = if ch == ' ' {
                Key::Space
            } else {
                Key::Character(ch)
            };
            self.scene
                .handle_key(key, true, Modifiers::default(), Some(slice), None);
        }
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.renderer.save_png(path)
    }
}

/// Live Linux desktop application host (Wayland wire protocol + `io_uring`/`epoll` reactor +
/// Vulkan 1.3+ DMA-BUF with automatic CPU/`wl_shm` fallback).
#[cfg(target_os = "linux")]
pub mod desktop {
    use super::{
        AppScopeGuard, Color, CpuRenderer, DisplayList, Duration, Instant, Key, Modifiers,
        PerfTelemetry, PlatformBackend, PlatformEvent, RenderBackend, Scene, Signal, Size,
        TextEngine, View, WindowConfig, create_scope, create_signal, current_rss_mb,
        drain_cross_thread_updates, set_wake_callback, with_scope,
    };
    use std::io;

    use crate::NodeId;
    use crate::scene::WindowCommand;
    use iney_platform::linux::{
        ClipboardPoll, ClipboardRead, DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888, PendingClipboard,
        WaylandPlatform,
    };
    use iney_render::VulkanRenderer;
    use iney_runtime::{
        Interest, Reactor, Token, attach_local_reactor_waker, has_ready_local_tasks,
        next_local_timeout, tick_local,
    };

    struct LoopCleanupGuard;

    impl Drop for LoopCleanupGuard {
        fn drop(&mut self) {
            attach_local_reactor_waker(None);
            set_wake_callback(None);
        }
    }

    const WAYLAND_TOKEN: Token = Token(1);
    const CLIPBOARD_TOKEN: Token = Token(2);

    struct ActiveClipboardPaste {
        pending: PendingClipboard,
        target_node: Option<NodeId>,
    }

    struct HeldKey {
        key: Key,
        modifiers: Modifiers,
        text: Option<String>,
        next_repeat: Instant,
    }

    fn is_repeatable_key(key: Key, modifiers: Modifiers) -> bool {
        match key {
            Key::Backspace
            | Key::Delete
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Space
            | Key::Enter => !modifiers.alt && !modifiers.super_key,
            Key::Character(_) => !modifiers.ctrl && !modifiers.alt && !modifiers.super_key,
            Key::Escape | Key::Tab | Key::F(_) | Key::Unknown(_) => false,
        }
    }

    fn keys_match_for_release(held: Key, released: Key) -> bool {
        if held == released {
            return true;
        }
        match (held, released) {
            (Key::Character(a), Key::Character(b)) => a.to_lowercase().eq(b.to_lowercase()),
            _ => false,
        }
    }

    fn min_duration(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }

    enum ActiveRenderer {
        VulkanDmabuf {
            vk: VulkanRenderer,
            wl_buffers: [Option<u32>; 3],
            size: (u32, u32),
            next_slot: usize,
        },
        VulkanShm {
            vk: VulkanRenderer,
        },
        Cpu {
            cpu: CpuRenderer,
        },
    }

    impl ActiveRenderer {
        fn name(&self) -> &'static str {
            match self {
                Self::VulkanDmabuf { .. } => "Vulkan 1.3+ DMA-BUF",
                Self::VulkanShm { .. } => "Vulkan 1.3+ SHM",
                Self::Cpu { .. } => "CPU wl_shm",
            }
        }
    }

    /// Runs a live native Wayland desktop window with `0.0%` idle CPU usage, Wayland vsync
    /// (`wl_surface::frame`), triple-buffered DMA-BUF direct-scanout safety, and optional FPS cap.
    ///
    /// Environment overrides:
    /// - `INEY_BACKEND=cpu` — force the `wl_shm` software fallback.
    /// - `INEY_MAX_FPS=60` — cap active rendering to at most N FPS (on top of vsync).
    /// - `INEY_MAX_FRAMES=N` — render `N` frames and exit cleanly (for live benchmarks).
    pub fn run_window(
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(Signal<PerfTelemetry>, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        let mut platform = WaylandPlatform::connect()?;
        let mut reactor = Reactor::new()?;
        let waker = reactor.waker();
        attach_local_reactor_waker(Some(waker.clone()));
        set_wake_callback(Some(waker.into_callback()));
        let _cleanup_guard = LoopCleanupGuard;

        reactor.register(platform.wayland_fd(), WAYLAND_TOKEN, Interest::READABLE)?;

        let transparent = config.transparent;
        let initial_size = config.size;
        let max_fps: Option<u32> = std::env::var("INEY_MAX_FPS")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .or(config.max_fps)
            .filter(|&fps| fps > 0);
        let min_frame_interval = max_fps.map(|fps| Duration::from_secs_f64(1.0 / f64::from(fps)));
        let window_id = platform.create_window(config)?;

        let mut scene = Scene::new(initial_size, 1.0);
        scene.set_preferences(platform.preferences());

        let (app_scope, ()) = create_scope(|_| {});
        let app_scope_guard = AppScopeGuard::new(app_scope);
        let telemetry = with_scope(app_scope, || {
            let telemetry = create_signal(PerfTelemetry {
                backend: "Initializing",
                ..PerfTelemetry::default()
            });
            let view = build(telemetry, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
            telemetry
        });

        let mut text_engine = TextEngine::new();
        let mut display_list = DisplayList::default();

        let force_cpu = std::env::var("INEY_BACKEND")
            .is_ok_and(|v| v.eq_ignore_ascii_case("cpu") || v.eq_ignore_ascii_case("shm"));
        let max_frames: Option<u64> = std::env::var("INEY_MAX_FRAMES")
            .ok()
            .and_then(|s| s.parse().ok());

        let phys_w = initial_size.width.round().max(1.0) as u32;
        let phys_h = initial_size.height.round().max(1.0) as u32;

        let mut renderer = if !force_cpu && platform.supports_dmabuf() {
            match VulkanRenderer::new_for_window(phys_w, phys_h, 1.0, true) {
                Ok(vk) if vk.supports_dmabuf_export() => ActiveRenderer::VulkanDmabuf {
                    vk,
                    wl_buffers: [None, None, None],
                    size: (phys_w, phys_h),
                    next_slot: 0,
                },
                Ok(vk) => ActiveRenderer::VulkanShm { vk },
                Err(_) => ActiveRenderer::Cpu {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        } else if !force_cpu {
            match VulkanRenderer::new_for_window(phys_w, phys_h, 1.0, false) {
                Ok(vk) => ActiveRenderer::VulkanShm { vk },
                Err(_) => ActiveRenderer::Cpu {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        } else {
            ActiveRenderer::Cpu {
                cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
            }
        };

        let mut platform_events = Vec::with_capacity(64);
        let mut io_events = Vec::with_capacity(16);
        let mut running = true;
        let mut rendered_frames = 0_u64;
        let mut last_ime_focused = false;
        let mut last_ime_rect: Option<iney_math::Rect> = None;
        let mut smoothed_fps = max_fps.map_or(60.0_f32, |f| f as f32);
        let mut last_present_instant: Option<Instant> = None;
        let mut last_telemetry_update = Instant::now();
        let mut dirty = false;
        let mut pending_resize_commit = false;
        let mut is_maximized = false;
        let mut held_key: Option<HeldKey> = None;
        let mut last_anim_tick: Option<Instant> = None;
        let mut pending_paste: Option<ActiveClipboardPaste> = None;

        while running {
            // Advance any in-flight non-blocking Wayland clipboard read (zero UI-thread stalls).
            if let Some(mut active) = pending_paste.take() {
                match active.pending.poll_read() {
                    ClipboardPoll::Ready(text) => {
                        let _ = reactor.deregister(active.pending.raw_fd(), CLIPBOARD_TOKEN);
                        if scene.handle_paste_text(active.target_node, &text) {
                            dirty = true;
                        }
                    }
                    ClipboardPoll::Aborted => {
                        let _ = reactor.deregister(active.pending.raw_fd(), CLIPBOARD_TOKEN);
                    }
                    ClipboardPoll::Pending => {
                        pending_paste = Some(active);
                    }
                }
            }

            platform.dispatch_events(&mut platform_events)?;
            drain_cross_thread_updates();
            let _ = tick_local();

            for ev in platform_events.drain(..) {
                match ev {
                    PlatformEvent::CloseRequested { .. } => {
                        held_key = None;
                        running = false;
                    }
                    PlatformEvent::FocusChanged { focused: false, .. } => {
                        held_key = None;
                    }
                    PlatformEvent::Resized {
                        logical_size,
                        scale_factor,
                        ..
                    } => {
                        scene.set_viewport(logical_size, scale_factor);
                        dirty = true;
                        pending_resize_commit = true;
                    }
                    PlatformEvent::SafeAreaChanged { insets, .. } => {
                        scene.set_safe_area(insets);
                        dirty = true;
                    }
                    PlatformEvent::RedrawRequested { .. } => {
                        dirty = true;
                    }
                    PlatformEvent::PointerMoved { position, .. } => {
                        scene.handle_pointer_move(position);
                        platform.set_cursor(window_id, scene.cursor_shape());
                    }
                    PlatformEvent::PointerButton {
                        button,
                        pressed,
                        position,
                        ..
                    } => {
                        scene.handle_pointer_button(button, pressed, position);
                        platform.set_cursor(window_id, scene.cursor_shape());
                    }
                    PlatformEvent::Scroll {
                        delta_x, delta_y, ..
                    } => {
                        scene.handle_scroll(delta_x, delta_y);
                    }
                    PlatformEvent::Touch {
                        id,
                        phase,
                        position,
                        ..
                    } => {
                        scene.handle_touch(id, phase, position);
                    }
                    PlatformEvent::KeyInput {
                        key,
                        pressed,
                        modifiers,
                        text,
                        ..
                    } => {
                        let mut clip_ready = None;
                        if pressed
                            && modifiers.ctrl
                            && matches!(key, Key::Character('v' | 'V'))
                            && scene.is_text_input_focused()
                        {
                            // Cancel any previous pending clipboard transfer before starting a new one.
                            if let Some(old) = pending_paste.take() {
                                let _ = reactor.deregister(old.pending.raw_fd(), CLIPBOARD_TOKEN);
                            }
                            match platform.begin_clipboard_read() {
                                ClipboardRead::Ready(s) => clip_ready = Some(s),
                                ClipboardRead::Pending(mut pending) => {
                                    // Try an immediate non-blocking drain in case peer already wrote.
                                    match pending.poll_read() {
                                        ClipboardPoll::Ready(s) => clip_ready = Some(s),
                                        ClipboardPoll::Aborted => {}
                                        ClipboardPoll::Pending => {
                                            if reactor
                                                .register(
                                                    pending.raw_fd(),
                                                    CLIPBOARD_TOKEN,
                                                    Interest::READABLE,
                                                )
                                                .is_ok()
                                            {
                                                pending_paste = Some(ActiveClipboardPaste {
                                                    pending,
                                                    target_node: scene.focused_node(),
                                                });
                                            }
                                        }
                                    }
                                }
                                ClipboardRead::Empty => {}
                            }
                        }
                        scene.handle_key(key, pressed, modifiers, text.as_deref(), clip_ready);
                        if let Some(copy_text) = scene.take_clipboard_write() {
                            platform.set_clipboard_text(copy_text);
                        }

                        if pressed {
                            let (rate, delay_ms) = platform.key_repeat_info();
                            if rate > 0 && is_repeatable_key(key, modifiers) {
                                held_key = Some(HeldKey {
                                    key,
                                    modifiers,
                                    text,
                                    next_repeat: Instant::now()
                                        + Duration::from_millis(delay_ms.max(50) as u64),
                                });
                            } else if !matches!(key, Key::Unknown(_))
                                || modifiers.ctrl
                                || modifiers.alt
                                || modifiers.super_key
                            {
                                held_key = None;
                            }
                        } else if let Some(held) = &held_key
                            && keys_match_for_release(held.key, key)
                        {
                            held_key = None;
                        }
                    }
                    PlatformEvent::Ime { event, .. } => {
                        scene.handle_ime(event);
                    }
                    PlatformEvent::FileDragEntered { position, .. }
                    | PlatformEvent::FileDragMoved { position, .. } => {
                        scene.handle_file_drag_move(position);
                    }
                    PlatformEvent::FileDragLeft { .. } => {
                        scene.handle_file_drag_leave();
                    }
                    PlatformEvent::FilesDropped {
                        position, paths, ..
                    } => {
                        scene.handle_file_drop(position, &paths);
                    }
                    PlatformEvent::PreferencesChanged(prefs) => {
                        scene.set_preferences(prefs);
                        dirty = true;
                    }
                    PlatformEvent::DecorationModeChanged { mode, .. } => {
                        scene.set_decoration_mode(mode);
                        dirty = true;
                    }
                    _ => {}
                }
            }

            // Wayland client-side key repeat (driven by `wl_keyboard::repeat_info`).
            if let Some(held) = &mut held_key {
                let now = Instant::now();
                if now >= held.next_repeat {
                    let (rate, _) = platform.key_repeat_info();
                    if rate > 0 {
                        scene.handle_key(
                            held.key,
                            true,
                            held.modifiers,
                            held.text.as_deref(),
                            None,
                        );
                        if let Some(copy_text) = scene.take_clipboard_write() {
                            platform.set_clipboard_text(copy_text);
                        }
                        let interval = Duration::from_secs_f64(1.0 / f64::from(rate));
                        held.next_repeat = now + interval;
                        dirty = true;
                    } else {
                        held_key = None;
                    }
                }
            }

            // Execute window management commands emitted by CSD titlebars.
            for cmd in scene.take_window_commands() {
                match cmd {
                    WindowCommand::Minimize => platform.set_minimized(window_id),
                    WindowCommand::ToggleMaximize => {
                        is_maximized = !is_maximized;
                        platform.set_maximized(window_id, is_maximized);
                    }
                    WindowCommand::Close => running = false,
                    WindowCommand::StartDrag => platform.start_window_drag(window_id),
                    WindowCommand::StartResize(edges) => {
                        platform.start_window_resize(window_id, edges);
                    }
                }
            }

            if !running {
                break;
            }

            // Poll any local async tasks spawned synchronously by pointer/keyboard/submit
            // handlers so immediate loading states or cached values render in this same frame.
            drain_cross_thread_updates();
            let _ = tick_local();
            drain_cross_thread_updates();

            if scene.take_needs_redraw() || max_frames.is_some() {
                dirty = true;
            }
            if crate::motion::has_active_animations() {
                dirty = true;
            } else {
                last_anim_tick = None;
            }

            // Sync IME state with text input focus and cursor anchor geometry.
            let ime_focused = scene.is_text_input_focused();
            let cur_ime_rect = if ime_focused {
                scene.focused_rect()
            } else {
                None
            };
            if ime_focused != last_ime_focused || (ime_focused && cur_ime_rect != last_ime_rect) {
                platform.set_ime_state(ime_focused, cur_ime_rect);
                last_ime_focused = ime_focused;
                last_ime_rect = cur_ime_rect;
            }

            let configured = platform.is_window_configured(window_id);
            let vsync_open =
                max_frames.is_some() || pending_resize_commit || platform.is_frame_ready(window_id);
            let fps_wait = if max_frames.is_some() || pending_resize_commit {
                None
            } else {
                min_frame_interval.and_then(|min_dt| {
                    last_present_instant.and_then(|last| min_dt.checked_sub(last.elapsed()))
                })
            };

            let mut waiting_for_buffer_release = false;

            if dirty && configured && vsync_open && fps_wait.is_none() {
                let (logical, scale) = platform
                    .window_metrics(window_id)
                    .unwrap_or((initial_size, 1.0));
                let pw = (logical.width * scale).round().max(1.0) as u32;
                let ph = (logical.height * scale).round().max(1.0) as u32;

                // Pick a free triple-buffered DMA-BUF slot so we never overwrite a buffer
                // being scanned out in fullscreen direct-scanout mode.
                let free_dmabuf_slot = match &mut renderer {
                    ActiveRenderer::VulkanDmabuf {
                        wl_buffers,
                        size,
                        next_slot,
                        ..
                    } => {
                        if *size == (pw, ph) {
                            // Reuse any already-allocated free slot first; only grow the DMA-BUF
                            // swapchain ring when the compositor still holds every existing buffer.
                            (0..wl_buffers.len())
                                .filter_map(|offset| {
                                    let idx = (*next_slot + offset) % wl_buffers.len();
                                    let busy = wl_buffers[idx]
                                        .is_some_and(|id| platform.is_buffer_busy(id));
                                    (!busy).then_some(idx)
                                })
                                .min_by_key(|&idx| {
                                    let unallocated = wl_buffers[idx].is_none();
                                    (unallocated, if unallocated { idx } else { 0 })
                                })
                        } else {
                            for b in wl_buffers.iter_mut() {
                                if let Some(old_id) = b.take() {
                                    platform.destroy_wl_buffer(old_id);
                                }
                            }
                            *size = (pw, ph);
                            *next_slot = 0;
                            Some(0)
                        }
                    }
                    _ => Some(0),
                };

                if let Some(cur_slot) = free_dmabuf_slot {
                    let frame_start = Instant::now();
                    if crate::motion::has_active_animations() {
                        let dt = last_anim_tick.map_or(1.0 / 60.0, |prev| {
                            frame_start
                                .duration_since(prev)
                                .as_secs_f32()
                                .clamp(0.001, 0.05)
                        });
                        last_anim_tick = Some(frame_start);
                        let still_animating =
                            crate::motion::tick_animations(dt, scene.preferences().reduced_motion);
                        dirty = still_animating;
                        if !still_animating {
                            last_anim_tick = None;
                        }
                    } else {
                        dirty = false;
                    }
                    pending_resize_commit = false;

                    scene.layout(&mut text_engine);
                    display_list.clear(clear_color);
                    scene.paint(&mut text_engine, &mut display_list);

                    let stats = match &mut renderer {
                        ActiveRenderer::VulkanDmabuf {
                            vk,
                            wl_buffers,
                            next_slot,
                            ..
                        } => {
                            vk.try_resize(Size::new(pw as f32, ph as f32), scale)?;
                            vk.prepare_target(cur_slot)?;
                            if display_list.has_textured_quads() {
                                text_engine.try_sync_atlases(vk)?;
                            }
                            let stats = vk.render(&display_list)?;

                            let buf_id = if let Some(id) = wl_buffers[cur_slot] {
                                id
                            } else {
                                let dmabuf = vk.dmabuf_target(cur_slot).ok_or_else(|| {
                                    io::Error::other("missing exported Vulkan DMA-BUF")
                                })?;
                                let drm_fmt = if transparent {
                                    DRM_FORMAT_ARGB8888
                                } else {
                                    DRM_FORMAT_XRGB8888
                                };
                                let id = platform.create_dmabuf_buffer(
                                    dmabuf.width,
                                    dmabuf.height,
                                    drm_fmt,
                                    dmabuf.fd,
                                    dmabuf.offset,
                                    dmabuf.stride,
                                    dmabuf.modifier,
                                )?;
                                wl_buffers[cur_slot] = Some(id);
                                id
                            };
                            platform.commit_buffer(window_id, buf_id, pw, ph)?;
                            *next_slot = (cur_slot + 1) % wl_buffers.len();
                            stats
                        }
                        ActiveRenderer::VulkanShm { vk } => {
                            vk.try_resize(Size::new(pw as f32, ph as f32), scale)?;
                            if display_list.has_textured_quads() {
                                text_engine.try_sync_atlases(vk)?;
                            }
                            let stats = vk.render(&display_list)?;
                            platform.present_shm_with(window_id, pw, ph, |dst| {
                                vk.readback_bgra8_into(dst)
                            })?;
                            stats
                        }
                        ActiveRenderer::Cpu { cpu } => {
                            cpu.resize(Size::new(pw as f32, ph as f32), scale);
                            if display_list.has_textured_quads() {
                                text_engine.try_sync_atlases(cpu)?;
                            }
                            let stats = cpu.render(&display_list)?;
                            platform.present_shm_rgba8(window_id, pw, ph, cpu.pixels_rgba8())?;
                            stats
                        }
                    };

                    let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
                    let now = Instant::now();
                    if let Some(prev) = last_present_instant {
                        let dt = now.duration_since(prev).as_secs_f32().max(0.0005);
                        if dt <= 0.25 {
                            let inst_fps = (1.0 / dt).min(1000.0);
                            smoothed_fps = smoothed_fps * 0.8 + inst_fps * 0.2;
                        }
                    }
                    last_present_instant = Some(now);

                    rendered_frames += 1;
                    // Populate HUD immediately after frame 1, then refresh telemetry at most every
                    // 150ms quietly without scheduling extra idle frames (0.0% idle CPU/GPU!).
                    if rendered_frames == 1
                        || max_frames.is_some()
                        || last_telemetry_update.elapsed() >= Duration::from_millis(150)
                    {
                        last_telemetry_update = now;
                        telemetry.set(PerfTelemetry {
                            rss_mb: current_rss_mb(),
                            frame_ms,
                            fps: smoothed_fps,
                            draw_calls: stats.draw_calls,
                            instances: stats.instances,
                            live_nodes: scene.live_node_count(),
                            dirty_nodes: scene.last_dirty_node_count(),
                            backend: renderer.name(),
                        });
                        if rendered_frames == 1 {
                            dirty = true;
                        } else {
                            let _ = scene.apply_patches();
                            let _ = scene.take_needs_redraw();
                        }
                    }

                    if let Some(limit) = max_frames
                        && rendered_frames >= limit
                    {
                        break;
                    }
                } else {
                    waiting_for_buffer_release = true;
                }
            }

            if !running {
                break;
            }

            if scene.take_needs_redraw() {
                dirty = true;
            }

            // Sleep strictly in the kernel (0.0% idle CPU) until Wayland vsync/release,
            // FPS-cap timer, executor timer, or cross-thread wakeup fires!
            let vsync_now =
                max_frames.is_some() || pending_resize_commit || platform.is_frame_ready(window_id);
            let fps_wait_now = if max_frames.is_some() || pending_resize_commit {
                None
            } else {
                min_frame_interval.and_then(|min_dt| {
                    last_present_instant.and_then(|last| min_dt.checked_sub(last.elapsed()))
                })
            };
            let repeat_wait = held_key
                .as_ref()
                .map(|h| h.next_repeat.saturating_duration_since(Instant::now()));
            let paste_wait = pending_paste
                .as_ref()
                .map(|p| p.pending.remaining_timeout());
            let base_wait = if has_ready_local_tasks() {
                Some(Duration::ZERO)
            } else {
                min_duration(min_duration(next_local_timeout(), repeat_wait), paste_wait)
            };
            let timeout = if max_frames.is_some() && configured && !waiting_for_buffer_release {
                Some(Duration::ZERO)
            } else if dirty && configured && vsync_now && !waiting_for_buffer_release {
                match fps_wait_now {
                    Some(fps_dt) => min_duration(Some(fps_dt), base_wait),
                    None => Some(Duration::ZERO),
                }
            } else {
                base_wait
            };
            let _ = reactor.poll(&mut io_events, timeout)?;
        }

        let final_telemetry = telemetry.get_untracked();
        drop(scene);
        drop(app_scope_guard);
        platform.destroy_window(window_id);
        Ok(final_telemetry)
    }
}
