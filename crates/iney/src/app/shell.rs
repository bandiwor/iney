//! Native window chrome ([`Shell`]), reactive toast controller ([`ToastController`]), and
//! scoped translation shorthand ([`t`]).

use iney_core::View;
#[cfg(feature = "ui")]
use iney_core::col;
#[cfg(feature = "i18n")]
use iney_i18n::I18n;
#[cfg(feature = "i18n")]
use iney_reactive::use_context;
#[cfg(feature = "ui")]
use iney_reactive::{Signal, create_signal};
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

/// Reactive toast notification controller automatically provided in context by [`Shell::desktop`].
#[cfg(feature = "ui")]
#[derive(Debug, Clone, Copy)]
pub struct ToastController {
    current: Signal<Option<ToastItem>>,
    next_id: Signal<u64>,
}

#[cfg(feature = "ui")]
impl ToastController {
    pub fn new() -> Self {
        Self {
            current: create_signal(None),
            next_id: create_signal(1),
        }
    }

    /// Underlying reactive toast signal for custom toast layers.
    pub const fn signal(self) -> Signal<Option<ToastItem>> {
        self.current
    }

    /// Displays a toast notification with the given `tone` and `message`.
    pub fn push(self, tone: ToastTone, message: impl Into<String>) {
        let id = self.next_id.get_untracked();
        self.next_id.set(id.wrapping_add(1));
        self.current.set(Some(ToastItem {
            id,
            message: message.into(),
            tone,
        }));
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

    /// Dismisses any visible toast banner immediately.
    pub fn dismiss(self) {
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
