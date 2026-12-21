//! macOS (`AppKit` / Metal / `CAMetalLayer`) platform backend foundation and contract.
//!
//! Tracks multi-window state, Retina scale factors, native `NSMenu` bar bindings, clipboard,
//! and live OS preferences so higher layers (`iney-core`, `iney`) compile and run identically
//! once the Objective-C/AppKit bridge is connected on macOS hosts.

use std::collections::HashMap;
use std::io;
use std::num::NonZeroU32;
use std::ptr::NonNull;

use iney_math::Size;

use crate::os::MenuBar;
use crate::{
    CursorShape, DecorationMode, PlatformBackend, PlatformEvent, RawSurfaceHandle,
    SystemPreferences, WindowConfig, WindowId, WindowKind,
};

#[derive(Debug, Clone)]
struct AppKitWindowRecord {
    title: String,
    logical_size: Size,
    scale_factor: f32,
    kind: WindowKind,
    parent: Option<WindowId>,
    ns_view: Option<NonNull<std::ffi::c_void>>,
}

/// macOS `AppKit` platform host contract with multi-window tracking and native menu-bar storage.
pub struct AppKitPlatform {
    windows: HashMap<WindowId, AppKitWindowRecord>,
    next_window_id: u32,
    menu_bar: Option<MenuBar>,
    preferences: SystemPreferences,
    clipboard: Option<String>,
    events: Vec<PlatformEvent>,
}

impl std::fmt::Debug for AppKitPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppKitPlatform")
            .field("window_count", &self.windows.len())
            .field("has_menu_bar", &self.menu_bar.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for AppKitPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl AppKitPlatform {
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: HashMap::new(),
            next_window_id: 1,
            menu_bar: None,
            preferences: SystemPreferences::default(),
            clipboard: None,
            events: Vec::new(),
        }
    }

    /// Registers the application-wide macOS `NSApp.mainMenu` bar model.
    pub fn set_menu_bar(&mut self, menu_bar: MenuBar) {
        self.menu_bar = Some(menu_bar);
    }

    #[must_use]
    pub const fn menu_bar(&self) -> Option<&MenuBar> {
        self.menu_bar.as_ref()
    }

    /// Registers a native `NSWindow`/`NSView` handle created by an `AppKit` host bridge.
    pub fn attach_ns_window(
        &mut self,
        config: &WindowConfig,
        ns_view: *mut std::ffi::c_void,
        backing_scale_factor: f32,
    ) -> WindowId {
        let raw = self.next_window_id;
        self.next_window_id = self.next_window_id.wrapping_add(1).max(1);
        let id = WindowId(NonZeroU32::new(raw).expect("non-zero window id"));
        let scale = backing_scale_factor.max(1.0);
        self.windows.insert(
            id,
            AppKitWindowRecord {
                title: config.title.clone(),
                logical_size: config.size,
                scale_factor: scale,
                kind: config.kind,
                parent: config.parent,
                ns_view: NonNull::new(ns_view),
            },
        );
        self.events.push(PlatformEvent::DecorationModeChanged {
            window: id,
            mode: if config.prefer_client_decorations {
                DecorationMode::ClientSide
            } else {
                DecorationMode::ServerSide
            },
        });
        self.events.push(PlatformEvent::Resized {
            window: id,
            logical_size: config.size,
            scale_factor: scale,
        });
        self.events.push(PlatformEvent::RedrawRequested {
            window: id,
            present_time_ns: 0,
        });
        id
    }

    pub fn window_kind(&self, window: WindowId) -> Option<(WindowKind, Option<WindowId>)> {
        self.windows.get(&window).map(|w| (w.kind, w.parent))
    }

    pub fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)> {
        self.windows
            .get(&window)
            .map(|w| (w.logical_size, w.scale_factor))
    }

    pub fn destroy_window(&mut self, window: WindowId) {
        self.windows.remove(&window);
    }

    pub fn drain_events(&mut self, out: &mut Vec<PlatformEvent>) {
        out.append(&mut self.events);
    }
}

impl PlatformBackend for AppKitPlatform {
    fn create_window(&mut self, _config: WindowConfig) -> io::Result<WindowId> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AppKit live NSWindow creation is only available on macOS hosts",
        ))
    }

    fn set_title(&mut self, window: WindowId, title: &str) {
        if let Some(w) = self.windows.get_mut(&window) {
            title.clone_into(&mut w.title);
        }
    }

    fn set_cursor(&mut self, _window: WindowId, _shape: CursorShape) {}

    fn request_redraw(&mut self, window: WindowId) {
        if self.windows.contains_key(&window) {
            self.events.push(PlatformEvent::RedrawRequested {
                window,
                present_time_ns: 0,
            });
        }
    }

    fn start_window_drag(&mut self, _window: WindowId) {}

    fn set_clipboard_text(&mut self, text: String) {
        self.clipboard = Some(text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard.clone()
    }

    fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle> {
        self.windows
            .get(&window)
            .and_then(|w| w.ns_view)
            .map(|ns_view| RawSurfaceHandle::AppKit {
                ns_view: ns_view.as_ptr(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_contract_tracks_retina_windows_and_menu_bar() {
        let mut mac = AppKitPlatform::new();
        let cfg = WindowConfig {
            title: String::from("Iney macOS"),
            size: Size::new(960.0, 640.0),
            ..WindowConfig::default()
        };
        let fake_view = 0x5678_usize as *mut std::ffi::c_void;
        let id = mac.attach_ns_window(&cfg, fake_view, 2.0);
        assert_eq!(mac.window_metrics(id), Some((Size::new(960.0, 640.0), 2.0)));
        assert!(matches!(
            mac.surface_handle(id),
            Some(RawSurfaceHandle::AppKit { ns_view }) if ns_view == fake_view
        ));
        mac.set_menu_bar(MenuBar::new());
        assert!(mac.menu_bar().is_some());
        mac.destroy_window(id);
        assert!(mac.window_metrics(id).is_none());
    }
}
