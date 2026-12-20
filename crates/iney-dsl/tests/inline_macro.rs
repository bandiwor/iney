//! End-to-end tests for inline Sass-style `iney_dsl::ui! { ... }` and `ui!(r#"..."#)`.

use std::sync::Arc;

use iney_core::{HeadlessApp, ImageFrame, Role, col, row, text, text_reactive};
use iney_dsl::ui;
use iney_math::Color;
use iney_platform::CursorShape;
use iney_reactive::{create_signal, provide_context, reset_runtime};
use iney_ui::{Theme, ThemeTokens};

fn tiny_icon() -> ImageFrame {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            rgba.extend_from_slice(&[x.saturating_mul(14), 180, y.saturating_mul(16), 255]);
        }
    }
    ImageFrame {
        width: 16,
        height: 16,
        rgba: Arc::from(rgba),
    }
}

#[test]
fn inline_ui_macro_preserves_sass_indentation_colors_px_reactive_and_events() {
    reset_runtime();
    let count = create_signal(0_i32);
    let enabled = create_signal(true);

    let mut app = HeadlessApp::new(720, 360, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
        provide_context(theme);
        let icon = tiny_icon();
        let tags = ["Inline ui!", "Zero-Cost", "Sass"];
        let show_note = true;
        let reset = move || count.set(0);

        ui! {
            // Real Sass indentation directly inside `.rs` — no quotes, no curly braces!
            col(w = 100%, h = 100%, padding = 18px, gap = 12px, bg = @theme.get().bg)
                card(title = "Inline ui! Macro (Sass Indentation)", gap = 10px)
                    row(w = 100%, gap = 8px, flex_wrap = true, align = center)
                        button(
                            "Some text",
                            bg = "#2563eb",
                            color = #fff,
                            padding = (6px, 12px),
                            rounded = 8px,
                            aria_label = "Inline inc",
                            @click = count.update(|c| *c += 1)
                        )
                            image(icon, size = 16px, rounded = 4px)
                        button("Btn2", variant = secondary, aria_label = "Inline reset", on_click = reset)
                        spacer
                        kbd("F12")

                    row(w = 100%, padding = 8.px, rounded = 8px, align = center, bg = @theme.get().surface, border = @(1px, theme.get().border_subtle))
                        text(@format!("Clicks: {}", count.get()), font_size = 14px, font_weight = bold, color = #ffffff)
                        spacer
                        switch("Active", on = enabled)

                    when count.get() > 0
                        row(w = 100%, padding = (8px, 10px), gap = 6px, rounded = 8px, align = center, bg = "#16a34a26", border = (1px, #4ade80))
                            text("Triggered:", font_size = 12px, font_weight = 650, color = #4ade80)
                            for tag in &tags
                                badge(*tag, accent = false)

                    if show_note
                        text("Inline Rust ui! compiles to identical static builders.", font_size = 11.5px, color = @theme.get().text_muted)
                    else
                        text("Hidden", font_size = 11.5px)
        }
    });

    app.render_frame().expect("frame 0");
    assert_eq!(count.get_untracked(), 0);

    // Click "Some text" twice via `@click`.
    let inc_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Inline inc")
        })
        .map(|(id, _)| id)
        .expect("Inline inc button");
    let inc_center = app.scene().node_rect(inc_id).center();
    app.click(inc_center);
    app.click(inc_center);
    app.render_frame().expect("after 2 clicks");
    assert_eq!(count.get_untracked(), 2);

    let out_png = std::env::temp_dir().join("iney-dsl-inline-macro.png");
    app.save_png(&out_png).expect("save inline macro png");
    assert!(out_png.exists());

    // Click "Btn2" (`on_click = reset`).
    let reset_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Inline reset")
        })
        .map(|(id, _)| id)
        .expect("Inline reset button");
    app.click(app.scene().node_rect(reset_id).center());
    app.render_frame().expect("after reset");
    assert_eq!(count.get_untracked(), 0);
}

#[test]
fn inline_ui_raw_string_and_token_modes_match_handwritten_rust_identically() {
    // 1. Inline token mode `ui! { ... }`
    reset_runtime();
    let taps_tok = create_signal(0_u32);
    let mut app_tok = HeadlessApp::new(360, 120, 1.0, Color::BLACK, move |_, _| {
        let taps = taps_tok;
        ui! {
            col(w = 100%, padding = 10px, gap = 6px, bg = #0f172a, rounded = 8px)
                row(w = 100%, align = center)
                    text("Token Mode", font_size = 14px, font_weight = 700, color = #fff)
                    spacer
                    row(padding = 5px, rounded = 6px, bg = "#2563eb", cursor = pointer, role = button, @click = taps.update(|n| *n += 1))
                        text("Tap", font_size = 12px, color = #ffffff)
                text(@format!("Taps: {}", taps.get()), font_size = 12px, color = #94a3b8)
        }
    });
    let stats_tok = app_tok.render_frame().expect("token mode frame");

    // 2. Inline raw-string mode `ui!(r#" ... "#)` (allows unquoted `#2563eb` too!)
    reset_runtime();
    let taps_str = create_signal(0_u32);
    let mut app_str = HeadlessApp::new(360, 120, 1.0, Color::BLACK, move |_, _| {
        let taps = taps_str;
        ui!(r#"
            col(w = 100%, padding = 10px, gap = 6px, bg = #0f172a, rounded = 8px)
                row(w = 100%, align = center)
                    text("Token Mode", font_size = 14px, font_weight = 700, color = #fff)
                    spacer
                    row(padding = 5px, rounded = 6px, bg = #2563eb, cursor = pointer, role = button, @click = taps.update(|n| *n += 1))
                        text("Tap", font_size = 12px, color = #ffffff)
                text(@format!("Taps: {}", taps.get()), font_size = 12px, color = #94a3b8)
        "#)
    });
    let stats_str = app_str.render_frame().expect("raw string mode frame");

    // 3. Hand-written Rust baseline
    reset_runtime();
    let taps_man = create_signal(0_u32);
    let mut app_man = HeadlessApp::new(360, 120, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .p(10.0)
            .gap(6.0)
            .bg(Color::from_hex(0x000f_172a))
            .rounded(8.0)
            .child(
                row()
                    .w_full()
                    .align_center()
                    .child(
                        text("Token Mode")
                            .font_size(14.0)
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
                            .on_click(move || taps_man.update(|n| *n += 1))
                            .child(text("Tap").font_size(12.0).text_color(Color::WHITE)),
                    ),
            )
            .child(
                text_reactive(move || format!("Taps: {}", taps_man.get()))
                    .font_size(12.0)
                    .text_color(Color::from_hex(0x0094_a3b8)),
            )
    });
    let stats_man = app_man.render_frame().expect("manual frame");

    // 100% zero-cost parity across all three!
    assert_eq!(
        app_tok.scene().iter_nodes().count(),
        app_man.scene().iter_nodes().count()
    );
    assert_eq!(
        app_str.scene().iter_nodes().count(),
        app_man.scene().iter_nodes().count()
    );
    assert_eq!(stats_tok.draw_calls, stats_man.draw_calls);
    assert_eq!(stats_tok.instances, stats_man.instances);
    assert_eq!(stats_str.instances, stats_man.instances);
}

#[test]
fn inline_ui_async_click_submit_async_button_and_action_button_work_end_to_end() {
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{ActionState, create_async_action};
    use iney_runtime::{reset_local_executor, sleep};
    use std::time::Duration;

    reset_runtime();
    reset_local_executor();

    let fetched = create_signal(String::new());
    let submitted = create_signal(String::new());
    let save_action = create_async_action(move |()| async move {
        sleep(Duration::from_millis(8)).await;
        Ok::<_, String>(42_u32)
    });
    let save_check = save_action.clone();

    let mut app = HeadlessApp::new(640, 320, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark(false));
        provide_context(theme);
        ui! {
            col(w = 100%, h = 100%, padding = 16px, gap = 12px)
                row(gap = 8px)
                    async_button(
                        "Загрузить",
                        loading_label = "Загрузка…",
                        variant = primary,
                        @click_async = {
                            sleep(Duration::from_millis(10)).await;
                            fetched.set(String::from("loaded"));
                        }
                    )
                    action_button("Сохранить", action = save_action, variant = secondary)
                text_input(
                    "Сообщение",
                    w = 260px,
                    h = 36px,
                    @submit_async(msg) = {
                        sleep(Duration::from_millis(8)).await;
                        submitted.set(format!("ok:{msg}"));
                    }
                )
        }
    });

    app.render_frame().expect("frame 0");

    // 1. Click async_button -> loads asynchronously and sets `fetched`.
    let load_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Загрузить")
        })
        .map(|(id, _)| id)
        .expect("async_button");
    app.click(app.scene().node_rect(load_id).center());
    app.render_frame().expect("loading frame");
    assert!(
        app.scene()
            .node(load_id)
            .expect("load")
            .semantics
            .disabled()
    );
    assert!(app.wait_until(Duration::from_millis(200), || fetched.get() == "loaded"));

    // 2. Click action_button -> dispatches AsyncAction -> Success(42).
    let save_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Сохранить")
        })
        .map(|(id, _)| id)
        .expect("action_button");
    app.click(app.scene().node_rect(save_id).center());
    assert!(app.wait_until(Duration::from_millis(200), || {
        matches!(save_check.get(), ActionState::Success(42))
    }));

    // 3. Submit text_input via `@submit_async(msg)` -> delivers owned String across await!
    let inp_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::TextInput)
        .map(|(id, _)| id)
        .expect("text_input");
    app.click(app.scene().node_rect(inp_id).center());
    app.type_text("привет");
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert!(app.wait_until(Duration::from_millis(200), || {
        submitted.get() == "ok:привет"
    }));
}

#[test]
fn dsl_regressions_when_child_visible_button_variant_parity_and_async_button_unmount() {
    use iney_core::scene::NodeContent;
    use iney_math::Point;
    use iney_render::Brush;
    use iney_runtime::{reset_local_executor, sleep};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct DropCounter(Arc<AtomicUsize>);
    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    reset_runtime();
    reset_local_executor();

    let outer = create_signal(false);
    let inner = create_signal(false);
    let secret_clicks = create_signal(0_u32);
    let static_hidden_clicks = create_signal(0_u32);
    let dropped = Arc::new(AtomicUsize::new(0));
    let dropped_cap = Arc::clone(&dropped);

    let tokens = ThemeTokens::dark(false);
    let mut app = HeadlessApp::new(720, 420, 1.0, tokens.bg, move |_, _| {
        let theme = Theme::new(tokens);
        provide_context(theme);
        let drop_arc = Arc::clone(&dropped_cap);

        let upload_handler = move || {
            let guard = DropCounter(Arc::clone(&drop_arc));
            async move {
                let _guard = guard;
                sleep(Duration::from_secs(60)).await;
            }
        };

        ui! {
            col(w = 100%, h = 100%, padding = 16px, gap = 10px)
                // Regression 1: `when` + child `visible = @...` must compose with logical AND!
                when outer.get()
                    button(
                        "Secret Action",
                        variant = primary,
                        visible = @inner.get(),
                        @click = secret_clicks.update(|c| *c += 1)
                    )
                // Also verify `when` + static `visible = false` stays hidden even when `outer == true`.
                when outer.get()
                    button(
                        "Always Hidden",
                        visible = false,
                        @click = static_hidden_clicks.update(|c| *c += 1)
                    )
                // Regression 2: adding `rounded` or label styling to `danger`/`lg` button preserves color, size & aria_label!
                row(gap = 10px)
                    button("Delete", variant = danger, size = lg)
                    button("Delete", variant = danger, size = lg, rounded = 14px)
                    button("Delete", variant = danger, size = lg, rounded = 14px, font_weight = 700)
                // Regression 3: unmounting `async_button` while loading must not panic in RefCell!
                async_button(
                    "Upload",
                    loading_label = "Uploading…",
                    variant = danger,
                    size = lg,
                    rounded = 12px,
                    on_click_async = upload_handler
                )
        }
    });

    app.render_frame().expect("frame 0");

    // Locate all nodes by structure/label.
    let root = app.scene().root().expect("root");
    let root_children = app.scene().node(root).expect("root node").children.clone();
    let secret_id = root_children[0];
    let always_hidden_id = root_children[1];
    let btn_row = root_children[2];
    let btn_row_children = app.scene().node(btn_row).expect("btn row").children.clone();
    let ref_id = btn_row_children[0];
    let rounded_id = btn_row_children[1];
    let custom_id = btn_row_children[2];
    let upload_id = root_children[3];

    // ---- Verify Regression 1 (`when` + child `visible`) ----
    assert!(!app.scene().node(secret_id).expect("secret").is_visible());
    // Flip inner=true while outer=false: child MUST remain invisible and receive ZERO clicks!
    inner.set(true);
    app.render_frame().expect("inner true while outer false");
    assert!(
        !app.scene().node(secret_id).expect("secret").is_visible(),
        "child visible=@inner must not unhide when enclosing `when` is false"
    );
    app.click(Point::new(40.0, 28.0));
    assert_eq!(
        secret_clicks.get(),
        0,
        "hidden `when` child must not receive clicks"
    );

    // Flip outer=true while inner=true: now it becomes visible and clickable!
    outer.set(true);
    app.render_frame().expect("both true");
    assert!(app.scene().node(secret_id).expect("secret").is_visible());
    assert!(
        !app.scene()
            .node(always_hidden_id)
            .expect("static hidden")
            .is_visible(),
        "static `visible = false` child must remain hidden even when `when` is true"
    );
    let secret_rect = app.scene().node_rect(secret_id);
    app.click(secret_rect.center());
    assert_eq!(secret_clicks.get(), 1);

    // Flip outer=false again while inner=true -> hides again cleanly.
    outer.set(false);
    app.render_frame().expect("outer false again");
    assert!(!app.scene().node(secret_id).expect("secret").is_visible());

    // ---- Verify Regression 2 (button danger/lg + rounded/font_weight parity) ----
    let ref_node = app.scene().node(ref_id).expect("ref btn");
    let rnd_node = app.scene().node(rounded_id).expect("rounded btn");
    let cst_node = app.scene().node(custom_id).expect("custom btn");

    assert_eq!(ref_node.semantics.label(), Some("Delete"));
    assert_eq!(
        rnd_node.semantics.label(),
        Some("Delete"),
        "adding `rounded` must preserve accessible name"
    );
    assert_eq!(
        cst_node.semantics.label(),
        Some("Delete"),
        "custom-styled DSL button must preserve accessible name"
    );

    for (name, node) in [
        ("ref", ref_node),
        ("rounded", rnd_node),
        ("custom", cst_node),
    ] {
        assert_eq!(
            node.style.background(),
            Some(Brush::Solid(tokens.danger)),
            "{name} danger button must keep `tokens.danger` background"
        );
        assert_eq!(node.style.padding.left, 18.0, "{name} lg px");
        assert_eq!(node.style.padding.top, 11.0, "{name} lg py");
        let label_child = app.scene().node(node.children[0]).expect("label child");
        match &label_child.content {
            NodeContent::Text(t) => {
                assert_eq!(t.style.size, 14.0, "{name} lg font_size");
                assert_eq!(t.style.color, tokens.danger_fg, "{name} danger text color");
            }
            other => panic!("expected Text child for {name}, got {other:?}"),
        }
    }
    assert_eq!(rnd_node.style.corners.top_left, 14.0);
    assert_eq!(cst_node.style.corners.top_left, 14.0);

    let ref_rect = app.scene().node_rect(ref_id);
    let rnd_rect = app.scene().node_rect(rounded_id);
    let cst_rect = app.scene().node_rect(custom_id);
    assert!((ref_rect.width() - rnd_rect.width()).abs() < 0.5);
    assert!((ref_rect.height() - rnd_rect.height()).abs() < 0.5);
    assert!((ref_rect.height() - cst_rect.height()).abs() < 0.5);

    // ---- Verify Regression 3 (unmount `async_button` mid-load -> no RefCell panic & cancels task!) ----
    let upload_rect = app.scene().node_rect(upload_id);
    app.click(upload_rect.center());
    app.render_frame().expect("upload loading frame");
    assert!(
        app.scene()
            .node(upload_id)
            .expect("upload")
            .semantics
            .disabled()
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 0);

    // Removing the loading `async_button` from the scene must NOT panic in `ResetGuard::drop`
    // and must immediately drop/cancel the in-flight future!
    app.scene_mut().remove_subtree(upload_id);
    app.tick_async();
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "unmounting loading async_button must cancel task without RefCell panic"
    );
}
