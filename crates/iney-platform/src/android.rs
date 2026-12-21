//! Android (`NativeActivity` / `GameActivity` / `ANativeWindow` / Insets / Soft Keyboard IME)
//! platform backend state machine and NDK contract.
//!
//! Translates Android lifecycle callbacks (`onResume`, `onPause`, `onStop`, `onLowMemory`,
//! `onNativeWindowCreated`, `onNativeWindowResized`, `onNativeWindowDestroyed`), `DisplayCutout` /
//! system-bar / IME safe-area insets, coarse touch input, and soft keyboard IME composition into
//! `iney`'s unified [`PlatformEvent`] stream with zero external crate dependencies.

use std::ffi::c_void;
use std::io;
use std::num::NonZeroU32;
use std::ptr::NonNull;

use iney_math::{Edges, OptRect, Point, Rect, Size};

use crate::{
    AppLifecycle, ColorScheme, CursorShape, ImeEvent, Key, Modifiers, PlatformBackend,
    PlatformEvent, PointerKind, RawSurfaceHandle, SystemPreferences, TouchPhase, WindowConfig,
    WindowId,
};

/// Android `NativeActivity` / `GameActivity` lifecycle & configuration notifications.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AndroidLifecycleCommand {
    Start,
    Resume,
    Pause,
    Stop,
    Destroy,
    LowMemory,
    FocusChanged(bool),
    ConfigurationChanged {
        scale_factor: f32,
        color_scheme: ColorScheme,
        reduced_motion: bool,
        high_contrast: bool,
    },
}

/// Android NDK platform backend managing `ANativeWindow` surface lifetime, safe-area insets,
/// touch DPI scaling, and soft keyboard IME state.
pub struct AndroidPlatform {
    primary_id: WindowId,
    native_window: Option<NonNull<c_void>>,
    has_ever_had_surface: bool,
    resumed: bool,
    logical_size: Size,
    scale_factor: f32,
    safe_area: Edges,
    soft_keyboard_visible: bool,
    ime_anchor: OptRect,
    preferences: SystemPreferences,
    clipboard: Option<String>,
    events: Vec<PlatformEvent>,
}

const _: () = {
    assert!(size_of::<Option<NonNull<c_void>>>() == size_of::<*mut c_void>());
    assert!(size_of::<OptRect>() == 16);
};

impl std::fmt::Debug for AndroidPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidPlatform")
            .field("primary_id", &self.primary_id)
            .field("surface_ready", &self.native_window.is_some())
            .field("resumed", &self.resumed)
            .field("logical_size", &self.logical_size)
            .field("scale_factor", &self.scale_factor)
            .field("soft_keyboard_visible", &self.soft_keyboard_visible)
            .finish_non_exhaustive()
    }
}

impl Default for AndroidPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidPlatform {
    /// Creates a new Android platform host initialized with mobile defaults (`PointerKind::Coarse`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            primary_id: WindowId(NonZeroU32::MIN),
            native_window: None,
            has_ever_had_surface: false,
            resumed: false,
            logical_size: Size::new(390.0, 844.0),
            scale_factor: 1.0,
            safe_area: Edges::ZERO,
            soft_keyboard_visible: false,
            ime_anchor: OptRect::NONE,
            preferences: SystemPreferences {
                pointer_kind: PointerKind::Coarse,
                ..SystemPreferences::default()
            },
            clipboard: None,
            events: Vec::with_capacity(32),
        }
    }

    #[must_use]
    pub const fn primary_window_id(&self) -> WindowId {
        self.primary_id
    }

    /// Returns `true` while an `ANativeWindow` surface is attached and valid for Vulkan rendering.
    #[must_use]
    pub const fn is_surface_ready(&self) -> bool {
        self.native_window.is_some()
    }

    /// Returns `true` while the Android Activity is in the foreground (`onResume`..`onPause`).
    #[must_use]
    pub const fn is_resumed(&self) -> bool {
        self.resumed
    }

    #[must_use]
    pub const fn logical_size(&self) -> Size {
        self.logical_size
    }

    #[must_use]
    pub const fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    #[must_use]
    pub const fn safe_area(&self) -> Edges {
        self.safe_area
    }

    #[must_use]
    pub const fn is_soft_keyboard_visible(&self) -> bool {
        self.soft_keyboard_visible
    }

    #[must_use]
    pub const fn ime_anchor(&self) -> Option<Rect> {
        self.ime_anchor.get()
    }

    /// Handles Android `APP_CMD_INIT_WINDOW` (`onNativeWindowCreated`).
    ///
    /// Emits [`AppLifecycle::SurfaceRecreated`] when reattaching after a background/surface-loss
    /// transition, followed by `Resized` and `RedrawRequested`.
    pub fn on_native_window_created(
        &mut self,
        a_native_window: *mut c_void,
        phys_width: u32,
        phys_height: u32,
        density_scale: f32,
    ) -> WindowId {
        let scale = density_scale.max(0.5);
        self.scale_factor = scale;
        self.logical_size = Size::new(
            (phys_width.max(1) as f32) / scale,
            (phys_height.max(1) as f32) / scale,
        );
        self.native_window = NonNull::new(a_native_window);
        if self.has_ever_had_surface {
            self.events
                .push(PlatformEvent::Lifecycle(AppLifecycle::SurfaceRecreated));
        }
        self.has_ever_had_surface = true;
        self.events.push(PlatformEvent::Resized {
            window: self.primary_id,
            logical_size: self.logical_size,
            scale_factor: self.scale_factor,
        });
        self.events.push(PlatformEvent::RedrawRequested {
            window: self.primary_id,
            present_time_ns: 0,
        });
        self.primary_id
    }

    /// Handles Android `APP_CMD_WINDOW_RESIZED` (orientation change, split-screen, foldables).
    pub fn on_native_window_resized(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        density_scale: f32,
    ) {
        let scale = density_scale.max(0.5);
        self.scale_factor = scale;
        self.logical_size = Size::new(
            (phys_width.max(1) as f32) / scale,
            (phys_height.max(1) as f32) / scale,
        );
        self.events.push(PlatformEvent::Resized {
            window: self.primary_id,
            logical_size: self.logical_size,
            scale_factor: self.scale_factor,
        });
        self.events.push(PlatformEvent::RedrawRequested {
            window: self.primary_id,
            present_time_ns: 0,
        });
    }

    /// Handles Android `APP_CMD_TERM_WINDOW` (`onNativeWindowDestroyed`).
    ///
    /// Immediately clears the `ANativeWindow` pointer and emits [`AppLifecycle::SurfaceLost`] so
    /// the Vulkan renderer tears down its `VkSwapchainKHR` before Android reclaims the surface.
    pub fn on_native_window_destroyed(&mut self) {
        self.native_window = None;
        self.events
            .push(PlatformEvent::Lifecycle(AppLifecycle::SurfaceLost));
    }

    /// Translates an Android `NativeActivity`/`GameActivity` lifecycle command into `PlatformEvent`s.
    pub fn on_lifecycle(&mut self, cmd: AndroidLifecycleCommand) {
        match cmd {
            AndroidLifecycleCommand::Start => {}
            AndroidLifecycleCommand::Resume => {
                self.resumed = true;
                self.events
                    .push(PlatformEvent::Lifecycle(AppLifecycle::Active));
                if self.is_surface_ready() {
                    self.events.push(PlatformEvent::RedrawRequested {
                        window: self.primary_id,
                        present_time_ns: 0,
                    });
                }
            }
            AndroidLifecycleCommand::Pause | AndroidLifecycleCommand::Stop => {
                self.resumed = false;
                self.events
                    .push(PlatformEvent::Lifecycle(AppLifecycle::Backgrounded));
            }
            AndroidLifecycleCommand::Destroy => {
                self.resumed = false;
                self.native_window = None;
                self.events.push(PlatformEvent::CloseRequested {
                    window: self.primary_id,
                });
            }
            AndroidLifecycleCommand::LowMemory => {
                self.events
                    .push(PlatformEvent::Lifecycle(AppLifecycle::LowMemory));
            }
            AndroidLifecycleCommand::FocusChanged(focused) => {
                self.events.push(PlatformEvent::FocusChanged {
                    window: self.primary_id,
                    focused,
                });
            }
            AndroidLifecycleCommand::ConfigurationChanged {
                scale_factor,
                color_scheme,
                reduced_motion,
                high_contrast,
            } => {
                self.scale_factor = scale_factor.max(0.5);
                self.preferences.color_scheme = color_scheme;
                self.preferences.reduced_motion = reduced_motion;
                self.preferences.high_contrast = high_contrast;
                self.events
                    .push(PlatformEvent::PreferencesChanged(self.preferences));
            }
        }
    }

    /// Updates `DisplayCutout` / status-bar / gesture-bar / IME safe-area insets in logical dp.
    pub fn on_safe_area_insets(&mut self, insets: Edges) {
        if self.safe_area != insets {
            self.safe_area = insets;
            self.events.push(PlatformEvent::SafeAreaChanged {
                window: self.primary_id,
                insets,
            });
        }
    }

    /// Routes a physical-pixel Android `AMotionEvent` touch sample into logical coordinates.
    pub fn on_touch(&mut self, pointer_id: i32, phase: TouchPhase, physical_pos: Point) {
        let scale = self.scale_factor.max(0.5);
        self.events.push(PlatformEvent::Touch {
            window: self.primary_id,
            id: pointer_id,
            phase,
            position: Point::new(physical_pos.x / scale, physical_pos.y / scale),
        });
    }

    /// Feeds Android soft-keyboard / Gboard IME preedit composition text.
    pub fn on_ime_preedit(&mut self, text: String, cursor: Option<(usize, usize)>) {
        self.events.push(PlatformEvent::Ime {
            window: self.primary_id,
            event: ImeEvent::Preedit { text, cursor },
        });
    }

    /// Feeds committed text from Android IME (`InputConnection.commitText`).
    pub fn on_ime_commit(&mut self, text: String) {
        self.events.push(PlatformEvent::Ime {
            window: self.primary_id,
            event: ImeEvent::Commit(text),
        });
    }

    /// Routes an Android hardware or soft keyboard key event (`AKeyEvent`).
    pub fn on_key(&mut self, key: Key, pressed: bool, modifiers: Modifiers, text: Option<String>) {
        self.events.push(PlatformEvent::KeyInput {
            window: self.primary_id,
            key,
            pressed,
            repeat: false,
            modifiers,
            text,
        });
    }

    /// Requests showing or hiding the Android soft keyboard (`InputMethodManager`) with anchor box.
    pub fn set_soft_keyboard_visible(&mut self, visible: bool, anchor: Option<Rect>) {
        self.soft_keyboard_visible = visible;
        self.ime_anchor = if visible {
            OptRect::from_option(anchor)
        } else {
            OptRect::NONE
        };
        let ime_ev = if visible {
            ImeEvent::Enabled
        } else {
            ImeEvent::Disabled
        };
        self.events.push(PlatformEvent::Ime {
            window: self.primary_id,
            event: ime_ev,
        });
    }

    /// Drains all queued Android platform events into `out`.
    pub fn drain_events(&mut self, out: &mut Vec<PlatformEvent>) {
        out.append(&mut self.events);
    }
}

impl PlatformBackend for AndroidPlatform {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        // Android owns the Activity's single ANativeWindow surface; configure logical fallback size.
        self.logical_size = config.size;
        Ok(self.primary_id)
    }

    fn set_title(&mut self, _window: WindowId, _title: &str) {}
    fn set_cursor(&mut self, _window: WindowId, _shape: CursorShape) {}

    fn request_redraw(&mut self, window: WindowId) {
        if window == self.primary_id && self.is_surface_ready() {
            self.events.push(PlatformEvent::RedrawRequested {
                window,
                present_time_ns: 0,
            });
        }
    }

    fn start_window_drag(&mut self, _window: WindowId) {}

    fn set_clipboard_text(&mut self, text: String) {
        self.clipboard = Some(text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard.clone()
    }

    fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle> {
        if window == self.primary_id {
            self.native_window.map(|nn| RawSurfaceHandle::Android {
                a_native_window: nn.as_ptr(),
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_lifecycle_surface_insets_touch_and_ime_flow() {
        let mut android = AndroidPlatform::new();
        assert_eq!(android.preferences().pointer_kind, PointerKind::Coarse);
        assert!(!android.is_surface_ready());

        // 1. NativeActivity creates surface at 3x density (1170x2532 -> 390x844 dp).
        let fake_window = 0x1234_usize as *mut c_void;
        let win_id = android.on_native_window_created(fake_window, 1170, 2532, 3.0);
        assert!(android.is_surface_ready());
        assert_eq!(android.logical_size(), Size::new(390.0, 844.0));
        assert!(matches!(
            android.surface_handle(win_id),
            Some(RawSurfaceHandle::Android { a_native_window }) if a_native_window == fake_window
        ));

        // 2. Resume + safe-area insets (notch + gesture nav bar) + touch scaling + soft IME.
        android.on_lifecycle(AndroidLifecycleCommand::Resume);
        assert!(android.is_resumed());
        android.on_safe_area_insets(Edges::new(48.0, 0.0, 34.0, 0.0));
        android.on_touch(1, TouchPhase::Started, Point::new(300.0, 600.0));
        android.set_soft_keyboard_visible(true, Some(Rect::new(16.0, 420.0, 358.0, 44.0)));
        android.on_ime_preedit(String::from("прив"), Some((4, 4)));
        android.on_ime_commit(String::from("привет"));

        let mut events = Vec::new();
        android.drain_events(&mut events);
        assert!(events.iter().any(|e| matches!(
            e,
            PlatformEvent::SafeAreaChanged { insets, .. } if *insets == Edges::new(48.0, 0.0, 34.0, 0.0)
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            PlatformEvent::Touch { id: 1, phase: TouchPhase::Started, position, .. }
                if (*position - Point::new(100.0, 200.0)).x.abs() < 1e-3
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            PlatformEvent::Ime { event: ImeEvent::Commit(s), .. } if s == "привет"
        )));

        // 3. Suspend + SurfaceLost + LowMemory -> SurfaceRecreated cleanly!
        android.on_lifecycle(AndroidLifecycleCommand::Pause);
        android.on_native_window_destroyed();
        android.on_lifecycle(AndroidLifecycleCommand::LowMemory);
        assert!(!android.is_surface_ready());
        assert!(android.surface_handle(win_id).is_none());

        android.on_native_window_created(fake_window, 1170, 2532, 3.0);
        android.on_lifecycle(AndroidLifecycleCommand::Resume);

        events.clear();
        android.drain_events(&mut events);
        assert!(events.contains(&PlatformEvent::Lifecycle(AppLifecycle::Backgrounded)));
        assert!(events.contains(&PlatformEvent::Lifecycle(AppLifecycle::SurfaceLost)));
        assert!(events.contains(&PlatformEvent::Lifecycle(AppLifecycle::LowMemory)));
        assert!(events.contains(&PlatformEvent::Lifecycle(AppLifecycle::SurfaceRecreated)));
        assert!(events.contains(&PlatformEvent::Lifecycle(AppLifecycle::Active)));
    }
}
