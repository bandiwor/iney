use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use iney_math::{Color, Point, Transform2D};
use iney_platform::CursorShape;
use iney_reactive::{
    Memo, ReadSignal, Signal, create_effect, create_scope, current_scope, untrack, with_scope,
};
use iney_render::Brush;
use iney_text::{RichText, RichTextPalette};

use super::View;
use crate::NodeId;
use crate::scene::{ImageFrame, NodeContent, NodePatch};
use crate::style::{Length, OverlayKind, Style};

/// Zero-cost compile-time coercion trait used by `iney-dsl` reactive bindings (`visible = @sig`,
/// `bg = @color_sig`, `text(@msg_sig)`) so expressions can evaluate directly to `T` OR to a
/// `Signal<T>` / `ReadSignal<T>` / `Memo<T>` without writing `.get()`.
pub trait IntoReactive<T> {
    fn resolve_reactive(self) -> T;
}

macro_rules! impl_into_reactive_direct {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl IntoReactive<$ty> for $ty {
                #[inline]
                fn resolve_reactive(self) -> $ty {
                    self
                }
            }

            impl IntoReactive<$ty> for Signal<$ty> {
                #[inline]
                fn resolve_reactive(self) -> $ty {
                    self.get()
                }
            }

            impl IntoReactive<$ty> for ReadSignal<$ty> {
                #[inline]
                fn resolve_reactive(self) -> $ty {
                    self.get()
                }
            }

            impl IntoReactive<$ty> for Memo<$ty> {
                #[inline]
                fn resolve_reactive(self) -> $ty {
                    self.get()
                }
            }
        )+
    };
}

impl_into_reactive_direct!(bool, f32, Color, Length, CursorShape, Transform2D, String);

impl IntoReactive<String> for &str {
    #[inline]
    fn resolve_reactive(self) -> String {
        self.to_owned()
    }
}

impl IntoReactive<String> for Cow<'_, str> {
    #[inline]
    fn resolve_reactive(self) -> String {
        self.into_owned()
    }
}

macro_rules! impl_into_reactive_display_signal {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl IntoReactive<String> for $ty {
                #[inline]
                fn resolve_reactive(self) -> String {
                    self.to_string()
                }
            }

            impl IntoReactive<String> for Signal<$ty> {
                #[inline]
                fn resolve_reactive(self) -> String {
                    self.get().to_string()
                }
            }

            impl IntoReactive<String> for ReadSignal<$ty> {
                #[inline]
                fn resolve_reactive(self) -> String {
                    self.get().to_string()
                }
            }

            impl IntoReactive<String> for Memo<$ty> {
                #[inline]
                fn resolve_reactive(self) -> String {
                    self.get().to_string()
                }
            }
        )+
    };
}

impl_into_reactive_display_signal!(usize, isize, u32, u64, i32, i64, f32, f64);

impl View {
    /// Statically sets whether this node is visible. When `false`, even subsequent
    /// [`Self::visible_when`] conditions keep this node hidden.
    pub fn visible(mut self, yes: bool) -> Self {
        self.visible = yes;
        self
    }

    /// Reactively controls visibility of this node.
    ///
    /// Calling `visible_when` multiple times on the same `View` (for example, wrapping a child
    /// that already has `visible = @...` inside a DSL `when` block) composes all predicates with
    /// logical AND in a single reactive effect so an inner signal update can never unhide a node
    /// whose outer condition is `false`.
    pub fn visible_when(mut self, cond: impl Fn() -> bool + 'static) -> Self {
        self.visible_preds.push(Box::new(cond));
        self
    }

    pub fn bind_text(mut self, f: impl Fn() -> String + 'static) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.text = f(),
            NodeContent::TextInput(d) => d.editor.set_text(f()),
            _ => {}
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetText(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.style.set_bg_color(f());
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetBg(id, Some(Brush::Solid(val))));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively updates hover background color (tracks Light/Dark/Hue theme switches cleanly).
    pub fn bind_hover_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().hover_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetHoverBg(id, Some(Brush::Solid(val))));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively updates active/pressed background color (tracks Light/Dark/Hue theme switches).
    pub fn bind_active_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().active_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetActiveBg(id, Some(Brush::Solid(val))));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_drop_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().drop_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetDropBg(id, Some(Brush::Solid(val))));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively updates 2D compositor transform (zero-relayout GPU animations).
    pub fn bind_transform(mut self, f: impl Fn() -> Transform2D + 'static) -> Self {
        self.style.extras_mut().transform = f();
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetTransform(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively updates the backdrop scrim color of a `modal_dialog`.
    pub fn bind_modal_scrim(mut self, f: impl Fn() -> Color + 'static) -> Self {
        if matches!(self.style.overlay(), OverlayKind::ModalDialog { .. })
            && let OverlayKind::ModalDialog { scrim, .. } = &mut self.style.extras_mut().overlay
        {
            *scrim = f();
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetModalScrim(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_text_color(mut self, f: impl Fn() -> Color + 'static) -> Self {
        let color = f();
        match &mut self.content {
            NodeContent::Text(d) => d.style.color = color,
            NodeContent::RichText(d) => {
                d.style.color = color;
                d.palette.text = color;
            }
            NodeContent::TextInput(d) => d.style.color = color,
            _ => {}
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetTextColor(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_rich_text(mut self, f: impl Fn() -> RichText + 'static) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.rich = f();
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetRichText(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_rich_palette(mut self, f: impl Fn() -> RichTextPalette + 'static) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            let p = f();
            d.palette = p;
            d.style.color = p.text;
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetRichPalette(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_selection_color(mut self, f: impl Fn() -> Color + 'static) -> Self {
        let c = f();
        match &mut self.content {
            NodeContent::Text(d) => d.selection_color = c,
            NodeContent::RichText(d) => d.palette.selection = c,
            NodeContent::TextInput(d) => d.selection_color = c,
            _ => {}
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetSelectionColor(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_border(mut self, width: f32, f: impl Fn() -> Color + 'static) -> Self {
        self.style.border_width = width;
        self.style.border_color = f();
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetBorder(id, val, width));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_virtual_count(mut self, count_sig: ReadSignal<usize>) -> Self {
        if let NodeContent::VirtualList(vl) = &mut self.content {
            vl.state.set_item_count(count_sig.get_untracked(), 600.0);
        }
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetVirtualCount(id, count_sig.get()));
            });
        }));
        self
    }

    pub fn bind_virtual_rebuild<T: Clone + 'static>(mut self, sig: Signal<T>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                let _ = sig.get();
                patches.push(NodePatch::RebuildVirtualVisible(id));
            });
        }));
        self
    }

    /// Re-materializes visible virtual items when `sig` changes while preserving scroll position.
    pub fn bind_virtual_refresh<T: Clone + 'static>(mut self, sig: Signal<T>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = Cell::new(false);
            create_effect(move || {
                let _ = sig.get();
                if initialized.replace(true) {
                    patches.push(NodePatch::RefreshVirtualVisible(id));
                }
            });
        }));
        self
    }

    /// Selectively re-materializes ONLY the specific visible virtual-list slots named in `sig`
    /// (`(generation, indices)`), leaving all untouched visible rows mounted and shaped.
    pub fn bind_virtual_refresh_indices(mut self, sig: Signal<(u64, Vec<usize>)>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = Cell::new(false);
            create_effect(move || {
                let (_, indices) = sig.get();
                if initialized.replace(true) && !indices.is_empty() {
                    patches.push(NodePatch::RefreshVirtualIndices(id, indices));
                }
            });
        }));
        self
    }

    /// Scrolls a `virtual_list` by the minimum offset needed to keep the target index visible
    /// whenever `target_sig` updates to `Some(index)`.
    pub fn bind_virtual_scroll_to(mut self, target_sig: Signal<Option<usize>>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = Cell::new(false);
            create_effect(move || {
                let target = target_sig.get();
                if initialized.replace(true)
                    && let Some(idx) = target
                {
                    patches.push(NodePatch::ScrollVirtualToIndex(id, idx));
                }
            });
        }));
        self
    }

    /// Scrolls a `virtual_list` directly to an exact pixel offset whenever `offset_sig` updates
    /// to `Some(offset_y)` (used by minimaps and smooth scrollbar thumb dragging).
    pub fn bind_virtual_scroll_offset(mut self, offset_sig: Signal<Option<f32>>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = Cell::new(false);
            create_effect(move || {
                let target = offset_sig.get();
                if initialized.replace(true)
                    && let Some(y) = target
                {
                    patches.push(NodePatch::ScrollVirtualToOffset(id, y));
                }
            });
        }));
        self
    }

    /// Reactively updates a `virtual_list`'s estimated item height and re-materializes visible
    /// slots at the new height while preserving the anchored top item (used for editor font zoom).
    pub fn bind_virtual_item_height(mut self, height_sig: Signal<f32>) -> Self {
        if let NodeContent::VirtualList(vl) = &mut self.content {
            vl.state.set_estimated_height(height_sig.get_untracked());
        }
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = Cell::new(false);
            create_effect(move || {
                let h = height_sig.get();
                if initialized.replace(true) {
                    patches.push(NodePatch::SetVirtualEstimatedHeight(id, h));
                }
            });
        }));
        self
    }

    /// Minimally scrolls an `Overflow::ScrollY` container whenever `child_idx_sig` updates to
    /// `Some(index)` so the indexed flow child is fully visible inside the scroll viewport.
    pub fn bind_scroll_child_into_view(mut self, child_idx_sig: Signal<Option<usize>>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                if let Some(idx) = child_idx_sig.get() {
                    patches.push(NodePatch::ScrollChildIntoView(id, idx));
                }
            });
        }));
        self
    }

    pub fn bind_scroll_bottom_signal(mut self, distance_sig: Signal<f32>) -> Self {
        if let NodeContent::VirtualList(vl) = &mut self.content {
            vl.on_scroll_bottom_distance = Some(Rc::new(move |dist| {
                distance_sig.set(dist);
            }));
        }
        self
    }

    pub fn bind_anchor_point(mut self, pt_sig: Signal<Point>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetAnchorPoint(id, pt_sig.get()));
            });
        }));
        self
    }

    pub fn bind_anchor_node(mut self, anchor_sig: Signal<Option<NodeId>>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetAnchorNode(id, anchor_sig.get()));
            });
        }));
        self
    }

    pub fn bind_opacity(mut self, f: impl Fn() -> f32 + 'static) -> Self {
        self.style.opacity = f();
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetOpacity(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Synchronizes programmatic `aria-invalid` state with visual validation (`:user-invalid`).
    pub fn bind_invalid(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.semantics.set_invalid(f());
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetInvalid(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively enables/disables interaction and focusability for this node.
    pub fn bind_disabled(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.semantics.set_disabled(f());
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetDisabled(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively updates the hover cursor shape for this node (e.g. `Pointer` vs `Wait`).
    pub fn bind_cursor(mut self, f: impl Fn() -> CursorShape + 'static) -> Self {
        self.cursor = f();
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let val = f();
                if initialized {
                    patches.push(NodePatch::SetCursor(id, val));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_focus_ring(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.style.set_focus_ring_color(Some(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            let mut initialized = false;
            create_effect(move || {
                let col = f();
                if initialized {
                    patches.push(NodePatch::SetFocusRing(id, col));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    /// Reactively computes a value `T` (tracking any signals read by `compute`) and applies it
    /// to this node's `Style` via `apply` right before layout/paint.
    pub fn bind_style_from<T: 'static>(
        mut self,
        compute: impl Fn() -> T + 'static,
        apply: impl Fn(T, &mut Style) + 'static,
    ) -> Self {
        apply(compute(), &mut self.style);
        let apply = Rc::new(apply);
        self.post_mount.push(Box::new(move |id, patches| {
            let apply = Rc::clone(&apply);
            let mut initialized = false;
            create_effect(move || {
                let value = compute();
                if initialized {
                    let apply_inner = Rc::clone(&apply);
                    patches.push(NodePatch::SetStyleFn(
                        id,
                        Box::new(move |s| apply_inner(value, s)),
                    ));
                } else {
                    initialized = true;
                }
            });
        }));
        self
    }

    pub fn bind_width(self, f: impl Fn() -> Length + 'static) -> Self {
        self.bind_style_from(f, |w, s| s.width = w)
    }

    pub fn bind_height(self, f: impl Fn() -> Length + 'static) -> Self {
        self.bind_style_from(f, |h, s| s.height = h)
    }

    pub fn bind_image(mut self, frame_sig: Signal<ImageFrame>) -> Self {
        let initial = frame_sig.get_untracked();
        if let NodeContent::Image(img) = &mut self.content {
            img.width = initial.width;
            img.height = initial.height;
            img.rgba = initial.rgba;
            img.dirty = true;
        }
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetImage(id, frame_sig.get()));
            });
        }));
        self
    }

    /// Reactively invalidates a [`super::canvas`] node whenever any reactive signal read inside
    /// `track` changes — guaranteeing `0.0%` redraw work when idle.
    pub fn invalidate_canvas_when(mut self, track: impl Fn() + 'static) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                track();
                patches.push(NodePatch::InvalidateCanvas(id));
            });
        }));
        self
    }

    /// Reactively replaces this container's children whenever signals read by `deps` change.
    ///
    /// `render` executes untracked inside a dedicated child reactive scope so fine-grained bindings
    /// inside generated children (e.g. theme colors) never force redundant rebuilds, and previous
    /// children's scopes are cleanly disposed on every update (`0` reactive/arena leaks).
    pub fn bind_children<T: 'static>(
        mut self,
        deps: impl Fn() -> T + 'static,
        render: impl Fn(T) -> Vec<Self> + 'static,
    ) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let owner_scope = current_scope();
            create_effect(move || {
                let value = deps();
                let (child_scope, views) =
                    with_scope(owner_scope, || create_scope(|_| untrack(|| render(value))));
                patches.push(NodePatch::ReplaceChildren(id, child_scope, views));
            });
        }));
        self
    }

    /// Like [`Self::bind_children`], but skips rebuilding children whenever `deps()` returns a
    /// value equal (`PartialEq`) to the previously rendered value.
    pub fn bind_children_eq<T: PartialEq + Clone + 'static>(
        mut self,
        deps: impl Fn() -> T + 'static,
        render: impl Fn(T) -> Vec<Self> + 'static,
    ) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let owner_scope = current_scope();
            let mut prev: Option<T> = None;
            create_effect(move || {
                let value = deps();
                if prev.as_ref() == Some(&value) {
                    return;
                }
                prev = Some(value.clone());
                let (child_scope, views) =
                    with_scope(owner_scope, || create_scope(|_| untrack(|| render(value))));
                patches.push(NodePatch::ReplaceChildren(id, child_scope, views));
            });
        }));
        self
    }

    /// Lazily guarded version of [`Self::bind_children`]: while `guard()` returns `false`, `deps()`
    /// is never evaluated or subscribed to (zero wasted work for hidden panels/tabs), and children
    /// are cleared once on `true -> false` without pushing redundant empty replacements.
    pub fn bind_children_when<T: 'static>(
        mut self,
        guard: impl Fn() -> bool + 'static,
        deps: impl Fn() -> T + 'static,
        render: impl Fn(T) -> Vec<Self> + 'static,
    ) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let owner_scope = current_scope();
            let mut cleared = false;
            create_effect(move || {
                if !guard() {
                    if !cleared {
                        cleared = true;
                        let (child_scope, ()) = with_scope(owner_scope, || create_scope(|_| {}));
                        patches.push(NodePatch::ReplaceChildren(id, child_scope, Vec::new()));
                    }
                    return;
                }
                cleared = false;
                let value = deps();
                let (child_scope, views) =
                    with_scope(owner_scope, || create_scope(|_| untrack(|| render(value))));
                patches.push(NodePatch::ReplaceChildren(id, child_scope, views));
            });
        }));
        self
    }
}
