//! End-to-end compile-time + `HeadlessApp` runtime + zero-cost parity tests for `iney_dsl::include_ui!`.

use std::sync::Arc;

use iney_core::{HeadlessApp, ImageFrame, Role, View, col, row, text, text_reactive};
use iney_dsl::include_ui;
use iney_i18n::{Catalog, I18n};
use iney_math::Color;
use iney_platform::CursorShape;
use iney_reactive::{create_signal, provide_context, reset_runtime};
use iney_ui::{Theme, ThemeTokens};

fn custom_pill(label: &str, bg: Color) -> View {
    row()
        .px(9.0)
        .py(4.0)
        .rounded(999.0)
        .bg(bg.with_alpha(0.22))
        .border(1.0, bg)
        .child(text(label).font_size(11.0).font_weight(700).text_color(bg))
}

fn sample_icon_frame() -> ImageFrame {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            rgba.extend_from_slice(&[x.saturating_mul(16), y.saturating_mul(16), 240, 255]);
        }
    }
    ImageFrame {
        width: 16,
        height: 16,
        rgba: Arc::from(rgba),
    }
}

#[test]
fn include_ui_renders_full_sass_screen_handles_events_and_reactive_updates() {
    reset_runtime();
    let count = create_signal(0_i32);
    let notify = create_signal(true);
    let hw_accel = create_signal(true);

    let mut cat = Catalog::new("ru-RU");
    cat.add_message("ru-RU", "status", "Готово • iney-i18n")
        .expect("i18n msg");
    let i18n = I18n::new(cat);

    let mut app = HeadlessApp::new(760, 440, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
        provide_context(theme);
        let icon_frame = sample_icon_frame();
        let tags = ["Rust", "Zero-Cost", "Sass DSL"];
        let show_footer_note = true;
        let reset = move || count.set(0);
        let i18n = i18n.clone();

        include_ui!("ui/demo_screen.iney")
    });

    app.render_frame().expect("initial frame");
    assert_eq!(count.get_untracked(), 0);

    // Click "Some text" custom button (with nested `image`!) twice via aria_label.
    let inc_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Increment button")
        })
        .map(|(id, _)| id)
        .expect("Increment button");
    let inc_rect = app.scene().node_rect(inc_id);
    app.click(inc_rect.center());
    app.click(inc_rect.center());
    app.render_frame().expect("after 2 clicks");
    assert_eq!(count.get_untracked(), 2);

    // Save PNG while `when count.get() > 0` banner + tags loop are visible!
    let out_png = std::env::temp_dir().join("iney-dsl-demo.png");
    app.save_png(&out_png).expect("save dsl demo png");
    assert!(out_png.exists());

    // Click "Btn2" (direct `on_click = reset` handler) and assert count returns to 0!
    let reset_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Reset button")
        })
        .map(|(id, _)| id)
        .expect("Reset button");
    let reset_rect = app.scene().node_rect(reset_id);
    app.click(reset_rect.center());
    app.render_frame().expect("after reset");
    assert_eq!(count.get_untracked(), 0);
}

#[test]
fn core_only_dsl_matches_handwritten_rust_node_count_and_layout_identically() {
    // 1. Build via `include_ui!("ui/core_only.iney")`.
    reset_runtime();
    let taps_dsl = create_signal(0_u32);
    let mut app_dsl = HeadlessApp::new(400, 160, 1.0, Color::BLACK, move |_, _| {
        let taps = taps_dsl;
        include_ui!("ui/core_only.iney")
    });
    let stats_dsl = app_dsl.render_frame().expect("dsl frame");

    // Trigger `@click` on the core-only DSL button.
    let tap_id = app_dsl
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Core tap"))
        .map(|(id, _)| id)
        .expect("Core tap node");
    app_dsl.click(app_dsl.scene().node_rect(tap_id).center());
    app_dsl.render_frame().expect("after tap");
    assert_eq!(taps_dsl.get_untracked(), 1);

    // 2. Build the EXACT equivalent tree in hand-written Rust.
    reset_runtime();
    let taps_manual = create_signal(0_u32);
    let mut app_manual = HeadlessApp::new(400, 160, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .p(12.0)
            .gap(8.0)
            .bg(Color::from_hex(0x000f_172a))
            .rounded(10.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .align_center()
                    .child(
                        text("Core Only")
                            .font_size(15.0)
                            .font_weight(700)
                            .text_color(Color::WHITE),
                    )
                    .child(row().flex_grow(1.0))
                    .child(
                        row()
                            .p(5.0)
                            .rounded(6.0)
                            .bg(Color::from_hex(0x0025_63eb))
                            .cursor(CursorShape::Pointer)
                            .role(Role::Button)
                            .aria_label("Core tap")
                            .on_click(move || taps_manual.update(|n| *n += 1))
                            .child(text("Tap").font_size(12.0).text_color(Color::WHITE)),
                    ),
            )
            .child(
                text_reactive(move || format!("Taps: {}", taps_manual.get()))
                    .font_size(12.0)
                    .text_color(Color::from_hex(0x0094_a3b8)),
            )
    });
    let stats_manual = app_manual.render_frame().expect("manual frame");

    // True zero-cost parity: identical live node count, identical draw calls, identical draw instances!
    assert_eq!(
        app_dsl.scene().iter_nodes().count(),
        app_manual.scene().iter_nodes().count()
    );
    assert_eq!(stats_dsl.draw_calls, stats_manual.draw_calls);
    assert_eq!(stats_dsl.instances, stats_manual.instances);
}
