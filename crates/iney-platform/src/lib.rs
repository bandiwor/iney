//! Cross-platform windowing, input, IME, clipboard, and OS preferences for `iney`.
//!
//! - **Linux:** pure-Rust Wayland wire protocol (zero `libwayland-client` dependency) + dynamic
//!   `libxkbcommon` + XDG Desktop Portal.
//! - **Windows / macOS / Android:** clean trait contracts compiled into the crate so upper layers
//!   remain 100% OS-agnostic (including mobile lifecycle and safe-area insets).

use std::io;
use std::num::NonZeroU32;

use iney_math::{Edges, Point, Size};

pub mod android;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod macos;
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
        }
    }
}

/// Keyboard modifier bitmask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
    Ime {
        window: WindowId,
        event: ImeEvent,
    },
    PreferencesChanged(SystemPreferences),
    Lifecycle(AppLifecycle),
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
