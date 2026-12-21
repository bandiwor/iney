//! Native Windows (Win32) platform backend using raw `extern "system"` FFI (zero external crates).
//!
//! Features:
//! - Per-Monitor DPI Awareness v2 (`WM_DPICHANGED`, crisp fractional scaling).
//! - Client-Side Decorations (`WM_NCCALCSIZE` + `WM_NCHITTEST` + Windows 11 DWM rounded corners & shadow).
//! - Zero-idle-CPU event waiting (`MsgWaitForMultipleObjectsEx` + cross-thread `CreateEventW`/`SetEvent`).
//! - Full pointer/wheel/capture, layout-independent shortcuts + UTF-16 surrogate text input,
//!   IMM32 IME positioning & composition, Unicode `CF_UNICODETEXT` clipboard, OS file drop (`WM_DROPFILES`),
//!   live Windows dark/light/high-contrast/reduced-motion preferences, and GDI software presentation fallback.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iney_math::Size;

use crate::windows::keys::{Utf16SurrogateDecoder, to_wide_null};
use crate::windows::prefs::{query_key_repeat_info, query_system_preferences};
use crate::windows::sys::{
    CS_HREDRAW, CS_OWNDC, CS_VREDRAW, CloseHandle, CreateEventW, DWORD, DestroyWindow,
    DispatchMessageW, GetLastError, GetModuleHandleW, HANDLE, HCURSOR, HINSTANCE, HWND, IDC_ARROW,
    IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
    IDC_WAIT, INFINITE, LoadCursorW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW, SetEvent, TranslateMessage, UINT,
    UnregisterClassW, WAIT_OBJECT_0, WM_QUIT, WNDCLASSEXW, enable_per_monitor_dpi_awareness,
};
use crate::windows::wndproc::wndproc;
use crate::{CursorShape, PlatformEvent, SystemPreferences, WindowId};

const WINDOW_CLASS_NAME: &str = "IneyWin32WindowClass";

struct WakeEvent(HANDLE);

// SAFETY: Win32 Event HANDLEs are explicitly thread-safe for `SetEvent` / `MsgWaitForMultipleObjectsEx`.
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    fn new() -> io::Result<Self> {
        // SAFETY: Auto-reset, initially non-signaled anonymous event.
        let handle = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        if handle.is_null() {
            return Err(last_os_error("CreateEventW"));
        }
        Ok(Self(handle))
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a valid Win32 Event handle owned by `Self`.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is owned exclusively by this `Arc<WakeEvent>`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(super) struct WindowEntry {
    pub(super) hwnd: HWND,
    pub(super) modal_owner: Option<WindowId>,
    pub(super) logical_size: Size,
    pub(super) min_size: iney_math::OptSize,
    pub(super) scale_factor: f32,
    pub(super) client_side_decorations: bool,
    pub(super) cursor_shape: CursorShape,
    pub(super) mouse_tracked: bool,
    pub(super) mouse_capture_count: u32,
    pub(super) configured: bool,
    pub(super) surrogates: Utf16SurrogateDecoder,
}

pub(super) struct SharedState {
    pub(super) start_instant: Instant,
    pub(super) windows: HashMap<WindowId, WindowEntry>,
    pub(super) events: Vec<PlatformEvent>,
    pub(super) preferences: SystemPreferences,
    pub(super) cursors: [HCURSOR; 12],
}

impl SharedState {
    pub(super) fn cursor_handle(&mut self, shape: CursorShape) -> HCURSOR {
        let idx = cursor_index(shape);
        if self.cursors[idx].is_null() {
            let res = cursor_resource(shape);
            // SAFETY: Loading predefined system cursor resource IDs requires `hInstance = null`.
            self.cursors[idx] = unsafe { LoadCursorW(ptr::null_mut(), res) };
        }
        self.cursors[idx]
    }
}

pub(super) struct WindowUserData {
    pub(super) window_id: WindowId,
    pub(super) shared: Rc<RefCell<SharedState>>,
    pub(super) attached: Rc<Cell<bool>>,
}

/// Native Windows (Win32) platform backend powered by raw `extern "system"` FFI.
pub struct Win32Platform {
    pub(super) hinstance: HINSTANCE,
    pub(super) class_name_w: Vec<u16>,
    pub(super) shared: Rc<RefCell<SharedState>>,
    wake_event: Arc<WakeEvent>,
    pub(super) next_window_id: u32,
    key_repeat: (i32, i32),
    pub(super) gdi_bgra_scratch: Vec<u8>,
}

impl std::fmt::Debug for Win32Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.shared.try_borrow().map_or(0, |s| s.windows.len());
        f.debug_struct("Win32Platform")
            .field("window_count", &count)
            .field("key_repeat", &self.key_repeat)
            .finish_non_exhaustive()
    }
}

impl Win32Platform {
    /// Initializes the Win32 platform backend, enabling Per-Monitor DPI v2 awareness and
    /// registering the native window class.
    pub fn new() -> io::Result<Self> {
        // SAFETY: Safe process-wide initialization before creating any windows.
        unsafe {
            enable_per_monitor_dpi_awareness();
        }

        // SAFETY: `GetModuleHandleW(null)` returns current executable `HINSTANCE`.
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        if hinstance.is_null() {
            return Err(last_os_error("GetModuleHandleW"));
        }

        let class_name_w = to_wide_null(WINDOW_CLASS_NAME);
        // SAFETY: Loading standard `IDC_ARROW` cursor.
        let default_cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) };

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as UINT,
            style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: default_cursor,
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name_w.as_ptr(),
            hIconSm: ptr::null_mut(),
        };

        // SAFETY: `wc` is fully initialized with a valid NUL-terminated class name.
        let atom = unsafe { RegisterClassExW(&raw const wc) };
        if atom == 0 {
            // SAFETY: `GetLastError` has no preconditions.
            let err = unsafe { GetLastError() };
            // `ERROR_CLASS_ALREADY_EXISTS` (1410) is harmless if multiple instances run in one process.
            if err != 1410 {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }

        let wake_event = Arc::new(WakeEvent::new()?);
        let preferences = query_system_preferences();
        let key_repeat = query_key_repeat_info();

        let mut cursors = [ptr::null_mut(); 12];
        cursors[cursor_index(CursorShape::Default)] = default_cursor;

        Ok(Self {
            hinstance,
            class_name_w,
            shared: Rc::new(RefCell::new(SharedState {
                start_instant: Instant::now(),
                windows: HashMap::new(),
                events: Vec::with_capacity(64),
                preferences,
                cursors,
            })),
            wake_event,
            next_window_id: 1,
            key_repeat,
            gdi_bgra_scratch: Vec::new(),
        })
    }

    /// Returns a thread-safe wakeup callback that unblocks [`Self::wait_events`] from any
    /// background thread (for `iney_reactive::set_wake_callback` and `iney-runtime` wakers).
    pub fn wake_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let ev = Arc::clone(&self.wake_event);
        Arc::new(move || ev.signal())
    }

    /// Triggers an immediate wakeup of [`Self::wait_events`].
    pub fn signal_wake(&self) {
        self.wake_event.signal();
    }

    /// System keyboard repeat `(rate_hz, delay_ms)`.
    pub const fn key_repeat_info(&self) -> (i32, i32) {
        self.key_repeat
    }

    /// Returns `true` once the native window has completed initial configuration.
    pub fn is_window_configured(&self, window: WindowId) -> bool {
        self.shared
            .borrow()
            .windows
            .get(&window)
            .is_some_and(|w| w.configured)
    }

    /// Current logical viewport size and DPI scale factor for `window`.
    pub fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)> {
        self.shared
            .borrow()
            .windows
            .get(&window)
            .map(|w| (w.logical_size, w.scale_factor))
    }

    /// Pumps all currently queued Win32 messages without blocking and drains translated events.
    pub fn dispatch_events(&mut self, out: &mut Vec<PlatformEvent>) -> io::Result<()> {
        let mut msg = MSG::default();
        // SAFETY: Standard Win32 non-blocking message pump on the window-owning thread.
        unsafe {
            while PeekMessageW(&raw mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    let ids: Vec<WindowId> = self.shared.borrow().windows.keys().copied().collect();
                    let mut st = self.shared.borrow_mut();
                    for id in ids {
                        st.events.push(PlatformEvent::CloseRequested { window: id });
                    }
                    break;
                }
                let _ = TranslateMessage(&raw const msg);
                let _ = DispatchMessageW(&raw const msg);
            }
        }
        out.append(&mut self.shared.borrow_mut().events);
        Ok(())
    }

    /// Sleeps in the Windows kernel (`0.0%` idle CPU) until a Win32 message arrives, a
    /// cross-thread [`Self::wake_callback`] fires, or `timeout` elapses.
    ///
    /// Returns `true` if woken by a cross-thread wake signal.
    pub fn wait_events(&mut self, timeout: Option<Duration>) -> io::Result<bool> {
        if !self.shared.borrow().events.is_empty() {
            return Ok(false);
        }
        let ms = match timeout {
            None => INFINITE,
            Some(d) if d.is_zero() => 0,
            Some(d) => {
                // Round non-zero sub-millisecond timeouts up to 1 ms so pending timers do not
                // busy-spin in `MsgWaitForMultipleObjectsEx(..., 0, ...)`.
                let ceil_ms = d.as_nanos().div_ceil(1_000_000);
                if ceil_ms >= u128::from(INFINITE) {
                    INFINITE - 1
                } else {
                    ceil_ms as DWORD
                }
            }
        };
        let handle = self.wake_event.0;
        // SAFETY: `handle` is a valid Win32 Event handle owned by `self.wake_event`.
        let wait_res = unsafe {
            MsgWaitForMultipleObjectsEx(1, &raw const handle, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if wait_res == DWORD::MAX {
            return Err(last_os_error("MsgWaitForMultipleObjectsEx"));
        }
        Ok(wait_res == WAIT_OBJECT_0)
    }

    pub(super) fn window_hwnd(&self, window: WindowId) -> HWND {
        self.shared
            .borrow()
            .windows
            .get(&window)
            .map_or(ptr::null_mut(), |w| w.hwnd)
    }

    pub(super) fn any_hwnd(&self) -> HWND {
        self.shared
            .borrow()
            .windows
            .values()
            .next()
            .map_or(ptr::null_mut(), |w| w.hwnd)
    }
}

impl Drop for Win32Platform {
    fn drop(&mut self) {
        let hwnds: Vec<HWND> = self
            .shared
            .borrow_mut()
            .windows
            .drain()
            .map(|(_, w)| w.hwnd)
            .collect();
        // SAFETY: Destroy owned windows first (triggers `WM_NCDESTROY` and frees `WindowUserData`),
        // then unregister window class.
        unsafe {
            for hwnd in hwnds {
                if !hwnd.is_null() {
                    let _ = DestroyWindow(hwnd);
                }
            }
            let _ = UnregisterClassW(self.class_name_w.as_ptr(), self.hinstance);
        }
    }
}

const fn cursor_index(shape: CursorShape) -> usize {
    match shape {
        CursorShape::Default => 0,
        CursorShape::Pointer => 1,
        CursorShape::Text => 2,
        CursorShape::Grab => 3,
        CursorShape::Grabbing => 4,
        CursorShape::EwResize => 5,
        CursorShape::NsResize => 6,
        CursorShape::NwseResize => 7,
        CursorShape::NeswResize => 8,
        CursorShape::Move => 9,
        CursorShape::NotAllowed => 10,
        CursorShape::Wait => 11,
    }
}

const fn cursor_resource(shape: CursorShape) -> *const u16 {
    match shape {
        CursorShape::Default => IDC_ARROW,
        CursorShape::Pointer => IDC_HAND,
        CursorShape::Text => IDC_IBEAM,
        CursorShape::Grab | CursorShape::Grabbing | CursorShape::Move => IDC_SIZEALL,
        CursorShape::EwResize => IDC_SIZEWE,
        CursorShape::NsResize => IDC_SIZENS,
        CursorShape::NwseResize => IDC_SIZENWSE,
        CursorShape::NeswResize => IDC_SIZENESW,
        CursorShape::NotAllowed => IDC_NO,
        CursorShape::Wait => IDC_WAIT,
    }
}

pub(super) fn last_os_error(context: &str) -> io::Error {
    // SAFETY: `GetLastError` has no preconditions.
    let code = unsafe { GetLastError() };
    io::Error::other(format!("{context} failed (Win32 error {code})"))
}
