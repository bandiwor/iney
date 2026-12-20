//! Scope-bound async tasks, reactive [`Resource`] data loaders with stale-result protection,
//! and [`AsyncAction`] mutation controllers.

use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::rc::Rc;

use iney_runtime::{CancelHandle, TaskHandle, spawn, spawn_local};

use crate::{ReadSignal, Signal, batch, create_effect, create_signal, on_cleanup};

/// Spawns a UI-thread `!Send` async task bound to the current reactive scope.
///
/// When the enclosing `ScopeId` (e.g. a mounted widget or route screen) is disposed, the task
/// is cancelled immediately via [`on_cleanup`].
pub fn spawn_local_scoped<T: 'static>(fut: impl Future<Output = T> + 'static) -> TaskHandle<T> {
    let handle = spawn_local(fut);
    let cancel = handle.cancel_handle();
    on_cleanup(move || cancel.cancel());
    handle
}

/// Spawns a background `Send` async task bound to the current reactive scope.
///
/// Automatically cancelled when the enclosing `ScopeId` is disposed via [`on_cleanup`].
pub fn spawn_scoped<T, F>(fut: F) -> TaskHandle<T>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let handle = spawn(fut);
    let cancel = handle.cancel_handle();
    on_cleanup(move || cancel.cancel());
    handle
}

// =========================================================================
// Reactive Async Resource (`Loading` / `Ready(T)` / `Error(E)`)
// =========================================================================

/// Lifecycle state of an asynchronous reactive [`Resource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceState<T, E = String> {
    Loading,
    Ready(T),
    Error(E),
    /// The in-flight load was explicitly cancelled via [`Resource::cancel`].
    Cancelled,
}

impl<T, E> ResourceState<T, E> {
    #[inline]
    pub const fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    #[inline]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    #[inline]
    pub const fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    #[inline]
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    #[inline]
    pub const fn data(&self) -> Option<&T> {
        match self {
            Self::Ready(v) => Some(v),
            _ => None,
        }
    }

    #[inline]
    pub const fn error(&self) -> Option<&E> {
        match self {
            Self::Error(e) => Some(e),
            _ => None,
        }
    }
}

/// Reactive handle to an asynchronously loaded resource with automatic cancellation,
/// reactive dependency tracking, and stale-result protection.
pub struct Resource<T: 'static, E: 'static = String> {
    state: Signal<ResourceState<T, E>>,
    loading: Signal<bool>,
    trigger: Signal<u64>,
    latest_req: Rc<Cell<u64>>,
    active_cancel: Rc<RefCell<Option<CancelHandle>>>,
}

impl<T: 'static, E: 'static> Clone for Resource<T, E> {
    fn clone(&self) -> Self {
        Self {
            state: self.state,
            loading: self.loading,
            trigger: self.trigger,
            latest_req: Rc::clone(&self.latest_req),
            active_cancel: Rc::clone(&self.active_cancel),
        }
    }
}

impl<T: 'static, E: 'static> fmt::Debug for Resource<T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resource")
            .field("loading", &self.loading.get_untracked())
            .finish_non_exhaustive()
    }
}

impl<T: 'static, E: 'static> Resource<T, E> {
    /// Read-only reactive signal of the current [`ResourceState`].
    #[inline]
    pub fn state(&self) -> ReadSignal<ResourceState<T, E>> {
        self.state.read_only()
    }

    /// Read-only reactive signal indicating whether a fetch is currently in flight.
    #[inline]
    pub fn loading(&self) -> ReadSignal<bool> {
        self.loading.read_only()
    }

    /// Returns `true` if a request is currently in flight (reactively tracked).
    #[inline]
    pub fn is_loading(&self) -> bool {
        self.loading.get()
    }

    /// Clones the current [`ResourceState`] while subscribing the active effect.
    pub fn get(&self) -> ResourceState<T, E>
    where
        T: Clone,
        E: Clone,
    {
        self.state.get()
    }

    /// Borrows the current [`ResourceState`] while subscribing the active effect.
    pub fn with<R>(&self, f: impl FnOnce(&ResourceState<T, E>) -> R) -> R {
        self.state.with(f)
    }

    /// Returns a cloned copy of the loaded data if [`ResourceState::Ready`], subscribing reactively.
    pub fn data(&self) -> Option<T>
    where
        T: Clone,
    {
        self.state.with(|s| s.data().cloned())
    }

    /// Returns a cloned copy of the error if [`ResourceState::Error`], subscribing reactively.
    pub fn error(&self) -> Option<E>
    where
        E: Clone,
    {
        self.state.with(|s| s.error().cloned())
    }

    /// Cancels any in-flight request and triggers a fresh reload.
    pub fn refetch(&self) {
        self.trigger.update(|v| *v = v.wrapping_add(1));
    }

    /// Cancels the currently active request (if any).
    ///
    /// If a load is currently in flight, transitions atomically to [`ResourceState::Cancelled`]
    /// and sets `loading` to `false` so [`Self::state`] and [`Self::is_loading`] never diverge.
    /// Already settled (`Ready`/`Error`/`Cancelled`) resources remain unchanged.
    pub fn cancel(&self) {
        let prev = self.active_cancel.borrow_mut().take();
        if let Some(prev) = prev {
            prev.cancel();
        }
        let was_loading =
            self.state.with_untracked(ResourceState::is_loading) || self.loading.get_untracked();
        if was_loading {
            self.latest_req.set(self.latest_req.get().wrapping_add(1));
            batch(|| {
                if self.state.with_untracked(ResourceState::is_loading) {
                    self.state.set(ResourceState::Cancelled);
                }
                self.loading.set(false);
            });
        }
    }
}

/// Creates a reactive asynchronous [`Resource`] backed by `fetcher`.
///
/// Any `Signal` read synchronously inside `fetcher` before returning its `Future` is tracked
/// automatically: whenever those signals change (or [`Resource::refetch`] is called), any previous
/// in-flight request is cancelled, stale out-of-order completions are discarded, and the new
/// future runs on the UI-thread `LocalExecutor`. When the enclosing scope is disposed, the active
/// request is automatically cancelled.
pub fn create_resource<T, E, Fut>(fetcher: impl Fn() -> Fut + 'static) -> Resource<T, E>
where
    T: 'static,
    E: 'static,
    Fut: Future<Output = Result<T, E>> + 'static,
{
    let state = create_signal(ResourceState::<T, E>::Loading);
    let loading = create_signal(true);
    let trigger = create_signal(0_u64);
    let latest_req = Rc::new(Cell::new(0_u64));
    let disposed = Rc::new(Cell::new(false));
    let active_cancel: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));

    // Automatically cancel any in-flight request when the owning reactive scope is disposed.
    {
        let disposed_clean = Rc::clone(&disposed);
        let cancel_clean = Rc::clone(&active_cancel);
        on_cleanup(move || {
            disposed_clean.set(true);
            let prev = cancel_clean.borrow_mut().take();
            if let Some(prev) = prev {
                prev.cancel();
            }
        });
    }

    let req_eff = Rc::clone(&latest_req);
    let disp_eff = Rc::clone(&disposed);
    let cancel_eff = Rc::clone(&active_cancel);

    create_effect(move || {
        // Subscribe to explicit `refetch()` triggers as well as any signals read inside `fetcher()`.
        let _ = trigger.get();
        let fut = fetcher();

        // Cancel any previous in-flight request and bump request sequence for stale protection.
        let prev = cancel_eff.borrow_mut().take();
        if let Some(prev) = prev {
            prev.cancel();
        }
        let req_id = req_eff.get().wrapping_add(1);
        req_eff.set(req_id);

        batch(|| {
            state.set(ResourceState::Loading);
            loading.set(true);
        });

        let req_done = Rc::clone(&req_eff);
        let disp_done = Rc::clone(&disp_eff);
        let cancel_done = Rc::clone(&cancel_eff);
        let handle = spawn_local(async move {
            let result = fut.await;
            if disp_done.get() || req_done.get() != req_id {
                return;
            }
            let _ = cancel_done.borrow_mut().take();
            batch(|| {
                match result {
                    Ok(data) => state.set(ResourceState::Ready(data)),
                    Err(err) => state.set(ResourceState::Error(err)),
                }
                loading.set(false);
            });
        });
        *cancel_eff.borrow_mut() = Some(handle.cancel_handle());
    });

    Resource {
        state,
        loading,
        trigger,
        latest_req,
        active_cancel,
    }
}

/// Convenience variant of [`create_resource`] for infallible futures returning `T`.
pub fn create_resource_ok<T, Fut>(fetcher: impl Fn() -> Fut + 'static) -> Resource<T, Infallible>
where
    T: 'static,
    Fut: Future<Output = T> + 'static,
{
    create_resource(move || {
        let fut = fetcher();
        async move { Ok(fut.await) }
    })
}

// =========================================================================
// Reactive Async Action (`Idle` / `Pending` / `Success(T)` / `Error(E)`)
// =========================================================================

/// Lifecycle state of a user-triggered [`AsyncAction`] (e.g. form submit, API mutation, save).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionState<T, E = String> {
    Idle,
    Pending,
    Success(T),
    Error(E),
}

impl<T, E> ActionState<T, E> {
    #[inline]
    pub const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    #[inline]
    pub const fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    #[inline]
    pub const fn is_success(&self) -> bool {
        matches!(self, Self::Success(_))
    }

    #[inline]
    pub const fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }
}

type ActionRunner<I> = Rc<dyn Fn(I)>;

/// Reactive controller for imperative user-triggered async mutations with double-submit guard,
/// stale-result protection, and automatic cancellation on scope disposal.
pub struct AsyncAction<I: 'static, T: 'static = (), E: 'static = String> {
    state: Signal<ActionState<T, E>>,
    pending: Signal<bool>,
    latest_req: Rc<Cell<u64>>,
    active_cancel: Rc<RefCell<Option<CancelHandle>>>,
    runner: ActionRunner<I>,
}

impl<I: 'static, T: 'static, E: 'static> Clone for AsyncAction<I, T, E> {
    fn clone(&self) -> Self {
        Self {
            state: self.state,
            pending: self.pending,
            latest_req: Rc::clone(&self.latest_req),
            active_cancel: Rc::clone(&self.active_cancel),
            runner: Rc::clone(&self.runner),
        }
    }
}

impl<I: 'static, T: 'static, E: 'static> fmt::Debug for AsyncAction<I, T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncAction")
            .field("pending", &self.pending.get_untracked())
            .finish_non_exhaustive()
    }
}

impl<I: 'static, T: 'static, E: 'static> AsyncAction<I, T, E> {
    /// Launches the action with `input`, cancelling any previous in-flight invocation.
    pub fn dispatch(&self, input: I) {
        (self.runner)(input);
    }

    /// Launches the action only if it is not currently pending (prevents button double-submit).
    /// Returns `true` if started, `false` if already running.
    pub fn dispatch_if_idle(&self, input: I) -> bool {
        if self.pending.get_untracked() {
            return false;
        }
        (self.runner)(input);
        true
    }

    /// Read-only reactive signal of the current [`ActionState`].
    #[inline]
    pub fn state(&self) -> ReadSignal<ActionState<T, E>> {
        self.state.read_only()
    }

    /// Read-only reactive signal indicating whether the action is currently pending.
    #[inline]
    pub fn pending(&self) -> ReadSignal<bool> {
        self.pending.read_only()
    }

    /// Returns `true` while the action is running (reactively tracked).
    #[inline]
    pub fn is_pending(&self) -> bool {
        self.pending.get()
    }

    /// Clones the current [`ActionState`] while subscribing the active effect.
    pub fn get(&self) -> ActionState<T, E>
    where
        T: Clone,
        E: Clone,
    {
        self.state.get()
    }

    /// Cancels any active invocation.
    ///
    /// If an invocation is currently [`ActionState::Pending`], transitions atomically back to
    /// [`ActionState::Idle`] and sets `pending` to `false` so [`Self::state`] and
    /// [`Self::is_pending`] never diverge. Already completed (`Success`/`Error`) states are
    /// preserved (use [`Self::reset`] to clear a completed result back to `Idle`).
    pub fn cancel(&self) {
        let prev = self.active_cancel.borrow_mut().take();
        if let Some(prev) = prev {
            prev.cancel();
        }
        let was_pending =
            self.state.with_untracked(ActionState::is_pending) || self.pending.get_untracked();
        if was_pending {
            self.latest_req.set(self.latest_req.get().wrapping_add(1));
            batch(|| {
                if self.state.with_untracked(ActionState::is_pending) {
                    self.state.set(ActionState::Idle);
                }
                self.pending.set(false);
            });
        }
    }

    /// Cancels any active invocation and returns atomically to [`ActionState::Idle`].
    pub fn reset(&self) {
        let prev = self.active_cancel.borrow_mut().take();
        if let Some(prev) = prev {
            prev.cancel();
        }
        self.latest_req.set(self.latest_req.get().wrapping_add(1));
        batch(|| {
            self.state.set(ActionState::Idle);
            self.pending.set(false);
        });
    }
}

/// Creates a reactive [`AsyncAction`] bound to the current scope.
///
/// Ideal for form submissions, "Save" buttons, and network mutations where you want reactive
/// `pending()` loading indicators, double-click prevention, and automatic cancellation on unmount.
pub fn create_async_action<I, T, E, Fut>(
    action: impl Fn(I) -> Fut + 'static,
) -> AsyncAction<I, T, E>
where
    I: 'static,
    T: 'static,
    E: 'static,
    Fut: Future<Output = Result<T, E>> + 'static,
{
    let state = create_signal(ActionState::<T, E>::Idle);
    let pending = create_signal(false);
    let latest_req = Rc::new(Cell::new(0_u64));
    let disposed = Rc::new(Cell::new(false));
    let active_cancel: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));

    {
        let disp_clean = Rc::clone(&disposed);
        let cancel_clean = Rc::clone(&active_cancel);
        on_cleanup(move || {
            disp_clean.set(true);
            let prev = cancel_clean.borrow_mut().take();
            if let Some(prev) = prev {
                prev.cancel();
            }
        });
    }

    let action_rc = Rc::new(action);
    let req_run = Rc::clone(&latest_req);
    let disp_run = Rc::clone(&disposed);
    let cancel_run = Rc::clone(&active_cancel);

    let runner: ActionRunner<I> = Rc::new(move |input: I| {
        if disp_run.get() {
            return;
        }
        let prev = cancel_run.borrow_mut().take();
        if let Some(prev) = prev {
            prev.cancel();
        }
        let req_id = req_run.get().wrapping_add(1);
        req_run.set(req_id);

        batch(|| {
            state.set(ActionState::Pending);
            pending.set(true);
        });

        let fut = (action_rc)(input);
        let req_done = Rc::clone(&req_run);
        let disp_done = Rc::clone(&disp_run);
        let cancel_done = Rc::clone(&cancel_run);

        let handle = spawn_local(async move {
            let res = fut.await;
            if disp_done.get() || req_done.get() != req_id {
                return;
            }
            let _ = cancel_done.borrow_mut().take();
            batch(|| {
                match res {
                    Ok(v) => state.set(ActionState::Success(v)),
                    Err(e) => state.set(ActionState::Error(e)),
                }
                pending.set(false);
            });
        });
        *cancel_run.borrow_mut() = Some(handle.cancel_handle());
    });

    AsyncAction {
        state,
        pending,
        latest_req,
        active_cancel,
        runner,
    }
}
