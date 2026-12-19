//! Windows (Win32) platform backend stub — contract placeholder for future desktop support.

use std::io;

use crate::{
    CursorShape, PlatformBackend, RawSurfaceHandle, SystemPreferences, WindowConfig, WindowId,
};

#[derive(Debug, Default)]
pub struct Win32Platform;

impl PlatformBackend for Win32Platform {
    fn create_window(&mut self, _config: WindowConfig) -> io::Result<WindowId> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Win32 backend is a contract stub",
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
