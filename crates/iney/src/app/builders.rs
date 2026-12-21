//! Declarative builders for optional localization ([`I18nBuilder`]) and routing
//! ([`RoutesBuilder`]) subsystems.

#[cfg(feature = "i18n")]
use std::io;

#[cfg(feature = "router")]
use iney_core::View;
#[cfg(feature = "i18n")]
use iney_i18n::{Catalog, I18n, LocaleId, MissingKeyPolicy};
#[cfg(feature = "router")]
use iney_reactive::Signal;
#[cfg(feature = "router")]
use iney_router::{DeepLinkPolicy, TransitionKind};

#[cfg(feature = "router")]
use super::AppContext;

#[cfg(feature = "router")]
pub(super) type ScreenBuilderFn = Box<dyn FnOnce(&AppContext) -> View>;
#[cfg(feature = "router")]
pub(super) type TransitionSignalFn = Box<dyn FnOnce(&AppContext) -> Signal<TransitionKind>>;

/// Declarative localization builder passed to [`super::App::i18n`].
#[cfg(feature = "i18n")]
pub struct I18nBuilder {
    catalog: Catalog,
    initial_locale: Option<LocaleId>,
    use_system_locale: bool,
    pub(super) error: Option<String>,
}

#[cfg(feature = "i18n")]
impl std::fmt::Debug for I18nBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("I18nBuilder")
            .field("catalog", &self.catalog)
            .field("initial_locale", &self.initial_locale)
            .field("use_system_locale", &self.use_system_locale)
            .field("has_error", &self.error.is_some())
            .finish()
    }
}

#[cfg(feature = "i18n")]
impl Default for I18nBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "i18n")]
impl I18nBuilder {
    pub fn new() -> Self {
        Self {
            catalog: Catalog::new("en-US"),
            initial_locale: None,
            use_system_locale: false,
            error: None,
        }
    }

    /// Replaces the underlying [`Catalog`] (e.g. from compile-time `include_locales!("locales/")`).
    pub fn catalog(mut self, catalog: Catalog) -> Self {
        self.catalog = catalog;
        self
    }

    /// Sets the fallback default locale (e.g. `"en-US"`).
    pub fn default_locale(mut self, locale: impl Into<LocaleId>) -> Self {
        self.catalog.set_default_locale(locale);
        self
    }

    /// Selects an explicit initial active locale on startup.
    pub fn initial_locale(mut self, locale: impl Into<LocaleId>) -> Self {
        self.initial_locale = Some(locale.into());
        self.use_system_locale = false;
        self
    }

    /// Automatically negotiates the initial locale from OS system preferences.
    pub const fn from_system_locale(mut self) -> Self {
        self.use_system_locale = true;
        self
    }

    /// Adds a JSON translation bundle for `locale` (flat or nested JSON objects).
    pub fn json(mut self, locale: impl Into<LocaleId>, json: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_json_str(locale, None, json)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Adds a namespaced JSON translation bundle for `locale`.
    pub fn json_ns(mut self, locale: impl Into<LocaleId>, namespace: &str, json: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_json_str(locale, Some(namespace), json)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Adds a Fluent-style / `.ini` key-value translation bundle for `locale`.
    pub fn kv(mut self, locale: impl Into<LocaleId>, kv: &str) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.add_kv_str(locale, None, kv)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Loads translation files from a directory on disk at runtime (useful for plugins/hot-reload).
    pub fn load_dir(mut self, dir: impl AsRef<std::path::Path>) -> Self {
        if self.error.is_none()
            && let Err(e) = self.catalog.load_dir(dir)
        {
            self.error = Some(e.to_string());
        }
        self
    }

    /// Configures missing-key fallback display behavior.
    pub fn missing_policy(mut self, policy: MissingKeyPolicy) -> Self {
        self.catalog.set_missing_policy(policy);
        self
    }

    /// Enables QA pseudo-localization across all translated strings.
    pub const fn pseudo_locale(mut self, enabled: bool) -> Self {
        self.catalog.set_pseudo_locale(enabled);
        self
    }

    pub(super) fn build(self) -> io::Result<I18n> {
        if let Some(err) = self.error {
            return Err(io::Error::new(io::ErrorKind::InvalidData, err));
        }
        let i18n = if self.use_system_locale {
            I18n::from_system(self.catalog)
        } else if let Some(init) = self.initial_locale {
            I18n::with_locale(self.catalog, init)
        } else {
            I18n::new(self.catalog)
        };
        Ok(i18n)
    }
}

/// Declarative screen router builder passed to [`super::App::routes`].
#[cfg(feature = "router")]
pub struct RoutesBuilder {
    pub(super) initial_path: String,
    pub(super) transition: TransitionKind,
    pub(super) transition_signal: Option<Signal<TransitionKind>>,
    pub(super) transition_signal_factory: Option<TransitionSignalFn>,
    pub(super) persist_history_key: Option<String>,
    pub(super) deep_link_policy: Option<DeepLinkPolicy>,
    pub(super) fallback: Option<String>,
    pub(super) screens: Vec<RouteScreenSpec>,
}

#[cfg(feature = "router")]
pub(super) struct RouteScreenSpec {
    pub(super) name: &'static str,
    pub(super) pattern: String,
    pub(super) builder: ScreenBuilderFn,
}

#[cfg(feature = "router")]
impl std::fmt::Debug for RoutesBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutesBuilder")
            .field("initial_path", &self.initial_path)
            .field("transition", &self.transition)
            .field("screen_count", &self.screens.len())
            .field("fallback", &self.fallback)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "router")]
impl Default for RoutesBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "router")]
impl RoutesBuilder {
    pub fn new() -> Self {
        Self {
            initial_path: String::from("/"),
            transition: TransitionKind::SlideFade,
            transition_signal: None,
            transition_signal_factory: None,
            persist_history_key: None,
            deep_link_policy: None,
            fallback: None,
            screens: Vec::new(),
        }
    }

    /// Sets the initial route path (default `"/"`).
    pub fn initial(mut self, path: impl Into<String>) -> Self {
        self.initial_path = path.into();
        self
    }

    /// Selects the animated transition style between screens (default `SlideFade`).
    pub const fn transition(mut self, kind: TransitionKind) -> Self {
        self.transition = kind;
        self
    }

    /// Drives the active screen transition dynamically from a reactive signal.
    pub const fn transition_signal(mut self, sig: Signal<TransitionKind>) -> Self {
        self.transition_signal = Some(sig);
        self
    }

    /// Resolves a dynamic transition signal from [`AppContext`] / scoped DI at mount time.
    pub fn transition_signal_with(
        mut self,
        factory: impl FnOnce(&AppContext) -> Signal<TransitionKind> + 'static,
    ) -> Self {
        self.transition_signal_factory = Some(Box::new(factory));
        self
    }

    /// Restricts external deep-link URI schemes and hosts handled by `Router::open_url`.
    pub fn deep_link_policy(mut self, policy: DeepLinkPolicy) -> Self {
        self.deep_link_policy = Some(policy);
        self
    }

    /// Persists and restores router navigation history under `key` when storage is enabled.
    pub fn persist_history(mut self, key: impl Into<String>) -> Self {
        self.persist_history_key = Some(key.into());
        self
    }

    /// Registers a named route pattern and screen builder closure.
    pub fn screen(
        mut self,
        name: &'static str,
        pattern: impl Into<String>,
        build: impl FnOnce() -> View + 'static,
    ) -> Self {
        self.screens.push(RouteScreenSpec {
            name,
            pattern: pattern.into(),
            builder: Box::new(move |_| build()),
        });
        self
    }

    /// Registers a named route pattern with direct access to [`AppContext`].
    pub fn screen_ctx(
        mut self,
        name: &'static str,
        pattern: impl Into<String>,
        build: impl FnOnce(&AppContext) -> View + 'static,
    ) -> Self {
        self.screens.push(RouteScreenSpec {
            name,
            pattern: pattern.into(),
            builder: Box::new(build),
        });
        self
    }

    /// Sets the fallback route name matched when an unknown path is navigated to.
    pub fn fallback(mut self, name: impl Into<String>) -> Self {
        self.fallback = Some(name.into());
        self
    }
}
