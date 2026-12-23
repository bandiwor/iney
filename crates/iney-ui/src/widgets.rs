//! Extensible widget override registry (`WidgetRegistry`, `WidgetSlotProps`) enabling plugins to
//! replace standard `iney-ui` widget visuals (e.g. Liquid Glass buttons, switches, badges, or
//! custom runtime-compiled `.iney` templates) while preserving native headless accessibility and
//! zero per-frame scripting overhead.

use std::collections::HashMap;
use std::rc::Rc;

use iney_core::View;
use iney_math::Color;
use iney_reactive::Signal;

use crate::components::buttons::{ButtonSize, ButtonVariant};
use crate::theme::Theme;

/// Typed props handed to a plugin [`WidgetOverrideFn`] when rendering an overridden `iney-ui` widget.
#[derive(Clone)]
pub enum WidgetSlotProps {
    Button {
        label: String,
        variant: ButtonVariant,
        size: ButtonSize,
    },
    Badge {
        label: String,
        tone_color: Color,
    },
    Switch {
        label: String,
        checked: Signal<bool>,
    },
    Custom {
        name: String,
        props: Vec<(String, String)>,
    },
}

impl std::fmt::Debug for WidgetSlotProps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Button {
                label,
                variant,
                size,
            } => f
                .debug_struct("Button")
                .field("label", label)
                .field("variant", variant)
                .field("size", size)
                .finish(),
            Self::Badge { label, tone_color } => f
                .debug_struct("Badge")
                .field("label", label)
                .field("tone_color", tone_color)
                .finish(),
            Self::Switch { label, checked } => f
                .debug_struct("Switch")
                .field("label", label)
                .field("checked", &checked.get_untracked())
                .finish(),
            Self::Custom { name, props } => f
                .debug_struct("Custom")
                .field("name", name)
                .field("props", props)
                .finish(),
        }
    }
}

/// Callback registered by a plugin to build a custom visual `View` for an overridden widget slot.
pub type WidgetOverrideFn = Rc<dyn Fn(Theme, WidgetSlotProps) -> Option<View>>;

/// Registry mapping widget slot names (e.g. `"button"`, `"badge"`, `"switch"`, or custom names)
/// to plugin-supplied `View` factories.
#[derive(Clone, Default)]
pub struct WidgetRegistry {
    overrides: HashMap<String, WidgetOverrideFn>,
    revision: u64,
}

impl std::fmt::Debug for WidgetRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WidgetRegistry")
            .field("count", &self.overrides.len())
            .field("revision", &self.revision)
            .finish()
    }
}

impl WidgetRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a widget override for `slot` (case-insensitive, e.g. `"button"`).
    pub fn register(
        &mut self,
        slot: impl Into<String>,
        builder: impl Fn(Theme, WidgetSlotProps) -> Option<View> + 'static,
    ) {
        let key = slot.into().trim().to_ascii_lowercase();
        self.overrides.insert(key, Rc::new(builder));
        self.revision = self.revision.wrapping_add(1);
    }

    /// Removes a previously registered widget override.
    pub fn unregister(&mut self, slot: &str) -> bool {
        let key = slot.trim().to_ascii_lowercase();
        if self.overrides.remove(&key).is_some() {
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Returns `true` if a plugin currently overrides `slot`.
    #[must_use]
    pub fn has(&self, slot: &str) -> bool {
        if self.overrides.is_empty() {
            return false;
        }
        let trimmed = slot.trim();
        if trimmed.bytes().all(|b| !b.is_ascii_uppercase()) {
            return self.overrides.contains_key(trimmed);
        }
        self.overrides.contains_key(&trimmed.to_ascii_lowercase())
    }

    /// Monotonic revision incremented on every registration change.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Invokes the registered override for `slot`, if any.
    #[must_use]
    pub fn render(&self, slot: &str, theme: Theme, props: WidgetSlotProps) -> Option<View> {
        if self.overrides.is_empty() {
            return None;
        }
        let trimmed = slot.trim();
        let builder = if trimmed.bytes().all(|b| !b.is_ascii_uppercase()) {
            self.overrides.get(trimmed)
        } else {
            self.overrides.get(&trimmed.to_ascii_lowercase())
        };
        builder.and_then(|f| f(theme, props))
    }

    /// Number of active widget overrides.
    #[must_use]
    pub fn len(&self) -> usize {
        self.overrides.len()
    }

    /// Returns `true` when no widget overrides are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }
}
