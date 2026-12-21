//! Ergonomic fluent declarative Rust builder API (`row()`, `col()`, `grid()`, `text()`,
//! `text_input()`, `virtual_list()`, `modal_dialog()`, `popover()`) with fine-grained
//! `Signal<T>` reactive bindings and zero proc-macros.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;

use iney_math::{Color, Corners, Edges, Point, Rect, Size, Transform2D};
use iney_platform::{CursorShape, ImeEvent, Key, Modifiers};
use iney_reactive::{
    ReadSignal, ScopeId, Signal, create_effect, create_scope, create_signal, current_scope,
    on_cleanup, provide_context, untrack, with_scope,
};
use iney_render::Brush;
use iney_runtime::{CancelHandle, spawn_local};
use iney_text::{RichText, RichTextPalette, TextAlign, TextEditor, TextStyle, TextWrap};

use crate::scene::{
    CanvasContext, CanvasNodeData, DragPayload, ImageFrame, ImageNodeData, KeyContext, KeyEvent,
    NodeContent, NodePatch, NodeRare, PatchQueue, RichTextNodeData, Scene, Semantics,
    TextInputData, TextNodeData, VirtualItemBuilder, VirtualListData,
};
use crate::style::{
    Align, AnchorPlacement, BackdropBlurStyle, DisplayMode, GridTrack, Justify, Length, Overflow,
    OverlayKind, ScrollDirection, ShadowStyle, Style,
};
use crate::virtual_list::VirtualListState;
use crate::{LivePoliteness, NodeId, Role};

type PostMountHook = Box<dyn FnOnce(NodeId, PatchQueue)>;
type VisiblePredicate = Box<dyn Fn() -> bool>;

/// Zero-cost static component protocol (monomorphized at compile time — no `Box<dyn Component>`,
/// no Virtual DOM diffing).
///
/// Any struct implementing `Component` compiles directly into the flat `Scene` graph alongside
/// built-in `View` builders and `.iney` / `ui!` DSL elements.
pub trait Component: Sized {
    fn render(self) -> View;
}

impl Component for View {
    #[inline]
    fn render(self) -> View {
        self
    }
}

/// Renders any [`Component`] into a [`View`] with zero dynamic dispatch.
#[inline]
pub fn render_component<C: Component>(component: C) -> View {
    component.render()
}

/// Runs `build` inside a dedicated child reactive scope and attaches that scope to the returned
/// [`View`] so unmounting the subtree automatically disposes all signals, effects, cleanups, and
/// contexts created inside `build`.
pub fn scoped_view(build: impl FnOnce(ScopeId) -> View) -> View {
    let (scope, view) = create_scope(build);
    view.with_owned_scope(scope)
}

/// Provides a typed context value `T` for the subtree built by `build`, shadowing any outer
/// context of type `T` locally and dropping `value` automatically when the subtree unmounts.
pub fn context_provider<T: 'static>(value: T, build: impl FnOnce() -> View) -> View {
    scoped_view(move |_| {
        provide_context(value);
        build()
    })
}

/// Copyable declarative handle for programmatically focusing or blurring a mounted [`View`]
/// (e.g. focusing a Find input on `Ctrl+F` or returning focus to a code editor on `Escape`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusHandle {
    req: Signal<(u64, bool)>,
}

impl FocusHandle {
    /// Creates a new unbound focus handle. Attach it to a widget via [`View::focus_handle`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            req: create_signal((0, false)),
        }
    }

    /// Requests keyboard focus for the bound node on the next patch flush.
    pub fn focus(self) {
        self.req.update(|(seq, want)| {
            *seq = seq.wrapping_add(1).max(1);
            *want = true;
        });
    }

    /// Releases keyboard focus if the bound node is currently focused.
    pub fn blur(self) {
        self.req.update(|(seq, want)| {
            *seq = seq.wrapping_add(1).max(1);
            *want = false;
        });
    }
}

impl Default for FocusHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// Declarative fluent UI element blueprint mounted into a `Scene`.
pub struct View {
    style: Style,
    content: NodeContent,
    semantics: Semantics,
    rare: Option<Box<NodeRare>>,
    cursor: CursorShape,
    visible: bool,
    visible_preds: Vec<VisiblePredicate>,
    children: Vec<Self>,
    post_mount: Vec<PostMountHook>,
    owned_scope: Option<ScopeId>,
    id_out: Option<Box<dyn FnOnce(NodeId)>>,
}

impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("View")
            .field("display", &self.style.display)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl View {
    fn container(display: DisplayMode) -> Self {
        Self {
            style: Style::with_display(display),
            content: NodeContent::Container,
            semantics: Semantics::default(),
            rare: None,
            cursor: CursorShape::Default,
            visible: true,
            visible_preds: Vec::new(),
            children: Vec::new(),
            post_mount: Vec::new(),
            owned_scope: None,
            id_out: None,
        }
    }

    #[inline]
    fn rare_mut(&mut self) -> &mut NodeRare {
        self.rare.get_or_insert_with(Box::default)
    }

    /// Attaches an existing reactive [`ScopeId`] to this node's lifetime so unmounting the node
    /// disposes the scope (and any nested scopes created inside it).
    pub const fn with_owned_scope(mut self, scope: ScopeId) -> Self {
        self.owned_scope = Some(scope);
        self
    }

    /// Appends a static [`Component`] as a child of this view (zero dynamic dispatch).
    pub fn component(mut self, comp: impl Component) -> Self {
        self.children.push(comp.render());
        self
    }

    /// Mounts this declarative tree into `scene`, registering all reactive signal effects.
    pub fn mount(mut self, scene: &mut Scene) -> NodeId {
        let patches = scene.patches();
        let mut initial_visible = self.visible;
        if initial_visible && !self.visible_preds.is_empty() {
            for pred in &self.visible_preds {
                if !pred() {
                    initial_visible = false;
                }
            }
            let preds = self.visible_preds;
            self.post_mount.push(Box::new(move |id, patches| {
                create_effect(move || {
                    let mut vis = true;
                    for pred in &preds {
                        if !pred() {
                            vis = false;
                        }
                    }
                    patches.push(NodePatch::SetVisible(id, vis));
                });
            }));
        }
        let id = scene.alloc_node(self.style, self.content);
        if let Some(n) = scene.node_mut(id) {
            n.set_visible(initial_visible);
            n.semantics = self.semantics;
            n.rare = self.rare;
            n.cursor = self.cursor;
        }
        if let Some(out) = self.id_out {
            out(id);
        }
        let children = self.children;
        let hooks = self.post_mount;
        if let Some(scope) = self.owned_scope {
            with_scope(scope, || {
                for child in children {
                    let cid = child.mount(scene);
                    scene.add_child(id, cid);
                }
                for hook in hooks {
                    hook(id, patches.clone());
                }
            });
            if let Some(n) = scene.node_mut(id) {
                n.rare_mut().scope = Some(scope);
            }
        } else {
            for child in children {
                let cid = child.mount(scene);
                scene.add_child(id, cid);
            }
            if !hooks.is_empty() {
                let (scope, ()) = create_scope(|_| {
                    for hook in hooks {
                        hook(id, patches.clone());
                    }
                });
                if let Some(n) = scene.node_mut(id) {
                    n.rare_mut().scope = Some(scope);
                }
            }
        }
        id
    }

    /// Captures the allocated `NodeId` upon mount (useful for popover anchoring or imperative scroll).
    pub fn capture_id(mut self, f: impl FnOnce(NodeId) + 'static) -> Self {
        self.id_out = Some(Box::new(f));
        self
    }

    // ---- Layout & Sizing ----

    pub fn w(mut self, px: f32) -> Self {
        self.style.width = Length::Px(px);
        self
    }

    pub fn h(mut self, px: f32) -> Self {
        self.style.height = Length::Px(px);
        self
    }

    pub fn w_full(mut self) -> Self {
        self.style.width = Length::Fill;
        self
    }

    pub fn h_full(mut self) -> Self {
        self.style.height = Length::Fill;
        self
    }

    pub fn w_percent(mut self, pct: f32) -> Self {
        self.style.width = Length::Percent(pct);
        self
    }

    pub fn h_percent(mut self, pct: f32) -> Self {
        self.style.height = Length::Percent(pct);
        self
    }

    pub fn flex_wrap(mut self) -> Self {
        self.style.set_flex_wrap(true);
        self
    }

    pub fn min_w(mut self, px: f32) -> Self {
        self.style.extras_mut().min_width = px;
        self
    }

    pub fn min_h(mut self, px: f32) -> Self {
        self.style.extras_mut().min_height = px;
        self
    }

    pub fn max_w(mut self, px: f32) -> Self {
        self.style.extras_mut().max_width = px;
        self
    }

    pub fn max_h(mut self, px: f32) -> Self {
        self.style.extras_mut().max_height = px;
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    pub fn gap(mut self, px: f32) -> Self {
        self.style.gap = px;
        if let NodeContent::VirtualList(vl) = &mut self.content {
            vl.state.item_gap = px.max(0.0);
        }
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.style.align = align;
        self
    }

    pub fn align_center(mut self) -> Self {
        self.style.align = Align::Center;
        self
    }

    pub fn justify(mut self, justify: Justify) -> Self {
        self.style.justify = justify;
        self
    }

    pub fn justify_between(mut self) -> Self {
        self.style.justify = Justify::SpaceBetween;
        self
    }

    pub fn justify_center(mut self) -> Self {
        self.style.justify = Justify::Center;
        self
    }

    pub fn p(mut self, all: f32) -> Self {
        self.style.padding = Edges::all(all);
        self
    }

    pub fn padding(mut self, edges: Edges) -> Self {
        self.style.padding = edges;
        self
    }

    pub fn px(mut self, h: f32) -> Self {
        self.style.padding.left = h;
        self.style.padding.right = h;
        self
    }

    pub fn py(mut self, v: f32) -> Self {
        self.style.padding.top = v;
        self.style.padding.bottom = v;
        self
    }

    pub fn margin(mut self, edges: Edges) -> Self {
        self.style.extras_mut().margin = edges;
        self
    }

    pub fn grid_columns(mut self, tracks: Vec<GridTrack>) -> Self {
        self.style.display = DisplayMode::Grid;
        self.style.set_grid_columns(tracks);
        self
    }

    /// Responsive `auto-fit` grid (automatically adds/removes columns as container resizes).
    pub fn grid_auto_fit(mut self, min_col_width: f32) -> Self {
        self.style.display = DisplayMode::Grid;
        self.style.extras_mut().grid_auto_fit_min = min_col_width;
        self
    }

    pub fn overflow(mut self, overflow: Overflow) -> Self {
        self.style.overflow = overflow;
        self
    }

    pub fn clip(mut self) -> Self {
        self.style.overflow = Overflow::Clip;
        self
    }

    pub fn hit_slop(mut self, edges: Edges) -> Self {
        self.style.extras_mut().hit_slop = edges;
        self
    }

    /// Container query: mutates `style` dynamically based on available inline container width.
    pub fn container_query(mut self, f: impl Fn(f32, &mut Style) + 'static) -> Self {
        self.rare_mut().container_query = Some(Rc::new(f));
        self
    }

    // ---- Visuals ----

    pub fn bg(mut self, color: Color) -> Self {
        self.style.set_bg_color(color);
        self
    }

    pub fn bg_gradient(
        mut self,
        start: Point,
        end: Point,
        color_start: Color,
        color_end: Color,
    ) -> Self {
        self.style.set_background(Some(Brush::linear_gradient(
            start,
            end,
            color_start,
            color_end,
        )));
        self
    }

    pub fn hover_bg(mut self, color: Color) -> Self {
        self.rare_mut().hover_bg = Some(Brush::Solid(color));
        self
    }

    pub fn active_bg(mut self, color: Color) -> Self {
        self.rare_mut().active_bg = Some(Brush::Solid(color));
        self
    }

    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.style.border_width = width;
        self.style.border_color = color;
        self
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.corners = Corners::all(radius);
        self
    }

    pub fn corners(mut self, corners: Corners) -> Self {
        self.style.corners = corners;
        self
    }

    pub fn shadow(mut self, blur_radius: f32, offset_y: f32, color: Color) -> Self {
        self.style.extras_mut().shadow = Some(ShadowStyle {
            color,
            blur_radius,
            spread: 0.0,
            offset: Point::new(0.0, offset_y),
        });
        self
    }

    pub fn backdrop_blur(mut self, radius: f32, tint: Color) -> Self {
        self.style.extras_mut().backdrop_blur = Some(BackdropBlurStyle { radius, tint });
        self
    }

    pub fn opacity(mut self, alpha: f32) -> Self {
        self.style.opacity = alpha;
        self
    }

    pub fn transform(mut self, t: Transform2D) -> Self {
        self.style.extras_mut().transform = t;
        self
    }

    pub fn focus_ring(mut self, color: Color) -> Self {
        self.style.set_focus_ring_color(Some(color));
        self
    }

    pub fn cursor(mut self, cursor: CursorShape) -> Self {
        self.cursor = cursor;
        self
    }

    // ---- Text Styling ----

    pub fn font_size(mut self, px: f32) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.size = px,
            NodeContent::RichText(d) => d.style.size = px,
            NodeContent::TextInput(d) => d.style.size = px,
            _ => {}
        }
        self
    }

    pub fn font_weight(mut self, weight: u16) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.weight = weight,
            NodeContent::RichText(d) => d.style.weight = weight,
            NodeContent::TextInput(d) => d.style.weight = weight,
            _ => {}
        }
        self
    }

    pub fn line_height(mut self, multiplier: f32) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.line_height = multiplier,
            NodeContent::RichText(d) => d.style.line_height = multiplier,
            NodeContent::TextInput(d) => d.style.line_height = multiplier,
            _ => {}
        }
        self
    }

    pub fn font_family(mut self, family: impl Into<Cow<'static, str>>) -> Self {
        let fam = family.into();
        match &mut self.content {
            NodeContent::Text(d) => d.style.family = fam,
            NodeContent::RichText(d) => d.style.family = fam,
            NodeContent::TextInput(d) => d.style.family = fam,
            _ => {}
        }
        self
    }

    pub fn text_color(mut self, color: Color) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.color = color,
            NodeContent::RichText(d) => {
                d.style.color = color;
                d.palette.text = color;
            }
            NodeContent::TextInput(d) => d.style.color = color,
            _ => {}
        }
        self
    }

    pub fn text_wrap(mut self, wrap: TextWrap) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.wrap = wrap,
            NodeContent::RichText(d) => d.style.wrap = wrap,
            _ => {}
        }
        self
    }

    pub fn text_align(mut self, align: TextAlign) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.align = align,
            NodeContent::RichText(d) => d.style.align = align,
            _ => {}
        }
        self
    }

    pub fn trim_text_box(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.trim_vertical_box = true,
            NodeContent::RichText(d) => d.style.trim_vertical_box = true,
            _ => {}
        }
        self
    }

    /// Enables mouse-drag selection, double-click word selection, triple-click select-all,
    /// and `Ctrl+C` / `Ctrl+A` clipboard copy on read-only `text(...)` or `rich_text(...)` nodes.
    pub fn selectable(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selectable = true,
            NodeContent::RichText(d) => d.selectable = true,
            _ => {}
        }
        self
    }

    /// Disables built-in text selection & drag-capture on `text(...)` / `rich_text(...)` nodes so
    /// clicks cleanly bubble to an enclosing custom editor or interactive row.
    pub fn non_selectable(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selectable = false,
            NodeContent::RichText(d) => d.selectable = false,
            _ => {}
        }
        self
    }

    pub fn selection_color(mut self, color: Color) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selection_color = color,
            NodeContent::RichText(d) => d.palette.selection = color,
            NodeContent::TextInput(d) => d.selection_color = color,
            _ => {}
        }
        self
    }

    pub fn rich_palette(mut self, palette: RichTextPalette) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.palette = palette;
            d.style.color = palette.text;
        }
        self
    }

    pub fn on_link(mut self, f: impl Fn(&str) + 'static) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.on_link = Some(Rc::new(f));
        }
        self
    }

    pub fn input_colors(mut self, placeholder: Color, caret: Color, selection: Color) -> Self {
        if let NodeContent::TextInput(d) = &mut self.content {
            d.placeholder_color = placeholder;
            d.caret_color = caret;
            d.selection_color = selection;
        }
        self
    }

    /// Enables multi-line Enter newlines inside a `text_input` (used by `text_area`).
    pub fn multiline(mut self, yes: bool) -> Self {
        if let NodeContent::TextInput(d) = &mut self.content {
            d.editor.multiline = yes;
        }
        self
    }

    // ---- Accessibility & Events ----

    pub fn role(mut self, role: Role) -> Self {
        self.semantics.role = role;
        self
    }

    pub fn aria_label(mut self, label: impl Into<String>) -> Self {
        self.semantics.set_label(Some(label.into()));
        self
    }

    pub fn aria_description(mut self, desc: impl Into<String>) -> Self {
        self.semantics.set_description(Some(desc.into()));
        self
    }

    pub fn live(mut self, politeness: LivePoliteness) -> Self {
        self.semantics.live = politeness;
        self
    }

    pub fn focusable(mut self, yes: bool) -> Self {
        self.semantics.set_focusable(yes);
        self
    }

    pub fn disabled(mut self, yes: bool) -> Self {
        self.semantics.set_disabled(yes);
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

    pub fn bind_drop_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().drop_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetDropBg(id, Some(Brush::Solid(f()))));
            });
        }));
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

    pub fn on_hover(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.rare_mut().on_hover = Some(Rc::new(f));
        self
    }

    pub fn on_pointer_down(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        self.rare_mut().on_pointer_down = Some(Rc::new(f));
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
    pub fn on_pointer_event(
        mut self,
        f: impl Fn(crate::scene::PointerDownEvent) + 'static,
    ) -> Self {
        self.rare_mut().on_pointer_down_event = Some(Rc::new(f));
        self
    }

    pub fn on_pointer_move(mut self, f: impl Fn(Point, Rect) + 'static) -> Self {
        self.rare_mut().on_pointer_move = Some(Rc::new(f));
        self
    }

    pub fn on_middle_click(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_middle_click = Some(Rc::new(f));
        self
    }

    pub fn on_blur(mut self, f: impl Fn() + 'static) -> Self {
        self.rare_mut().on_blur = Some(Rc::new(f));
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
            let last_seq = Cell::new(handle.req.get_untracked().0);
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

    // ---- Fine-Grained Reactive Bindings ----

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
        if let NodeContent::Text(d) = &mut self.content {
            d.text = f();
        }
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetText(id, f()));
            });
        }));
        self
    }

    pub fn bind_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.style.set_bg_color(f());
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetBg(id, Some(Brush::Solid(f()))));
            });
        }));
        self
    }

    /// Reactively updates hover background color (tracks Light/Dark/Hue theme switches cleanly).
    pub fn bind_hover_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().hover_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetHoverBg(id, Some(Brush::Solid(f()))));
            });
        }));
        self
    }

    /// Reactively updates active/pressed background color (tracks Light/Dark/Hue theme switches).
    pub fn bind_active_bg(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.rare_mut().active_bg = Some(Brush::Solid(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetActiveBg(id, Some(Brush::Solid(f()))));
            });
        }));
        self
    }

    /// Reactively updates 2D compositor transform (zero-relayout GPU animations).
    pub fn bind_transform(mut self, f: impl Fn() -> Transform2D + 'static) -> Self {
        self.style.extras_mut().transform = f();
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetTransform(id, f()));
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
            create_effect(move || {
                patches.push(NodePatch::SetModalScrim(id, f()));
            });
        }));
        self
    }

    pub fn bind_text_color(mut self, f: impl Fn() -> Color + 'static) -> Self {
        if let NodeContent::Text(d) = &mut self.content {
            d.style.color = f();
        }
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetTextColor(id, f()));
            });
        }));
        self
    }

    pub fn bind_rich_text(mut self, f: impl Fn() -> RichText + 'static) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.rich = f();
        }
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetRichText(id, f()));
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
            create_effect(move || {
                patches.push(NodePatch::SetRichPalette(id, f()));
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
            create_effect(move || {
                patches.push(NodePatch::SetSelectionColor(id, f()));
            });
        }));
        self
    }

    pub fn bind_border(mut self, width: f32, f: impl Fn() -> Color + 'static) -> Self {
        self.style.border_width = width;
        self.style.border_color = f();
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetBorder(id, f(), width));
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
            create_effect(move || {
                let _ = sig.get();
                patches.push(NodePatch::RefreshVirtualVisible(id));
            });
        }));
        self
    }

    /// Scrolls a `virtual_list` by the minimum offset needed to keep the target index visible
    /// whenever `target_sig` updates to `Some(index)`.
    pub fn bind_virtual_scroll_to(mut self, target_sig: Signal<Option<usize>>) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            let initialized = std::cell::Cell::new(false);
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
            create_effect(move || {
                patches.push(NodePatch::SetOpacity(id, f()));
            });
        }));
        self
    }

    /// Registers a cleanup callback executed automatically when this node's subtree is unmounted.
    pub fn on_unmount(mut self, f: impl FnOnce() + 'static) -> Self {
        self.post_mount.push(Box::new(move |_id, _patches| {
            on_cleanup(f);
        }));
        self
    }

    /// Synchronizes programmatic `aria-invalid` state with visual validation (`:user-invalid`).
    pub fn bind_invalid(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.semantics.set_invalid(f());
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetInvalid(id, f()));
            });
        }));
        self
    }

    /// Reactively enables/disables interaction and focusability for this node.
    pub fn bind_disabled(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.semantics.set_disabled(f());
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetDisabled(id, f()));
            });
        }));
        self
    }

    /// Reactively updates the hover cursor shape for this node (e.g. `Pointer` vs `Wait`).
    pub fn bind_cursor(mut self, f: impl Fn() -> CursorShape + 'static) -> Self {
        self.cursor = f();
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                patches.push(NodePatch::SetCursor(id, f()));
            });
        }));
        self
    }

    pub fn bind_focus_ring(mut self, f: impl Fn() -> Color + 'static) -> Self {
        self.style.set_focus_ring_color(Some(f()));
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                let col = f();
                patches.push(NodePatch::SetStyleFn(
                    id,
                    Box::new(move |s| s.set_focus_ring_color(Some(col))),
                ));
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
            create_effect(move || {
                let value = compute();
                let apply_inner = Rc::clone(&apply);
                patches.push(NodePatch::SetStyleFn(
                    id,
                    Box::new(move |s| apply_inner(value, s)),
                ));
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

    /// Reactively invalidates a [`canvas`] node whenever any reactive signal read inside `track`
    /// changes — guaranteeing `0.0%` redraw work when idle.
    pub fn invalidate_canvas_when(mut self, track: impl Fn() + 'static) -> Self {
        self.post_mount.push(Box::new(move |id, patches| {
            create_effect(move || {
                track();
                patches.push(NodePatch::InvalidateCanvas(id));
            });
        }));
        self
    }

    // ---- Children ----

    pub fn child(mut self, child: Self) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, iter: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(iter);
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
}

/// Reactive single-child container whose subtree is rebuilt (with full scope cleanup of the
/// previous subtree) whenever signals read by `deps` change.
pub fn dynamic_view<T: 'static>(
    deps: impl Fn() -> T + 'static,
    render: impl Fn(T) -> View + 'static,
) -> View {
    col().bind_children(deps, move |v| vec![render(v)])
}

// =========================================================================
// Free Constructor Functions (Clean Fluent Rust API — Zero Proc-Macros)
// =========================================================================

pub fn col() -> View {
    View::container(DisplayMode::FlexColumn)
}

pub fn row() -> View {
    View::container(DisplayMode::FlexRow)
}

pub fn grid() -> View {
    View::container(DisplayMode::Grid)
}

pub fn stack() -> View {
    View::container(DisplayMode::Stack)
}

pub fn scroll_y() -> View {
    col().overflow(Overflow::ScrollY)
}

pub fn scroll_x() -> View {
    row().overflow(Overflow::ScrollX)
}

/// Live RGBA8 image / video canvas node rendered directly via `iney-render` with rounded corners.
pub fn image_canvas(initial: ImageFrame) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.semantics.role = Role::Video;
    v.content = NodeContent::Image(Box::new(ImageNodeData {
        width: initial.width,
        height: initial.height,
        rgba: initial.rgba,
        dirty: true,
        atlas_slot: None,
    }));
    v
}

/// Programmable GPU & 2D vector canvas node (`NodeContent::Canvas`) with cached dirty-invalidation.
///
/// The `draw` callback runs ONLY on mount, resize, or reactive [`View::invalidate_canvas_when`]
/// triggers — never on idle frames (`0.0%` CPU/GPU idle invariant).
pub fn canvas(draw: impl FnMut(&mut CanvasContext<'_>) + 'static) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.semantics.role = Role::Image;
    v.content = NodeContent::Canvas(Box::new(CanvasNodeData {
        draw: Box::new(draw),
        dirty: true,
        last_bounds: Rect::ZERO,
        last_scale: 0.0,
        cached_commands: iney_render::DisplayList::default(),
        vector_buf: None,
        vector_atlas_slot: None,
        has_vector_pixels: false,
        vector_dirty: false,
    }));
    v
}

pub fn text(content: impl Into<String>) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.content = NodeContent::Text(Box::new(TextNodeData {
        text: content.into(),
        style: TextStyle::default(),
        selectable: false,
        selection_anchor: 0,
        selection_head: 0,
        selection_color: Color::oklch(0.55, 0.18, 255.0).with_alpha(0.42),
        cached: None,
        cached_width: -1.0,
    }));
    v
}

/// Multi-style rich text node supporting bold/italic/code/strikethrough, clickable links,
/// interactive `||spoilers||`, and mouse selection + `Ctrl+C` copy.
pub fn rich_text(rich: RichText) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.content = NodeContent::RichText(Box::new(RichTextNodeData {
        rich,
        style: TextStyle::default(),
        palette: RichTextPalette::default(),
        selectable: true,
        selection_anchor: 0,
        selection_head: 0,
        revealed_spoilers: Vec::new(),
        hovered_link: None,
        on_link: None,
        cached: None,
        cached_width: -1.0,
    }));
    v
}

pub fn text_reactive(f: impl Fn() -> String + 'static) -> View {
    text("").bind_text(f)
}

pub fn text_input(placeholder: impl Into<String>) -> View {
    let mut v = View::container(DisplayMode::FlexRow);
    v.semantics.role = Role::TextInput;
    v.semantics.set_focusable(true);
    v.cursor = CursorShape::Text;
    v.content = NodeContent::TextInput(Box::new(TextInputData {
        editor: TextEditor::new(""),
        style: TextStyle::default(),
        placeholder: placeholder.into(),
        placeholder_color: Color::oklch(0.62, 0.015, 255.0),
        caret_color: Color::oklch(0.75, 0.17, 255.0),
        selection_color: Color::oklch(0.55, 0.18, 255.0).with_alpha(0.4),
        cached: None,
        cached_width: -1.0,
    }));
    v
}

pub fn virtual_list(
    initial_count: usize,
    estimated_item_height: f32,
    reverse_anchor: bool,
    item_builder: impl Fn(usize) -> View + 'static,
) -> View {
    let mut v = View::container(DisplayMode::FlexColumn);
    v.style.overflow = Overflow::Clip;
    v.semantics.role = Role::List;
    v.content = NodeContent::VirtualList(Box::new(VirtualListData {
        state: VirtualListState::new(initial_count, estimated_item_height, reverse_anchor),
        builder: Rc::new(item_builder) as VirtualItemBuilder,
        visible_slots: std::collections::HashMap::new(),
        last_positions: Vec::new(),
        on_scroll_bottom_distance: None,
    }));
    v
}

/// Top-layer modal dialog (dims backdrop, marks underlying tree `inert`, supports light-dismiss).
pub fn modal_dialog(light_dismiss: bool, scrim: Color) -> View {
    let mut v = col();
    v.semantics.role = Role::Dialog;
    v.style.set_overlay(OverlayKind::ModalDialog {
        light_dismiss,
        scrim,
    });
    v
}

/// Top-layer anchor-positioned popover / context menu (auto-flips at viewport boundaries).
pub fn popover(
    anchor: Option<NodeId>,
    placement: AnchorPlacement,
    offset: f32,
    light_dismiss: bool,
) -> View {
    let mut v = col();
    v.semantics.role = Role::Menu;
    v.style.set_overlay(OverlayKind::Popover {
        anchor,
        anchor_point: None,
        placement,
        offset,
        light_dismiss,
    });
    v
}
