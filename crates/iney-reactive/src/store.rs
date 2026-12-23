//! Thread-local generational arena storing signals, effects, and reactive scopes.

use std::any::{Any, TypeId};
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::sender::CrossThreadHub;
use crate::{EffectId, ScopeId, SlotId, next_generation};

const EFFECT_ALIVE: u8 = 1 << 0;
const EFFECT_DIRTY: u8 = 1 << 1;

pub(crate) struct SignalSlot {
    pub(crate) generation: NonZeroU32,
    pub(crate) alive: bool,
    pub(crate) value: Option<Box<dyn Any>>,
    pub(crate) subscribers: Vec<EffectId>,
}

pub(crate) struct EffectSlot {
    pub(crate) generation: NonZeroU32,
    pub(crate) depth: u16,
    flags: u8,
    pub(crate) owner_scope: ScopeId,
    pub(crate) callback: Option<Box<dyn FnMut()>>,
    pub(crate) dependencies: Vec<SlotId>,
}

impl EffectSlot {
    #[inline]
    pub(crate) const fn is_alive(&self) -> bool {
        (self.flags & EFFECT_ALIVE) != 0
    }

    #[inline]
    pub(crate) const fn is_dirty(&self) -> bool {
        (self.flags & EFFECT_DIRTY) != 0
    }

    #[inline]
    pub(crate) fn set_alive(&mut self, v: bool) {
        if v {
            self.flags |= EFFECT_ALIVE;
        } else {
            self.flags &= !EFFECT_ALIVE;
        }
    }

    #[inline]
    pub(crate) fn set_dirty(&mut self, v: bool) {
        if v {
            self.flags |= EFFECT_DIRTY;
        } else {
            self.flags &= !EFFECT_DIRTY;
        }
    }
}

pub(crate) struct ScopeSlot {
    pub(crate) generation: NonZeroU32,
    pub(crate) parent_child_idx: u16,
    pub(crate) alive: bool,
    pub(crate) has_context: bool,
    pub(crate) parent: Option<ScopeId>,
    pub(crate) children: Vec<ScopeId>,
    pub(crate) signals: Vec<SlotId>,
    pub(crate) effects: Vec<EffectId>,
}

const _: () = {
    assert!(size_of::<SignalSlot>() == 48);
    assert!(size_of::<EffectSlot>() == 56);
    assert!(size_of::<ScopeSlot>() == 88);
};

pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;
pub(crate) type CleanupFn = Box<dyn FnOnce()>;
pub(crate) type ContextEntry = (TypeId, Box<dyn Any>);

pub(crate) struct ReactiveStore {
    pub(crate) signals: Vec<SignalSlot>,
    pub(crate) free_signals: Vec<u32>,
    /// O(1) subscriber lookup index populated lazily for signals with > 16 subscribers.
    pub(crate) sub_indices: HashMap<u32, HashMap<EffectId, usize>>,
    pub(crate) effects: Vec<EffectSlot>,
    pub(crate) free_effects: Vec<u32>,
    pub(crate) scopes: Vec<ScopeSlot>,
    pub(crate) free_scopes: Vec<u32>,
    pub(crate) scope_cleanups: HashMap<u32, Vec<CleanupFn>>,
    /// Lazy per-scope typed context storage (0 heap bytes for scopes without provided context).
    pub(crate) scope_contexts: HashMap<u32, Vec<ContextEntry>>,
    pub(crate) root_scope: ScopeId,
    pub(crate) current_scope: ScopeId,
    pub(crate) tracking_stack: Vec<Option<EffectId>>,
    pub(crate) batch_depth: u32,
    /// O(1) priority buckets by effect depth (0 = memo compute, 1 = memo sync, 2 = user effect).
    pub(crate) dirty_by_depth: [VecDeque<EffectId>; 3],
    /// Reusable scratch buffer for `clear_effect_deps` so effects keep their allocated Vec capacity.
    pub(crate) scratch_deps: Vec<SlotId>,
    pub(crate) flushing: bool,
    pub(crate) hub: Arc<CrossThreadHub>,
    pub(crate) ui_dirty_hook: Option<Box<dyn FnMut()>>,
}

impl ReactiveStore {
    pub(crate) fn new() -> Self {
        let root_id = ScopeId::new(SlotId {
            index: 0,
            generation: NonZeroU32::MIN,
        });
        let root_slot = ScopeSlot {
            generation: NonZeroU32::MIN,
            parent_child_idx: u16::MAX,
            alive: true,
            has_context: false,
            parent: None,
            children: Vec::new(),
            signals: Vec::new(),
            effects: Vec::new(),
        };
        Self {
            signals: Vec::new(),
            free_signals: Vec::new(),
            sub_indices: HashMap::new(),
            effects: Vec::new(),
            free_effects: Vec::new(),
            scopes: vec![root_slot],
            free_scopes: Vec::new(),
            scope_cleanups: HashMap::new(),
            scope_contexts: HashMap::new(),
            root_scope: root_id,
            current_scope: root_id,
            tracking_stack: Vec::new(),
            batch_depth: 0,
            dirty_by_depth: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            scratch_deps: Vec::new(),
            flushing: false,
            hub: Arc::new(CrossThreadHub::new()),
            ui_dirty_hook: None,
        }
    }

    #[inline]
    pub(crate) fn has_dirty_effects(&self) -> bool {
        !self.dirty_by_depth[0].is_empty()
            || !self.dirty_by_depth[1].is_empty()
            || !self.dirty_by_depth[2].is_empty()
    }

    pub(crate) fn alloc_signal<T: 'static>(&mut self, value: T) -> SlotId {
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
                generation: NonZeroU32::MIN,
                alive: true,
                value: Some(Box::new(value)),
                subscribers: Vec::new(),
            });
            SlotId {
                index,
                generation: NonZeroU32::MIN,
            }
        };
        if let Some(scope) = self.scope_mut(self.current_scope) {
            scope.signals.push(id);
        }
        id
    }

    pub(crate) fn alloc_effect(&mut self, callback: Box<dyn FnMut()>, depth: u16) -> EffectId {
        self.alloc_effect_opt(Some(callback), depth)
    }

    pub(crate) fn alloc_effect_placeholder(&mut self, depth: u16) -> EffectId {
        self.alloc_effect_opt(None, depth)
    }

    fn alloc_effect_opt(&mut self, callback: Option<Box<dyn FnMut()>>, depth: u16) -> EffectId {
        let owner_scope = self.current_scope;
        let id = if let Some(index) = self.free_effects.pop() {
            let slot = &mut self.effects[index as usize];
            slot.depth = depth;
            slot.flags = EFFECT_ALIVE;
            slot.owner_scope = owner_scope;
            slot.callback = callback;
            slot.dependencies.clear();
            EffectId::new(SlotId {
                index,
                generation: slot.generation,
            })
        } else {
            let index = self.effects.len() as u32;
            self.effects.push(EffectSlot {
                generation: NonZeroU32::MIN,
                depth,
                flags: EFFECT_ALIVE,
                owner_scope,
                callback,
                dependencies: Vec::new(),
            });
            EffectId::new(SlotId {
                index,
                generation: NonZeroU32::MIN,
            })
        };
        if let Some(scope) = self.scope_mut(owner_scope) {
            scope.effects.push(id);
        }
        id
    }

    pub(crate) fn alloc_scope(&mut self, parent: ScopeId) -> ScopeId {
        let child_pos = self.scope(parent).map_or(u16::MAX, |p| {
            u16::try_from(p.children.len()).unwrap_or(u16::MAX)
        });
        let id = if let Some(index) = self.free_scopes.pop() {
            let slot = &mut self.scopes[index as usize];
            slot.parent_child_idx = child_pos;
            slot.alive = true;
            slot.has_context = false;
            slot.parent = Some(parent);
            slot.children.clear();
            slot.signals.clear();
            slot.effects.clear();
            ScopeId::new(SlotId {
                index,
                generation: slot.generation,
            })
        } else {
            let index = self.scopes.len() as u32;
            self.scopes.push(ScopeSlot {
                generation: NonZeroU32::MIN,
                parent_child_idx: child_pos,
                alive: true,
                has_context: false,
                parent: Some(parent),
                children: Vec::new(),
                signals: Vec::new(),
                effects: Vec::new(),
            });
            ScopeId::new(SlotId {
                index,
                generation: NonZeroU32::MIN,
            })
        };
        if let Some(p) = self.scope_mut(parent) {
            p.children.push(id);
        }
        id
    }

    pub(crate) fn scope(&self, id: ScopeId) -> Option<&ScopeSlot> {
        let slot = self.scopes.get(id.0.index as usize)?;
        if slot.alive && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    pub(crate) fn scope_mut(&mut self, id: ScopeId) -> Option<&mut ScopeSlot> {
        let slot = self.scopes.get_mut(id.0.index as usize)?;
        if slot.alive && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    pub(crate) fn signal_slot_mut(&mut self, id: SlotId) -> Option<&mut SignalSlot> {
        let slot = self.signals.get_mut(id.index as usize)?;
        if slot.alive && slot.generation == id.generation {
            Some(slot)
        } else {
            None
        }
    }

    pub(crate) fn effect_slot_mut(&mut self, id: EffectId) -> Option<&mut EffectSlot> {
        let slot = self.effects.get_mut(id.0.index as usize)?;
        if slot.is_alive() && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    pub(crate) fn record_read(&mut self, signal_id: SlotId) {
        let Some(Some(effect_id)) = self.tracking_stack.last().copied() else {
            return;
        };
        let mut added_sub = false;
        if let Some(sig) = self.signals.get_mut(signal_id.index as usize)
            && sig.alive
            && sig.generation == signal_id.generation
        {
            if let Some(idx_map) = self.sub_indices.get_mut(&signal_id.index) {
                if let std::collections::hash_map::Entry::Vacant(e) = idx_map.entry(effect_id) {
                    let pos = sig.subscribers.len();
                    sig.subscribers.push(effect_id);
                    e.insert(pos);
                    added_sub = true;
                }
            } else if !sig.subscribers.contains(&effect_id) {
                sig.subscribers.push(effect_id);
                added_sub = true;
                if sig.subscribers.len() > 16 {
                    let mut idx_map = HashMap::with_capacity(sig.subscribers.len() * 2);
                    for (pos, &eid) in sig.subscribers.iter().enumerate() {
                        idx_map.insert(eid, pos);
                    }
                    self.sub_indices.insert(signal_id.index, idx_map);
                }
            }
        }
        if added_sub
            && let Some(eff) = self.effect_slot_mut(effect_id)
            && !eff.dependencies.contains(&signal_id)
        {
            eff.dependencies.push(signal_id);
        }
    }

    pub(crate) fn clear_effect_deps(&mut self, effect_id: EffectId) {
        let mut deps = std::mem::take(&mut self.scratch_deps);
        deps.clear();
        {
            let Some(eff) = self.effect_slot_mut(effect_id) else {
                self.scratch_deps = deps;
                return;
            };
            if eff.dependencies.is_empty() {
                self.scratch_deps = deps;
                return;
            }
            std::mem::swap(&mut eff.dependencies, &mut deps);
        }
        for &sig_id in &deps {
            self.remove_subscriber(sig_id, effect_id);
        }
        deps.clear();
        self.scratch_deps = deps;
    }

    pub(crate) fn remove_subscriber(&mut self, signal_id: SlotId, effect_id: EffectId) {
        let Some(sig) = self.signals.get_mut(signal_id.index as usize) else {
            return;
        };
        if !sig.alive || sig.generation != signal_id.generation {
            return;
        }
        if let Some(idx_map) = self.sub_indices.get_mut(&signal_id.index) {
            if let Some(pos) = idx_map.remove(&effect_id) {
                let last_idx = sig.subscribers.len() - 1;
                sig.subscribers.swap_remove(pos);
                if pos < last_idx {
                    let moved = sig.subscribers[pos];
                    idx_map.insert(moved, pos);
                }
            }
        } else if let Some(pos) = sig.subscribers.iter().position(|&e| e == effect_id) {
            sig.subscribers.swap_remove(pos);
        }
    }

    pub(crate) fn notify_signal(&mut self, signal_id: SlotId) {
        let Self {
            signals,
            effects,
            dirty_by_depth,
            ui_dirty_hook,
            ..
        } = self;
        let Some(sig) = signals.get(signal_id.index as usize) else {
            return;
        };
        if !sig.alive || sig.generation != signal_id.generation {
            return;
        }
        for &sub in &sig.subscribers {
            if let Some(eff) = effects.get_mut(sub.0.index as usize)
                && eff.is_alive()
                && eff.generation == sub.0.generation
                && !eff.is_dirty()
            {
                let bucket = usize::from(eff.depth).min(2);
                eff.set_dirty(true);
                dirty_by_depth[bucket].push_back(sub);
            }
        }
        if let Some(mut hook) = ui_dirty_hook.take() {
            hook();
            *ui_dirty_hook = Some(hook);
        }
    }

    pub(crate) fn pop_next_dirty(&mut self) -> Option<EffectId> {
        for bucket in &mut self.dirty_by_depth {
            while let Some(eff_id) = bucket.pop_front() {
                if let Some(eff) = self.effects.get(eff_id.0.index as usize)
                    && eff.is_alive()
                    && eff.generation == eff_id.0.generation
                    && eff.is_dirty()
                {
                    return Some(eff_id);
                }
            }
        }
        None
    }

    pub(crate) fn dispose_effect(&mut self, effect_id: EffectId) {
        self.clear_effect_deps(effect_id);
        if let Some(eff) = self.effect_slot_mut(effect_id) {
            eff.set_alive(false);
            eff.set_dirty(false);
            eff.callback = None;
            eff.generation = next_generation(eff.generation);
            self.free_effects.push(effect_id.0.index);
        }
    }

    pub(crate) fn dispose_signal(&mut self, signal_id: SlotId) {
        self.sub_indices.remove(&signal_id.index);
        if let Some(sig) = self.signal_slot_mut(signal_id) {
            sig.alive = false;
            sig.value = None;
            sig.subscribers.clear();
            sig.generation = next_generation(sig.generation);
            self.free_signals.push(signal_id.index);
        }
    }

    pub(crate) fn add_cleanup(&mut self, scope_id: ScopeId, cb: CleanupFn) {
        if self.scope_mut(scope_id).is_some() {
            self.scope_cleanups
                .entry(scope_id.0.index)
                .or_default()
                .push(cb);
        }
    }

    pub(crate) fn provide_context<T: 'static>(
        &mut self,
        scope_id: ScopeId,
        value: T,
    ) -> Option<Box<dyn Any>> {
        let scope = self.scope_mut(scope_id)?;
        scope.has_context = true;
        let tid = TypeId::of::<T>();
        let entries = self.scope_contexts.entry(scope_id.0.index).or_default();
        if let Some((_, existing)) = entries.iter_mut().find(|(id, _)| *id == tid) {
            Some(std::mem::replace(existing, Box::new(value)))
        } else {
            entries.push((tid, Box::new(value)));
            None
        }
    }

    pub(crate) fn get_context<T: Clone + 'static>(&self, mut cur: ScopeId) -> Option<T> {
        let tid = TypeId::of::<T>();
        loop {
            let scope = self.scope(cur)?;
            if scope.has_context
                && let Some(entries) = self.scope_contexts.get(&cur.0.index)
                && let Some((_, boxed)) = entries.iter().find(|(id, _)| *id == tid)
                && let Some(val) = (<dyn Any>::downcast_ref::<T>(boxed.as_ref()))
            {
                return Some(val.clone());
            }
            cur = scope.parent?;
        }
    }

    pub(crate) fn dispose_scope(
        &mut self,
        scope_id: ScopeId,
    ) -> (Vec<CleanupFn>, Vec<Box<dyn Any>>) {
        let mut cleanups = Vec::new();
        let mut dropped_contexts = Vec::new();
        self.dispose_scope_into(scope_id, &mut cleanups, &mut dropped_contexts);
        (cleanups, dropped_contexts)
    }

    fn dispose_scope_into(
        &mut self,
        scope_id: ScopeId,
        out_cleanups: &mut Vec<CleanupFn>,
        out_contexts: &mut Vec<Box<dyn Any>>,
    ) {
        if scope_id == self.root_scope {
            return;
        }
        let (children, effects, signals, parent, parent_child_idx, had_context) = {
            let Some(scope) = self.scope_mut(scope_id) else {
                return;
            };
            let had_ctx = scope.has_context;
            let pc_idx = scope.parent_child_idx;
            scope.parent_child_idx = u16::MAX;
            scope.alive = false;
            scope.has_context = false;
            scope.generation = next_generation(scope.generation);
            (
                std::mem::take(&mut scope.children),
                std::mem::take(&mut scope.effects),
                std::mem::take(&mut scope.signals),
                scope.parent.take(),
                pc_idx,
                had_ctx,
            )
        };
        if let Some(mut cbs) = self.scope_cleanups.remove(&scope_id.0.index) {
            out_cleanups.append(&mut cbs);
        }
        if had_context && let Some(entries) = self.scope_contexts.remove(&scope_id.0.index) {
            out_contexts.extend(entries.into_iter().map(|(_, val)| val));
        }
        self.free_scopes.push(scope_id.0.index);

        for child in children {
            self.dispose_scope_into(child, out_cleanups, out_contexts);
        }
        for eff in effects {
            self.dispose_effect(eff);
        }
        for sig in signals {
            self.dispose_signal(sig);
        }
        if let Some(parent_id) = parent {
            let moved_child = if let Some(p) = self.scope_mut(parent_id) {
                let idx = if parent_child_idx != u16::MAX
                    && p.children.get(usize::from(parent_child_idx)) == Some(&scope_id)
                {
                    Some(usize::from(parent_child_idx))
                } else {
                    p.children.iter().position(|c| *c == scope_id)
                };
                if let Some(pos) = idx {
                    p.children.swap_remove(pos);
                    p.children.get(pos).copied().map(|moved| (moved, pos))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((moved_id, new_pos)) = moved_child
                && let Some(moved_slot) = self.scope_mut(moved_id)
            {
                moved_slot.parent_child_idx = u16::try_from(new_pos).unwrap_or(u16::MAX);
            }
        }
    }
}
