//! Platform-agnostic multi-window desktop event loop shared by Linux Wayland and Windows Win32.

use std::io;
use std::time::{Duration, Instant};

use iney_math::{Color, Point, Rect, Size};
use iney_platform::{
    CursorShape, Key, Modifiers, PlatformEvent, SystemPreferences, WindowConfig, WindowId,
};
use iney_reactive::{
    ScopeId, Signal, create_scope, create_signal, dispose_scope, drain_cross_thread_updates,
    provide_context, set_wake_callback, with_scope,
};
use iney_render::{DisplayList, FrameStats};
use iney_runtime::{
    attach_local_reactor_waker, has_ready_local_tasks, next_local_timeout, tick_local,
};
use iney_text::TextEngine;

use super::{
    AppScopeGuard, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, PerfTelemetry, WindowManager,
    WindowManagerCmd, current_rss_mb,
};
use crate::NodeId;
use crate::builder::View;
use crate::scene::{Scene, WindowCommand};

pub(crate) struct LoopCleanupGuard;

impl Drop for LoopCleanupGuard {
    fn drop(&mut self) {
        attach_local_reactor_waker(None);
        set_wake_callback(None);
    }
}

/// Platform host abstraction implemented by Linux [`super::linux::WaylandHost`] and Windows
/// [`super::windows::Win32Host`].
#[allow(clippy::too_many_arguments)]
pub(crate) trait DesktopHost {
    fn preferences(&self) -> SystemPreferences;
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId>;
    fn destroy_window(&mut self, window: WindowId);
    fn set_title(&mut self, window: WindowId, title: &str);
    fn set_cursor(&mut self, window: WindowId, shape: CursorShape);
    fn set_minimized(&mut self, window: WindowId);
    fn set_maximized(&mut self, window: WindowId, maximized: bool);
    fn start_window_drag(&mut self, window: WindowId);
    fn start_window_resize(&mut self, window: WindowId, edges: u32);
    fn set_ime_state(&mut self, window: WindowId, active: bool, cursor_rect: Option<Rect>);
    fn is_window_configured(&self, window: WindowId) -> bool;
    fn is_frame_ready(&self, window: WindowId) -> bool;
    fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)>;
    fn key_repeat_info(&self) -> (i32, i32);
    fn needs_client_key_repeat(&self) -> bool;
    fn set_clipboard_text(&mut self, text: String);
    fn begin_clipboard_paste(
        &mut self,
        window: WindowId,
        target_node: Option<NodeId>,
    ) -> Option<String>;
    fn poll_async_paste(&mut self) -> Option<(WindowId, Option<NodeId>, String)>;
    fn pending_paste_timeout(&self) -> Option<Duration>;
    fn dispatch_events(&mut self, out: &mut Vec<PlatformEvent>) -> io::Result<()>;
    fn renderer_name(&self) -> &'static str;
    fn present_window(
        &mut self,
        window: WindowId,
        phys_w: u32,
        phys_h: u32,
        scale: f32,
        transparent: bool,
        text_engine: &mut TextEngine,
        display_list: &DisplayList,
    ) -> io::Result<Option<FrameStats>>;
    fn wait_events(&mut self, timeout: Option<Duration>) -> io::Result<()>;
}

struct WindowInstance {
    id: WindowId,
    scene: Scene,
    scope: ScopeId,
    clear_color: Color,
    os_logical_size: Size,
    os_scale_factor: f32,
    transparent: bool,
    dirty: bool,
    pending_resize_commit: bool,
    is_maximized: bool,
    last_ime_focused: bool,
    last_ime_rect: iney_math::OptRect,
    last_present_instant: Option<Instant>,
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
fn scale_os_point(pos: Point, ui_scale: f32) -> Point {
    Point::new(pos.x / ui_scale, pos.y / ui_scale)
}

#[inline]
fn apply_window_scale(win: &mut WindowInstance, ui_scale: f32) {
    let eff_scale = (win.os_scale_factor * ui_scale).max(0.5);
    let eff_logical = Size::new(
        (win.os_logical_size.width / ui_scale).max(1.0),
        (win.os_logical_size.height / ui_scale).max(1.0),
    );
    win.scene.set_viewport(eff_logical, eff_scale);
    win.dirty = true;
    win.pending_resize_commit = true;
}

struct HeldKey {
    window: WindowId,
    key: Key,
    modifiers: Modifiers,
    text: Option<String>,
    next_repeat: Instant,
}

pub(crate) fn is_repeatable_key(key: Key, modifiers: Modifiers) -> bool {
    match key {
        // Allow navigation/editing keys AND `Ctrl+=`/`Ctrl+-` zoom combos to repeat when held.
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
        | Key::Enter
        | Key::Character('=' | '+' | '-' | '_') => !modifiers.alt && !modifiers.super_key,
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

fn close_window_instance<H: DesktopHost>(
    windows: &mut Vec<WindowInstance>,
    host: &mut H,
    manager: &WindowManager,
    held_key: &mut Option<HeldKey>,
    id: WindowId,
) {
    if let Some(pos) = windows.iter().position(|w| w.id == id) {
        let win = windows.remove(pos);
        manager.unregister_open(id);
        if held_key.as_ref().is_some_and(|h| h.window == id) {
            *held_key = None;
        }
        drop(win.scene);
        dispose_scope(win.scope);
        host.destroy_window(id);
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn run_desktop_loop<H: DesktopHost, S>(
    mut host: H,
    config: WindowConfig,
    clear_color: Color,
    setup_root: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> S,
    build_primary: impl FnOnce(S, &Scene) -> View,
) -> io::Result<PerfTelemetry> {
    let transparent = config.transparent;
    let initial_size = config.size;
    let max_fps: Option<u32> = std::env::var("INEY_MAX_FPS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .or(config.max_fps)
        .filter(|&fps| fps > 0);
    let min_frame_interval = max_fps.map(|fps| Duration::from_secs_f64(1.0 / f64::from(fps)));
    let max_frames: Option<u64> = std::env::var("INEY_MAX_FRAMES")
        .ok()
        .and_then(|s| s.parse().ok());

    let primary_id = host.create_window(config)?;
    let (init_logical, init_os_scale) = host
        .window_metrics(primary_id)
        .unwrap_or((initial_size, 1.0));

    let mut primary_scene = Scene::new(init_logical, init_os_scale);
    primary_scene.set_preferences(host.preferences());

    let (root_scope, ()) = create_scope(|_| {});
    let root_scope_guard = AppScopeGuard::new(root_scope);
    let (window_manager, telemetry, root_state, primary_scope) = with_scope(root_scope, || {
        let window_manager = WindowManager::new(primary_id);
        provide_context(window_manager.clone());
        let telemetry = create_signal(PerfTelemetry {
            backend: "Initializing",
            ..PerfTelemetry::default()
        });
        let state = setup_root(primary_id, telemetry, &primary_scene);
        let (primary_scope, ()) = create_scope(|_| {});
        (window_manager, telemetry, state, primary_scope)
    });
    let primary_scope_guard = AppScopeGuard::new(primary_scope);
    primary_scene.set_event_scope(primary_scope);
    with_scope(primary_scope, || {
        let view = build_primary(root_state, &primary_scene);
        let root = view.mount(&mut primary_scene);
        primary_scene.set_root(root);
    });

    let mut current_ui_scale = clamp_ui_scale(window_manager.ui_scale().get_untracked());
    let mut primary_win = WindowInstance {
        id: primary_id,
        scene: primary_scene,
        scope: primary_scope_guard.into_scope(),
        clear_color,
        os_logical_size: init_logical,
        os_scale_factor: init_os_scale,
        transparent,
        dirty: false,
        pending_resize_commit: false,
        is_maximized: false,
        last_ime_focused: false,
        last_ime_rect: iney_math::OptRect::NONE,
        last_present_instant: None,
    };
    if (current_ui_scale - DEFAULT_UI_SCALE).abs() > 1e-4 {
        apply_window_scale(&mut primary_win, current_ui_scale);
    }
    let mut windows = vec![primary_win];

    // Shared across ALL windows: ONE TextEngine (glyph/image atlases) and ONE reusable DisplayList.
    let mut text_engine = TextEngine::new();
    let mut display_list = DisplayList::default();

    let mut platform_events = Vec::with_capacity(64);
    let mut manager_cmds = Vec::new();
    let mut close_queue = Vec::new();
    let mut running = true;
    let mut rendered_frames = 0_u64;
    let mut smoothed_fps = max_fps.map_or(60.0_f32, |f| f as f32);
    let mut last_telemetry_update = Instant::now();
    let mut held_key: Option<HeldKey> = None;
    let mut last_anim_tick: Option<Instant> = None;

    while running {
        // 1. Advance any non-blocking clipboard paste transfer (Wayland pipe).
        if let Some((win_id, target_node, text)) = host.poll_async_paste()
            && let Some(win) = windows.iter_mut().find(|w| w.id == win_id)
            && win.scene.handle_paste_text(target_node, &text)
        {
            win.dirty = true;
        }

        // 2. Dispatch native OS events and tick cross-thread signals + local async executor.
        host.dispatch_events(&mut platform_events)?;
        drain_cross_thread_updates();
        let _ = tick_local();

        for ev in platform_events.drain(..) {
            match ev {
                PlatformEvent::PreferencesChanged(prefs) => {
                    for win in &mut windows {
                        win.scene.set_preferences(prefs);
                        win.dirty = true;
                    }
                }
                PlatformEvent::Lifecycle(_) | PlatformEvent::FocusChanged { focused: true, .. } => {
                }
                PlatformEvent::PointerLeft { window } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_pointer_leave();
                        host.set_cursor(window, win.scene.cursor_shape());
                    }
                }
                PlatformEvent::CloseRequested { window } => {
                    if window == primary_id {
                        held_key = None;
                        running = false;
                    } else {
                        close_queue.push(window);
                    }
                }
                PlatformEvent::FocusChanged {
                    window,
                    focused: false,
                } => {
                    if held_key.as_ref().is_some_and(|h| h.window == window) {
                        held_key = None;
                    }
                }
                PlatformEvent::Resized {
                    window,
                    logical_size,
                    scale_factor,
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.os_logical_size = logical_size;
                        win.os_scale_factor = scale_factor;
                        apply_window_scale(win, current_ui_scale);
                    }
                }
                PlatformEvent::SafeAreaChanged { window, insets } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.set_safe_area(insets);
                        win.dirty = true;
                    }
                }
                PlatformEvent::DecorationModeChanged { window, mode } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.set_decoration_mode(mode);
                        win.dirty = true;
                    }
                }
                PlatformEvent::RedrawRequested { window, .. } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.dirty = true;
                    }
                }
                PlatformEvent::PointerMoved { window, position } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene
                            .handle_pointer_move(scale_os_point(position, current_ui_scale));
                        host.set_cursor(window, win.scene.cursor_shape());
                    }
                }
                PlatformEvent::PointerButton {
                    window,
                    button,
                    pressed,
                    position,
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_pointer_button(
                            button,
                            pressed,
                            scale_os_point(position, current_ui_scale),
                        );
                        if let Some(copy_text) = win.scene.take_clipboard_write() {
                            host.set_clipboard_text(copy_text);
                        }
                        host.set_cursor(window, win.scene.cursor_shape());
                    }
                }
                PlatformEvent::Scroll {
                    window,
                    delta_x,
                    delta_y,
                    ..
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_scroll(delta_x, delta_y);
                    }
                }
                PlatformEvent::Touch {
                    window,
                    id,
                    phase,
                    position,
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_touch(
                            id,
                            phase,
                            scale_os_point(position, current_ui_scale),
                        );
                    }
                }
                PlatformEvent::KeyInput {
                    window,
                    key,
                    pressed,
                    modifiers,
                    text,
                    ..
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        let mut clip_ready = None;
                        if pressed
                            && modifiers.ctrl
                            && matches!(key, Key::Character('v' | 'V'))
                            && win.scene.is_text_input_focused()
                        {
                            clip_ready =
                                host.begin_clipboard_paste(window, win.scene.focused_node());
                        }
                        win.scene
                            .handle_key(key, pressed, modifiers, text.as_deref(), clip_ready);
                        if let Some(copy_text) = win.scene.take_clipboard_write() {
                            host.set_clipboard_text(copy_text);
                        }

                        if host.needs_client_key_repeat() {
                            if pressed {
                                let (rate, delay_ms) = host.key_repeat_info();
                                if rate > 0 && is_repeatable_key(key, modifiers) {
                                    held_key = Some(HeldKey {
                                        window,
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
                                && held.window == window
                                && (keys_match_for_release(held.key, key)
                                    || ((held.modifiers.ctrl
                                        || held.modifiers.alt
                                        || held.modifiers.super_key)
                                        && (matches!(key, Key::Unknown(_))
                                            || (held.modifiers.ctrl && !modifiers.ctrl)
                                            || (held.modifiers.alt && !modifiers.alt)
                                            || (held.modifiers.super_key && !modifiers.super_key))))
                            {
                                held_key = None;
                            }
                        }
                    }
                }
                PlatformEvent::ModifiersChanged { window, modifiers } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.set_modifiers(modifiers);
                    }
                }
                PlatformEvent::Ime { window, event } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_ime(event);
                    }
                }
                PlatformEvent::FileDragEntered { window, position }
                | PlatformEvent::FileDragMoved { window, position } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene
                            .handle_file_drag_move(scale_os_point(position, current_ui_scale));
                    }
                }
                PlatformEvent::FileDragLeft { window } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene.handle_file_drag_leave();
                    }
                }
                PlatformEvent::FilesDropped {
                    window,
                    position,
                    paths,
                } => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == window) {
                        win.scene
                            .handle_file_drop(scale_os_point(position, current_ui_scale), &paths);
                    }
                }
            }
        }

        // 3. Client-side key repeat (Wayland `wl_keyboard::repeat_info`).
        if host.needs_client_key_repeat()
            && let Some(held) = &mut held_key
        {
            let now = Instant::now();
            if now >= held.next_repeat {
                let (rate, _) = host.key_repeat_info();
                if rate > 0
                    && let Some(win) = windows.iter_mut().find(|w| w.id == held.window)
                {
                    win.scene.handle_key(
                        held.key,
                        true,
                        held.modifiers,
                        held.text.as_deref(),
                        None,
                    );
                    if let Some(copy_text) = win.scene.take_clipboard_write() {
                        host.set_clipboard_text(copy_text);
                    }
                    let interval = Duration::from_secs_f64(1.0 / f64::from(rate));
                    held.next_repeat = now + interval;
                    win.dirty = true;
                } else {
                    held_key = None;
                }
            }
        }

        // 4. Execute CSD window commands emitted by each window's titlebar.
        for win in &mut windows {
            for cmd in win.scene.take_window_commands() {
                match cmd {
                    WindowCommand::Minimize => host.set_minimized(win.id),
                    WindowCommand::ToggleMaximize => {
                        win.is_maximized = !win.is_maximized;
                        host.set_maximized(win.id, win.is_maximized);
                    }
                    WindowCommand::Close => {
                        if win.id == primary_id {
                            running = false;
                        } else {
                            close_queue.push(win.id);
                        }
                    }
                    WindowCommand::StartDrag => host.start_window_drag(win.id),
                    WindowCommand::StartResize(edges) => host.start_window_resize(win.id, edges),
                }
            }
        }

        // 5. Process multi-window commands from `WindowManager` (open/close/retitle).
        window_manager.drain_commands(&mut manager_cmds);
        for cmd in manager_cmds.drain(..) {
            match cmd {
                WindowManagerCmd::Open { slot, request } => {
                    let child_transparent = request.config.transparent;
                    let child_initial_size = request.config.size;
                    if let Ok(child_id) = host.create_window(request.config) {
                        let (os_logical, os_scale) = host
                            .window_metrics(child_id)
                            .unwrap_or((child_initial_size, 1.0));
                        let eff_scale = (os_scale * current_ui_scale).max(0.5);
                        let eff_logical = Size::new(
                            (os_logical.width / current_ui_scale).max(1.0),
                            (os_logical.height / current_ui_scale).max(1.0),
                        );
                        let mut child_scene = Scene::new(eff_logical, eff_scale);
                        child_scene.set_preferences(host.preferences());
                        let (child_scope, ()) = with_scope(root_scope, || create_scope(|_| {}));
                        let child_guard = AppScopeGuard::new(child_scope);
                        child_scene.set_event_scope(child_scope);
                        with_scope(child_scope, || {
                            let view = (request.build)(child_id, telemetry, &child_scene);
                            let root = view.mount(&mut child_scene);
                            child_scene.set_root(root);
                        });
                        window_manager.register_open(child_id);
                        slot.set(Some(child_id));
                        windows.push(WindowInstance {
                            id: child_id,
                            scene: child_scene,
                            scope: child_guard.into_scope(),
                            clear_color: request.clear_color,
                            os_logical_size: os_logical,
                            os_scale_factor: os_scale,
                            transparent: child_transparent,
                            dirty: true,
                            pending_resize_commit: false,
                            is_maximized: false,
                            last_ime_focused: false,
                            last_ime_rect: iney_math::OptRect::NONE,
                            last_present_instant: None,
                        });
                    }
                }
                WindowManagerCmd::Close(id) => {
                    if id == primary_id {
                        running = false;
                    } else {
                        close_queue.push(id);
                    }
                }
                WindowManagerCmd::CloseHandle(slot) => {
                    if let Some(id) = slot.get() {
                        if id == primary_id {
                            running = false;
                        } else {
                            close_queue.push(id);
                        }
                    }
                }
                WindowManagerCmd::SetTitle(id, title) => {
                    host.set_title(id, &title);
                }
                WindowManagerCmd::SetTitleHandle(slot, title) => {
                    if let Some(id) = slot.get() {
                        host.set_title(id, &title);
                    }
                }
                WindowManagerCmd::SetUiScale(scale) => {
                    let next = clamp_ui_scale(scale);
                    if (next - current_ui_scale).abs() > 1e-4 {
                        current_ui_scale = next;
                        for win in &mut windows {
                            apply_window_scale(win, current_ui_scale);
                        }
                    }
                }
                WindowManagerCmd::SetClipboard(text) => {
                    host.set_clipboard_text(text);
                }
                WindowManagerCmd::RequestPaste(win_id) => {
                    if let Some(win) = windows.iter_mut().find(|w| w.id == win_id) {
                        let target = win.scene.focused_node();
                        if let Some(text) = host.begin_clipboard_paste(win_id, target)
                            && win.scene.handle_paste_text(target, &text)
                        {
                            win.dirty = true;
                        }
                    }
                }
            }
        }

        let sig_ui_scale = clamp_ui_scale(window_manager.ui_scale().get_untracked());
        if (sig_ui_scale - current_ui_scale).abs() > 1e-4 {
            current_ui_scale = sig_ui_scale;
            for win in &mut windows {
                apply_window_scale(win, current_ui_scale);
            }
        }

        for id in close_queue.drain(..) {
            close_window_instance(&mut windows, &mut host, &window_manager, &mut held_key, id);
        }
        if !running || windows.is_empty() {
            break;
        }

        // 6. Poll local async tasks spawned synchronously by event handlers.
        drain_cross_thread_updates();
        let _ = tick_local();
        drain_cross_thread_updates();

        let animating = crate::motion::has_active_animations();
        if !animating {
            last_anim_tick = None;
        }
        for win in &mut windows {
            if win.scene.take_needs_redraw() || max_frames.is_some() || animating {
                win.dirty = true;
            }
            // Sync per-window IME state & cursor anchor box.
            let ime_focused = win.scene.is_text_input_focused();
            let cur_ime_rect = if ime_focused {
                win.scene.focused_rect().map(|r| {
                    Rect::new(
                        r.origin.x * current_ui_scale,
                        r.origin.y * current_ui_scale,
                        r.size.width * current_ui_scale,
                        r.size.height * current_ui_scale,
                    )
                })
            } else {
                None
            };
            if ime_focused != win.last_ime_focused
                || (ime_focused && cur_ime_rect != win.last_ime_rect.get())
            {
                host.set_ime_state(win.id, ime_focused, cur_ime_rect);
                win.last_ime_focused = ime_focused;
                win.last_ime_rect = iney_math::OptRect::from_option(cur_ime_rect);
            }
        }

        // 7. Tick global spring/loop animations once per active frame batch.
        let mut anim_ticked_this_pass = false;
        let mut still_animating_after_tick = false;
        let mut waiting_for_buffer_release = false;

        let win_count = windows.len();
        for idx in 0..win_count {
            let win_id = windows[idx].id;
            let configured = host.is_window_configured(win_id);
            let vsync_open = max_frames.is_some()
                || windows[idx].pending_resize_commit
                || host.is_frame_ready(win_id);
            let fps_wait = if max_frames.is_some() || windows[idx].pending_resize_commit {
                None
            } else {
                min_frame_interval.and_then(|min_dt| {
                    windows[idx]
                        .last_present_instant
                        .and_then(|last| min_dt.checked_sub(last.elapsed()))
                })
            };

            if !(windows[idx].dirty && configured && vsync_open && fps_wait.is_none()) {
                continue;
            }

            let frame_start = Instant::now();
            if animating && !anim_ticked_this_pass {
                let dt = last_anim_tick.map_or(1.0 / 60.0, |prev| {
                    frame_start
                        .duration_since(prev)
                        .as_secs_f32()
                        .clamp(0.001, 0.05)
                });
                last_anim_tick = Some(frame_start);
                let reduced = windows[0].scene.preferences().reduced_motion;
                still_animating_after_tick = crate::motion::tick_animations(dt, reduced);
                anim_ticked_this_pass = true;
                if !still_animating_after_tick {
                    last_anim_tick = None;
                }
            }

            let (os_logical, os_scale) = host
                .window_metrics(win_id)
                .unwrap_or((windows[idx].os_logical_size, windows[idx].os_scale_factor));
            windows[idx].os_logical_size = os_logical;
            windows[idx].os_scale_factor = os_scale;
            let pw = (os_logical.width * os_scale).round().max(1.0) as u32;
            let ph = (os_logical.height * os_scale).round().max(1.0) as u32;
            let eff_scale = (os_scale * current_ui_scale).max(0.5);
            let win_transparent = windows[idx].transparent;

            windows[idx].scene.layout(&mut text_engine);
            display_list.clear(windows[idx].clear_color);
            windows[idx]
                .scene
                .paint(&mut text_engine, &mut display_list);

            match host.present_window(
                win_id,
                pw,
                ph,
                eff_scale,
                win_transparent,
                &mut text_engine,
                &display_list,
            )? {
                Some(stats) => {
                    windows[idx].dirty = still_animating_after_tick;
                    windows[idx].pending_resize_commit = false;

                    let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
                    let now = Instant::now();
                    if let Some(prev) = windows[idx].last_present_instant {
                        let dt = now.duration_since(prev).as_secs_f32().max(0.0005);
                        if dt <= 0.25 {
                            let inst_fps = (1.0 / dt).min(1000.0);
                            smoothed_fps = smoothed_fps * 0.8 + inst_fps * 0.2;
                        }
                    }
                    windows[idx].last_present_instant = Some(now);

                    rendered_frames += 1;
                    if rendered_frames == 1
                        || max_frames.is_some()
                        || last_telemetry_update.elapsed() >= Duration::from_millis(150)
                    {
                        last_telemetry_update = now;
                        let total_nodes: usize =
                            windows.iter().map(|w| w.scene.live_node_count()).sum();
                        let dirty_nodes = windows[idx].scene.last_dirty_node_count();
                        telemetry.set(PerfTelemetry {
                            rss_mb: current_rss_mb(),
                            frame_ms,
                            fps: smoothed_fps,
                            draw_calls: stats.draw_calls,
                            instances: stats.instances,
                            live_nodes: total_nodes,
                            dirty_nodes,
                            backend: host.renderer_name(),
                        });
                        if rendered_frames == 1 {
                            windows[idx].dirty = true;
                        } else {
                            for w in &mut windows {
                                let _ = w.scene.apply_patches();
                                let _ = w.scene.take_needs_redraw();
                            }
                        }
                    }

                    if let Some(limit) = max_frames
                        && rendered_frames >= limit
                    {
                        running = false;
                        break;
                    }
                }
                None => {
                    waiting_for_buffer_release = true;
                }
            }
        }

        if !running {
            break;
        }

        for win in &mut windows {
            if win.scene.take_needs_redraw() {
                win.dirty = true;
            }
        }

        // 8. Sleep strictly in the OS kernel (0.0% idle CPU) until event, vsync, FPS timer,
        //    executor timer, or cross-thread wakeup fires!
        let repeat_wait = held_key
            .as_ref()
            .map(|h| h.next_repeat.saturating_duration_since(Instant::now()));
        let paste_wait = host.pending_paste_timeout();
        let base_wait = if has_ready_local_tasks() || window_manager.has_pending_commands() {
            Some(Duration::ZERO)
        } else {
            min_duration(min_duration(next_local_timeout(), repeat_wait), paste_wait)
        };

        let mut render_wait: Option<Duration> = None;
        for win in &windows {
            let configured = host.is_window_configured(win.id);
            let vsync_now =
                max_frames.is_some() || win.pending_resize_commit || host.is_frame_ready(win.id);
            if max_frames.is_some() && configured && !waiting_for_buffer_release {
                render_wait = Some(Duration::ZERO);
                break;
            }
            if win.dirty && configured && vsync_now && !waiting_for_buffer_release {
                let fps_wait_now = if max_frames.is_some() || win.pending_resize_commit {
                    None
                } else {
                    min_frame_interval.and_then(|min_dt| {
                        win.last_present_instant
                            .and_then(|last| min_dt.checked_sub(last.elapsed()))
                    })
                };
                if let Some(dt) = fps_wait_now {
                    render_wait = min_duration(render_wait, Some(dt));
                } else {
                    render_wait = Some(Duration::ZERO);
                    break;
                }
            }
        }

        let timeout = min_duration(render_wait, base_wait);
        host.wait_events(timeout)?;
    }

    let final_telemetry = telemetry.get_untracked();
    // Dispose child windows first, then primary window, then root_scope (fires on_shutdown hooks).
    while let Some(win) = windows.pop() {
        drop(win.scene);
        dispose_scope(win.scope);
        host.destroy_window(win.id);
    }
    drop(root_scope_guard);
    Ok(final_telemetry)
}
