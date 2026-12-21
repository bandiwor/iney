//! Cross-platform windowing, input, IME, clipboard, and OS preferences for `iney`.
//!
//! - **Linux:** pure-Rust Wayland wire protocol (zero `libwayland-client` dependency) + dynamic
//!   `libxkbcommon` + XDG Desktop Portal.
//! - **Windows:** pure-Rust Win32 backend via raw `extern "system"` FFI (Per-Monitor DPI v2, CSD +
//!   Windows 11 DWM, `MsgWaitForMultipleObjectsEx`, IMM32 IME, `CF_UNICODETEXT` clipboard, `WM_DROPFILES`).
//! - **macOS / Android:** clean trait contracts compiled into the crate so upper layers remain
//!   100% OS-agnostic (including mobile lifecycle and safe-area insets).

use std::io;
use std::num::NonZeroU32;
use std::path::PathBuf;

use iney_math::{Edges, Point, Size};

pub mod android;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod macos;
pub mod os;
pub mod windows;

/// Unique non-zero handle to a native OS window (`Option<WindowId>` is 4 bytes via niche optimization).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub NonZeroU32);

impl WindowId {
    #[inline]
    pub const fn new(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

const _: () = {
    assert!(size_of::<WindowId>() == 4);
    assert!(size_of::<Option<WindowId>>() == 4);
    assert!(size_of::<SystemPreferences>() == 8);
};

/// Color scheme requested by the operating system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

/// Primary pointer precision class (drives 24px vs 44px minimum target sizing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PointerKind {
    #[default]
    Fine,
    Coarse,
}

/// Live OS accessibility & visual preferences (synced from XDG Portal / OS settings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SystemPreferences {
    pub color_scheme: ColorScheme,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub text_scale: f32,
    pub pointer_kind: PointerKind,
}

impl Default for SystemPreferences {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::Dark,
            reduced_motion: false,
            high_contrast: false,
            text_scale: 1.0,
            pointer_kind: PointerKind::Fine,
        }
    }
}

/// Window decoration mode negotiated with the compositor / OS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DecorationMode {
    #[default]
    ClientSide,
    ServerSide,
}

/// Standard semantic cursor shapes (maps directly to `wp_cursor_shape_v1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
    EwResize,
    NsResize,
    NwseResize,
    NeswResize,
    Move,
    NotAllowed,
    Wait,
}

/// Semantic role of an OS window (primary top-level, floating utility palette, or modal dialog).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowKind {
    /// Standard top-level application window.
    #[default]
    Normal,
    /// Floating tool / inspector window associated with a parent window (omitted from taskbar on Windows).
    Utility,
    /// Modal dialog window owned by a parent window (disables parent interaction while open on Windows).
    Modal,
}

/// Configuration for creating a new window.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub app_id: String,
    pub size: Size,
    pub min_size: Option<Size>,
    pub prefer_client_decorations: bool,
    pub transparent: bool,
    /// Optional frame-rate cap (`None` = monitor vsync via Wayland `wl_surface::frame`).
    pub max_fps: Option<u32>,
    /// Semantic window role (top-level, utility palette, or modal dialog).
    pub kind: WindowKind,
    /// Optional owner/parent window for child, utility, or modal windows.
    pub parent: Option<WindowId>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: String::from("iney"),
            app_id: String::from("dev.iney.app"),
            size: Size::new(1120.0, 740.0),
            min_size: Some(Size::new(360.0, 480.0)),
            prefer_client_decorations: true,
            transparent: false,
            max_fps: None,
            kind: WindowKind::Normal,
            parent: None,
        }
    }
}

/// Keyboard modifier bitmask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
}

/// Mouse / pointer button identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}

/// Semantic logical key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Character(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Space,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Unknown(u32),
}

/// Input method editor (IME) composition event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeEvent {
    Enabled,
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    Commit(String),
    Disabled,
}

/// Mobile & desktop application lifecycle states (critical for Android surface management).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppLifecycle {
    Active,
    Backgrounded,
    SurfaceLost,
    SurfaceRecreated,
    LowMemory,
}

/// Native surface handles passed into `iney-render` for zero-abstraction swapchain creation.
#[derive(Debug, Clone, Copy)]
pub enum RawSurfaceHandle {
    Wayland {
        display_ptr: *mut std::ffi::c_void,
        surface_ptr: *mut std::ffi::c_void,
    },
    WaylandWire {
        surface_id: u32,
    },
    Win32 {
        hwnd: isize,
        hinstance: isize,
    },
    AppKit {
        ns_view: *mut std::ffi::c_void,
    },
    Android {
        a_native_window: *mut std::ffi::c_void,
    },
    Headless,
}

/// Unified cross-platform window and input event stream.
#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    Resized {
        window: WindowId,
        logical_size: Size,
        scale_factor: f32,
    },
    SafeAreaChanged {
        window: WindowId,
        insets: Edges,
    },
    DecorationModeChanged {
        window: WindowId,
        mode: DecorationMode,
    },
    FocusChanged {
        window: WindowId,
        focused: bool,
    },
    CloseRequested {
        window: WindowId,
    },
    RedrawRequested {
        window: WindowId,
        present_time_ns: u64,
    },
    PointerMoved {
        window: WindowId,
        position: Point,
    },
    PointerLeft {
        window: WindowId,
    },
    PointerButton {
        window: WindowId,
        button: MouseButton,
        pressed: bool,
        position: Point,
    },
    Scroll {
        window: WindowId,
        delta_x: f32,
        delta_y: f32,
        is_discrete: bool,
    },
    Touch {
        window: WindowId,
        id: i32,
        phase: TouchPhase,
        position: Point,
    },
    KeyInput {
        window: WindowId,
        key: Key,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
        text: Option<String>,
    },
    /// Live keyboard modifier state update (emitted on standalone `Ctrl`/`Shift`/`Alt`/`Super`
    /// presses and before wheel/pointer gestures so `Ctrl+Scroll` and `Shift+Click` stay in sync).
    ModifiersChanged {
        window: WindowId,
        modifiers: Modifiers,
    },
    Ime {
        window: WindowId,
        event: ImeEvent,
    },
    /// OS external drag entered the window surface (e.g. Wayland `wl_data_device::enter`).
    FileDragEntered {
        window: WindowId,
        position: Point,
    },
    /// OS external drag moved over the window surface (`wl_data_device::motion`).
    FileDragMoved {
        window: WindowId,
        position: Point,
    },
    /// OS external drag left the window surface without dropping (`wl_data_device::leave`).
    FileDragLeft {
        window: WindowId,
    },
    /// OS external files dropped onto the window surface (`wl_data_device::drop` + `text/uri-list`).
    FilesDropped {
        window: WindowId,
        position: Point,
        paths: Vec<PathBuf>,
    },
    PreferencesChanged(SystemPreferences),
    Lifecycle(AppLifecycle),
}

impl PlatformEvent {
    /// Returns the target [`WindowId`] for window-scoped events, or `None` for global events
    /// (`PreferencesChanged`, `Lifecycle`).
    #[must_use]
    pub const fn window_id(&self) -> Option<WindowId> {
        match *self {
            Self::Resized { window, .. }
            | Self::SafeAreaChanged { window, .. }
            | Self::DecorationModeChanged { window, .. }
            | Self::FocusChanged { window, .. }
            | Self::CloseRequested { window }
            | Self::RedrawRequested { window, .. }
            | Self::PointerMoved { window, .. }
            | Self::PointerLeft { window }
            | Self::PointerButton { window, .. }
            | Self::Scroll { window, .. }
            | Self::Touch { window, .. }
            | Self::KeyInput { window, .. }
            | Self::ModifiersChanged { window, .. }
            | Self::Ime { window, .. }
            | Self::FileDragEntered { window, .. }
            | Self::FileDragMoved { window, .. }
            | Self::FileDragLeft { window }
            | Self::FilesDropped { window, .. } => Some(window),
            Self::PreferencesChanged(_) | Self::Lifecycle(_) => None,
        }
    }
}

/// Parses an RFC 2483 `text/uri-list` payload (used by Wayland/X11/Freedesktop file drops)
/// into decoded local filesystem paths (`file:///path/with%20spaces` -> `/path/with spaces`).
pub fn parse_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let path_part = if let Some(rest) = trimmed.strip_prefix("file://") {
            if rest.starts_with('/') {
                rest
            } else if let Some((authority, _)) = rest.split_once('/') {
                if authority.eq_ignore_ascii_case("localhost") {
                    &rest[authority.len()..]
                } else {
                    continue;
                }
            } else {
                continue;
            }
        } else if trimmed.starts_with('/') {
            trimmed
        } else {
            continue;
        };
        let decoded = percent_decode_utf8(path_part);
        if decoded.starts_with('/') && !decoded.contains('\0') {
            paths.push(PathBuf::from(decoded));
        }
    }
    paths
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0_usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[inline]
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uri_list_decodes_spaces_cyrillic_and_ignores_comments() {
        let raw = "# dragged from Dolphin\r\nfile:///home/user/My%20Docs/%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82.txt\r\nfile://localhost/tmp/a%2Bb.rs\r\nfile://evil-host/etc/passwd\r\nfile://localhost.evil/etc/shadow\r\nfile:///tmp/bad%00name\n\nhttps://ignored.example/x\n";
        let paths = parse_uri_list(raw);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/user/My Docs/привет.txt"),
                PathBuf::from("/tmp/a+b.rs"),
            ]
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

/// Core platform windowing trait implemented per OS backend.
pub trait PlatformBackend {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId>;
    fn set_title(&mut self, window: WindowId, title: &str);
    fn set_cursor(&mut self, window: WindowId, shape: CursorShape);
    fn request_redraw(&mut self, window: WindowId);
    fn start_window_drag(&mut self, window: WindowId);
    fn set_clipboard_text(&mut self, text: String);
    fn clipboard_text(&mut self) -> Option<String>;
    fn preferences(&self) -> SystemPreferences;
    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle>;
}
