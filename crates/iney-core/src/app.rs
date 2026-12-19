//! Live desktop application runner (Wayland + `io_uring` + Vulkan 1.3+ / CPU fallback)
//! and deterministic `HeadlessApp` test harness with real Linux RSS/FPS telemetry.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use iney_math::{Color, Point, Size};
use iney_platform::{
    Key, Modifiers, MouseButton, PlatformBackend, PlatformEvent, SystemPreferences, WindowConfig,
};
use iney_reactive::{Signal, create_signal, drain_cross_thread_updates, set_wake_callback};
use iney_render::{CpuRenderer, DisplayList, FrameStats, RenderBackend};
use iney_text::TextEngine;

use crate::builder::View;
use crate::scene::Scene;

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

/// Deterministic headless application host powered by `CpuRenderer` for fast automated testing
/// and PNG visual-regression snapshots without needing a display server or GPU.
pub struct HeadlessApp {
    scene: Scene,
    text_engine: TextEngine,
    renderer: CpuRenderer,
    display_list: DisplayList,
    clear_color: Color,
    telemetry: Signal<PerfTelemetry>,
}

impl std::fmt::Debug for HeadlessApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessApp")
            .field("scene", &self.scene)
            .finish_non_exhaustive()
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
        let telemetry = create_signal(PerfTelemetry {
            backend: "CPU Headless",
            ..PerfTelemetry::default()
        });
        let view = build(telemetry, &scene);
        let root = view.mount(&mut scene);
        scene.set_root(root);

        Self {
            scene,
            text_engine: TextEngine::new(),
            renderer: CpuRenderer::new(width, height, scale_factor),
            display_list: DisplayList::default(),
            clear_color,
            telemetry,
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

    pub fn render_frame(&mut self) -> io::Result<FrameStats> {
        let start = Instant::now();
        drain_cross_thread_updates();
        self.scene.layout(&mut self.text_engine);
        self.display_list.clear(self.clear_color);
        self.scene
            .paint(&mut self.text_engine, &mut self.display_list);
        self.text_engine.sync_atlases(&mut self.renderer);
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
        Color, CpuRenderer, DisplayList, Duration, Instant, PerfTelemetry, PlatformBackend,
        PlatformEvent, RenderBackend, Scene, Signal, Size, TextEngine, View, WindowConfig,
        create_signal, current_rss_mb, drain_cross_thread_updates, set_wake_callback,
    };
    use std::io;

    use iney_platform::linux::{DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888, WaylandPlatform};
    use iney_render::VulkanRenderer;
    use iney_runtime::{Interest, LocalExecutor, Reactor, Token};

    const WAYLAND_TOKEN: Token = Token(1);

    enum ActiveRenderer {
        VulkanDmabuf {
            vk: VulkanRenderer,
            wl_buffers: [Option<u32>; 2],
            size: (u32, u32),
            slot: usize,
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

    /// Runs a live native Wayland desktop window with `0.0%` idle CPU usage.
    ///
    /// Set `INEY_BACKEND=cpu` to force the `wl_shm` software fallback, or `INEY_MAX_FRAMES=N`
    /// to render `N` frames and exit cleanly (useful for automated live benchmarks).
    pub fn run_window(
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(Signal<PerfTelemetry>, &Scene) -> View,
    ) -> io::Result<PerfTelemetry> {
        let mut platform = WaylandPlatform::connect()?;
        let mut reactor = Reactor::new()?;
        let mut executor = LocalExecutor::new(Some(reactor.waker()));
        set_wake_callback(Some(reactor.waker().into_callback()));

        reactor.register(platform.wayland_fd(), WAYLAND_TOKEN, Interest::READABLE)?;

        let transparent = config.transparent;
        let initial_size = config.size;
        let window_id = platform.create_window(config)?;

        let mut scene = Scene::new(initial_size, 1.0);
        scene.set_preferences(platform.preferences());

        let telemetry = create_signal(PerfTelemetry {
            backend: "Initializing",
            ..PerfTelemetry::default()
        });
        let view = build(telemetry, &scene);
        let root = view.mount(&mut scene);
        scene.set_root(root);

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
            match VulkanRenderer::new(phys_w, phys_h, 1.0, true) {
                Ok(vk) if vk.supports_dmabuf_export() => ActiveRenderer::VulkanDmabuf {
                    vk,
                    wl_buffers: [None, None],
                    size: (phys_w, phys_h),
                    slot: 0,
                },
                Ok(vk) => ActiveRenderer::VulkanShm { vk },
                Err(_) => ActiveRenderer::Cpu {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        } else if !force_cpu {
            match VulkanRenderer::new(phys_w, phys_h, 1.0, false) {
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
        let mut smoothed_fps = 60.0_f32;
        let mut last_frame_instant = Instant::now();

        while running {
            platform.dispatch_events(&mut platform_events)?;
            drain_cross_thread_updates();
            let _ = executor.tick();

            let mut need_render = false;
            for ev in platform_events.drain(..) {
                match ev {
                    PlatformEvent::CloseRequested { .. } => {
                        running = false;
                    }
                    PlatformEvent::Resized {
                        logical_size,
                        scale_factor,
                        ..
                    } => {
                        scene.set_viewport(logical_size, scale_factor);
                        need_render = true;
                    }
                    PlatformEvent::SafeAreaChanged { insets, .. } => {
                        scene.set_safe_area(insets);
                        need_render = true;
                    }
                    PlatformEvent::RedrawRequested { .. } => {
                        need_render = true;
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
                    }
                    PlatformEvent::Scroll {
                        delta_x, delta_y, ..
                    } => {
                        scene.handle_scroll(delta_x, delta_y);
                    }
                    PlatformEvent::KeyInput {
                        key,
                        pressed,
                        modifiers,
                        text,
                        ..
                    } => {
                        let clip = if pressed
                            && modifiers.ctrl
                            && matches!(key, iney_platform::Key::Character('v' | 'V'))
                        {
                            platform.clipboard_text()
                        } else {
                            None
                        };
                        scene.handle_key(key, pressed, modifiers, text.as_deref(), clip);
                        if let Some(copy_text) = scene.take_clipboard_write() {
                            platform.set_clipboard_text(copy_text);
                        }
                    }
                    PlatformEvent::Ime { event, .. } => {
                        scene.handle_ime(event);
                    }
                    PlatformEvent::PreferencesChanged(prefs) => {
                        scene.set_preferences(prefs);
                        need_render = true;
                    }
                    _ => {}
                }
            }

            // Sync IME state with text input focus.
            let ime_focused = scene.is_text_input_focused();
            if ime_focused != last_ime_focused {
                platform.set_ime_state(ime_focused, scene.focused_rect());
                last_ime_focused = ime_focused;
            }

            if (need_render || scene.take_needs_redraw())
                && platform.is_window_configured(window_id)
            {
                let frame_start = Instant::now();
                let (logical, scale) = platform
                    .window_metrics(window_id)
                    .unwrap_or((initial_size, 1.0));
                let pw = (logical.width * scale).round().max(1.0) as u32;
                let ph = (logical.height * scale).round().max(1.0) as u32;

                scene.layout(&mut text_engine);
                display_list.clear(clear_color);
                scene.paint(&mut text_engine, &mut display_list);

                let stats = match &mut renderer {
                    ActiveRenderer::VulkanDmabuf {
                        vk,
                        wl_buffers,
                        size,
                        slot,
                    } => {
                        if *size != (pw, ph) {
                            for b in wl_buffers.iter_mut() {
                                if let Some(old_id) = b.take() {
                                    platform.destroy_wl_buffer(old_id);
                                }
                            }
                            vk.resize(Size::new(pw as f32, ph as f32), scale);
                            *size = (pw, ph);
                        }
                        let cur_slot = *slot;
                        vk.set_active_target(cur_slot);
                        text_engine.sync_atlases(vk);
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
                        *slot = (cur_slot + 1) % 2;
                        stats
                    }
                    ActiveRenderer::VulkanShm { vk } => {
                        vk.resize(Size::new(pw as f32, ph as f32), scale);
                        text_engine.sync_atlases(vk);
                        let stats = vk.render(&display_list)?;
                        let rgba = vk.readback_rgba8()?;
                        platform.present_shm_rgba8(window_id, pw, ph, &rgba)?;
                        stats
                    }
                    ActiveRenderer::Cpu { cpu } => {
                        cpu.resize(Size::new(pw as f32, ph as f32), scale);
                        text_engine.sync_atlases(cpu);
                        let stats = cpu.render(&display_list)?;
                        platform.present_shm_rgba8(window_id, pw, ph, cpu.pixels_rgba8())?;
                        stats
                    }
                };

                let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
                let dt = last_frame_instant.elapsed().as_secs_f32().max(0.0005);
                last_frame_instant = Instant::now();
                let inst_fps = (1.0 / dt).min(1000.0);
                smoothed_fps = smoothed_fps * 0.8 + inst_fps * 0.2;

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

                rendered_frames += 1;
                if let Some(limit) = max_frames
                    && rendered_frames >= limit
                {
                    break;
                }
            }

            if !running {
                break;
            }

            // Sleep strictly in the kernel (0.0% idle CPU) until Wayland/timer/cross-thread wakes us!
            let timeout = if scene.take_needs_redraw() {
                scene.request_redraw();
                Some(Duration::ZERO)
            } else {
                executor.next_timeout()
            };
            let _ = reactor.poll(&mut io_events, timeout)?;
        }

        platform.destroy_window(window_id);
        set_wake_callback(None);
        Ok(telemetry.get_untracked())
    }
}
