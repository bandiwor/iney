//! Windows system preferences (Light/Dark theme, Reduced Motion, High Contrast, Text Scale,
//! Tablet Pointer, Key Repeat) and Windows 10/11 DWM chrome integration via raw Win32 FFI.

use std::ffi::c_void;
use std::ptr;

use crate::windows::keys::to_wide_null;
use crate::windows::sys::{
    BOOL, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWORD,
    DwmExtendFrameIntoClientAreaFn, DwmSetWindowAttributeFn, GetProcAddress, GetSystemMetrics,
    HCF_HIGHCONTRASTON, HIGHCONTRASTW, HKEY_CURRENT_USER, HWND, LoadLibraryW, MARGINS,
    RRF_RT_REG_DWORD, RegGetValueW, SM_CONVERTIBLESLATEMODE, SPI_GETCLIENTAREAANIMATION,
    SPI_GETHIGHCONTRAST, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SystemParametersInfoW,
};
use crate::{ColorScheme, PointerKind, SystemPreferences};

fn read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut data: DWORD = 0;
    let mut data_len: DWORD = size_of::<DWORD>() as DWORD;
    // SAFETY: Pointers refer to valid NUL-terminated UTF-16 buffers and stack-allocated DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&raw mut data).cast::<c_void>(),
            &raw mut data_len,
        )
    };
    (status == 0).then_some(data)
}

/// Queries live Windows accessibility & visual preferences directly from Registry and Win32 SPI.
pub fn query_system_preferences() -> SystemPreferences {
    let color_scheme = match read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    ) {
        Some(0) | None => ColorScheme::Dark,
        Some(_) => ColorScheme::Light,
    };

    let mut animations_enabled: BOOL = 1;
    // SAFETY: `animations_enabled` matches `BOOL` expected by `SPI_GETCLIENTAREAANIMATION`.
    let anim_ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&raw mut animations_enabled).cast::<c_void>(),
            0,
        )
    };
    let reduced_motion = anim_ok != 0 && animations_enabled == 0;

    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        dwFlags: 0,
        lpszDefaultScheme: ptr::null_mut(),
    };
    // SAFETY: `hc` is initialized with `cbSize = size_of::<HIGHCONTRASTW>()`.
    let hc_ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            (&raw mut hc).cast::<c_void>(),
            0,
        )
    };
    let high_contrast = hc_ok != 0 && (hc.dwFlags & HCF_HIGHCONTRASTON) != 0;

    let text_scale = read_hkcu_dword(r"Software\Microsoft\Accessibility", "TextScaleFactor")
        .map_or(1.0, |pct| (pct as f32 / 100.0).clamp(0.75, 2.5));

    // `SM_CONVERTIBLESLATEMODE == 0` indicates tablet / slate mode on 2-in-1 Windows devices.
    // SAFETY: `GetSystemMetrics` has no preconditions.
    let slate_mode = unsafe { GetSystemMetrics(SM_CONVERTIBLESLATEMODE) };
    let pointer_kind = if slate_mode == 0 {
        PointerKind::Coarse
    } else {
        PointerKind::Fine
    };

    SystemPreferences {
        color_scheme,
        reduced_motion,
        high_contrast,
        text_scale,
        pointer_kind,
    }
}

/// Queries the system keyboard repeat rate (chars/sec) and initial delay (ms).
pub fn query_key_repeat_info() -> (i32, i32) {
    let mut speed: DWORD = 31;
    let mut delay: DWORD = 1;
    // SAFETY: Stack DWORD pointers match `SPI_GETKEYBOARDSPEED` / `SPI_GETKEYBOARDDELAY`.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETKEYBOARDSPEED,
            0,
            (&raw mut speed).cast::<c_void>(),
            0,
        );
        let _ = SystemParametersInfoW(
            SPI_GETKEYBOARDDELAY,
            0,
            (&raw mut delay).cast::<c_void>(),
            0,
        );
    }
    // Windows speed 0..=31 maps roughly linearly from 2.5 Hz to 30 Hz.
    let rate = (3 + ((speed.min(31) * 27) / 31)) as i32;
    // Windows delay 0..=3 maps to 250ms, 500ms, 750ms, 1000ms.
    let delay_ms = ((delay.min(3) + 1) * 250) as i32;
    (rate, delay_ms)
}

/// Applies modern Windows 10/11 DWM attributes (immersive dark frame, Win11 rounded corners,
/// and 1px shadow frame extension for client-side decorations).
pub unsafe fn apply_dwm_chrome(hwnd: HWND, dark_mode: bool, client_side_decorations: bool) {
    let dwm_name = to_wide_null("dwmapi.dll");
    let hmod = unsafe { LoadLibraryW(dwm_name.as_ptr()) };
    if hmod.is_null() {
        return;
    }

    let set_attr_ptr = unsafe { GetProcAddress(hmod, c"DwmSetWindowAttribute".as_ptr().cast()) };
    if !set_attr_ptr.is_null() {
        // SAFETY: Matches `DwmSetWindowAttribute(HWND, DWORD, LPCVOID, DWORD) -> HRESULT`.
        let set_attr: DwmSetWindowAttributeFn = unsafe { std::mem::transmute(set_attr_ptr) };

        let dark_val: BOOL = i32::from(dark_mode);
        let _ = unsafe {
            set_attr(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark_val).cast::<c_void>(),
                size_of::<BOOL>() as DWORD,
            )
        };

        let round_val: DWORD = DWMWCP_ROUND;
        let _ = unsafe {
            set_attr(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round_val).cast::<c_void>(),
                size_of::<DWORD>() as DWORD,
            )
        };
    }

    if client_side_decorations {
        let extend_ptr =
            unsafe { GetProcAddress(hmod, c"DwmExtendFrameIntoClientArea".as_ptr().cast()) };
        if !extend_ptr.is_null() {
            // SAFETY: Matches `DwmExtendFrameIntoClientArea(HWND, const MARGINS*) -> HRESULT`.
            let extend: DwmExtendFrameIntoClientAreaFn = unsafe { std::mem::transmute(extend_ptr) };
            // 1px bottom margin preserves native DWM drop shadow & Win11 snap animations on CSD windows.
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 1,
            };
            let _ = unsafe { extend(hwnd, &raw const margins) };
        }
    }
}
