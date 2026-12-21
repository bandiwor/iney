//! Native OS desktop integration: system menu bars, system tray icons, global hotkeys,
//! file associations, and deep-link URL scheme registration.
//!
//! Zero external crates: uses Freedesktop `.desktop` / `mimeapps.list` on Linux and direct
//! Win32 (`user32`, `shell32`, `advapi32`) FFI on Windows, with strict input validation against
//! INI/command/registry injection.

mod associations;
mod hotkeys;
mod menu;
#[cfg(test)]
mod tests;
mod tray;

pub use associations::{DesktopIntegrationSpec, FileAssociation, UrlSchemeRegistration};
pub use hotkeys::{GlobalHotkeyManager, HotkeyId, HotkeySpec};
#[cfg(target_os = "windows")]
pub use menu::attach_win32_menu_bar;
pub use menu::{MenuActionId, MenuBar, MenuShortcut, NativeMenu, NativeMenuItem};
pub use tray::{TrayIcon, TrayIconConfig};
