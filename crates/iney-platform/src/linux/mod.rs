//! Linux native backend: pure-Rust Wayland wire protocol, dynamic `libxkbcommon`,
//! `memfd_create` shared-memory fallback, and zero-dependency XDG Desktop Portal settings.

pub mod portal;
pub mod shm;
pub mod wayland;
pub mod wire;
pub mod xkb;

pub use wayland::{
    ClipboardPoll, ClipboardRead, DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888, MAX_CLIPBOARD_BYTES,
    PendingClipboard, WL_SHM_FORMAT_ARGB8888, WL_SHM_FORMAT_XRGB8888, WaylandPlatform,
};
