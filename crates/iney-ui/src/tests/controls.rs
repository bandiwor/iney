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
