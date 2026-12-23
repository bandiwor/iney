//! Extensible GPU-backed UI skin system (`UiSkin`, `SurfaceRecipe`, `ThemeTokenOverrides`).
//!
//! Skins run at **zero scripting overhead per frame**: a theme/skin plugin registers declarative
//! recipes (OKLCH colors, translucency, gradients, Dual-Kawase `backdrop_blur`, specular borders,
//! corner radii, and shadows) once on load, and `iney-ui` + Vulkan apply them natively at full
//! refresh rate across every button, menu, modal, panel, tab, switch, and card.

use std::collections::HashMap;

use iney_core::{BackdropBlurStyle, Brush, LinearGradient, ShadowStyle, Style, View};
use iney_math::{Color, Corners, Point};
use iney_platform::ColorScheme;

use crate::theme::{Theme, ThemeTokens};

/// Semantic UI surface role that a [`UiSkin`] can customize independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceRole {
    /// Primary chrome containers (activity bar, sidebar, status bar, titlebar).
    Panel,
    /// Elevated floating cards, popovers, toolbars, and banners.
    Elevated,
    /// Top-layer modal dialogs (Settings, File Dialog, prompts, Command Palette).
    Modal,
    /// Right-click context menus and dropdown menus.
    Menu,
    /// Primary CTA push buttons.
    ButtonPrimary,
    /// Secondary outlined/tinted push buttons.
    ButtonSecondary,
    /// Ghost / toolbar icon buttons.
    ButtonGhost,
    /// Destructive / danger push buttons.
    ButtonDanger,
    /// Single-line and multi-line text/search inputs.
    Input,
    /// Toggle switch track background.
    SwitchTrack,
    /// Toggle switch thumb knob.
    SwitchThumb,
    /// Active editor or view tab pill.
    TabActive,
    /// Floating hover/focus tooltips.
    Tooltip,
    /// Compact semantic badges and chips.
    Badge,
    /// Generic content cards.
    Card,
}

impl SurfaceRole {
    /// Total number of semantic [`SurfaceRole`] variants.
    pub const COUNT: usize = 15;

    /// All semantic [`SurfaceRole`] variants in discriminant order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Panel,
        Self::Elevated,
        Self::Modal,
        Self::Menu,
        Self::ButtonPrimary,
        Self::ButtonSecondary,
        Self::ButtonGhost,
        Self::ButtonDanger,
        Self::Input,
        Self::SwitchTrack,
        Self::SwitchThumb,
        Self::TabActive,
        Self::Tooltip,
        Self::Badge,
        Self::Card,
    ];

    /// Parses a skin config key (case-insensitive, `-` or `_`) into a [`SurfaceRole`].
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "panel" => Some(Self::Panel),
            "elevated" => Some(Self::Elevated),
            "modal" | "dialog" => Some(Self::Modal),
            "menu" | "context_menu" | "popover" => Some(Self::Menu),
            "button_primary" | "button.primary" => Some(Self::ButtonPrimary),
            "button_secondary" | "button.secondary" => Some(Self::ButtonSecondary),
            "button_ghost" | "button.ghost" => Some(Self::ButtonGhost),
            "button_danger" | "button.danger" => Some(Self::ButtonDanger),
            "input" | "text_input" => Some(Self::Input),
            "switch_track" | "switch.track" => Some(Self::SwitchTrack),
            "switch_thumb" | "switch.thumb" => Some(Self::SwitchThumb),
            "tab_active" | "tab.active" => Some(Self::TabActive),
            "tooltip" => Some(Self::Tooltip),
            "badge" | "chip" => Some(Self::Badge),
            "card" => Some(Self::Card),
            _ => None,
        }
    }

    /// Canonical snake-case config identifier for this role.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Elevated => "elevated",
            Self::Modal => "modal",
            Self::Menu => "menu",
            Self::ButtonPrimary => "button_primary",
            Self::ButtonSecondary => "button_secondary",
            Self::ButtonGhost => "button_ghost",
            Self::ButtonDanger => "button_danger",
            Self::Input => "input",
            Self::SwitchTrack => "switch_track",
            Self::SwitchThumb => "switch_thumb",
            Self::TabActive => "tab_active",
            Self::Tooltip => "tooltip",
            Self::Badge => "badge",
            Self::Card => "card",
        }
    }
}

/// Native GPU surface recipe applied reactively to `iney-core::Style`.
///
/// Any `None` field preserves the widget's standard theme fallback, allowing skins to override
/// only what they need (e.g. frosted `backdrop_blur` + luminous specular rim for Liquid Glass).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceRecipe {
    pub bg: Option<Color>,
    pub hover_bg: Option<Color>,
    pub active_bg: Option<Color>,
    /// Optional vertical linear gradient (`top -> bottom`) replacing solid `bg` when both are set.
    pub gradient_top: Option<Color>,
    pub gradient_bottom: Option<Color>,
    /// Dual-Kawase backdrop blur radius in logical px (`0.0` = disabled).
    pub backdrop_blur: f32,
    /// Optional tint blended into the frosted backdrop blur pass.
    pub backdrop_tint: Option<Color>,
    pub border_width: Option<f32>,
    pub border_color: Option<Color>,
    pub radius: Option<f32>,
    pub shadow_blur: Option<f32>,
    pub shadow_offset_y: Option<f32>,
    pub shadow_color: Option<Color>,
}

impl Default for SurfaceRecipe {
    fn default() -> Self {
        Self {
            bg: None,
            hover_bg: None,
            active_bg: None,
            gradient_top: None,
            gradient_bottom: None,
            backdrop_blur: 0.0,
            backdrop_tint: None,
            border_width: None,
            border_color: None,
            radius: None,
            shadow_blur: None,
            shadow_offset_y: None,
            shadow_color: None,
        }
    }
}

impl SurfaceRecipe {
    /// Applies this recipe to `style`, falling back to `fallback_bg`, `fallback_border`,
    /// `fallback_radius`, and `fallback_shadow` for any unspecified fields.
    pub fn apply_to_style(
        &self,
        style: &mut Style,
        fallback_bg: Color,
        fallback_border: (f32, Color),
        fallback_radius: Option<f32>,
        fallback_shadow: Option<ShadowStyle>,
    ) {
        if let (Some(top), Some(bot)) = (self.gradient_top, self.gradient_bottom) {
            style.set_background(Some(Brush::LinearGradient(Box::new(LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(0.0, 1.0),
                color_start: top,
                color_end: bot,
            }))));
        } else {
            style.set_bg_color(self.bg.unwrap_or(fallback_bg));
        }

        if self.backdrop_blur > 0.5 {
            style.set_backdrop_blur(Some(BackdropBlurStyle {
                radius: self.backdrop_blur,
                tint: self
                    .backdrop_tint
                    .or(self.bg)
                    .unwrap_or_else(|| fallback_bg.with_alpha(0.32)),
            }));
        } else {
            style.set_backdrop_blur(None);
        }

        style.border_width = self.border_width.unwrap_or(fallback_border.0);
        style.border_color = self.border_color.unwrap_or(fallback_border.1);

        if let Some(r) = self.radius.or(fallback_radius) {
            style.corners = Corners::all(r);
        }

        if let Some(blur) = self.shadow_blur {
            style.set_shadow(Some(ShadowStyle {
                color: self
                    .shadow_color
                    .unwrap_or_else(|| Color::BLACK.with_alpha(0.38)),
                blur_radius: blur,
                spread: 0.0,
                offset: Point::new(0.0, self.shadow_offset_y.unwrap_or(8.0)),
            }));
        } else if let Some(sh) = fallback_shadow {
            style.set_shadow(Some(sh));
        }
    }
}

/// Optional semantic overrides applied atop the active base [`ThemeTokens`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeTokenOverrides {
    pub bg: Option<Color>,
    pub surface: Option<Color>,
    pub surface_elevated: Option<Color>,
    pub surface_hover: Option<Color>,
    pub surface_active: Option<Color>,
    pub border: Option<Color>,
    pub border_subtle: Option<Color>,
    pub text: Option<Color>,
    pub text_muted: Option<Color>,
    pub accent: Option<Color>,
    pub accent_hover: Option<Color>,
    pub accent_fg: Option<Color>,
    pub focus_ring: Option<Color>,
    pub danger: Option<Color>,
    pub danger_fg: Option<Color>,
    pub success: Option<Color>,
    pub success_fg: Option<Color>,
    pub warning: Option<Color>,
    pub scrim: Option<Color>,
    pub radius_sm: Option<f32>,
    pub radius_md: Option<f32>,
    pub radius_lg: Option<f32>,
}

impl ThemeTokenOverrides {
    /// Applies all non-`None` overrides onto `base` (unless `base.high_contrast` requires crisp borders).
    #[must_use]
    pub fn apply(&self, mut base: ThemeTokens) -> ThemeTokens {
        if let Some(c) = self.bg {
            base.bg = c;
        }
        if let Some(c) = self.surface {
            base.surface = c;
        }
        if let Some(c) = self.surface_elevated {
            base.surface_elevated = c;
        }
        if let Some(c) = self.surface_hover {
            base.surface_hover = c;
        }
        if let Some(c) = self.surface_active {
            base.surface_active = c;
        }
        if !base.high_contrast {
            if let Some(c) = self.border {
                base.border = c;
            }
            if let Some(c) = self.border_subtle {
                base.border_subtle = c;
            }
        }
        if let Some(c) = self.text {
            base.text = c;
        }
        if let Some(c) = self.text_muted {
            base.text_muted = c;
        }
        if let Some(c) = self.accent {
            base.accent = c;
        }
        if let Some(c) = self.accent_hover {
            base.accent_hover = c;
        }
        if let Some(c) = self.accent_fg {
            base.accent_fg = c;
        }
        if let Some(c) = self.focus_ring {
            base.focus_ring = c;
        }
        if let Some(c) = self.danger {
            base.danger = c;
        }
        if let Some(c) = self.danger_fg {
            base.danger_fg = c;
        }
        if let Some(c) = self.success {
            base.success = c;
        }
        if let Some(c) = self.success_fg {
            base.success_fg = c;
        }
        if let Some(c) = self.warning {
            base.warning = c;
        }
        if let Some(c) = self.scrim {
            base.scrim = c;
        }
        if let Some(r) = self.radius_sm {
            base.radius_sm = r;
        }
        if let Some(r) = self.radius_md {
            base.radius_md = r;
        }
        if let Some(r) = self.radius_lg {
            base.radius_lg = r;
        }
        base
    }
}

/// Complete declarative UI skin bundle (dark & light palettes + GPU surface recipes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiSkin {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tokens_dark: ThemeTokenOverrides,
    pub tokens_light: ThemeTokenOverrides,
    pub surfaces_dark: HashMap<SurfaceRole, SurfaceRecipe>,
    pub surfaces_light: HashMap<SurfaceRole, SurfaceRecipe>,
}

impl UiSkin {
    /// Creates an empty named skin ready to be populated from TOML or Rhai scripts.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// Returns token overrides for `scheme`.
    #[must_use]
    pub const fn tokens_for(&self, scheme: ColorScheme) -> &ThemeTokenOverrides {
        match scheme {
            ColorScheme::Dark => &self.tokens_dark,
            ColorScheme::Light => &self.tokens_light,
        }
    }

    /// Resolves the [`SurfaceRecipe`] for `(scheme, role)`, falling back to the dark map if
    /// light-specific recipes were not provided.
    #[must_use]
    pub fn surface_for(&self, scheme: ColorScheme, role: SurfaceRole) -> Option<&SurfaceRecipe> {
        match scheme {
            ColorScheme::Dark => self.surfaces_dark.get(&role),
            ColorScheme::Light => self
                .surfaces_light
                .get(&role)
                .or_else(|| self.surfaces_dark.get(&role)),
        }
    }

    /// Inserts a recipe for `role` in Dark mode.
    pub fn with_dark_surface(mut self, role: SurfaceRole, recipe: SurfaceRecipe) -> Self {
        self.surfaces_dark.insert(role, recipe);
        self
    }

    /// Inserts a recipe for `role` in Light mode.
    pub fn with_light_surface(mut self, role: SurfaceRole, recipe: SurfaceRecipe) -> Self {
        self.surfaces_light.insert(role, recipe);
        self
    }

    /// Built-in reference **Liquid Glass** skin showcasing translucent frosted surfaces,
    /// Dual-Kawase backdrop blur, specular luminous borders, and pill-soft radii in both Dark and
    /// Light modes.
    #[must_use]
    pub fn liquid_glass() -> Self {
        let mut skin = Self::new("liquid-glass", "Liquid Glass");
        skin.description = String::from(
            "Frosted translucent surfaces, Dual-Kawase backdrop blur, and luminous specular rims.",
        );
        skin.tokens_dark = ThemeTokenOverrides {
            bg: Some(Color::from_srgb(0.055, 0.072, 0.115, 1.0)),
            surface: Some(Color::from_srgb(0.115, 0.145, 0.215, 0.78)),
            surface_elevated: Some(Color::from_srgb(0.165, 0.205, 0.295, 0.80)),
            surface_hover: Some(Color::from_srgb(0.245, 0.300, 0.420, 0.72)),
            surface_active: Some(Color::from_srgb(0.195, 0.250, 0.360, 0.84)),
            border: Some(Color::from_srgb(0.84, 0.91, 1.0, 0.30)),
            border_subtle: Some(Color::from_srgb(0.84, 0.91, 1.0, 0.16)),
            accent: Some(Color::from_srgb(0.42, 0.74, 1.0, 1.0)),
            accent_hover: Some(Color::from_srgb(0.54, 0.82, 1.0, 1.0)),
            radius_sm: Some(9.0),
            radius_md: Some(12.0),
            radius_lg: Some(16.0),
            ..ThemeTokenOverrides::default()
        };
        skin.tokens_light = ThemeTokenOverrides {
            bg: Some(Color::from_srgb(0.92, 0.95, 0.99, 1.0)),
            surface: Some(Color::from_srgb(0.98, 0.99, 1.0, 0.72)),
            surface_elevated: Some(Color::from_srgb(1.0, 1.0, 1.0, 0.82)),
            surface_hover: Some(Color::from_srgb(0.88, 0.93, 1.0, 0.72)),
            surface_active: Some(Color::from_srgb(0.82, 0.89, 0.98, 0.84)),
            border: Some(Color::from_srgb(1.0, 1.0, 1.0, 0.68)),
            border_subtle: Some(Color::from_srgb(0.25, 0.36, 0.56, 0.16)),
            radius_sm: Some(9.0),
            radius_md: Some(12.0),
            radius_lg: Some(16.0),
            ..ThemeTokenOverrides::default()
        };

        let dark_glass_panel = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.11, 0.145, 0.22, 0.72)),
            gradient_top: Some(Color::from_srgb(0.20, 0.26, 0.38, 0.76)),
            gradient_bottom: Some(Color::from_srgb(0.09, 0.12, 0.19, 0.74)),
            backdrop_blur: 18.0,
            backdrop_tint: Some(Color::from_srgb(0.11, 0.15, 0.24, 0.34)),
            border_width: Some(1.0),
            border_color: Some(Color::from_srgb(0.85, 0.93, 1.0, 0.22)),
            ..SurfaceRecipe::default()
        };
        let dark_glass_modal = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.12, 0.16, 0.25, 0.74)),
            gradient_top: Some(Color::from_srgb(0.24, 0.31, 0.46, 0.80)),
            gradient_bottom: Some(Color::from_srgb(0.10, 0.13, 0.21, 0.82)),
            backdrop_blur: 28.0,
            backdrop_tint: Some(Color::from_srgb(0.13, 0.18, 0.29, 0.42)),
            border_width: Some(1.25),
            border_color: Some(Color::from_srgb(0.88, 0.95, 1.0, 0.34)),
            radius: Some(18.0),
            shadow_blur: Some(36.0),
            shadow_offset_y: Some(14.0),
            shadow_color: Some(Color::from_srgb(0.0, 0.02, 0.08, 0.58)),
            ..SurfaceRecipe::default()
        };
        let dark_glass_menu = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.14, 0.18, 0.28, 0.78)),
            gradient_top: Some(Color::from_srgb(0.25, 0.33, 0.48, 0.82)),
            gradient_bottom: Some(Color::from_srgb(0.11, 0.15, 0.23, 0.84)),
            backdrop_blur: 24.0,
            backdrop_tint: Some(Color::from_srgb(0.14, 0.19, 0.30, 0.44)),
            border_width: Some(1.1),
            border_color: Some(Color::from_srgb(0.88, 0.95, 1.0, 0.32)),
            radius: Some(14.0),
            shadow_blur: Some(26.0),
            shadow_offset_y: Some(10.0),
            shadow_color: Some(Color::from_srgb(0.0, 0.02, 0.08, 0.54)),
            ..SurfaceRecipe::default()
        };
        let dark_glass_btn_primary = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.36, 0.68, 1.0, 0.92)),
            hover_bg: Some(Color::from_srgb(0.48, 0.78, 1.0, 0.96)),
            active_bg: Some(Color::from_srgb(0.28, 0.58, 0.92, 0.96)),
            gradient_top: Some(Color::from_srgb(0.56, 0.83, 1.0, 0.96)),
            gradient_bottom: Some(Color::from_srgb(0.28, 0.58, 0.96, 0.94)),
            backdrop_blur: 10.0,
            backdrop_tint: Some(Color::from_srgb(0.36, 0.68, 1.0, 0.28)),
            border_width: Some(1.0),
            border_color: Some(Color::from_srgb(0.92, 0.98, 1.0, 0.55)),
            radius: Some(12.0),
            shadow_blur: Some(14.0),
            shadow_offset_y: Some(4.0),
            shadow_color: Some(Color::from_srgb(0.16, 0.48, 0.96, 0.38)),
        };
        let dark_glass_btn_secondary = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.22, 0.28, 0.40, 0.64)),
            hover_bg: Some(Color::from_srgb(0.30, 0.37, 0.52, 0.76)),
            active_bg: Some(Color::from_srgb(0.18, 0.23, 0.34, 0.82)),
            gradient_top: Some(Color::from_srgb(0.30, 0.38, 0.53, 0.68)),
            gradient_bottom: Some(Color::from_srgb(0.16, 0.21, 0.32, 0.66)),
            backdrop_blur: 14.0,
            backdrop_tint: Some(Color::from_srgb(0.20, 0.26, 0.38, 0.32)),
            border_width: Some(1.0),
            border_color: Some(Color::from_srgb(0.88, 0.95, 1.0, 0.30)),
            radius: Some(12.0),
            ..SurfaceRecipe::default()
        };

        skin = skin
            .with_dark_surface(SurfaceRole::Panel, dark_glass_panel)
            .with_dark_surface(SurfaceRole::Elevated, dark_glass_menu)
            .with_dark_surface(SurfaceRole::Modal, dark_glass_modal)
            .with_dark_surface(SurfaceRole::Menu, dark_glass_menu)
            .with_dark_surface(SurfaceRole::Tooltip, dark_glass_menu)
            .with_dark_surface(SurfaceRole::ButtonPrimary, dark_glass_btn_primary)
            .with_dark_surface(SurfaceRole::ButtonSecondary, dark_glass_btn_secondary)
            .with_dark_surface(
                SurfaceRole::Card,
                SurfaceRecipe {
                    radius: Some(14.0),
                    ..dark_glass_panel
                },
            )
            .with_dark_surface(
                SurfaceRole::TabActive,
                SurfaceRecipe {
                    gradient_top: Some(Color::from_srgb(0.34, 0.44, 0.64, 0.72)),
                    gradient_bottom: Some(Color::from_srgb(0.20, 0.27, 0.42, 0.62)),
                    backdrop_blur: 12.0,
                    backdrop_tint: Some(Color::from_srgb(0.26, 0.35, 0.52, 0.28)),
                    border_width: Some(1.0),
                    border_color: Some(Color::from_srgb(0.86, 0.94, 1.0, 0.30)),
                    radius: Some(9.0),
                    ..SurfaceRecipe::default()
                },
            )
            .with_dark_surface(
                SurfaceRole::Badge,
                SurfaceRecipe {
                    backdrop_blur: 8.0,
                    border_width: Some(1.0),
                    border_color: Some(Color::from_srgb(0.88, 0.95, 1.0, 0.26)),
                    radius: Some(999.0),
                    ..SurfaceRecipe::default()
                },
            );

        let light_glass_modal = SurfaceRecipe {
            bg: Some(Color::from_srgb(0.98, 0.99, 1.0, 0.72)),
            gradient_top: Some(Color::from_srgb(1.0, 1.0, 1.0, 0.88)),
            gradient_bottom: Some(Color::from_srgb(0.91, 0.95, 1.0, 0.76)),
            backdrop_blur: 28.0,
            backdrop_tint: Some(Color::from_srgb(1.0, 1.0, 1.0, 0.45)),
            border_width: Some(1.25),
            border_color: Some(Color::from_srgb(1.0, 1.0, 1.0, 0.85)),
            radius: Some(18.0),
            shadow_blur: Some(32.0),
            shadow_offset_y: Some(12.0),
            shadow_color: Some(Color::from_srgb(0.10, 0.18, 0.34, 0.18)),
            ..SurfaceRecipe::default()
        };
        let light_glass_menu = SurfaceRecipe {
            radius: Some(14.0),
            shadow_blur: Some(22.0),
            shadow_offset_y: Some(8.0),
            ..light_glass_modal
        };
        skin.with_light_surface(SurfaceRole::Modal, light_glass_modal)
            .with_light_surface(SurfaceRole::Menu, light_glass_menu)
            .with_light_surface(SurfaceRole::Tooltip, light_glass_menu)
    }
}

/// Binds a [`SurfaceRole`] skin recipe onto `view` reactively, automatically falling back to the
/// given theme closures whenever no custom [`UiSkin`] is active.
pub fn bind_skin_surface(
    view: View,
    theme: Theme,
    role: SurfaceRole,
    fallback_bg: impl Fn(&ThemeTokens) -> Color + 'static,
    fallback_border: impl Fn(&ThemeTokens) -> (f32, Color) + 'static,
    fallback_radius: Option<f32>,
    fallback_shadow: impl Fn(&ThemeTokens) -> Option<ShadowStyle> + 'static,
) -> View {
    view.bind_style_from(
        move || {
            let t = theme.get();
            let recipe = theme.surface_recipe(role);
            (
                recipe,
                fallback_bg(&t),
                fallback_border(&t),
                fallback_shadow(&t),
            )
        },
        move |(recipe, bg, border, shadow), s| {
            if let Some(r) = recipe {
                r.apply_to_style(s, bg, border, fallback_radius, shadow);
            } else {
                s.set_bg_color(bg);
                s.set_backdrop_blur(None);
                s.border_width = border.0;
                s.border_color = border.1;
                if let Some(rad) = fallback_radius {
                    s.corners = Corners::all(rad);
                }
                if let Some(sh) = shadow {
                    s.set_shadow(Some(sh));
                } else {
                    s.set_shadow(None);
                }
            }
        },
    )
}
