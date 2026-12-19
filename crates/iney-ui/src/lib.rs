//! Modern ready-to-use component library & OKLCH design system built atop `iney-core`.
//!
//! Translates Modern Web Guidance UX patterns (top-layer dialogs, light-dismiss popovers,
//! anchor positioning, WCAG contrast tokens, focus-visible rings, and reduced-motion motion)
//! into native Rust primitives.

use iney_math::Color;
use iney_platform::ColorScheme;

/// Semantic OKLCH-derived color tokens guaranteeing WCAG AA contrast (`>= 4.5:1` text, `>= 3:1` UI).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub scheme: ColorScheme,
    pub high_contrast: bool,
    pub bg: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub focus_ring: Color,
    pub danger: Color,
    pub success: Color,
}

impl ThemeTokens {
    pub fn dark(high_contrast: bool) -> Self {
        let bg = Color::oklch(0.16, 0.012, 255.0);
        let surface = Color::oklch(0.21, 0.014, 255.0);
        let surface_elevated = Color::oklch(0.26, 0.016, 255.0);
        let border = if high_contrast {
            Color::oklch(0.78, 0.01, 255.0)
        } else {
            Color::oklch(0.58, 0.015, 255.0)
        };
        Self {
            scheme: ColorScheme::Dark,
            high_contrast,
            bg,
            surface,
            surface_elevated,
            border,
            text: Color::oklch(0.95, 0.008, 255.0),
            text_muted: Color::oklch(0.74, 0.015, 255.0),
            accent: Color::oklch(0.68, 0.17, 255.0),
            accent_fg: Color::oklch(0.12, 0.01, 255.0),
            focus_ring: Color::oklch(0.78, 0.16, 235.0),
            danger: Color::oklch(0.66, 0.20, 25.0),
            success: Color::oklch(0.72, 0.16, 150.0),
        }
    }

    pub fn light(high_contrast: bool) -> Self {
        let bg = Color::oklch(0.985, 0.005, 255.0);
        let surface = Color::oklch(0.955, 0.008, 255.0);
        let surface_elevated = Color::WHITE;
        let border = if high_contrast {
            Color::oklch(0.32, 0.015, 255.0)
        } else {
            Color::oklch(0.54, 0.015, 255.0)
        };
        Self {
            scheme: ColorScheme::Light,
            high_contrast,
            bg,
            surface,
            surface_elevated,
            border,
            text: Color::oklch(0.18, 0.015, 255.0),
            text_muted: Color::oklch(0.42, 0.018, 255.0),
            accent: Color::oklch(0.52, 0.20, 255.0),
            accent_fg: Color::WHITE,
            focus_ring: Color::oklch(0.45, 0.22, 255.0),
            danger: Color::oklch(0.52, 0.21, 25.0),
            success: Color::oklch(0.48, 0.16, 150.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_themes_meet_wcag_aa() {
        for theme in [
            ThemeTokens::dark(false),
            ThemeTokens::dark(true),
            ThemeTokens::light(false),
            ThemeTokens::light(true),
        ] {
            assert!(
                theme.text.meets_wcag_aa_text(theme.bg),
                "text/bg failed WCAG AA: {:?}",
                theme.scheme
            );
            assert!(
                theme.text.meets_wcag_aa_text(theme.surface),
                "text/surface failed WCAG AA: {:?}",
                theme.scheme
            );
            assert!(
                theme.text_muted.meets_wcag_aa_text(theme.surface),
                "text_muted/surface failed WCAG AA: {:?}",
                theme.scheme
            );
            assert!(
                theme.accent_fg.meets_wcag_aa_text(theme.accent),
                "accent_fg/accent failed WCAG AA: {:?}",
                theme.scheme
            );
            assert!(
                theme.focus_ring.meets_wcag_aa_ui(theme.bg),
                "focus_ring/bg failed WCAG AA UI: {:?}",
                theme.scheme
            );
            assert!(
                theme.border.meets_wcag_aa_ui(theme.bg),
                "border/bg failed WCAG AA UI: {:?}",
                theme.scheme
            );
        }
    }
}
