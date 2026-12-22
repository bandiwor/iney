//! Code editor, tab bar, dynamic command palette, and mouse/gutter selection tests.

use crate::*;

#[test]
fn code_editor_tab_bar_and_keyboard_command_palette_work_end_to_end() {
    use iney_core::{HeadlessApp, Role, col};
    use iney_math::Color;
    use iney_platform::{Key, Modifiers, MouseButton};
    use iney_reactive::{create_signal, reset_runtime};
    use iney_text::{Diagnostic, DiagnosticSeverity, SyntaxLanguage};
    use std::cell::Cell;
    use std::rc::Rc;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let editor_state = CodeEditorState::new(
        "fn hello() {\n    let msg = \"hi\";\n    println!(\"{msg}\");\n}",
        SyntaxLanguage::Rust,
    );
    editor_state.set_diagnostics(vec![Diagnostic {
        range: 17..20,
        severity: DiagnosticSeverity::Warning,
        message: String::from("unused warning demo"),
    }]);
    let tabs_sig = create_signal(vec![
        TabItem::new("a.rs", "a.rs").with_dirty(true),
        TabItem::new("b.iney", "b.iney"),
    ]);
    let active_tab = create_signal(Some(String::from("a.rs")));
    let palette_open = create_signal(false);
    let ran_cmd = Rc::new(Cell::new(0_u32));
    let ran_cmd_1 = Rc::clone(&ran_cmd);
    let ran_cmd_2 = Rc::clone(&ran_cmd);
    let cmds_sig = create_signal(vec![
        CommandItem::new("First Action", "General", Some("Ctrl+1"), move || {
            ran_cmd_1.set(1);
        }),
        CommandItem::new("Second Action", "Editor", Some("Ctrl+2"), move || {
            ran_cmd_2.set(2);
        }),
    ]);

    let st_view = editor_state.clone();
    let mut app = HeadlessApp::new(900, 600, 1.0, Color::from_hex(0x0010_141E), move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(tab_bar(
                theme,
                tabs_sig,
                active_tab,
                move |id| active_tab.set(Some(id.to_owned())),
                move |id| {
                    tabs_sig.update(|list| list.retain(|t| t.id != id));
                },
                None,
            ))
            .child(code_editor(theme, &st_view, CodeEditorConfig::default()))
            .child(command_palette_dynamic(theme, palette_open, cmds_sig))
    });

    app.render_frame().expect("frame 1");
    assert_eq!(editor_state.line_count.get(), 4);
    assert_eq!(editor_state.warning_count.get(), 1);

    // Focus editor, press Ctrl+D twice on `msg` to edit both occurrences simultaneously!
    editor_state.jump_to_byte(21); // inside `msg` on line 1
    app.render_frame().expect("frame 2");
    app.press_key(
        Key::Character('d'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        None,
    );
    app.press_key(
        Key::Character('d'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        None,
    );
    assert_eq!(editor_state.cursor_count.get(), 2);
    app.press_key(Key::Character('t'), Modifiers::default(), Some("txt"));
    app.render_frame().expect("frame 3");
    assert!(editor_state.text().contains("let txt = \"hi\";"));
    assert!(editor_state.text().contains("println!(\"{txt}\");"));
    assert!(editor_state.dirty.get());

    // Tab indents rather than stealing focus!
    app.press_key(Key::Escape, Modifiers::default(), None); // clear secondary cursor
    assert_eq!(editor_state.cursor_count.get(), 1);
    app.press_key(Key::Tab, Modifiers::default(), None);
    assert!(editor_state.text().contains("txt    "));

    // Middle-click second tab closes it dynamically!
    let second_tab = app
        .scene()
        .iter_nodes()
        .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Tab)
        .nth(1)
        .map(|(id, _)| id)
        .expect("second tab");
    let rect = app.scene().node_rect(second_tab);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Middle, true, rect.center());
    app.render_frame().expect("frame 4");
    assert_eq!(tabs_sig.get().len(), 1);

    // Open Command Palette -> ArrowDown -> Enter executes Second Action purely via keyboard!
    palette_open.set(true);
    app.render_frame().expect("frame 5");
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("frame 6");
    assert!(!palette_open.get());
    assert_eq!(ran_cmd.get(), 2);
}

#[test]
fn code_editor_multiline_mouse_drag_word_triple_and_gutter_selection() {
    use iney_core::{HeadlessApp, col};
    use iney_math::{Color, Point};
    use iney_platform::{CursorShape, Key, Modifiers, MouseButton};
    use iney_reactive::reset_runtime;
    use iney_text::SyntaxLanguage;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let source = "alpha beta gamma\n\nsecond_line here\nthird line end\nfourth final";
    let state = CodeEditorState::new(source, SyntaxLanguage::Rust);
    let st_view = state.clone();
    let cfg = CodeEditorConfig::default();
    let line_h = cfg.line_height;
    let char_w = cfg.font_size * 0.602;
    let code_x0 = 54.0 + 1.0 + 12.0; // gutter + hairline + code_pad_x

    let mut app = HeadlessApp::new(720, 420, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(code_editor(theme, &st_view, cfg))
    });
    app.render_frame().expect("frame 1");

    // 1. Downward multi-line mouse-drag across blank line (line 0 col 6 -> line 2 col 11).
    let p_start = Point::new(code_x0 + 6.0 * char_w, line_h * 0.5);
    let p_mid = Point::new(code_x0 + 2.0 * char_w, line_h * 1.5);
    let p_end = Point::new(code_x0 + 11.0 * char_w, line_h * 2.5);

    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, p_start);
    app.render_frame().expect("after press");
    // Dragging text must keep the I-beam Text cursor (never Grabbing!).
    assert_eq!(app.scene().cursor_shape(), CursorShape::Text);

    app.scene_mut().handle_pointer_move(p_mid);
    app.render_frame().expect("after mid drag");
    assert_eq!(app.scene().cursor_shape(), CursorShape::Text);

    app.scene_mut().handle_pointer_move(p_end);
    app.render_frame().expect("after end drag");
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, p_end);
    app.render_frame().expect("after release");

    assert_eq!(
        state.selected_text(),
        "beta gamma\n\nsecond_line",
        "downward mouse drag must select continuously across blank and multi-line text"
    );

    // Ctrl+C copies the multi-line dragged selection to the OS clipboard buffer!
    app.press_key(
        Key::Character('c'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        None,
    );
    assert_eq!(
        app.scene_mut().take_clipboard_write().as_deref(),
        Some("beta gamma\n\nsecond_line")
    );

    // 2. Upward multi-line mouse-drag (line 3 col 10 -> line 2 col 0).
    let up_start = Point::new(code_x0 + 10.0 * char_w, line_h * 3.5);
    let up_end = Point::new(code_x0, line_h * 2.5);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, up_start);
    app.render_frame().expect("up press");
    app.scene_mut().handle_pointer_move(up_end);
    app.render_frame().expect("up drag");
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, up_end);
    app.render_frame().expect("up release");

    assert_eq!(
        state.selected_text(),
        "second_line here\nthird line",
        "upward mouse drag must select cleanly from lower line to upper line"
    );

    // 3. Double-click selects word; triple-click selects entire line (including newline)!
    let word_pt = Point::new(code_x0 + 2.0 * char_w, line_h * 0.5);
    app.click(word_pt);
    app.render_frame().expect("click 1");
    app.click(word_pt);
    app.render_frame().expect("click 2");
    assert_eq!(state.selected_text(), "alpha");
    app.click(word_pt);
    app.render_frame().expect("click 3");
    assert_eq!(state.selected_text(), "alpha beta gamma\n");

    // 4. Gutter click & drag selects whole lines cleanly!
    let g0 = Point::new(20.0, line_h * 2.5);
    let g1 = Point::new(20.0, line_h * 3.5);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, g0);
    app.render_frame().expect("gutter down");
    app.scene_mut().handle_pointer_move(g1);
    app.render_frame().expect("gutter drag");
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, g1);
    app.render_frame().expect("gutter up");
    assert_eq!(state.selected_text(), "second_line here\nthird line end\n");
}

#[test]
fn code_editor_read_only_ctrl_shift_d_and_set_text_diagnostics_version() {
    use iney_core::{KeyContext, KeyEvent};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::reset_runtime;
    use iney_text::{Diagnostic, DiagnosticSeverity, SyntaxLanguage};

    reset_runtime();
    let state = CodeEditorState::new("foo\nfoo\n", SyntaxLanguage::Rust);
    state.set_diagnostics(vec![Diagnostic {
        range: 0..3,
        severity: DiagnosticSeverity::Error,
        message: String::from("err"),
    }]);
    let diag_ver_before = state.diagnostics_version.get_untracked();

    // Ctrl+Shift+D in read_only mode must NOT duplicate lines and must NOT add a secondary cursor.
    let ro_cfg = CodeEditorConfig {
        read_only: true,
        ..CodeEditorConfig::default()
    };
    let ev = KeyEvent {
        key: Key::Character('d'),
        modifiers: Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
        text: None,
        clipboard_in: None,
    };
    let mut kctx = KeyContext::default();
    assert!(state.handle_key_event(&ev, &mut kctx, ro_cfg));
    assert_eq!(state.text(), "foo\nfoo\n");
    assert_eq!(state.cursor_count.get_untracked(), 1);
    assert_eq!(state.selected_text(), "");

    // set_text clears diagnostics and must bump diagnostics_version so observers refresh.
    state.set_text("bar\nbar\n", SyntaxLanguage::Rust);
    assert!(state.diagnostics_version.get_untracked() > diag_ver_before);
    assert_eq!(state.error_count.get_untracked(), 0);

    // prev_match must safely clamp if active_match was out of bounds.
    state.update_search("bar", false);
    state.active_match.set(99);
    state.prev_match();
    assert_eq!(state.active_match.get_untracked(), 0);
}

#[test]
fn code_editor_minimap_full_drag_tiny_height_zoom_and_long_line_horizontal_scroll() {
    use iney_core::{HeadlessApp, col};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers, MouseButton};
    use iney_reactive::{create_signal, reset_runtime};
    use iney_text::SyntaxLanguage;

    use std::fmt::Write as _;

    // 1. Minimap full-track dragging scrolls smoothly across the middle of the track AND zoom works!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let mut big_doc = String::new();
    for i in 1..=200 {
        let _ = writeln!(big_doc, "pub fn line_{i:03}() -> usize {{ {i} }}");
    }
    let state = CodeEditorState::new(big_doc, SyntaxLanguage::Rust);
    let font_sig = create_signal(13.5_f32);
    let st_view = state.clone();

    let mut app = HeadlessApp::new(720, 420, 1.0, Color::BLACK, move |_, _| {
        let cfg = CodeEditorConfig {
            font_size_signal: Some(font_sig),
            ..CodeEditorConfig::default()
        };
        col()
            .w_full()
            .h_full()
            .child(code_editor(theme, &st_view, cfg))
    });
    app.render_frame().expect("initial big doc");
    assert_eq!(state.scroll_y.get(), 0.0);

    // Grab minimap thumb near the top (y = 20) and drag down slowly by 120px through the middle:
    // scroll_y MUST update continuously right from the middle drag (not only at top/bottom edges)!
    let mini_x = 720.0 - 40.0;
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, Point::new(mini_x, 16.0));
    app.scene_mut()
        .handle_pointer_move(Point::new(mini_x, 90.0));
    app.render_frame().expect("mid drag 1");
    let mid_scroll_1 = state.scroll_y.get();
    app.scene_mut()
        .handle_pointer_move(Point::new(mini_x, 180.0));
    app.render_frame().expect("mid drag 2");
    let mid_scroll_2 = state.scroll_y.get();
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, Point::new(mini_x, 180.0));
    assert!(
        mid_scroll_1 > 50.0 && mid_scroll_2 > mid_scroll_1 + 100.0,
        "dragging minimap thumb across middle must scroll smoothly: y1={mid_scroll_1}, y2={mid_scroll_2}"
    );

    // Mouse-wheel scrolling while hovering over the minimap scrolls the editor smoothly up & down!
    app.scene_mut()
        .handle_pointer_move(Point::new(mini_x, 120.0));
    let before_wheel = state.scroll_y.get();
    app.scene_mut().handle_scroll(0.0, 40.0);
    app.render_frame().expect("minimap wheel down");
    let after_wheel_down = state.scroll_y.get();
    assert!(
        after_wheel_down > before_wheel + 60.0,
        "scrolling mouse wheel down over minimap must scroll editor down: before={before_wheel}, after={after_wheel_down}"
    );
    app.scene_mut().handle_scroll(0.0, -40.0);
    app.render_frame().expect("minimap wheel up");
    let after_wheel_up = state.scroll_y.get();
    assert!(
        after_wheel_up < after_wheel_down - 60.0,
        "scrolling mouse wheel up over minimap must scroll editor up: down={after_wheel_down}, up={after_wheel_up}"
    );

    // Ctrl+= / Ctrl+- / Ctrl+0 zoom updates font_sig cleanly!
    state.focus.focus();
    app.render_frame().expect("focus editor");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('='), ctrl, None);
    app.render_frame().expect("zoom in");
    assert!(font_sig.get() > 13.5);
    app.press_key(Key::Character('-'), ctrl, None);
    app.press_key(Key::Character('-'), ctrl, None);
    app.render_frame().expect("zoom out");
    assert!(font_sig.get() < 13.5);
    app.press_key(Key::Character('0'), ctrl, None);
    app.render_frame().expect("zoom reset");
    assert!((font_sig.get() - 13.5).abs() < 0.01);

    // 2. Tiny minimap height (10px < 18px) must render with zero clamp panic (Report #05)!
    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let tiny_state = CodeEditorState::new("line 1\nline 2\nline 3\n", SyntaxLanguage::Plain);
    let mut tiny_app = HeadlessApp::new(320, 10, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(code_editor(theme, &tiny_state, CodeEditorConfig::default()))
    });
    tiny_app.render_frame().expect("tiny height must not panic");

    // 3. Long line horizontal scroll (Visual-Review V3): End moves caret to col 240+ and scrolls
    // horizontally so distinct suffixes at the far right edge visibly change rendered pixels!
    let render_end = |suffix: &str| -> (f32, Vec<u8>) {
        reset_runtime();
        iney_core::reset_animations();
        let theme = Theme::new(ThemeTokens::dark(false));
        let long_line = format!("let value = \"{}\"; // {suffix}", "a".repeat(220));
        let st = CodeEditorState::new(long_line, SyntaxLanguage::Rust);
        let st_v = st.clone();
        let mut app = HeadlessApp::new(640, 240, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .child(code_editor(theme, &st_v, CodeEditorConfig::default()))
        });
        app.render_frame().expect("frame 0");
        st.focus.focus();
        app.render_frame().expect("focus");
        app.press_key(Key::End, Modifiers::default(), None);
        app.render_frame().expect("after End");
        (st.scroll_x.get(), app.renderer().pixels_rgba8().to_vec())
    };
    let (sx_a, px_a) = render_end("RIGHT_EDGE_ALPHA");
    let (sx_b, px_b) = render_end("OTHER_EDGE_OMEGA");
    assert!(
        sx_a > 500.0 && sx_b > 500.0,
        "End on 240+ char line must scroll horizontally, got sx_a={sx_a}, sx_b={sx_b}"
    );
    assert_ne!(
        px_a, px_b,
        "far-right line suffix must be visibly rendered after horizontal scroll to End"
    );
}

#[test]
fn code_editor_cursor_moves_and_drag_skip_row_rebuilds_and_typing_rebuilds_only_edited_line() {
    use std::collections::HashMap;

    use iney_core::scene::NodeContent;
    use iney_core::{HeadlessApp, NodeId, col};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers, MouseButton};
    use iney_reactive::reset_runtime;
    use iney_text::SyntaxLanguage;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let src: String = (0..120)
        .map(|i| format!("pub fn line_item_{i}(val: usize) -> usize {{ val + {i} }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let state = CodeEditorState::new(src, SyntaxLanguage::Rust);
    let st_v = state.clone();
    let cfg = CodeEditorConfig::default();

    let mut app = HeadlessApp::new(820, 420, 1.0, Color::from_hex(0x000D_1117), move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(code_editor(theme, &st_v, cfg))
    });
    app.render_frame().expect("frame 0");
    state.focus.focus();
    app.render_frame().expect("frame focus");

    let snapshot_slots = |app: &HeadlessApp| -> HashMap<usize, NodeId> {
        app.scene()
            .iter_nodes()
            .find_map(|(_, n)| {
                if let NodeContent::VirtualList(vl) = &n.content {
                    Some(vl.visible_slots.clone())
                } else {
                    None
                }
            })
            .expect("code editor virtual list")
    };

    let slots_before = snapshot_slots(&app);
    assert!(slots_before.len() >= 15);

    // 1. Cursor movement (arrows + shift-select) and mouse-drag selection must trigger ZERO row rebuilds!
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::ArrowRight, Modifiers::default(), None);
    app.press_key(
        Key::ArrowDown,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        None,
    );
    app.render_frame().expect("after cursor keys");
    assert_eq!(
        snapshot_slots(&app),
        slots_before,
        "cursor movement & shift selection must NOT rebuild any VirtualList row"
    );

    let line_h = cfg.line_height;
    let char_w = cfg.font_size * 0.602;
    let code_x0 = 54.0 + 1.0 + 12.0;
    let p0 = Point::new(code_x0 + 4.0 * char_w, line_h * 1.5);
    let p1 = Point::new(code_x0 + 18.0 * char_w, line_h * 3.5);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, true, p0);
    app.scene_mut().handle_pointer_move(p1);
    app.scene_mut()
        .handle_pointer_button(MouseButton::Left, false, p1);
    app.render_frame().expect("after drag select");
    assert_eq!(
        snapshot_slots(&app),
        slots_before,
        "mouse-drag selection must NOT rebuild any VirtualList row"
    );
    assert!(state.selected_text().contains("line_item_2"));

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/editor_multiline_selection.png"));
    }

    // 2. Single-line typing on line 1 must rebuild ONLY line 1's VirtualList slot!
    let click_l1 = Point::new(code_x0 + 2.0 * char_w, line_h * 1.5);
    app.click(click_l1);
    app.render_frame().expect("click line 1");
    let before_type = snapshot_slots(&app);
    app.press_key(Key::Character('z'), Modifiers::default(), Some("z"));
    app.render_frame().expect("after type");
    let after_type = snapshot_slots(&app);
    let changed_lines: Vec<usize> = before_type
        .iter()
        .filter_map(|(&idx, &old_id)| (after_type.get(&idx) != Some(&old_id)).then_some(idx))
        .collect();
    assert_eq!(
        changed_lines,
        vec![1],
        "single-line typing must selectively refresh ONLY line 1, got changed={changed_lines:?}"
    );
}

#[test]
fn code_editor_minimap_syncs_short_file_fast_wheel_ctrl_scroll_zoom_and_wide_range() {
    use std::fmt::Write as _;

    use iney_core::{HeadlessApp, col};
    use iney_math::{Color, Point};
    use iney_platform::Modifiers;
    use iney_reactive::{create_signal, reset_runtime};
    use iney_text::SyntaxLanguage;

    reset_runtime();
    iney_core::reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let mut lines = String::new();
    for i in 0..80 {
        let _ = writeln!(lines, "let row_{i} = \"value_{i}\";");
    }
    let state = CodeEditorState::new(lines, SyntaxLanguage::Rust);
    let font_sig = create_signal(18.0_f32);
    let st_view = state.clone();
    let mut app = HeadlessApp::new(720, 540, 1.0, Color::BLACK, move |_, _| {
        let cfg = CodeEditorConfig {
            font_size_signal: Some(font_sig),
            ..CodeEditorConfig::default()
        };
        col()
            .w_full()
            .h_full()
            .child(code_editor(theme, &st_view, cfg))
    });
    app.render_frame().expect("initial frame");

    let editor_x = 240.0;
    let mini_x = 720.0 - 40.0;

    // 1. Minimap wheel scroll moves significantly faster (>= 3.5x) than regular editor wheel scroll!
    app.scene_mut()
        .handle_pointer_move(Point::new(editor_x, 200.0));
    app.scene_mut().handle_scroll(0.0, 20.0);
    app.render_frame().expect("editor wheel");
    let editor_delta = state.scroll_y.get();

    state.scroll_to_offset.set(Some(0.0));
    app.render_frame().expect("reset top");
    assert!(state.scroll_y.get() < 1.0);

    app.scene_mut()
        .handle_pointer_move(Point::new(mini_x, 120.0));
    app.scene_mut().handle_scroll(0.0, 20.0);
    app.render_frame().expect("minimap wheel");
    let minimap_delta = state.scroll_y.get();
    assert!(
        minimap_delta >= editor_delta * 3.5,
        "minimap wheel ({minimap_delta}) must scroll >= 3.5x faster than editor wheel ({editor_delta})"
    );

    // 2. Short/medium file minimap reality sync: 81 lines * 3px = 243px content inside 540px canvas.
    //    Clicking the middle of the rendered code bars (~y=125) lands near ~50% scroll, while
    //    clicking below the rendered code bars (y=360) clamps cleanly to max_scroll (100%)!
    let lh = crate::components::code_editor::line_height_for_font(font_sig.get());
    let max_scroll = (state.line_count.get() as f32 * lh - state.viewport_height.get()).max(1.0);

    app.click(Point::new(mini_x, 125.0));
    app.render_frame().expect("mid minimap click");
    let mid_frac = state.scroll_y.get() / max_scroll;
    assert!(
        (0.32..=0.68).contains(&mid_frac),
        "clicking middle of rendered 81-line code bars must land near 50%, got frac={mid_frac}"
    );

    app.click(Point::new(mini_x, 360.0));
    app.render_frame().expect("bottom minimap click");
    let bot_frac = state.scroll_y.get() / max_scroll;
    assert!(
        bot_frac > 0.95,
        "clicking past end of rendered code bars must reach bottom (100%), got frac={bot_frac}"
    );

    // 3. Ctrl + Scroll over BOTH the code area AND minimap zooms font size WITHOUT scrolling!
    let scroll_before_zoom = state.scroll_y.get();
    app.scene_mut().set_modifiers(Modifiers {
        ctrl: true,
        ..Modifiers::default()
    });
    app.scene_mut()
        .handle_pointer_move(Point::new(editor_x, 200.0));
    app.scene_mut().handle_scroll(0.0, -30.0);
    app.render_frame().expect("ctrl wheel zoom in over editor");
    assert!(
        font_sig.get() > 18.0,
        "Ctrl+Scroll up over editor must increase font size, got {}",
        font_sig.get()
    );

    let after_in = font_sig.get();
    app.scene_mut()
        .handle_pointer_move(Point::new(mini_x, 120.0));
    app.scene_mut().handle_scroll(0.0, 30.0);
    app.render_frame()
        .expect("ctrl wheel zoom out over minimap");
    assert!(
        font_sig.get() < after_in,
        "Ctrl+Scroll down over minimap must decrease font size, got {} (was {after_in})",
        font_sig.get()
    );
    assert!(
        (state.scroll_y.get() - scroll_before_zoom).abs() < lh * 3.0,
        "Ctrl+Scroll must zoom rather than scroll away"
    );

    // 4. Widened font size range supports down to 6.0px and up to 64.0px cleanly without panic!
    for _ in 0..40 {
        app.scene_mut().handle_scroll(0.0, -30.0);
    }
    app.render_frame().expect("max zoom 64px");
    assert!((font_sig.get() - 64.0).abs() < 0.1);

    for _ in 0..60 {
        app.scene_mut().handle_scroll(0.0, 30.0);
    }
    app.render_frame().expect("min zoom 6px");
    assert!((font_sig.get() - 6.0).abs() < 0.1);
}

#[test]
fn code_editor_auto_close_brackets_quotes_plugin_and_custom_plugin_api() {
    use iney_core::{KeyContext, KeyEvent};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use iney_text::{CodeDocument, Cursor, SyntaxLanguage};

    struct ArrowShortcutPlugin;
    impl CodeEditorPlugin for ArrowShortcutPlugin {
        fn id(&self) -> &'static str {
            "arrow-test"
        }

        fn on_char_input(
            &self,
            doc: &mut CodeDocument,
            _lang: SyntaxLanguage,
            ch: char,
            _tab_spaces: usize,
        ) -> PluginAction {
            if ch == '>' && doc.text().ends_with('-') {
                doc.insert_all("> ");
                return PluginAction::MutatedText;
            }
            PluginAction::Pass
        }
    }

    reset_runtime();
    let auto_sig = create_signal(true);
    let cfg = CodeEditorConfig {
        auto_close_signal: Some(auto_sig),
        ..CodeEditorConfig::default()
    };
    let send_char = |st: &CodeEditorState, ch: char| {
        let mut buf = [0_u8; 4];
        let txt = ch.encode_utf8(&mut buf);
        let ev = KeyEvent {
            key: Key::Character(ch),
            modifiers: Modifiers::default(),
            text: Some(txt),
            clipboard_in: None,
        };
        let mut kctx = KeyContext::default();
        assert!(st.handle_key_event(&ev, &mut kctx, cfg));
    };
    let send_key = |st: &CodeEditorState, key: Key| {
        let ev = KeyEvent {
            key,
            modifiers: Modifiers::default(),
            text: None,
            clipboard_in: None,
        };
        let mut kctx = KeyContext::default();
        assert!(st.handle_key_event(&ev, &mut kctx, cfg));
    };

    // 1. Rust: auto-close `()`, `{}`, `""`, overtype closing `)` & `"`, smart Enter `{|}`,
    //    paired Backspace `(|)`, and NEVER auto-close `'` so `'a` lifetimes stay clean!
    let rs = CodeEditorState::new("fn main", SyntaxLanguage::Rust);
    rs.jump_to_byte(7);
    send_char(&rs, '(');
    assert_eq!(rs.text(), "fn main()");
    assert_eq!(rs.cursor_line_col.get(), (1, 9));
    // Overtype closing `)` skips past it cleanly instead of duplicating `))`.
    send_char(&rs, ')');
    assert_eq!(rs.text(), "fn main()");
    assert_eq!(rs.cursor_line_col.get(), (1, 10));

    rs.insert_text(" ");
    send_char(&rs, '{');
    assert_eq!(rs.text(), "fn main() {}");
    // Smart Enter between `{|}` expands cleanly into 3 indented lines!
    send_key(&rs, Key::Enter);
    assert_eq!(rs.text(), "fn main() {\n    \n}");
    assert_eq!(rs.cursor_line_col.get(), (2, 5));

    // Double quotes auto-close + skip-over + paired Backspace!
    send_char(&rs, '"');
    assert_eq!(rs.text(), "fn main() {\n    \"\"\n}");
    send_key(&rs, Key::Backspace);
    assert_eq!(rs.text(), "fn main() {\n    \n}");
    assert!(rs.undo());
    assert_eq!(rs.text(), "fn main() {\n    \"\"\n}");
    send_char(&rs, 'h');
    send_char(&rs, 'i');
    send_char(&rs, '"');
    assert_eq!(rs.text(), "fn main() {\n    \"hi\"\n}");

    // Rust lifetime `'a` must NOT auto-insert a stray closing single quote!
    let lt = CodeEditorState::new("fn f<", SyntaxLanguage::Rust);
    lt.jump_to_byte(5);
    send_char(&lt, '\'');
    send_char(&lt, 'a');
    assert_eq!(lt.text(), "fn f<'a");

    // 2. C (.c/.h): BOTH `"` strings and `'` char literals auto-close cleanly!
    let c_st = CodeEditorState::new("char ch = ", SyntaxLanguage::C);
    c_st.jump_to_byte(10);
    send_char(&c_st, '\'');
    assert_eq!(c_st.text(), "char ch = ''");
    send_char(&c_st, '0');
    send_char(&c_st, '\'');
    assert_eq!(c_st.text(), "char ch = '0'");

    // 3. Multi-cursor selection wrapping: typing `"` then `(` wraps BOTH selections atomically!
    let wrap = CodeEditorState::new("alpha\nbeta", SyntaxLanguage::Rust);
    wrap.with_doc_mut(|doc| {
        doc.set_selection(0, 5);
        doc.add_cursor(Cursor::new(6, 10));
    });
    send_char(&wrap, '"');
    assert_eq!(wrap.text(), "\"alpha\"\n\"beta\"");
    send_char(&wrap, '(');
    assert_eq!(wrap.text(), "\"(alpha)\"\n\"(beta)\"");
    assert!(wrap.undo());
    assert_eq!(wrap.text(), "\"alpha\"\n\"beta\"");

    // 4. Unbalanced closing bracket is NOT skipped (`foo(bar(x|)` + `)` inserts missing `)`!).
    let unbal = CodeEditorState::new("foo(bar(x)", SyntaxLanguage::Rust);
    unbal.jump_to_byte(9); // right before `)`
    send_char(&unbal, ')');
    assert_eq!(unbal.text(), "foo(bar(x))");

    // 5. Reactive toggle disables built-in AutoClosePairsPlugin live!
    auto_sig.set(false);
    let off = CodeEditorState::new("", SyntaxLanguage::Rust);
    send_char(&off, '(');
    send_char(&off, '"');
    assert_eq!(off.text(), "(\"");

    // 6. Custom CodeEditorPlugin can be attached and removed dynamically!
    let custom = CodeEditorState::new("-", SyntaxLanguage::Rust);
    custom.jump_to_byte(1);
    custom.add_plugin(ArrowShortcutPlugin);
    assert!(custom.has_plugin("arrow-test"));
    send_char(&custom, '>');
    assert_eq!(custom.text(), "-> ");
    assert!(custom.remove_plugin("arrow-test"));
    assert!(!custom.has_plugin("arrow-test"));

    // 7. Pressing `"` right before an OPENING quote (`let b = |"a";`) must INSERT `"`, NOT skip!
    auto_sig.set(true);
    let open_q = CodeEditorState::new("let b = \"a\";", SyntaxLanguage::Rust);
    open_q.jump_to_byte(8); // right before opening `"` in `let b = |"a";`
    send_char(&open_q, '"');
    assert_eq!(
        open_q.text(),
        "let b = \"\"a\";",
        "typing `\"` before an opening quote must insert, not skip over"
    );
    assert_eq!(open_q.cursor_line_col.get(), (1, 10));

    // Pressing `"` before a CLOSING quote (`let b = "a|";`) still skips over cleanly.
    let close_q = CodeEditorState::new("let b = \"a\";", SyntaxLanguage::Rust);
    close_q.jump_to_byte(10); // right before closing `"`
    send_char(&close_q, '"');
    assert_eq!(close_q.text(), "let b = \"a\";");
    assert_eq!(close_q.cursor_line_col.get(), (1, 12));

    // 8. `AutoClosePairsPlugin::new().with_quotes(false)` must NOT paired-delete quotes on Backspace!
    let no_q_cfg = CodeEditorConfig {
        auto_close_signal: None,
        ..CodeEditorConfig::default()
    };
    let no_q = CodeEditorState::new("\"\"", SyntaxLanguage::Rust);
    no_q.remove_plugin("auto-close-pairs");
    no_q.add_plugin(AutoClosePairsPlugin::new().with_quotes(false));
    no_q.jump_to_byte(1); // between `"` and `"`
    let bs_ev = KeyEvent {
        key: Key::Backspace,
        modifiers: Modifiers::default(),
        text: None,
        clipboard_in: None,
    };
    let mut kctx = KeyContext::default();
    assert!(no_q.handle_key_event(&bs_ev, &mut kctx, no_q_cfg));
    assert_eq!(
        no_q.text(),
        "\"",
        "Backspace must delete only one quote when with_quotes(false) is set"
    );
}
