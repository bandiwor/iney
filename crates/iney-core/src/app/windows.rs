//! Windows Win32 live desktop host (`Win32Platform` + `MsgWaitForMultipleObjectsEx` +
//! shared-device Vulkan 1.3+ `VK_KHR_win32_surface` swapchain with automatic GDI/CPU fallback).

#![cfg(target_os = "windows")]

use std::collections::HashSet;
use std::io;
use std::time::Duration;

use iney_math::{Rect, Size};
use iney_platform::windows::Win32Platform;
use iney_platform::{
    CursorShape, PlatformBackend, PlatformEvent, RawSurfaceHandle, SystemPreferences, WindowConfig,
    WindowId,
};
use iney_reactive::set_wake_callback;
use iney_render::{CpuRenderer, DisplayList, FrameStats, RenderBackend, VulkanRenderer};
use iney_runtime::{WakerHandle, attach_local_reactor_waker};
use iney_text::TextEngine;

use super::runner::{DesktopHost, LoopCleanupGuard};
use crate::NodeId;

enum Win32Renderer {
    VulkanSwapchain {
        vk: VulkanRenderer,
        attached_windows: HashSet<WindowId>,
        bgra_fallback: Vec<u8>,
    },
    VulkanGdi {
        vk: VulkanRenderer,
        bgra_scratch: Vec<u8>,
    },
    CpuGdi {
        cpu: CpuRenderer,
    },
}

impl Win32Renderer {
    fn name(&self) -> &'static str {
        match self {
            Self::VulkanSwapchain { .. } => "Vulkan 1.3+ Win32 Swapchain",
            Self::VulkanGdi { .. } => "Vulkan 1.3+ Win32 GDI",
            Self::CpuGdi { .. } => "CPU Win32 GDI",
        }
    }
}

pub(crate) struct Win32Host {
    platform: Win32Platform,
    renderer: Win32Renderer,
    _cleanup: LoopCleanupGuard,
}

impl Win32Host {
    pub(crate) fn new(initial_config: &WindowConfig) -> io::Result<Self> {
        let platform = Win32Platform::new()?;
        let wake_cb = platform.wake_callback();
        attach_local_reactor_waker(Some(WakerHandle::from_callback(wake_cb.clone())));
        set_wake_callback(Some(wake_cb));
        let cleanup = LoopCleanupGuard;

        let force_cpu = std::env::var("INEY_BACKEND")
            .is_ok_and(|v| v.eq_ignore_ascii_case("cpu") || v.eq_ignore_ascii_case("gdi"));
        let phys_w = initial_config.size.width.round().max(1.0) as u32;
        let phys_h = initial_config.size.height.round().max(1.0) as u32;

        let renderer = if force_cpu {
            Win32Renderer::CpuGdi {
                cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
            }
        } else {
            match VulkanRenderer::new_for_win32_window(phys_w, phys_h, 1.0) {
                Ok(vk) if vk.supports_win32_swapchain() => Win32Renderer::VulkanSwapchain {
                    vk,
                    attached_windows: HashSet::new(),
                    bgra_fallback: Vec::new(),
                },
                Ok(vk) => Win32Renderer::VulkanGdi {
                    vk,
                    bgra_scratch: Vec::new(),
                },
                Err(_) => Win32Renderer::CpuGdi {
                    cpu: CpuRenderer::new(phys_w, phys_h, 1.0),
                },
            }
        };

        Ok(Self {
            platform,
            renderer,
            _cleanup: cleanup,
        })
    }

    fn try_attach_swapchain(&mut self, window: WindowId, width: u32, height: u32) {
        let Win32Renderer::VulkanSwapchain {
            vk,
            attached_windows,
            ..
        } = &mut self.renderer
        else {
            return;
        };
        if attached_windows.contains(&window) {
            return;
        }
        if let Some(RawSurfaceHandle::Win32 { hwnd, hinstance }) =
            self.platform.surface_handle(window)
            && vk
                .attach_win32_surface(window.get(), hinstance, hwnd, width, height)
                .is_ok()
        {
            attached_windows.insert(window);
        }
    }
}

impl DesktopHost for Win32Host {
    fn preferences(&self) -> SystemPreferences {
        self.platform.preferences()
    }

    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        let id = self.platform.create_window(config)?;
        if let Some((logical, scale)) = self.platform.window_metrics(id) {
            let pw = (logical.width * scale).round().max(1.0) as u32;
            let ph = (logical.height * scale).round().max(1.0) as u32;
            self.try_attach_swapchain(id, pw, ph);
        }
        Ok(id)
    }

    fn destroy_window(&mut self, window: WindowId) {
        match &mut self.renderer {
            Win32Renderer::VulkanSwapchain {
                vk,
                attached_windows,
                ..
            } => {
                if attached_windows.remove(&window) {
                    vk.detach_win32_surface(window.get());
                }
                vk.release_window_surface(window.get());
            }
            Win32Renderer::VulkanGdi { vk, .. } => {
                vk.release_window_surface(window.get());
            }
            Win32Renderer::CpuGdi { .. } => {}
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

    fn set_ime_state(&mut self, window: WindowId, active: bool, cursor_rect: Option<Rect>) {
        self.platform.set_ime_state(window, active, cursor_rect);
    }

    fn is_window_configured(&self, window: WindowId) -> bool {
        self.platform.is_window_configured(window)
    }

    fn is_frame_ready(&self, _window: WindowId) -> bool {
        true
    }

    fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)> {
        self.platform.window_metrics(window)
    }

    fn key_repeat_info(&self) -> (i32, i32) {
        self.platform.key_repeat_info()
    }

    fn needs_client_key_repeat(&self) -> bool {
        false
    }

    fn set_clipboard_text(&mut self, text: String) {
        self.platform.set_clipboard_text(text);
    }

    fn begin_clipboard_paste(
        &mut self,
        _window: WindowId,
        _target_node: Option<NodeId>,
    ) -> Option<String> {
        self.platform.clipboard_text()
    }

    fn poll_async_paste(&mut self) -> Option<(WindowId, Option<NodeId>, String)> {
        None
    }

    fn pending_paste_timeout(&self) -> Option<Duration> {
        None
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
        _transparent: bool,
        text_engine: &mut TextEngine,
        display_list: &DisplayList,
    ) -> io::Result<Option<FrameStats>> {
        self.try_attach_swapchain(window, phys_w, phys_h);

        match &mut self.renderer {
            Win32Renderer::VulkanSwapchain {
                vk,
                attached_windows,
                bgra_fallback,
            } => {
                vk.select_window_surface(window.get(), phys_w, phys_h, scale)?;
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(vk)?;
                }
                if attached_windows.contains(&window) {
                    if let Ok(stats) = vk.present_to_win32_surface(
                        window.get(),
                        phys_w,
                        phys_h,
                        scale,
                        display_list,
                    ) {
                        return Ok(Some(stats));
                    }
                    // Swapchain lost or unsupported on this HWND — detach & fall back to GDI!
                    vk.detach_win32_surface(window.get());
                    attached_windows.remove(&window);
                }
                let stats = vk.render(display_list)?;
                let byte_len = (phys_w as usize)
                    .saturating_mul(phys_h as usize)
                    .saturating_mul(4);
                bgra_fallback.resize(byte_len, 0);
                vk.readback_bgra8_into(bgra_fallback)?;
                self.platform
                    .present_bgra8_gdi(window, phys_w, phys_h, bgra_fallback)?;
                Ok(Some(stats))
            }
            Win32Renderer::VulkanGdi { vk, bgra_scratch } => {
                vk.select_window_surface(window.get(), phys_w, phys_h, scale)?;
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(vk)?;
                }
                let stats = vk.render(display_list)?;
                let byte_len = (phys_w as usize)
                    .saturating_mul(phys_h as usize)
                    .saturating_mul(4);
                bgra_scratch.resize(byte_len, 0);
                vk.readback_bgra8_into(bgra_scratch)?;
                self.platform
                    .present_bgra8_gdi(window, phys_w, phys_h, bgra_scratch)?;
                Ok(Some(stats))
            }
            Win32Renderer::CpuGdi { cpu } => {
                cpu.resize(Size::new(phys_w as f32, phys_h as f32), scale);
                if display_list.has_textured_quads() {
                    text_engine.try_sync_atlases(cpu)?;
                }
                let stats = cpu.render(display_list)?;
                self.platform
                    .present_rgba8_gdi(window, phys_w, phys_h, cpu.pixels_rgba8())?;
                Ok(Some(stats))
            }
        }
    }

    fn wait_events(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        let _ = self.platform.wait_events(timeout)?;
        Ok(())
    }
}
