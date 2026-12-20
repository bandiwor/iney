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
use std::ffi::c_void;
use std::io;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iney_math::{Point, Rect, Size};

use crate::windows::clipboard::{get_clipboard_text, set_clipboard_text};
use crate::windows::ime::{read_composition, set_ime_anchor};
use crate::windows::keys::{
    Utf16SurrogateDecoder, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE, dpi_to_scale,
    edges_to_wmsz, horizontal_wheel_to_scroll, to_wide_null, vertical_wheel_to_scroll, vk_to_key,
};
use crate::windows::prefs::{apply_dwm_chrome, query_key_repeat_info, query_system_preferences};
use crate::windows::sys::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CREATESTRUCTW, CS_HREDRAW, CS_OWNDC,
    CS_VREDRAW, CW_USEDEFAULT, CloseHandle, CreateEventW, CreateWindowExW, DIB_RGB_COLORS, DWORD,
    DefWindowProcW, DestroyWindow, DispatchMessageW, DragAcceptFiles, DragFinish, DragQueryFileW,
    DragQueryPoint, EnableWindow, EndPaint, GWLP_USERDATA, GetClientRect, GetDC, GetKeyState,
    GetLastError, GetModuleHandleW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HANDLE,
    HCURSOR, HDROP, HINSTANCE, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_NO,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT, INFINITE,
    InvalidateRect, IsZoomed, LPARAM, LRESULT, LoadCursorW, MINMAXINFO, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, NCCALCSIZE_PARAMS, PAINTSTRUCT, PM_REMOVE, POINT, PeekMessageW,
    QS_ALLINPUT, RECT, RegisterClassExW, ReleaseCapture, ReleaseDC, SC_SIZE, SIZE_MINIMIZED,
    SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    ScreenToClient, SendMessageW, SetCapture, SetCursor, SetDIBitsToDevice, SetEvent,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, TranslateMessage, UINT, UnregisterClassW, UpdateWindow,
    WAIT_OBJECT_0, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSELEAVE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE,
    WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_THEMECHANGED, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSEXW, WPARAM,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_OVERLAPPEDWINDOW, XBUTTON1, adjust_window_rect_for_dpi, enable_per_monitor_dpi_awareness,
    get_dpi_for_window, get_x_lparam, get_y_lparam, hiword, loword,
};
use crate::{
    ColorScheme, CursorShape, DecorationMode, ImeEvent, Key, Modifiers, MouseButton,
    PlatformBackend, PlatformEvent, RawSurfaceHandle, SystemPreferences, WindowConfig, WindowId,
    WindowKind,
};

const WINDOW_CLASS_NAME: &str = "IneyWin32WindowClass";
const CSD_RESIZE_BORDER_LOGICAL: f32 = 6.0;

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

struct WindowEntry {
    hwnd: HWND,
    modal_owner: Option<WindowId>,
    logical_size: Size,
    min_size: Option<Size>,
    scale_factor: f32,
    client_side_decorations: bool,
    cursor_shape: CursorShape,
    mouse_tracked: bool,
    mouse_capture_count: u32,
    configured: bool,
    surrogates: Utf16SurrogateDecoder,
}

struct SharedState {
    start_instant: Instant,
    windows: HashMap<WindowId, WindowEntry>,
    events: Vec<PlatformEvent>,
    preferences: SystemPreferences,
    cursors: [HCURSOR; 12],
}

impl SharedState {
    fn cursor_handle(&mut self, shape: CursorShape) -> HCURSOR {
        let idx = cursor_index(shape);
        if self.cursors[idx].is_null() {
            let res = cursor_resource(shape);
            // SAFETY: Loading predefined system cursor resource IDs requires `hInstance = null`.
            self.cursors[idx] = unsafe { LoadCursorW(ptr::null_mut(), res) };
        }
        self.cursors[idx]
    }
}

struct WindowUserData {
    window_id: WindowId,
    shared: Rc<RefCell<SharedState>>,
    attached: Rc<Cell<bool>>,
}

/// Native Windows (Win32) platform backend powered by raw `extern "system"` FFI.
pub struct Win32Platform {
    hinstance: HINSTANCE,
    class_name_w: Vec<u16>,
    shared: Rc<RefCell<SharedState>>,
    wake_event: Arc<WakeEvent>,
    next_window_id: u32,
    key_repeat: (i32, i32),
    gdi_bgra_scratch: Vec<u8>,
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
            Some(d) => {
                let raw = d.as_millis();
                if raw >= u128::from(INFINITE) {
                    INFINITE - 1
                } else {
                    raw as DWORD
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

    /// Maximizes or restores `window`.
    pub fn set_maximized(&mut self, window: WindowId, maximized: bool) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            let cmd = if maximized { SW_MAXIMIZE } else { SW_RESTORE };
            // SAFETY: `hwnd` is a valid window owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, cmd);
            }
        }
    }

    /// Minimizes `window` to the Windows taskbar.
    pub fn set_minimized(&mut self, window: WindowId) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: `hwnd` is a valid window owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    }

    /// Initiates native interactive edge resize for CSD borders (`edges` uses `xdg_toplevel` bitmask).
    pub fn start_window_resize(&mut self, window: WindowId, edges: u32) {
        let Some(wmsz) = edges_to_wmsz(edges) else {
            return;
        };
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: `ReleaseCapture` + `WM_SYSCOMMAND(SC_SIZE | wmsz)` is standard Win32 CSD resize.
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_SYSCOMMAND, SC_SIZE | wmsz, 0);
            }
        }
    }

    /// Updates native IMM32 IME composition/candidate anchor box for `window`.
    pub fn set_ime_state(&mut self, window: WindowId, active: bool, cursor_rect: Option<Rect>) {
        let target = self
            .shared
            .borrow()
            .windows
            .get(&window)
            .map(|w| (w.hwnd, w.scale_factor));
        if let Some((hwnd, scale)) = target {
            set_ime_anchor(hwnd, active, cursor_rect, scale);
        }
    }

    /// Destroys the native Win32 window and removes it from tracking.
    pub fn destroy_window(&mut self, window: WindowId) {
        let removed = self.shared.borrow_mut().windows.remove(&window);
        if let Some(entry) = removed {
            if let Some(owner_id) = entry.modal_owner {
                let owner_hwnd = self.window_hwnd(owner_id);
                if !owner_hwnd.is_null() {
                    // SAFETY: re-enabling and focusing owner window when its modal dialog closes.
                    unsafe {
                        let _ = EnableWindow(owner_hwnd, 1);
                        let _ = SetForegroundWindow(owner_hwnd);
                    }
                }
            }
            if !entry.hwnd.is_null() {
                // SAFETY: `hwnd` belongs to this thread; `WM_NCDESTROY` cleans up `WindowUserData`.
                unsafe {
                    let _ = DestroyWindow(entry.hwnd);
                }
            }
        }
    }

    /// Presents an RGBA8 software frame directly onto `window` via GDI `SetDIBitsToDevice`
    /// (zero-dependency CPU fallback when Vulkan is unavailable).
    pub fn present_rgba8_gdi(
        &mut self,
        window: WindowId,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> io::Result<()> {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || rgba.len() < expected {
            return Ok(());
        }
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown WindowId"));
        }

        // Convert RGBA8 -> BGRA8 into a reusable scratch buffer (top-down DIB via negative `biHeight`).
        self.gdi_bgra_scratch.resize(expected, 0);
        for (src, dst) in rgba[..expected]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.gdi_bgra_scratch.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as DWORD,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down scanline order
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };

        // SAFETY: `hdc` obtained via `GetDC` is always released via `ReleaseDC`; `gdi_bgra_scratch`
        // holds exactly `width * height * 4` bytes matching `bmi`.
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc.is_null() {
                return Err(last_os_error("GetDC"));
            }
            let _ = SetDIBitsToDevice(
                hdc,
                0,
                0,
                width,
                height,
                0,
                0,
                0,
                height,
                self.gdi_bgra_scratch.as_ptr().cast::<c_void>(),
                &raw const bmi,
                DIB_RGB_COLORS,
            );
            let _ = ReleaseDC(hwnd, hdc);
        }
        Ok(())
    }

    /// Presents a premultiplied/straight BGRA8 frame directly onto `window` via GDI without
    /// channel-swapping overhead.
    pub fn present_bgra8_gdi(
        &self,
        window: WindowId,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> io::Result<()> {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || bgra.len() < expected {
            return Ok(());
        }
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown WindowId"));
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as DWORD,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        // SAFETY: `hdc` is always released; `bgra` has at least `width * height * 4` bytes.
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc.is_null() {
                return Err(last_os_error("GetDC"));
            }
            let _ = SetDIBitsToDevice(
                hdc,
                0,
                0,
                width,
                height,
                0,
                0,
                0,
                height,
                bgra.as_ptr().cast::<c_void>(),
                &raw const bmi,
                DIB_RGB_COLORS,
            );
            let _ = ReleaseDC(hwnd, hdc);
        }
        Ok(())
    }

    fn window_hwnd(&self, window: WindowId) -> HWND {
        self.shared
            .borrow()
            .windows
            .get(&window)
            .map_or(ptr::null_mut(), |w| w.hwnd)
    }

    fn any_hwnd(&self) -> HWND {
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

impl PlatformBackend for Win32Platform {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        let raw_id = self.next_window_id;
        self.next_window_id = self.next_window_id.wrapping_add(1).max(1);
        let window_id = WindowId(NonZeroU32::new(raw_id).expect("non-zero window id"));

        let csd = config.prefer_client_decorations;
        let owner_hwnd = config
            .parent
            .map_or(ptr::null_mut(), |p| self.window_hwnd(p));
        let modal_owner = if config.kind == WindowKind::Modal && !owner_hwnd.is_null() {
            config.parent
        } else {
            None
        };
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        let ex_style = match config.kind {
            WindowKind::Normal => WS_EX_APPWINDOW | WS_EX_ACCEPTFILES,
            WindowKind::Utility | WindowKind::Modal => WS_EX_TOOLWINDOW | WS_EX_ACCEPTFILES,
        };
        let title_w = to_wide_null(&config.title);

        let mut frame_rect = RECT {
            left: 0,
            top: 0,
            right: config.size.width.round().max(1.0) as i32,
            bottom: config.size.height.round().max(1.0) as i32,
        };
        if !csd {
            // SAFETY: Adjusts desired client size to include standard Win32 titlebar/borders.
            unsafe {
                adjust_window_rect_for_dpi(
                    &mut frame_rect,
                    style,
                    ex_style,
                    crate::windows::keys::USER_DEFAULT_SCREEN_DPI,
                );
            }
        }
        let init_w = (frame_rect.right - frame_rect.left).max(1);
        let init_h = (frame_rect.bottom - frame_rect.top).max(1);

        // Pre-insert window entry with placeholder HWND so `WM_NCCALCSIZE` / `WM_GETMINMAXINFO`
        // during `CreateWindowExW` immediately see `csd` and `min_size`!
        {
            let mut st = self.shared.borrow_mut();
            st.windows.insert(
                window_id,
                WindowEntry {
                    hwnd: ptr::null_mut(),
                    modal_owner,
                    logical_size: config.size,
                    min_size: config.min_size,
                    scale_factor: 1.0,
                    client_side_decorations: csd,
                    cursor_shape: CursorShape::Default,
                    mouse_tracked: false,
                    mouse_capture_count: 0,
                    configured: false,
                    surrogates: Utf16SurrogateDecoder::default(),
                },
            );
        }

        let attached = Rc::new(Cell::new(false));
        let user_data = Box::new(WindowUserData {
            window_id,
            shared: Rc::clone(&self.shared),
            attached: Rc::clone(&attached),
        });
        let user_data_ptr = Box::into_raw(user_data);

        // SAFETY: All pointers are valid; `user_data_ptr` ownership transfers to `GWLP_USERDATA`
        // inside `WM_NCCREATE` and is reclaimed in `WM_NCDESTROY` (or below if creation fails early).
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                self.class_name_w.as_ptr(),
                title_w.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                init_w,
                init_h,
                owner_hwnd,
                ptr::null_mut(),
                self.hinstance,
                user_data_ptr.cast::<c_void>(),
            )
        };

        if hwnd.is_null() {
            self.shared.borrow_mut().windows.remove(&window_id);
            if !attached.get() {
                // SAFETY: `WM_NCCREATE` never ran, so `user_data_ptr` was never attached/freed.
                unsafe {
                    drop(Box::from_raw(user_data_ptr));
                }
            }
            return Err(last_os_error("CreateWindowExW"));
        }

        // Query actual per-monitor DPI and adjust initial physical window size if > 96 DPI.
        // SAFETY: `hwnd` is a newly created valid window handle.
        let dpi = unsafe { get_dpi_for_window(hwnd) };
        let scale = dpi_to_scale(dpi);
        let dark_mode = self.shared.borrow().preferences.color_scheme == ColorScheme::Dark;

        // SAFETY: Valid `hwnd`; applies DWM dark mode, Win11 rounded corners, and CSD shadow frame.
        unsafe {
            DragAcceptFiles(hwnd, 1);
            apply_dwm_chrome(hwnd, dark_mode, csd);
        }

        if (scale - 1.0).abs() > 0.01 {
            let mut scaled = RECT {
                left: 0,
                top: 0,
                right: (config.size.width * scale).round().max(1.0) as i32,
                bottom: (config.size.height * scale).round().max(1.0) as i32,
            };
            if !csd {
                // SAFETY: Computes DPI-scaled outer frame dimensions.
                unsafe {
                    adjust_window_rect_for_dpi(&mut scaled, style, ex_style, dpi);
                }
            }
            let sw = (scaled.right - scaled.left).max(1);
            let sh = (scaled.bottom - scaled.top).max(1);
            // SAFETY: Resizes window to match logical `config.size` at actual monitor DPI.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    sw,
                    sh,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        } else if csd {
            // Trigger `WM_NCCALCSIZE` once after DWM frame extension so non-client area recalculates cleanly.
            // SAFETY: Valid `hwnd`.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }

        // Read actual resulting client size after DPI & frame adjustment.
        let mut client_rect = RECT::default();
        // SAFETY: Valid `hwnd`.
        unsafe {
            let _ = GetClientRect(hwnd, &raw mut client_rect);
        }
        let logical_w = ((client_rect.right - client_rect.left).max(1) as f32) / scale;
        let logical_h = ((client_rect.bottom - client_rect.top).max(1) as f32) / scale;
        let logical_size = Size::new(logical_w, logical_h);

        {
            let mut st = self.shared.borrow_mut();
            if let Some(win) = st.windows.get_mut(&window_id) {
                win.hwnd = hwnd;
                win.scale_factor = scale;
                win.logical_size = logical_size;
                win.configured = true;
            }
            let mode = if csd {
                DecorationMode::ClientSide
            } else {
                DecorationMode::ServerSide
            };
            st.events.push(PlatformEvent::DecorationModeChanged {
                window: window_id,
                mode,
            });
            st.events.push(PlatformEvent::Resized {
                window: window_id,
                logical_size,
                scale_factor: scale,
            });
            let present_time_ns = st.start_instant.elapsed().as_nanos() as u64;
            st.events.push(PlatformEvent::RedrawRequested {
                window: window_id,
                present_time_ns,
            });
        }

        // SAFETY: Reveal the configured window cleanly (and disable owner when modal).
        unsafe {
            if modal_owner.is_some() && !owner_hwnd.is_null() {
                let _ = EnableWindow(owner_hwnd, 0);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = UpdateWindow(hwnd);
        }

        Ok(window_id)
    }

    fn set_title(&mut self, window: WindowId, title: &str) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            let wide = to_wide_null(title);
            // SAFETY: `wide` is NUL-terminated UTF-16 and `hwnd` is valid.
            unsafe {
                let _ = SetWindowTextW(hwnd, wide.as_ptr());
            }
        }
    }

    fn set_cursor(&mut self, window: WindowId, shape: CursorShape) {
        let cursor = {
            let mut st = self.shared.borrow_mut();
            let changed = st.windows.get_mut(&window).is_some_and(|w| {
                if w.cursor_shape == shape {
                    false
                } else {
                    w.cursor_shape = shape;
                    true
                }
            });
            if !changed {
                return;
            }
            st.cursor_handle(shape)
        };
        if !cursor.is_null() {
            // SAFETY: Valid system `HCURSOR`.
            unsafe {
                let _ = SetCursor(cursor);
            }
        }
    }

    fn request_redraw(&mut self, window: WindowId) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: Marks entire client area dirty without erasing background.
            unsafe {
                let _ = InvalidateRect(hwnd, ptr::null(), 0);
            }
        }
    }

    fn start_window_drag(&mut self, window: WindowId) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: Standard Win32 interactive CSD titlebar drag sequence.
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            }
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
        set_clipboard_text(self.any_hwnd(), &text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        get_clipboard_text(self.any_hwnd())
    }

    fn preferences(&self) -> SystemPreferences {
        self.shared.borrow().preferences
    }

    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle> {
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            None
        } else {
            Some(RawSurfaceHandle::Win32 {
                hwnd: hwnd as isize,
                hinstance: self.hinstance as isize,
            })
        }
    }
}

// =========================================================================
// Win32 Window Procedure (`wndproc`)
// =========================================================================

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam as *const CREATESTRUCTW;
        if !cs.is_null() {
            let user_ptr = unsafe { (*cs).lpCreateParams }.cast::<WindowUserData>();
            if !user_ptr.is_null() {
                unsafe {
                    (*user_ptr).attached.set(true);
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, user_ptr as isize);
                }
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let raw_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowUserData;
    if raw_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if msg == WM_NCDESTROY {
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(raw_ptr);
            if let Ok(mut st) = boxed.shared.try_borrow_mut() {
                st.windows.remove(&boxed.window_id);
            }
            drop(boxed);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: `raw_ptr` remains valid until `WM_NCDESTROY` above.
    let (window_id, shared) = unsafe { ((*raw_ptr).window_id, Rc::clone(&(*raw_ptr).shared)) };

    match msg {
        WM_ERASEBKGND => 1,

        WM_NCCALCSIZE if wparam != 0 => {
            let csd = shared
                .try_borrow()
                .ok()
                .and_then(|st| {
                    st.windows
                        .get(&window_id)
                        .map(|w| w.client_side_decorations)
                })
                .unwrap_or(false);
            if !csd {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            if unsafe { IsZoomed(hwnd) } != 0 {
                let params = lparam as *mut NCCALCSIZE_PARAMS;
                if !params.is_null() {
                    let pad = unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
                    let fx = unsafe { GetSystemMetrics(SM_CXSIZEFRAME) } + pad;
                    let fy = unsafe { GetSystemMetrics(SM_CYSIZEFRAME) } + pad;
                    unsafe {
                        (*params).rgrc[0].left += fx;
                        (*params).rgrc[0].right -= fx;
                        (*params).rgrc[0].top += fy;
                        (*params).rgrc[0].bottom -= fy;
                    }
                }
            }
            0
        }

        WM_NCHITTEST => {
            let (csd, scale) = shared
                .try_borrow()
                .ok()
                .and_then(|st| {
                    st.windows
                        .get(&window_id)
                        .map(|w| (w.client_side_decorations, w.scale_factor))
                })
                .unwrap_or((false, 1.0));
            if !csd {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            if unsafe { IsZoomed(hwnd) } != 0 {
                return HTCLIENT;
            }
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(hwnd, &raw mut wr) } == 0 {
                return HTCLIENT;
            }
            let x = get_x_lparam(lparam);
            let y = get_y_lparam(lparam);
            let border = (CSD_RESIZE_BORDER_LOGICAL * scale).round().max(4.0) as i32;
            let on_left = x < wr.left + border;
            let on_right = x >= wr.right - border;
            let on_top = y < wr.top + border;
            let on_bottom = y >= wr.bottom - border;
            match (on_left, on_right, on_top, on_bottom) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, _, _, _) => HTLEFT,
                (_, true, _, _) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => HTCLIENT,
            }
        }

        WM_GETMINMAXINFO => {
            let mmi = lparam as *mut MINMAXINFO;
            if !mmi.is_null()
                && let Ok(st) = shared.try_borrow()
                && let Some(win) = st.windows.get(&window_id)
                && let Some(min_sz) = win.min_size
            {
                let s = win.scale_factor.max(0.5);
                unsafe {
                    (*mmi).ptMinTrackSize.x = (min_sz.width * s).round().max(1.0) as i32;
                    (*mmi).ptMinTrackSize.y = (min_sz.height * s).round().max(1.0) as i32;
                }
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DPICHANGED => {
            let new_dpi = u32::from(hiword(wparam));
            let new_scale = dpi_to_scale(new_dpi);
            if let Ok(mut st) = shared.try_borrow_mut()
                && let Some(win) = st.windows.get_mut(&window_id)
            {
                win.scale_factor = new_scale;
            }
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                let r = unsafe { *suggested };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        r.left,
                        r.top,
                        (r.right - r.left).max(1),
                        (r.bottom - r.top).max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            emit_current_size(hwnd, window_id, &shared);
            0
        }

        WM_SIZE => {
            if wparam != SIZE_MINIMIZED {
                let pw = f32::from(loword(lparam as usize)).max(1.0);
                let ph = f32::from(hiword(lparam as usize)).max(1.0);
                if let Ok(mut st) = shared.try_borrow_mut()
                    && let Some(win) = st.windows.get_mut(&window_id)
                {
                    let scale = win.scale_factor.max(0.5);
                    let logical_size = Size::new(pw / scale, ph / scale);
                    win.logical_size = logical_size;
                    win.configured = true;
                    st.events.push(PlatformEvent::Resized {
                        window: window_id,
                        logical_size,
                        scale_factor: scale,
                    });
                }
            }
            0
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT {
                hdc: ptr::null_mut(),
                fErase: 0,
                rcPaint: RECT::default(),
                fRestore: 0,
                fIncUpdate: 0,
                rgbReserved: [0; 32],
            };
            unsafe {
                let _ = BeginPaint(hwnd, &raw mut ps);
                let _ = EndPaint(hwnd, &raw const ps);
            }
            if let Ok(mut st) = shared.try_borrow_mut() {
                let ts = st.start_instant.elapsed().as_nanos() as u64;
                st.events.push(PlatformEvent::RedrawRequested {
                    window: window_id,
                    present_time_ns: ts,
                });
            }
            0
        }

        WM_CLOSE => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events
                    .push(PlatformEvent::CloseRequested { window: window_id });
            }
            0
        }

        WM_DESTROY => 0,

        WM_SETFOCUS => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::FocusChanged {
                    window: window_id,
                    focused: true,
                });
            }
            0
        }

        WM_KILLFOCUS => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                if let Some(win) = st.windows.get_mut(&window_id) {
                    win.surrogates.reset();
                    win.mouse_capture_count = 0;
                }
                st.events.push(PlatformEvent::FocusChanged {
                    window: window_id,
                    focused: false,
                });
            }
            0
        }

        WM_SETCURSOR => {
            if isize::from(loword(lparam as usize) as i16) == HTCLIENT {
                let hcur = shared.try_borrow_mut().ok().and_then(|mut st| {
                    let shape = st.windows.get(&window_id)?.cursor_shape;
                    Some(st.cursor_handle(shape))
                });
                if let Some(hcur) = hcur
                    && !hcur.is_null()
                {
                    unsafe {
                        let _ = SetCursor(hcur);
                    }
                    return 1;
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE => {
            let need_track = if let Ok(mut st) = shared.try_borrow_mut() {
                let (pos, track) = if let Some(win) = st.windows.get_mut(&window_id) {
                    let s = win.scale_factor.max(0.5);
                    let pos = Point::new(
                        (get_x_lparam(lparam) as f32) / s,
                        (get_y_lparam(lparam) as f32) / s,
                    );
                    let track = !win.mouse_tracked;
                    win.mouse_tracked = true;
                    (Some(pos), track)
                } else {
                    (None, false)
                };
                if let Some(position) = pos {
                    st.events.push(PlatformEvent::PointerMoved {
                        window: window_id,
                        position,
                    });
                }
                track
            } else {
                false
            };
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as DWORD,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&raw mut tme);
                }
            }
            0
        }

        WM_MOUSELEAVE => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                if let Some(win) = st.windows.get_mut(&window_id) {
                    win.mouse_tracked = false;
                }
                st.events
                    .push(PlatformEvent::PointerLeft { window: window_id });
            }
            0
        }

        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            let button = mouse_button_from_msg(msg, wparam);
            handle_mouse_button(hwnd, window_id, &shared, button, true, lparam);
            0
        }

        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            let button = mouse_button_from_msg(msg, wparam);
            handle_mouse_button(hwnd, window_id, &shared, button, false, lparam);
            0
        }

        WM_MOUSEWHEEL => {
            let delta = hiword(wparam) as i16;
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Scroll {
                    window: window_id,
                    delta_x: 0.0,
                    delta_y: vertical_wheel_to_scroll(delta),
                    is_discrete: true,
                });
            }
            0
        }

        WM_MOUSEHWHEEL => {
            let delta = hiword(wparam) as i16;
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Scroll {
                    window: window_id,
                    delta_x: horizontal_wheel_to_scroll(delta),
                    delta_y: 0.0,
                    is_discrete: true,
                });
            }
            0
        }

        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam as u32;
            let modifiers = current_modifiers();
            let repeat = ((lparam >> 30) & 1) != 0;
            if let Some(key) = vk_to_key(vk, modifiers) {
                let text = if vk == VK_SPACE
                    && !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.super_key
                {
                    Some(String::from(" "))
                } else {
                    None
                };
                if let Ok(mut st) = shared.try_borrow_mut() {
                    st.events.push(PlatformEvent::KeyInput {
                        window: window_id,
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        text,
                    });
                }
            }
            if msg == WM_SYSKEYDOWN {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                0
            }
        }

        WM_KEYUP | WM_SYSKEYUP => {
            let vk = wparam as u32;
            let modifiers = current_modifiers();
            if let Some(key) = vk_to_key(vk, modifiers)
                && let Ok(mut st) = shared.try_borrow_mut()
            {
                st.events.push(PlatformEvent::KeyInput {
                    window: window_id,
                    key,
                    pressed: false,
                    repeat: false,
                    modifiers,
                    text: None,
                });
            }
            if msg == WM_SYSKEYUP {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                0
            }
        }

        WM_CHAR => {
            let unit = (wparam & 0xFFFF) as u16;
            let modifiers = current_modifiers();
            // Skip Ctrl+letter control codes, while still allowing AltGr (`ctrl && alt`).
            if (modifiers.alt || !modifiers.ctrl) && !modifiers.super_key {
                let repeat = ((lparam >> 30) & 1) != 0;
                if let Ok(mut st) = shared.try_borrow_mut() {
                    let decoded = st
                        .windows
                        .get_mut(&window_id)
                        .and_then(|win| win.surrogates.push(unit));
                    if let Some(ch) = decoded {
                        let mut buf = [0_u8; 4];
                        let txt = ch.encode_utf8(&mut buf).to_owned();
                        st.events.push(PlatformEvent::KeyInput {
                            window: window_id,
                            key: Key::Character(ch),
                            pressed: true,
                            repeat,
                            modifiers,
                            text: Some(txt),
                        });
                    }
                }
            }
            0
        }

        WM_IME_STARTCOMPOSITION => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Ime {
                    window: window_id,
                    event: ImeEvent::Enabled,
                });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_IME_COMPOSITION => {
            let update = read_composition(hwnd, lparam as DWORD);
            if let Ok(mut st) = shared.try_borrow_mut() {
                if let Some(text) = update.commit {
                    st.events.push(PlatformEvent::Ime {
                        window: window_id,
                        event: ImeEvent::Commit(text),
                    });
                }
                if let Some((text, cursor)) = update.preedit {
                    st.events.push(PlatformEvent::Ime {
                        window: window_id,
                        event: ImeEvent::Preedit { text, cursor },
                    });
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_IME_ENDCOMPOSITION => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Ime {
                    window: window_id,
                    event: ImeEvent::Disabled,
                });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DROPFILES => {
            let hdrop = wparam as HDROP;
            handle_drop_files(hwnd, window_id, &shared, hdrop);
            0
        }

        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            let prefs = query_system_preferences();
            let update_chrome = if let Ok(mut st) = shared.try_borrow_mut() {
                if st.preferences == prefs {
                    None
                } else {
                    st.preferences = prefs;
                    st.events.push(PlatformEvent::PreferencesChanged(prefs));
                    st.windows.get(&window_id).map(|w| {
                        (
                            w.client_side_decorations,
                            prefs.color_scheme == ColorScheme::Dark,
                        )
                    })
                }
            } else {
                None
            };
            if let Some((csd, dark)) = update_chrome {
                unsafe {
                    apply_dwm_chrome(hwnd, dark, csd);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn emit_current_size(hwnd: HWND, window_id: WindowId, shared: &Rc<RefCell<SharedState>>) {
    let mut rc = RECT::default();
    // SAFETY: Valid `hwnd`.
    if unsafe { GetClientRect(hwnd, &raw mut rc) } == 0 {
        return;
    }
    if let Ok(mut st) = shared.try_borrow_mut()
        && let Some(win) = st.windows.get_mut(&window_id)
    {
        let s = win.scale_factor.max(0.5);
        let logical_size = Size::new(
            ((rc.right - rc.left).max(1) as f32) / s,
            ((rc.bottom - rc.top).max(1) as f32) / s,
        );
        win.logical_size = logical_size;
        st.events.push(PlatformEvent::Resized {
            window: window_id,
            logical_size,
            scale_factor: s,
        });
    }
}

fn handle_mouse_button(
    hwnd: HWND,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    button: MouseButton,
    pressed: bool,
    lparam: LPARAM,
) {
    let capture_action = if let Ok(mut st) = shared.try_borrow_mut() {
        let (pos, action) = if let Some(win) = st.windows.get_mut(&window_id) {
            let s = win.scale_factor.max(0.5);
            let pos = Point::new(
                (get_x_lparam(lparam) as f32) / s,
                (get_y_lparam(lparam) as f32) / s,
            );
            let act = if pressed {
                let first = win.mouse_capture_count == 0;
                win.mouse_capture_count = win.mouse_capture_count.saturating_add(1);
                if first { Some(true) } else { None }
            } else {
                win.mouse_capture_count = win.mouse_capture_count.saturating_sub(1);
                if win.mouse_capture_count == 0 {
                    Some(false)
                } else {
                    None
                }
            };
            (Some(pos), act)
        } else {
            (None, None)
        };
        if let Some(position) = pos {
            st.events.push(PlatformEvent::PointerButton {
                window: window_id,
                button,
                pressed,
                position,
            });
        }
        action
    } else {
        None
    };

    // SAFETY: Capture changes occur strictly outside any `RefCell` borrow.
    unsafe {
        match capture_action {
            Some(true) => {
                let _ = SetCapture(hwnd);
            }
            Some(false) => {
                let _ = ReleaseCapture();
            }
            None => {}
        }
    }
}

fn handle_drop_files(
    hwnd: HWND,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    hdrop: HDROP,
) {
    let mut pt = POINT::default();
    let mut paths = Vec::new();

    // SAFETY: Standard Win32 `WM_DROPFILES` extraction; `DragFinish` always frees `hdrop`.
    unsafe {
        let _ = DragQueryPoint(hdrop, &raw mut pt);
        let count = DragQueryFileW(hdrop, u32::MAX, ptr::null_mut(), 0);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0_u16; (len as usize) + 1];
            let written = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as UINT);
            if written > 0 {
                paths.push(PathBuf::from(String::from_utf16_lossy(
                    &buf[..written as usize],
                )));
            }
        }
        DragFinish(hdrop);
    }

    if paths.is_empty() {
        return;
    }

    let _ = hwnd;
    if let Ok(mut st) = shared.try_borrow_mut() {
        let scale = st
            .windows
            .get(&window_id)
            .map_or(1.0, |w| w.scale_factor.max(0.5));
        let position = Point::new((pt.x as f32) / scale, (pt.y as f32) / scale);
        st.events.push(PlatformEvent::FilesDropped {
            window: window_id,
            position,
            paths,
        });
    }
}

fn mouse_button_from_msg(msg: UINT, wparam: WPARAM) -> MouseButton {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
        WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
        WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            if hiword(wparam) == XBUTTON1 {
                MouseButton::Back
            } else {
                MouseButton::Forward
            }
        }
        _ => MouseButton::Other(0),
    }
}

fn current_modifiers() -> Modifiers {
    // SAFETY: `GetKeyState` reads the synchronous key state at the time the current message was queued.
    unsafe {
        Modifiers {
            shift: (GetKeyState(VK_SHIFT as i32) & (0x8000_u16 as i16)) != 0,
            ctrl: (GetKeyState(VK_CONTROL as i32) & (0x8000_u16 as i16)) != 0,
            alt: (GetKeyState(VK_MENU as i32) & (0x8000_u16 as i16)) != 0,
            super_key: ((GetKeyState(VK_LWIN as i32) | GetKeyState(VK_RWIN as i32))
                & (0x8000_u16 as i16))
                != 0,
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

fn last_os_error(context: &str) -> io::Error {
    // SAFETY: `GetLastError` has no preconditions.
    let code = unsafe { GetLastError() };
    io::Error::other(format!("{context} failed (Win32 error {code})"))
}

// Keep `ScreenToClient` imported cleanly only if needed in future drag-over extensions.
const _: unsafe extern "system" fn(HWND, *mut POINT) -> i32 = ScreenToClient;
