//! Modern ready-to-use component library & OKLCH design system built atop `iney-core`.
//!
//! Translates Modern Web Guidance UX patterns (top-layer dialogs, light-dismiss popovers,
//! anchor positioning, container-query adaptive cards, WCAG AA contrast tokens, `:user-invalid`
//! form validation, focus-visible rings, and reduced-motion safety) into native Rust primitives.

pub mod chrome;
pub mod components;
pub mod theme;

pub use chrome::titlebar;
pub use components::{
    ButtonSize, ButtonVariant, MenuEntry, ToastItem, ToastTone, accordion_item, adaptive_split,
    anchored_popover, badge, button, card, checkbox, dialog, field_input, icon_button, menu,
    navigation_drawer, progress, progress_ring, radio_group, scroll_area, select, skeleton, slider,
    spinner, switch, tabs, text_area, toast_banner, toast_layer, with_hover_card, with_tooltip,
};
pub use theme::{Theme, ThemeMode, ThemeTokens};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_custom_hue_themes_meet_wcag_aa() {
        for hue in [255.0_f32, 165.0, 350.0, 45.0] {
            for theme in [
                ThemeTokens::dark_with_hue(hue, false),
                ThemeTokens::dark_with_hue(hue, true),
                ThemeTokens::light_with_hue(hue, false),
                ThemeTokens::light_with_hue(hue, true),
            ] {
                assert!(
                    theme.text.meets_wcag_aa_text(theme.bg),
                    "text/bg failed WCAG AA: {:?} hue={hue}",
                    theme.scheme
                );
                assert!(
                    theme.text.meets_wcag_aa_text(theme.surface),
                    "text/surface failed WCAG AA: {:?} hue={hue}",
                    theme.scheme
                );
                assert!(
                    theme.text_muted.meets_wcag_aa_text(theme.surface),
                    "text_muted/surface failed WCAG AA: {:?} hue={hue}",
                    theme.scheme
                );
                assert!(
                    theme.accent_fg.meets_wcag_aa_text(theme.accent),
                    "accent_fg/accent failed WCAG AA: {:?} hue={hue} ratio={:.2}",
                    theme.scheme,
                    theme.accent_fg.contrast_ratio(theme.accent)
                );
                assert!(
                    theme.danger_fg.meets_wcag_aa_text(theme.danger),
                    "danger_fg/danger failed WCAG AA: {:?} hue={hue}",
                    theme.scheme
                );
                assert!(
                    theme.focus_ring.meets_wcag_aa_ui(theme.bg),
                    "focus_ring/bg failed WCAG AA UI: {:?} hue={hue}",
                    theme.scheme
                );
                assert!(
                    theme.border.meets_wcag_aa_ui(theme.bg),
                    "border/bg failed WCAG AA UI: {:?} hue={hue}",
                    theme.scheme
                );
            }
        }
    }
}
