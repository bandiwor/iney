//! Native Windows (Win32) platform backend via raw `extern "system"` FFI (zero external crates).
//!
//! - On `target_os = "windows"`: exposes full [`Win32Platform`] implementing [`crate::PlatformBackend`]
//!   plus Win32 window controls, zero-idle `MsgWaitForMultipleObjectsEx`, IMM32 IME, Unicode
//!   clipboard, `WM_DROPFILES` drag-and-drop, Windows 10/11 DWM chrome, and GDI software fallback.
//! - On non-Windows hosts: keeps the portable [`Win32Platform`] stub contract and compiles & tests
//!   the OS-independent [`keys`] translation/scaling layer.

#[cfg(target_os = "windows")]
mod backend;
#[cfg(target_os = "windows")]
mod clipboard;
#[cfg(target_os = "windows")]
mod ime;
#[cfg(target_os = "windows")]
mod input;
pub mod keys;
#[cfg(target_os = "windows")]
mod prefs;
#[cfg(target_os = "windows")]
pub(crate) mod sys;
#[cfg(target_os = "windows")]
mod window_ops;
#[cfg(target_os = "windows")]
mod wndproc;

#[cfg(target_os = "windows")]
pub use backend::Win32Platform;

#[cfg(not(target_os = "windows"))]
mod stub {
    use std::io;

    use crate::{
        CursorShape, PlatformBackend, RawSurfaceHandle, SystemPreferences, WindowConfig, WindowId,
    };

    /// Non-Windows compile-time stub for [`Win32Platform`].
    #[derive(Debug, Default)]
    pub struct Win32Platform;

    impl PlatformBackend for Win32Platform {
        fn create_window(&mut self, _config: WindowConfig) -> io::Result<WindowId> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Win32Platform is only supported on Windows targets",
            ))
        }

        fn set_title(&mut self, _window: WindowId, _title: &str) {}
        fn set_cursor(&mut self, _window: WindowId, _shape: CursorShape) {}
        fn request_redraw(&mut self, _window: WindowId) {}
        fn start_window_drag(&mut self, _window: WindowId) {}
        fn set_clipboard_text(&mut self, _text: String) {}
        fn clipboard_text(&mut self) -> Option<String> {
            None
        }
        fn preferences(&self) -> SystemPreferences {
            SystemPreferences::default()
        }
        fn surface_handle(&self, _window: WindowId) -> Option<RawSurfaceHandle> {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub::Win32Platform;
