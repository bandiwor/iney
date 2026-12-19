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

    #[test]
    fn titlebar_close_slider_drag_and_validate_after_blur() {
        use iney_core::{HeadlessApp, WindowCommand, col};
        use iney_math::{Color, Point};
        use iney_platform::{CursorShape, Key, Modifiers, MouseButton};
        use iney_reactive::{create_signal, reset_runtime};

        reset_runtime();
        let theme = Theme::new(ThemeTokens::dark(false));
        let email = create_signal(String::new());
        let volume = create_signal(50.0_f32);

        let mut app = HeadlessApp::new(640, 420, 1.0, Color::BLACK, move |_, scene| {
            col()
                .w_full()
                .h_full()
                .child(titlebar(
                    theme,
                    "Test App",
                    None,
                    None,
                    None,
                    scene.decoration_mode(),
                    scene.window_commands(),
                ))
                .child(
                    col()
                        .w_full()
                        .p(16.0)
                        .gap(16.0)
                        .child(field_input(
                            theme,
                            "Email",
                            None,
                            "user@example.com",
                            email,
                            |v| (!v.contains('@')).then(|| String::from("Missing @")),
                        ))
                        .child(slider(theme, "Volume", 0.0, 100.0, 5.0, volume)),
                )
        });
        app.render_frame().expect("frame 1");

        // 1. Clicking the right-most `×` close button in the 44px titlebar must emit Close (not StartDrag!).
        let close_pt = Point::new(612.0, 22.0);
        app.scene_mut().handle_pointer_move(close_pt);
        assert_eq!(app.scene().cursor_shape(), CursorShape::Pointer);
        app.click(close_pt);
        let cmds = app.scene_mut().take_window_commands();
        assert_eq!(
            cmds,
            vec![WindowCommand::Close],
            "clicking × must emit WindowCommand::Close without StartDrag"
        );

        // 2. Locate TextInput & Slider nodes by semantic role.
        let mut input_id = None;
        let mut slider_id = None;
        for (id, n) in app.scene().iter_nodes() {
            match n.semantics.role {
                iney_core::Role::TextInput => input_id = Some(id),
                iney_core::Role::Slider => slider_id = Some(id),
                _ => {}
            }
        }
        let inp = input_id.expect("field_input text node");
        let sld = slider_id.expect("slider node");

        // 3. Field validation waits until blur/submit (MWG validate-input-after-interaction).
        let inp_rect = app.scene().node(inp).expect("inp").computed_rect;
        app.click(inp_rect.center());
        app.type_text("invalid");
        app.render_frame().expect("typing frame");
        assert!(
            !app.scene().node(inp).expect("inp").semantics.invalid,
            "error must not appear prematurely while typing before blur"
        );
        // Blur by clicking blank area -> invalid becomes true.
        app.click(Point::new(10.0, 400.0));
        app.render_frame().expect("blur frame");
        assert!(
            app.scene().node(inp).expect("inp").semantics.invalid,
            "invalid email must flag aria-invalid after blur"
        );
        // Fix value -> invalid clears immediately.
        app.click(inp_rect.center());
        app.type_text("@iney.dev");
        app.render_frame().expect("fixed frame");
        assert!(
            !app.scene().node(inp).expect("inp").semantics.invalid,
            "error must clear immediately once corrected"
        );

        // 4. Slider hold-and-drag updates value continuously + Home/End work.
        let sld_rect = app.scene().node(sld).expect("sld").computed_rect;
        let start = Point::new(sld_rect.left() + 10.0, sld_rect.center().y);
        app.scene_mut().handle_pointer_move(start);
        assert_eq!(app.scene().cursor_shape(), CursorShape::Pointer);
        app.scene_mut()
            .handle_pointer_button(MouseButton::Left, true, start);
        assert_eq!(volume.get(), 0.0);
        let mid = Point::new(sld_rect.center().x, sld_rect.bottom() + 60.0);
        app.scene_mut().handle_pointer_move(mid);
        assert!(
            (volume.get() - 50.0).abs() <= 5.0,
            "expected ~50 during drag, got {}",
            volume.get()
        );
        app.scene_mut()
            .handle_pointer_button(MouseButton::Left, false, mid);

        app.press_key(Key::End, Modifiers::default(), None);
        assert_eq!(volume.get(), 100.0);
        app.press_key(Key::Home, Modifiers::default(), None);
        assert_eq!(volume.get(), 0.0);
    }
}
