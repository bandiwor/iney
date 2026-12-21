use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use iney_math::Color;
use iney_platform::{WindowConfig, WindowId};
use iney_reactive::Signal;

use super::PerfTelemetry;
use crate::builder::View;
use crate::scene::Scene;

/// Builder callback invoked inside a newly created child window's isolated reactive scope.
pub type WindowBuilderFn = Box<dyn FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> View>;

/// Request describing a secondary OS window (child, utility palette, or modal dialog) sharing the
/// application's GPU device, [`iney_text::TextEngine`] / glyph atlas, and root reactive context.
pub struct WindowOpenRequest {
    pub config: WindowConfig,
    pub clear_color: Color,
    pub build: WindowBuilderFn,
}

impl std::fmt::Debug for WindowOpenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowOpenRequest")
            .field("config", &self.config)
            .field("clear_color", &self.clear_color)
            .finish_non_exhaustive()
    }
}

pub(crate) enum WindowManagerCmd {
    Open {
        slot: Rc<Cell<Option<WindowId>>>,
        request: WindowOpenRequest,
    },
    Close(WindowId),
    CloseHandle(Rc<Cell<Option<WindowId>>>),
    SetTitle(WindowId, String),
    SetTitleHandle(Rc<Cell<Option<WindowId>>>, String),
}

struct WindowManagerInner {
    queue: Vec<WindowManagerCmd>,
    open_windows: HashSet<WindowId>,
    primary_window: Option<WindowId>,
}

/// Shared handle automatically provided in the application's root reactive scope (`use_context::<WindowManager>()`)
/// for dynamically opening, retitling, and closing secondary OS windows.
#[derive(Clone)]
pub struct WindowManager {
    inner: Rc<RefCell<WindowManagerInner>>,
}

impl std::fmt::Debug for WindowManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("WindowManager")
            .field("primary_window", &inner.primary_window)
            .field("open_count", &inner.open_windows.len())
            .field("pending_cmds", &inner.queue.len())
            .finish()
    }
}

impl WindowManager {
    pub(crate) fn new(primary: WindowId) -> Self {
        let mut open = HashSet::new();
        open.insert(primary);
        Self {
            inner: Rc::new(RefCell::new(WindowManagerInner {
                queue: Vec::new(),
                open_windows: open,
                primary_window: Some(primary),
            })),
        }
    }

    /// Returns the primary application window's [`WindowId`].
    #[must_use]
    pub fn primary_window(&self) -> Option<WindowId> {
        self.inner.borrow().primary_window
    }

    /// Returns `true` if `id` currently corresponds to an open window.
    #[must_use]
    pub fn is_open(&self, id: WindowId) -> bool {
        self.inner.borrow().open_windows.contains(&id)
    }

    /// Number of currently open windows tracked by this host.
    #[must_use]
    pub fn open_count(&self) -> usize {
        self.inner.borrow().open_windows.len()
    }

    /// Queues creation of a new OS window (child, utility, or modal) sharing the app's GPU device,
    /// `TextEngine`, and root reactive context, with an isolated `Scene` and `ScopeId`.
    pub fn open_window(
        &self,
        config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(WindowId, Signal<PerfTelemetry>, &Scene) -> View + 'static,
    ) -> WindowHandle {
        let slot = Rc::new(Cell::new(None));
        self.inner.borrow_mut().queue.push(WindowManagerCmd::Open {
            slot: Rc::clone(&slot),
            request: WindowOpenRequest {
                config,
                clear_color,
                build: Box::new(build),
            },
        });
        WindowHandle {
            id: slot,
            manager: self.clone(),
        }
    }

    /// Requests closing the window identified by `id`.
    pub fn close_window(&self, id: WindowId) {
        self.inner
            .borrow_mut()
            .queue
            .push(WindowManagerCmd::Close(id));
    }

    /// Updates the native OS title bar text of `id`.
    pub fn set_title(&self, id: WindowId, title: impl Into<String>) {
        self.inner
            .borrow_mut()
            .queue
            .push(WindowManagerCmd::SetTitle(id, title.into()));
    }

    pub(crate) fn register_open(&self, id: WindowId) {
        self.inner.borrow_mut().open_windows.insert(id);
    }

    pub(crate) fn unregister_open(&self, id: WindowId) {
        self.inner.borrow_mut().open_windows.remove(&id);
    }

    pub(crate) fn drain_commands(&self, out: &mut Vec<WindowManagerCmd>) {
        out.append(&mut self.inner.borrow_mut().queue);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn has_pending_commands(&self) -> bool {
        !self.inner.borrow().queue.is_empty()
    }
}

/// Handle to a dynamically opened window returned by [`WindowManager::open_window`].
///
/// Its OS [`WindowId`] resolves as soon as the desktop loop or [`super::HeadlessApp`] creates the
/// window (before the window's first rendered frame). Methods like [`Self::close`] and
/// [`Self::set_title`] work immediately even if called in the same callback turn before the OS
/// handle resolves.
#[derive(Clone)]
pub struct WindowHandle {
    id: Rc<Cell<Option<WindowId>>>,
    manager: WindowManager,
}

impl std::fmt::Debug for WindowHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowHandle")
            .field("id", &self.id.get())
            .finish_non_exhaustive()
    }
}

impl WindowHandle {
    /// Returns the OS [`WindowId`] once the host has created the window.
    #[must_use]
    pub fn id(&self) -> Option<WindowId> {
        self.id.get()
    }

    /// Returns `true` if this window has been created and is still open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.id.get().is_some_and(|id| self.manager.is_open(id))
    }

    /// Requests closing this window (disposing its isolated reactive scope and scene).
    pub fn close(&self) {
        if let Some(id) = self.id.get() {
            self.manager.close_window(id);
        } else {
            self.manager
                .inner
                .borrow_mut()
                .queue
                .push(WindowManagerCmd::CloseHandle(Rc::clone(&self.id)));
        }
    }

    /// Updates this window's native OS title.
    pub fn set_title(&self, title: impl Into<String>) {
        let title = title.into();
        if let Some(id) = self.id.get() {
            self.manager.set_title(id, title);
        } else {
            self.manager
                .inner
                .borrow_mut()
                .queue
                .push(WindowManagerCmd::SetTitleHandle(Rc::clone(&self.id), title));
        }
    }
}
