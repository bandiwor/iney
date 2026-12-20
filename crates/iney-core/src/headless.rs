//! Style-agnostic headless behavioral primitives for building custom UIs and design systems
//! atop `iney-core` without depending on `iney-ui`.
//!
//! Provides:
//! - [`FieldValidation`]: `:user-invalid` form validation (silent until blur/submit, clears immediately when fixed).
//! - [`RovingNav`]: keyboard navigation (`Arrow*`, `Home`, `End`, `PageUp`/`PageDown`, `Enter`/`Space`)
//!   for custom lists, tables, trees, menus, and toolbars.
//! - [`Disclosure`]: open/closed + anchor + light-dismiss wiring for custom popovers, dropdowns, and dialogs.
//! - [`SelectionState`]: single- and multi-item reactive selection model.

use std::rc::Rc;

use iney_math::Color;
use iney_platform::Key;
use iney_reactive::{Signal, batch, create_signal};

use crate::NodeId;
use crate::builder::{View, modal_dialog, popover};
use crate::style::AnchorPlacement;

/// Headless `:user-invalid` form field validation controller.
///
/// Validation stays quiet while the user types for the first time, activates on [`Self::mark_blurred`]
/// or [`Self::mark_submitted`], and clears reactively the moment the underlying value becomes valid.
#[derive(Clone)]
pub struct FieldValidation {
    touched: Signal<bool>,
    submitted: Signal<bool>,
    validate: Rc<dyn Fn() -> Option<String>>,
}

impl std::fmt::Debug for FieldValidation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldValidation")
            .field("touched", &self.touched.get_untracked())
            .field("submitted", &self.submitted.get_untracked())
            .finish_non_exhaustive()
    }
}

impl FieldValidation {
    /// Creates a validation controller driven by an arbitrary reactive closure returning
    /// `Some(message)` when invalid or `None` when valid.
    pub fn new(validate: impl Fn() -> Option<String> + 'static) -> Self {
        Self {
            touched: create_signal(false),
            submitted: create_signal(false),
            validate: Rc::new(validate),
        }
    }

    /// Convenience constructor validating a reactive `Signal<T>` value.
    pub fn for_signal<T: Clone + 'static>(
        value: Signal<T>,
        validate: impl Fn(&T) -> Option<String> + 'static,
    ) -> Self {
        Self::new(move || value.with(|v| validate(v)))
    }

    /// Marks the field as interacted/blurred so validation errors become visible.
    pub fn mark_blurred(&self) {
        self.touched.set(true);
    }

    /// Marks the field as submitted and returns `true` if the field is currently valid.
    pub fn mark_submitted(&self) -> bool {
        self.submitted.set(true);
        (self.validate)().is_none()
    }

    /// Resets touched & submitted flags back to pristine state.
    pub fn reset(&self) {
        batch(|| {
            self.touched.set(false);
            self.submitted.set(false);
        });
    }

    /// Returns `true` if validation errors should currently be displayed (`:user-invalid`).
    pub fn should_show_error(&self) -> bool {
        self.touched.get() || self.submitted.get()
    }

    /// Evaluates the underlying validator unconditionally (even before blur/submit).
    pub fn raw_error(&self) -> Option<String> {
        (self.validate)()
    }

    /// Returns the error message to display (`None` until blurred or submitted, then live-reactive).
    pub fn visible_error(&self) -> Option<String> {
        if self.should_show_error() {
            (self.validate)()
        } else {
            None
        }
    }

    /// Returns `true` when [`Self::visible_error`] is `Some`.
    pub fn is_invalid(&self) -> bool {
        self.visible_error().is_some()
    }

    /// Attaches `on_blur` + `bind_invalid` onto a custom input `View`.
    pub fn bind_input(&self, view: View) -> View {
        let on_blur_val = self.clone();
        let invalid_val = self.clone();
        view.on_blur(move || on_blur_val.mark_blurred())
            .bind_invalid(move || invalid_val.is_invalid())
    }
}

/// Primary keyboard navigation axis for [`RovingNav`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavOrientation {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

/// Action produced by [`RovingNav::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RovingAction {
    /// Active index moved to a new item.
    Moved(usize),
    /// User pressed `Enter` or `Space` to activate the active item.
    Activated(usize),
}

/// Style-agnostic roving keyboard navigation state for custom lists, menus, tabs, trees, and grids.
#[derive(Debug, Clone)]
pub struct RovingNav {
    pub active: Signal<Option<usize>>,
    pub count: Signal<usize>,
    orientation: NavOrientation,
    wrap: bool,
    page_step: usize,
}

impl RovingNav {
    pub fn new(initial_count: usize, orientation: NavOrientation) -> Self {
        Self {
            active: create_signal((initial_count > 0).then_some(0)),
            count: create_signal(initial_count),
            orientation,
            wrap: false,
            page_step: 10,
        }
    }

    /// Enables or disables wrap-around navigation from last -> first and first -> last.
    pub const fn with_wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Sets the number of items skipped by `PageUp` / `PageDown` (default: `10`).
    pub fn with_page_step(mut self, step: usize) -> Self {
        self.page_step = step.max(1);
        self
    }

    /// Updates item count, clamping [`Self::active`] cleanly into the valid range.
    pub fn set_count(&self, count: usize) {
        batch(|| {
            self.count.set(count);
            let cur = self.active.get_untracked();
            if count == 0 {
                self.active.set(None);
            } else if let Some(idx) = cur
                && idx >= count
            {
                self.active.set(Some(count - 1));
            }
        });
    }

    /// Explicitly moves active focus to `index` (clamped if out of range).
    pub fn select(&self, index: usize) {
        let len = self.count.get_untracked();
        if len == 0 {
            self.active.set(None);
        } else {
            self.active.set(Some(index.min(len - 1)));
        }
    }

    /// Processes a navigation/activation key and returns the resulting [`RovingAction`], if handled.
    pub fn handle_key(&self, key: Key) -> Option<RovingAction> {
        let len = self.count.get_untracked();
        if len == 0 {
            return None;
        }
        let cur = self.active.get_untracked().unwrap_or(0).min(len - 1);
        let step_next = |i: usize| {
            if i + 1 < len {
                i + 1
            } else if self.wrap {
                0
            } else {
                len - 1
            }
        };
        let step_prev = |i: usize| {
            if i > 0 {
                i - 1
            } else if self.wrap {
                len - 1
            } else {
                0
            }
        };

        let next = match (key, self.orientation) {
            (Key::ArrowDown, NavOrientation::Vertical | NavOrientation::Both)
            | (Key::ArrowRight, NavOrientation::Horizontal | NavOrientation::Both) => {
                step_next(cur)
            }
            (Key::ArrowUp, NavOrientation::Vertical | NavOrientation::Both)
            | (Key::ArrowLeft, NavOrientation::Horizontal | NavOrientation::Both) => step_prev(cur),
            (Key::Home, _) => 0,
            (Key::End, _) => len - 1,
            (Key::PageDown, _) => cur.saturating_add(self.page_step).min(len - 1),
            (Key::PageUp, _) => cur.saturating_sub(self.page_step),
            (Key::Enter | Key::Space, _) => return Some(RovingAction::Activated(cur)),
            _ => return None,
        };
        self.active.set(Some(next));
        Some(RovingAction::Moved(next))
    }
}

/// Headless disclosure / anchor controller for custom popovers, menus, dropdowns, and dialogs.
#[derive(Debug, Clone, Copy)]
pub struct Disclosure {
    pub open: Signal<bool>,
    pub anchor: Signal<Option<NodeId>>,
}

impl Disclosure {
    pub fn new(initial_open: bool) -> Self {
        Self {
            open: create_signal(initial_open),
            anchor: create_signal(None),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn show(&self) {
        self.open.set(true);
    }

    pub fn close(&self) {
        self.open.set(false);
    }

    pub fn toggle(&self) {
        self.open.update(|v| *v = !*v);
    }

    /// Captures the trigger `View`'s `NodeId` as the anchor and wires click-to-toggle.
    pub fn bind_trigger(&self, view: View) -> View {
        let anchor = self.anchor;
        let open = self.open;
        view.capture_id(move |id| anchor.set(Some(id)))
            .on_click(move || open.update(|v| *v = !*v))
    }

    /// Wraps custom `content` in an anchor-positioned top-layer popover with light-dismiss and
    /// automatic viewport flip/shift.
    pub fn popover(&self, placement: AnchorPlacement, offset: f32, content: View) -> View {
        let open = self.open;
        popover(self.anchor.get_untracked(), placement, offset, true)
            .bind_anchor_node(self.anchor)
            .visible_when(move || open.get())
            .on_dismiss(move || open.set(false))
            .child(content)
    }

    /// Wraps custom `content` in a top-layer modal dialog with focus trap, inert backdrop,
    /// and Escape / optional click-outside light-dismiss.
    pub fn modal(&self, light_dismiss: bool, scrim: Color, content: View) -> View {
        let open = self.open;
        modal_dialog(light_dismiss, scrim)
            .visible_when(move || open.get())
            .on_dismiss(move || open.set(false))
            .child(content)
    }
}

/// Selection cardinality mode for [`SelectionState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionKind {
    #[default]
    Single,
    Multiple,
}

/// Headless single- or multi-item reactive selection model.
#[derive(Debug, Clone)]
pub struct SelectionState<T: Clone + PartialEq + 'static> {
    pub selected: Signal<Vec<T>>,
    kind: SelectionKind,
}

impl<T: Clone + PartialEq + 'static> SelectionState<T> {
    pub fn new(kind: SelectionKind) -> Self {
        Self {
            selected: create_signal(Vec::new()),
            kind,
        }
    }

    pub fn is_selected(&self, item: &T) -> bool {
        self.selected.with(|sel| sel.iter().any(|x| x == item))
    }

    pub fn select(&self, item: T) {
        match self.kind {
            SelectionKind::Single => self.selected.set(vec![item]),
            SelectionKind::Multiple => self.selected.update(|sel| {
                if !sel.contains(&item) {
                    sel.push(item);
                }
            }),
        }
    }

    pub fn toggle(&self, item: T) {
        match self.kind {
            SelectionKind::Single => {
                self.selected.update(|sel| {
                    if sel.first() == Some(&item) {
                        sel.clear();
                    } else {
                        *sel = vec![item];
                    }
                });
            }
            SelectionKind::Multiple => {
                self.selected.update(|sel| {
                    if let Some(pos) = sel.iter().position(|x| x == &item) {
                        sel.remove(pos);
                    } else {
                        sel.push(item);
                    }
                });
            }
        }
    }

    pub fn select_all(&self, items: impl IntoIterator<Item = T>) {
        match self.kind {
            SelectionKind::Single => {
                if let Some(first) = items.into_iter().next() {
                    self.selected.set(vec![first]);
                }
            }
            SelectionKind::Multiple => {
                let mut next = Vec::new();
                for item in items {
                    if !next.contains(&item) {
                        next.push(item);
                    }
                }
                self.selected.set(next);
            }
        }
    }

    pub fn clear(&self) {
        self.selected.set(Vec::new());
    }

    pub fn len(&self) -> usize {
        self.selected.with(Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadlessApp, col, text_input};
    use iney_math::Point;
    use iney_platform::Modifiers;
    use iney_reactive::reset_runtime;

    #[test]
    fn headless_validation_roving_nav_disclosure_and_selection_work_without_iney_ui() {
        reset_runtime();

        // 1. FieldValidation follows :user-invalid semantics.
        let email = create_signal(String::from("bad"));
        let val = FieldValidation::for_signal(email, |s| {
            (!s.contains('@')).then(|| String::from("Need @"))
        });
        assert!(
            !val.is_invalid(),
            "untouched field must stay visually valid"
        );
        assert_eq!(val.visible_error(), None);
        assert_eq!(val.raw_error().as_deref(), Some("Need @"));

        val.mark_blurred();
        assert!(val.is_invalid());
        assert_eq!(val.visible_error().as_deref(), Some("Need @"));

        email.set(String::from("a@b.dev"));
        assert!(!val.is_invalid(), "fixing value clears error immediately");
        assert!(val.mark_submitted());

        // 2. RovingNav handles wrap, Home/End, PageUp/PageDown, Activate, and count clamping.
        let nav = RovingNav::new(5, NavOrientation::Vertical)
            .with_wrap(true)
            .with_page_step(3);
        assert_eq!(nav.handle_key(Key::ArrowUp), Some(RovingAction::Moved(4)));
        assert_eq!(nav.handle_key(Key::ArrowDown), Some(RovingAction::Moved(0)));
        assert_eq!(nav.handle_key(Key::PageDown), Some(RovingAction::Moved(3)));
        assert_eq!(nav.handle_key(Key::Enter), Some(RovingAction::Activated(3)));
        nav.set_count(2);
        assert_eq!(nav.active.get(), Some(1));

        // 3. SelectionState supports Single and Multiple modes cleanly.
        let sel = SelectionState::new(SelectionKind::Multiple);
        sel.toggle("a");
        sel.toggle("b");
        assert_eq!(sel.len(), 2);
        assert!(sel.is_selected(&"a"));
        sel.toggle("a");
        assert!(!sel.is_selected(&"a"));
        sel.clear();
        assert!(sel.is_empty());

        // 4. Disclosure + FieldValidation wired in a pure `iney-core` HeadlessApp (zero `iney-ui`).
        let disc = Disclosure::new(false);
        let input_sig = create_signal(String::new());
        let fval = FieldValidation::for_signal(input_sig, |s| {
            s.is_empty().then(|| String::from("Required"))
        });
        let fval_bind = fval.clone();
        let mut app = HeadlessApp::new(400, 300, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(12.0)
                .gap(8.0)
                .child(disc.bind_trigger(col().w(80.0).h(32.0).aria_label("Open menu")))
                .child(
                    fval_bind.bind_input(
                        text_input("type...")
                            .w(200.0)
                            .h(32.0)
                            .on_text_change(move |t| input_sig.set(t.to_owned())),
                    ),
                )
                .child(disc.popover(
                    AnchorPlacement::BottomStart,
                    4.0,
                    col().w(120.0).h(60.0).bg(Color::WHITE),
                ))
        });
        app.render_frame().expect("frame 0");
        assert!(!disc.is_open());

        // Click trigger -> popover opens, Escape dismisses.
        app.click(Point::new(40.0, 28.0));
        app.render_frame().expect("popover open");
        assert!(disc.is_open());
        app.press_key(Key::Escape, Modifiers::default(), None);
        app.render_frame().expect("popover dismissed");
        assert!(!disc.is_open());
    }
}
