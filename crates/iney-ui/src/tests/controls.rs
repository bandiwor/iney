//! Theme WCAG AA contrast, titlebar, form validation, slider drag, menus, selects,
//! reactive light/dark switching, and extended input control edge-case tests.

use crate::*;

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
    let inp_rect = app.scene().node_rect(inp);
    app.click(inp_rect.center());
    app.type_text("invalid");
    app.render_frame().expect("typing frame");
    assert!(
        !app.scene().node(inp).expect("inp").semantics.invalid(),
        "error must not appear prematurely while typing before blur"
    );
    // Blur by clicking blank area -> invalid becomes true.
    app.click(Point::new(10.0, 400.0));
    app.render_frame().expect("blur frame");
    assert!(
        app.scene().node(inp).expect("inp").semantics.invalid(),
        "invalid email must flag aria-invalid after blur"
    );
    // Fix value -> invalid clears immediately.
    app.click(inp_rect.center());
    app.type_text("@iney.dev");
    app.render_frame().expect("fixed frame");
    assert!(
        !app.scene().node(inp).expect("inp").semantics.invalid(),
        "error must clear immediately once corrected"
    );

    // 4. Slider hold-and-drag updates value continuously + Home/End work.
    let sld_rect = app.scene().node_rect(sld);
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

#[test]
fn nested_menu_and_select_have_compact_width_and_render_submenus() {
    use iney_core::{HeadlessApp, NodeId, Role, col, row};
    use iney_reactive::{Signal, create_signal, reset_runtime};
    use std::rc::Rc;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let menu_open = create_signal(false);
    let menu_anchor: Signal<Option<NodeId>> = create_signal(None);
    let sub_clicked = create_signal(false);
    let quality = create_signal(0_usize);

    let mut app = HeadlessApp::new(1120, 760, 1.0, theme.get_untracked().bg, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(24.0)
            .gap(16.0)
            .child(
                row().gap(12.0).child(
                    button(
                        theme,
                        "Nested Menu ▾",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || menu_open.update(|v| *v = !*v),
                    )
                    .capture_id(move |id| menu_anchor.set(Some(id))),
                ),
            )
            .child(col().w(420.0).child(select(
                theme,
                "Quality",
                vec![
                    String::from("2160p 60fps AV1"),
                    String::from("1440p 60fps VP9"),
                ],
                quality,
            )))
            .child(menu(
                theme,
                menu_anchor,
                menu_open,
                vec![
                    MenuEntry::Action {
                        label: String::from("Copy Theme Tokens"),
                        shortcut: Some(String::from("Ctrl+C")),
                        on_select: Rc::new(|| {}),
                    },
                    MenuEntry::Submenu {
                        label: String::from("Export Snapshot"),
                        items: vec![
                            MenuEntry::Action {
                                label: String::from("PNG (Lossless)"),
                                shortcut: None,
                                on_select: Rc::new(move || sub_clicked.set(true)),
                            },
                            MenuEntry::Action {
                                label: String::from("WebP"),
                                shortcut: None,
                                on_select: Rc::new(|| {}),
                            },
                        ],
                    },
                ],
            ))
    });
    app.render_frame().expect("frame 0");

    // 1. Click "Nested Menu ▾" -> root menu opens with compact width (NOT full screen 1096px!).
    let trigger_id = menu_anchor.get_untracked().expect("menu trigger");
    let trigger_rect = app.scene().node_rect(trigger_id);
    app.click(trigger_rect.center());
    let stats_before_sub = app.render_frame().expect("root menu frame");
    assert!(menu_open.get(), "root menu must open on trigger click");

    let visible_menus: Vec<NodeId> = app
        .scene()
        .iter_nodes()
        .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(visible_menus.len(), 1, "only root menu should be open");
    let root_menu_rect = app.scene().node_rect(visible_menus[0]);
    assert!(
        root_menu_rect.width() >= 215.0 && root_menu_rect.width() <= 325.0,
        "root menu must be compact, got width {}",
        root_menu_rect.width()
    );

    // 2. Hover "Export Snapshot ▸" (2nd child of root menu) -> submenu opens & paints!
    let export_item = app
        .scene()
        .node(visible_menus[0])
        .expect("root menu")
        .children[1];
    let export_rect = app.scene().node_rect(export_item);
    app.scene_mut().handle_pointer_move(export_rect.center());
    let stats_with_sub = app.render_frame().expect("submenu frame");
    assert!(
        stats_with_sub.instances > stats_before_sub.instances,
        "nested submenu must actually paint instances into DisplayList ({} vs {})",
        stats_with_sub.instances,
        stats_before_sub.instances
    );

    let visible_menus_after: Vec<NodeId> = app
        .scene()
        .iter_nodes()
        .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        visible_menus_after.len(),
        2,
        "both parent menu and nested submenu must be visible"
    );
    let sub_menu_id = visible_menus_after
        .into_iter()
        .find(|&id| id != visible_menus[0])
        .expect("sub menu");
    let sub_rect = app.scene().node_rect(sub_menu_id);
    assert!(
        sub_rect.width() >= 215.0 && sub_rect.width() <= 325.0,
        "submenu must be compact, got width {}",
        sub_rect.width()
    );
    assert!(
        sub_rect.left() >= root_menu_rect.right() - 2.0,
        "submenu must sit to the right of parent menu: sub={sub_rect:?}, parent={root_menu_rect:?}"
    );

    // Save visual snapshot of open nested menu for inspection.
    let _ = app.save_png(std::env::temp_dir().join("iney-nested-menu-test.png"));

    // 3. Click "PNG (Lossless)" inside submenu -> action fires & closes the entire menu chain!
    let png_item = app
        .scene()
        .node(sub_menu_id)
        .expect("sub")
        .children
        .first()
        .copied()
        .expect("first submenu item");
    let png_rect = app.scene().node_rect(png_item);
    app.click(png_rect.center());
    app.render_frame().expect("after submenu click");
    assert!(sub_clicked.get(), "submenu action must fire on click");
    assert!(
        !menu_open.get(),
        "selecting submenu action must close entire menu chain"
    );

    // 4. Select dropdown also renders compact (NOT full window width).
    let select_trigger = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Quality")
        })
        .map(|(id, _)| id)
        .expect("select trigger");
    let sel_trig_rect = app.scene().node_rect(select_trigger);
    app.click(sel_trig_rect.center());
    app.render_frame().expect("select open frame");
    let sel_menu = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .expect("select menu");
    let sel_menu_rect = app.scene().node_rect(sel_menu);
    assert!(
        sel_menu_rect.width() <= 365.0,
        "select dropdown must not stretch full screen, got width {}",
        sel_menu_rect.width()
    );
}

#[test]
fn light_theme_hover_active_and_input_text_colors_update_reactively() {
    use iney_core::scene::NodeContent;
    use iney_core::{HeadlessApp, Role, col};
    use iney_math::Point;
    use iney_reactive::{create_signal, reset_runtime};

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let query = create_signal(String::new());

    let mut app = HeadlessApp::new(640, 360, 1.0, theme.get_untracked().bg, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(16.0)
            .gap(12.0)
            .bind_bg(move || theme.get().bg)
            .child(button(
                theme,
                "Secondary",
                ButtonVariant::Secondary,
                ButtonSize::Md,
                || {},
            ))
            .child(search_input(theme, "Search...", query))
    });
    app.render_frame().expect("dark frame");

    let sec_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Button && n.semantics.label() == Some("Secondary"))
        .map(|(id, _)| id)
        .expect("Secondary button");
    let input_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::TextInput)
        .map(|(id, _)| id)
        .expect("TextInput");

    let sec_rect = app.scene().node_rect(sec_id);
    let sample_pt = Point::new(sec_rect.left() + 6.0, sec_rect.top() + 6.0);
    app.scene_mut().handle_pointer_move(sec_rect.center());
    app.render_frame().expect("dark hover frame");
    let dark_px = app
        .renderer()
        .pixel_at(sample_pt.x as u32, sample_pt.y as u32);
    assert!(
        dark_px[0] < 95 && dark_px[1] < 95 && dark_px[2] < 105,
        "dark hovered Secondary pixel should be dark, got {dark_px:?}"
    );

    // Toggle to Light mode while hovering -> pixel becomes bright light cool-gray (NOT dark)!
    theme.toggle_scheme(255.0);
    app.render_frame().expect("light hover frame");
    let light_px = app
        .renderer()
        .pixel_at(sample_pt.x as u32, sample_pt.y as u32);
    assert!(
        light_px[0] > 205 && light_px[1] > 205 && light_px[2] > 210,
        "light hovered Secondary pixel must be bright light surface (NOT dark!), got {light_px:?}"
    );

    let inp_color = match &app.scene().node(input_id).expect("input").content {
        NodeContent::TextInput(d) => d.style.color,
        _ => panic!("expected TextInput content"),
    };
    assert!(
        inp_color.relative_luminance() < 0.15,
        "TextInput text color must switch to dark ink in Light mode, got lum={}",
        inp_color.relative_luminance()
    );
}

#[test]
fn extended_controls_keyboard_stepping_and_overflow_safety() {
    use iney_core::{HeadlessApp, Role, col};
    use iney_math::Color;
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let seg = create_signal(0_usize);
    let stepper_val = create_signal(i32::MAX - 1);

    let mut app = HeadlessApp::new(640, 320, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(16.0)
            .gap(12.0)
            .child(segmented_control(theme, &["One", "Two", "Three"], seg))
            .child(number_stepper(
                theme,
                "Bounds",
                stepper_val,
                i32::MAX,
                0, // reversed bounds must normalize instead of panicking
                10,
            ))
    });
    app.render_frame().expect("frame 0");

    // Repeated ArrowRight on focused tab 0 must advance 0 -> 1 -> 2 -> 0 cleanly.
    let first_tab = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Tab && n.semantics.label() == Some("One"))
        .map(|(id, _)| id)
        .expect("tab One");
    app.scene_mut().set_focus(Some(first_tab), true);
    app.press_key(Key::ArrowRight, Modifiers::default(), None);
    assert_eq!(seg.get(), 1);
    app.press_key(Key::ArrowRight, Modifiers::default(), None);
    assert_eq!(seg.get(), 2);

    // Increase button supports keyboard stepping and saturates without i32 overflow or reversed-bound panic.
    let inc_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Increase value"))
        .map(|(id, _)| id)
        .expect("Increase value button");
    app.scene_mut().set_focus(Some(inc_btn), true);
    app.press_key(Key::ArrowUp, Modifiers::default(), None);
    assert_eq!(stepper_val.get(), i32::MAX);
}

#[test]
fn dynamic_command_palette_clamps_selection_when_commands_shrink() {
    use iney_core::{HeadlessApp, col};
    use iney_math::Color;
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use std::cell::Cell;
    use std::rc::Rc;

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let open = create_signal(true);
    let ran = Rc::new(Cell::new(0_u32));
    let r1 = Rc::clone(&ran);
    let r2 = Rc::clone(&ran);
    let r3 = Rc::clone(&ran);
    let cmds = create_signal(vec![
        CommandItem::new("Alpha", "Cat", None, move || r1.set(1)),
        CommandItem::new("Beta", "Cat", None, move || r2.set(2)),
        CommandItem::new("Gamma", "Cat", None, move || r3.set(3)),
    ]);

    let mut app = HeadlessApp::new(720, 480, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(command_palette_dynamic(theme, open, cmds))
    });
    app.render_frame().expect("frame 0");

    // Advance selection to index 2 ("Gamma"), then shrink command list to 1 item ("Only").
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    let r_only = Rc::clone(&ran);
    cmds.set(vec![CommandItem::new("Only", "Cat", None, move || {
        r_only.set(99);
    })]);
    app.render_frame().expect("after shrink");

    // ArrowUp + Enter must stay valid and execute the remaining command cleanly.
    app.press_key(Key::ArrowUp, Modifiers::default(), None);
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("after enter");
    assert_eq!(ran.get(), 99);
    assert!(!open.get());
}

#[test]
fn ui_review_regressions_toast_dialog_select_palette_and_slider() {
    use iney_core::{HeadlessApp, Role, col, row, text};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers, MouseButton};
    use iney_reactive::{create_signal, reset_runtime};
    use std::cell::Cell;
    use std::rc::Rc;

    // 1. Toast must stay compact (never full-screen width) and consume 0px when hidden.
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let toast_sig = create_signal(Some(ToastItem {
        id: 1,
        message: String::from("Saved to disk"),
        tone: ToastTone::Success,
    }));
    let mut app = HeadlessApp::new(1280, 780, 1.0, Color::BLACK, move |_, _| {
        toast_layer(col().w_full().h_full(), toast_banner(theme, toast_sig))
    });
    app.render_frame().expect("toast visible");
    let toast_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.live != iney_core::LivePoliteness::Off)
        .map(|(id, _)| id)
        .expect("toast banner node");
    let toast_rect = app.scene().node_rect(toast_id);
    assert!(
        toast_rect.width() > 80.0 && toast_rect.width() < 460.0,
        "toast must be compact, not full-screen: got {}px",
        toast_rect.width()
    );
    toast_sig.set(None);
    app.render_frame().expect("toast hidden");
    assert_eq!(app.scene().node_rect(toast_id).width(), 0.0);

    // 2. Dialog with tall body (24 lines) in 600x360 must scroll body and keep footer full height!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let open = create_signal(true);
    let mut app = HeadlessApp::new(600, 360, 1.0, Color::BLACK, move |_, _| {
        let mut body = col().w_full().gap(6.0);
        for i in 1..=24 {
            body = body.child(text(format!("Long detail line #{i}")).font_size(14.0));
        }
        let footer = row()
            .w_full()
            .justify(iney_core::Justify::End)
            .gap(8.0)
            .child(
                button(
                    theme,
                    "Apply Details",
                    ButtonVariant::Primary,
                    ButtonSize::Md,
                    || {},
                )
                .aria_label("Apply Details"),
            );
        col()
            .w_full()
            .h_full()
            .child(dialog(theme, open, "Details", body, footer))
    });
    app.render_frame().expect("dialog overflow");
    let apply_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Apply Details"))
        .map(|(id, _)| id)
        .expect("Apply Details button");
    let apply_rect = app.scene().node_rect(apply_id);
    assert!(
        apply_rect.height() >= 30.0 && apply_rect.bottom() <= 360.0,
        "dialog footer must stay full-height inside viewport, got {apply_rect:?}"
    );

    // 3. Select with 40 options in 600x480 must scroll via mouse wheel & keyboard to Preset 40!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let selected = create_signal(0_usize);
    let opts: Vec<String> = (1..=40).map(|i| format!("Preset {i}")).collect();
    let mut app = HeadlessApp::new(600, 480, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(20.0)
            .child(select(theme, "Preset", opts.clone(), selected))
    });
    app.render_frame().expect("select closed");
    let trigger_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Preset"))
        .map(|(id, _)| id)
        .expect("select trigger");
    app.scene_mut().set_focus(Some(trigger_id), true);
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // opens dropdown
    app.press_key(Key::End, Modifiers::default(), None); // jumps to Preset 40 & scrolls!
    app.render_frame().expect("select end");
    let last_item_y = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && matches!(&n.content, iney_core::scene::NodeContent::Text(d) if d.text == "Preset 40")
        })
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("Preset 40 visible");
    assert!(
        last_item_y.top() >= 0.0 && last_item_y.bottom() <= 480.0,
        "Select End navigation must scroll Preset 40 inside viewport, got {last_item_y:?}"
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert_eq!(selected.get(), 39);

    // 4. Command palette ArrowDown across 30 commands must scroll command #30 into visible viewport!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let open = create_signal(true);
    let ran = Rc::new(Cell::new(0_usize));
    let cmds: Vec<CommandItem> = (1..=30)
        .map(|i| {
            let r = Rc::clone(&ran);
            CommandItem::new(format!("Command #{i}"), "Tools", None, move || r.set(i))
        })
        .collect();
    let mut app = HeadlessApp::new(640, 540, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(command_palette(theme, open, cmds.clone()))
    });
    app.render_frame().expect("palette 0");
    for _ in 0..29 {
        app.press_key(Key::ArrowDown, Modifiers::default(), None);
    }
    app.render_frame().expect("palette 29");
    let cmd30_rect = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Command #30"))
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("Command #30 node");
    assert!(
        cmd30_rect.top() >= 0.0 && cmd30_rect.bottom() <= 540.0,
        "ArrowDown must scroll Command #30 into visible viewport, got {cmd30_rect:?}"
    );

    // 5. Slider(0, 10, 3): clicking 1px from right edge must reach max (10.0) just like End key!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let sval = create_signal(0.0_f32);
    let mut app = HeadlessApp::new(400, 160, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .p(20.0)
            .child(slider(theme, "Step3", 0.0, 10.0, 3.0, sval))
    });
    app.render_frame().expect("slider frame");
    let slider_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Slider)
        .map(|(id, _)| id)
        .expect("slider node");
    let srect = app.scene().node_rect(slider_id);
    let right_pt = Point::new(srect.right() - 1.0, srect.top() + srect.height() * 0.5);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, right_pt);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, right_pt);
    assert!(
        (sval.get() - 10.0).abs() < 0.01,
        "mouse click at right edge of slider(0, 10, 3) must reach max 10.0, got {}",
        sval.get()
    );
}

#[test]
fn tooltips_wcag_hover_focus_escape_single_active_and_breadcrumb_alignment() {
    use std::cell::Cell;
    use std::rc::Rc;

    use iney_core::{AnchorPlacement, HeadlessApp, Role, col, row};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers, MouseButton};
    use iney_reactive::reset_runtime;

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let btn1_hover_preserved = Rc::new(Cell::new(false));
    let h1 = Rc::clone(&btn1_hover_preserved);
    let btn1_clicked = Rc::new(Cell::new(0_u32));
    let c1 = Rc::clone(&btn1_clicked);

    let mut app = HeadlessApp::new(720, 400, 1.0, Color::BLACK, move |_, _| {
        let t1 = with_tooltip_config(
            theme,
            tool_button(theme, Icon::Save, "Save", move || c1.set(c1.get() + 1))
                .also_on_hover(move |h| h1.set(h)),
            "Save file",
            TooltipConfig::new().bottom().shortcut("Ctrl+S").delay_ms(0),
        );
        let t2 = with_tooltip_config(
            theme,
            tool_button(theme, Icon::Folder, "Open folder", || {}),
            "Open folder",
            TooltipConfig::new().right().delay_ms(0),
        );
        let crumbs = breadcrumb(
            theme,
            vec![
                (String::from("crates"), Rc::new(|| {})),
                (String::from("iney-ui"), Rc::new(|| {})),
                (String::from("overlays.rs"), Rc::new(|| {})),
            ],
        );
        col()
            .w_full()
            .h_full()
            .p(28.0)
            .gap(20.0)
            .child(row().gap(24.0).align_center().child(t1).child(t2))
            .child(crumbs)
    });
    app.render_frame().expect("tooltip + breadcrumb frame");

    // 1. Breadcrumbs: every link, chevron wrapper, and leaf sits on the exact same vertical midline!
    let link_ys: Vec<f32> = app
        .scene()
        .iter_nodes()
        .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Link)
        .map(|(id, _)| app.scene().node_rect(id).center().y)
        .collect();
    assert_eq!(link_ys.len(), 2);
    let leaf_y = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && matches!(&n.content, iney_core::scene::NodeContent::Text(t) if t.text == "overlays.rs")
        })
        .map(|(id, _)| app.scene().node_rect(id).center().y)
        .expect("leaf breadcrumb text");
    for y in link_ys {
        assert!(
            (y - leaf_y).abs() <= 1.0,
            "breadcrumb link center y={y} must align vertically with leaf y={leaf_y}"
        );
    }

    // 2. Hovering trigger 1 opens its tooltip AND preserves its own hover handler!
    let save_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Button && n.semantics.label() == Some("Save"))
        .map(|(id, _)| id)
        .expect("Save button");
    let open_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.semantics.role == Role::Button && n.semantics.label() == Some("Open folder")
        })
        .map(|(id, _)| id)
        .expect("Open folder button");
    let save_rect = app.scene().node_rect(save_btn);
    let open_rect = app.scene().node_rect(open_btn);

    let visible_tooltips = |app: &HeadlessApp| -> Vec<iney_core::NodeId> {
        app.scene()
            .iter_nodes()
            .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Tooltip)
            .map(|(id, _)| id)
            .collect()
    };
    assert_eq!(visible_tooltips(&app).len(), 0);

    app.scene_mut().handle_pointer_move(save_rect.center());
    app.render_frame().expect("hover save");
    assert!(
        btn1_hover_preserved.get(),
        "trigger hover must not be clobbered"
    );
    let tips1 = visible_tooltips(&app);
    assert_eq!(tips1.len(), 1);
    let tip1_rect = app.scene().node_rect(tips1[0]);
    assert!(
        tip1_rect.top() >= save_rect.bottom(),
        "Bottom tooltip must sit below trigger: tip={tip1_rect:?}, btn={save_rect:?}"
    );

    // 3. Moving pointer onto the tooltip itself keeps it open (WCAG 1.4.13 Hoverable)
    //    and clicking the tooltip does NOT accidentally click the underlying Save button!
    app.scene_mut().handle_pointer_move(tip1_rect.center());
    app.render_frame().expect("hover tooltip content");
    assert_eq!(visible_tooltips(&app).len(), 1);
    app.click(tip1_rect.center());
    app.render_frame().expect("click tooltip");
    assert_eq!(
        btn1_clicked.get(),
        0,
        "clicking tooltip must not click trigger"
    );

    // 4. Escape dismisses the tooltip immediately without moving pointer (WCAG 1.4.13 Dismissible).
    app.scene_mut().handle_pointer_move(save_rect.center());
    app.render_frame().expect("re-hover save");
    assert_eq!(visible_tooltips(&app).len(), 1);
    app.press_key(Key::Escape, Modifiers::default(), None);
    app.render_frame().expect("after escape");
    assert_eq!(visible_tooltips(&app).len(), 0);

    // 5. Moving to trigger 2 opens tooltip 2 to the Right, and popover="hint" ensures <= 1 visible.
    app.scene_mut().handle_pointer_move(open_rect.center());
    app.render_frame().expect("hover open");
    let tips2 = visible_tooltips(&app);
    assert_eq!(tips2.len(), 1);
    let tip2_rect = app.scene().node_rect(tips2[0]);
    assert!(
        tip2_rect.left() >= open_rect.right(),
        "Right tooltip must sit to the right of trigger: tip={tip2_rect:?}, btn={open_rect:?}"
    );

    // 6. Clicking trigger 1 dismisses tooltip cleanly and invokes Save action.
    app.scene_mut().handle_pointer_move(save_rect.center());
    app.render_frame().expect("hover save again");
    assert_eq!(visible_tooltips(&app).len(), 1);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, save_rect.center());
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, save_rect.center());
    app.render_frame().expect("after click save");
    assert_eq!(btn1_clicked.get(), 1);
    assert_eq!(visible_tooltips(&app).len(), 0);

    // 7. Pointer leave + Keyboard Tab opens tooltip on focus_visible!
    app.scene_mut().handle_pointer_move(Point::new(1.0, 1.0));
    app.render_frame().expect("pointer away");
    app.press_key(Key::Tab, Modifiers::default(), None);
    app.render_frame().expect("tab focus");
    assert_eq!(visible_tooltips(&app).len(), 1);

    // 8. Light theme tooltip must use bright light elevated surface + dark readable ink (not dark charcoal!).
    theme.set(ThemeTokens::light(false));
    app.render_frame().expect("light theme tooltip");
    let light_tip = visible_tooltips(&app)[0];
    let tip_bg = app
        .scene()
        .node(light_tip)
        .expect("light tooltip node")
        .style
        .bg_color;
    assert!(
        tip_bg.r > 0.85 && tip_bg.g > 0.85 && tip_bg.b > 0.85,
        "light theme tooltip background must be bright light surface, got {tip_bg:?}"
    );
    let tip_text_color = app
        .scene()
        .iter_nodes()
        .find_map(|(_, n)| {
            if n.is_visible()
                && let iney_core::scene::NodeContent::Text(t) = &n.content
                && t.text == "Save file"
            {
                Some(t.style.color)
            } else {
                None
            }
        })
        .expect("tooltip label text node");
    assert!(
        tip_text_color.r < 0.30 && tip_text_color.g < 0.30 && tip_text_color.b < 0.30,
        "light theme tooltip text must be high-contrast dark ink, got {tip_text_color:?}"
    );
    let _ = AnchorPlacement::Top;
}

#[test]
fn context_menu_cursor_anchor_icons_submenus_keyboard_and_viewport_flip() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use iney_core::{HeadlessApp, Role, col};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::reset_runtime;

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let menu = ContextMenuState::new();
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));

    let mut app = HeadlessApp::new(640, 480, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(context_menu(theme, menu))
    });
    app.render_frame().expect("closed menu frame");
    assert!(!menu.is_open());

    let l_rename = Rc::clone(&log);
    let l_disabled = Rc::clone(&log);
    let l_copy_path = Rc::clone(&log);
    let l_delete = Rc::clone(&log);
    let open_sample = move |pos: Point| {
        let r1 = Rc::clone(&l_rename);
        let r2 = Rc::clone(&l_disabled);
        let r3 = Rc::clone(&l_copy_path);
        let r4 = Rc::clone(&l_delete);
        menu.open_at(
            pos,
            vec![
                ContextMenuItem::header("Actions"),
                ContextMenuItem::action("Rename", move || r1.borrow_mut().push("rename"))
                    .icon(Icon::Edit)
                    .shortcut("F2"),
                ContextMenuItem::action("Disabled Action", move || {
                    r2.borrow_mut().push("disabled");
                })
                .disabled(true),
                ContextMenuItem::separator(),
                ContextMenuItem::submenu(
                    "Copy",
                    vec![
                        ContextMenuItem::action("Copy Path", move || {
                            r3.borrow_mut().push("copy_path");
                        })
                        .icon(Icon::Copy),
                    ],
                )
                .icon(Icon::Copy),
                ContextMenuItem::action("Delete", move || r4.borrow_mut().push("delete"))
                    .icon(Icon::Trash)
                    .danger(true),
            ],
        );
    };

    // 1. Open near bottom-right corner -> menu must stay inside 640x480 viewport!
    open_sample(Point::new(610.0, 440.0));
    app.render_frame().expect("corner menu frame");
    assert!(menu.is_open());
    let menu_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .expect("visible Role::Menu");
    let menu_rect = app.scene().node_rect(menu_id);
    assert!(
        menu_rect.right() <= 640.0 && menu_rect.bottom() <= 480.0 && menu_rect.left() >= 0.0,
        "context menu must flip/clamp inside viewport, got {menu_rect:?}"
    );

    // Every MenuItem and Separator inside a short-label menu must stretch symmetrically to the
    // full inner width of the popover (never stopping short on the right!).
    for (id, n) in app.scene().iter_nodes() {
        if !n.is_visible() {
            continue;
        }
        let r = app.scene().node_rect(id);
        if r.is_empty() {
            continue;
        }
        if n.semantics.role == Role::MenuItem {
            let expected_inner = menu_rect.width() - 10.0; // popover p(5.0)
            assert!(
                (r.width() - expected_inner).abs() <= 2.0,
                "MenuItem {:?} width {} must fill menu inner width {} (menu={menu_rect:?}, item={r:?})",
                n.semantics.label(),
                r.width(),
                expected_inner
            );
        } else if (r.height() - 1.0).abs() < 0.25 && r.width() > 20.0 {
            let left_gap = r.left() - menu_rect.left();
            let right_gap = menu_rect.right() - r.right();
            assert!(
                (left_gap - right_gap).abs() <= 1.5,
                "context menu separator must be centered symmetrically: left_gap={left_gap}, right_gap={right_gap}, sep={r:?}, menu={menu_rect:?}"
            );
        }
    }

    // 2. Keyboard navigation: ArrowDown selects Rename -> ArrowDown skips Disabled Action -> lands on Copy submenu!
    //    ArrowRight opens submenu, Enter activates "Copy Path", and menu closes!
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // Rename
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // Copy (skipping Disabled)
    app.press_key(Key::ArrowRight, Modifiers::default(), None); // Open Copy submenu
    app.render_frame().expect("submenu opened");
    assert!(
        app.scene().iter_nodes().any(|(id, n)| {
            let mut cur = Some(id);
            let mut eff_vis = true;
            while let Some(nid) = cur {
                let Some(node) = app.scene().node(nid) else {
                    eff_vis = false;
                    break;
                };
                if !node.is_visible() {
                    eff_vis = false;
                    break;
                }
                cur = node.parent;
            }
            eff_vis
                && n.semantics.role == Role::MenuItem
                && n.semantics.label() == Some("Copy Path")
        }),
        "ArrowRight on submenu item must display nested submenu items"
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("submenu activated");
    assert!(!menu.is_open());
    assert_eq!(*log.borrow(), vec!["copy_path"]);

    // 3. Reopen and press Escape -> dismisses without running anything.
    open_sample(Point::new(140.0, 120.0));
    app.render_frame().expect("reopened menu");
    assert!(menu.is_open());
    app.press_key(Key::Escape, Modifiers::default(), None);
    app.render_frame().expect("escaped menu");
    assert!(!menu.is_open());
    assert_eq!(*log.borrow(), vec!["copy_path"]);
}
