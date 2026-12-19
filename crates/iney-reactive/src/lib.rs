//! Fine-grained arena-backed reactivity (`Signal`, `Memo`, `Effect`, `Scope`, `batch`) for `iney`.
//!
//! Zero dependencies. Handles are small `Copy` generational indices (no `Rc<RefCell>` cycles),
//! subscriptions automatically track and prune dynamic branches, and updates are glitch-free
//! within `batch` blocks.

use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

/// Generational slot handle used internally by signals, effects, and scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SlotId {
    index: u32,
    generation: u32,
}

/// Lifetime scope that owns signals, effects, and nested child scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopeId(SlotId);

/// Identifier of an effect / memo computation node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EffectId(SlotId);

/// Copyable handle to a reactive value stored in the thread-local reactive arena.
pub struct Signal<T: 'static> {
    id: SlotId,
    _marker: PhantomData<fn() -> T>,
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

/// Read-only view of a `Signal<T>` or `Memo<T>`.
pub struct ReadSignal<T: 'static> {
    id: SlotId,
    _marker: PhantomData<fn() -> T>,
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

struct SignalSlot {
    generation: u32,
    alive: bool,
    value: Option<Box<dyn Any>>,
    subscribers: Vec<EffectId>,
}

struct EffectSlot {
    generation: u32,
    alive: bool,
    depth: u32,
    dirty: bool,
    callback: Option<Box<dyn FnMut()>>,
    dependencies: Vec<SlotId>,
}

struct ScopeSlot {
    generation: u32,
    alive: bool,
    parent: Option<ScopeId>,
    children: Vec<ScopeId>,
    signals: Vec<SlotId>,
    effects: Vec<EffectId>,
}

type WakeCallback = Arc<dyn Fn() + Send + Sync>;

struct PendingCrossThreadTask {
    apply: Box<dyn FnOnce() + Send>,
}

struct CrossThreadHub {
    queue: Mutex<VecDeque<PendingCrossThreadTask>>,
    wake: Mutex<Option<WakeCallback>>,
}

impl CrossThreadHub {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            wake: Mutex::new(None),
        }
    }

    fn push(&self, task: impl FnOnce() + Send + 'static) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(PendingCrossThreadTask {
                apply: Box::new(task),
            });
        }
        if let Ok(guard) = self.wake.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    fn set_wake(&self, cb: Option<WakeCallback>) {
        if let Ok(mut guard) = self.wake.lock() {
            *guard = cb;
        }
    }

    fn drain(&self) -> Vec<PendingCrossThreadTask> {
        if let Ok(mut q) = self.queue.lock() {
            q.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

/// Thread-safe handle allowing background threads (network/audio/video/tokio)
/// to update a UI-thread `Signal<T>` and wake the UI event loop immediately.
pub struct SignalSender<T: Send + 'static> {
    signal: Signal<T>,
    hub: Arc<CrossThreadHub>,
}

impl<T: Send + 'static> Clone for SignalSender<T> {
    fn clone(&self) -> Self {
        Self {
            signal: self.signal,
            hub: Arc::clone(&self.hub),
        }
    }
}

impl<T: Send + 'static> fmt::Debug for SignalSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalSender")
            .field("signal", &self.signal)
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> SignalSender<T> {
    /// Queues a replacement value for the signal and wakes the UI thread.
    pub fn set(&self, value: T) {
        let sig = self.signal;
        self.hub.push(move || {
            sig.set(value);
        });
    }

    /// Queues an in-place mutation for the signal and wakes the UI thread.
    pub fn update(&self, f: impl FnOnce(&mut T) + Send + 'static) {
        let sig = self.signal;
        self.hub.push(move || {
            sig.update(f);
        });
    }
}

struct ReactiveStore {
    signals: Vec<SignalSlot>,
    free_signals: Vec<u32>,
    effects: Vec<EffectSlot>,
    free_effects: Vec<u32>,
    scopes: Vec<ScopeSlot>,
    free_scopes: Vec<u32>,
    root_scope: ScopeId,
    current_scope: ScopeId,
    tracking_stack: Vec<Option<EffectId>>,
    batch_depth: u32,
    dirty_effects: Vec<EffectId>,
    flushing: bool,
    hub: Arc<CrossThreadHub>,
    ui_dirty_hook: Option<Box<dyn FnMut()>>,
}

impl ReactiveStore {
    fn new() -> Self {
        let root_id = ScopeId(SlotId {
            index: 0,
            generation: 0,
        });
        let root_slot = ScopeSlot {
            generation: 0,
            alive: true,
            parent: None,
            children: Vec::new(),
            signals: Vec::new(),
            effects: Vec::new(),
        };
        Self {
            signals: Vec::new(),
            free_signals: Vec::new(),
            effects: Vec::new(),
            free_effects: Vec::new(),
            scopes: vec![root_slot],
            free_scopes: Vec::new(),
            root_scope: root_id,
            current_scope: root_id,
            tracking_stack: Vec::new(),
            batch_depth: 0,
            dirty_effects: Vec::new(),
            flushing: false,
            hub: Arc::new(CrossThreadHub::new()),
            ui_dirty_hook: None,
        }
    }

    fn alloc_signal<T: 'static>(&mut self, value: T) -> SlotId {
        let id = if let Some(index) = self.free_signals.pop() {
            let slot = &mut self.signals[index as usize];
            slot.alive = true;
            slot.value = Some(Box::new(value));
            slot.subscribers.clear();
            SlotId {
                index,
                generation: slot.generation,
            }
        } else {
            let index = self.signals.len() as u32;
            self.signals.push(SignalSlot {
                generation: 0,
                alive: true,
                value: Some(Box::new(value)),
                subscribers: Vec::new(),
            });
            SlotId {
                index,
                generation: 0,
            }
        };
        if let Some(scope) = self.scope_mut(self.current_scope) {
            scope.signals.push(id);
        }
        id
    }

    fn alloc_effect(&mut self, callback: Box<dyn FnMut()>, depth: u32) -> EffectId {
        let id = if let Some(index) = self.free_effects.pop() {
            let slot = &mut self.effects[index as usize];
            slot.alive = true;
            slot.depth = depth;
            slot.dirty = false;
            slot.callback = Some(callback);
            slot.dependencies.clear();
            EffectId(SlotId {
                index,
                generation: slot.generation,
            })
        } else {
            let index = self.effects.len() as u32;
            self.effects.push(EffectSlot {
                generation: 0,
                alive: true,
                depth,
                dirty: false,
                callback: Some(callback),
                dependencies: Vec::new(),
            });
            EffectId(SlotId {
                index,
                generation: 0,
            })
        };
        if let Some(scope) = self.scope_mut(self.current_scope) {
            scope.effects.push(id);
        }
        id
    }

    fn alloc_scope(&mut self, parent: ScopeId) -> ScopeId {
        let id = if let Some(index) = self.free_scopes.pop() {
            let slot = &mut self.scopes[index as usize];
            slot.alive = true;
            slot.parent = Some(parent);
            slot.children.clear();
            slot.signals.clear();
            slot.effects.clear();
            ScopeId(SlotId {
                index,
                generation: slot.generation,
            })
        } else {
            let index = self.scopes.len() as u32;
            self.scopes.push(ScopeSlot {
                generation: 0,
                alive: true,
                parent: Some(parent),
                children: Vec::new(),
                signals: Vec::new(),
                effects: Vec::new(),
            });
            ScopeId(SlotId {
                index,
                generation: 0,
            })
        };
        if let Some(p) = self.scope_mut(parent) {
            p.children.push(id);
        }
        id
    }

    fn scope_mut(&mut self, id: ScopeId) -> Option<&mut ScopeSlot> {
        let slot = self.scopes.get_mut(id.0.index as usize)?;
        if slot.alive && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    fn signal_slot(&self, id: SlotId) -> Option<&SignalSlot> {
        let slot = self.signals.get(id.index as usize)?;
        if slot.alive && slot.generation == id.generation {
            Some(slot)
        } else {
            None
        }
    }

    fn signal_slot_mut(&mut self, id: SlotId) -> Option<&mut SignalSlot> {
        let slot = self.signals.get_mut(id.index as usize)?;
        if slot.alive && slot.generation == id.generation {
            Some(slot)
        } else {
            None
        }
    }

    fn effect_slot_mut(&mut self, id: EffectId) -> Option<&mut EffectSlot> {
        let slot = self.effects.get_mut(id.0.index as usize)?;
        if slot.alive && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    fn record_read(&mut self, signal_id: SlotId) {
        let Some(Some(effect_id)) = self.tracking_stack.last().copied() else {
            return;
        };
        if let Some(sig) = self.signal_slot_mut(signal_id)
            && !sig.subscribers.contains(&effect_id)
        {
            sig.subscribers.push(effect_id);
        }
        if let Some(eff) = self.effect_slot_mut(effect_id)
            && !eff.dependencies.contains(&signal_id)
        {
            eff.dependencies.push(signal_id);
        }
    }

    fn clear_effect_deps(&mut self, effect_id: EffectId) {
        let deps = {
            let Some(eff) = self.effect_slot_mut(effect_id) else {
                return;
            };
            std::mem::take(&mut eff.dependencies)
        };
        for sig_id in deps {
            if let Some(sig) = self.signal_slot_mut(sig_id) {
                sig.subscribers.retain(|sub| *sub != effect_id);
            }
        }
    }

    fn notify_signal(&mut self, signal_id: SlotId) {
        let subs = match self.signal_slot(signal_id) {
            Some(sig) => sig.subscribers.clone(),
            None => return,
        };
        for sub in subs {
            if let Some(eff) = self.effect_slot_mut(sub)
                && !eff.dirty
            {
                eff.dirty = true;
                self.dirty_effects.push(sub);
            }
        }
        if let Some(mut hook) = self.ui_dirty_hook.take() {
            hook();
            self.ui_dirty_hook = Some(hook);
        }
    }

    fn dispose_effect(&mut self, effect_id: EffectId) {
        self.clear_effect_deps(effect_id);
        if let Some(eff) = self.effect_slot_mut(effect_id) {
            eff.alive = false;
            eff.dirty = false;
            eff.callback = None;
            eff.generation = eff.generation.wrapping_add(1);
            self.free_effects.push(effect_id.0.index);
        }
    }

    fn dispose_signal(&mut self, signal_id: SlotId) {
        if let Some(sig) = self.signal_slot_mut(signal_id) {
            sig.alive = false;
            sig.value = None;
            sig.subscribers.clear();
            sig.generation = sig.generation.wrapping_add(1);
            self.free_signals.push(signal_id.index);
        }
    }

    fn dispose_scope(&mut self, scope_id: ScopeId) {
        if scope_id == self.root_scope {
            return;
        }
        let (children, effects, signals, parent) = {
            let Some(scope) = self.scope_mut(scope_id) else {
                return;
            };
            scope.alive = false;
            scope.generation = scope.generation.wrapping_add(1);
            (
                std::mem::take(&mut scope.children),
                std::mem::take(&mut scope.effects),
                std::mem::take(&mut scope.signals),
                scope.parent.take(),
            )
        };
        self.free_scopes.push(scope_id.0.index);

        for child in children {
            self.dispose_scope(child);
        }
        for eff in effects {
            self.dispose_effect(eff);
        }
        for sig in signals {
            self.dispose_signal(sig);
        }
        if let Some(parent_id) = parent
            && let Some(p) = self.scope_mut(parent_id)
        {
            p.children.retain(|c| *c != scope_id);
        }
    }
}

thread_local! {
    static STORE: RefCell<ReactiveStore> = RefCell::new(ReactiveStore::new());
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

/// Disposes `scope_id` and all signals, effects, and child scopes owned by it.
pub fn dispose_scope(scope_id: ScopeId) {
    STORE.with(|s| {
        s.borrow_mut().dispose_scope(scope_id);
    });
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

fn create_effect_with_depth(depth: u32, f: impl FnMut() + 'static) -> EffectId {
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
        eff.dirty = false;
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

fn flush_dirty_effects() {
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
        // Pick the lowest-depth dirty effect first (memos at depth 0/1 before side effects at depth 2)
        // so diamond dependencies settle glitch-free before user effects observe them.
        let next = STORE.with(|s| {
            let mut store = s.borrow_mut();
            if store.dirty_effects.is_empty() {
                return None;
            }
            let mut best_pos = None;
            let mut best_depth = u32::MAX;
            for (pos, &eff_id) in store.dirty_effects.iter().enumerate() {
                if let Some(eff) = store.effects.get(eff_id.0.index as usize)
                    && eff.alive
                    && eff.generation == eff_id.0.generation
                    && eff.dirty
                    && eff.depth < best_depth
                {
                    best_depth = eff.depth;
                    best_pos = Some(pos);
                }
            }
            if let Some(pos) = best_pos {
                Some(store.dirty_effects.swap_remove(pos))
            } else {
                store.dirty_effects.clear();
                None
            }
        });

        let Some(eff_id) = next else {
            break;
        };
        run_effect(eff_id);
    }

    STORE.with(|s| {
        s.borrow_mut().flushing = false;
    });
}

impl<T: 'static> Signal<T> {
    #[inline]
    pub fn read_only(self) -> ReadSignal<T> {
        ReadSignal {
            id: self.id,
            _marker: PhantomData,
        }
    }

    /// Creates a `Send + Sync`-friendly sender so background threads can update this signal.
    pub fn sender(self) -> SignalSender<T>
    where
        T: Send,
    {
        let hub = STORE.with(|s| Arc::clone(&s.borrow().hub));
        SignalSender { signal: self, hub }
    }

    /// Reads and clones the value while subscribing the active effect (if any).
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.with(Clone::clone)
    }

    /// Reads and clones without subscribing.
    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.with_untracked(Clone::clone)
    }

    /// Borrows the value via `f`, tracking the read in the active effect.
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        STORE.with(|s| s.borrow_mut().record_read(self.id));
        self.with_untracked(f)
    }

    /// Borrows the value without subscribing.
    pub fn with_untracked<R>(self, f: impl FnOnce(&T) -> R) -> R {
        // Temporarily take the boxed value so re-entrant reads inside `f` never hit RefCell borrow conflicts.
        let boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store
                .signal_slot_mut(self.id)
                .expect("attempted to read a disposed Signal");
            slot.value.take().expect("re-entrant read of same Signal")
        });
        let val_ref = boxed
            .downcast_ref::<T>()
            .expect("Signal type mismatch in arena");
        let out = f(val_ref);
        STORE.with(|s| {
            let mut store = s.borrow_mut();
            if let Some(slot) = store.signal_slot_mut(self.id) {
                slot.value = Some(boxed);
            }
        });
        out
    }

    /// Replaces the signal's value and schedules dependent memos/effects.
    pub fn set(self, value: T) {
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let Some(slot) = store.signal_slot_mut(self.id) else {
                return false;
            };
            slot.value = Some(Box::new(value));
            store.notify_signal(self.id);
            store.batch_depth == 0
        });
        if should_flush {
            flush_dirty_effects();
        }
    }

    /// Replaces the value only if `new_value != current_value`. Returns `true` if updated.
    pub fn set_if_changed(self, value: T) -> bool
    where
        T: PartialEq,
    {
        let changed = self.with_untracked(|cur| cur != &value);
        if changed {
            self.set(value);
        }
        changed
    }

    /// Mutates the stored value in place and notifies subscribers.
    pub fn update<R>(self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut boxed = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let slot = store
                .signal_slot_mut(self.id)
                .expect("attempted to update a disposed Signal");
            slot.value.take().expect("re-entrant update of same Signal")
        });
        let val_mut = boxed
            .downcast_mut::<T>()
            .expect("Signal type mismatch in arena");
        let out = f(val_mut);
        let should_flush = STORE.with(|s| {
            let mut store = s.borrow_mut();
            let Some(slot) = store.signal_slot_mut(self.id) else {
                return false;
            };
            slot.value = Some(boxed);
            store.notify_signal(self.id);
            store.batch_depth == 0
        });
        if should_flush {
            flush_dirty_effects();
        }
        out
    }
}

impl<T: 'static> ReadSignal<T> {
    pub fn get(self) -> T
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .get()
    }

    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .get_untracked()
    }

    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        Signal {
            id: self.id,
            _marker: PhantomData,
        }
        .with(f)
    }
}

impl<T: 'static> Memo<T> {
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.signal.get()
    }

    pub fn get_untracked(self) -> T
    where
        T: Clone,
    {
        self.signal.get_untracked()
    }

    pub fn read_signal(self) -> ReadSignal<T> {
        self.signal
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
}
