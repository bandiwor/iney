//! OKLCH perceptual theme system with WCAG AA contrast guarantees, system preference sync,
//! high-contrast fallback, and local subtree theme overrides.

use std::rc::Rc;

use iney_math::Color;
use iney_platform::{ColorScheme, SystemPreferences};
use iney_reactive::{Signal, create_signal};

use crate::icons::IconRegistry;
use crate::skin::{SurfaceRecipe, SurfaceRole, UiSkin};
use crate::widgets::{WidgetRegistry, WidgetSlotProps};

/// User-selected theme preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Semantic OKLCH-derived color & metric tokens guaranteeing WCAG AA contrast
/// (`>= 4.5:1` for text, `>= 3.0:1` for UI borders, icons, and focus rings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub scheme: ColorScheme,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub bg: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub surface_hover: Color,
    pub surface_active: Color,
    pub border: Color,
    pub border_subtle: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_fg: Color,
    pub focus_ring: Color,
    pub danger: Color,
    pub danger_fg: Color,
    pub success: Color,
    pub success_fg: Color,
    pub warning: Color,
    pub scrim: Color,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
}

impl ThemeTokens {
    /// Generates a perceptually balanced dark theme with optional high-contrast borders.
    pub fn dark(high_contrast: bool) -> Self {
        Self::dark_with_hue(255.0, high_contrast)
    }

    /// Generates a dark theme tinted by a custom OKLCH accent hue (`0.0..360.0` degrees)
    /// while preserving WCAG AA contrast on all text and UI controls.
    pub fn dark_with_hue(hue: f32, high_contrast: bool) -> Self {
        let bg = Color::oklch(0.148, 0.011, 258.0);
        let surface = Color::oklch(0.184, 0.013, 258.0);
        let surface_elevated = Color::oklch(0.228, 0.015, 258.0);
        let surface_hover = Color::oklch(0.268, 0.016, 258.0);
        let surface_active = Color::oklch(0.206, 0.014, 258.0);
        let border = if high_contrast {
            Color::oklch(0.82, 0.01, 258.0)
        } else {
            Color::oklch(0.56, 0.014, 258.0)
        };
        let border_subtle = if high_contrast {
            border
        } else {
            border.with_alpha(0.26)
        };
        let accent = Color::oklch(0.70, 0.16, hue);
        let accent_hover = Color::oklch(0.76, 0.16, hue);
        let accent_fg = Color::oklch(0.13, 0.01, hue);
        let danger = Color::oklch(0.67, 0.19, 25.0);
        let danger_fg = Color::oklch(0.12, 0.01, 25.0);
        let success = Color::oklch(0.74, 0.15, 152.0);
        let success_fg = Color::oklch(0.13, 0.01, 152.0);
        Self {
            scheme: ColorScheme::Dark,
            high_contrast,
            reduced_motion: false,
            bg,
            surface,
            surface_elevated,
            surface_hover,
            surface_active,
            border,
            border_subtle,
            text: Color::oklch(0.955, 0.008, 258.0),
            text_muted: Color::oklch(0.73, 0.015, 258.0),
            accent,
            accent_hover,
            accent_fg,
            focus_ring: Color::oklch(0.80, 0.15, (hue - 18.0).rem_euclid(360.0)),
            danger,
            danger_fg,
            success,
            success_fg,
            warning: Color::oklch(0.78, 0.15, 78.0),
            scrim: Color::BLACK.with_alpha(0.58),
            radius_sm: 6.0,
            radius_md: 8.0,
            radius_lg: 12.0,
        }
    }

    /// Generates a perceptually balanced light theme with optional high-contrast borders.
    pub fn light(high_contrast: bool) -> Self {
        Self::light_with_hue(255.0, high_contrast)
    }

    /// Generates a light theme tinted by a custom OKLCH accent hue (`0.0..360.0` degrees)
    /// while preserving WCAG AA contrast on all text and UI controls.
    pub fn light_with_hue(hue: f32, high_contrast: bool) -> Self {
        let bg = Color::oklch(0.992, 0.002, 258.0);
        let surface = Color::oklch(0.956, 0.006, 258.0);
        let surface_elevated = Color::WHITE;
        let surface_hover = Color::oklch(0.922, 0.009, 258.0);
        let surface_active = Color::oklch(0.888, 0.012, 258.0);
        let border = if high_contrast {
            Color::oklch(0.28, 0.015, 258.0)
        } else {
            Color::oklch(0.52, 0.014, 258.0)
        };
        let border_subtle = if high_contrast {
            border
        } else {
            border.with_alpha(0.25)
        };
        // Keep lightness safely <= 0.47 on light mode so white `accent_fg` passes >= 4.5:1 across hues.
        let accent = Color::oklch(0.47, 0.17, hue);
        let accent_hover = Color::oklch(0.41, 0.17, hue);
        let accent_fg = Color::WHITE;
        let danger = Color::oklch(0.49, 0.20, 25.0);
        let danger_fg = Color::WHITE;
        let success = Color::oklch(0.46, 0.15, 152.0);
        let success_fg = Color::WHITE;
        Self {
            scheme: ColorScheme::Light,
            high_contrast,
            reduced_motion: false,
            bg,
            surface,
            surface_elevated,
            surface_hover,
            surface_active,
            border,
            border_subtle,
            text: Color::oklch(0.18, 0.015, 258.0),
            text_muted: Color::oklch(0.43, 0.016, 258.0),
            accent,
            accent_hover,
            accent_fg,
            focus_ring: Color::oklch(0.44, 0.20, hue),
            danger,
            danger_fg,
            success,
            success_fg,
            warning: Color::oklch(0.52, 0.15, 72.0),
            scrim: Color::BLACK.with_alpha(0.38),
            radius_sm: 6.0,
            radius_md: 8.0,
            radius_lg: 12.0,
        }
    }

    /// Builds theme tokens directly from OS `SystemPreferences` (e.g. XDG Desktop Portal).
    pub fn from_preferences(prefs: SystemPreferences) -> Self {
        let mut t = match prefs.color_scheme {
            ColorScheme::Dark => Self::dark(prefs.high_contrast),
            ColorScheme::Light => Self::light(prefs.high_contrast),
        };
        t.reduced_motion = prefs.reduced_motion;
        t
    }

    /// Returns a border width that automatically strengthens in high-contrast mode.
    #[inline]
    pub const fn border_width(&self) -> f32 {
        if self.high_contrast { 1.5 } else { 1.0 }
    }

    /// Returns a copy with `reduced_motion` updated.
    #[inline]
    pub const fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }
}

/// Reactive theme handle passed to `iney-ui` components.
///
/// Supports global theme toggling, local subtree overrides (e.g., an always-dark media player
/// inside a light app via [`Theme::fixed`]), AND hot-swappable plugin [`UiSkin`]s (such as
/// Liquid Glass), [`IconRegistry`] icon packs, and [`WidgetRegistry`] overrides at zero idle cost.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    tokens: Signal<ThemeTokens>,
    effective: Signal<ThemeTokens>,
    skin: Signal<Option<Rc<UiSkin>>>,
    surfaces: Signal<Rc<[Option<SurfaceRecipe>; SurfaceRole::COUNT]>>,
    icons: Signal<Rc<IconRegistry>>,
    widgets: Signal<Rc<WidgetRegistry>>,
}

impl Theme {
    /// Creates a reactive theme initialized from `initial` tokens.
    pub fn new(initial: ThemeTokens) -> Self {
        Self {
            tokens: create_signal(initial),
            effective: create_signal(initial),
            skin: create_signal(None),
            surfaces: create_signal(Rc::new([None; SurfaceRole::COUNT])),
            icons: create_signal(Rc::new(IconRegistry::new())),
            widgets: create_signal(Rc::new(WidgetRegistry::new())),
        }
    }

    fn sync_derived(self) {
        let base = self.tokens.get_untracked();
        let (eff, surfs) = self.skin.with_untracked(|opt| {
            let Some(skin) = opt.as_ref() else {
                return (base, [None; SurfaceRole::COUNT]);
            };
            let eff = skin.tokens_for(base.scheme).apply(base);
            let mut surfs = [None; SurfaceRole::COUNT];
            for role in SurfaceRole::ALL {
                surfs[role as usize] = skin.surface_for(base.scheme, role).copied();
            }
            (eff, surfs)
        });
        if self.effective.get_untracked() != eff {
            self.effective.set(eff);
        }
        if self.surfaces.with_untracked(|cur| **cur != surfs) {
            self.surfaces.set(Rc::new(surfs));
        }
    }

    /// Creates a static local subtree override theme (e.g. always-dark media canvas).
    pub fn fixed(tokens: ThemeTokens) -> Self {
        Self::new(tokens)
    }

    /// Reads the effective `ThemeTokens` reactively (merging any active plugin [`UiSkin`] token
    /// overrides atop the base OKLCH palette).
    #[inline]
    pub fn get(self) -> ThemeTokens {
        self.effective.get()
    }

    /// Reads the effective `ThemeTokens` without tracking.
    #[inline]
    pub fn get_untracked(self) -> ThemeTokens {
        self.effective.get_untracked()
    }

    /// Reads the raw base `ThemeTokens` ignoring skin overrides (untracked).
    #[inline]
    pub fn base_tokens_untracked(self) -> ThemeTokens {
        self.tokens.get_untracked()
    }

    /// Replaces the active base theme tokens, triggering fine-grained updates on bound components.
    pub fn set(self, tokens: ThemeTokens) {
        iney_reactive::batch(|| {
            self.tokens.set(tokens);
            self.sync_derived();
        });
    }

    /// Updates base theme tokens in place.
    pub fn update(self, f: impl FnOnce(&mut ThemeTokens)) {
        iney_reactive::batch(|| {
            self.tokens.update(f);
            self.sync_derived();
        });
    }

    /// Returns the active plugin [`UiSkin`], if any (reactively tracked).
    #[must_use]
    pub fn skin(self) -> Option<Rc<UiSkin>> {
        self.skin.get()
    }

    /// Installs or clears a live [`UiSkin`] (e.g. Liquid Glass) across all subscribed components.
    pub fn set_skin(self, skin: Option<UiSkin>) {
        iney_reactive::batch(|| {
            self.skin.set(skin.map(Rc::new));
            self.sync_derived();
        });
    }

    /// Resolves the active [`SurfaceRecipe`] for `role` in the current color scheme (reactively tracked).
    #[must_use]
    #[inline]
    pub fn surface_recipe(self, role: SurfaceRole) -> Option<SurfaceRecipe> {
        self.surfaces.with(|arr| arr[role as usize])
    }

    /// Underlying reactive icon registry signal (for canvas invalidation hooks).
    #[must_use]
    pub const fn icons_signal(self) -> Signal<Rc<IconRegistry>> {
        self.icons
    }

    /// Returns the active plugin [`IconRegistry`] without tracking.
    #[must_use]
    pub fn icons_untracked(self) -> Rc<IconRegistry> {
        self.icons.get_untracked()
    }

    /// Replaces the active plugin [`IconRegistry`], immediately repainting all vector icons.
    pub fn set_icons(self, registry: IconRegistry) {
        self.icons.set(Rc::new(registry));
    }

    /// Underlying reactive widget override registry signal.
    #[must_use]
    pub const fn widgets_signal(self) -> Signal<Rc<WidgetRegistry>> {
        self.widgets
    }

    /// Replaces the active plugin [`WidgetRegistry`].
    pub fn set_widgets(self, registry: WidgetRegistry) {
        self.widgets.set(Rc::new(registry));
    }

    /// Attempts to render a plugin-registered widget override for `slot` (untracked lookup).
    #[must_use]
    pub fn render_widget_override(
        self,
        slot: &str,
        props: WidgetSlotProps,
    ) -> Option<iney_core::View> {
        self.widgets
            .with_untracked(|reg| reg.render(slot, self, props))
    }

    /// Toggles between Light and Dark while keeping high-contrast and reduced-motion flags.
    pub fn toggle_scheme(self, hue: f32) {
        let cur = self.base_tokens_untracked();
        let mut next = match cur.scheme {
            ColorScheme::Dark => ThemeTokens::light_with_hue(hue, cur.high_contrast),
            ColorScheme::Light => ThemeTokens::dark_with_hue(hue, cur.high_contrast),
        };
        next.reduced_motion = cur.reduced_motion;
        self.set(next);
    }

    /// Toggles high-contrast mode in place.
    pub fn toggle_high_contrast(self, hue: f32) {
        let cur = self.base_tokens_untracked();
        let hc = !cur.high_contrast;
        let mut next = match cur.scheme {
            ColorScheme::Dark => ThemeTokens::dark_with_hue(hue, hc),
            ColorScheme::Light => ThemeTokens::light_with_hue(hue, hc),
        };
        next.reduced_motion = cur.reduced_motion;
        self.set(next);
    }

    /// Updates accent hue while preserving scheme, high-contrast, and reduced-motion flags.
    pub fn set_accent_hue(self, hue: f32) {
        let cur = self.base_tokens_untracked();
        let mut next = match cur.scheme {
            ColorScheme::Dark => ThemeTokens::dark_with_hue(hue, cur.high_contrast),
            ColorScheme::Light => ThemeTokens::light_with_hue(hue, cur.high_contrast),
        };
        next.reduced_motion = cur.reduced_motion;
        self.set(next);
    }
}
