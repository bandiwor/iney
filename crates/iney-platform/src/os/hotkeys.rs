//! Cross-platform global keyboard hotkey specification and OS registration manager.

use std::io;

use crate::{Key, Modifiers};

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
            if !self.registered.contains(&spec.id) {
                self.registered.push(spec.id);
            }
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
