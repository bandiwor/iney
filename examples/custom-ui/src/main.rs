//! Reference Level 3 application: bespoke custom UI & design system built with
//! `iney = { default-features = false, features = ["dsl"] }` — zero `iney-ui` code compiled.
//!
//! Run live:
//!   `cargo run --release -p iney-custom-ui`

mod components;

use iney::prelude::*;

use crate::components::{BrandButton, BrandPalette, BrandTheme, SurfacePanel, ValidatedInput};

fn build_custom_app() -> App {
    App::new("dev.iney.custom-ui")
        .title("iney — Custom UI (No iney-ui)")
        .size(680.0, 420.0)
        .min_size(420.0, 320.0)
        .clear_color(BrandPalette::midnight().canvas)
}

fn build_workspace(_ctx: &AppContext) -> View {
    let dark = create_signal(true);
    let brand = BrandTheme::new(BrandPalette::midnight());
    provide_context(brand);

    let channels = ["#general", "#engine", "#vulkan"];
    let roving = RovingNav::new(channels.len(), NavOrientation::Horizontal);
    roving.active.set(Some(0));
    let active_channel =
        create_memo(move || channels[roving.active.get().unwrap_or(0).min(channels.len() - 1)]);

    let handle = create_signal(String::new());
    let handle_validation = FieldValidation::for_signal(handle, |s| {
        if s.trim().len() < 3 {
            Some(String::from("Handle must be at least 3 characters"))
        } else {
            None
        }
    });
    let sent_count = create_signal(0_u32);

    let toggle_palette = move || {
        let next_dark = !dark.get_untracked();
        dark.set(next_dark);
        brand.0.set(if next_dark {
            BrandPalette::midnight()
        } else {
            BrandPalette::paper()
        });
    };

    let select_channel = move |idx: usize| {
        roving.active.set(Some(idx));
    };

    let val_submit = handle_validation.clone();
    let submit_message = move || {
        if val_submit.mark_submitted() {
            sent_count.update(|n| *n += 1);
        }
    };

    include_ui!("ui/workspace.iney")
}

fn main() -> iney::Result<()> {
    build_custom_app().run_view(build_workspace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_ui_example_renders_validates_switches_channels_and_toggles_palette_without_iney_ui() {
        iney::reactive::reset_runtime();
        iney::testing::reset_animations();

        let mut app = build_custom_app()
            .into_headless_view(680, 420, build_workspace)
            .expect("custom ui headless");

        app.render_frame().expect("frame 0");
        assert!(app.has_text("Bespoke Custom UI"));
        assert!(app.has_text("Channel: #general"));
        assert!(app.has_text("Sent messages: 0"));
        assert!(!app.has_text("Handle must be at least 3 characters"));

        // Submitting empty handle activates `:user-invalid` validation without incrementing sent count.
        assert!(app.click_button("Send Message"));
        assert!(app.has_text("Handle must be at least 3 characters"));
        assert!(app.has_text("Sent messages: 0"));

        // Fill handle -> error clears immediately, submit succeeds!
        let inp_id = app.find_by_role(Role::TextInput).expect("text input");
        let inp_center = app.scene().node_rect(inp_id).center();
        app.click(inp_center);
        app.type_text("kira");
        app.render_frame().expect("after typing");
        assert!(!app.has_text("Handle must be at least 3 characters"));

        assert!(app.click_button("Send Message"));
        assert!(app.has_text("Sent messages: 1"));

        // Switch channel tab & toggle bespoke brand palette.
        assert!(app.click_label("#vulkan"));
        assert!(app.has_text("Channel: #vulkan"));
        assert!(app.click_button("Toggle Palette"));
    }
}
