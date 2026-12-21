//! Native OS system tray / status-notifier icon handle.

use std::io;

use super::NativeMenuItem;

/// Configuration for a native OS system tray / status-notifier icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIconConfig {
    pub id: u32,
    pub tooltip: String,
    pub menu: Vec<NativeMenuItem>,
}

/// Active native OS system tray icon handle (automatically removed on [`Drop`]).
#[derive(Debug)]
pub struct TrayIcon {
    id: u32,
    tooltip: String,
    #[cfg(target_os = "windows")]
    owner_hwnd: isize,
    #[cfg(target_os = "windows")]
    active: bool,
}

impl TrayIcon {
    /// Registers a native tray icon attached to `owner_hwnd` (Win32 `Shell_NotifyIconW`).
    #[cfg(target_os = "windows")]
    pub fn create_win32(owner_hwnd: isize, config: TrayIconConfig) -> io::Result<Self> {
        use std::ptr;

        use crate::windows::sys::{
            HWND, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW, Shell_NotifyIconW, WM_APP,
        };

        if owner_hwnd == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid null owner HWND for Win32 tray icon",
            ));
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: owner_hwnd as HWND,
            uID: config.id,
            uFlags: NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP + 1,
            hIcon: ptr::null_mut(),
            szTip: [0; 128],
        };
        write_wide_fixed(&config.tooltip, &mut nid.szTip);
        // SAFETY: `nid` is fully initialized with accurate `cbSize`.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const nid) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            id: config.id,
            tooltip: config.tooltip,
            owner_hwnd,
            active: true,
        })
    }

    /// Creates a system tray icon on non-Windows platforms (`StatusNotifierItem` contract).
    #[cfg(not(target_os = "windows"))]
    pub fn create(_config: TrayIconConfig) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system tray StatusNotifierItem requires an active desktop tray daemon",
        ))
    }

    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    #[must_use]
    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }

    /// Updates the tray tooltip text.
    pub fn set_tooltip(&mut self, tooltip: impl Into<String>) -> io::Result<()> {
        let next = tooltip.into();
        #[cfg(target_os = "windows")]
        if self.active {
            use std::ptr;

            use crate::windows::sys::{
                HWND, NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
            };

            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.owner_hwnd as HWND,
                uID: self.id,
                uFlags: NIF_TIP,
                uCallbackMessage: 0,
                hIcon: ptr::null_mut(),
                szTip: [0; 128],
            };
            write_wide_fixed(&next, &mut nid.szTip);
            // SAFETY: updating live tray icon tooltip with initialized NOTIFYICONDATAW.
            let ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const nid) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        self.tooltip = next;
        Ok(())
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if self.active && self.owner_hwnd != 0 {
            use std::ptr;

            use crate::windows::sys::{HWND, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};

            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.owner_hwnd as HWND,
                uID: self.id,
                uFlags: 0,
                uCallbackMessage: 0,
                hIcon: ptr::null_mut(),
                szTip: [0; 128],
            };
            // SAFETY: removing our registered tray icon from the taskbar notification area.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &raw const nid);
            }
            self.active = false;
        }
    }
}

#[cfg(target_os = "windows")]
fn write_wide_fixed(src: &str, dst: &mut [u16]) {
    dst.fill(0);
    if dst.len() <= 1 {
        return;
    }
    let max_units = dst.len() - 1;
    let mut i = 0;
    for ch in src.chars() {
        let mut buf = [0_u16; 2];
        let encoded = ch.encode_utf16(&mut buf);
        if i + encoded.len() > max_units {
            break;
        }
        dst[i..i + encoded.len()].copy_from_slice(encoded);
        i += encoded.len();
    }
}
