//! End-to-end headless & pixel-rendering tests for Iney Studio (real disk I/O, atomic save,
//! Save As, font zoom, detached window toast isolation, narrow Find bar, horizontal scroll, i18n).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use iney::prelude::*;

use crate::build_app;
use crate::views::build_ide_workspace;
use crate::workspace::{SidebarMode, Workspace};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("iney_studio_{tag}_{}_{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("mkdir src");
        fs::create_dir_all(dir.join("ui")).expect("mkdir ui");
        fs::write(
            dir.join("src/main.rs"),
            "//! Real Rust file on disk.\n\
             pub struct ThemeMetrics {\n\
                 pub contrast_ratio: f32,\n\
                 pub title_size: f32,\n\
             }\n\n\
             pub fn render_workspace(title: &str) -> String {\n\
                 let heading = format!(\"{title} — iney native\");\n\
                 let _copy = title.to_uppercase();\n\
                 heading\n\
             }\n",
        )
        .expect("write main.rs");
        fs::write(
            dir.join("ui/studio.iney"),
            "col\n  p: 12px\n  text \"iney ui\"\n",
        )
        .expect("write studio.iney");
        Self { dir }
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn ide_real_disk_open_save_zoom_find_narrow_palette_i18n_and_isolated_detach_toast() {
    let proj = TempProject::new("e2e");
    let main_rs = proj.dir.join("src/main.rs");
    let studio_iney = proj.dir.join("ui/studio.iney");

    let mut test_app = build_app(
        Some(proj.dir.clone()),
        vec![main_rs.clone(), studio_iney.clone()],
        true,
    )
    .into_headless_view(1280, 780, build_ide_workspace)
    .expect("boot headless Iney Studio");

    test_app.render_frame().expect("frame 1");
    let ws = test_app.use_context::<Workspace>();
    assert_eq!(ws.tabs.get().len(), 2);

    // 1. Multi-cursor Ctrl+D editing on real disk file `src/main.rs` + atomic Ctrl+S write to disk!
    let main_id = ws.open_path(&main_rs).expect("open real main.rs");
    let main_buf = ws.active_buffer().expect("main.rs active");
    assert_eq!(main_buf.id, main_id);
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

    // Ctrl+S atomically writes the real file to disk and clears dirty!
    test_app.press_key(Key::Character('s'), ctrl, None);
    test_app.render_frame().expect("frame 4");
    assert!(!main_buf.editor.dirty.get());
    let disk_contents = fs::read_to_string(&main_rs).expect("read saved main.rs");
    assert!(
        disk_contents.contains("fn render_workspace(label: &str)"),
        "Ctrl+S must persist edits atomically to real file on disk"
    );

    // 2. Ctrl+= / Ctrl+- / Ctrl+0 font size zoom works reactively!
    let base_fsz = ws.editor_font_size.get();
    test_app.press_key(Key::Character('='), ctrl, None);
    test_app.render_frame().expect("zoom in");
    assert!(ws.editor_font_size.get() > base_fsz);
    test_app.press_key(Key::Character('-'), ctrl, None);
    test_app.press_key(Key::Character('-'), ctrl, None);
    test_app.render_frame().expect("zoom out");
    assert!(ws.editor_font_size.get() < base_fsz);
    test_app.press_key(Key::Character('0'), ctrl, None);
    test_app.render_frame().expect("zoom reset");
    assert!((ws.editor_font_size.get() - base_fsz).abs() < 0.01);

    // 3. Switch to `.iney` file, verify live diagnostics, and verify Find sync across tab close!
    let iney_id = ws.open_path(&studio_iney).expect("open studio.iney");
    test_app.render_frame().expect("frame 5");
    let iney_buf = ws.active_buffer().expect("studio.iney open");
    assert_eq!(iney_buf.editor.error_count.get(), 0);
    iney_buf
        .editor
        .insert_text("  bad_prop: 99\n  text \"unterminated\n");
    assert!(
        test_app.wait_until(std::time::Duration::from_secs(2), || {
            iney_buf.editor.error_count.get() >= 1 && iney_buf.editor.warning_count.get() >= 1
        }),
        "off-UI-thread diagnostics must publish errors and warnings"
    );
    test_app.render_frame().expect("frame 6");
    assert!(iney_buf.editor.error_count.get() >= 1);
    assert!(iney_buf.editor.warning_count.get() >= 1);

    // Open Find & Replace, search, replace, and then search "iney" and close active tab:
    // neighbor tab (`main.rs`) must immediately sync search matches!
    test_app.press_key(Key::Character('h'), ctrl, None);
    test_app.render_frame().expect("frame 7");
    assert!(ws.find_open.get());
    assert!(ws.replace_open.get());
    ws.find_query.set(String::from("bad_prop"));
    test_app.render_frame().expect("frame 8");
    assert_eq!(iney_buf.editor.search_matches.with(Vec::len), 1);
    assert_eq!(iney_buf.editor.replace_all_matches("gap"), 1);

    ws.find_query.set(String::from("iney"));
    test_app.render_frame().expect("find iney");
    ws.close_tab(&iney_id);
    test_app.render_frame().expect("after close tab");
    let neighbor = ws.active_buffer().expect("neighbor main.rs");
    assert!(
        neighbor.editor.search_matches.with(Vec::len) >= 1,
        "closing active tab with Find open must sync search matches to the newly active tab"
    );

    // 4. New untitled file -> Ctrl+S opens Save As file dialog -> save_buffer_as writes real disk file!
    test_app.press_key(Key::Character('n'), ctrl, None);
    test_app.render_frame().expect("new untitled");
    let untitled_buf = ws.active_buffer().expect("untitled active");
    assert!(untitled_buf.path.is_none());
    untitled_buf.editor.insert_text("pub fn saved_as() {}\n");
    test_app.press_key(Key::Character('s'), ctrl, None);
    test_app.render_frame().expect("save opens dialog");
    assert!(
        ws.dialog_open.get(),
        "Ctrl+S on an untitled buffer must open Save As file dialog"
    );
    ws.dialog_open.set(false);
    test_app.render_frame().expect("close dialog");
    let save_as_path = proj.dir.join("src/created.rs");
    ws.save_buffer_as(&untitled_buf.id, &save_as_path)
        .expect("save_buffer_as writes file");
    assert_eq!(
        fs::read_to_string(&save_as_path).expect("read created.rs"),
        "pub fn saved_as() {}\n"
    );

    // 5. Detach active tab via Ctrl+\ -> toast shows ONLY in primary window, NOT in child window!
    test_app.press_key(Key::Character('\\'), ctrl, None);
    test_app
        .render_all_windows()
        .expect("render primary + detached");
    assert_eq!(ws.detached_count.get(), 1);
    assert_eq!(test_app.window_count(), 2);
    let child_win = test_app.window_ids()[1];
    assert!(test_app.has_text("Detached tab into a floating OS window"));
    assert!(
        !test_app.has_text_in(child_win, "Detached tab into a floating OS window"),
        "parent window toast must NOT be duplicated onto detached child window"
    );
    assert!(test_app.has_text_in(child_win, "Live Sync"));

    // 6. Verify 100% EN <-> RU localization including Command Palette commands!
    let audit = test_app
        .audit_translations("en")
        .expect("i18n catalog configured");
    assert!(
        audit.is_clean(),
        "en.json and ru.json must have 100% key parity: {audit:?}"
    );
    test_app.i18n().expect("i18n").set_locale("ru");
    ws.palette_open.set(true);
    test_app.render_frame().expect("frame ru palette");
    assert!(test_app.has_text("Палитра команд"));
    assert!(test_app.has_text("Новый файл"));
    assert!(!test_app.has_text("New Untitled File"));
}

#[test]
fn ide_narrow_find_bar_long_line_selection_search_outline_and_theme_switch() {
    let proj = TempProject::new("visual");
    let main_rs = proj.dir.join("src/main.rs");
    let studio_iney = proj.dir.join("ui/studio.iney");

    let mut narrow_app = build_app(
        Some(proj.dir.clone()),
        vec![main_rs.clone(), studio_iney.clone()],
        true,
    )
    .into_headless_view(840, 560, build_ide_workspace)
    .expect("boot narrow Iney Studio");

    let ws_narrow = narrow_app.use_context::<Workspace>();
    ws_narrow.sidebar_width.set(415.0);
    ws_narrow.open_find(true);
    narrow_app.render_frame().expect("narrow find frame");

    // V1 regression: at minimum window width (840px) with wide sidebar (415px), all Find buttons
    // must remain visible with full non-zero width!
    for label in [
        "Previous match",
        "Next match",
        "Toggle replace",
        "Close find bar",
    ] {
        let btn_w = narrow_app
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.label() == Some(label))
            .map_or(0.0, |(id, _)| narrow_app.scene().node_rect(id).width());
        assert!(
            btn_w >= 24.0,
            "narrow Find bar button `{label}` must stay clickable (>= 24px), got {btn_w}px"
        );
    }
    drop(narrow_app);

    let mut test_app = build_app(Some(proj.dir.clone()), vec![main_rs, studio_iney], true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot full Iney Studio");
    let ws = test_app.use_context::<Workspace>();
    test_app.render_frame().expect("dark frame");

    let dark_pixels = test_app.renderer().pixels_rgba8().to_vec();
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = test_app.save_png(format!("{dir}/studio_dark.png"));
    }

    // Real mouse-drag multi-line selection inside the full IDE workspace!
    let _ = ws.open_path(&proj.dir.join("src/main.rs"));
    test_app.render_frame().expect("main.rs active");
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
    let drag_start = Point::new(ed_rect.left() + 80.0, ed_rect.top() + 21.0 * 1.5);
    let drag_end = Point::new(ed_rect.left() + 220.0, ed_rect.top() + 21.0 * 6.5);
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

    // Outline & Workspace Search work across loaded real files.
    ws.sidebar_mode.set(SidebarMode::Outline);
    test_app.render_frame().expect("outline frame");
    assert!(test_app.has_text("ThemeMetrics"));
    assert!(test_app.has_text("render_workspace"));

    ws.sidebar_mode.set(SidebarMode::Search);
    ws.global_search_query.set(String::from("iney"));
    test_app.render_frame().expect("search frame");
    assert!(ws.search_workspace("iney").len() >= 2);

    // Dark -> Light repaints cleanly.
    ws.sidebar_mode.set(SidebarMode::Explorer);
    let theme = test_app.theme().expect("theme");
    theme.set(ThemeTokens::light(false));
    test_app.render_frame().expect("light frame");
    assert_ne!(dark_pixels, test_app.renderer().pixels_rgba8());
}

#[test]
fn ide_tree_click_open_file_then_toggle_folder_never_panics_disposed_signal() {
    let proj = TempProject::new("tree_scope_crash");
    let mut app = build_app(Some(proj.dir.clone()), Vec::new(), true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot Iney Studio with folder only");
    app.render_frame().expect("initial folder frame");

    let ws = app.use_context::<Workspace>();
    assert!(ws.active_buffer().is_none());

    // Helper: locate visible TreeItem row containing exact text `label`.
    let find_tree_label_center = |app: &iney::testing::TestApp, label: &str| -> Point {
        let txt_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && matches!(&n.content, iney::core::scene::NodeContent::Text(t) if t.text == label)
            })
            .map_or_else(
                || panic!("expected visible tree label `{label}`"),
                |(id, _)| id,
            );
        app.scene().node_rect(txt_id).center()
    };

    // 1. Click anywhere on the `src` folder row -> expands `src` (no need to aim at chevron!).
    let src_pt = find_tree_label_center(&app, "src");
    app.click(src_pt);
    app.render_frame().expect("expand src");
    assert!(app.has_text("main.rs"), "clicking `src` row must expand it");

    // 2. Click `main.rs` row inside VirtualList -> opens buffer (previously allocated signals in row_scope!).
    let main_pt = find_tree_label_center(&app, "main.rs");
    app.click(main_pt);
    app.render_frame().expect("open main.rs");
    assert_eq!(ws.active_buffer().expect("main.rs active").title, "main.rs");

    // 3. Expand `ui` folder -> triggers VirtualList RebuildVirtualVisible & disposes prior row scopes!
    //    Reading/editing the open buffer MUST NOT panic with "attempted to read a disposed Signal"!
    let ui_pt = find_tree_label_center(&app, "ui");
    app.click(ui_pt);
    app.render_frame().expect("expand ui after opening main.rs");
    assert!(app.has_text("studio.iney"));

    // Collapse `src` too and type into the open `main.rs` buffer across multiple frames!
    let src_pt2 = find_tree_label_center(&app, "src");
    app.click(src_pt2);
    app.render_frame().expect("collapse src while main.rs open");

    let buf = ws.active_buffer().expect("main.rs still open");
    buf.editor.insert_text("// survived row_scope disposal!\n");
    app.render_frame().expect("frame after edit");
    assert!(buf.editor.dirty.get());
    assert!(buf.editor.text().contains("survived row_scope disposal"));

    // Also open `studio.iney` by clicking its row in the tree!
    let iney_pt = find_tree_label_center(&app, "studio.iney");
    app.click(iney_pt);
    app.render_frame().expect("open studio.iney");
    assert_eq!(
        ws.active_buffer().expect("studio.iney active").title,
        "studio.iney"
    );
}

#[test]
fn ide_default_empty_explorer_clean_canvas_and_visual_previews() {
    let proj = TempProject::new("empty_default");
    let main_rs = proj.dir.join("src/main.rs");

    // 1. Launching with no CLI args opens NO project in Explorer and shows NO marketing splash!
    let mut app = build_app(None, Vec::new(), true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot default empty Iney Studio");
    app.render_frame().expect("empty default frame");

    let ws = app.use_context::<Workspace>();
    assert!(
        ws.root_dir.get().is_none(),
        "default launch must not auto-open any project folder"
    );
    assert!(ws.tree_roots.with(Vec::is_empty));
    assert!(app.has_text("No folder opened"));
    assert!(!app.has_text("Open a file or folder from disk"));

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/studio_empty.png"));
    }

    // 2. Opening a real file immediately makes it appear in Explorer AND reveals level breadcrumbs!
    ws.open_path(&main_rs).expect("open standalone main.rs");
    app.render_frame().expect("after standalone open");
    assert!(!ws.tree_roots.with(Vec::is_empty));
    assert!(app.has_text("main.rs"));

    // Keyboard Tab onto a toolbar button opens a styled hover/focus tooltip immediately!
    let explorer_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Explorer"))
        .map(|(id, _)| id)
        .expect("Explorer activity button");
    app.scene_mut().set_focus(Some(explorer_btn), true);
    app.render_frame().expect("dark tooltip frame");
    assert!(
        app.scene()
            .iter_nodes()
            .any(|(_, n)| n.is_visible() && n.semantics.role == Role::Tooltip),
        "keyboard focus on Activity Bar button must display styled tooltip"
    );

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = app.save_png(format!("{dir}/studio_dark_tooltip.png"));
        let theme = app.theme().expect("theme");
        theme.set(ThemeTokens::light(false));
        app.render_frame().expect("light tooltip frame");
        let _ = app.save_png(format!("{dir}/studio_light_tooltip.png"));
    }
}

#[test]
fn ide_tree_ellipsis_no_badge_overlap_search_alignment_and_no_duplicate_actions() {
    use std::fmt::Write as _;

    // 1. Default empty launch must NOT duplicate Open File / Open Folder buttons anywhere.
    let mut empty_app = build_app(None, Vec::new(), true)
        .into_headless_view(1180, 720, build_ide_workspace)
        .expect("boot empty studio");
    empty_app.render_frame().expect("empty frame");
    let visible_labels: Vec<String> = empty_app
        .scene()
        .iter_nodes()
        .filter(|(id, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && !empty_app.scene().node_rect(*id).is_empty()
        })
        .filter_map(|(_, n)| n.semantics.label().map(str::to_owned))
        .collect();
    assert_eq!(
        visible_labels
            .iter()
            .filter(|l| l.starts_with("Open file"))
            .count(),
        1,
        "empty state must have exactly 1 visible Open file button, got {visible_labels:?}"
    );
    assert_eq!(
        visible_labels
            .iter()
            .filter(|l| l.starts_with("Open folder"))
            .count(),
        1,
        "empty state must have exactly 1 visible Open folder button, got {visible_labels:?}"
    );
    assert_eq!(
        visible_labels
            .iter()
            .filter(|l| l.starts_with("New file"))
            .count(),
        1,
        "must have exactly 1 visible New file button (Explorer header only), got {visible_labels:?}"
    );
    assert_eq!(
        visible_labels
            .iter()
            .filter(|l| l.starts_with("Save file"))
            .count(),
        1,
        "must have exactly 1 visible Save button (Activity Bar bottom), got {visible_labels:?}"
    );

    // 2. Deeply nested JSON files in a narrow sidebar must truncate cleanly with `…` and NEVER
    //    collide with the right-side `JSON` badge!
    let proj = TempProject::new("ellipsis_symmetry_search");
    let syntaxes = proj.dir.join("editors/iney/syntaxes");
    fs::create_dir_all(&syntaxes).expect("mkdir syntaxes");
    let tm_json = syntaxes.join("iney.tmLanguage.json");
    let cfg_json = syntaxes.join("language-configuration.json");
    let mut json_body = String::from("{\n  \"name\": \"iney\",\n  \"patterns\": [\n");
    for i in 0..95 {
        let _ = writeln!(
            json_body,
            "    {{ \"match\": \"rule_{i}\", \"name\": \"keyword.control.iney\" }},"
        );
    }
    json_body.push_str("    {}\n  ]\n}\n");
    fs::write(&tm_json, &json_body).expect("write tm json");
    fs::write(
        &cfg_json,
        "{\n  \"comments\": { \"lineComment\": \"//\" }\n}\n",
    )
    .expect("write cfg json");

    let mut app = build_app(Some(proj.dir.clone()), vec![tm_json.clone()], true)
        .into_headless_view(1180, 720, build_ide_workspace)
        .expect("boot studio with nested json");
    let ws = app.use_context::<Workspace>();
    // Narrow sidebar to force truncation on deeply nested JSON filenames.
    ws.sidebar_width.set(210.0);
    // Expand all folders so deeply nested JSON files are visible in the tree.
    ws.tree_state.expand_all(&ws.tree_roots.get_untracked());
    app.render_frame().expect("expanded nested tree");

    // Verify `iney.tmLanguage.json` inside the Explorer TreeItem keeps full text in the model
    // while staying strictly left of its `JSON` badge!
    let (label_id, label_rect, wrapper_id, row_id) = app
        .scene()
        .iter_nodes()
        .find_map(|(id, n)| {
            if n.is_visible()
                && matches!(
                    &n.content,
                    iney::core::scene::NodeContent::Text(t) if t.text == "iney.tmLanguage.json"
                )
            {
                let wrapper = n.parent?;
                let row = app.scene().node(wrapper)?.parent?;
                if app.scene().node(row)?.semantics.role == Role::TreeItem {
                    return Some((id, app.scene().node_rect(id), wrapper, row));
                }
            }
            None
        })
        .expect("iney.tmLanguage.json TreeItem node");
    let badge_rect = app
        .scene()
        .node(row_id)
        .expect("row node")
        .children
        .iter()
        .find_map(|&cid| {
            let cn = app.scene().node(cid)?;
            matches!(&cn.content, iney::core::scene::NodeContent::Text(t) if t.text == "JSON")
                .then(|| app.scene().node_rect(cid))
        })
        .expect("JSON badge on same row");
    let wrapper_rect = app.scene().node_rect(wrapper_id);
    assert!(
        wrapper_rect.right() < badge_rect.left() - 2.0,
        "truncated label wrapper ({wrapper_rect:?}) must stay cleanly left of JSON badge ({badge_rect:?})"
    );
    let label_node = app.scene().node(label_id).expect("label node");
    if let iney::core::scene::NodeContent::Text(t) = &label_node.content {
        let shaped = t.cached.as_ref().expect("shaped ellipsis label");
        assert!(
            shaped.logical_size.width <= wrapper_rect.width() + 1.0,
            "ellipsized label width {} must fit inside wrapper {} (rect {label_rect:?})",
            shaped.logical_size.width,
            wrapper_rect.width()
        );
    }

    // Scroll active buffer to bottom to snapshot fixed minimap + fixed tree truncation!
    if let Some(buf) = ws.active_buffer() {
        buf.editor.scroll_to_offset.set(Some(999_999.0));
    }
    app.render_frame().expect("scrolled bottom with minimap");

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/fix_explorer_and_minimap.png"));
    }

    // 3. Switch to Search pane and verify Search icon & TextInput align optically on the same center Y!
    ws.sidebar_width.set(248.0);
    ws.sidebar_mode.set(SidebarMode::Search);
    app.render_frame().expect("search pane frame");
    let search_input_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && matches!(&n.content, iney::core::scene::NodeContent::TextInput(_))
                && n.semantics.label() == Some("Search")
        })
        .map(|(id, _)| id)
        .expect("Search TextInput");
    let search_parent = app
        .scene()
        .node(search_input_id)
        .and_then(|n| n.parent)
        .expect("search pill");
    let search_icon_id = app.scene().node(search_parent).expect("pill node").children[0];
    let icon_rect = app.scene().node_rect(search_icon_id);
    let input_rect = app.scene().node_rect(search_input_id);
    assert!(
        (icon_rect.center().y - input_rect.center().y).abs() < 0.5,
        "Search icon center ({}) and input center ({}) must align",
        icon_rect.center().y,
        input_rect.center().y
    );

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = app.save_png(format!("{dir}/fix_search_input.png"));
    }
}

#[test]
fn ide_ctrl_1_to_9_tabs_explorer_autofocus_enter_only_and_scoped_search() {
    let proj = TempProject::new("ctrl_tabs_search_tree");
    let main_rs = proj.dir.join("src/main.rs");
    let studio_iney = proj.dir.join("ui/studio.iney");
    let notes_txt = proj.dir.join("notes.txt");
    fs::write(&notes_txt, "UniqueWorkspaceOnlyToken line 1\n").expect("write notes.txt");

    // 1. Launch with a folder opened and NO open buffers -> Explorer tree auto-focuses!
    let mut app = build_app(Some(proj.dir.clone()), Vec::new(), true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot IDE with folder only");
    app.render_frame().expect("frame 0");
    let ws = app.use_context::<Workspace>();
    assert!(ws.active_id.get().is_none());

    let focused_role = app
        .scene()
        .focused_node()
        .and_then(|fid| app.scene().node(fid))
        .map(|n| n.semantics.role);
    assert_eq!(
        focused_role,
        Some(Role::Tree),
        "when no buffer is open and Explorer has items, Explorer tree must receive focus automatically"
    );

    // Navigate with ArrowDown onto `notes.txt` (dirs `src`, `ui` come first, then `notes.txt`):
    // moving arrows across a file MUST NOT auto-open it until Enter is pressed!
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // src
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // ui
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // notes.txt
    app.render_frame().expect("after arrow down onto notes.txt");
    assert!(
        ws.active_id.get().is_none(),
        "moving highlight onto a file with arrow keys must NOT open it automatically"
    );
    assert!(
        ws.tree_state
            .selected
            .get()
            .is_some_and(|s| s.ends_with("notes.txt")),
        "tree selection highlight must sit on notes.txt"
    );

    // Pressing Enter opens the highlighted file!
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("after Enter on notes.txt");
    assert!(
        ws.active_id
            .get()
            .is_some_and(|id| id.ends_with("notes.txt")),
        "Enter on highlighted tree file must open it"
    );

    // 2. Open 2 more files and verify Ctrl+1 / Ctrl+2 / Ctrl+3 switch tabs cleanly!
    let id1 = ws.active_id.get().expect("tab 1 id");
    let id2 = ws.open_path(&main_rs).expect("open main.rs");
    let id3 = ws.open_path(&studio_iney).expect("open studio.iney");
    app.render_frame().expect("3 tabs open");
    assert_eq!(ws.tabs.get().len(), 3);
    assert_eq!(ws.active_id.get().as_deref(), Some(id3.as_str()));

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('1'), ctrl, None);
    assert_eq!(ws.active_id.get().as_deref(), Some(id1.as_str()));
    app.press_key(Key::Character('2'), ctrl, None);
    assert_eq!(ws.active_id.get().as_deref(), Some(id2.as_str()));
    app.press_key(Key::Character('3'), ctrl, None);
    assert_eq!(ws.active_id.get().as_deref(), Some(id3.as_str()));

    // 3. Close `studio.iney` (`Ctrl+W`): searching Open Buffers ONLY must NOT match the closed tab!
    app.press_key(Key::Character('w'), ctrl, None);
    app.render_frame().expect("after closing studio.iney");
    assert_eq!(ws.tabs.get().len(), 2);

    ws.search_in_open_buffers.set(true);
    ws.search_in_project.set(false);
    let closed_hits = ws.search_workspace("iney ui");
    assert!(
        closed_hits.is_empty(),
        "closed buffer must NEVER match when searching Open Buffers only, got {closed_hits:?}"
    );

    // Enable Workspace scope -> finds `ui/studio.iney` on disk even though its tab is closed!
    ws.search_in_open_buffers.set(false);
    ws.search_in_project.set(true);
    let ws_hits = ws.search_workspace("iney ui");
    assert_eq!(ws_hits.len(), 1);
    assert!(ws_hits[0].buffer_title.ends_with("studio.iney"));
    assert!(ws_hits[0].path.is_some());

    // Enable BOTH scopes + make an unsaved edit in `main.rs` -> live buffer wins with zero duplicates!
    ws.search_in_open_buffers.set(true);
    ws.search_in_project.set(true);
    let main_buf = ws.buffers.borrow().get(&id2).cloned().expect("main buf");
    main_buf.editor.insert_text("// UnsavedLiveSearchMarker\n");
    let live_hits = ws.search_workspace("UnsavedLiveSearchMarker");
    assert_eq!(live_hits.len(), 1);
    let dedup_hits = ws.search_workspace("ThemeMetrics");
    assert_eq!(
        dedup_hits.len(),
        1,
        "open file must not be duplicated between Open Buffers and Workspace disk search"
    );

    // Switch sidebar to Search and verify clicking the Workspace checkbox toggles it!
    ws.sidebar_mode.set(SidebarMode::Search);
    ws.global_search_query.set(String::from("iney ui"));
    app.render_frame().expect("search sidebar with scopes");
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/ide_scoped_search.png"));
    }
    let ws_chk_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Checkbox
                && n.semantics.label() == Some("Search workspace files")
        })
        .map(|(id, _)| id)
        .expect("Workspace search checkbox");
    let ws_chk_rect = app.scene().node_rect(ws_chk_id);
    app.click(ws_chk_rect.center());
    app.render_frame()
        .expect("after unchecking workspace search");
    assert!(!ws.search_in_project.get());

    // 4. Close remaining open tabs and switch back to Explorer -> focus returns to Explorer tree!
    ws.sidebar_mode.set(SidebarMode::Explorer);
    ws.close_tab(&id2);
    ws.close_tab(&id1);
    app.render_frame().expect("all tabs closed");
    assert!(ws.active_id.get().is_none());
    let refocused_role = app
        .scene()
        .focused_node()
        .and_then(|fid| app.scene().node(fid))
        .map(|n| n.semantics.role);
    assert_eq!(refocused_role, Some(Role::Tree));
}

#[test]
fn terminal_vt_ansi_parser_sgr_alt_screen_scrollback_and_cpr() {
    use crate::terminal::vt::{TermPalette, TerminalScreen};

    let mut scr = TerminalScreen::new(40, 5);
    assert_eq!(scr.cols(), 40);
    assert_eq!(scr.rows(), 5);

    // 1. ANSI colors, TrueColor, OSC title, and multi-byte UTF-8 split across feed chunks.
    let _ = scr.feed(b"\x1b]2;iney-shell\x07\x1b[1;32mOK\x1b[0m \x1b[38;2;255;128;0m");
    let utf8_msg = "Привет".as_bytes();
    let _ = scr.feed(&utf8_msg[..3]);
    let _ = scr.feed(&utf8_msg[3..]);
    assert_eq!(scr.title(), "iney-shell");
    assert_eq!(scr.visible_plain_text(), "OK Привет");

    // 2. CPR cursor position query returns exact 1-based row/col reply!
    let reply = scr.feed(b"\x1b[6n");
    assert_eq!(reply, b"\x1b[1;10R");
    assert_eq!(scr.cursor(), (0, 9, true));

    // 3. Scrollback records evicted lines and scrolls up/down cleanly.
    for i in 1..=8 {
        let _ = scr.feed(format!("\r\nline-{i}").as_bytes());
    }
    assert!(scr.visible_plain_text().contains("line-8"));
    scr.scroll_by(4);
    assert!(scr.scroll_offset() > 0);
    assert!(scr.visible_plain_text().contains("line-1"));
    scr.reset_scroll();
    assert_eq!(scr.scroll_offset(), 0);

    // 4. Alternate screen (?1049h / ?1049l) isolates full-screen apps (vim/htop) and restores primary!
    let before_alt = scr.visible_plain_text();
    let _ = scr.feed(b"\x1b[?1049h\x1b[2J\x1b[HALT SCREEN CONTENT");
    assert_eq!(scr.visible_plain_text(), "ALT SCREEN CONTENT");
    let _ = scr.feed(b"\x1b[?1049l");
    assert_eq!(scr.visible_plain_text(), before_alt);

    // 5. RichText rendering produces styled spans for dark & light themes without panics.
    let dark_pal = TermPalette::for_theme(&ThemeTokens::dark(false));
    let light_pal = TermPalette::for_theme(&ThemeTokens::light(false));
    assert_eq!(scr.render_rich_rows(&dark_pal, true).len(), 5);
    assert_eq!(scr.render_rich_rows(&light_pal, false).len(), 5);
}

#[cfg(target_os = "linux")]
#[test]
fn terminal_linux_multi_tab_pty_live_shell_io_and_clean_close() {
    use std::time::{Duration, Instant};

    use crate::workspace::BottomTab;

    let proj = TempProject::new("linux_pty");
    let mut app = build_app(
        Some(proj.dir.clone()),
        vec![proj.dir.join("src/main.rs")],
        true,
    )
    .into_headless_view(1280, 780, build_ide_workspace)
    .expect("boot IDE for terminal test");
    app.render_frame().expect("frame 0");
    let ws = app.use_context::<Workspace>();

    // Open bottom panel directly on Terminal via Ctrl+`!
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('`'), ctrl, None);
    app.render_frame().expect("terminal tab opened");
    assert!(ws.bottom_open.get());
    assert_eq!(ws.bottom_tab.get(), BottomTab::Terminal);
    assert_eq!(ws.terminal.tabs_snapshot().len(), 1);

    // Open a 2nd concurrent terminal tab running `/bin/sh` in the workspace folder!
    let tab2 = ws
        .terminal
        .new_tab_with_shell(Some("/bin/sh"), Some(&proj.dir));
    app.render_frame().expect("2nd terminal tab opened");
    assert_eq!(ws.terminal.tabs_snapshot().len(), 2);
    assert_eq!(ws.terminal.active_id.get(), Some(tab2.id));

    // Send a real command over the PTY and wait for live output to arrive via SignalSender!
    tab2.write_bytes(b"echo INEY_PTY_LIVE_OK && pwd\n");
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_output = false;
    while Instant::now() < deadline {
        iney::reactive::drain_cross_thread_updates();
        if tab2.visible_plain_text().contains("INEY_PTY_LIVE_OK") {
            saw_output = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_output,
        "live Linux PTY must execute command and stream output into TerminalScreen; got:\n{}",
        tab2.visible_plain_text()
    );
    app.render_frame()
        .expect("terminal rendered with live output");

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/ide_terminal_panel.png"));
    }

    // Close both tabs cleanly (must terminate & reap child shells without hanging!).
    let ids: Vec<u64> = ws.terminal.tabs_snapshot().iter().map(|t| t.id).collect();
    for id in ids {
        ws.terminal.close_tab(id);
    }
    app.render_frame().expect("all terminal tabs closed");
    assert!(ws.terminal.tabs_snapshot().is_empty());
}

#[test]
fn c_diagnostics_handle_c23_digit_separators_and_preprocessor_branches() {
    use crate::plugins::diagnostics::analyze_buffer;

    let valid_c = "\
#include <stdio.h>
#define MAX_ITEMS 1'000'000

int compute(int flag) {
    int dec = 1'000;
    int hex = 0xDE'AD'BE'EF;
    int bin = 0b1010'0101;
    double flt = 3.14'159e+1;
    char ch = '\\'';

#ifdef USE_FAST
    if (flag > 0) {
#else
    if (flag >= 0) {
#endif
        dec += hex + bin + (int)flt + (int)ch;
    }

    if (dec > 0) {
#if defined(OPT_A)
        return 1;
    }
#elif defined(OPT_B)
        return 2;
    }
#else
        return 3;
    }
#endif

#if 0
    this disabled block has unbalanced { ( and don't break
#endif
    return 0;
}
";
    let diags = analyze_buffer(valid_c, SyntaxLanguage::C);
    assert!(
        diags.is_empty(),
        "valid C23 digit separators & #if/#else branches must yield 0 diagnostics, got: {diags:?}"
    );

    // Real syntax errors inside C code must still be caught!
    let broken_c = "int f(void) {\n    char c = 'x;\n    return (1 + 2];\n}\n";
    let bad_diags = analyze_buffer(broken_c, SyntaxLanguage::C);
    assert!(
        bad_diags
            .iter()
            .any(|d| d.message.contains("Unterminated character literal")),
        "expected unterminated char literal diagnostic, got: {bad_diags:?}"
    );
    assert!(
        bad_diags
            .iter()
            .any(|d| d.message.contains("Unexpected closing delimiter")),
        "expected delimiter error, got: {bad_diags:?}"
    );
}

#[test]
fn async_buffer_diagnostics_discard_stale_revisions_off_ui_thread() {
    let proj = TempProject::new("async_diags");
    let c_path = proj.dir.join("src/test.c");
    fs::write(&c_path, "int ok(void) { return 1'000; }\n").expect("write test.c");

    let mut app = build_app(Some(proj.dir.clone()), vec![c_path.clone()], true)
        .into_headless_view(1000, 640, build_ide_workspace)
        .expect("boot studio for async diags");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let buf = ws.active_buffer().expect("test.c active");

    // Rapidly introduce an error (rev N), then immediately fix it (rev N+1):
    // stale diagnostics from rev N must be discarded and final state must converge to 0 errors!
    buf.editor
        .set_text("int broken(void) { return (1; }\n", SyntaxLanguage::C);
    buf.editor
        .set_text("int fixed(void) { return 1'000; }\n", SyntaxLanguage::C);
    assert!(
        app.wait_until(std::time::Duration::from_secs(2), || {
            buf.editor.error_count.get() == 0
        }),
        "final valid revision must converge to 0 errors"
    );

    // Now leave an error in the final revision -> must appear asynchronously!
    buf.editor
        .set_text("int broken(void) { return (1; }\n", SyntaxLanguage::C);
    assert!(
        app.wait_until(std::time::Duration::from_secs(2), || {
            buf.editor.error_count.get() >= 1
        }),
        "off-UI-thread diagnostics must report error on final broken revision"
    );
}

fn tree_contains_label(nodes: &[TreeNode], needle: &str) -> bool {
    nodes
        .iter()
        .any(|n| n.label == needle || tree_contains_label(&n.children, needle))
}

#[test]
fn ide_ctrl_o_enter_deep_tree_context_menus_pinning_settings_plugins_and_sqlite() {
    const {
        assert!(crate::fs_io::MAX_FILE_BYTES >= 256 * 1024 * 1024);
        assert!(crate::fs_io::MAX_SCAN_DEPTH >= 32);
    }

    let proj = TempProject::new("ide_full_features");
    // Build a 10-level deep directory hierarchy (previous limit was 5!).
    let deep_dir = proj.dir.join("a1/a2/a3/a4/a5/a6/a7/a8/a9/a10");
    fs::create_dir_all(&deep_dir).expect("mkdir 10 levels");
    let deep_file = deep_dir.join("deep.rs");
    fs::write(&deep_file, "pub fn deep() -> i32 { 42 }\n").expect("write deep.rs");

    // 1. Ctrl+O -> immediate Enter confirms current folder without clicking any button!
    let mut app = build_app(Some(proj.dir.clone()), Vec::new(), true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot Iney Studio");
    app.render_frame().expect("frame 0");
    let ws = app.use_context::<Workspace>();

    // Verify 10-level deep file is present in scanned tree!
    assert!(
        tree_contains_label(&ws.tree_roots.get_untracked(), "deep.rs"),
        "10-level deep file must be scanned into Explorer tree"
    );

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('o'), ctrl, None);
    app.render_frame().expect("Ctrl+O dialog open");
    assert!(ws.dialog_open.get());
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("immediate Enter confirms folder");
    assert!(
        !ws.dialog_open.get(),
        "Ctrl+O followed immediately by Enter must open current folder and close dialog"
    );
    assert!(ws.root_dir.get().is_some());

    // 2. Right-click on Explorer folder (`src`) opens context menu with Open as Project / Open in New Window!
    let src_label_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && matches!(&n.content, iney::core::scene::NodeContent::Text(t) if t.text == "src")
        })
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("src tree row");
    app.scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Right, true, src_label_pt);
    app.scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Right, false, src_label_pt);
    app.render_frame().expect("folder context menu");
    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/folder_context_menu.png"));
    }
    assert!(ws.context_menu.is_open());
    assert!(app.has_text("Open as Project"));
    assert!(app.has_text("Open in New Window"));
    assert!(app.has_text("Rename"));
    assert!(app.has_text("Delete"));

    // Click "Open in New Window" -> opens an independent OS window rooted at `src`!
    let open_win_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::MenuItem
                && n.semantics.label() == Some("Open in New Window")
        })
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Open in New Window menu item");
    app.click(open_win_pt);
    app.render_all_windows().expect("second OS window opened");
    assert_eq!(app.window_count(), 2);
    assert!(!ws.context_menu.is_open());

    // 3. File prompt actions: New File, Rename, Duplicate, Delete on real disk!
    ws.open_prompt(
        crate::workspace::FilePromptKind::NewFile(proj.dir.join("src")),
        "",
    );
    ws.prompt_input.set(String::from("helper.rs"));
    let helper_path = proj.dir.join("src/helper.rs");
    app.render_frame().expect("prompt open");
    // Click Confirm button on prompt modal!
    let confirm_prompt_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Confirm prompt"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Confirm prompt button");
    app.click(confirm_prompt_pt);
    app.render_frame().expect("created helper.rs");
    assert!(helper_path.is_file());
    assert!(!ws.prompt_open.get());

    // Duplicate helper.rs -> creates helper copy.rs
    let dup_path = ws
        .duplicate_disk_file(&helper_path)
        .expect("duplicate helper.rs");
    assert!(dup_path.is_file());

    // Rename helper.rs -> helper_renamed.rs
    ws.open_prompt(
        crate::workspace::FilePromptKind::Rename(helper_path.clone()),
        "helper.rs",
    );
    ws.prompt_input.set(String::from("helper_renamed.rs"));
    app.render_frame().expect("rename prompt");
    let confirm_ren_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Confirm prompt"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Confirm rename button");
    app.click(confirm_ren_pt);
    app.render_frame().expect("renamed helper.rs");
    let renamed_path = proj.dir.join("src/helper_renamed.rs");
    assert!(!helper_path.exists() && renamed_path.is_file());

    // Delete duplicate file via prompt
    ws.open_prompt(
        crate::workspace::FilePromptKind::Delete(dup_path.clone()),
        "",
    );
    app.render_frame().expect("delete prompt");
    let confirm_del_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Confirm prompt"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Confirm delete button");
    app.click(confirm_del_pt);
    app.render_frame().expect("deleted dup");
    assert!(!dup_path.exists());

    // 4. Tab pinning & SQLite persistence + bulk close protection!
    let id_main = ws
        .open_path(&proj.dir.join("src/main.rs"))
        .expect("open main.rs");
    let id_iney = ws
        .open_path(&proj.dir.join("ui/studio.iney"))
        .expect("open studio.iney");
    let id_ren = ws.open_path(&renamed_path).expect("open renamed");
    app.render_frame().expect("3 tabs open");

    assert!(ws.toggle_pin_tab(&id_iney));
    assert!(ws.is_pinned(&id_iney));
    assert_eq!(
        ws.tabs.get().first().map(|t| t.id.as_str()),
        Some(id_iney.as_str()),
        "pinned tab must sort to the front of the tab bar"
    );
    assert!(ws.pinned_count() >= 1);
    assert!(ws.recent_projects_count() >= 1);

    // Close Other Tabs keeping `id_main`: pinned `id_iney` MUST survive while unpinned `id_ren` closes!
    ws.close_other_tabs(&id_main);
    let remaining_ids: Vec<String> = ws.tabs.get().into_iter().map(|t| t.id).collect();
    assert!(remaining_ids.contains(&id_main));
    assert!(remaining_ids.contains(&id_iney));
    assert!(!remaining_ids.contains(&id_ren));

    // 5. Right-clicking inside CodeEditor preserves active selection and opens editor context menu!
    assert!(ws.open_buffer(&id_main));
    app.render_frame().expect("main.rs active");
    let main_buf = ws.active_buffer().expect("main active");
    main_buf.editor.select_all();
    let sel_before = main_buf.editor.selected_text();
    assert_ne!(sel_before, "");
    let editor_rect = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::TextInput
                && n.semantics.label() == Some("Code editor")
        })
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("visible code editor");
    app.scene_mut().handle_pointer_button(
        iney::platform::MouseButton::Right,
        true,
        editor_rect.center(),
    );
    app.scene_mut().handle_pointer_button(
        iney::platform::MouseButton::Right,
        false,
        editor_rect.center(),
    );
    app.render_frame().expect("editor context menu");
    assert!(ws.context_menu.is_open());
    assert_eq!(
        main_buf.editor.selected_text(),
        sel_before,
        "right-clicking code editor must preserve active text selection"
    );
    assert!(app.has_text("Copy"));
    assert!(app.has_text("Transform"));
    ws.context_menu.close();

    // 6. Settings window (`Ctrl+,`): live search, modular save plugins (`TrimWhitespace` + `FinalNewline`), and UI scale!
    app.press_key(Key::Character(','), ctrl, None);
    app.render_frame().expect("settings opened");
    assert!(ws.settings_open.get());
    assert!(app.has_text("UI Scale"));

    // Search filters to plugins cleanly (checking full ancestor visibility chain!).
    let text_visible_in_tree = |app: &iney::testing::TestApp, needle: &str| -> bool {
        app.scene().iter_nodes().any(|(id, n)| {
            let matches = matches!(
                &n.content,
                iney::core::scene::NodeContent::Text(t) if t.text.contains(needle)
            );
            if !matches {
                return false;
            }
            let mut cur = Some(id);
            while let Some(nid) = cur {
                let Some(node) = app.scene().node(nid) else {
                    return false;
                };
                if !node.is_visible() {
                    return false;
                }
                cur = node.parent;
            }
            true
        })
    };
    ws.settings_query.set(String::from("trim"));
    app.render_frame().expect("settings filtered");
    assert!(text_visible_in_tree(
        &app,
        "Trim Trailing Whitespace on Save"
    ));
    assert!(!text_visible_in_tree(&app, "UI Scale"));
    ws.settings_query.set(String::new());
    app.render_frame().expect("settings cleared search");
    assert!(text_visible_in_tree(&app, "UI Scale"));

    // Click 125% UI scale preset button in Settings -> updates global UI scale!
    let scale_125_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("125%")
        })
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("125% scale pill");
    app.click(scale_125_pt);
    app.render_all_windows().expect("125% UI scale applied");
    assert!((app.scene().scale_factor() - 1.25).abs() < 1e-4);

    // Enable TrimWhitespace + FinalNewline plugins and save a file with trailing spaces & no newline!
    ws.plugins
        .enabled_signal(crate::plugins::trim_whitespace::PLUGIN_ID)
        .expect("trim plugin")
        .set(true);
    ws.plugins
        .enabled_signal(crate::plugins::final_newline::PLUGIN_ID)
        .expect("final nl plugin")
        .set(true);
    let dirty_file = proj.dir.join("src/dirty_ws.rs");
    fs::write(&dirty_file, "let x = 1;   \nlet y = 2;\t").expect("write dirty_ws.rs");
    let dirty_id = ws.open_path(&dirty_file).expect("open dirty_ws.rs");
    assert!(ws.open_buffer(&dirty_id));
    assert!(matches!(
        ws.save_active(),
        crate::workspace::SaveOutcome::SavedDisk { .. }
    ));
    assert_eq!(
        fs::read_to_string(&dirty_file).expect("read cleaned dirty_ws.rs"),
        "let x = 1;\nlet y = 2;\n",
        "TrimWhitespacePlugin and FinalNewlinePlugin must run automatically on save"
    );
}

#[test]
fn ide_extensions_manager_liquid_glass_icons_locale_rhai_panel_and_hot_reload() {
    let proj = TempProject::new("extensions_e2e");
    let main_rs = proj.dir.join("src/main.rs");
    fs::write(
        &main_rs,
        "// TODO: ship Liquid Glass UI skin\n// FIXME: verify hot reload\npub fn main() {}\n",
    )
    .expect("write main.rs with TODOs");

    let mut app = build_app(Some(proj.dir.clone()), vec![main_rs.clone()], true)
        .into_headless_view(1280, 780, build_ide_workspace)
        .expect("boot Iney Studio with runtime plugins");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let theme = app.theme().expect("theme");
    let i18n = app.i18n().expect("i18n").clone();

    // 1. Ctrl+Shift+X opens the Extensions Manager sidebar tab listing all 5 bundled plugins!
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('x'), ctrl_shift, None);
    app.render_frame().expect("extensions manager open");
    assert_eq!(ws.sidebar_mode.get(), SidebarMode::Extensions);
    assert!(app.has_text("Liquid Glass UI"));
    assert!(app.has_text("Geometric Sharp Icons"));
    assert!(app.has_text("Deutsch (German) Language Pack"));
    assert!(app.has_text("Stdio LSP Language Bridge"));
    assert!(app.has_text("TODO Lens & Quick Notes"));

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&dir);
        let _ = app.save_png(format!("{dir}/ide_extensions_manager.png"));
    }

    // 2. Enable Liquid Glass UI -> skin + Dual-Kawase backdrop_blur + badge widget override + status pill!
    ws.ext_plugins
        .set_enabled("liquid-glass", true)
        .expect("enable liquid-glass");
    app.render_frame().expect("liquid glass active");
    assert!(theme.skin().is_some());
    assert!(
        theme
            .surface_recipe(SurfaceRole::Modal)
            .is_some_and(|r| r.backdrop_blur >= 20.0),
        "Liquid Glass modal surface must enable GPU backdrop_blur"
    );
    assert!(
        theme.widgets_signal().get_untracked().has("badge"),
        "Liquid Glass must register its runtime .iney badge widget override"
    );
    assert!(app.has_text("Glass · Balanced"));

    if let Ok(dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = app.save_png(format!("{dir}/ide_liquid_glass_extensions.png"));
        ws.open_settings();
        app.render_frame().expect("liquid glass settings modal");
        let _ = app.save_png(format!("{dir}/ide_liquid_glass_settings.png"));
        ws.close_settings();
        app.render_frame().expect("close settings");
    }

    // 3. Enable Geometric Sharp Icons -> overrides Icon::Folder & `.rs` file icons live!
    ws.ext_plugins
        .set_enabled("phosphor-icons", true)
        .expect("enable icon pack");
    app.render_frame().expect("icon pack active");
    assert!(theme.icons_untracked().resolve_icon(Icon::Folder).is_some());
    assert!(theme.icons_untracked().resolve_file("main.rs").is_some());

    // 4. Enable Deutsch Locale Pack -> dynamically registers `de`, switches live, and unloads cleanly!
    ws.ext_plugins
        .set_enabled("deutsch-locale", true)
        .expect("enable deutsch locale");
    app.render_frame().expect("deutsch registered");
    assert!(i18n.available_locales().iter().any(|l| l.as_str() == "de"));
    i18n.set_locale("de");
    app.render_frame().expect("deutsch active");
    assert_eq!(i18n.t("settings.title"), "Einstellungen");

    ws.ext_plugins
        .set_enabled("deutsch-locale", false)
        .expect("disable deutsch locale");
    app.render_frame().expect("deutsch unloaded");
    assert!(!i18n.available_locales().iter().any(|l| l.as_str() == "de"));
    assert_eq!(i18n.t("settings.title"), "Settings");

    // 5. Open TODO Lens runtime `.iney` sidebar panel and click "Scan Active File" (Rhai)!
    ws.open_plugin_panel("todo-lens", "todos");
    app.render_frame().expect("todo-lens panel mounted");
    assert_eq!(ws.sidebar_mode.get(), SidebarMode::PluginPanel);
    assert!(app.has_text("Scan Active File"));

    let scan_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Scan Active File")
        })
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Scan Active File button in runtime .iney panel");
    app.click(scan_pt);
    app.render_frame().expect("after Rhai scan");
    assert!(app.has_text("TODO: 2"));
    assert!(app.has_text("Found 2 marker(s) in active buffer"));
    assert!(app.has_text("ship Liquid Glass"));

    // 6. Editor right-click context menu includes plugin-contributed "Insert TODO Comment" and runs Rhai!
    let editor_rect = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::TextInput
                && n.semantics.label() == Some("Code editor")
        })
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("visible code editor");
    app.scene_mut().handle_pointer_button(
        iney::platform::MouseButton::Right,
        true,
        editor_rect.center(),
    );
    app.scene_mut().handle_pointer_button(
        iney::platform::MouseButton::Right,
        false,
        editor_rect.center(),
    );
    app.render_frame()
        .expect("editor context menu with plugin item");
    assert!(app.has_text("Insert TODO Comment"));
    let insert_todo_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::MenuItem
                && n.semantics.label() == Some("Insert TODO Comment")
        })
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Insert TODO Comment menu item");
    app.click(insert_todo_pt);
    app.render_frame().expect("after Insert TODO Comment");
    assert!(
        ws.active_buffer()
            .expect("active buf")
            .editor
            .text()
            .contains("// TODO: ")
    );

    // 7. Scaffold a new user starter plugin directly from Extensions Manager, hot-reload, then uninstall!
    ws.open_extensions();
    app.render_frame().expect("back to extensions");
    let new_btn_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Create starter plugin"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Create starter plugin button");
    app.click(new_btn_pt);
    app.render_frame().expect("starter plugin scaffolded");
    let user_plugin_id = ws
        .ext_plugins
        .plugins()
        .into_iter()
        .find(|p| p.source == PluginSource::UserInstalled)
        .map(|p| p.manifest.id)
        .expect("user-installed starter plugin");
    ws.ext_plugins
        .uninstall(&user_plugin_id)
        .expect("uninstall starter plugin");
    assert!(
        !ws.ext_plugins
            .plugins()
            .iter()
            .any(|p| p.manifest.id == user_plugin_id)
    );
    // Clean up temporary test plugin folder
    if let Some(udir) = ws.ext_plugins.user_dir() {
        let _ = fs::remove_dir_all(udir);
    }
}
