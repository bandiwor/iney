use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;

use iney_math::{Color, Point, Rect, Size};
use iney_platform::{ImeEvent, Key, Modifiers};
use iney_reactive::{create_effect, on_cleanup};
use iney_render::Brush;
use iney_runtime::{CancelHandle, spawn_local};

use super::{FocusHandle, View};
use crate::scene::{
    DragPayload, KeyContext, KeyEvent, NodeContent, NodePatch, PointerDownEvent, WheelEvent,
};
use crate::style::ScrollDirection;

impl View {
    pub fn on_link(mut self, f: impl Fn(&str) + 'static) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.on_link = Some(Rc::new(f));
        }
        self
    }

    pub fn on_click(mut self, f: impl Fn() + 'static) -> Self {
        self.semantics.set_focusable(true);
        self.rare_mut().on_click = Some(Rc::new(f));
        self
    }

    /// Asynchronous click handler executed on the UI-thread local executor (`spawn_local`).
    ///
    /// - Re-clicking while a prior task is still running cancels the earlier task before spawning
    ///   the new one, preventing overlapping or stale results.
    /// - Unmounting this node automatically cancels any in-flight task via its reactive scope.
    pub fn on_click_async<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn() -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        self.semantics.set_focusable(true);
        let in_flight: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
        let alive = Rc::new(Cell::new(true));
        let in_flight_click = Rc::clone(&in_flight);
        let alive_click = Rc::clone(&alive);
        self.rare_mut().on_click = Some(Rc::new(move || {
            if !alive_click.get() {
                return;
            }
            let prev = in_flight_click.borrow_mut().take();
            if let Some(prev) = prev {
                prev.cancel();
            }
            let handle = spawn_local(f());
            *in_flight_click.borrow_mut() = Some(handle.cancel_handle());
        }));
        self.post_mount.push(Box::new(move |_id, _patches| {
            on_cleanup(move || {
                alive.set(false);
                let prev = in_flight.borrow_mut().take();
                if let Some(prev) = prev {
                    prev.cancel();
                }
            });
        }));
        self
    }

    pub fn on_double_click(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_double_click = Some(Rc::new(f));
        self
    }

    /// Marks this element as draggable for internal UI Drag & Drop (starts after moving > 5px).
    pub fn draggable(
        mut self,
        kind: impl Into<String>,
        data: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        let payload = DragPayload::new(kind, data, label);
        self.rare_mut().drag_payload = Some(Rc::new(move || payload.clone()));
        self
    }

    /// Dynamic payload variant of [`Self::draggable`].
    pub fn draggable_fn(mut self, f: impl Fn() -> DragPayload + 'static) -> Self {
        self.rare_mut().drag_payload = Some(Rc::new(f));
        self
    }

    /// Registers this element as an internal UI drop target for payloads matching `accepts_kind`
    /// (`"*"` or `""` accepts any kind).
    pub fn drop_target(
        mut self,
        accepts_kind: impl Into<String>,
        on_drop: impl Fn(&DragPayload, Point, Rect) + 'static,
    ) -> Self {
        let rare = self.rare_mut();
        rare.drop_accepts = Some(accepts_kind.into());
        rare.on_drop = Some(Rc::new(on_drop));
        self
    }

    pub fn on_drop_hover(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.rare_mut().on_drop_hover = Some(Rc::new(f));
        self
    }

    pub fn drop_bg(mut self, color: Color) -> Self {
        self.rare_mut().drop_bg = Some(Brush::Solid(color));
        self
    }

    /// Registers this element as an OS external file drop zone (Wayland `wl_data_device`).
    pub fn on_file_drop(mut self, f: impl Fn(&[PathBuf], Point) + 'static) -> Self {
        self.rare_mut().on_file_drop = Some(Rc::new(f));
        self
    }

    /// Fires `true`/`false` when an OS file drag hovers over/leaves this drop zone.
    pub fn on_file_drag_over(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.rare_mut().on_file_drag_over = Some(Rc::new(f));
        self
    }

    /// Returns `true` if this view is a container node that accepts child views cleanly.
    #[must_use]
    pub const fn is_container(&self) -> bool {
        matches!(self.content, NodeContent::Container)
    }

    pub fn on_hover(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.rare_mut().on_hover = Some(Rc::new(f));
        self
    }

    /// Appends a hover callback without replacing any existing `on_hover` handler on this view.
    pub fn also_on_hover(mut self, f: impl Fn(bool) + 'static) -> Self {
        let prev = self.rare_mut().on_hover.take();
        self.rare_mut().on_hover = Some(match prev {
            Some(prev_cb) => Rc::new(move |hovered| {
                prev_cb(hovered);
                f(hovered);
            }),
            None => Rc::new(f),
        });
        self
    }

    pub fn on_pointer_down(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        self.rare_mut().on_pointer_down = Some(Rc::new(f));
        self
    }

    /// Appends a pointer-down callback without replacing any existing `on_pointer_down` handler.
    pub fn also_on_pointer_down(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        let prev = self.rare_mut().on_pointer_down.take();
        self.rare_mut().on_pointer_down = Some(match prev {
            Some(prev_cb) => Rc::new(move |pos, rect| {
                prev_cb(pos, rect);
                f(pos, rect);
            }),
            None => Rc::new(f),
        });
        self
    }

    /// Like [`Self::on_pointer_down`], additionally receiving live keyboard [`Modifiers`]
    /// (enabling `Alt+Click` multi-cursor, `Shift+Click` range selection, and `Ctrl+Click`).
    pub fn on_pointer_down_with_mods(
        mut self,
        f: impl Fn(Point, Rect, Modifiers) + 'static,
    ) -> Self {
        self.rare_mut().on_pointer_down_mods = Some(Rc::new(f));
        self
    }

    /// Rich pointer-down handler delivering [`crate::PointerDownEvent`] (position, bounds,
    /// modifiers, and 1/2/3 click streak) — ideal for editors supporting click-drag, double-click
    /// word selection, and triple-click line selection on a stable viewport node.
    pub fn on_pointer_event(mut self, f: impl Fn(PointerDownEvent) + 'static) -> Self {
        self.rare_mut().on_pointer_down_event = Some(Rc::new(f));
        self
    }

    pub fn on_pointer_move(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        self.rare_mut().on_pointer_move = Some(Rc::new(f));
        self
    }

    /// Fires when the idle pointer (no drag capture) moves over this node, receiving `(pos, rect)`.
    pub fn on_hover_move(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        self.rare_mut().on_hover_move = Some(Rc::new(f));
        self
    }

    pub fn on_middle_click(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_middle_click = Some(Rc::new(f));
        self
    }

    /// Fires when this node receives focus, passing `focus_visible` (`true` for keyboard focus).
    pub fn on_focus(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.rare_mut().on_focus = Some(Rc::new(f));
        self
    }

    /// Appends a focus callback without replacing any existing `on_focus` handler on this view.
    pub fn also_on_focus(mut self, f: impl Fn(bool) + 'static) -> Self {
        let prev = self.rare_mut().on_focus.take();
        self.rare_mut().on_focus = Some(match prev {
            Some(prev_cb) => Rc::new(move |vis| {
                prev_cb(vis);
                f(vis);
            }),
            None => Rc::new(f),
        });
        self
    }

    pub fn on_blur(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_blur = Some(Rc::new(f));
        self
    }

    /// Appends a blur callback without replacing any existing `on_blur` handler on this view.
    pub fn also_on_blur(mut self, f: impl Fn() + 'static) -> Self {
        let prev = self.rare_mut().on_blur.take();
        self.rare_mut().on_blur = Some(match prev {
            Some(prev_cb) => Rc::new(move || {
                prev_cb();
                f();
            }),
            None => Rc::new(f),
        });
        self
    }

    /// Handles mouse-wheel / trackpad scroll deltas `(delta_x, delta_y)` before container scrolling.
    /// Return `true` to consume the wheel event and stop bubbling.
    pub fn on_wheel(mut self, f: impl Fn(f32, f32) -> bool + 'static) -> Self {
        self.rare_mut().on_wheel = Some(Rc::new(move |ev: WheelEvent| f(ev.delta_x, ev.delta_y)));
        self
    }

    /// Rich mouse-wheel / trackpad handler delivering [`WheelEvent`] (including live keyboard
    /// [`Modifiers`] for `Ctrl+Scroll` zooming). Return `true` to consume and stop bubbling.
    pub fn on_wheel_event(mut self, f: impl Fn(WheelEvent) -> bool + 'static) -> Self {
        self.rare_mut().on_wheel = Some(Rc::new(f));
        self
    }

    pub fn on_right_click(mut self, f: impl Fn(Point) + 'static) -> Self {
        self.rare_mut().on_right_click = Some(Rc::new(f));
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_dismiss = Some(Rc::new(f));
        self
    }

    pub fn on_text_change(mut self, f: impl Fn(&str) + 'static) -> Self {
        self.rare_mut().on_text_change = Some(Rc::new(f));
        self
    }

    pub fn on_submit(mut self, f: impl Fn(&str) + 'static) -> Self {
        self.rare_mut().on_submit = Some(Rc::new(f));
        self
    }

    /// Asynchronous submit handler (triggered on `Enter` in a `text_input`) executed on the
    /// UI-thread local executor (`spawn_local`).
    ///
    /// The input text is cloned into an owned `String` so it can be held across `.await` points.
    /// Re-submitting cancels any prior in-flight task, and unmounting cancels it automatically.
    pub fn on_submit_async<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(String) -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let in_flight: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
        let alive = Rc::new(Cell::new(true));
        let in_flight_sub = Rc::clone(&in_flight);
        let alive_sub = Rc::clone(&alive);
        self.rare_mut().on_submit = Some(Rc::new(move |text: &str| {
            if !alive_sub.get() {
                return;
            }
            let prev = in_flight_sub.borrow_mut().take();
            if let Some(prev) = prev {
                prev.cancel();
            }
            let owned = text.to_owned();
            let handle = spawn_local(f(owned));
            *in_flight_sub.borrow_mut() = Some(handle.cancel_handle());
        }));
        self.post_mount.push(Box::new(move |_id, _patches| {
            on_cleanup(move || {
                alive.set(false);
                let prev = in_flight.borrow_mut().take();
                if let Some(prev) = prev {
                    prev.cancel();
                }
            });
        }));
        self
    }

    pub fn on_key(mut self, f: impl Fn(Key, Modifiers) -> bool + 'static) -> Self {
        self.rare_mut().on_key = Some(Rc::new(f));
        self
    }

    /// Rich keyboard handler receiving OS-composed UTF-8 text, clipboard paste payloads, and a
    /// [`KeyContext`] for writing back to the OS clipboard — designed for custom editors and
    /// terminals. Automatically enables OS IME & async paste routing when this node is focused.
    pub fn on_key_event(
        mut self,
        f: impl Fn(&KeyEvent<'_>, &mut KeyContext) -> bool + 'static,
    ) -> Self {
        self.rare_mut().on_key_event = Some(Rc::new(f));
        self
    }

    /// Window/subtree-level keyboard shortcut handler invoked when a key combination is not
    /// consumed by the focused control (and even when no control currently holds focus).
    pub fn on_shortcut(mut self, f: impl Fn(Key, Modifiers) -> bool + 'static) -> Self {
        self.rare_mut().on_shortcut = Some(Rc::new(f));
        self
    }

    /// Receives asynchronous OS clipboard paste payloads (e.g. Wayland pipe paste) when focused.
    pub fn on_paste(mut self, f: impl Fn(&str) -> bool + 'static) -> Self {
        self.rare_mut().on_paste = Some(Rc::new(f));
        self
    }

    /// Receives OS Input Method Editor (IME) preedit/commit events when this node is focused.
    pub fn on_ime(mut self, f: impl Fn(&ImeEvent) + 'static) -> Self {
        self.rare_mut().on_ime = Some(Rc::new(f));
        self
    }

    /// Binds a declarative [`FocusHandle`] so application logic can focus or blur this node.
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.semantics.set_focusable(true);
        self.post_mount.push(Box::new(move |id, patches| {
            let (init_seq, init_want) = handle.req.get_untracked();
            // Honor a pending pre-mount `.focus()` call (e.g. `dynamic_view` tab switch or modal
            // open) immediately upon mount, while ignoring untouched (`seq == 0`) or blurred handles.
            let last_seq = Cell::new(if init_seq > 0 && init_want {
                0
            } else {
                init_seq
            });
            create_effect(move || {
                let (seq, want_focus) = handle.req.get();
                if seq != last_seq.replace(seq) {
                    if want_focus {
                        patches.push(NodePatch::Focus(id));
                    } else {
                        patches.push(NodePatch::Blur(id));
                    }
                }
            });
        }));
        self
    }

    pub fn on_scroll_state(mut self, f: impl Fn(ScrollDirection, f32) + 'static) -> Self {
        self.rare_mut().on_scroll_state = Some(Rc::new(f));
        self
    }

    /// Invoked whenever this node's computed logical layout size changes (both width & height).
    pub fn on_layout_size(mut self, f: impl Fn(Size) + 'static) -> Self {
        self.rare_mut().on_layout_size = Some(Rc::new(f));
        self
    }

    /// Registers a cleanup callback executed automatically when this node's subtree is unmounted.
    pub fn on_unmount(mut self, f: impl FnOnce() + 'static) -> Self {
        self.post_mount.push(Box::new(move |_id, _patches| {
            on_cleanup(f);
        }));
        self
    }
}
