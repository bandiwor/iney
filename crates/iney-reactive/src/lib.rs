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

/// Creates a child lifetime scope and executes `f` inside it.
pub fn create_scope<R>(f: impl FnOnce(ScopeId) -> R) -> (ScopeId, R) {
    let (scope_id, prev_scope) = STORE.with(|s| {
        let mut store = s.borrow_mut();
        let parent = store.current_scope;
        let id = store.alloc_scope(parent);
        store.current_scope = id;
        (id, parent)
    });
    let result = f(scope_id);
    STORE.with(|s| {
        s.borrow_mut().current_scope = prev_scope;
    });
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
    let result = f();
    STORE.with(|s| {
        s.borrow_mut().current_scope = prev;
    });
    result
}

/// Registers a cleanup callback executed automatically when the current reactive scope is disposed.
pub fn on_cleanup(f: impl FnOnce() + 'static) {
    STORE.with(|s| {
        let mut store = s.borrow_mut();
        let scope = store.current_scope;
        store.add_cleanup(scope, Box::new(f));
    });
}

/// Disposes `scope_id` and all signals, effects, cleanups, and child scopes owned by it.
pub fn dispose_scope(scope_id: ScopeId) {
    let cleanups = STORE.with(|s| s.borrow_mut().dispose_scope(scope_id));
    for cleanup in cleanups {
        cleanup();
    }
}

/// Creates a reactive `Signal<T>` in the current scope.
pub fn create_signal<T: 'static>(initial: T) -> Signal<T> {
    let id = STORE.with(|s| s.borrow_mut().alloc_signal(initial));
    Signal {
        id,
        _marker: PhantomData,
    }
}

/// Creates a derived `Memo<T>` that recomputes only when its tracked dependencies change
/// and notifies downstream subscribers only when `new_value != old_value`.
pub fn create_memo<T: PartialEq + Clone + 'static>(
    mut compute: impl FnMut() -> T + 'static,
) -> Memo<T> {
    // Seed with first evaluation inside an effect-depth 0 computation.
    let signal = create_signal(Option::<T>::None);
    let effect = create_effect_with_depth(0, move || {
        let next = compute();
        let changed = signal.with_untracked(|cur| cur.as_ref() != Some(&next));
        if changed {
            signal.set(Some(next));
        }
    });
    // Store non-Option mirror so callers read `T` cleanly without Option unwrapping overhead.
    let initial = signal.get_untracked().expect("memo initialized");
    let public_sig = create_signal(initial);
    let sync_effect = create_effect_with_depth(1, move || {
        if let Some(val) = signal.get() {
            let changed = public_sig.with_untracked(|cur| cur != &val);
            if changed {
                public_sig.set(val);
            }
        }
    });
    let _ = effect;
    Memo {
        signal: public_sig.read_only(),
        effect: sync_effect,
    }
}

/// Creates a reactive `Effect` that runs immediately and re-runs whenever any tracked signal read
/// during its last execution changes.
pub fn create_effect(f: impl FnMut() + 'static) -> EffectId {
    create_effect_with_depth(2, f)
}

fn create_effect_with_depth(depth: u16, f: impl FnMut() + 'static) -> EffectId {
    let id = STORE.with(|s| s.borrow_mut().alloc_effect(Box::new(f), depth));
    run_effect(id);
    id
}

/// Executes `f` without tracking any signal reads in the enclosing effect.
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    STORE.with(|s| s.borrow_mut().tracking_stack.push(None));
    let out = f();
    STORE.with(|s| {
        s.borrow_mut().tracking_stack.pop();
    });
    out
}

/// Groups multiple signal writes so downstream memos and effects execute once after `f` completes.
pub fn batch<R>(f: impl FnOnce() -> R) -> R {
    STORE.with(|s| {
        s.borrow_mut().batch_depth += 1;
    });
    let out = f();
    let should_flush = STORE.with(|s| {
        let mut store = s.borrow_mut();
        store.batch_depth -= 1;
        store.batch_depth == 0
    });
    if should_flush {
        flush_dirty_effects();
    }
    out
}

fn run_effect(effect_id: EffectId) {
    let cb = STORE.with(|s| {
        let mut store = s.borrow_mut();
        store.clear_effect_deps(effect_id);
        let eff = store.effect_slot_mut(effect_id)?;
        eff.set_dirty(false);
        let cb = eff.callback.take()?;
        store.tracking_stack.push(Some(effect_id));
        Some(cb)
    });

    let Some(mut cb) = cb else {
        return;
    };

    cb();

    STORE.with(|s| {
        let mut store = s.borrow_mut();
        store.tracking_stack.pop();
        if let Some(eff) = store.effect_slot_mut(effect_id) {
            eff.callback = Some(cb);
        }
    });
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

    loop {
        // O(1) pop of lowest-depth dirty effect (memos at depth 0/1 before side effects at depth 2)
        // so diamond dependencies settle glitch-free before user effects observe them.
        let next = STORE.with(|s| s.borrow_mut().pop_next_dirty());
        let Some(eff_id) = next else {
            break;
        };
        run_effect(eff_id);
    }

    STORE.with(|s| {
        s.borrow_mut().flushing = false;
    });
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
}
