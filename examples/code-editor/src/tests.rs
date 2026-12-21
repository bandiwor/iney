//! End-to-end headless & pixel-rendering tests for Iney Studio.

use iney::prelude::*;

use crate::build_app;
use crate::views::build_ide_workspace;
use crate::workspace::{SidebarMode, Workspace};

#[test]
fn ide_end_to_end_tabs_multicursor_diagnostics_find_replace_palette_and_detach() {
    let mut test_app = build_app(false, true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot headless Iney Studio");

    test_app.render_frame().expect("frame 1");
    let ws = test_app.use_context::<Workspace>();
    assert_eq!(ws.active_id.get().as_deref(), Some("src/main.rs"));
    assert_eq!(ws.tabs.get().len(), 3);

    // 1. Multi-cursor Ctrl+D editing on `title` inside `src/main.rs`!
    let main_buf = ws.active_buffer().expect("main.rs open");
    let title_pos = main_buf
        .editor
        .text()
        .find("title: &str")
        .expect("title param");
    main_buf.editor.jump_to_byte(title_pos + 1);
    test_app.render_frame().expect("frame 2");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    test_app.press_key(Key::Character('d'), ctrl, None);
    test_app.press_key(Key::Character('d'), ctrl, None);
    test_app.press_key(Key::Character('d'), ctrl, None);
    assert!(main_buf.editor.cursor_count.get() >= 3);
    test_app.press_key(Key::Character('l'), Modifiers::default(), Some("label"));
    test_app.render_frame().expect("frame 3");
    assert!(
        main_buf
            .editor
            .text()
            .contains("fn render_workspace(label: &str)")
    );
    assert!(main_buf.editor.dirty.get());

    // Ctrl+S saves scratch buffer cleanly!
    test_app.press_key(Key::Character('s'), ctrl, None);
    test_app.render_frame().expect("frame 4");
    assert!(!main_buf.editor.dirty.get());

    // 2. Switch to `.iney` buffer & verify LIVE inline diagnostics appear on invalid syntax!
    assert!(ws.open_buffer("ui/studio.iney"));
    test_app.render_frame().expect("frame 5");
    let iney_buf = ws.active_buffer().expect("studio.iney open");
    assert_eq!(iney_buf.editor.error_count.get(), 0);
    iney_buf
        .editor
        .insert_text("  bad_prop: 99\n  text \"unterminated\n");
    test_app.render_frame().expect("frame 6");
    assert!(
        iney_buf.editor.error_count.get() >= 1,
        "unterminated string must produce live error"
    );
    assert!(
        iney_buf.editor.warning_count.get() >= 1,
        "unknown `.iney` property must produce live warning"
    );

    // 3. Global Ctrl+H opens Find & Replace, searches, and replaces all matches!
    test_app.press_key(Key::Character('h'), ctrl, None);
    test_app.render_frame().expect("frame 7");
    assert!(ws.find_open.get());
    assert!(ws.replace_open.get());
    ws.find_query.set(String::from("bad_prop"));
    test_app.render_frame().expect("frame 8");
    assert_eq!(iney_buf.editor.search_matches.with(Vec::len), 1);
    assert_eq!(iney_buf.editor.replace_all_matches("gap"), 1);
    assert!(iney_buf.editor.text().contains("gap: 99"));

    // 4. Global Ctrl+P toggles Command Palette, Ctrl+B collapses Sidebar, Ctrl+M toggles Minimap!
    test_app.press_key(Key::Character('p'), ctrl, None);
    test_app.render_frame().expect("frame 9");
    assert!(ws.palette_open.get());
    test_app.press_key(Key::Escape, Modifiers::default(), None);
    test_app.render_frame().expect("frame 10");
    assert!(!ws.palette_open.get());

    test_app.press_key(Key::Character('b'), ctrl, None);
    test_app.press_key(Key::Character('m'), ctrl, None);
    test_app.render_frame().expect("frame 11");
    assert!(!ws.sidebar_open.get());
    assert!(!ws.show_minimap.get());

    // 5. Global Ctrl+N creates a new scratch buffer & adds a dynamic tab!
    let before_tabs = ws.tabs.get().len();
    test_app.press_key(Key::Character('n'), ctrl, None);
    test_app.render_frame().expect("frame 12");
    assert_eq!(ws.tabs.get().len(), before_tabs + 1);

    // 6. Detach active tab into a second OS window via Ctrl+\ and render BOTH live windows!
    let detached_id = ws.active_id.get().expect("active scratch tab");
    test_app.press_key(Key::Character('\\'), ctrl, None);
    test_app
        .render_all_windows()
        .expect("render primary + detached");
    assert_eq!(ws.detached_count.get(), 1);
    assert!(
        !ws.tabs.get().iter().any(|tab| tab.id == detached_id),
        "detached tab leaves primary tab bar"
    );
    assert_eq!(
        test_app.window_count(),
        2,
        "detached tab spawned and rendered a real secondary OS utility window"
    );
    let child_win = test_app.window_ids()[1];
    assert!(
        test_app
            .window_title(child_win)
            .is_some_and(|title| title.contains("Detached")),
        "detached window carries buffer title"
    );
    assert!(
        test_app.has_text_in(child_win, "Live Sync"),
        "detached window renders live status bar & shared editor"
    );

    // 7. Verify i18n EN <-> RU switching + audit completeness!
    let audit = test_app
        .audit_translations("en")
        .expect("i18n catalog configured");
    assert!(
        audit.is_clean(),
        "en.json and ru.json must have 100% key parity: {audit:?}"
    );
    test_app.i18n().expect("i18n").set_locale("ru");
    test_app.render_frame().expect("frame ru");
    assert!(test_app.has_text("Проблемы"));
}

#[test]
fn ide_workspace_search_outline_theme_switch_and_pixel_rendering() {
    let mut test_app = build_app(false, true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot headless Iney Studio");
    test_app.render_frame().expect("dark frame");

    let dark_pixels = test_app.renderer().pixels_rgba8().to_vec();
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = test_app.save_png(format!("{dir}/studio_dark.png"));
    }
    let unique_dark: std::collections::HashSet<[u8; 3]> = dark_pixels
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(17)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    assert!(
        unique_dark.len() > 20,
        "dark IDE must render rich multi-color syntax + chrome, got {} unique colors",
        unique_dark.len()
    );

    // Test real mouse-drag multi-line selection right inside the full IDE workspace!
    let ws = test_app.use_context::<Workspace>();
    let editor_id = test_app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::TextInput
                && n.semantics.label() == Some("Code editor")
        })
        .map(|(id, _)| id)
        .expect("visible code editor");
    let ed_rect = test_app.scene().node_rect(editor_id);
    let drag_start = Point::new(ed_rect.left() + 100.0, ed_rect.top() + 21.0 * 4.5);
    let drag_end = Point::new(ed_rect.left() + 220.0, ed_rect.top() + 21.0 * 8.5);
    test_app
        .scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Left, true, drag_start);
    test_app.scene_mut().handle_pointer_move(drag_end);
    test_app
        .scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Left, false, drag_end);
    test_app.render_frame().expect("selection frame");
    let selected = ws.active_buffer().expect("active").editor.selected_text();
    assert!(
        selected.contains('\n') && selected.contains("contrast"),
        "mouse drag in full IDE must select across multiple lines, got: {selected:?}"
    );
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = test_app.save_png(format!("{dir}/studio_selection.png"));
    }

    // Switch sidebar to Outline and verify extracted Rust symbols.
    ws.sidebar_mode.set(SidebarMode::Outline);
    test_app.render_frame().expect("outline frame");
    assert!(test_app.has_text("ThemeMetrics"));
    assert!(test_app.has_text("render_workspace"));

    // Switch sidebar to Workspace Search and find matches across multiple buffers!
    ws.sidebar_mode.set(SidebarMode::Search);
    ws.global_search_query.set(String::from("iney"));
    test_app.render_frame().expect("search frame");
    let hits = ws.search_workspace("iney");
    assert!(hits.len() >= 3, "expected matches across multiple buffers");

    // Switch back to Explorer and toggle Dark -> Light!
    ws.sidebar_mode.set(SidebarMode::Explorer);
    let theme = test_app.theme().expect("theme");
    theme.set(ThemeTokens::light(false));
    test_app.render_frame().expect("light frame");
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = test_app.save_png(format!("{dir}/studio_light.png"));
    }
    assert_ne!(
        dark_pixels,
        test_app.renderer().pixels_rgba8(),
        "switching Dark -> Light must repaint syntax and chrome cleanly"
    );
}
