//! Ergonomic fluent declarative Rust builder API (`row()`, `col()`, `grid()`, `text()`,
//! `text_input()`, `virtual_list()`, `modal_dialog()`, `popover()`) with fine-grained
//! `Signal<T>` reactive bindings and zero proc-macros.

mod bindings;
mod constructors;
mod events;
mod style;

use iney_platform::CursorShape;
use iney_reactive::{
    ScopeId, Signal, create_effect, create_scope, create_signal, dispose_scope, on_cleanup,
    provide_context, untrack, with_scope,
};

use crate::NodeId;
use crate::scene::{NodeContent, NodePatch, NodeRare, PatchQueue, Scene, Semantics};
use crate::style::{DisplayMode, Style};

pub use bindings::IntoReactive;
pub use constructors::{
    canvas, col, grid, image_canvas, modal_dialog, popover, rich_text, row, scroll_x, scroll_y,
    stack, text, text_input, text_reactive, virtual_list,
};

pub(super) type PostMountHook = Box<dyn FnOnce(NodeId, PatchQueue)>;
pub(super) type VisiblePredicate = Box<dyn Fn() -> bool>;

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
    pub(super) req: Signal<(u64, bool)>,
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
    pub(super) style: Style,
    pub(super) content: NodeContent,
    pub(super) semantics: Semantics,
    pub(super) rare: Option<Box<NodeRare>>,
    pub(super) cursor: CursorShape,
    pub(super) visible: bool,
    pub(super) visible_preds: Vec<VisiblePredicate>,
    pub(super) children: Vec<Self>,
    pub(super) post_mount: Vec<PostMountHook>,
    pub(super) owned_scope: Option<ScopeId>,
    pub(super) mount_scope: Option<ScopeId>,
    pub(super) id_out: Option<Box<dyn FnOnce(NodeId)>>,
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
    pub(super) fn container(display: DisplayMode) -> Self {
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
            mount_scope: None,
            id_out: None,
        }
    }

    #[inline]
    pub(super) fn rare_mut(&mut self) -> &mut NodeRare {
        self.rare.get_or_insert_with(Box::default)
    }

    /// Attaches an existing reactive [`ScopeId`] to this node's lifetime so unmounting the node
    /// disposes the scope (and any nested scopes created inside it).
    ///
    /// When nested [`scoped_view`] or [`context_provider`] wrappers attach multiple scopes to the
    /// same root `View`, the innermost scope is preserved for mounting children, hooks, and event
    /// context lookups while the outermost scope is disposed automatically on unmount.
    pub const fn with_owned_scope(mut self, scope: ScopeId) -> Self {
        if self.mount_scope.is_none() {
            self.mount_scope = Some(scope);
        }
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
        let mount_scope = self.mount_scope.or(self.owned_scope);
        let mut initial_visible = self.visible;
        if initial_visible && !self.visible_preds.is_empty() {
            let eval_preds = |preds: &[VisiblePredicate]| {
                let mut vis = true;
                for pred in preds {
                    if !pred() {
                        vis = false;
                    }
                }
                vis
            };
            initial_visible = match mount_scope {
                Some(scope) => with_scope(scope, || untrack(|| eval_preds(&self.visible_preds))),
                None => untrack(|| eval_preds(&self.visible_preds)),
            };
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
        if let Some(owned) = self.owned_scope {
            let active = mount_scope.unwrap_or(owned);
            with_scope(active, || {
                for child in children {
                    let cid = child.mount(scene);
                    scene.add_child(id, cid);
                }
                for hook in hooks {
                    hook(id, patches.clone());
                }
                if active != owned {
                    on_cleanup(move || dispose_scope(owned));
                }
            });
            if let Some(n) = scene.node_mut(id) {
                n.rare_mut().scope = Some(active);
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

    // ---- Children ----

    pub fn child(mut self, child: Self) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, iter: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(iter);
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

/// Like [`dynamic_view`], but skips rebuilding the subtree whenever `deps()` returns a value equal
/// (`PartialEq`) to the previously rendered value (ideal for reactive `@if` / `@match` branches).
pub fn dynamic_view_eq<T: PartialEq + Clone + 'static>(
    deps: impl Fn() -> T + 'static,
    render: impl Fn(T) -> View + 'static,
) -> View {
    col().bind_children_eq(deps, move |v| vec![render(v)])
}
