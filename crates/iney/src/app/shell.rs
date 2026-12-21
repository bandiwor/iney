//! Native window chrome ([`Shell`]), reactive toast controller ([`ToastController`]), and
//! scoped translation shorthand ([`t`]).

#[cfg(feature = "ui")]
use std::time::Duration;

use iney_core::View;
#[cfg(feature = "ui")]
use iney_core::col;
#[cfg(feature = "i18n")]
use iney_i18n::I18n;
#[cfg(feature = "i18n")]
use iney_reactive::use_context;
#[cfg(feature = "ui")]
use iney_reactive::{Signal, create_signal, on_cleanup};
#[cfg(feature = "ui")]
use iney_runtime::{CancelHandle, sleep, spawn_local};
#[cfg(feature = "ui")]
use iney_ui::{ToastItem, ToastTone, titlebar, toast_banner, toast_layer};

use super::AppContext;

#[cfg(feature = "ui")]
type SlotBuilderFn = Box<dyn FnOnce(&AppContext) -> View>;
#[cfg(feature = "ui")]
type ShortcutFn = Box<dyn Fn(iney_platform::Key, iney_platform::Modifiers) -> bool>;

/// Translates `key` reactively using the active [`I18n`] instance from scoped context.
#[cfg(feature = "i18n")]
pub fn t(key: &str) -> String {
    use_context::<I18n>().t(key)
}

/// Default auto-dismiss duration for transient toast notifications (`3.5` seconds).
#[cfg(feature = "ui")]
pub const DEFAULT_TOAST_DURATION: Duration = Duration::from_millis(3500);

/// Reactive toast notification controller automatically provided per window by [`Shell::desktop`].
///
/// Toasts pushed via [`Self::push`], [`Self::info`], [`Self::success`], [`Self::warning`], and
/// [`Self::danger`] automatically dismiss after [`DEFAULT_TOAST_DURATION`] without polling
/// (`0.0%` CPU once dismissed). Use [`Self::push_with_duration`] or [`Self::push_persistent`] for
/// custom lifetimes.
#[cfg(feature = "ui")]
#[derive(Debug, Clone, Copy)]
pub struct ToastController {
    current: Signal<Option<ToastItem>>,
    next_id: Signal<u64>,
    dismiss_timer: Signal<Option<CancelHandle>>,
}

#[cfg(feature = "ui")]
impl ToastController {
    pub fn new() -> Self {
        let dismiss_timer: Signal<Option<CancelHandle>> = create_signal(None);
        on_cleanup(move || {
            let _ = dismiss_timer.try_update(|slot| {
                if let Some(handle) = slot.take() {
                    handle.cancel();
                }
            });
        });
        Self {
            current: create_signal(None),
            next_id: create_signal(1),
            dismiss_timer,
        }
    }

    /// Underlying reactive toast signal for custom toast layers.
    pub const fn signal(self) -> Signal<Option<ToastItem>> {
        self.current
    }

    /// Displays a toast notification with the given `tone` and `message`, auto-dismissing after
    /// [`DEFAULT_TOAST_DURATION`].
    pub fn push(self, tone: ToastTone, message: impl Into<String>) {
        self.push_with_duration(tone, message, Some(DEFAULT_TOAST_DURATION));
    }

    /// Displays a persistent toast notification that stays visible until dismissed explicitly.
    pub fn push_persistent(self, tone: ToastTone, message: impl Into<String>) {
        self.push_with_duration(tone, message, None);
    }

    /// Displays a toast notification with an optional auto-dismiss `duration` (`None` = persistent).
    pub fn push_with_duration(
        self,
        tone: ToastTone,
        message: impl Into<String>,
        duration: Option<Duration>,
    ) {
        let _ = self.dismiss_timer.try_update(|slot| {
            if let Some(prev) = slot.take() {
                prev.cancel();
            }
        });
        let id = self.next_id.get_untracked();
        self.next_id.set(id.wrapping_add(1));
        self.current.set(Some(ToastItem {
            id,
            message: message.into(),
            tone,
        }));
        if let Some(dur) = duration {
            let current = self.current;
            let dismiss_timer = self.dismiss_timer;
            let handle = spawn_local(async move {
                sleep(dur).await;
                let cleared = current
                    .try_update(|slot| {
                        if slot.as_ref().is_some_and(|item| item.id == id) {
                            *slot = None;
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if cleared {
                    let _ = dismiss_timer.try_update(|slot| *slot = None);
                }
            });
            let _ = self
                .dismiss_timer
                .try_update(|slot| *slot = Some(handle.cancel_handle()));
        }
    }

    pub fn info(self, message: impl Into<String>) {
        self.push(ToastTone::Info, message);
    }

    pub fn success(self, message: impl Into<String>) {
        self.push(ToastTone::Success, message);
    }

    pub fn warning(self, message: impl Into<String>) {
        self.push(ToastTone::Warning, message);
    }

    pub fn danger(self, message: impl Into<String>) {
        self.push(ToastTone::Danger, message);
    }

    /// Dismisses any visible toast banner immediately and cancels any pending auto-dismiss timer.
    pub fn dismiss(self) {
        let _ = self.dismiss_timer.try_update(|slot| {
            if let Some(prev) = slot.take() {
                prev.cancel();
            }
        });
        self.current.set(None);
    }
}

#[cfg(feature = "ui")]
impl Default for ToastController {
    fn default() -> Self {
        Self::new()
    }
}

/// Optional application window shell wrapping the root view.
///
/// Use [`Shell::none`] for complete custom chrome (0 extra nodes) or [`Shell::desktop`] (requires
/// the `ui` feature) for an out-of-the-box themed background, adaptive CSD/SSD titlebar, and
/// floating toast layer.
pub struct Shell {
    pub(super) kind: ShellKind,
}

pub(super) enum ShellKind {
    None,
    #[cfg(feature = "ui")]
    Desktop(DesktopShellConfig),
}

#[cfg(feature = "ui")]
pub(super) struct DesktopShellConfig {
    show_titlebar: bool,
    subtitle: Option<String>,
    titlebar_center: Option<SlotBuilderFn>,
    titlebar_right: Option<SlotBuilderFn>,
    header: Option<SlotBuilderFn>,
    footer: Option<SlotBuilderFn>,
    shortcuts: Option<ShortcutFn>,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ShellKind::None => f.write_str("Shell::None"),
            #[cfg(feature = "ui")]
            ShellKind::Desktop(cfg) => f
                .debug_struct("Shell::Desktop")
                .field("show_titlebar", &cfg.show_titlebar)
                .field("subtitle", &cfg.subtitle)
                .finish_non_exhaustive(),
        }
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::none()
    }
}

impl Shell {
    /// Raw root view with zero shell wrapper nodes (0 B overhead).
    pub const fn none() -> Self {
        Self {
            kind: ShellKind::None,
        }
    }

    /// Standard native desktop shell: themed background, adaptive CSD/SSD `titlebar`,
    /// content region, and floating `toast_layer` with [`ToastController`] in context.
    #[cfg(feature = "ui")]
    pub const fn desktop() -> Self {
        Self {
            kind: ShellKind::Desktop(DesktopShellConfig {
                show_titlebar: true,
                subtitle: None,
                titlebar_center: None,
                titlebar_right: None,
                header: None,
                footer: None,
                shortcuts: None,
            }),
        }
    }

    /// Sets an optional subtitle shown in the desktop titlebar.
    #[cfg(feature = "ui")]
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.subtitle = Some(subtitle.into());
        }
        self
    }

    /// Inserts a custom view inside the center slot of the desktop CSD titlebar (e.g. a Quick Open
    /// command palette trigger pill or workspace search bar).
    #[cfg(feature = "ui")]
    pub fn with_titlebar_center(
        mut self,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.titlebar_center = Some(Box::new(build));
        }
        self
    }

    /// Inserts custom controls on the right side of the desktop CSD titlebar (before window controls).
    #[cfg(feature = "ui")]
    pub fn with_titlebar_right(
        mut self,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.titlebar_right = Some(Box::new(build));
        }
        self
    }

    /// Registers a window-wide keyboard shortcut handler (`Ctrl+P`, `Ctrl+S`, `Ctrl+F`, etc.)
    /// active even when no widget currently holds focus or when an unhandled combo bubbles out
    /// of a text field.
    #[cfg(feature = "ui")]
    pub fn with_shortcuts(
        mut self,
        f: impl Fn(iney_platform::Key, iney_platform::Modifiers) -> bool + 'static,
    ) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.shortcuts = Some(Box::new(f));
        }
        self
    }

    /// Hides the built-in CSD titlebar while keeping themed background and toast layer.
    #[cfg(feature = "ui")]
    pub fn without_titlebar(mut self) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.show_titlebar = false;
        }
        self
    }

    /// Inserts a persistent header/navigation bar below the titlebar and above the main view.
    #[cfg(feature = "ui")]
    pub fn with_header(mut self, build: impl FnOnce(&AppContext) -> View + 'static) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.header = Some(Box::new(build));
        }
        self
    }

    /// Inserts a persistent footer/status bar below the main view.
    #[cfg(feature = "ui")]
    pub fn with_footer(mut self, build: impl FnOnce(&AppContext) -> View + 'static) -> Self {
        if let ShellKind::Desktop(cfg) = &mut self.kind {
            cfg.footer = Some(Box::new(build));
        }
        self
    }

    /// Wraps `content` in this shell's window chrome (can also be reused inside child windows).
    #[allow(unused_variables)]
    pub fn wrap(self, ctx: &AppContext, content: View) -> View {
        match self.kind {
            ShellKind::None => content,
            #[cfg(feature = "ui")]
            ShellKind::Desktop(cfg) => {
                let theme = ctx.theme();
                let toasts = ctx.toasts().unwrap_or_default();
                let mut root = col().w_full().h_full().bind_bg(move || theme.get().bg);

                if cfg.show_titlebar {
                    let sub = cfg
                        .subtitle
                        .or_else(|| ctx.subtitle().map(ToOwned::to_owned));
                    let center = cfg.titlebar_center.map(|f| f(ctx));
                    let right = cfg.titlebar_right.map(|f| f(ctx));
                    root = root.child(titlebar(
                        theme,
                        ctx.title(),
                        sub,
                        center,
                        right,
                        ctx.decoration_mode(),
                        ctx.window_commands(),
                    ));
                }
                if let Some(header_fn) = cfg.header {
                    root = root.child(header_fn(ctx));
                }
                root = root.child(
                    col()
                        .w_full()
                        .flex_grow(1.0)
                        .min_h(0.0)
                        .clip()
                        .child(content),
                );
                if let Some(footer_fn) = cfg.footer {
                    root = root.child(footer_fn(ctx));
                }
                let mut shell_view = toast_layer(root, toast_banner(theme, toasts.signal()));
                if let Some(sc) = cfg.shortcuts {
                    shell_view = shell_view.on_shortcut(sc);
                }
                shell_view
            }
        }
    }
}
