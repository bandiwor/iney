//! Declarative native OS system menu bars and Win32 `HMENU` attachment.

#[cfg(target_os = "windows")]
use std::io;

use crate::{Key, Modifiers};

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
