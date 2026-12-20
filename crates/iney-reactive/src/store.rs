//! Thread-local generational arena storing signals, effects, and reactive scopes.

use std::any::Any;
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
    pub(crate) alive: bool,
    pub(crate) parent: Option<ScopeId>,
    pub(crate) children: Vec<ScopeId>,
    pub(crate) signals: Vec<SlotId>,
    pub(crate) effects: Vec<EffectId>,
}

const _: () = {
    assert!(size_of::<SignalSlot>() == 48);
    assert!(size_of::<EffectSlot>() == 48);
    assert!(size_of::<ScopeSlot>() == 88);
};

pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct ReactiveStore {
    pub(crate) signals: Vec<SignalSlot>,
    pub(crate) free_signals: Vec<u32>,
    /// O(1) subscriber lookup index populated lazily for signals with > 16 subscribers.
    pub(crate) sub_indices: HashMap<u32, HashMap<EffectId, usize>>,
    pub(crate) effects: Vec<EffectSlot>,
    pub(crate) free_effects: Vec<u32>,
    pub(crate) scopes: Vec<ScopeSlot>,
    pub(crate) free_scopes: Vec<u32>,
    pub(crate) scope_cleanups: HashMap<u32, Vec<Box<dyn FnOnce()>>>,
    pub(crate) root_scope: ScopeId,
    pub(crate) current_scope: ScopeId,
    pub(crate) tracking_stack: Vec<Option<EffectId>>,
    pub(crate) batch_depth: u32,
    /// O(1) priority buckets by effect depth (0 = memo compute, 1 = memo sync, 2 = user effect).
    pub(crate) dirty_by_depth: [VecDeque<EffectId>; 3],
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
            alive: true,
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
            root_scope: root_id,
            current_scope: root_id,
            tracking_stack: Vec::new(),
            batch_depth: 0,
            dirty_by_depth: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            flushing: false,
            hub: Arc::new(CrossThreadHub::new()),
            ui_dirty_hook: None,
        }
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
        let id = if let Some(index) = self.free_effects.pop() {
            let slot = &mut self.effects[index as usize];
            slot.depth = depth;
            slot.flags = EFFECT_ALIVE;
            slot.callback = Some(callback);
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
                callback: Some(callback),
                dependencies: Vec::new(),
            });
            EffectId::new(SlotId {
                index,
                generation: NonZeroU32::MIN,
            })
        };
        if let Some(scope) = self.scope_mut(self.current_scope) {
            scope.effects.push(id);
        }
        id
    }

    pub(crate) fn alloc_scope(&mut self, parent: ScopeId) -> ScopeId {
        let id = if let Some(index) = self.free_scopes.pop() {
            let slot = &mut self.scopes[index as usize];
            slot.alive = true;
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
                alive: true,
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

    pub(crate) fn scope_mut(&mut self, id: ScopeId) -> Option<&mut ScopeSlot> {
        let slot = self.scopes.get_mut(id.0.index as usize)?;
        if slot.alive && slot.generation == id.0.generation {
            Some(slot)
        } else {
            None
        }
    }

    pub(crate) fn signal_slot(&self, id: SlotId) -> Option<&SignalSlot> {
        let slot = self.signals.get(id.index as usize)?;
        if slot.alive && slot.generation == id.generation {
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
        let deps = {
            let Some(eff) = self.effect_slot_mut(effect_id) else {
                return;
            };
            std::mem::take(&mut eff.dependencies)
        };
        for sig_id in deps {
            self.remove_subscriber(sig_id, effect_id);
        }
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
        let subs = match self.signal_slot(signal_id) {
            Some(sig) => sig.subscribers.clone(),
            None => return,
        };
        for sub in subs {
            if let Some(eff) = self.effect_slot_mut(sub)
                && !eff.is_dirty()
            {
                let bucket = usize::from(eff.depth).min(2);
                eff.set_dirty(true);
                self.dirty_by_depth[bucket].push_back(sub);
            }
        }
        if let Some(mut hook) = self.ui_dirty_hook.take() {
            hook();
            self.ui_dirty_hook = Some(hook);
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

    pub(crate) fn add_cleanup(&mut self, scope_id: ScopeId, cb: Box<dyn FnOnce()>) {
        if self.scope_mut(scope_id).is_some() {
            self.scope_cleanups
                .entry(scope_id.0.index)
                .or_default()
                .push(cb);
        }
    }

    pub(crate) fn dispose_scope(&mut self, scope_id: ScopeId) -> Vec<Box<dyn FnOnce()>> {
        let mut cleanups = Vec::new();
        self.dispose_scope_into(scope_id, &mut cleanups);
        cleanups
    }

    fn dispose_scope_into(&mut self, scope_id: ScopeId, out_cleanups: &mut Vec<Box<dyn FnOnce()>>) {
        if scope_id == self.root_scope {
            return;
        }
        let (children, effects, signals, parent) = {
            let Some(scope) = self.scope_mut(scope_id) else {
                return;
            };
            scope.alive = false;
            scope.generation = next_generation(scope.generation);
            (
                std::mem::take(&mut scope.children),
                std::mem::take(&mut scope.effects),
                std::mem::take(&mut scope.signals),
                scope.parent.take(),
            )
        };
        if let Some(mut cbs) = self.scope_cleanups.remove(&scope_id.0.index) {
            out_cleanups.append(&mut cbs);
        }
        self.free_scopes.push(scope_id.0.index);

        for child in children {
            self.dispose_scope_into(child, out_cleanups);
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
