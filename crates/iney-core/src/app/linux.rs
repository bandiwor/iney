//! Linux Wayland live desktop host (`WaylandPlatform` + `io_uring`/`epoll` `Reactor` +
//! shared-device Vulkan 1.3+ DMA-BUF / SHM / CPU multi-window presentation).

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use iney_math::{Rect, Size};
use iney_platform::linux::{
    ClipboardPoll, ClipboardRead, DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888, PendingClipboard,
    WaylandPlatform,
};
use iney_platform::{
    CursorShape, PlatformBackend, PlatformEvent, SystemPreferences, WindowConfig, WindowId,
};
use iney_reactive::set_wake_callback;
use iney_render::{CpuRenderer, DisplayList, FrameStats, RenderBackend, VulkanRenderer};
use iney_runtime::{Event, Interest, Reactor, Token, attach_local_reactor_waker};
use iney_text::TextEngine;

use super::runner::{DesktopHost, LoopCleanupGuard};
use crate::NodeId;

const WAYLAND_TOKEN: Token = Token(1);
const CLIPBOARD_TOKEN: Token = Token(2);

struct ActiveClipboardPaste {
    window: WindowId,
    pending: PendingClipboard,
    target_node: Option<NodeId>,
}

struct WindowDmabufState {
    wl_buffers: [Option<NonZeroU32>; 3],
    size: (u32, u32),
    next_slot: u8,
}

const _: () = {
    assert!(size_of::<WindowDmabufState>() == 24);
};

enum WaylandRenderer {
    VulkanDmabuf {
        vk: VulkanRenderer,
        windows: HashMap<WindowId, WindowDmabufState>,
    },
    VulkanShm {
        vk: VulkanRenderer,
    },
    Cpu {
        cpu: CpuRenderer,
    },
}

impl WaylandRenderer {
    fn name(&self) -> &'static str {
        match self {
            Self::VulkanDmabuf { .. } => "Vulkan 1.3+ DMA-BUF",
            Self::VulkanShm { .. } => "Vulkan 1.3+ SHM",
            Self::Cpu { .. } => "CPU wl_shm",
        }
    }
}

pub(crate) struct WaylandHost {
    platform: WaylandPlatform,
    reactor: Reactor,
    io_events: Vec<Event>,
    renderer: WaylandRenderer,
    pending_paste: Option<ActiveClipboardPaste>,
    _cleanup: LoopCleanupGuard,
}

impl WaylandHost {
    pub(crate) fn connect(initial_config: &WindowConfig) -> io::Result<Self> {
        let platform = WaylandPlatform::connect()?;
        let mut reactor = Reactor::new()?;
        let waker = reactor.waker();
        attach_local_reactor_waker(Some(waker.clone()));
        set_wake_callback(Some(waker.into_callback()));
        let cleanup = LoopCleanupGuard;

        reactor.register(platform.wayland_fd(), WAYLAND_TOKEN, Interest::READABLE)?;

        let force_cpu = std::env::var("INEY_BACKEND")
            .is_ok_and(|v| v.eq_ignore_ascii_case("cpu") || v.eq_ignore_ascii_case("shm"));
        let phys_w = initial_config.size.width.round().max(1.0) as u32;
        let phys_h = initial_config.size.height.round().max(1.0) as u32;

        let renderer = if !force_cpu && platform.supports_dmabuf() {
            match VulkanRenderer::new_for_window(phys_w, phys_h, 1.0, true) {
                Ok(vk) if vk.supports_dmabuf_export() => WaylandRenderer::VulkanDmabuf {
                    vk,
                    windows: HashMap::new(),
                },
                Ok(vk) => WaylandRenderer::VulkanShm { vk },
                Err(_) => WaylandRenderer::Cpu {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        } else if !force_cpu {
            match VulkanRenderer::new_for_window(phys_w, phys_h, 1.0, false) {
                Ok(vk) => WaylandRenderer::VulkanShm { vk },
                Err(_) => WaylandRenderer::Cpu {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        } else {
            WaylandRenderer::Cpu {
                cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
            }
        };

        Ok(Self {
            platform,
            reactor,
            io_events: Vec::with_capacity(16),
            renderer,
            pending_paste: None,
            _cleanup: cleanup,
        })
    }
}

impl DesktopHost for WaylandHost {
    fn preferences(&self) -> SystemPreferences {
        self.platform.preferences()
    }

    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        self.platform.create_window(config)
    }

    fn destroy_window(&mut self, window: WindowId) {
        if let Some(active) = &self.pending_paste
            && active.window == window
            && let Some(old) = self.pending_paste.take()
        {
            let _ = self
                .reactor
                .deregister(old.pending.raw_fd(), CLIPBOARD_TOKEN);
        }
        match &mut self.renderer {
            WaylandRenderer::VulkanDmabuf { vk, windows } => {
                if let Some(state) = windows.remove(&window) {
                    for id in state.wl_buffers.into_iter().flatten() {
                        self.platform.destroy_wl_buffer(id.get());
                    }
                }
                vk.release_window_surface(window.get());
            }
            WaylandRenderer::VulkanShm { vk } => {
                vk.release_window_surface(window.get());
            }
            WaylandRenderer::Cpu { .. } => {}
        }
        self.platform.destroy_window(window);
    }

    fn set_title(&mut self, window: WindowId, title: &str) {
        self.platform.set_title(window, title);
    }

    fn set_cursor(&mut self, window: WindowId, shape: CursorShape) {
        self.platform.set_cursor(window, shape);
    }

    fn set_minimized(&mut self, window: WindowId) {
        self.platform.set_minimized(window);
    }

    fn set_maximized(&mut self, window: WindowId, maximized: bool) {
        self.platform.set_maximized(window, maximized);
    }

    fn start_window_drag(&mut self, window: WindowId) {
        self.platform.start_window_drag(window);
    }

    fn start_window_resize(&mut self, window: WindowId, edges: u32) {
        self.platform.start_window_resize(window, edges);
    }

    fn set_ime_state(&mut self, _window: WindowId, active: bool, cursor_rect: Option<Rect>) {
        self.platform.set_ime_state(active, cursor_rect);
    }

    fn is_window_configured(&self, window: WindowId) -> bool {
        self.platform.is_window_configured(window)
    }

    fn is_frame_ready(&self, window: WindowId) -> bool {
        self.platform.is_frame_ready(window)
    }

    fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)> {
        self.platform.window_metrics(window)
    }

    fn key_repeat_info(&self) -> (i32, i32) {
        self.platform.key_repeat_info()
    }

    fn needs_client_key_repeat(&self) -> bool {
        true
    }

    fn set_clipboard_text(&mut self, text: String) {
        self.platform.set_clipboard_text(text);
    }

    fn begin_clipboard_paste(
        &mut self,
        window: WindowId,
        target_node: Option<NodeId>,
    ) -> Option<String> {
        if let Some(old) = self.pending_paste.take() {
            let _ = self
                .reactor
                .deregister(old.pending.raw_fd(), CLIPBOARD_TOKEN);
        }
        match self.platform.begin_clipboard_read() {
            ClipboardRead::Ready(s) => Some(s),
            ClipboardRead::Pending(mut pending) => match pending.poll_read() {
                ClipboardPoll::Ready(s) => Some(s),
                ClipboardPoll::Aborted => None,
                ClipboardPoll::Pending => {
                    if self
                        .reactor
                        .register(pending.raw_fd(), CLIPBOARD_TOKEN, Interest::READABLE)
                        .is_ok()
                    {
                        self.pending_paste = Some(ActiveClipboardPaste {
                            window,
                            pending,
                            target_node,
                        });
                    }
                    None
                }
            },
            ClipboardRead::Empty => None,
        }
    }

    fn poll_async_paste(&mut self) -> Option<(WindowId, Option<NodeId>, String)> {
        let mut active = self.pending_paste.take()?;
        match active.pending.poll_read() {
            ClipboardPoll::Ready(text) => {
                let _ = self
                    .reactor
                    .deregister(active.pending.raw_fd(), CLIPBOARD_TOKEN);
                Some((active.window, active.target_node, text))
            }
            ClipboardPoll::Aborted => {
                let _ = self
                    .reactor
                    .deregister(active.pending.raw_fd(), CLIPBOARD_TOKEN);
                None
            }
            ClipboardPoll::Pending => {
                self.pending_paste = Some(active);
                None
            }
        }
    }

    fn pending_paste_timeout(&self) -> Option<Duration> {
        self.pending_paste
            .as_ref()
            .map(|p| p.pending.remaining_timeout())
    }

    fn dispatch_events(&mut self, out: &mut Vec<PlatformEvent>) -> io::Result<()> {
        self.platform.dispatch_events(out)
    }

    fn renderer_name(&self) -> &'static str {
        self.renderer.name()
    }

    fn present_window(
        &mut self,
        window: WindowId,
        phys_w: u32,
        phys_h: u32,
        scale: f32,
        transparent: bool,
        text_engine: &mut TextEngine,
        display_list: &DisplayList,
    ) -> io::Result<Option<FrameStats>> {
        match &mut self.renderer {
            WaylandRenderer::VulkanDmabuf { vk, windows } => {
                let dmabuf_win = windows.entry(window).or_insert_with(|| WindowDmabufState {
                    wl_buffers: [None, None, None],
                    size: (phys_w, phys_h),
                    next_slot: 0,
                });

                let cur_slot = if dmabuf_win.size == (phys_w, phys_h) {
                    let Some(slot) = (0..dmabuf_win.wl_buffers.len())
                        .filter_map(|offset| {
                            let idx = (usize::from(dmabuf_win.next_slot) + offset)
                                % dmabuf_win.wl_buffers.len();
                            let busy = dmabuf_win.wl_buffers[idx]
                                .is_some_and(|id| self.platform.is_buffer_busy(id.get()));
                            (!busy).then_some(idx)
                        })
                        .min_by_key(|&idx| {
                            let unallocated = dmabuf_win.wl_buffers[idx].is_none();
                            (unallocated, if unallocated { idx } else { 0 })
                        })
                    else {
                        return Ok(None);
                    };
                    slot
                } else {
                    for b in &mut dmabuf_win.wl_buffers {
                        if let Some(old_id) = b.take() {
                            self.platform.destroy_wl_buffer(old_id.get());
                        }
                    }
                    dmabuf_win.size = (phys_w, phys_h);
                    dmabuf_win.next_slot = 0;
                    0
                };

                vk.select_window_surface(window.get(), phys_w, phys_h, scale)?;
                vk.prepare_target(cur_slot)?;
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(vk)?;
                }
                let stats = vk.render(display_list)?;

                let buf_id = if let Some(id) = dmabuf_win.wl_buffers[cur_slot] {
                    id.get()
                } else {
                    let dmabuf = vk
                        .dmabuf_target(cur_slot)
                        .ok_or_else(|| io::Error::other("missing exported Vulkan DMA-BUF"))?;
                    let drm_fmt = if transparent {
                        DRM_FORMAT_ARGB8888
                    } else {
                        DRM_FORMAT_XRGB8888
                    };
                    let id = self.platform.create_dmabuf_buffer(
                        dmabuf.width,
                        dmabuf.height,
                        drm_fmt,
                        dmabuf.fd,
                        dmabuf.offset,
                        dmabuf.stride,
                        dmabuf.modifier,
                    )?;
                    dmabuf_win.wl_buffers[cur_slot] = NonZeroU32::new(id);
                    id
                };
                self.platform
                    .commit_buffer(window, buf_id, phys_w, phys_h)?;
                dmabuf_win.next_slot = ((cur_slot + 1) % dmabuf_win.wl_buffers.len()) as u8;
                Ok(Some(stats))
            }
            WaylandRenderer::VulkanShm { vk } => {
                if !self.platform.has_free_shm_slot(window) {
                    return Ok(None);
                }
                vk.select_window_surface(window.get(), phys_w, phys_h, scale)?;
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(vk)?;
                }
                let mut stats = None;
                let presented = self
                    .platform
                    .present_shm_with(window, phys_w, phys_h, |dst| {
                        stats = Some(vk.render_and_readback_bgra8_into(display_list, dst)?);
                        Ok(())
                    })?;
                Ok(if presented { stats } else { None })
            }
            WaylandRenderer::Cpu { cpu } => {
                if !self.platform.has_free_shm_slot(window) {
                    return Ok(None);
                }
                cpu.resize(Size::new(phys_w as f32, phys_h as f32), scale);
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(cpu)?;
                }
                let stats = cpu.render(display_list)?;
                let presented =
                    self.platform
                        .present_shm_rgba8(window, phys_w, phys_h, cpu.pixels_rgba8())?;
                Ok(presented.then_some(stats))
            }
        }
    }

    fn wait_events(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        let _ = self.reactor.poll(&mut self.io_events, timeout)?;
        Ok(())
    }
}
