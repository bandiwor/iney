//! Deterministic headless testing harness sharing the exact [`App`](crate::app::App)
//! configuration pipeline — semantic queries, simulated input, animation stepping, PNG snapshots,
//! and translation auditing without a display server or GPU.

use std::ops::{Deref, DerefMut};

use iney_core::app::WindowManager;
use iney_core::scene::NodeContent;
pub use iney_core::{HeadlessApp, has_active_animations, reset_animations};
use iney_core::{NodeId, Role};
#[cfg(feature = "db")]
use iney_db::Database;
#[cfg(feature = "i18n")]
use iney_i18n::{AuditReport, I18n, LocaleId};
use iney_math::Point;
use iney_platform::WindowId;
use iney_reactive::{ScopeId, try_use_context, use_context, with_scope};
#[cfg(feature = "router")]
use iney_router::Router;
#[cfg(feature = "storage")]
use iney_storage::KvStore;
#[cfg(feature = "ui")]
use iney_ui::Theme;

/// Headless application runner constructed via [`App::into_headless`](crate::app::App::into_headless)
/// or [`App::into_headless_view`](crate::app::App::into_headless_view).
///
/// Derefs directly to [`HeadlessApp`] while adding semantic lookup helpers and direct access to
/// the application's configured subsystems (`theme`, `i18n`, `router`, `storage`).
pub struct TestApp {
    inner: HeadlessApp,
    root_scope: ScopeId,
    windows: WindowManager,
    #[cfg(feature = "ui")]
    theme: Option<Theme>,
    #[cfg(feature = "i18n")]
    i18n: Option<I18n>,
    #[cfg(feature = "router")]
    router: Option<Router>,
    #[cfg(feature = "storage")]
    storage: Option<KvStore>,
    #[cfg(feature = "db")]
    database: Option<Database>,
}

impl std::fmt::Debug for TestApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestApp")
            .field("scene", self.inner.scene())
            .finish_non_exhaustive()
    }
}

impl Deref for TestApp {
    type Target = HeadlessApp;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for TestApp {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl TestApp {
    #[allow(clippy::too_many_arguments)]
    pub(crate) const fn from_parts(
        inner: HeadlessApp,
        root_scope: ScopeId,
        windows: WindowManager,
        #[cfg(feature = "ui")] theme: Option<Theme>,
        #[cfg(feature = "i18n")] i18n: Option<I18n>,
        #[cfg(feature = "router")] router: Option<Router>,
        #[cfg(feature = "storage")] storage: Option<KvStore>,
        #[cfg(feature = "db")] database: Option<Database>,
    ) -> Self {
        Self {
            inner,
            root_scope,
            windows,
            #[cfg(feature = "ui")]
            theme,
            #[cfg(feature = "i18n")]
            i18n,
            #[cfg(feature = "router")]
            router,
            #[cfg(feature = "storage")]
            storage,
            #[cfg(feature = "db")]
            database,
        }
    }

    /// Consumes this wrapper and returns the underlying [`HeadlessApp`].
    pub fn into_inner(self) -> HeadlessApp {
        self.inner
    }

    /// Returns the shared [`WindowManager`] for inspecting/driving multi-window commands.
    pub fn windows(&self) -> WindowManager {
        self.windows.clone()
    }

    /// Looks up a typed service provided via `.provide(...)` or `.provide_with(...)` in the app's
    /// root reactive scope.
    pub fn use_context<T: Clone + 'static>(&self) -> T {
        with_scope(self.root_scope, use_context::<T>)
    }

    /// Fallible lookup for a typed service provided in the app's root reactive scope.
    pub fn try_use_context<T: Clone + 'static>(&self) -> Option<T> {
        with_scope(self.root_scope, try_use_context::<T>)
    }

    #[cfg(feature = "ui")]
    pub const fn theme(&self) -> Option<Theme> {
        self.theme
    }

    #[cfg(feature = "i18n")]
    pub fn i18n(&self) -> Option<&I18n> {
        self.i18n.as_ref()
    }

    #[cfg(feature = "router")]
    pub fn router(&self) -> Option<&Router> {
        self.router.as_ref()
    }

    #[cfg(feature = "storage")]
    pub fn storage(&self) -> Option<&KvStore> {
        self.storage.as_ref()
    }

    #[cfg(feature = "db")]
    pub fn db(&self) -> Option<&Database> {
        self.database.as_ref()
    }

    /// Finds the first visible node matching `role`.
    pub fn find_by_role(&self, role: Role) -> Option<NodeId> {
        self.inner
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.role == role)
            .map(|(id, _)| id)
    }

    /// Finds the first visible node with accessible `aria_label == label`.
    pub fn find_by_label(&self, label: &str) -> Option<NodeId> {
        self.inner
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.label() == Some(label))
            .map(|(id, _)| id)
    }

    /// Finds the first visible `Role::Button` with accessible `aria_label == label`.
    pub fn find_button(&self, label: &str) -> Option<NodeId> {
        self.inner
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some(label)
            })
            .map(|(id, _)| id)
    }

    /// Clicks the center of the first visible node with `aria_label == label` and renders a frame.
    pub fn click_label(&mut self, label: &str) -> bool {
        let Some(id) = self.find_by_label(label) else {
            return false;
        };
        let pt: Point = self.inner.scene().node_rect(id).center();
        self.inner.click(pt);
        let _ = self.inner.render_frame();
        true
    }

    /// Clicks the center of the first visible button with `aria_label == label`, steps active
    /// spring animations to settlement, and renders a frame.
    pub fn click_button(&mut self, label: &str) -> bool {
        let Some(id) = self.find_button(label) else {
            return false;
        };
        let pt: Point = self.inner.scene().node_rect(id).center();
        self.inner.click(pt);
        self.step_until_settled(60);
        let _ = self.inner.render_frame();
        true
    }

    /// Steps active animations at 60 Hz until all springs settle or `max_steps` is reached.
    pub fn step_until_settled(&mut self, max_steps: usize) -> usize {
        let mut steps = 0;
        while steps < max_steps && self.inner.step_animations(1.0 / 60.0) {
            steps += 1;
        }
        steps
    }

    /// Collects all visible `Text` node strings currently rendered in the scene.
    pub fn all_texts(&self) -> Vec<String> {
        self.inner
            .scene()
            .iter_nodes()
            .filter_map(|(_, n)| {
                if !n.is_visible() {
                    return None;
                }
                match &n.content {
                    NodeContent::Text(t) => Some(t.text.clone()),
                    _ => None,
                }
            })
            .collect()
    }

    /// Returns `true` if any visible `Text` node contains `needle`.
    pub fn has_text(&self, needle: &str) -> bool {
        self.all_texts().iter().any(|s| s.contains(needle))
    }

    /// Finds the first visible `Role::Button` with accessible `aria_label == label` inside `window`.
    pub fn find_button_in(&self, window: WindowId, label: &str) -> Option<NodeId> {
        self.inner
            .window_scene(window)?
            .iter_nodes()
            .find_map(|(id, n)| {
                (n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some(label))
                .then_some(id)
            })
    }

    /// Clicks the center of the first visible button with `aria_label == label` inside `window`,
    /// steps active spring animations, and renders all open windows.
    pub fn click_button_in(&mut self, window: WindowId, label: &str) -> bool {
        let Some(id) = self.find_button_in(window, label) else {
            return false;
        };
        let Some(scene) = self.inner.window_scene(window) else {
            return false;
        };
        let pt: Point = scene.node_rect(id).center();
        self.inner.click_in(window, pt);
        self.step_until_settled(60);
        let _ = self.inner.render_all_windows();
        true
    }

    /// Collects all visible `Text` node strings currently rendered inside `window`.
    pub fn all_texts_in(&self, window: WindowId) -> Vec<String> {
        let Some(scene) = self.inner.window_scene(window) else {
            return Vec::new();
        };
        scene
            .iter_nodes()
            .filter_map(|(_, n)| {
                if !n.is_visible() {
                    return None;
                }
                match &n.content {
                    NodeContent::Text(t) => Some(t.text.clone()),
                    _ => None,
                }
            })
            .collect()
    }

    /// Returns `true` if any visible `Text` node inside `window` contains `needle`.
    pub fn has_text_in(&self, window: WindowId, needle: &str) -> bool {
        self.all_texts_in(window).iter().any(|s| s.contains(needle))
    }

    /// Audits the configured translation catalog against `base_locale` for missing keys and
    /// placeholder mismatches.
    #[cfg(feature = "i18n")]
    pub fn audit_translations(&self, base_locale: &str) -> Option<AuditReport> {
        let base = LocaleId::new(base_locale);
        self.i18n
            .as_ref()
            .map(|i| i.shared_catalog().read(|c| c.audit(&base)))
    }
}
