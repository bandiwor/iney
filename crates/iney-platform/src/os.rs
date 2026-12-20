//! Native OS desktop integration: system menu bars, system tray icons, global hotkeys,
//! file associations, and deep-link URL scheme registration.
//!
//! Zero external crates: uses Freedesktop `.desktop` / `mimeapps.list` on Linux and direct
//! Win32 (`user32`, `shell32`, `advapi32`) FFI on Windows, with strict input validation against
//! INI/command/registry injection.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use crate::{Key, Modifiers};

// =========================================================================
// 1. Native System Menus
// =========================================================================

/// Application-defined identifier emitted when a native menu item is activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MenuActionId(pub u32);

/// Keyboard accelerator displayed beside a native menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MenuShortcut {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl MenuShortcut {
    #[must_use]
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { key, modifiers }
    }

    #[must_use]
    pub const fn ctrl(key: Key) -> Self {
        Self {
            key,
            modifiers: Modifiers {
                shift: false,
                ctrl: true,
                alt: false,
                super_key: false,
            },
        }
    }

    /// Formats a standard human-readable shortcut label (e.g. `"Ctrl+Shift+S"`).
    #[must_use]
    pub fn format_label(&self) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push(String::from("Ctrl"));
        }
        if self.modifiers.alt {
            parts.push(String::from("Alt"));
        }
        if self.modifiers.shift {
            parts.push(String::from("Shift"));
        }
        if self.modifiers.super_key {
            parts.push(String::from("Super"));
        }
        let key_str = match self.key {
            Key::Character(c) => c.to_uppercase().to_string(),
            Key::Enter => String::from("Enter"),
            Key::Tab => String::from("Tab"),
            Key::Backspace => String::from("Backspace"),
            Key::Delete => String::from("Delete"),
            Key::Escape => String::from("Esc"),
            Key::Space => String::from("Space"),
            Key::ArrowUp => String::from("Up"),
            Key::ArrowDown => String::from("Down"),
            Key::ArrowLeft => String::from("Left"),
            Key::ArrowRight => String::from("Right"),
            Key::Home => String::from("Home"),
            Key::End => String::from("End"),
            Key::PageUp => String::from("PageUp"),
            Key::PageDown => String::from("PageDown"),
            Key::F(n) => format!("F{n}"),
            Key::Unknown(code) => format!("Key({code})"),
        };
        parts.push(key_str);
        parts.join("+")
    }
}

/// Entry inside a native OS menu or submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeMenuItem {
    Action {
        id: MenuActionId,
        label: String,
        shortcut: Option<MenuShortcut>,
        enabled: bool,
    },
    Check {
        id: MenuActionId,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        items: Vec<Self>,
    },
    Separator,
}

/// Top-level menu (e.g. `"File"`, `"Edit"`, `"View"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeMenu {
    pub title: String,
    pub items: Vec<NativeMenuItem>,
}

impl NativeMenu {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            items: Vec::new(),
        }
    }

    #[must_use]
    pub fn action(
        mut self,
        id: MenuActionId,
        label: impl Into<String>,
        shortcut: Option<MenuShortcut>,
    ) -> Self {
        self.items.push(NativeMenuItem::Action {
            id,
            label: label.into(),
            shortcut,
            enabled: true,
        });
        self
    }

    #[must_use]
    pub fn check(mut self, id: MenuActionId, label: impl Into<String>, checked: bool) -> Self {
        self.items.push(NativeMenuItem::Check {
            id,
            label: label.into(),
            checked,
            enabled: true,
        });
        self
    }

    #[must_use]
    pub fn submenu(mut self, submenu: Self) -> Self {
        self.items.push(NativeMenuItem::Submenu {
            label: submenu.title,
            items: submenu.items,
        });
        self
    }

    #[must_use]
    pub fn separator(mut self) -> Self {
        self.items.push(NativeMenuItem::Separator);
        self
    }
}

/// Declarative native OS menu bar (Win32 `HMENU`, macOS `NSMenu`, Linux D-Bus `com.canonical.dbusmenu`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuBar {
    pub menus: Vec<NativeMenu>,
}

impl MenuBar {
    #[must_use]
    pub const fn new() -> Self {
        Self { menus: Vec::new() }
    }

    #[must_use]
    pub fn menu(mut self, menu: NativeMenu) -> Self {
        self.menus.push(menu);
        self
    }

    /// Recursively searches for an item label matching `id`.
    #[must_use]
    pub fn find_action_label(&self, id: MenuActionId) -> Option<&str> {
        fn search(items: &[NativeMenuItem], id: MenuActionId) -> Option<&str> {
            for item in items {
                match item {
                    NativeMenuItem::Action {
                        id: item_id, label, ..
                    }
                    | NativeMenuItem::Check {
                        id: item_id, label, ..
                    } if *item_id == id => return Some(label.as_str()),
                    NativeMenuItem::Submenu { items, .. } => {
                        if let Some(found) = search(items, id) {
                            return Some(found);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        self.menus.iter().find_map(|m| search(&m.items, id))
    }
}

/// Attaches a native Win32 `HMENU` bar to `hwnd`.
#[cfg(target_os = "windows")]
pub fn attach_win32_menu_bar(hwnd: isize, bar: &MenuBar) -> io::Result<()> {
    use std::ptr;

    use crate::windows::keys::to_wide_null;
    use crate::windows::sys::{
        AppendMenuW, CreateMenu, CreatePopupMenu, DestroyMenu, DrawMenuBar, HMENU, HWND,
        MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SetMenu,
    };

    fn populate_items(menu: HMENU, items: &[NativeMenuItem]) -> io::Result<()> {
        for item in items {
            match item {
                NativeMenuItem::Separator => {
                    // SAFETY: appending a separator to a valid HMENU.
                    let ok = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null()) };
                    if ok == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                NativeMenuItem::Action {
                    id,
                    label,
                    shortcut,
                    enabled,
                } => {
                    let display = shortcut.map_or_else(
                        || label.clone(),
                        |sc| format!("{label}\t{}", sc.format_label()),
                    );
                    let wide = to_wide_null(&display);
                    let mut flags = MF_STRING;
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    // SAFETY: appending UTF-16 string item to valid HMENU.
                    let ok = unsafe { AppendMenuW(menu, flags, id.0 as usize, wide.as_ptr()) };
                    if ok == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                NativeMenuItem::Check {
                    id,
                    label,
                    checked,
                    enabled,
                } => {
                    let wide = to_wide_null(label);
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    // SAFETY: appending checkable UTF-16 menu item to valid HMENU.
                    let ok = unsafe { AppendMenuW(menu, flags, id.0 as usize, wide.as_ptr()) };
                    if ok == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                NativeMenuItem::Submenu { label, items } => {
                    // SAFETY: creating popup submenu owned by parent menu once appended.
                    let sub = unsafe { CreatePopupMenu() };
                    if sub.is_null() {
                        return Err(io::Error::last_os_error());
                    }
                    if let Err(err) = populate_items(sub, items) {
                        // SAFETY: freeing unattached submenu on error.
                        unsafe {
                            let _ = DestroyMenu(sub);
                        }
                        return Err(err);
                    }
                    let wide = to_wide_null(label);
                    // SAFETY: attaching popup submenu transfers ownership to `menu`.
                    let ok = unsafe { AppendMenuW(menu, MF_POPUP, sub as usize, wide.as_ptr()) };
                    if ok == 0 {
                        // SAFETY: freeing submenu that failed to attach.
                        unsafe {
                            let _ = DestroyMenu(sub);
                        }
                        return Err(io::Error::last_os_error());
                    }
                }
            }
        }
        Ok(())
    }

    if hwnd == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid null HWND",
        ));
    }
    // SAFETY: creating top-level Win32 menu bar.
    let root = unsafe { CreateMenu() };
    if root.is_null() {
        return Err(io::Error::last_os_error());
    }
    for top in &bar.menus {
        // SAFETY: creating top-level dropdown popup menu.
        let popup = unsafe { CreatePopupMenu() };
        if popup.is_null() {
            // SAFETY: freeing partially constructed root menu.
            unsafe {
                let _ = DestroyMenu(root);
            }
            return Err(io::Error::last_os_error());
        }
        if let Err(err) = populate_items(popup, &top.items) {
            // SAFETY: freeing popup and root menu on error.
            unsafe {
                let _ = DestroyMenu(popup);
                let _ = DestroyMenu(root);
            }
            return Err(err);
        }
        let title_w = to_wide_null(&top.title);
        // SAFETY: attaching popup menu to root menu bar.
        let ok = unsafe { AppendMenuW(root, MF_POPUP, popup as usize, title_w.as_ptr()) };
        if ok == 0 {
            // SAFETY: freeing popup and root on error.
            unsafe {
                let _ = DestroyMenu(popup);
                let _ = DestroyMenu(root);
            }
            return Err(io::Error::last_os_error());
        }
    }

    let target = hwnd as HWND;
    // SAFETY: attaching menu bar to valid window transfers ownership to `hwnd`.
    let set_ok = unsafe { SetMenu(target, root) };
    if set_ok == 0 {
        // SAFETY: freeing menu bar when SetMenu fails.
        unsafe {
            let _ = DestroyMenu(root);
        }
        return Err(io::Error::last_os_error());
    }
    // SAFETY: redrawing updated menu bar on valid window.
    unsafe {
        let _ = DrawMenuBar(target);
    }
    Ok(())
}

// =========================================================================
// 2. System Tray Icon
// =========================================================================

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

// =========================================================================
// 3. Global Hotkeys
// =========================================================================

/// Application-assigned global hotkey identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeyId(pub i32);

/// Cross-platform global keyboard shortcut specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    pub id: HotkeyId,
    pub key: Key,
    pub modifiers: Modifiers,
}

impl HotkeySpec {
    /// Validates that the hotkey is safe to register globally (requires at least one modifier
    /// unless using a function key `F1..F24`).
    pub fn validate(&self) -> io::Result<()> {
        let has_mod = self.modifiers.ctrl
            || self.modifiers.alt
            || self.modifiers.shift
            || self.modifiers.super_key;
        if !has_mod && !matches!(self.key, Key::F(1..=24)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "global hotkeys require at least one modifier key (or a function key F1-F24)",
            ));
        }
        let _ = self.to_win32_vk_and_mods()?;
        Ok(())
    }

    /// Translates this hotkey to Windows `RegisterHotKey` `(fsModifiers, vk)` flags.
    pub fn to_win32_vk_and_mods(&self) -> io::Result<(u32, u32)> {
        const MOD_ALT: u32 = 0x0001;
        const MOD_CONTROL: u32 = 0x0002;
        const MOD_SHIFT: u32 = 0x0004;
        const MOD_WIN: u32 = 0x0008;
        const MOD_NOREPEAT: u32 = 0x4000;

        let mut mods = MOD_NOREPEAT;
        if self.modifiers.alt {
            mods |= MOD_ALT;
        }
        if self.modifiers.ctrl {
            mods |= MOD_CONTROL;
        }
        if self.modifiers.shift {
            mods |= MOD_SHIFT;
        }
        if self.modifiers.super_key {
            mods |= MOD_WIN;
        }
        let vk = match self.key {
            Key::Character(c) if c.is_ascii_alphanumeric() => u32::from(c.to_ascii_uppercase()),
            Key::Space => 0x20,
            Key::Enter => 0x0D,
            Key::Tab => 0x09,
            Key::Escape => 0x1B,
            Key::Backspace => 0x08,
            Key::Delete => 0x2E,
            Key::Home => 0x24,
            Key::End => 0x23,
            Key::PageUp => 0x21,
            Key::PageDown => 0x22,
            Key::ArrowLeft => 0x25,
            Key::ArrowUp => 0x26,
            Key::ArrowRight => 0x27,
            Key::ArrowDown => 0x28,
            Key::F(n @ 1..=24) => 0x70 + u32::from(n - 1),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unsupported key for global hotkey registration",
                ));
            }
        };
        Ok((mods, vk))
    }
}

/// Manages OS-level global hotkeys with automatic unregistration on [`Drop`].
#[derive(Debug, Default)]
pub struct GlobalHotkeyManager {
    registered: Vec<HotkeyId>,
    #[cfg(target_os = "windows")]
    owner_hwnd: isize,
}

impl GlobalHotkeyManager {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            registered: Vec::new(),
            #[cfg(target_os = "windows")]
            owner_hwnd: 0,
        }
    }

    #[cfg(target_os = "windows")]
    #[must_use]
    pub const fn for_win32_window(owner_hwnd: isize) -> Self {
        Self {
            registered: Vec::new(),
            owner_hwnd,
        }
    }

    /// Registers a global hotkey with the operating system.
    pub fn register(&mut self, spec: HotkeySpec) -> io::Result<()> {
        spec.validate()?;
        #[cfg(target_os = "windows")]
        {
            use crate::windows::sys::{HWND, RegisterHotKey};

            let (mods, vk) = spec.to_win32_vk_and_mods()?;
            // SAFETY: registering hotkey with validated modifiers & virtual key code.
            let ok = unsafe { RegisterHotKey(self.owner_hwnd as HWND, spec.id.0, mods, vk) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            self.registered.push(spec.id);
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = &mut self.registered;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "global hotkeys require XDG GlobalShortcuts portal on Wayland or Win32 on Windows",
            ))
        }
    }

    /// Unregisters a previously registered hotkey.
    pub fn unregister(&mut self, id: HotkeyId) {
        if let Some(pos) = self.registered.iter().position(|&x| x == id) {
            self.registered.remove(pos);
            #[cfg(target_os = "windows")]
            {
                use crate::windows::sys::{HWND, UnregisterHotKey};
                // SAFETY: unregistering a hotkey ID previously registered by this manager.
                unsafe {
                    let _ = UnregisterHotKey(self.owner_hwnd as HWND, id.0);
                }
            }
        }
    }

    #[must_use]
    pub fn registered_ids(&self) -> &[HotkeyId] {
        &self.registered
    }
}

impl Drop for GlobalHotkeyManager {
    fn drop(&mut self) {
        let ids: Vec<HotkeyId> = std::mem::take(&mut self.registered);
        #[cfg(target_os = "windows")]
        {
            use crate::windows::sys::{HWND, UnregisterHotKey};
            for id in ids {
                // SAFETY: cleaning up registered Win32 hotkeys on drop.
                unsafe {
                    let _ = UnregisterHotKey(self.owner_hwnd as HWND, id.0);
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = ids;
        }
    }
}

// =========================================================================
// 4. File Associations & Deep-Link URL Scheme Registration
// =========================================================================

/// File extension / MIME association for desktop shell integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAssociation {
    /// File extension without or with leading dot (e.g. `".ineynote"` or `"ineynote"`).
    pub extension: String,
    /// MIME type (e.g. `"application/x-iney-note"`).
    pub mime_type: String,
    /// Human-readable file type description.
    pub description: String,
}

/// Custom deep-link URI scheme registration (e.g. `"myapp"` -> `myapp://...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlSchemeRegistration {
    pub scheme: String,
    pub description: String,
}

/// Complete desktop integration manifest for Freedesktop `.desktop` + `mimeapps.list` (Linux)
/// and per-user `HKCU\Software\Classes` registry registration (Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopIntegrationSpec {
    pub app_id: String,
    pub app_name: String,
    pub executable: PathBuf,
    pub icon: Option<String>,
    pub categories: Vec<String>,
    pub file_associations: Vec<FileAssociation>,
    pub url_schemes: Vec<UrlSchemeRegistration>,
}

/// System-reserved URI schemes that applications must never hijack.
const FORBIDDEN_URL_SCHEMES: &[&str] = &[
    "file",
    "http",
    "https",
    "javascript",
    "data",
    "vbscript",
    "cmd",
    "ms-msdt",
    "search-ms",
    "mailto",
];

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

fn validate_app_id(app_id: &str) -> io::Result<()> {
    if app_id.is_empty()
        || app_id.len() > 128
        || app_id.contains("..")
        || !app_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid app_id '{app_id}': must be reverse-DNS ASCII [A-Za-z0-9._-]"),
        ));
    }
    Ok(())
}

fn normalize_extension(raw: &str) -> io::Result<String> {
    let ext = raw.strip_prefix('.').unwrap_or(raw);
    if ext.is_empty() || ext.len() > 16 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid file extension '{raw}': expected 1..=16 ASCII alphanumerics"),
        ));
    }
    Ok(format!(".{}", ext.to_ascii_lowercase()))
}

fn validate_mime_type(mime: &str) -> io::Result<()> {
    let Some((major, minor)) = mime.split_once('/') else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid MIME type '{mime}': expected 'type/subtype'"),
        ));
    };
    let valid_part = |p: &str| {
        !p.is_empty()
            && p.len() <= 64
            && p.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')
            })
    };
    if !valid_part(major) || !valid_part(minor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid MIME type '{mime}'"),
        ));
    }
    Ok(())
}

fn validate_url_scheme(scheme: &str) -> io::Result<String> {
    let lower = scheme.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes[0].is_ascii_lowercase()
        || !bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid RFC 3986 URL scheme '{scheme}'"),
        ));
    }
    if FORBIDDEN_URL_SCHEMES.contains(&lower.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to register reserved OS URI scheme '{lower}'"),
        ));
    }
    Ok(lower)
}

/// Escapes an executable path for Freedesktop `Exec=` according to the Desktop Entry Spec.
fn escape_desktop_exec_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    for ch in arg.chars() {
        match ch {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

impl DesktopIntegrationSpec {
    /// Strictly validates all identifiers, paths, MIME types, file extensions, and URI schemes
    /// against control-character, path-traversal, and reserved-scheme injection.
    pub fn validate(&self) -> io::Result<()> {
        validate_app_id(&self.app_id)?;
        if self.app_name.is_empty() || has_control_chars(&self.app_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid app_name: must be non-empty without control characters",
            ));
        }
        let exe_str = self.executable.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "executable path must be valid UTF-8",
            )
        })?;
        if exe_str.is_empty() || has_control_chars(exe_str) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid executable path",
            ));
        }
        if let Some(ref icon) = self.icon
            && (icon.is_empty() || has_control_chars(icon))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid icon value",
            ));
        }
        for cat in &self.categories {
            if cat.is_empty() || has_control_chars(cat) || cat.contains(';') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid desktop category '{cat}'"),
                ));
            }
        }
        for fa in &self.file_associations {
            let _ = normalize_extension(&fa.extension)?;
            validate_mime_type(&fa.mime_type)?;
            if fa.description.is_empty() || has_control_chars(&fa.description) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid file association description",
                ));
            }
        }
        for url in &self.url_schemes {
            let _ = validate_url_scheme(&url.scheme)?;
            if url.description.is_empty() || has_control_chars(&url.description) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid URL scheme description",
                ));
            }
        }
        Ok(())
    }

    /// Renders a Freedesktop Desktop Entry `.desktop` file registering MIME types & URI schemes.
    pub fn render_freedesktop_desktop_entry(&self) -> io::Result<String> {
        self.validate()?;
        let exe = self.executable.to_str().expect("validated utf-8");
        let mut out = String::with_capacity(512);
        out.push_str("[Desktop Entry]\n");
        out.push_str("Type=Application\n");
        out.push_str("Version=1.5\n");
        let _ = writeln!(out, "Name={}", self.app_name);
        let _ = writeln!(out, "Exec={} %u", escape_desktop_exec_arg(exe));
        let _ = writeln!(out, "StartupWMClass={}", self.app_id);
        if let Some(ref icon) = self.icon {
            let _ = writeln!(out, "Icon={icon}");
        }
        if !self.categories.is_empty() {
            let _ = writeln!(out, "Categories={};", self.categories.join(";"));
        }
        let mimes = self.all_freedesktop_mimes()?;
        if !mimes.is_empty() {
            let _ = writeln!(out, "MimeType={};", mimes.join(";"));
        }
        out.push_str("Terminal=false\n");
        Ok(out)
    }

    fn all_freedesktop_mimes(&self) -> io::Result<Vec<String>> {
        let mut mimes = Vec::with_capacity(self.file_associations.len() + self.url_schemes.len());
        for fa in &self.file_associations {
            validate_mime_type(&fa.mime_type)?;
            mimes.push(fa.mime_type.clone());
        }
        for url in &self.url_schemes {
            let scheme = validate_url_scheme(&url.scheme)?;
            mimes.push(format!("x-scheme-handler/{scheme}"));
        }
        Ok(mimes)
    }

    /// Writes `<app_id>.desktop` into `applications_dir` and updates `mimeapps.list` in
    /// `mimeapps_path` (if provided) without clobbering unrelated application associations.
    pub fn install_freedesktop_in_dir(
        &self,
        applications_dir: &Path,
        mimeapps_path: Option<&Path>,
    ) -> io::Result<PathBuf> {
        let content = self.render_freedesktop_desktop_entry()?;
        std::fs::create_dir_all(applications_dir)?;
        let desktop_filename = format!("{}.desktop", self.app_id);
        let desktop_path = applications_dir.join(&desktop_filename);
        std::fs::write(&desktop_path, content)?;

        if let Some(mimeapps) = mimeapps_path {
            let mimes = self.all_freedesktop_mimes()?;
            if !mimes.is_empty() {
                if let Some(parent) = mimeapps.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let existing = std::fs::read_to_string(mimeapps).unwrap_or_default();
                let updated = merge_mimeapps_list(&existing, &desktop_filename, &mimes);
                std::fs::write(mimeapps, updated)?;
            }
        }
        Ok(desktop_path)
    }

    /// Plans the exact Windows `HKCU\Software\Classes` `(subkey, value_name, value_data)` entries
    /// for file associations and deep-link URI schemes (zero admin UAC required).
    pub fn plan_windows_registry_entries(&self) -> io::Result<Vec<(String, String, String)>> {
        self.validate()?;
        let exe = self.executable.to_str().expect("validated utf-8");
        let open_cmd = format!("\"{}\" \"%1\"", exe.replace('"', ""));
        let prog_id = format!("Iney.{}", self.app_id);
        let mut entries = Vec::new();

        if !self.file_associations.is_empty() {
            entries.push((
                format!("Software\\Classes\\{prog_id}"),
                String::new(),
                self.app_name.clone(),
            ));
            entries.push((
                format!("Software\\Classes\\{prog_id}\\shell\\open\\command"),
                String::new(),
                open_cmd.clone(),
            ));
            for fa in &self.file_associations {
                let ext = normalize_extension(&fa.extension)?;
                entries.push((
                    format!("Software\\Classes\\{ext}"),
                    String::new(),
                    prog_id.clone(),
                ));
                entries.push((
                    format!("Software\\Classes\\{ext}"),
                    String::from("Content Type"),
                    fa.mime_type.clone(),
                ));
            }
        }

        for url in &self.url_schemes {
            let scheme = validate_url_scheme(&url.scheme)?;
            entries.push((
                format!("Software\\Classes\\{scheme}"),
                String::new(),
                format!("URL:{}", url.description),
            ));
            entries.push((
                format!("Software\\Classes\\{scheme}"),
                String::from("URL Protocol"),
                String::new(),
            ));
            entries.push((
                format!("Software\\Classes\\{scheme}\\shell\\open\\command"),
                String::new(),
                open_cmd.clone(),
            ));
        }

        Ok(entries)
    }

    /// Writes per-user Windows `HKCU\Software\Classes` entries for all configured file
    /// associations and deep-link URL schemes via `advapi32.dll` (no UAC elevation required).
    #[cfg(target_os = "windows")]
    pub fn install_windows_hkcu(&self) -> io::Result<()> {
        use std::ptr;

        use crate::windows::keys::to_wide_null;
        use crate::windows::sys::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegSetValueExW,
        };

        let entries = self.plan_windows_registry_entries()?;
        for (subkey, value_name, value_data) in entries {
            let subkey_w = to_wide_null(&subkey);
            let mut hkey: HKEY = 0;
            // SAFETY: creating/opening per-user HKCU subkey with valid UTF-16 path.
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_w.as_ptr(),
                    0,
                    ptr::null(),
                    0,
                    KEY_WRITE,
                    ptr::null(),
                    &raw mut hkey,
                    ptr::null_mut(),
                )
            };
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }

            let val_name_w = (!value_name.is_empty()).then(|| to_wide_null(&value_name));
            let val_name_ptr = val_name_w.as_ref().map_or(ptr::null(), Vec::as_ptr);
            let data_w = to_wide_null(&value_data);
            let data_bytes = (data_w.len() * size_of::<u16>()) as u32;
            // SAFETY: writing NUL-terminated UTF-16 REG_SZ value to live opened registry key.
            let set_rc = unsafe {
                RegSetValueExW(
                    hkey,
                    val_name_ptr,
                    0,
                    REG_SZ,
                    data_w.as_ptr().cast::<u8>(),
                    data_bytes,
                )
            };
            // SAFETY: always closing opened registry handle.
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if set_rc != 0 {
                return Err(io::Error::from_raw_os_error(set_rc));
            }
        }
        Ok(())
    }
}

/// Merges `(mime -> desktop_file)` defaults into a Freedesktop `[Default Applications]` section.
fn merge_mimeapps_list(existing: &str, desktop_file: &str, mimes: &[String]) -> String {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut current_sec = String::new();

    for raw_line in existing.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            line.clone_into(&mut current_sec);
            if !sections.iter().any(|(s, _)| s == &current_sec) {
                sections.push((current_sec.clone(), Vec::new()));
            }
        } else if let Some((k, v)) = line.split_once('=')
            && !current_sec.is_empty()
            && let Some((_, entries)) = sections.iter_mut().find(|(s, _)| s == &current_sec)
        {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if let Some(existing_entry) = entries.iter_mut().find(|(ek, _)| ek == &key) {
                existing_entry.1 = val;
            } else {
                entries.push((key, val));
            }
        }
    }

    let default_header = String::from("[Default Applications]");
    let idx = if let Some(pos) = sections.iter().position(|(s, _)| s == &default_header) {
        pos
    } else {
        sections.push((default_header, Vec::new()));
        sections.len() - 1
    };

    for mime in mimes {
        let entries = &mut sections[idx].1;
        if let Some(entry) = entries.iter_mut().find(|(k, _)| k == mime) {
            desktop_file.clone_into(&mut entry.1);
        } else {
            entries.push((mime.clone(), desktop_file.to_owned()));
        }
    }

    let mut out = String::new();
    for (sec, entries) in sections {
        let _ = writeln!(out, "{sec}");
        for (k, v) in entries {
            let _ = writeln!(out, "{k}={v}");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_bar_builder_formats_shortcuts_and_resolves_nested_actions() {
        let save_id = MenuActionId(1);
        let dark_id = MenuActionId(2);
        let bar = MenuBar::new().menu(
            NativeMenu::new("File")
                .action(
                    save_id,
                    "Save",
                    Some(MenuShortcut::ctrl(Key::Character('s'))),
                )
                .separator()
                .submenu(NativeMenu::new("Appearance").check(dark_id, "Dark Mode", true)),
        );

        assert_eq!(bar.find_action_label(save_id), Some("Save"));
        assert_eq!(bar.find_action_label(dark_id), Some("Dark Mode"));
        assert_eq!(bar.find_action_label(MenuActionId(99)), None);
        assert_eq!(
            MenuShortcut::ctrl(Key::Character('s')).format_label(),
            "Ctrl+S"
        );
    }

    #[test]
    fn hotkey_spec_validation_requires_modifier_or_function_key() {
        let bare_letter = HotkeySpec {
            id: HotkeyId(1),
            key: Key::Character('k'),
            modifiers: Modifiers::default(),
        };
        assert!(bare_letter.validate().is_err());

        let ctrl_k = HotkeySpec {
            id: HotkeyId(2),
            key: Key::Character('k'),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::default()
            },
        };
        let (mods, vk) = ctrl_k.to_win32_vk_and_mods().expect("valid hotkey");
        assert!(ctrl_k.validate().is_ok());
        assert_eq!(vk, u32::from('K'));
        assert_ne!(mods & 0x0002, 0); // MOD_CONTROL
        assert_ne!(mods & 0x0004, 0); // MOD_SHIFT

        let f12 = HotkeySpec {
            id: HotkeyId(3),
            key: Key::F(12),
            modifiers: Modifiers::default(),
        };
        assert!(f12.validate().is_ok());
    }

    #[test]
    fn desktop_integration_generates_escaped_freedesktop_and_win32_plans_and_blocks_injections() {
        let spec = DesktopIntegrationSpec {
            app_id: String::from("dev.example.notes"),
            app_name: String::from("Iney Notes"),
            executable: PathBuf::from("/opt/My Apps/iney-notes"),
            icon: Some(String::from("dev.example.notes")),
            categories: vec![String::from("Utility"), String::from("Office")],
            file_associations: vec![FileAssociation {
                extension: String::from(".inote"),
                mime_type: String::from("application/x-iney-note"),
                description: String::from("Iney Note Document"),
            }],
            url_schemes: vec![UrlSchemeRegistration {
                scheme: String::from("ineynote"),
                description: String::from("Iney Note Link"),
            }],
        };

        let desktop = spec
            .render_freedesktop_desktop_entry()
            .expect("render desktop");
        assert!(desktop.contains("Name=Iney Notes\n"));
        assert!(desktop.contains("Exec=\"/opt/My Apps/iney-notes\" %u\n"));
        assert!(desktop.contains("MimeType=application/x-iney-note;x-scheme-handler/ineynote;\n"));

        // Install into temp dir and verify mimeapps.list preserves unrelated entries.
        let tmp =
            std::env::temp_dir().join(format!("iney_os_integration_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let apps_dir = tmp.join("applications");
        let mimeapps = tmp.join("mimeapps.list");
        std::fs::create_dir_all(&tmp).expect("mkdir");
        std::fs::write(
            &mimeapps,
            "[Default Applications]\ntext/plain=org.kde.kate.desktop\n",
        )
        .expect("seed mimeapps");

        let written = spec
            .install_freedesktop_in_dir(&apps_dir, Some(&mimeapps))
            .expect("install desktop");
        assert!(written.exists());
        let merged = std::fs::read_to_string(&mimeapps).expect("read mimeapps");
        assert!(merged.contains("text/plain=org.kde.kate.desktop"));
        assert!(merged.contains("application/x-iney-note=dev.example.notes.desktop"));
        assert!(merged.contains("x-scheme-handler/ineynote=dev.example.notes.desktop"));
        let _ = std::fs::remove_dir_all(&tmp);

        // Verify Windows HKCU registry plan.
        let reg = spec
            .plan_windows_registry_entries()
            .expect("win32 reg plan");
        assert!(reg.iter().any(|(k, v, d)| {
            k == "Software\\Classes\\ineynote" && v == "URL Protocol" && d.is_empty()
        }));
        assert!(reg.iter().any(|(k, _, d)| {
            k == "Software\\Classes\\.inote" && d == "Iney.dev.example.notes"
        }));

        // Security checks: reject INI newline injection, path traversal app_id, and reserved URI schemes!
        let mut bad_newline = spec.clone();
        bad_newline.app_name = String::from("Evil\nExec=/bin/sh");
        assert!(bad_newline.validate().is_err());

        let mut bad_app_id = spec.clone();
        bad_app_id.app_id = String::from("../etc/evil");
        assert!(bad_app_id.validate().is_err());

        let mut hijack_https = spec;
        hijack_https.url_schemes[0].scheme = String::from("https");
        assert_eq!(
            hijack_https
                .validate()
                .expect_err("must reject https")
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
