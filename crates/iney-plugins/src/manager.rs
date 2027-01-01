//! Central [`PluginManager`] driving discovery, hot-reload, enable/disable lifecycle, sandboxed
//! Rhai execution, runtime `.iney` panels & widget overrides, `UiSkin` application, `IconRegistry`
//! merging, dynamic `I18n` locale packs, native stdio LSP servers, install/uninstall, and starter
//! scaffolding — with zero IDE recompilation.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use iney_core::View;
use iney_i18n::I18n;
use iney_reactive::{ScopeId, Signal, batch, create_signal, current_scope, with_scope};
use iney_ui::{IconRegistry, Theme, UiSkin, WidgetRegistry};

#[cfg(feature = "lsp")]
use crate::lsp_client::LspManager;
use crate::manifest::{
    CommandContribution, ContextMenuContribution, ContextMenuTarget, PluginManifest, SettingSchema,
    SidebarPanelContribution, StatusItemContribution, parse_icons_toml, parse_skin_toml,
    safe_plugin_path,
};
use crate::runtime_iney::{ActionDispatcher, RuntimeTemplate};
use crate::script::{RhaiScript, ScriptContext, ScriptDiagnostic, ScriptEffects};
use crate::value::{PluginStateStore, PluginValue};

/// Origin of a discovered plugin directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginSource {
    Bundled,
    UserInstalled,
}

/// Starter template kind for [`PluginManager::scaffold_starter_plugin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarterTemplate {
    RhaiPanel,
    Skin,
    IconPack,
    LspLanguage,
    LocalePack,
}

struct LoadedPlugin {
    manifest: PluginManifest,
    root_dir: PathBuf,
    source: PluginSource,
    enabled: Signal<bool>,
    error: Option<String>,
    skin: Option<UiSkin>,
    icons: Option<IconRegistry>,
    script: Option<RhaiScript>,
    panels: HashMap<String, RuntimeTemplate>,
    widget_templates: Vec<(String, RuntimeTemplate)>,
    locale_bundles: Vec<(String, String, String)>,
    state: PluginStateStore,
    settings: HashMap<String, Signal<PluginValue>>,
}

/// Lightweight UI-ready snapshot of one discovered plugin for the Extensions Manager view.
#[derive(Clone)]
pub struct PluginInfo {
    pub manifest: PluginManifest,
    pub root_dir: PathBuf,
    pub source: PluginSource,
    pub enabled: Signal<bool>,
    pub error: Option<String>,
    pub state: PluginStateStore,
}

impl std::fmt::Debug for PluginInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginInfo")
            .field("id", &self.manifest.id)
            .field("source", &self.source)
            .field("enabled", &self.enabled.get_untracked())
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

struct HostBindings {
    theme: Theme,
    i18n: Option<I18n>,
    loaded_plugin_locales: HashSet<String>,
    skin_synced: bool,
    applied_skin: Option<String>,
    applied_icons: Option<Vec<String>>,
    applied_widgets: Option<Vec<String>>,
    applied_locales: Option<Vec<(String, String)>>,
}

type WidgetActionHook = Rc<dyn Fn(&str, &str, &str)>;

struct ManagerInner {
    owner_scope: ScopeId,
    user_dir: Option<PathBuf>,
    bundled_dir: Option<PathBuf>,
    plugins: Vec<LoadedPlugin>,
    saved_enabled: HashMap<String, bool>,
    saved_settings: HashMap<(String, String), PluginValue>,
    host: Option<HostBindings>,
    action_hook: Option<WidgetActionHook>,
}

/// Runtime plugin manager & Extensions backend shared across the application.
#[derive(Clone)]
pub struct PluginManager {
    inner: Rc<RefCell<ManagerInner>>,
    /// Reactive revision bumped whenever plugins load, reload, toggle, install, or uninstall.
    pub revision: Signal<u64>,
    /// Native multi-server stdio LSP manager synchronized with enabled plugins.
    #[cfg(feature = "lsp")]
    pub lsp: LspManager,
}

impl std::fmt::Debug for PluginManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginManager")
            .field("count", &self.inner.borrow().plugins.len())
            .field("revision", &self.revision.get_untracked())
            .finish_non_exhaustive()
    }
}

impl PluginManager {
    /// Creates a new [`PluginManager`] scanning optional `bundled_dir` and writable `user_dir`.
    ///
    /// Captures the active reactive scope so all plugin `enabled`, `settings`, and
    /// [`PluginStateStore`] signals created during later `reload_all()` / `uninstall()` /
    /// `set_enabled()` calls remain alive even when triggered from transient UI scopes.
    #[must_use]
    pub fn new(user_dir: Option<PathBuf>, bundled_dir: Option<PathBuf>) -> Self {
        let owner_scope = current_scope();
        Self {
            inner: Rc::new(RefCell::new(ManagerInner {
                owner_scope,
                user_dir,
                bundled_dir,
                plugins: Vec::new(),
                saved_enabled: HashMap::new(),
                saved_settings: HashMap::new(),
                host: None,
                action_hook: None,
            })),
            revision: create_signal(0_u64),
            #[cfg(feature = "lsp")]
            lsp: LspManager::new(),
        }
    }

    /// Returns the writable user plugin directory (e.g. `~/.config/iney-studio/plugins`).
    #[must_use]
    pub fn user_dir(&self) -> Option<PathBuf> {
        self.inner.borrow().user_dir.clone()
    }

    /// Registers a callback invoked when a widget-override runtime `.iney` template emits an action.
    pub fn set_widget_action_hook(&self, hook: impl Fn(&str, &str, &str) + 'static) {
        self.inner.borrow_mut().action_hook = Some(Rc::new(hook));
    }

    /// Pre-loads persisted plugin enable states (`plugin_id -> enabled`) before [`Self::reload_all`].
    pub fn import_enabled_states(&self, states: HashMap<String, bool>) {
        self.inner.borrow_mut().saved_enabled.extend(states);
    }

    /// Exports current plugin enable states (`plugin_id -> enabled`) for persistence.
    #[must_use]
    pub fn export_enabled_states(&self) -> HashMap<String, bool> {
        let inner = self.inner.borrow();
        let mut out = inner.saved_enabled.clone();
        for p in &inner.plugins {
            out.insert(p.manifest.id.clone(), p.enabled.get_untracked());
        }
        out
    }

    /// Attaches live `Theme` and optional `I18n` handles so plugin skins, icon packs, widget
    /// overrides, and dynamic locales apply automatically on every toggle or hot-reload.
    pub fn attach_host(&self, theme: Theme, i18n: Option<I18n>) {
        self.inner.borrow_mut().host = Some(HostBindings {
            theme,
            i18n,
            loaded_plugin_locales: HashSet::new(),
            skin_synced: false,
            applied_skin: None,
            applied_icons: None,
            applied_widgets: None,
            applied_locales: None,
        });
        self.sync_host();
    }

    /// Scans `bundled_dir` and `user_dir`, parses all `plugin.toml` folders, compiles skins,
    /// icons, Rhai ASTs, and runtime `.iney` templates, runs `on_load` for enabled plugins, and
    /// syncs active contributions onto `Theme`, `I18n`, and [`LspManager`].
    pub fn reload_all(&self) {
        let (owner_scope, bundled_dir, user_dir, mut prev_enabled, mut prev_settings) = {
            let inner = self.inner.borrow();
            let mut en = inner.saved_enabled.clone();
            let mut st = inner.saved_settings.clone();
            for p in &inner.plugins {
                en.insert(p.manifest.id.clone(), p.enabled.get_untracked());
                for (k, sig) in &p.settings {
                    st.insert((p.manifest.id.clone(), k.clone()), sig.get_untracked());
                }
            }
            (
                inner.owner_scope,
                inner.bundled_dir.clone(),
                inner.user_dir.clone(),
                en,
                st,
            )
        };

        let mut by_id: BTreeMap<String, LoadedPlugin> = BTreeMap::new();
        for (dir_opt, source) in [
            (bundled_dir.as_deref(), PluginSource::Bundled),
            (user_dir.as_deref(), PluginSource::UserInstalled),
        ] {
            let Some(root) = dir_opt else { continue };
            let Ok(read_dir) = fs::read_dir(root) else {
                continue;
            };
            let mut subdirs: Vec<PathBuf> = read_dir
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join("plugin.toml").is_file())
                .collect();
            subdirs.sort();

            for subdir in subdirs {
                if let Some(loaded) = with_scope(owner_scope, || {
                    load_plugin_dir(
                        &subdir,
                        source,
                        owner_scope,
                        &mut prev_enabled,
                        &mut prev_settings,
                    )
                }) {
                    by_id.insert(loaded.manifest.id.clone(), loaded);
                }
            }
        }

        let plugins: Vec<LoadedPlugin> = by_id.into_values().collect();
        let to_init: Vec<String> = plugins
            .iter()
            .filter(|p| p.enabled.get_untracked() && p.script.is_some())
            .map(|p| p.manifest.id.clone())
            .collect();

        {
            let mut inner = self.inner.borrow_mut();
            inner.saved_enabled = prev_enabled;
            inner.saved_settings = prev_settings;
            inner.plugins = plugins;
            // Invalidate cached host fingerprints so on-disk edits to skin/icons/widgets/locales
            // are always re-applied after `reload_all()`.
            if let Some(ref mut host) = inner.host {
                host.skin_synced = false;
                host.applied_skin = None;
                host.applied_icons = None;
                host.applied_widgets = None;
                host.applied_locales = None;
            }
        }

        for pid in to_init {
            let _ = self.run_lifecycle_hook(&pid, true);
        }

        batch(|| {
            self.sync_host();
            self.revision.update(|r| *r = r.wrapping_add(1));
        });
    }

    fn run_lifecycle_hook(&self, plugin_id: &str, is_load: bool) -> Result<ScriptEffects, String> {
        let (script, ctx) = {
            let inner = self.inner.borrow();
            let Some(p) = inner.plugins.iter().find(|p| p.manifest.id == plugin_id) else {
                return Ok(ScriptEffects::default());
            };
            let Some(ref sc) = p.script else {
                return Ok(ScriptEffects::default());
            };
            (sc.clone(), build_plugin_ctx(p, ScriptContext::default()))
        };
        let eff = if is_load {
            script.call_on_load(&ctx)?
        } else {
            script.call_on_unload(&ctx)?
        };
        self.apply_state_updates(plugin_id, &eff.state_updates);
        Ok(eff)
    }

    fn apply_state_updates(&self, plugin_id: &str, updates: &[(String, PluginValue)]) {
        if updates.is_empty() {
            return;
        }
        let store = {
            let inner = self.inner.borrow();
            inner
                .plugins
                .iter()
                .find(|p| p.manifest.id == plugin_id)
                .map(|p| p.state.clone())
        };
        if let Some(st) = store {
            for (k, v) in updates {
                st.set(k.clone(), v.clone());
            }
        }
    }

    /// Enables or disables plugin `id`, running `on_load` / `on_unload` and immediately updating
    /// active skins, icon packs, widget overrides, locales, and LSP servers.
    pub fn set_enabled(&self, id: &str, enable: bool) -> Result<ScriptEffects, String> {
        let enabled_sig = {
            let mut inner = self.inner.borrow_mut();
            inner.saved_enabled.insert(id.to_owned(), enable);
            let Some(p) = inner.plugins.iter().find(|p| p.manifest.id == id) else {
                return Err(format!("plugin `{id}` not found"));
            };
            let was = p.enabled.get_untracked();
            (was != enable).then_some(p.enabled)
        };
        let effects = if let Some(sig) = enabled_sig {
            let eff = self.run_lifecycle_hook(id, enable).unwrap_or_default();
            // Mutate signals strictly outside any `self.inner` borrow inside a single reactive
            // batch so toggling one plugin triggers one unified UI flush instead of 4+ flushes.
            batch(|| {
                sig.set(enable);
                self.sync_host();
                self.revision.update(|r| *r = r.wrapping_add(1));
            });
            eff
        } else {
            batch(|| {
                self.sync_host();
                self.revision.update(|r| *r = r.wrapping_add(1));
            });
            ScriptEffects::default()
        };
        Ok(effects)
    }

    /// Synchronizes all enabled plugins' skins, icons, widget overrides, locale packs, and LSP
    /// servers onto the live `Theme`, `I18n`, and [`LspManager`].
    pub fn sync_host(&self) {
        let mut active_skin_id: Option<String> = None;
        let mut icon_ids: Vec<String> = Vec::new();
        let mut widget_ids: Vec<String> = Vec::new();
        let mut locale_keys: Vec<(String, String)> = Vec::new();
        let mut active_lsp_specs = Vec::new();

        let (
            need_skin,
            need_icons,
            need_widgets,
            need_locales,
            active_skin,
            merged_icons,
            merged_widgets,
            desired_locales,
            host_snapshot,
        ) = {
            let inner = self.inner.borrow();
            for p in &inner.plugins {
                if !p.enabled.get_untracked() {
                    continue;
                }
                if p.skin.is_some() {
                    active_skin_id = Some(p.manifest.id.clone());
                }
                if p.icons.is_some() {
                    icon_ids.push(p.manifest.id.clone());
                }
                if !p.widget_templates.is_empty() {
                    widget_ids.push(p.manifest.id.clone());
                }
                for (loc, _lbl, _json) in &p.locale_bundles {
                    locale_keys.push((p.manifest.id.clone(), loc.clone()));
                }
                active_lsp_specs.extend(p.manifest.lsp_servers.iter().cloned());
            }

            let need_skin = inner
                .host
                .as_ref()
                .is_some_and(|h| !h.skin_synced || h.applied_skin != active_skin_id);
            let need_icons = inner
                .host
                .as_ref()
                .is_some_and(|h| h.applied_icons.as_ref() != Some(&icon_ids));
            let need_widgets = inner
                .host
                .as_ref()
                .is_some_and(|h| h.applied_widgets.as_ref() != Some(&widget_ids));
            let need_locales = inner
                .host
                .as_ref()
                .is_some_and(|h| h.applied_locales.as_ref() != Some(&locale_keys));

            let mut active_skin: Option<UiSkin> = None;
            let mut merged_icons = IconRegistry::new();
            let mut merged_widgets = WidgetRegistry::new();
            let mut desired_locales: Vec<(String, String)> = Vec::new();
            let action_hook = inner.action_hook.clone();

            if need_skin || need_icons || need_widgets || need_locales {
                for p in &inner.plugins {
                    if !p.enabled.get_untracked() {
                        continue;
                    }
                    if need_skin && let Some(ref skin) = p.skin {
                        active_skin = Some(skin.clone());
                    }
                    if need_icons && let Some(ref ic) = p.icons {
                        merged_icons.merge(ic.clone());
                    }
                    if need_widgets {
                        for (slot, tpl) in &p.widget_templates {
                            let tpl_c = tpl.clone();
                            let st_c = p.state.clone();
                            let pid = p.manifest.id.clone();
                            let hook = action_hook.clone();
                            merged_widgets.register(slot.clone(), move |theme, props| {
                                let pid_act = pid.clone();
                                let hook_act = hook.clone();
                                let disp: ActionDispatcher = Rc::new(move |action, arg| {
                                    if let Some(ref h) = hook_act {
                                        h(&pid_act, action, arg);
                                    }
                                });
                                Some(tpl_c.mount_widget_override(theme, &st_c, &disp, props))
                            });
                        }
                    }
                    if need_locales {
                        for (loc, _lbl, json) in &p.locale_bundles {
                            desired_locales.push((loc.clone(), json.clone()));
                        }
                    }
                }
            }

            let snap = inner
                .host
                .as_ref()
                .map(|h| (h.theme, h.i18n.clone(), h.loaded_plugin_locales.clone()));
            (
                need_skin,
                need_icons,
                need_widgets,
                need_locales,
                active_skin,
                merged_icons,
                merged_widgets,
                desired_locales,
                snap,
            )
        };

        // Apply Theme + I18n updates completely outside any `self.inner` borrow to avoid
        // RefCell reentrancy when reactive effects fire synchronously.
        if let Some((theme, i18n_opt, mut loaded_locales)) = host_snapshot {
            batch(|| {
                if need_skin {
                    theme.set_skin(active_skin);
                }
                if need_icons {
                    theme.set_icons(merged_icons);
                }
                if need_widgets {
                    theme.set_widgets(merged_widgets);
                }

                if need_locales && let Some(ref i18n) = i18n_opt {
                    let desired_set: HashSet<String> =
                        desired_locales.iter().map(|(l, _)| l.clone()).collect();
                    let to_remove: Vec<String> = loaded_locales
                        .iter()
                        .filter(|l| !desired_set.contains(*l))
                        .cloned()
                        .collect();
                    for loc in to_remove {
                        let _ = i18n.remove_locale(loc.as_str());
                        loaded_locales.remove(&loc);
                    }
                    for (loc, json) in desired_locales {
                        if i18n.load_json_str(loc.as_str(), None, &json).is_ok() {
                            loaded_locales.insert(loc);
                        }
                    }
                }
            });

            if let Some(ref mut host) = self.inner.borrow_mut().host {
                host.loaded_plugin_locales = loaded_locales;
                host.skin_synced = true;
                host.applied_skin = active_skin_id;
                host.applied_icons = Some(icon_ids);
                host.applied_widgets = Some(widget_ids);
                host.applied_locales = Some(locale_keys);
            }
        }

        #[cfg(feature = "lsp")]
        self.lsp.sync_specs(active_lsp_specs);
        #[cfg(not(feature = "lsp"))]
        let _ = active_lsp_specs;
    }

    /// Installs a user plugin folder (`src_dir` containing `plugin.toml`) into `user_dir/<id>`,
    /// reloads, and enables it immediately without restarting the IDE.
    pub fn install_from_dir(&self, src_dir: &Path) -> Result<String, String> {
        let manifest_path = src_dir.join("plugin.toml");
        if !manifest_path.is_file() {
            return Err(format!(
                "`{}` does not contain a `plugin.toml` manifest",
                src_dir.display()
            ));
        }
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read plugin.toml: {e}"))?;
        let manifest = PluginManifest::parse(&raw)?;
        let Some(user_dir) = self.user_dir() else {
            return Err(String::from("no writable user plugin directory configured"));
        };
        fs::create_dir_all(&user_dir)
            .map_err(|e| format!("failed to create plugins directory: {e}"))?;
        let dest = user_dir.join(&manifest.id);
        if dest.exists() {
            fs::remove_dir_all(&dest)
                .map_err(|e| format!("failed to replace existing plugin `{}`: {e}", manifest.id))?;
        }
        copy_dir_recursive(src_dir, &dest)?;
        self.inner
            .borrow_mut()
            .saved_enabled
            .insert(manifest.id.clone(), true);
        self.reload_all();
        Ok(manifest.id)
    }

    /// Uninstalls a user-installed plugin directory from disk and unloads it immediately.
    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        let (root_dir, source) = {
            let inner = self.inner.borrow();
            let Some(p) = inner.plugins.iter().find(|p| p.manifest.id == id) else {
                return Err(format!("plugin `{id}` not found"));
            };
            (p.root_dir.clone(), p.source)
        };
        if source != PluginSource::UserInstalled {
            return Err(String::from(
                "bundled plugins cannot be deleted (disable them instead)",
            ));
        }
        let _ = self.set_enabled(id, false);
        fs::remove_dir_all(&root_dir).map_err(|e| {
            format!(
                "failed to delete plugin folder `{}`: {e}",
                root_dir.display()
            )
        })?;
        {
            let mut inner = self.inner.borrow_mut();
            inner.saved_enabled.remove(id);
            inner.saved_settings.retain(|(pid, _), _| pid != id);
        }
        self.reload_all();
        Ok(())
    }

    /// Creates a working starter plugin inside `user_dir/<id>`, loads, and enables it immediately
    /// so the user can edit it live and click Reload.
    pub fn scaffold_starter_plugin(
        &self,
        id: &str,
        name: &str,
        kind: StarterTemplate,
    ) -> Result<PathBuf, String> {
        let clean_id: String = id
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        if clean_id.is_empty() {
            return Err(String::from("plugin id cannot be empty"));
        }
        let Some(user_dir) = self.user_dir() else {
            return Err(String::from("no writable user plugin directory configured"));
        };
        let dir = user_dir.join(&clean_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create plugin dir: {e}"))?;

        match kind {
            StarterTemplate::RhaiPanel => {
                fs::create_dir_all(dir.join("widgets"))
                    .map_err(|e| format!("mkdir widgets: {e}"))?;
                fs::write(
                    dir.join("plugin.toml"),
                    format!(
                        "[plugin]\nid = \"{clean_id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"You\"\ndescription = \"Custom Rhai + runtime .iney sidebar plugin.\"\ncategory = \"tool\"\nicon = \"Puzzle\"\nscript = \"init.rhai\"\ndefault_enabled = true\n\n[[sidebar_panels]]\nid = \"main\"\ntitle = \"{name}\"\nicon = \"Puzzle\"\ntemplate = \"widgets/panel.iney\"\n\n[[commands]]\nid = \"ping\"\ntitle = \"{name}: Increment Counter\"\nhandler = \"on_ping\"\n"
                    ),
                )
                .map_err(|e| format!("write plugin.toml: {e}"))?;
                fs::write(
                    dir.join("init.rhai"),
                    "fn on_load(ctx) {\n    state_set(\"count\", 0);\n    state_set(\"status\", \"Ready\");\n}\n\nfn on_ping(ctx) {\n    let next = state_get(\"count\") + 1;\n    state_set(\"count\", next);\n    state_set(\"status\", \"Clicked \" + next + \" times\");\n    toast_info(\"Plugin counter: \" + next);\n}\n\nfn on_action(action, arg, ctx) {\n    if action == \"inc\" {\n        on_ping(ctx);\n    }\n}\n",
                )
                .map_err(|e| format!("write init.rhai: {e}"))?;
                fs::write(
                    dir.join("widgets/panel.iney"),
                    "col(w_full, p = 10px, gap = 8px)\n    text(@state.status, size = 12.5px, semibold, color = $text)\n    button(\"Increment\", variant = primary, w_full, @click = \"inc\")\n",
                )
                .map_err(|e| format!("write panel.iney: {e}"))?;
            }
            StarterTemplate::Skin => {
                fs::write(
                    dir.join("plugin.toml"),
                    format!(
                        "[plugin]\nid = \"{clean_id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"You\"\ndescription = \"Custom GPU-backed UI theme & surface skin.\"\ncategory = \"theme\"\nicon = \"Sun\"\nskin = \"skin.toml\"\ndefault_enabled = true\n"
                    ),
                )
                .map_err(|e| format!("write plugin.toml: {e}"))?;
                fs::write(
                    dir.join("skin.toml"),
                    format!(
                        "[skin]\nid = \"{clean_id}\"\nname = \"{name}\"\n\n[tokens.dark]\naccent = \"oklch(0.74, 0.18, 310.0)\"\naccent_hover = \"oklch(0.80, 0.18, 310.0)\"\n\n[surfaces.dark.modal]\nbackdrop_blur = 22.0\nradius = 16.0\nborder_color = \"rgba(255, 220, 255, 0.30)\"\n"
                    ),
                )
                .map_err(|e| format!("write skin.toml: {e}"))?;
            }
            StarterTemplate::IconPack => {
                fs::write(
                    dir.join("plugin.toml"),
                    format!(
                        "[plugin]\nid = \"{clean_id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"You\"\ndescription = \"Custom SVG vector icon pack.\"\ncategory = \"icons\"\nicon = \"Image\"\nicons = \"icons.toml\"\ndefault_enabled = true\n"
                    ),
                )
                .map_err(|e| format!("write plugin.toml: {e}"))?;
                fs::write(
                    dir.join("icons.toml"),
                    format!(
                        "[pack]\nname = \"{name}\"\nview_box = 24.0\nstroke_width = 1.9\n\n[icons]\nFolder = \"M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z\"\n"
                    ),
                )
                .map_err(|e| format!("write icons.toml: {e}"))?;
            }
            StarterTemplate::LspLanguage => {
                fs::write(
                    dir.join("plugin.toml"),
                    format!(
                        "[plugin]\nid = \"{clean_id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"You\"\ndescription = \"Connects a stdio JSON-RPC language server.\"\ncategory = \"language\"\nicon = \"Code\"\ndefault_enabled = true\n\n[permissions]\nexec_lsp = true\n\n[[lsp]]\nid = \"{clean_id}-lsp\"\ncommand = \"rust-analyzer\"\nargs = []\nlanguages = [\"rust\"]\nextensions = [\"rs\"]\nroot_markers = [\"Cargo.toml\"]\n"
                    ),
                )
                .map_err(|e| format!("write plugin.toml: {e}"))?;
            }
            StarterTemplate::LocalePack => {
                fs::create_dir_all(dir.join("locales"))
                    .map_err(|e| format!("mkdir locales: {e}"))?;
                fs::write(
                    dir.join("plugin.toml"),
                    format!(
                        "[plugin]\nid = \"{clean_id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"You\"\ndescription = \"Custom UI translation pack.\"\ncategory = \"locale\"\nicon = \"Globe\"\ndefault_enabled = true\n\n[[locales]]\nlocale = \"fr\"\nlabel = \"Français\"\nfile = \"locales/fr.json\"\n"
                    ),
                )
                .map_err(|e| format!("write plugin.toml: {e}"))?;
                fs::write(
                    dir.join("locales/fr.json"),
                    "{\n  \"settings\": { \"title\": \"Paramètres\" },\n  \"sidebar\": { \"explorer\": \"EXPLORATEUR\" }\n}\n",
                )
                .map_err(|e| format!("write fr.json: {e}"))?;
            }
        }

        self.inner.borrow_mut().saved_enabled.insert(clean_id, true);
        self.reload_all();
        Ok(dir)
    }

    /// Lists all discovered plugins (reactively tracking `self.revision`).
    #[must_use]
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let _ = self.revision.get();
        self.inner
            .borrow()
            .plugins
            .iter()
            .map(|p| PluginInfo {
                manifest: p.manifest.clone(),
                root_dir: p.root_dir.clone(),
                source: p.source,
                enabled: p.enabled,
                error: p.error.clone(),
                state: p.state.clone(),
            })
            .collect()
    }

    /// Returns the reactive `Signal<PluginValue>` for setting `key` on plugin `plugin_id`.
    #[must_use]
    pub fn setting_signal(&self, plugin_id: &str, key: &str) -> Option<Signal<PluginValue>> {
        self.inner
            .borrow()
            .plugins
            .iter()
            .find(|p| p.manifest.id == plugin_id)
            .and_then(|p| p.settings.get(key).copied())
    }

    /// Returns all setting schemas for plugin `plugin_id`.
    #[must_use]
    pub fn setting_schemas(&self, plugin_id: &str) -> Vec<SettingSchema> {
        self.inner
            .borrow()
            .plugins
            .iter()
            .find(|p| p.manifest.id == plugin_id)
            .map(|p| p.manifest.settings.clone())
            .unwrap_or_default()
    }

    /// Returns all enabled plugins' custom sidebar panels (`(plugin_id, contribution)`).
    #[must_use]
    pub fn active_sidebar_panels(&self) -> Vec<(String, SidebarPanelContribution)> {
        let _ = self.revision.get();
        let inner = self.inner.borrow();
        let mut out = Vec::new();
        for p in &inner.plugins {
            if p.enabled.get() {
                for panel in &p.manifest.sidebar_panels {
                    out.push((p.manifest.id.clone(), panel.clone()));
                }
            }
        }
        out
    }

    /// Returns all enabled plugins' Status Bar widgets (`(plugin_id, contribution, state_store)`).
    #[must_use]
    pub fn active_status_items(&self) -> Vec<(String, StatusItemContribution, PluginStateStore)> {
        let _ = self.revision.get();
        let inner = self.inner.borrow();
        let mut out = Vec::new();
        for p in &inner.plugins {
            if p.enabled.get() {
                for item in &p.manifest.status_items {
                    out.push((p.manifest.id.clone(), item.clone(), p.state.clone()));
                }
            }
        }
        out
    }

    /// Returns all enabled plugins' Command Palette commands.
    #[must_use]
    pub fn active_commands(&self) -> Vec<(String, CommandContribution)> {
        let _ = self.revision.get();
        let inner = self.inner.borrow();
        let mut out = Vec::new();
        for p in &inner.plugins {
            if p.enabled.get() {
                for cmd in &p.manifest.commands {
                    out.push((p.manifest.id.clone(), cmd.clone()));
                }
            }
        }
        out
    }

    /// Returns all enabled plugins' context menu items for `target`.
    #[must_use]
    pub fn active_context_menus(
        &self,
        target: ContextMenuTarget,
    ) -> Vec<(String, ContextMenuContribution)> {
        let _ = self.revision.get();
        let inner = self.inner.borrow();
        let mut out = Vec::new();
        for p in &inner.plugins {
            if p.enabled.get() {
                for item in &p.manifest.context_menus {
                    if item.target == target {
                        out.push((p.manifest.id.clone(), item.clone()));
                    }
                }
            }
        }
        out
    }

    /// Returns `(locale_code, display_label)` contributed by currently enabled Locale Pack plugins.
    #[must_use]
    pub fn active_extra_locales(&self) -> Vec<(String, String)> {
        let _ = self.revision.get();
        let inner = self.inner.borrow();
        let mut out = Vec::new();
        for p in &inner.plugins {
            if p.enabled.get() {
                for (loc, lbl, _) in &p.locale_bundles {
                    out.push((loc.clone(), lbl.clone()));
                }
            }
        }
        out
    }

    /// Renders a plugin's runtime `.iney` sidebar panel as a native `View`.
    #[must_use]
    pub fn render_sidebar_panel(
        &self,
        plugin_id: &str,
        panel_id: &str,
        theme: Theme,
        on_action: &ActionDispatcher,
    ) -> Option<View> {
        let (tpl, state) = {
            let inner = self.inner.borrow();
            let p = inner.plugins.iter().find(|p| p.manifest.id == plugin_id)?;
            if !p.enabled.get_untracked() {
                return None;
            }
            (p.panels.get(panel_id)?.clone(), p.state.clone())
        };
        Some(tpl.mount(theme, &state, on_action, &BTreeMap::new()))
    }

    /// Invokes a plugin command or context-menu Rhai handler and applies its state updates.
    pub fn invoke_command(
        &self,
        plugin_id: &str,
        handler: &str,
        base_ctx: ScriptContext,
    ) -> Result<ScriptEffects, String> {
        let (script, ctx) = {
            let inner = self.inner.borrow();
            let p = inner
                .plugins
                .iter()
                .find(|p| p.manifest.id == plugin_id)
                .ok_or_else(|| format!("plugin `{plugin_id}` not found"))?;
            let sc = p
                .script
                .clone()
                .ok_or_else(|| format!("plugin `{plugin_id}` has no Rhai script"))?;
            (sc, build_plugin_ctx(p, base_ctx))
        };
        let eff = script.call_command(handler, &ctx)?;
        self.apply_state_updates(plugin_id, &eff.state_updates);
        Ok(eff)
    }

    /// Invokes a runtime `.iney` `@click` action on plugin `plugin_id`.
    pub fn invoke_action(
        &self,
        plugin_id: &str,
        action: &str,
        arg: &str,
        base_ctx: ScriptContext,
    ) -> Result<ScriptEffects, String> {
        let (script, ctx) = {
            let inner = self.inner.borrow();
            let p = inner
                .plugins
                .iter()
                .find(|p| p.manifest.id == plugin_id)
                .ok_or_else(|| format!("plugin `{plugin_id}` not found"))?;
            let sc = p
                .script
                .clone()
                .ok_or_else(|| format!("plugin `{plugin_id}` has no Rhai script"))?;
            (sc, build_plugin_ctx(p, base_ctx))
        };
        let eff = script.call_action(action, arg, &ctx)?;
        self.apply_state_updates(plugin_id, &eff.state_updates);
        Ok(eff)
    }

    /// Runs `on_before_save` hooks across all enabled Rhai plugins in order.
    #[must_use]
    pub fn run_before_save_hooks(
        &self,
        initial_text: &str,
        path: &str,
        base_ctx: &ScriptContext,
    ) -> (String, Vec<ScriptEffects>) {
        let candidates: Vec<(String, RhaiScript, ScriptContext)> = {
            let inner = self.inner.borrow();
            inner
                .plugins
                .iter()
                .filter(|p| p.enabled.get_untracked())
                .filter_map(|p| {
                    let sc = p.script.as_ref()?;
                    sc.has_fn("on_before_save").then(|| {
                        (
                            p.manifest.id.clone(),
                            sc.clone(),
                            build_plugin_ctx(p, base_ctx.clone()),
                        )
                    })
                })
                .collect()
        };
        let mut text = initial_text.to_owned();
        let mut all_effects = Vec::new();
        for (pid, sc, ctx) in candidates {
            if let Ok((maybe_next, eff)) = sc.call_on_before_save(&text, path, &ctx) {
                self.apply_state_updates(&pid, &eff.state_updates);
                if let Some(next) = maybe_next {
                    text = next;
                }
                all_effects.push(eff);
            }
        }
        (text, all_effects)
    }

    /// Runs `on_after_save` hooks across all enabled Rhai plugins after a file is saved to disk.
    #[must_use]
    pub fn run_after_save_hooks(
        &self,
        saved_text: &str,
        path: &str,
        base_ctx: &ScriptContext,
    ) -> Vec<ScriptEffects> {
        let candidates: Vec<(String, RhaiScript, ScriptContext)> = {
            let inner = self.inner.borrow();
            inner
                .plugins
                .iter()
                .filter(|p| p.enabled.get_untracked())
                .filter_map(|p| {
                    let sc = p.script.as_ref()?;
                    sc.has_fn("on_after_save").then(|| {
                        (
                            p.manifest.id.clone(),
                            sc.clone(),
                            build_plugin_ctx(p, base_ctx.clone()),
                        )
                    })
                })
                .collect()
        };
        let mut all_effects = Vec::new();
        for (pid, sc, ctx) in candidates {
            if let Ok(eff) = sc.call_on_after_save(saved_text, path, &ctx) {
                self.apply_state_updates(&pid, &eff.state_updates);
                all_effects.push(eff);
            }
        }
        all_effects
    }

    /// Runs `on_analyze` hooks across all enabled Rhai plugins.
    #[must_use]
    pub fn run_analyze_hooks(
        &self,
        text: &str,
        lang: &str,
        base_ctx: &ScriptContext,
    ) -> Vec<(String, ScriptDiagnostic)> {
        let candidates: Vec<(String, RhaiScript, ScriptContext)> = {
            let inner = self.inner.borrow();
            inner
                .plugins
                .iter()
                .filter(|p| p.enabled.get_untracked())
                .filter_map(|p| {
                    let sc = p.script.as_ref()?;
                    sc.has_fn("on_analyze").then(|| {
                        (
                            p.manifest.id.clone(),
                            sc.clone(),
                            build_plugin_ctx(p, base_ctx.clone()),
                        )
                    })
                })
                .collect()
        };
        let mut out = Vec::new();
        for (pid, sc, ctx) in candidates {
            if let Ok(diags) = sc.call_on_analyze(text, lang, &ctx) {
                for d in diags {
                    out.push((pid.clone(), d));
                }
            }
        }
        out
    }
}

fn build_plugin_ctx(p: &LoadedPlugin, mut base: ScriptContext) -> ScriptContext {
    base.plugin_id.clone_from(&p.manifest.id);
    base.state = p.state.snapshot();
    base.settings = p
        .settings
        .iter()
        .map(|(k, s)| (k.clone(), s.get_untracked()))
        .collect();
    base
}

fn load_plugin_dir(
    dir: &Path,
    source: PluginSource,
    owner_scope: ScopeId,
    saved_enabled: &mut HashMap<String, bool>,
    saved_settings: &mut HashMap<(String, String), PluginValue>,
) -> Option<LoadedPlugin> {
    let manifest_raw = fs::read_to_string(dir.join("plugin.toml")).ok()?;
    let manifest = match PluginManifest::parse(&manifest_raw) {
        Ok(m) => m,
        Err(err) => {
            let fallback_id = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("invalid-plugin")
                .to_owned();
            return Some(LoadedPlugin {
                manifest: PluginManifest {
                    id: fallback_id.clone(),
                    name: fallback_id,
                    version: String::from("0.0.0"),
                    author: String::new(),
                    description: String::from("Invalid plugin.toml manifest"),
                    category: crate::manifest::PluginCategory::Tool,
                    icon: String::from("WarningTriangle"),
                    default_enabled: false,
                    permissions: crate::manifest::PluginPermissions::default(),
                    entry_script: None,
                    skin_file: None,
                    icons_file: None,
                    locales: Vec::new(),
                    lsp_servers: Vec::new(),
                    settings: Vec::new(),
                    commands: Vec::new(),
                    context_menus: Vec::new(),
                    sidebar_panels: Vec::new(),
                    status_items: Vec::new(),
                    widget_overrides: Vec::new(),
                },
                root_dir: dir.to_path_buf(),
                source,
                enabled: create_signal(false),
                error: Some(err),
                skin: None,
                icons: None,
                script: None,
                panels: HashMap::new(),
                widget_templates: Vec::new(),
                locale_bundles: Vec::new(),
                state: PluginStateStore::new_in_scope(owner_scope),
                settings: HashMap::new(),
            });
        }
    };

    let mut errors = Vec::new();
    let is_enabled = saved_enabled
        .get(&manifest.id)
        .copied()
        .unwrap_or(manifest.default_enabled);

    let skin = manifest.skin_file.as_deref().and_then(|rel| {
        match safe_plugin_path(dir, rel)
            .and_then(|p| fs::read_to_string(&p).map_err(|e| format!("read {rel}: {e}")))
            .and_then(|s| parse_skin_toml(&manifest.id, &manifest.name, &s))
        {
            Ok(sk) => Some(sk),
            Err(e) => {
                errors.push(e);
                None
            }
        }
    });

    let icons = manifest.icons_file.as_deref().and_then(|rel| {
        match safe_plugin_path(dir, rel)
            .and_then(|p| fs::read_to_string(&p).map_err(|e| format!("read {rel}: {e}")))
            .and_then(|s| parse_icons_toml(&manifest.name, &s))
        {
            Ok(ic) => Some(ic),
            Err(e) => {
                errors.push(e);
                None
            }
        }
    });

    let script = manifest.entry_script.as_deref().and_then(|rel| {
        match safe_plugin_path(dir, rel)
            .and_then(|p| fs::read_to_string(&p).map_err(|e| format!("read {rel}: {e}")))
            .and_then(|s| RhaiScript::compile(&s))
        {
            Ok(sc) => Some(sc),
            Err(e) => {
                errors.push(e);
                None
            }
        }
    });

    let mut panels = HashMap::new();
    for panel in &manifest.sidebar_panels {
        match safe_plugin_path(dir, &panel.template)
            .and_then(|p| {
                fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", panel.template))
            })
            .and_then(|s| RuntimeTemplate::parse(&s))
        {
            Ok(tpl) => {
                panels.insert(panel.id.clone(), tpl);
            }
            Err(e) => errors.push(e),
        }
    }

    let mut widget_templates = Vec::new();
    for wo in &manifest.widget_overrides {
        match safe_plugin_path(dir, &wo.template)
            .and_then(|p| fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", wo.template)))
            .and_then(|s| RuntimeTemplate::parse(&s))
        {
            Ok(tpl) => widget_templates.push((wo.slot.clone(), tpl)),
            Err(e) => errors.push(e),
        }
    }

    let mut locale_bundles = Vec::new();
    for lc in &manifest.locales {
        match safe_plugin_path(dir, &lc.file)
            .and_then(|p| fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", lc.file)))
        {
            Ok(json) => locale_bundles.push((lc.locale.clone(), lc.label.clone(), json)),
            Err(e) => errors.push(e),
        }
    }

    let mut settings = HashMap::new();
    for schema in &manifest.settings {
        let initial = saved_settings
            .get(&(manifest.id.clone(), schema.key.clone()))
            .cloned()
            .unwrap_or_else(|| schema.default.clone());
        settings.insert(schema.key.clone(), create_signal(initial));
    }

    Some(LoadedPlugin {
        manifest,
        root_dir: dir.to_path_buf(),
        source,
        enabled: create_signal(is_enabled),
        error: (!errors.is_empty()).then(|| errors.join("; ")),
        skin,
        icons,
        script,
        panels,
        widget_templates,
        locale_bundles,
        state: PluginStateStore::new_in_scope(owner_scope),
        settings,
    })
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read_dir {}: {e}", src.display()))?;
    for entry in entries.filter_map(Result::ok) {
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let ty = entry
            .file_type()
            .map_err(|e| format!("file_type {}: {e}", src_path.display()))?;
        if ty.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if ty.is_file() {
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!("copy {} -> {}: {e}", src_path.display(), dst_path.display())
            })?;
        }
    }
    Ok(())
}
