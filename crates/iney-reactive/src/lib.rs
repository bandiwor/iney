//! Zero-dependency fine-grained reactive signal system backed by a flat generational arena.
//!
//! Provides `Signal<T>`, `ReadSignal<T>`, `Memo<T>`, `Effect`, `ScopeId`, `batch`, `untrack`,
//! and thread-safe `SignalSender<T>` wakeup channels for background workers.

mod resource;
mod sender;
mod signal;
mod store;

use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Arc;

pub use resource::{
    ActionState, AsyncAction, Resource, ResourceState, create_async_action, create_resource,
    create_resource_ok, spawn_local_scoped, spawn_scoped,
};
pub use sender::SignalSender;
use store::ReactiveStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SlotId {
    pub(crate) index: u32,
    pub(crate) generation: NonZeroU32,
}

#[inline]
pub(crate) const fn next_generation(g: NonZeroU32) -> NonZeroU32 {
    match g.checked_add(1) {
        Some(next) => next,
        None => NonZeroU32::MIN,
    }
}

/// Lifetime scope handle (`Option<ScopeId>` is 8 bytes via `NonZeroU32` niche optimization).
///
/// Strictly thread-local (`!Send + !Sync`) because scopes live in the thread-local reactive arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopeId(pub(crate) SlotId, pub(crate) PhantomData<*const ()>);

impl ScopeId {
    #[inline]
    pub(crate) const fn new(id: SlotId) -> Self {
        Self(id, PhantomData)
    }
}

/// Identifier of an effect / memo computation node (`Option<EffectId>` is 8 bytes).
///
/// Strictly thread-local (`!Send + !Sync`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EffectId(pub(crate) SlotId, pub(crate) PhantomData<*const ()>);

impl EffectId {
    #[inline]
    pub(crate) const fn new(id: SlotId) -> Self {
        Self(id, PhantomData)
    }
}

const _: () = {
    assert!(size_of::<SlotId>() == 8);
    assert!(size_of::<Option<SlotId>>() == 8);
    assert!(size_of::<Option<ScopeId>>() == 8);
    assert!(size_of::<Option<EffectId>>() == 8);
    assert!(size_of::<Signal<u32>>() == 8);
    assert!(size_of::<ReadSignal<u32>>() == 8);
    assert!(size_of::<Option<Signal<u32>>>() == 8);
};

/// Copyable thread-local handle (`!Send + !Sync`) to a reactive value stored in the reactive arena.
///
/// To update a signal from background threads, create a [`SignalSender<T>`] via [`Signal::sender`].
///
/// ```compile_fail
/// use iney_reactive::create_signal;
/// let sig = create_signal(1_i32);
/// std::thread::spawn(move || sig.set(2));
/// ```
pub struct Signal<T: 'static> {
    pub(crate) id: SlotId,
    pub(crate) _marker: PhantomData<*const T>,
}

impl<T: 'static> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Signal<T> {}

impl<T: 'static> PartialEq for Signal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T: 'static> Eq for Signal<T> {}

impl<T: 'static> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("index", &self.id.index)
            .field("generation", &self.id.generation)
            .finish()
    }
}

/// Read-only thread-local view (`!Send + !Sync`) of a `Signal<T>` or `Memo<T>`.
pub struct ReadSignal<T: 'static> {
    pub(crate) id: SlotId,
    pub(crate) _marker: PhantomData<*const T>,
}

impl<T: 'static> Clone for ReadSignal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for ReadSignal<T> {}

impl<T: 'static> PartialEq for ReadSignal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T: 'static> Eq for ReadSignal<T> {}

impl<T: 'static> fmt::Debug for ReadSignal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadSignal")
            .field("index", &self.id.index)
            .field("generation", &self.id.generation)
            .finish()
    }
}

/// Cached derived computation that only propagates downstream when its output changes.
pub struct Memo<T: 'static> {
    signal: ReadSignal<T>,
    effect: EffectId,
}

impl<T: 'static> Clone for Memo<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Memo<T> {}

impl<T: 'static> fmt::Debug for Memo<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Memo")
            .field("signal", &self.signal)
            .field("effect", &self.effect)
            .finish()
    }
}

thread_local! {
    pub(crate) static STORE: RefCell<ReactiveStore> = RefCell::new(ReactiveStore::new());
}

/// Resets the thread-local reactive arena. Useful for isolated unit tests.
pub fn reset_runtime() {
    STORE.with(|s| {
        *s.borrow_mut() = ReactiveStore::new();
    });
}

/// Registers a thread-safe wake callback invoked when background threads push signal updates.
pub fn set_wake_callback(cb: Option<Arc<dyn Fn() + Send + Sync>>) {
    STORE.with(|s| {
        s.borrow().hub.set_wake(cb);
    });
}

/// Registers a UI-thread hook called whenever any signal changes (e.g. to request a repaint).
pub fn set_dirty_hook(cb: Option<Box<dyn FnMut()>>) {
    STORE.with(|s| {
        s.borrow_mut().ui_dirty_hook = cb;
    });
}

/// Applies all queued cross-thread signal updates inside a single glitch-free batch.
/// Returns the number of applied updates.
pub fn drain_cross_thread_updates() -> usize {
    let tasks = STORE.with(|s| s.borrow().hub.drain());
    let count = tasks.len();
    if count > 0 {
        batch(|| {
            for task in tasks {
                (task.apply)();
            }
        });
    }
    count
}

struct ScopeRestoreGuard(ScopeId);

impl Drop for ScopeRestoreGuard {
    fn drop(&mut self) {
        STORE.with(|s| {
            s.borrow_mut().current_scope = self.0;
        });
    }
}

struct UntrackGuard;

impl Drop for UntrackGuard {
    fn drop(&mut self) {
        STORE.with(|s| {
            s.borrow_mut().tracking_stack.pop();
        });
    }
}

struct BatchGuard;

impl Drop for BatchGuard {
    fn drop(&mut self) {
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            store.batch_depth = store.batch_depth.saturating_sub(1);
            store.batch_depth == 0 && store.has_dirty_effects() && !std::thread::panicking()
        });
        if should_flush {
            flush_dirty_effects();
        }
    }
}

/// Creates a child lifetime scope and executes `f` inside it.
pub fn create_scope<R>(f: impl FnOnce(ScopeId) -> R) -> (ScopeId, R) {
    let (scope_id, prev_scope) = STORE.with(|s| {
        let mut store = s.borrow_mut();
        let parent = store.current_scope;
        let id = store.alloc_scope(parent);
        store.current_scope = id;
        (id, parent)
    });
    let _restore = ScopeRestoreGuard(prev_scope);
    let result = f(scope_id);
    (scope_id, result)
}

/// Runs `f` inside an existing scope so newly created signals/effects are owned by it.
pub fn with_scope<R>(scope_id: ScopeId, f: impl FnOnce() -> R) -> R {
    let prev = STORE.with(|s| {
        let mut store = s.borrow_mut();
        let prev = store.current_scope;
        store.current_scope = scope_id;
        prev
    });
    let _restore = ScopeRestoreGuard(prev);
    f()
}

/// Returns the currently active reactive [`ScopeId`].
pub fn current_scope() -> ScopeId {
    STORE.with(|s| s.borrow().current_scope)
}

/// Provides a typed context value in the current reactive scope for all descendant scopes,
/// views, and effects created within it.
///
/// Providing a value of the same type in a nested scope shadows the outer value locally until
/// that scope is disposed, at which point the context value is automatically dropped.
pub fn provide_context<T: 'static>(value: T) {
    // Drop any replaced context value outside the `STORE` borrow so its `Drop` impl can safely
    // interact with signals or scopes.
    let replaced = STORE.with(|s| {
        let mut store = s.borrow_mut();
        let scope = store.current_scope;
        store.provide_context(scope, value)
    });
    drop(replaced);
}

/// Looks up the nearest ancestor (or current) scope context value of type `T`, returning `None`
/// if no context of type `T` has been provided.
pub fn try_use_context<T: Clone + 'static>() -> Option<T> {
    STORE.with(|s| {
        let store = s.borrow();
        store.get_context::<T>(store.current_scope)
    })
}

/// Looks up the nearest ancestor (or current) scope context value of type `T`.
///
/// # Panics
/// Panics with a diagnostic message if no context of type `T` was provided in the current or any
/// enclosing reactive scope.
pub fn use_context<T: Clone + 'static>() -> T {
    try_use_context::<T>().unwrap_or_else(|| {
        panic!(
            "iney_reactive::use_context<{}>: no context of this type was provided in the current or any enclosing scope",
            std::any::type_name::<T>()
        )
    })
}

/// Registers a cleanup callback executed automatically when the current reactive scope is disposed.
pub fn on_cleanup(f: impl FnOnce() + 'static) {
    STORE.with(|s| {
        let mut store = s.borrow_mut();
        let scope = store.current_scope;
        store.add_cleanup(scope, Box::new(f));
    });
}

/// Disposes `scope_id` and all signals, effects, cleanups, contexts, and child scopes owned by it.
pub fn dispose_scope(scope_id: ScopeId) {
    let (cleanups, dropped_contexts) = STORE.with(|s| s.borrow_mut().dispose_scope(scope_id));
    for cleanup in cleanups {
        cleanup();
    }
    drop(dropped_contexts);
}

/// Creates a reactive `Signal<T>` in the current scope.
pub fn create_signal<T: 'static>(initial: T) -> Signal<T> {
    let id = STORE.with(|s| s.borrow_mut().alloc_signal(initial));
    Signal {
        id,
        _marker: PhantomData,
    }
}

struct MemoInitGuard {
    effect_id: EffectId,
    committed: bool,
}

impl Drop for MemoInitGuard {
    fn drop(&mut self) {
        STORE.with(|s| {
            let mut store = s.borrow_mut();
            store.tracking_stack.pop();
            if !self.committed {
                store.dispose_effect(self.effect_id);
            }
        });
    }
}

/// Creates a derived `Memo<T>` that recomputes only when its tracked dependencies change
/// and notifies downstream subscribers only when `new_value != old_value`.
pub fn create_memo<T: PartialEq + Clone + 'static>(
    mut compute: impl FnMut() -> T + 'static,
) -> Memo<T> {
    // Single depth-0 effect + single Signal<T>: halves slot/heap overhead and eliminates the
    // redundant Option<T> wrapper, extra clone, and second effect flush while keeping diamond
    // dependencies glitch-free (all depth-0 memos settle before depth-2 user effects).
    let effect_id = STORE.with(|s| {
        let mut store = s.borrow_mut();
        let eid = store.alloc_effect_placeholder(0);
        store.tracking_stack.push(Some(eid));
        eid
    });
    let mut guard = MemoInitGuard {
        effect_id,
        committed: false,
    };
    let initial = compute();
    guard.committed = true;
    drop(guard);

    let signal = create_signal(initial);
    STORE.with(|s| {
        if let Some(eff) = s.borrow_mut().effect_slot_mut(effect_id) {
            eff.callback = Some(Box::new(move || {
                let next = compute();
                let _ = signal.set_if_changed(next);
            }));
        }
    });
    Memo {
        signal: signal.read_only(),
        effect: effect_id,
    }
}

/// Creates a reactive `Effect` that runs immediately and re-runs whenever any tracked signal read
/// during its last execution changes.
pub fn create_effect(f: impl FnMut() + 'static) -> EffectId {
    create_effect_with_depth(2, f)
}

/// Runs `handler(value)` whenever any signal read by `source` changes, skipping the initial run.
///
/// `handler` always executes inside [`untrack`] so side effects (such as persistence, logging, or
/// reading auxiliary state) never create accidental reactive subscriptions.
pub fn watch<T: 'static>(
    mut source: impl FnMut() -> T + 'static,
    mut handler: impl FnMut(T) + 'static,
) -> EffectId {
    let mut initialized = false;
    create_effect(move || {
        let value = source();
        if initialized {
            untrack(|| handler(value));
        } else {
            initialized = true;
        }
    })
}

fn create_effect_with_depth(depth: u16, f: impl FnMut() + 'static) -> EffectId {
    let id = STORE.with(|s| s.borrow_mut().alloc_effect(Box::new(f), depth));
    run_effect(id);
    id
}

/// Executes `f` without tracking any signal reads in the enclosing effect.
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    STORE.with(|s| s.borrow_mut().tracking_stack.push(None));
    let _guard = UntrackGuard;
    f()
}

/// Groups multiple signal writes so downstream memos and effects execute once after `f` completes.
pub fn batch<R>(f: impl FnOnce() -> R) -> R {
    STORE.with(|s| {
        s.borrow_mut().batch_depth += 1;
    });
    let _guard = BatchGuard;
    f()
}

struct EffectRunGuard {
    effect_id: EffectId,
    prev_scope: ScopeId,
    cb: Option<Box<dyn FnMut()>>,
}

impl Drop for EffectRunGuard {
    fn drop(&mut self) {
        let cb = self.cb.take();
        STORE.with(|s| {
            let mut store = s.borrow_mut();
            store.tracking_stack.pop();
            store.current_scope = self.prev_scope;
            if let Some(cb) = cb
                && let Some(eff) = store.effect_slot_mut(self.effect_id)
            {
                eff.callback = Some(cb);
            }
        });
    }
}

fn run_effect(effect_id: EffectId) {
    let setup = STORE.with(|s| {
        let mut store = s.borrow_mut();
        store.clear_effect_deps(effect_id);
        let (owner_scope, cb) = {
            let eff = store.effect_slot_mut(effect_id)?;
            eff.set_dirty(false);
            let owner = eff.owner_scope;
            let cb = eff.callback.take()?;
            (owner, cb)
        };
        let prev_scope = store.current_scope;
        if store.scope(owner_scope).is_some() {
            store.current_scope = owner_scope;
        }
        store.tracking_stack.push(Some(effect_id));
        Some((prev_scope, cb))
    });

    let Some((prev_scope, cb)) = setup else {
        return;
    };

    let mut guard = EffectRunGuard {
        effect_id,
        prev_scope,
        cb: Some(cb),
    };
    if let Some(cb_ref) = guard.cb.as_deref_mut() {
        cb_ref();
    }
}

struct FlushGuard;

impl Drop for FlushGuard {
    fn drop(&mut self) {
        STORE.with(|s| {
            s.borrow_mut().flushing = false;
        });
    }
}

pub(crate) fn flush_dirty_effects() {
    let can_start = STORE.with(|s| {
        let mut store = s.borrow_mut();
        if store.flushing || store.batch_depth > 0 {
            false
        } else {
            store.flushing = true;
            true
        }
    });
    if !can_start {
        return;
    }

    let _flush_guard = FlushGuard;

    loop {
        // O(1) pop of lowest-depth dirty effect (memos at depth 0/1 before side effects at depth 2)
        // so diamond dependencies settle glitch-free before user effects observe them.
        let next = STORE.with(|s| s.borrow_mut().pop_next_dirty());
        let Some(eff_id) = next else {
            break;
        };
        run_effect(eff_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn fine_grained_tracking_and_dynamic_pruning() {
        reset_runtime();
        let show_a = create_signal(true);
        let first = create_signal(10);
        let second = create_signal(20);
        let runs = Rc::new(Cell::new(0));
        let last = Rc::new(Cell::new(0));

        let runs_ref = Rc::clone(&runs);
        let last_ref = Rc::clone(&last);
        create_effect(move || {
            runs_ref.set(runs_ref.get() + 1);
            let value = if show_a.get() {
                first.get()
            } else {
                second.get()
            };
            last_ref.set(value);
        });

        assert_eq!(runs.get(), 1);
        assert_eq!(last.get(), 10);

        // second is not tracked yet -> changing second should NOT run effect.
        second.set(25);
        assert_eq!(runs.get(), 1);

        // Switch branch -> now second is tracked and first is unsubscribed!
        show_a.set(false);
        assert_eq!(runs.get(), 2);
        assert_eq!(last.get(), 25);

        first.set(99);
        assert_eq!(runs.get(), 2);

        second.set(42);
        assert_eq!(runs.get(), 3);
        assert_eq!(last.get(), 42);
    }

    #[test]
    fn batch_and_diamond_are_glitch_free() {
        reset_runtime();
        let count = create_signal(1);
        let doubled = create_memo(move || count.get() * 2);
        let tripled = create_memo(move || count.get() * 3);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let obs = Rc::clone(&observed);

        create_effect(move || {
            obs.borrow_mut().push((doubled.get(), tripled.get()));
        });

        assert_eq!(*observed.borrow(), vec![(2, 3)]);

        batch(|| {
            count.set(2);
            count.set(5);
        });

        assert_eq!(*observed.borrow(), vec![(2, 3), (10, 15)]);
    }

    #[test]
    fn scope_disposal_stops_effects() {
        reset_runtime();
        let count = create_signal(0);
        let hits = Rc::new(Cell::new(0));
        let h = Rc::clone(&hits);

        let (scope, ()) = create_scope(|_| {
            create_effect(move || {
                let _ = count.get();
                h.set(h.get() + 1);
            });
        });

        assert_eq!(hits.get(), 1);
        count.set(1);
        assert_eq!(hits.get(), 2);

        dispose_scope(scope);
        count.set(2);
        assert_eq!(hits.get(), 2);
    }

    #[test]
    fn cross_thread_sender_wakes_and_drains() {
        reset_runtime();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        set_wake_callback(Some(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        })));

        let msg = create_signal(String::from("init"));
        let tx = msg.sender();

        std::thread::spawn(move || {
            tx.set(String::from("from-worker"));
        })
        .join()
        .expect("worker thread");

        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(msg.get(), "init");

        let applied = drain_cross_thread_updates();
        assert_eq!(applied, 1);
        assert_eq!(msg.get(), "from-worker");
    }

    #[test]
    fn reactive_regressions_r2_r3_and_scope_cleanups() {
        reset_runtime();

        // R2: Late cross-thread `sender.update` after scope disposal is safely ignored.
        let (scope, tx) = create_scope(|_| create_signal(1_i32).sender());
        tx.update(|v| *v += 1);
        dispose_scope(scope);
        drain_cross_thread_updates();

        // R3: Nested write inside `with()` preserves the new value and keeps subscribers consistent.
        let s = create_signal(1_i32);
        let seen = Rc::new(Cell::new(0));
        let out = Rc::clone(&seen);
        create_effect(move || out.set(s.get()));
        s.with(|v| s.set(v + 1));
        assert_eq!((s.get(), seen.get()), (2, 2));

        // Scope `on_cleanup` executes automatically upon disposal.
        let cleaned = Rc::new(Cell::new(false));
        let cl = Rc::clone(&cleaned);
        let (c_scope, ()) = create_scope(|_| {
            on_cleanup(move || cl.set(true));
        });
        assert!(!cleaned.get());
        dispose_scope(c_scope);
        assert!(cleaned.get());
    }

    #[test]
    fn resource_tracks_dependencies_cancels_stale_requests_and_cleans_up_on_scope_dispose() {
        use std::time::{Duration, Instant};
        reset_runtime();
        iney_runtime::reset_local_executor();

        let query = create_signal(1_u32);
        let (scope, res) = create_scope(|_| {
            create_resource(move || {
                let q = query.get();
                async move {
                    // Older query takes longer than newer query -> stale result MUST be ignored!
                    let delay_ms = if q == 1 { 40 } else { 5 };
                    iney_runtime::sleep(Duration::from_millis(delay_ms)).await;
                    Ok::<u32, &'static str>(q * 10)
                }
            })
        });

        assert_eq!(res.get(), ResourceState::Loading);
        iney_runtime::tick_local();

        // Trigger query=2 while query=1 is still sleeping -> query=1 gets cancelled immediately!
        query.set(2);
        let deadline = Instant::now() + Duration::from_millis(200);
        while res.is_loading() && Instant::now() < deadline {
            iney_runtime::tick_local();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(res.get(), ResourceState::Ready(20));

        // Wait past query=1's original 40ms deadline to prove stale result never overwrites 20!
        std::thread::sleep(Duration::from_millis(45));
        iney_runtime::tick_local();
        assert_eq!(res.get(), ResourceState::Ready(20));

        // Trigger a refetch and dispose scope before it resolves -> auto-cancelled cleanly!
        res.refetch();
        iney_runtime::tick_local();
        assert!(res.is_loading());
        dispose_scope(scope);
        assert_eq!(iney_runtime::active_local_task_count(), 0);
    }

    #[test]
    fn async_action_guards_double_submit_and_reports_pending_and_success() {
        use std::time::{Duration, Instant};
        reset_runtime();
        iney_runtime::reset_local_executor();

        let calls = Rc::new(Cell::new(0_u32));
        let calls_ref = Rc::clone(&calls);
        let action = create_async_action(move |msg: String| {
            calls_ref.set(calls_ref.get() + 1);
            async move {
                iney_runtime::sleep(Duration::from_millis(8)).await;
                Ok::<usize, String>(msg.len())
            }
        });

        assert_eq!(action.get(), ActionState::Idle);
        assert!(action.dispatch_if_idle(String::from("hello")));
        assert!(action.is_pending());
        // Double click while pending is ignored!
        assert!(!action.dispatch_if_idle(String::from("duplicate")));
        assert_eq!(calls.get(), 1);

        let deadline = Instant::now() + Duration::from_millis(200);
        while action.is_pending() && Instant::now() < deadline {
            iney_runtime::tick_local();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(action.get(), ActionState::Success(5));
        assert!(!action.is_pending());
    }

    #[test]
    fn resource_and_action_cancel_keep_state_and_flags_consistent() {
        reset_runtime();
        iney_runtime::reset_local_executor();

        // Resource: cancelling while Loading transitions atomically to Cancelled + is_loading == false.
        let res = create_resource_ok(std::future::pending::<u32>);
        let observed_res = Rc::new(RefCell::new(Vec::new()));
        {
            let obs = Rc::clone(&observed_res);
            let r = res.clone();
            create_effect(move || {
                obs.borrow_mut().push((r.get(), r.is_loading()));
            });
        }
        iney_runtime::tick_local();
        assert_eq!(res.get(), ResourceState::Loading);
        assert!(res.is_loading());

        res.cancel();
        assert_eq!(res.get(), ResourceState::Cancelled);
        assert!(res.get().is_cancelled());
        assert!(!res.is_loading());
        assert_eq!(res.get().is_loading(), res.is_loading());
        assert_eq!(iney_runtime::active_local_task_count(), 0);
        // Effect must never have observed a torn state where state.is_loading() != is_loading().
        for (st, flag) in observed_res.borrow().iter() {
            assert_eq!(st.is_loading(), *flag);
        }

        // AsyncAction: cancelling while Pending transitions atomically to Idle + is_pending == false.
        let action = create_async_action(|()| std::future::pending::<Result<u32, ()>>());
        let observed_act = Rc::new(RefCell::new(Vec::new()));
        {
            let obs = Rc::clone(&observed_act);
            let a = action.clone();
            create_effect(move || {
                obs.borrow_mut().push((a.get(), a.is_pending()));
            });
        }
        action.dispatch(());
        iney_runtime::tick_local();
        assert_eq!(action.get(), ActionState::Pending);
        assert!(action.is_pending());

        action.cancel();
        assert_eq!(action.get(), ActionState::Idle);
        assert!(!action.is_pending());
        assert_eq!(action.get().is_pending(), action.is_pending());
        assert_eq!(iney_runtime::active_local_task_count(), 0);
        for (st, flag) in observed_act.borrow().iter() {
            assert_eq!(st.is_pending(), *flag);
        }

        // Cancelling an already-settled Success action keeps its result intact (use reset() to clear).
        let fast = create_async_action(|x: u32| async move { Ok::<u32, ()>(x + 1) });
        fast.dispatch(41);
        iney_runtime::tick_local();
        assert_eq!(fast.get(), ActionState::Success(42));
        fast.cancel();
        assert_eq!(fast.get(), ActionState::Success(42));
        assert!(!fast.is_pending());
        fast.reset();
        assert_eq!(fast.get(), ActionState::Idle);
        assert!(!fast.is_pending());
    }

    #[test]
    fn nested_signal_update_defers_effects_glitch_free_and_survives_unwind() {
        reset_runtime();
        let a = create_signal(1_i32);
        let b = create_signal(1_i32);
        let observed = Rc::new(RefCell::new(Vec::new()));
        {
            let obs = Rc::clone(&observed);
            create_effect(move || {
                obs.borrow_mut().push((a.get(), b.get()));
            });
        }
        assert_eq!(*observed.borrow(), vec![(1, 1)]);

        // Mutating `b` inside `a.update` must neither panic on re-entrant read of `a`
        // nor expose a half-updated `(1, 2)` glitch; effect runs once seeing `(2, 2)`.
        a.update(|x| {
            *x += 1;
            b.set(2);
        });
        assert_eq!((a.get(), b.get()), (2, 2));
        assert_eq!(*observed.borrow(), vec![(1, 1), (2, 2)]);

        // Verify unwind recovery of slot & batch_depth when compiled with panic = "unwind".
        #[cfg(panic = "unwind")]
        {
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                a.update(|x| {
                    *x = 99;
                    panic!("simulated unwind");
                });
            }));
            assert!(panicked.is_err());
            assert_eq!(a.get(), 99, "slot value must be restored even after panic");

            // Subsequent updates flush normally (batch_depth was restored to 0).
            b.set(3);
            assert_eq!(observed.borrow().last().copied(), Some((99, 3)));
        }
    }

    #[test]
    fn scoped_context_di_supports_shadowing_effects_and_disposal_cleanup() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct ThemeName(&'static str);

        #[derive(Clone)]
        struct DropTracker(Arc<AtomicUsize>);
        impl Drop for DropTracker {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        reset_runtime();
        assert_eq!(try_use_context::<ThemeName>(), None);

        // Root scope context.
        provide_context(ThemeName("dark"));
        assert_eq!(use_context::<ThemeName>(), ThemeName("dark"));

        let drops = Arc::new(AtomicUsize::new(0));
        let trigger = create_signal(0_i32);
        let seen_in_effect = Rc::new(RefCell::new(Vec::new()));
        let seen_cap = Rc::clone(&seen_in_effect);

        // Nested scope shadows ThemeName and owns a DropTracker context + an effect reading context!
        let (child_scope, ()) = create_scope(|_| {
            assert_eq!(use_context::<ThemeName>(), ThemeName("dark"));
            provide_context(ThemeName("light-preview"));
            provide_context(DropTracker(Arc::clone(&drops)));
            assert_eq!(use_context::<ThemeName>(), ThemeName("light-preview"));

            create_effect(move || {
                let tick = trigger.get();
                let theme = use_context::<ThemeName>();
                seen_cap.borrow_mut().push((tick, theme));
            });

            // Grandchild inherits shadowed context from child scope.
            let (_, grand_seen) = create_scope(|_| use_context::<ThemeName>());
            assert_eq!(grand_seen, ThemeName("light-preview"));
        });

        // Back in root scope: outer context is completely untouched!
        assert_eq!(use_context::<ThemeName>(), ThemeName("dark"));
        assert_eq!(
            *seen_in_effect.borrow(),
            vec![(0, ThemeName("light-preview"))]
        );

        // Triggering the effect FROM THE ROOT SCOPE must still see the effect's owner scope context!
        trigger.set(1);
        assert_eq!(
            *seen_in_effect.borrow(),
            vec![
                (0, ThemeName("light-preview")),
                (1, ThemeName("light-preview")),
            ]
        );

        // Disposing child_scope drops its owned context value and disposes its effect.
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        dispose_scope(child_scope);
        assert_eq!(drops.load(Ordering::SeqCst), 1);

        // Effect no longer runs after disposal.
        trigger.set(2);
        assert_eq!(seen_in_effect.borrow().len(), 2);
    }

    #[test]
    fn toggle_peek_and_watch_skip_initial_and_untrack_handler() {
        reset_runtime();
        let flag = create_signal(false);
        assert!(flag.toggle());
        assert!(flag.peek());
        assert!(!flag.toggle());
        assert!(!flag.peek());

        let watched = create_signal(1_i32);
        let aux = create_signal(10_i32);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_cb = Rc::clone(&seen);
        watch(
            move || watched.get(),
            move |v| {
                // Reading `aux.get()` inside `watch` handler must NOT subscribe to `aux`!
                seen_cb.borrow_mut().push((v, aux.get()));
            },
        );

        // Initial run is skipped.
        assert!(seen.borrow().is_empty());
        // Changing `aux` must not trigger `watch`.
        aux.set(20);
        assert!(seen.borrow().is_empty());
        // Changing `watched` runs handler with current `aux`.
        watched.set(2);
        assert_eq!(*seen.borrow(), vec![(2, 20)]);
        // Still does not subscribe to `aux`.
        aux.set(30);
        assert_eq!(*seen.borrow(), vec![(2, 20)]);
        watched.set(3);
        assert_eq!(*seen.borrow(), vec![(2, 20), (3, 30)]);
    }

    #[test]
    fn caught_panic_inside_effect_resets_flushing_via_raii() {
        reset_runtime();
        let sig = create_signal(0_i32);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let obs_cb = Rc::clone(&observed);

        create_effect(move || {
            let v = sig.get();
            assert!(v != 1, "simulated panic inside reactive effect");
            obs_cb.borrow_mut().push(v);
        });

        assert_eq!(*observed.borrow(), vec![0]);

        // Trigger a panic inside the effect and catch it.
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sig.set(1);
        }))
        .is_err();
        assert!(panicked);

        // Subsequent signal writes MUST still flush dependent effects!
        sig.set(2);
        assert_eq!(*observed.borrow(), vec![0, 2]);
        sig.set(3);
        assert_eq!(*observed.borrow(), vec![0, 2, 3]);
    }
}
