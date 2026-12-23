//! Fine-grained reactive [`I18n`] and [`ScopedI18n`] handles powered by `iney-reactive`.
//!
//! Switching locales via [`I18n::set_locale`] or hot-reloading a translation bundle updates
//! every bound text widget across the live UI scene instantaneously with zero tree rebuilds.

use crate::catalog::{Catalog, I18nError, MessageBundle, SharedCatalog};
use crate::format::{
    ListStyle, RelativeStyle, format_bytes, format_currency, format_float, format_int, format_list,
    format_percent, format_relative_time,
};
use crate::locale::{LocaleId, TextDirection};
use crate::message::Args;
use iney_reactive::{Signal, create_signal};

/// Fine-grained reactive localization controller for `iney` UI applications.
///
/// Cheap to clone and pass into any UI subtree or `text_reactive(...)` closure.
#[derive(Debug, Clone)]
pub struct I18n {
    catalog: SharedCatalog,
    locale: Signal<LocaleId>,
    revision: Signal<u64>,
    pseudo: Signal<bool>,
}

impl I18n {
    /// Creates a reactive `I18n` instance backed by `catalog`, initialized to its default locale.
    pub fn new(catalog: Catalog) -> Self {
        let initial = catalog.default_locale().clone();
        Self::with_locale(catalog, initial)
    }

    /// Creates a reactive `I18n` instance initialized to a specific starting locale.
    pub fn with_locale(catalog: Catalog, initial_locale: impl Into<LocaleId>) -> Self {
        let pseudo_flag = catalog.is_pseudo_locale();
        let requested = initial_locale.into();
        let negotiated = if catalog.available_locales().is_empty() {
            requested
        } else {
            catalog.negotiate(&[requested])
        };
        Self {
            catalog: SharedCatalog::new(catalog),
            locale: create_signal(negotiated),
            revision: create_signal(0),
            pseudo: create_signal(pseudo_flag),
        }
    }

    /// Creates a reactive `I18n` instance automatically negotiated against OS system locales.
    pub fn from_system(catalog: Catalog) -> Self {
        let preferred = LocaleId::system_preferred();
        let negotiated = catalog.negotiate(&preferred);
        Self::with_locale(catalog, negotiated)
    }

    /// Underlying reactive `Signal<LocaleId>` for direct binding or custom effects.
    pub const fn locale_signal(&self) -> Signal<LocaleId> {
        self.locale
    }

    /// Returns the active locale (subscribes the current reactive scope).
    pub fn locale(&self) -> LocaleId {
        self.locale.get()
    }

    /// Returns the active locale without subscribing to signal updates.
    pub fn locale_untracked(&self) -> LocaleId {
        self.locale.get_untracked()
    }

    /// Switches the active locale across the entire reactive UI tree.
    pub fn set_locale(&self, next: impl Into<LocaleId>) {
        self.locale.set(next.into());
    }

    /// Switches locale by negotiating against the catalog's available bundles.
    pub fn set_preferred_locales(&self, preferred: &[LocaleId]) {
        let best = self.catalog.read(|c| c.negotiate(preferred));
        self.locale.set(best);
    }

    /// Active script direction (`Ltr` or `Rtl`), reactively tracked.
    pub fn direction(&self) -> TextDirection {
        self.locale.with(LocaleId::direction)
    }

    /// Returns `true` when the active locale is right-to-left (reactively tracked).
    pub fn is_rtl(&self) -> bool {
        self.locale.with(LocaleId::is_rtl)
    }

    /// Toggles QA pseudo-localization live across every translated widget!
    pub fn set_pseudo_locale(&self, enabled: bool) {
        self.catalog.write(|c| c.set_pseudo_locale(enabled));
        iney_reactive::batch(|| {
            self.pseudo.set(enabled);
            self.bump_revision();
        });
    }

    /// Returns whether pseudo-localization mode is active (reactively tracked).
    pub fn is_pseudo_locale(&self) -> bool {
        self.pseudo.get()
    }

    /// Returns all available locales in the catalog (reactively tracked on hot-reloads).
    pub fn available_locales(&self) -> Vec<LocaleId> {
        let _ = self.revision.get();
        self.catalog.read(Catalog::available_locales)
    }

    /// Provides mutable access to the underlying [`Catalog`] and triggers a live UI refresh.
    pub fn update_catalog<R>(&self, f: impl FnOnce(&mut Catalog) -> R) -> R {
        let res = self.catalog.write(f);
        self.bump_revision();
        res
    }

    /// Hot-loads or overrides a compiled bundle at runtime and refreshes all subscribed UI nodes.
    pub fn load_bundle(&self, locale: impl Into<LocaleId>, bundle: MessageBundle) {
        self.update_catalog(|c| c.add_bundle(locale, bundle));
    }

    /// Atomically hot-loads a JSON translation bundle at runtime and refreshes subscribed UI nodes.
    ///
    /// If parsing or compiling any message fails, the active catalog and UI revision remain
    /// untouched.
    pub fn load_json_str(
        &self,
        locale: impl Into<LocaleId>,
        namespace: Option<&str>,
        json: &str,
    ) -> Result<(), I18nError> {
        let res = self.catalog.write(|c| {
            c.add_json_str(locale, namespace, json)?;
            Ok(())
        });
        if res.is_ok() {
            self.bump_revision();
        }
        res
    }

    /// Unloads a dynamically added locale bundle at runtime; if that locale was active, smoothly
    /// falls back to the catalog's default locale and refreshes all subscribed UI nodes.
    pub fn remove_locale(&self, locale: impl Into<LocaleId>) -> bool {
        let target = locale.into();
        let (removed, fallback) = self.catalog.write(|c| {
            let ok = c.remove_locale(&target);
            (ok, c.default_locale().clone())
        });
        if removed {
            iney_reactive::batch(|| {
                if self.locale.with_untracked(|cur| *cur == target) {
                    self.locale.set(fallback);
                }
                self.bump_revision();
            });
        }
        removed
    }

    /// Returns a cloned handle to the thread-safe [`SharedCatalog`].
    pub fn shared_catalog(&self) -> SharedCatalog {
        self.catalog.clone()
    }

    /// Reactively translates `key` using the active locale.
    pub fn t(&self, key: &str) -> String {
        let _ = self.revision.get();
        self.locale
            .with(|loc| self.catalog.read(|c| c.translate(loc, key)))
    }

    /// Reactively translates `key` with typed interpolation arguments.
    pub fn t_args(&self, key: &str, args: &Args<'_>) -> String {
        let _ = self.revision.get();
        self.locale
            .with(|loc| self.catalog.read(|c| c.translate_args(loc, key, args)))
    }

    /// Builds a reactive closure `impl Fn() -> String + 'static` ready to pass directly to `text_reactive(...)`.
    pub fn text(&self, key: impl Into<String>) -> impl Fn() -> String + 'static {
        let me = self.clone();
        let key = key.into();
        move || me.t(&key)
    }

    /// Creates a namespace-scoped translator (e.g. `let t = i18n.scope("file_dialog"); t.t("open")`).
    pub fn scope(&self, namespace: impl Into<String>) -> ScopedI18n {
        ScopedI18n {
            i18n: self.clone(),
            prefix: namespace.into(),
        }
    }

    // ---- Reactive locale-aware formatters ----

    pub fn format_int(&self, value: i64) -> String {
        self.locale.with(|loc| format_int(loc, value))
    }

    pub fn format_float(&self, value: f64, min_frac: usize, max_frac: usize) -> String {
        self.locale
            .with(|loc| format_float(loc, value, min_frac, max_frac))
    }

    pub fn format_percent(&self, ratio: f64, max_frac: usize) -> String {
        self.locale.with(|loc| format_percent(loc, ratio, max_frac))
    }

    pub fn format_currency(&self, amount: f64, currency_code: &str) -> String {
        self.locale
            .with(|loc| format_currency(loc, amount, currency_code))
    }

    pub fn format_bytes(&self, bytes: u64) -> String {
        self.locale.with(|loc| format_bytes(loc, bytes))
    }

    pub fn format_list(&self, items: &[&str], style: ListStyle) -> String {
        self.locale.with(|loc| format_list(loc, items, style))
    }

    pub fn format_relative_time(&self, delta_seconds: i64, style: RelativeStyle) -> String {
        self.locale
            .with(|loc| format_relative_time(loc, delta_seconds, style))
    }

    fn bump_revision(&self) {
        self.revision.update(|r| *r = r.wrapping_add(1));
    }
}

/// Namespace-scoped view into [`I18n`] so components avoid repeating key prefixes.
#[derive(Debug, Clone)]
pub struct ScopedI18n {
    i18n: I18n,
    prefix: String,
}

impl ScopedI18n {
    pub fn t(&self, key: &str) -> String {
        let full = format!("{}.{key}", self.prefix);
        self.i18n.t(&full)
    }

    pub fn t_args(&self, key: &str, args: &Args<'_>) -> String {
        let full = format!("{}.{key}", self.prefix);
        self.i18n.t_args(&full, args)
    }

    pub fn text(&self, key: impl AsRef<str>) -> impl Fn() -> String + 'static {
        let full = format!("{}.{}", self.prefix, key.as_ref());
        self.i18n.text(full)
    }

    pub fn nested(&self, sub_namespace: &str) -> Self {
        Self {
            i18n: self.i18n.clone(),
            prefix: format!("{}.{sub_namespace}", self.prefix),
        }
    }

    pub const fn root(&self) -> &I18n {
        &self.i18n
    }
}
