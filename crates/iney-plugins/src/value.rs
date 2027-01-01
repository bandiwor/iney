//! Dynamic plugin value & fine-grained reactive [`PluginStateStore`] bridging Rhai scripts,
//! manifest settings, JSON/TOML, and runtime `.iney` templates.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use iney_reactive::{ScopeId, Signal, create_signal, current_scope, with_scope};

use crate::json_lite::JsonValue;
use crate::toml_lite::TomlValue;

/// Dynamic value shared between plugin manifests, Rhai scripts, settings, and runtime `.iney` UI.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum PluginValue {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Self>),
    Map(BTreeMap<String, Self>),
}

impl PluginValue {
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Int(n) => *n != 0,
            Self::Float(f) => *f != 0.0 && !f.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::List(v) => !v.is_empty(),
            Self::Map(m) => !m.is_empty(),
        }
    }

    #[must_use]
    pub fn to_display_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
            Self::Int(n) => n.to_string(),
            Self::Float(f) => {
                if f.fract() == 0.0 {
                    format!("{f:.0}")
                } else {
                    format!("{f:.2}")
                }
            }
            Self::Str(s) => s.clone(),
            Self::List(v) => format!("{} items", v.len()),
            Self::Map(m) => format!("{} fields", m.len()),
        }
    }

    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_field(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Map(m) => m.get(key),
            _ => None,
        }
    }

    #[must_use]
    pub fn from_toml(v: &TomlValue) -> Self {
        match v {
            TomlValue::Str(s) => Self::Str(s.clone()),
            TomlValue::Int(i) => Self::Int(*i),
            TomlValue::Float(f) => Self::Float(*f),
            TomlValue::Bool(b) => Self::Bool(*b),
            TomlValue::Array(a) => Self::List(a.iter().map(Self::from_toml).collect()),
            TomlValue::Table(t) => Self::Map(
                t.iter()
                    .map(|(k, v)| (k.clone(), Self::from_toml(v)))
                    .collect(),
            ),
        }
    }

    #[must_use]
    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Null => JsonValue::Null,
            Self::Bool(b) => JsonValue::Bool(*b),
            Self::Int(i) => JsonValue::i64(*i),
            Self::Float(f) => JsonValue::Number(*f),
            Self::Str(s) => JsonValue::String(s.clone()),
            Self::List(v) => JsonValue::Array(v.iter().map(Self::to_json).collect()),
            Self::Map(m) => {
                JsonValue::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
            }
        }
    }

    #[cfg(feature = "rhai-script")]
    pub fn to_rhai(&self) -> rhai::Dynamic {
        match self {
            Self::Null => rhai::Dynamic::UNIT,
            Self::Bool(b) => rhai::Dynamic::from_bool(*b),
            Self::Int(i) => rhai::Dynamic::from_int(*i),
            Self::Float(f) => rhai::Dynamic::from_float(*f),
            Self::Str(s) => rhai::Dynamic::from(s.clone()),
            Self::List(items) => {
                let arr: rhai::Array = items.iter().map(Self::to_rhai).collect();
                rhai::Dynamic::from_array(arr)
            }
            Self::Map(m) => {
                let mut map = rhai::Map::new();
                for (k, v) in m {
                    map.insert(k.clone().into(), v.to_rhai());
                }
                rhai::Dynamic::from_map(map)
            }
        }
    }

    #[cfg(feature = "rhai-script")]
    #[must_use]
    pub fn from_rhai(d: rhai::Dynamic) -> Self {
        if d.is_unit() {
            return Self::Null;
        }
        if let Ok(b) = d.as_bool() {
            return Self::Bool(b);
        }
        if let Ok(i) = d.as_int() {
            return Self::Int(i);
        }
        if let Ok(f) = d.as_float() {
            return Self::Float(f);
        }
        if d.is_string() {
            return d
                .into_immutable_string()
                .map_or(Self::Null, |s| Self::Str(s.into_owned()));
        }
        if d.is_array() {
            return d.try_cast::<rhai::Array>().map_or(Self::Null, |arr| {
                Self::List(arr.into_iter().map(Self::from_rhai).collect())
            });
        }
        if d.is_map() {
            return d.try_cast::<rhai::Map>().map_or(Self::Null, |map| {
                Self::Map(
                    map.into_iter()
                        .map(|(k, v)| (k.to_string(), Self::from_rhai(v)))
                        .collect(),
                )
            });
        }
        Self::Null
    }
}

/// Fine-grained reactive key-value state store owned by one plugin instance.
///
/// Every key is backed by an individual `iney_reactive::Signal<PluginValue>`, so updating
/// `"count"` or `"items"` from a Rhai script only repaints the exact bound text/list nodes inside
/// the plugin's runtime `.iney` panel — zero full-panel rebuilds and zero per-frame script calls.
#[derive(Clone)]
pub struct PluginStateStore {
    owner_scope: ScopeId,
    slots: Rc<RefCell<HashMap<String, Signal<PluginValue>>>>,
}

impl Default for PluginStateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for PluginStateStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginStateStore")
            .field("owner_scope", &self.owner_scope)
            .field("keys", &self.slots.borrow().len())
            .finish_non_exhaustive()
    }
}

impl PluginStateStore {
    #[must_use]
    pub fn new() -> Self {
        Self::new_in_scope(current_scope())
    }

    /// Creates a store whose lazily allocated reactive state signals live in `owner_scope`
    /// rather than whatever transient UI scope happens to read or write a key first.
    #[must_use]
    pub fn new_in_scope(owner_scope: ScopeId) -> Self {
        Self {
            owner_scope,
            slots: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    /// Returns (or lazily allocates in `owner_scope`) the reactive `Signal<PluginValue>` for `key`.
    pub fn signal(&self, key: &str) -> Signal<PluginValue> {
        let mut map = self.slots.borrow_mut();
        if let Some(&sig) = map.get(key)
            && sig.is_alive()
        {
            return sig;
        }
        let sig = with_scope(self.owner_scope, || create_signal(PluginValue::Null));
        map.insert(key.to_owned(), sig);
        sig
    }

    /// Reads `key` reactively (subscribing the active `Effect`).
    #[must_use]
    pub fn get(&self, key: &str) -> PluginValue {
        self.signal(key).get()
    }

    /// Reads `key` without reactive tracking.
    #[must_use]
    pub fn get_untracked(&self, key: &str) -> PluginValue {
        self.slots
            .borrow()
            .get(key)
            .copied()
            .and_then(Signal::try_get_untracked)
            .unwrap_or(PluginValue::Null)
    }

    /// Updates `key` with `value`, notifying only nodes subscribed to that key.
    pub fn set(&self, key: impl Into<String>, value: PluginValue) {
        let k = key.into();
        let sig = self.signal(&k);
        if sig.with_untracked(|cur| *cur != value) {
            sig.set(value);
        }
    }

    /// Snapshots all state keys into an owned `BTreeMap` (used to hydrate Rhai script context).
    #[must_use]
    pub fn snapshot(&self) -> BTreeMap<String, PluginValue> {
        self.slots
            .borrow()
            .iter()
            .filter_map(|(k, s)| s.try_get_untracked().map(|v| (k.clone(), v)))
            .collect()
    }
}
