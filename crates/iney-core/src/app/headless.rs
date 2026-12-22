use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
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
    active_local_task_count, has_ready_local_tasks, next_local_timeout, tick_local,
};
use iney_text::TextEngine;

use super::{
    AppScopeGuard, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, PerfTelemetry, WindowManager,
    WindowManagerCmd, WindowOpenRequest, current_rss_mb,
};
use crate::builder::View;
use crate::scene::Scene;

struct HeadlessWindow {
    id: WindowId,
    config: WindowConfig,
    scene: Scene,
    /// Dedicated child reactive scope for this window (`None` when mounted directly in `root_scope`).
    scope: Option<ScopeId>,
    renderer: CpuRenderer,
    clear_color: Color,
    base_phys_size: Size,
    base_scale_factor: f32,
}

#[inline]
fn clamp_ui_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE)
    } else {
        DEFAULT_UI_SCALE
    }
}

#[inline]
fn apply_headless_ui_scale(win: &mut HeadlessWindow, ui_scale: f32) {
    let eff_scale = (win.base_scale_factor * ui_scale).max(0.5);
    let eff_logical = Size::new(
        (win.base_phys_size.width / eff_scale).max(1.0),
        (win.base_phys_size.height / eff_scale).max(1.0),
    );
    win.scene.set_viewport(eff_logical, eff_scale);
    win.renderer.resize(win.base_phys_size, eff_scale);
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
    ui_scale: f32,
    clipboard: Option<String>,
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
            self.window_manager.unregister_open(win.id);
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
        let scale_factor = scale_factor.max(0.5);
        let logical = Size::new(
            (width as f32) / scale_factor,
            (height as f32) / scale_factor,
        );
        let primary_id = WindowId(NonZeroU32::MIN);
        let mut scene = Scene::new(logical, scale_factor);

        let (root_scope, ()) = create_scope(|_| {});
        let scope_guard = AppScopeGuard::new(root_scope);
        scene.set_event_scope(root_scope);
        let (window_manager, telemetry) = with_scope(root_scope, || {
            let window_manager = WindowManager::new(primary_id);
            provide_context(window_manager.clone());
            let telemetry = create_signal(PerfTelemetry {
                backend: "CPU Headless",
                ..PerfTelemetry::default()
            });
            let view = build(telemetry, &scene);
            let root = view.mount(&mut scene);
            scene.set_root(root);
            (window_manager, telemetry)
        });

        let config = WindowConfig {
            size: logical,
            ..WindowConfig::default()
        };
        let ui_scale = clamp_ui_scale(window_manager.ui_scale().get_untracked());
        let mut primary = HeadlessWindow {
            id: primary_id,
            config,
            scene,
            scope: None,
            renderer: CpuRenderer::new(width, height, scale_factor),
            clear_color,
            base_phys_size: Size::new(width as f32, height as f32),
            base_scale_factor: scale_factor,
        };
        if (ui_scale - DEFAULT_UI_SCALE).abs() > 1e-4 {
            apply_headless_ui_scale(&mut primary, ui_scale);
        }

        Self {
            primary_id,
            windows: vec![primary],
            next_window_id: 2,
            text_engine: TextEngine::new(),
            display_list: DisplayList::default(),
            telemetry,
            root_scope: scope_guard.into_scope(),
            window_manager,
            ui_scale,
            clipboard: None,
        }
    }

    #[cfg(test)]
    pub(crate) const fn text_engine(&self) -> &TextEngine {
        &self.text_engine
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
        let scale_factor = scale_factor.max(0.5);
        let logical = Size::new(
            (width as f32) / scale_factor,
            (height as f32) / scale_factor,
        );
        let primary_id = WindowId(NonZeroU32::MIN);
        let mut scene = Scene::new(logical, scale_factor);

        let (root_scope, ()) = create_scope(|_| {});
        let root_guard = AppScopeGuard::new(root_scope);
        let (window_manager, telemetry, state, primary_scope) = with_scope(root_scope, || {
            let window_manager = WindowManager::new(primary_id);
            provide_context(window_manager.clone());
            let telemetry = create_signal(PerfTelemetry {
                backend: "CPU Headless",
                ..PerfTelemetry::default()
            });
            let state = setup_root(primary_id, telemetry, &scene);
            let (primary_scope, ()) = create_scope(|_| {});
            (window_manager, telemetry, state, primary_scope)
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
        let ui_scale = clamp_ui_scale(window_manager.ui_scale().get_untracked());
        let mut primary = HeadlessWindow {
            id: primary_id,
            config,
            scene,
            scope: Some(primary_guard.into_scope()),
            renderer: CpuRenderer::new(width, height, scale_factor),
            clear_color,
            base_phys_size: Size::new(width as f32, height as f32),
            base_scale_factor: scale_factor,
        };
        if (ui_scale - DEFAULT_UI_SCALE).abs() > 1e-4 {
            apply_headless_ui_scale(&mut primary, ui_scale);
        }

        Self {
            primary_id,
            windows: vec![primary],
            next_window_id: 2,
            text_engine: TextEngine::new(),
            display_list: DisplayList::default(),
            telemetry,
            root_scope: root_guard.into_scope(),
            window_manager,
            ui_scale,
            clipboard: None,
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

        let base_scale = self.primary().base_scale_factor;
        let eff_scale = (base_scale * self.ui_scale).max(0.5);
        let prefs = self.primary().scene.preferences();
        let os_logical = req.config.size;
        let phys_w = (os_logical.width * base_scale).round().max(1.0) as u32;
        let phys_h = (os_logical.height * base_scale).round().max(1.0) as u32;
        let eff_logical = Size::new(
            (phys_w as f32 / eff_scale).max(1.0),
            (phys_h as f32 / eff_scale).max(1.0),
        );

        let mut scene = Scene::new(eff_logical, eff_scale);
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
            renderer: CpuRenderer::new(phys_w, phys_h, eff_scale),
            clear_color: req.clear_color,
            base_phys_size: Size::new(phys_w as f32, phys_h as f32),
            base_scale_factor: base_scale,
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
                WindowManagerCmd::SetUiScale(scale) => {
                    let next = clamp_ui_scale(scale);
                    if (next - self.ui_scale).abs() > 1e-4 {
                        self.ui_scale = next;
                        for w in &mut self.windows {
                            apply_headless_ui_scale(w, self.ui_scale);
                        }
                    }
                }
                WindowManagerCmd::SetClipboard(text) => {
                    self.clipboard = Some(text);
                }
                WindowManagerCmd::RequestPaste(win_id) => {
                    if let Some(text) = self.clipboard.clone()
                        && let Some(w) = self.windows.iter_mut().find(|w| w.id == win_id)
                    {
                        let target = w.scene.focused_node();
                        let _ = w.scene.handle_paste_text(target, &text);
                    }
                }
            }
        }
        let sig_scale = clamp_ui_scale(self.window_manager.ui_scale().get_untracked());
        if (sig_scale - self.ui_scale).abs() > 1e-4 {
            self.ui_scale = sig_scale;
            for w in &mut self.windows {
                apply_headless_ui_scale(w, self.ui_scale);
            }
        }
        processed
    }

    /// Returns the simulated OS clipboard text written via `WindowManager::set_clipboard_text` or
    /// keyboard copy commands.
    #[must_use]
    pub fn clipboard_text(&self) -> Option<&str> {
        self.clipboard.as_deref()
    }

    /// Seeds the simulated OS clipboard text for headless paste testing.
    pub fn set_clipboard_text(&mut self, text: impl Into<String>) {
        self.clipboard = Some(text.into());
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
        let _ = self.tick_async();
        self.process_window_commands();
        let ids: Vec<WindowId> = self.windows.iter().map(|w| w.id).collect();
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            match self.render_window(id) {
                Ok(stats) => results.push((id, stats)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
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
        self.scene_mut()
            .take_clipboard_write()
            .or_else(|| self.clipboard.take())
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
