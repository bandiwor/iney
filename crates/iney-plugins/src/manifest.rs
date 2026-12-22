//! Plugin manifest (`plugin.toml`), skin (`skin.toml`), and icon pack (`icons.toml`) parsers.

use std::path::Path;

use iney_math::Color;
use iney_ui::{
    Icon, IconRegistry, SurfaceRecipe, SurfaceRole, SvgIcon, ThemeTokenOverrides, UiSkin,
};

use crate::toml_lite::{TomlValue, parse_toml};
use crate::value::PluginValue;

/// High-level plugin category used for filtering in the Extensions Manager.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PluginCategory {
    Theme,
    Icons,
    Language,
    Locale,
    #[default]
    Tool,
}

impl PluginCategory {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "theme" | "skin" | "appearance" => Self::Theme,
            "icons" | "icon" | "icon-pack" => Self::Icons,
            "language" | "lsp" | "lang" => Self::Language,
            "locale" | "i18n" | "translation" => Self::Locale,
            _ => Self::Tool,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Icons => "icons",
            Self::Language => "language",
            Self::Locale => "locale",
            Self::Tool => "tool",
        }
    }
}

/// Capabilities explicitly requested by a plugin (displayed in the Extensions Manager).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPermissions {
    pub fs_read: bool,
    pub fs_write: bool,
    pub exec_lsp: bool,
    pub ui_override: bool,
    pub network: bool,
}

/// One typed setting declared by a plugin in `[[settings]]` and auto-rendered in Extensions / Settings.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingKind {
    Bool,
    Number { min: f64, max: f64, step: f64 },
    Text,
    Choice(Vec<String>),
}

/// Declarative plugin setting schema.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingSchema {
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: SettingKind,
    pub default: PluginValue,
}

/// Locale translation pack contributed by a plugin (`[[locales]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleContribution {
    pub locale: String,
    pub label: String,
    pub file: String,
}

/// Stdio JSON-RPC Language Server configuration declared by a plugin (`[languages.lsp]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerSpec {
    pub id: String,
    pub command: String,
    pub args: Vec<String>,
    pub language_ids: Vec<String>,
    pub extensions: Vec<String>,
    pub root_markers: Vec<String>,
}

/// Command Palette command contributed by a plugin (`[[commands]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
    pub category: String,
    pub shortcut: Option<String>,
    pub handler: String,
}

/// Context menu target slot where a plugin can append custom items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuTarget {
    File,
    Folder,
    Editor,
    Tab,
}

impl ContextMenuTarget {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "file" => Some(Self::File),
            "folder" | "dir" | "directory" => Some(Self::Folder),
            "editor" | "code" => Some(Self::Editor),
            "tab" => Some(Self::Tab),
            _ => None,
        }
    }
}

/// Custom right-click context menu item contributed by a plugin (`[[context_menus]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuContribution {
    pub target: ContextMenuTarget,
    pub label: String,
    pub icon: Option<String>,
    pub handler: String,
}

/// Custom sidebar panel rendered via runtime `.iney` (`[[sidebar_panels]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarPanelContribution {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub template: String,
}

/// Custom Status Bar widget contributed by a plugin (`[[status_items]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusItemContribution {
    pub id: String,
    pub state_key: String,
    pub fallback_text: String,
    pub tooltip: String,
    pub icon: Option<String>,
    pub command: Option<String>,
}

/// Structural override of a standard `iney-ui` widget slot via runtime `.iney` (`[[widget_overrides]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetOverrideContribution {
    pub slot: String,
    pub template: String,
}

/// Complete parsed `plugin.toml` manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub category: PluginCategory,
    pub icon: String,
    pub default_enabled: bool,
    pub permissions: PluginPermissions,
    pub entry_script: Option<String>,
    pub skin_file: Option<String>,
    pub icons_file: Option<String>,
    pub locales: Vec<LocaleContribution>,
    pub lsp_servers: Vec<LspServerSpec>,
    pub settings: Vec<SettingSchema>,
    pub commands: Vec<CommandContribution>,
    pub context_menus: Vec<ContextMenuContribution>,
    pub sidebar_panels: Vec<SidebarPanelContribution>,
    pub status_items: Vec<StatusItemContribution>,
    pub widget_overrides: Vec<WidgetOverrideContribution>,
}

impl PluginManifest {
    /// Parses a `plugin.toml` string into a validated [`PluginManifest`].
    pub fn parse(src: &str) -> Result<Self, String> {
        let root = parse_toml(src)?;
        let plugin = root.get("plugin").unwrap_or(&root);

        let id = plugin
            .get("id")
            .and_then(TomlValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("plugin.toml missing required `plugin.id`")?
            .to_owned();
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(format!("invalid plugin id `{id}`"));
        }

        let name = plugin
            .get("name")
            .and_then(TomlValue::as_str)
            .unwrap_or(&id)
            .to_owned();
        let version = plugin
            .get("version")
            .and_then(TomlValue::as_str)
            .unwrap_or("0.1.0")
            .to_owned();
        let author = plugin
            .get("author")
            .and_then(TomlValue::as_str)
            .unwrap_or("Community")
            .to_owned();
        let description = plugin
            .get("description")
            .and_then(TomlValue::as_str)
            .unwrap_or("")
            .to_owned();
        let category = plugin
            .get("category")
            .and_then(TomlValue::as_str)
            .map_or(PluginCategory::Tool, PluginCategory::parse);
        let icon = plugin
            .get("icon")
            .and_then(TomlValue::as_str)
            .unwrap_or("Puzzle")
            .to_owned();
        let default_enabled = plugin
            .get("default_enabled")
            .and_then(TomlValue::as_bool)
            .unwrap_or(false);

        let entry_script = plugin
            .get("script")
            .or_else(|| plugin.get("entry"))
            .and_then(TomlValue::as_str)
            .map(str::to_owned);
        let skin_file = plugin
            .get("skin")
            .and_then(TomlValue::as_str)
            .map(str::to_owned);
        let icons_file = plugin
            .get("icons")
            .and_then(TomlValue::as_str)
            .map(str::to_owned);

        let perms_tbl = root.get("permissions");
        let permissions = PluginPermissions {
            fs_read: perms_tbl
                .and_then(|p| p.get("fs_read"))
                .and_then(TomlValue::as_bool)
                .unwrap_or(false),
            fs_write: perms_tbl
                .and_then(|p| p.get("fs_write"))
                .and_then(TomlValue::as_bool)
                .unwrap_or(false),
            exec_lsp: perms_tbl
                .and_then(|p| p.get("exec_lsp"))
                .and_then(TomlValue::as_bool)
                .unwrap_or(false),
            ui_override: perms_tbl
                .and_then(|p| p.get("ui_override"))
                .and_then(TomlValue::as_bool)
                .unwrap_or(false),
            network: perms_tbl
                .and_then(|p| p.get("network"))
                .and_then(TomlValue::as_bool)
                .unwrap_or(false),
        };

        let mut locales = Vec::new();
        if let Some(arr) = root.get("locales").and_then(TomlValue::as_array) {
            for item in arr {
                if let (Some(loc), Some(file)) = (
                    item.get("locale").and_then(TomlValue::as_str),
                    item.get("file").and_then(TomlValue::as_str),
                ) {
                    let label = item
                        .get("label")
                        .and_then(TomlValue::as_str)
                        .unwrap_or(loc)
                        .to_owned();
                    locales.push(LocaleContribution {
                        locale: loc.to_owned(),
                        label,
                        file: file.to_owned(),
                    });
                }
            }
        }

        let mut lsp_servers = Vec::new();
        if let Some(arr) = root.get("lsp").and_then(TomlValue::as_array) {
            for item in arr {
                let Some(cmd) = item.get("command").and_then(TomlValue::as_str) else {
                    continue;
                };
                let srv_id = item
                    .get("id")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(cmd)
                    .to_owned();
                let args = str_array(item.get("args"));
                let language_ids = str_array(item.get("languages"));
                let extensions = str_array(item.get("extensions"))
                    .into_iter()
                    .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                    .collect();
                let root_markers = str_array(item.get("root_markers"));
                lsp_servers.push(LspServerSpec {
                    id: srv_id,
                    command: cmd.to_owned(),
                    args,
                    language_ids,
                    extensions,
                    root_markers,
                });
            }
        }

        let mut settings = Vec::new();
        if let Some(arr) = root.get("settings").and_then(TomlValue::as_array) {
            for item in arr {
                let Some(key) = item.get("key").and_then(TomlValue::as_str) else {
                    continue;
                };
                let label = item
                    .get("label")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(key)
                    .to_owned();
                let description = item
                    .get("description")
                    .and_then(TomlValue::as_str)
                    .unwrap_or("")
                    .to_owned();
                let type_str = item
                    .get("type")
                    .and_then(TomlValue::as_str)
                    .unwrap_or("bool");
                let kind = match type_str {
                    "number" | "float" | "int" => SettingKind::Number {
                        min: item.get("min").and_then(TomlValue::as_f64).unwrap_or(0.0),
                        max: item.get("max").and_then(TomlValue::as_f64).unwrap_or(100.0),
                        step: item.get("step").and_then(TomlValue::as_f64).unwrap_or(1.0),
                    },
                    "text" | "string" => SettingKind::Text,
                    "choice" | "enum" => SettingKind::Choice(str_array(item.get("options"))),
                    _ => SettingKind::Bool,
                };
                let default = item.get("default").map_or_else(
                    || match &kind {
                        SettingKind::Bool => PluginValue::Bool(false),
                        SettingKind::Number { min, .. } => PluginValue::Float(*min),
                        SettingKind::Text => PluginValue::Str(String::new()),
                        SettingKind::Choice(opts) => {
                            PluginValue::Str(opts.first().cloned().unwrap_or_default())
                        }
                    },
                    PluginValue::from_toml,
                );
                settings.push(SettingSchema {
                    key: key.to_owned(),
                    label,
                    description,
                    kind,
                    default,
                });
            }
        }

        let mut commands = Vec::new();
        if let Some(arr) = root.get("commands").and_then(TomlValue::as_array) {
            for item in arr {
                let Some(cmd_id) = item.get("id").and_then(TomlValue::as_str) else {
                    continue;
                };
                let title = item
                    .get("title")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(cmd_id)
                    .to_owned();
                let category = item
                    .get("category")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(&name)
                    .to_owned();
                let shortcut = item
                    .get("shortcut")
                    .and_then(TomlValue::as_str)
                    .map(str::to_owned);
                let handler = item
                    .get("handler")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(cmd_id)
                    .to_owned();
                commands.push(CommandContribution {
                    id: cmd_id.to_owned(),
                    title,
                    category,
                    shortcut,
                    handler,
                });
            }
        }

        let mut context_menus = Vec::new();
        if let Some(arr) = root.get("context_menus").and_then(TomlValue::as_array) {
            for item in arr {
                let Some(target) = item
                    .get("target")
                    .and_then(TomlValue::as_str)
                    .and_then(ContextMenuTarget::parse)
                else {
                    continue;
                };
                let Some(label) = item.get("label").and_then(TomlValue::as_str) else {
                    continue;
                };
                let Some(handler) = item.get("handler").and_then(TomlValue::as_str) else {
                    continue;
                };
                let icon = item
                    .get("icon")
                    .and_then(TomlValue::as_str)
                    .map(str::to_owned);
                context_menus.push(ContextMenuContribution {
                    target,
                    label: label.to_owned(),
                    icon,
                    handler: handler.to_owned(),
                });
            }
        }

        let mut sidebar_panels = Vec::new();
        if let Some(arr) = root.get("sidebar_panels").and_then(TomlValue::as_array) {
            for item in arr {
                let (Some(pid), Some(template)) = (
                    item.get("id").and_then(TomlValue::as_str),
                    item.get("template").and_then(TomlValue::as_str),
                ) else {
                    continue;
                };
                let title = item
                    .get("title")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(pid)
                    .to_owned();
                let p_icon = item
                    .get("icon")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(&icon)
                    .to_owned();
                sidebar_panels.push(SidebarPanelContribution {
                    id: pid.to_owned(),
                    title,
                    icon: p_icon,
                    template: template.to_owned(),
                });
            }
        }

        let mut status_items = Vec::new();
        if let Some(arr) = root.get("status_items").and_then(TomlValue::as_array) {
            for item in arr {
                let Some(sid) = item.get("id").and_then(TomlValue::as_str) else {
                    continue;
                };
                let state_key = item
                    .get("state_key")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(sid)
                    .to_owned();
                let fallback_text = item
                    .get("text")
                    .and_then(TomlValue::as_str)
                    .unwrap_or("")
                    .to_owned();
                let tooltip = item
                    .get("tooltip")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(&name)
                    .to_owned();
                let s_icon = item
                    .get("icon")
                    .and_then(TomlValue::as_str)
                    .map(str::to_owned);
                let command = item
                    .get("command")
                    .and_then(TomlValue::as_str)
                    .map(str::to_owned);
                status_items.push(StatusItemContribution {
                    id: sid.to_owned(),
                    state_key,
                    fallback_text,
                    tooltip,
                    icon: s_icon,
                    command,
                });
            }
        }

        let mut widget_overrides = Vec::new();
        if let Some(arr) = root.get("widget_overrides").and_then(TomlValue::as_array) {
            for item in arr {
                let (Some(slot), Some(template)) = (
                    item.get("slot").and_then(TomlValue::as_str),
                    item.get("template").and_then(TomlValue::as_str),
                ) else {
                    continue;
                };
                widget_overrides.push(WidgetOverrideContribution {
                    slot: slot.to_owned(),
                    template: template.to_owned(),
                });
            }
        }

        Ok(Self {
            id,
            name,
            version,
            author,
            description,
            category,
            icon,
            default_enabled,
            permissions,
            entry_script,
            skin_file,
            icons_file,
            locales,
            lsp_servers,
            settings,
            commands,
            context_menus,
            sidebar_panels,
            status_items,
            widget_overrides,
        })
    }

    /// Resolves this plugin's icon string into a built-in [`Icon`] fallback.
    #[must_use]
    pub fn icon_kind(&self) -> Icon {
        Icon::from_name(&self.icon).unwrap_or(Icon::Puzzle)
    }

    /// Returns capability badge labels shown in the Extensions Manager.
    #[must_use]
    pub fn capability_badges(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.skin_file.is_some() {
            out.push("Skin");
        }
        if !self.widget_overrides.is_empty() {
            out.push("Widgets");
        }
        if self.icons_file.is_some() {
            out.push("Icons");
        }
        if !self.locales.is_empty() {
            out.push("Locale");
        }
        if !self.lsp_servers.is_empty() {
            out.push("LSP");
        }
        if self.entry_script.is_some() {
            out.push("Rhai");
        }
        if !self.sidebar_panels.is_empty() || !self.status_items.is_empty() {
            out.push("UI");
        }
        out
    }
}

fn str_array(val: Option<&TomlValue>) -> Vec<String> {
    val.and_then(TomlValue::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Safely joins a relative manifest path inside `plugin_root`, rejecting `..` traversal or
/// absolute escapes.
pub fn safe_plugin_path(plugin_root: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("plugin path `{rel}` escapes plugin directory"));
    }
    Ok(plugin_root.join(p))
}

/// Parses CSS/TOML color syntax: `#RGB`, `#RRGGBB`, `#RRGGBBAA`, `rgba(r,g,b,a)`, `oklch(l,c,h[,a])`.
#[must_use]
pub fn parse_color(raw: &str) -> Option<Color> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Color::from_rgb8(r, g, b))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Color::from_rgb8(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Color::from_rgba8(r, g, b, a))
            }
            _ => None,
        };
    }
    if let Some(inner) = trimmed
        .strip_prefix("rgba(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let nums: Vec<f32> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<f32>().ok())
            .collect();
        if nums.len() == 4 {
            let (r, g, b) = if nums[0] > 1.0 || nums[1] > 1.0 || nums[2] > 1.0 {
                (nums[0] / 255.0, nums[1] / 255.0, nums[2] / 255.0)
            } else {
                (nums[0], nums[1], nums[2])
            };
            return Some(Color::from_srgb(r, g, b, nums[3].clamp(0.0, 1.0)));
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("oklch(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let nums: Vec<f32> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<f32>().ok())
            .collect();
        if nums.len() == 3 {
            return Some(Color::oklch(nums[0], nums[1], nums[2]));
        }
        if nums.len() == 4 {
            return Some(
                Color::oklch(nums[0], nums[1], nums[2]).with_alpha(nums[3].clamp(0.0, 1.0)),
            );
        }
    }
    None
}

/// Parses a `skin.toml` file into a GPU-native [`UiSkin`].
pub fn parse_skin_toml(default_id: &str, default_name: &str, src: &str) -> Result<UiSkin, String> {
    let root = parse_toml(src)?;
    let id = root
        .get_path("skin.id")
        .and_then(TomlValue::as_str)
        .unwrap_or(default_id)
        .to_owned();
    let name = root
        .get_path("skin.name")
        .and_then(TomlValue::as_str)
        .unwrap_or(default_name)
        .to_owned();
    let description = root
        .get_path("skin.description")
        .and_then(TomlValue::as_str)
        .unwrap_or("")
        .to_owned();

    let mut skin = UiSkin::new(id, name);
    skin.description = description;

    if let Some(t) = root.get_path("tokens.dark") {
        skin.tokens_dark = parse_token_overrides(t);
    }
    if let Some(t) = root.get_path("tokens.light") {
        skin.tokens_light = parse_token_overrides(t);
    }
    if let Some(tbl) = root.get_path("surfaces.dark").and_then(TomlValue::as_table) {
        for (role_key, val) in tbl {
            if let Some(role) = SurfaceRole::parse(role_key) {
                skin.surfaces_dark.insert(role, parse_surface_recipe(val));
            }
        }
    }
    if let Some(tbl) = root
        .get_path("surfaces.light")
        .and_then(TomlValue::as_table)
    {
        for (role_key, val) in tbl {
            if let Some(role) = SurfaceRole::parse(role_key) {
                skin.surfaces_light.insert(role, parse_surface_recipe(val));
            }
        }
    }
    Ok(skin)
}

fn parse_token_overrides(v: &TomlValue) -> ThemeTokenOverrides {
    let col = |k: &str| v.get(k).and_then(TomlValue::as_str).and_then(parse_color);
    let flt = |k: &str| v.get(k).and_then(TomlValue::as_f64).map(|x| x as f32);
    ThemeTokenOverrides {
        bg: col("bg"),
        surface: col("surface"),
        surface_elevated: col("surface_elevated"),
        surface_hover: col("surface_hover"),
        surface_active: col("surface_active"),
        border: col("border"),
        border_subtle: col("border_subtle"),
        text: col("text"),
        text_muted: col("text_muted"),
        accent: col("accent"),
        accent_hover: col("accent_hover"),
        accent_fg: col("accent_fg"),
        focus_ring: col("focus_ring"),
        danger: col("danger"),
        danger_fg: col("danger_fg"),
        success: col("success"),
        success_fg: col("success_fg"),
        warning: col("warning"),
        scrim: col("scrim"),
        radius_sm: flt("radius_sm"),
        radius_md: flt("radius_md"),
        radius_lg: flt("radius_lg"),
    }
}

fn parse_surface_recipe(v: &TomlValue) -> SurfaceRecipe {
    let col = |k: &str| v.get(k).and_then(TomlValue::as_str).and_then(parse_color);
    let flt = |k: &str| v.get(k).and_then(TomlValue::as_f64).map(|x| x as f32);
    SurfaceRecipe {
        bg: col("bg"),
        hover_bg: col("hover_bg"),
        active_bg: col("active_bg"),
        gradient_top: col("gradient_top"),
        gradient_bottom: col("gradient_bottom"),
        backdrop_blur: flt("backdrop_blur").unwrap_or(0.0),
        backdrop_tint: col("backdrop_tint"),
        border_width: flt("border_width"),
        border_color: col("border_color"),
        radius: flt("radius"),
        shadow_blur: flt("shadow_blur"),
        shadow_offset_y: flt("shadow_offset_y"),
        shadow_color: col("shadow_color"),
    }
}

/// Parses an `icons.toml` vector icon pack into an [`IconRegistry`].
pub fn parse_icons_toml(default_pack_name: &str, src: &str) -> Result<IconRegistry, String> {
    let root = parse_toml(src)?;
    let mut reg = IconRegistry::new();
    reg.pack_name = Some(
        root.get_path("pack.name")
            .and_then(TomlValue::as_str)
            .unwrap_or(default_pack_name)
            .to_owned(),
    );
    let default_vb = root
        .get_path("pack.view_box")
        .and_then(TomlValue::as_f64)
        .unwrap_or(24.0) as f32;
    let default_sw = root
        .get_path("pack.stroke_width")
        .and_then(TomlValue::as_f64)
        .unwrap_or(1.8) as f32;

    if let Some(tbl) = root.get("icons").and_then(TomlValue::as_table) {
        for (name, val) in tbl {
            if let Some(svg) = parse_svg_entry(val, default_vb, default_sw) {
                reg.register_name(name, svg);
            }
        }
    }
    if let Some(tbl) = root.get("extensions").and_then(TomlValue::as_table) {
        for (ext, val) in tbl {
            if let Some(svg) = parse_svg_entry(val, default_vb, default_sw) {
                reg.register_extension(ext, svg);
            }
        }
    }
    if let Some(tbl) = root.get("filenames").and_then(TomlValue::as_table) {
        for (fname, val) in tbl {
            if let Some(svg) = parse_svg_entry(val, default_vb, default_sw) {
                reg.register_filename(fname, svg);
            }
        }
    }
    Ok(reg)
}

fn parse_svg_entry(v: &TomlValue, default_vb: f32, default_sw: f32) -> Option<SvgIcon> {
    if let Some(d) = v.as_str() {
        return Some(SvgIcon::stroked(default_vb, default_sw, d));
    }
    let vb = v
        .get("view_box")
        .and_then(TomlValue::as_f64)
        .map_or(default_vb, |x| x as f32);
    let sw = v
        .get("stroke_width")
        .and_then(TomlValue::as_f64)
        .map_or(default_sw, |x| x as f32);
    let fill = v.get("fill").and_then(TomlValue::as_bool).unwrap_or(false);
    if let Some(d) = v.get("path").and_then(TomlValue::as_str) {
        return Some(if fill {
            SvgIcon::filled(vb, d)
        } else {
            SvgIcon::stroked(vb, sw, d)
        });
    }
    if let Some(paths) = v.get("paths").and_then(TomlValue::as_array) {
        let mut iter = paths.iter().filter_map(TomlValue::as_str);
        let first = iter.next()?;
        let mut icon = if fill {
            SvgIcon::filled(vb, first)
        } else {
            SvgIcon::stroked(vb, sw, first)
        };
        for p in iter {
            icon = if fill {
                icon.with_fill_layer(p)
            } else {
                icon.with_stroke_layer(sw, p)
            };
        }
        return Some(icon);
    }
    None
}
