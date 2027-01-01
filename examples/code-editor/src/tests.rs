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
    // Isolate local C23 DiagnosticsPlugin behavior from any system `clangd` defaulting to C17.
    let _ = ws.ext_plugins.set_enabled("lsp-bridge", false);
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

#[test]
fn ide_ui_click_uninstall_custom_plugin_and_toggle_liquid_glass_never_panics() {
    use iney::core::tick_animations;
    use iney::plugins::PluginSource;

    let proj = TempProject::new("ui_plugin_uninstall_and_glass");
    let mut app = build_app(
        Some(proj.dir.clone()),
        vec![proj.dir.join("src/main.rs")],
        true,
    )
    .into_headless_view(1320, 820, build_ide_workspace)
    .expect("boot IDE");
    app.render_frame().expect("initial frame");

    let ws = app.use_context::<Workspace>();
    let theme = app.use_context::<Theme>();

    // Open Extensions Manager so cards are mounted inside `list_view`'s transient `dynamic_view` scope.
    ws.open_extensions();
    app.render_frame().expect("extensions open");

    // 1. Create a user starter plugin via UI button, filter to Installed so Uninstall button is visible,
    //    and click the ACTUAL Uninstall button in the scene!
    let new_btn_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Create starter plugin"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Create starter plugin button");
    app.click(new_btn_pt);
    app.render_frame().expect("after creating starter plugin");

    let user_plugin_id = ws
        .ext_plugins
        .plugins()
        .into_iter()
        .find(|p| p.source == PluginSource::UserInstalled)
        .map(|p| p.manifest.id)
        .expect("user plugin exists");

    // Filter to the newly created plugin so its Uninstall button is guaranteed inside viewport.
    let uninstall_label = format!("Uninstall {user_plugin_id}");
    // Scroll/filter via clicking the Uninstall button directly if visible, or locate it cleanly.
    let find_node_center = |app: &iney::testing::HeadlessApp, role: Role, label: &str| {
        app.scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible() && n.semantics.role == role && n.semantics.label() == Some(label)
            })
            .map(|(id, _)| app.scene().node_rect(id).center())
    };

    let uninstall_pt = find_node_center(&app, Role::Button, &uninstall_label)
        .expect("visible Uninstall button for user plugin");
    app.click(uninstall_pt);
    let _ = tick_animations(0.016, false);
    app.render_frame()
        .expect("frame immediately after UI click Uninstall must not panic");
    assert!(
        !ws.ext_plugins
            .plugins()
            .iter()
            .any(|p| p.manifest.id == user_plugin_id),
        "custom plugin must be uninstalled"
    );

    // Click "Themes" filter pill so Liquid Glass is right at the top of the visible list.
    let themes_pt =
        find_node_center(&app, Role::Button, "ext.filter_themes").expect("Themes filter pill");
    app.click(themes_pt);
    app.render_frame().expect("filtered to themes");

    // 2. Click the ACTUAL "Toggle Liquid Glass" switch ON, animate, render, then click OFF,
    //    animate, render, then ON and OFF again — simulating the exact user toggle crash!
    for round in 0..2 {
        let sw_on_pt = find_node_center(&app, Role::Switch, "Toggle Liquid Glass UI")
            .expect("Toggle Liquid Glass UI switch before enable");
        app.click(sw_on_pt);
        let _ = tick_animations(0.016, false);
        app.render_frame()
            .unwrap_or_else(|e| panic!("round {round} enable liquid-glass failed: {e}"));
        assert!(theme.skin().is_some(), "Liquid Glass skin must activate");
        assert!(app.has_text("Glass · Balanced"));

        // Let switch spring tick across multiple frames while Liquid Glass is enabled.
        for _ in 0..3 {
            let _ = tick_animations(0.016, false);
            app.render_frame().expect("mid-animation frame");
        }

        let sw_off_pt = find_node_center(&app, Role::Switch, "Toggle Liquid Glass UI")
            .expect("Toggle Liquid Glass UI switch before disable");
        app.click(sw_off_pt);
        let _ = tick_animations(0.016, false);
        app.render_frame()
            .unwrap_or_else(|e| panic!("round {round} disable liquid-glass failed: {e}"));
        assert!(theme.skin().is_none(), "Liquid Glass skin must deactivate");
    }

    if let Some(udir) = ws.ext_plugins.user_dir() {
        let _ = fs::remove_dir_all(udir);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn ide_live_lsp_completion_hover_diagnostics_and_definition_end_to_end() {
    use std::time::{Duration, Instant};

    let proj = TempProject::new("live_lsp_e2e");
    let def_file = proj.dir.join("defs.xyz");
    let main_file = proj.dir.join("sample.xyz");
    fs::write(&def_file, "fn target_symbol() {}\n").expect("write defs.xyz");
    fs::write(&main_file, "let x = tar\n").expect("write sample.xyz");

    let mut app = build_app(Some(proj.dir.clone()), vec![], true)
        .into_headless_view(1320, 820, build_ide_workspace)
        .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let user_dir = ws.ext_plugins.user_dir().expect("user plugin dir");
    let lsp_plugin_dir = user_dir.join("mock-xyz-lsp");
    fs::create_dir_all(&lsp_plugin_dir).expect("mkdir mock lsp plugin");

    let def_uri = iney::plugins::path_to_file_uri(&def_file);
    let mock_script = lsp_plugin_dir.join("server.py");
    fs::write(
        &mock_script,
        format!(
            r#"#!/usr/bin/env python3
import sys, json

DEF_URI = {def_uri:?}

def read_msg():
    headers = {{}}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b'\r\n', b'\n'):
            break
        k, v = line.decode('utf-8').split(':', 1)
        headers[k.strip().lower()] = v.strip()
    n = int(headers.get('content-length', '0'))
    return json.loads(sys.stdin.buffer.read(n).decode('utf-8'))

def send_msg(obj):
    data = json.dumps(obj).encode('utf-8')
    sys.stdout.buffer.write(f"Content-Length: {{len(data)}}\r\n\r\n".encode('ascii') + data)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    m = msg.get('method')
    if m == 'initialize':
        # Test server-to-client request handling (`window/workDoneProgress/create`) too.
        send_msg({{'jsonrpc': '2.0', 'id': 99, 'method': 'window/workDoneProgress/create', 'params': {{'token': 'init'}}}})
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'capabilities': {{
                'hoverProvider': True,
                'definitionProvider': True,
                'completionProvider': {{'triggerCharacters': ['.']}}
            }},
            'serverInfo': {{'name': 'mock-xyz-lsp'}}
        }}}})
    elif m == 'textDocument/didOpen':
        uri = msg['params']['textDocument']['uri']
        send_msg({{'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {{
            'uri': uri,
            'diagnostics': [{{
                'range': {{'start': {{'line': 0, 'character': 4}}, 'end': {{'line': 0, 'character': 5}}}},
                'severity': 2,
                'source': 'mock-xyz',
                'message': 'unused variable x'
            }}]
        }}}})
    elif m == 'textDocument/completion':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'isIncomplete': False,
            'items': [
                {{'label': 'target_alpha', 'kind': 6, 'detail': 'usize'}},
                {{'label': 'target_symbol', 'kind': 3, 'detail': 'fn() -> ()', 'insertText': 'target_symbol()', 'documentation': 'Jumps to target symbol'}}
            ]
        }}}})
    elif m == 'textDocument/hover':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'contents': {{'kind': 'markdown', 'value': '```rust\nfn target_symbol() -> ()\n```\nMock LSP hover docs.'}}
        }}}})
    elif m == 'textDocument/definition':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': [{{
            'uri': DEF_URI,
            'range': {{'start': {{'line': 0, 'character': 3}}, 'end': {{'line': 0, 'character': 16}}}}
        }}]}})
    elif m == 'shutdown':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': None}})
    elif m == 'exit':
        break
"#
        ),
    )
    .expect("write mock server.py");

    fs::write(
        lsp_plugin_dir.join("plugin.toml"),
        format!(
            r#"[plugin]
id = "mock-xyz-lsp"
name = "Mock XYZ LSP"
version = "0.1.0"
default_enabled = true

[permissions]
exec_lsp = true

[[lsp]]
id = "mock-xyz"
command = "python3"
args = [{:?}]
language_ids = ["xyz"]
extensions = ["xyz"]
"#,
            mock_script.to_string_lossy()
        ),
    )
    .expect("write mock plugin.toml");

    ws.ext_plugins.reload_all();
    app.render_frame().expect("reloaded with mock lsp");

    // 1. Open `sample.xyz`: must lazily spawn `mock-xyz-lsp`, flush queued `didOpen`, and
    //    surface pushed LSP diagnostics in the editor buffer!
    let sample_id = ws.open_path(&main_file).expect("open sample.xyz");
    app.render_frame().expect("opened sample.xyz");
    let buf = ws
        .buffers
        .borrow()
        .get(&sample_id)
        .cloned()
        .expect("sample buf");

    let wait_until = |cond: &dyn Fn() -> bool| -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            iney::reactive::drain_cross_thread_updates();
            iney::runtime::tick_local();
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    };

    assert!(
        wait_until(&|| buf
            .editor
            .diagnostics()
            .iter()
            .any(|d| d.message.contains("unused variable x"))),
        "LSP publishDiagnostics must automatically populate editor diagnostics"
    );

    // 2. Place cursor at end of `tar` (`let x = tar`), press Ctrl+Space -> completion popup opens!
    buf.editor.jump_to_utf16(0, 11);
    app.render_frame().expect("focused editor");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Space, ctrl, None);
    assert!(
        wait_until(&|| buf
            .editor
            .completion
            .with_untracked(|c| c.open && c.filtered.len() == 2)),
        "Ctrl+Space must populate and open inline completion popup"
    );
    app.render_frame().expect("completion popup visible");
    assert!(app.has_text("target_alpha"));
    assert!(app.has_text("target_symbol"));

    // Navigate down to `target_symbol` and press Enter -> replaces `tar` with `target_symbol()`!
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("after accepting completion");
    assert!(!buf.editor.completion.with_untracked(|c| c.open));
    assert!(
        buf.editor.text().starts_with("let x = target_symbol()"),
        "accepting completion must replace identifier prefix, got: {:?}",
        buf.editor.text()
    );

    // 3. Request Hover -> floating hover tooltip renders with LSP docs!
    ws.trigger_lsp_hover();
    assert!(
        wait_until(&|| buf.editor.hover.with_untracked(Option::is_some)),
        "LSP hover must display hover popup"
    );
    app.render_frame().expect("hover popup visible");
    assert!(app.has_text("Mock LSP hover docs."));

    // 4. Press F12 (Go to Definition) -> opens `defs.xyz` and jumps cursor to col 3 (`target_symbol`)!
    app.press_key(Key::F(12), Modifiers::default(), None);
    assert!(
        wait_until(&|| ws
            .active_id
            .get_untracked()
            .is_some_and(|id| id.ends_with("defs.xyz"))),
        "F12 Go to Definition must open target file defs.xyz"
    );
    app.render_frame().expect("jumped to definition");
    let def_buf = ws.active_buffer().expect("defs buf");
    assert_eq!(def_buf.editor.primary_cursor_utf16(), (0, 3));

    ws.ext_plugins.lsp.shutdown_all();
    let _ = fs::remove_dir_all(&user_dir);
}

#[test]
fn ide_bottom_panel_open_preserves_exact_editor_selection_alignment() {
    use std::fmt::Write;

    let proj = TempProject::new("bottom_panel_selection_align");
    let big_file = proj.dir.join("lines.txt");
    let mut body = String::new();
    for i in 0..60 {
        let _ = writeln!(body, "LINE_{i:02}_CONTENT_ALPHA_BETA");
    }
    fs::write(&big_file, &body).expect("write lines.txt");

    let mut app = build_app(Some(proj.dir.clone()), vec![big_file.clone()], true)
        .into_headless_view(1280, 760, build_ide_workspace)
        .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let buf = ws.active_buffer().expect("lines.txt active");

    // Scroll down to the bottom of the file while bottom panel is CLOSED (previously latched
    // `VirtualListState::pinned_to_bottom = true` and desynced `scroll_y` when opening bottom panel).
    let editor_rect = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::TextInput
                && n.semantics.label() == Some("Code editor")
        })
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("code editor rect");
    for _ in 0..12 {
        app.scroll(editor_rect.center(), 120.0);
    }
    app.render_frame().expect("scrolled near bottom");

    // Open the bottom panel (shrinking editor height by ~210px) and resize it further.
    ws.bottom_open.set(true);
    app.render_frame().expect("bottom panel opened");
    ws.bottom_height.set(270.0);
    app.render_frame().expect("bottom panel resized");

    // Find the actual rendered screen rect of the first materialized text line in the editor
    // and drag-select directly across that line: `selected_text()` MUST match that exact line!
    let (sample_line_idx, sample_rect) = app
        .scene()
        .iter_nodes()
        .find_map(|(id, n)| {
            if !n.is_visible() {
                return None;
            }
            if let iney::core::scene::NodeContent::RichText(rt) = &n.content {
                let txt = rt.rich.text.as_str();
                if let Some(rest) = txt.strip_prefix("LINE_")
                    && let Ok(idx) = rest[..2].parse::<usize>()
                {
                    let r = app.scene().node_rect(id);
                    if r.height() > 4.0 && r.top() >= editor_rect.top() + 5.0 {
                        return Some((idx, r));
                    }
                }
            }
            None
        })
        .expect("rendered LINE_XX row in editor");

    let y = sample_rect.center().y;
    let start_pt = Point::new(sample_rect.left() + 2.0, y);
    let end_pt = Point::new(sample_rect.left() + 90.0, y);
    app.scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Left, true, start_pt);
    app.scene_mut().handle_pointer_move(end_pt);
    app.scene_mut()
        .handle_pointer_button(iney::platform::MouseButton::Left, false, end_pt);
    app.render_frame().expect("after drag selection");

    let expected_prefix = format!("LINE_{sample_line_idx:02}");
    let selected = buf.editor.selected_text();
    assert!(
        selected.starts_with(&expected_prefix),
        "dragging over rendered `{expected_prefix}` with bottom panel open must select that exact line (no vertical shift!), got: {selected:?}"
    );
}

#[test]
fn ide_vim_mode_editing_ex_commands_and_ctrl_arrow_pane_switching() {
    use crate::workspace::WorkspacePane;

    let proj = TempProject::new("vim_mode_e2e");
    let file_a = proj.dir.join("alpha.rs");
    let file_b = proj.dir.join("beta.rs");
    fs::write(
        &file_a,
        "fn alpha() {\n    let num = 1;\n    let two = 2;\n}\n",
    )
    .expect("write alpha.rs");
    fs::write(&file_b, "fn beta() {}\n").expect("write beta.rs");

    let mut app = build_app(
        Some(proj.dir.clone()),
        vec![file_a.clone(), file_b.clone()],
        true,
    )
    .into_headless_view(1280, 780, build_ide_workspace)
    .expect("boot IDE for vim test");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let _ = ws.open_path(&file_a).expect("focus alpha.rs");
    ws.vim_mode.set(true);
    ws.focus_editor();
    app.render_frame().expect("vim enabled");

    let buf_a = ws.active_buffer().expect("alpha buf");
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Normal);
    assert!(app.has_text("NORMAL"));

    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // 1. Normal mode motions (`j`, `w`, `ciw`) -> Insert -> type -> Esc -> Normal!
    app.press_key(Key::Character('j'), none, Some("j")); // line 1 (`    let num = 1;`)
    app.press_key(Key::Character('^'), shift, Some("^")); // `let`
    app.press_key(Key::Character('w'), none, Some("w")); // `num`
    app.press_key(Key::Character('c'), none, Some("c"));
    app.press_key(Key::Character('i'), none, Some("i"));
    app.press_key(Key::Character('w'), none, Some("w"));
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Insert);
    app.render_frame().expect("insert mode badge");
    assert!(app.has_text("INSERT"));

    app.press_key(Key::Character('v'), none, Some("val"));
    app.press_key(Key::Escape, none, None);
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Normal);
    assert!(
        buf_a.editor.text().contains("let val = 1;"),
        "ciw + insert must rename `num` to `val`, got:\n{}",
        buf_a.editor.text()
    );

    // 2. `yy` + `p` duplicates line; `dd` deletes line; `u` undoes!
    app.press_key(Key::Character('y'), none, Some("y"));
    app.press_key(Key::Character('y'), none, Some("y"));
    app.press_key(Key::Character('p'), none, Some("p"));
    assert_eq!(buf_a.editor.text().matches("let val = 1;").count(), 2);
    app.press_key(Key::Character('d'), none, Some("d"));
    app.press_key(Key::Character('d'), none, Some("d"));
    assert_eq!(buf_a.editor.text().matches("let val = 1;").count(), 1);

    // 3. `:` opens Command Palette prefilled with `:` and executes `:w`!
    app.press_key(Key::Character(':'), shift, Some(":"));
    app.render_frame().expect("palette opened via :");
    assert!(ws.palette_open.get_untracked());
    assert_eq!(ws.palette_query.get_untracked(), ":");

    app.press_key(Key::Character('w'), none, Some("w"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("after :w");
    assert!(!ws.palette_open.get_untracked());
    assert!(
        !buf_a.editor.dirty.get_untracked(),
        ":w must save active buffer"
    );
    assert!(
        fs::read_to_string(&file_a)
            .expect("read saved alpha.rs")
            .contains("let val = 1;")
    );

    // 4. Test `:wa` saving multiple dirty files, `:bn` switching tabs, and `:3` line jump!
    let buf_b = ws
        .buffers
        .borrow()
        .values()
        .find(|b| b.title == "beta.rs")
        .cloned()
        .expect("beta buf");
    buf_a.editor.insert_text("// dirty_a\n");
    buf_b.editor.insert_text("// dirty_b\n");
    assert!(ws.has_dirty_buffers());
    ws.open_vim_command_palette();
    app.render_frame().expect("palette open for :wa");
    app.press_key(Key::Character('w'), none, Some("wa"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("after :wa");
    assert!(!ws.has_dirty_buffers(), ":wa must save all dirty buffers");
    assert!(
        fs::read_to_string(&file_b)
            .expect("read saved beta.rs")
            .contains("// dirty_b")
    );

    // `:3` jumps to 1-based line 3!
    ws.open_vim_command_palette();
    app.render_frame().expect("palette open for :3");
    app.press_key(Key::Character('3'), none, Some("3"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("after :3");
    assert_eq!(buf_a.editor.cursor_line_col.get_untracked().0, 3);

    // `:bn` switches from alpha.rs to beta.rs!
    ws.open_vim_command_palette();
    app.render_frame().expect("palette open for :bn");
    app.press_key(Key::Character('b'), none, Some("bn"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("after :bn");
    assert_eq!(ws.active_buffer().expect("active").title, "beta.rs");

    // 5. `Ctrl + Arrow` window/pane switching: Editor -> Sidebar -> Editor -> Bottom -> Editor!
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Editor);
    app.press_key(Key::ArrowLeft, ctrl, None);
    app.render_frame().expect("Ctrl+Left -> Sidebar");
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Sidebar);
    assert_eq!(
        app.scene()
            .focused_node()
            .and_then(|id| app.scene().node(id))
            .map(|n| n.semantics.role),
        Some(Role::Tree),
        "Ctrl+Left from Editor must focus Explorer tree"
    );

    app.press_key(Key::ArrowRight, ctrl, None);
    app.render_frame().expect("Ctrl+Right -> Editor");
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Editor);

    app.press_key(Key::ArrowDown, ctrl, None);
    app.render_frame().expect("Ctrl+Down -> Bottom");
    assert!(ws.bottom_open.get_untracked());
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Bottom);

    app.press_key(Key::ArrowUp, ctrl, None);
    app.render_frame().expect("Ctrl+Up -> Editor");
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Editor);

    // 6. `:q` closes clean active tab (`beta.rs`), leaving `alpha.rs` open.
    ws.open_vim_command_palette();
    app.render_frame().expect("palette open for :q");
    app.press_key(Key::Character('q'), none, Some("q"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("after :q");
    assert_eq!(ws.tabs.get_untracked().len(), 1);
    assert_eq!(ws.active_buffer().expect("remaining").title, "alpha.rs");
}

#[test]
fn ide_lsp_completion_enter_only_auto_parens_chain_retrigger_and_auto_imports() {
    use std::cell::Cell;
    use std::rc::Rc;

    let proj = TempProject::new("lsp_ux_polish");
    let rs_file = proj.dir.join("main.rs");
    fs::write(&rs_file, "fn main() {\n    let v = vec![1];\n    v.le\n}\n").expect("write main.rs");

    let mut app = build_app(Some(proj.dir.clone()), vec![rs_file.clone()], true)
        .into_headless_view(1280, 760, build_ide_workspace)
        .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let _ = ws.ext_plugins.set_enabled("lsp-bridge", false);
    let buf = ws.active_buffer().expect("main.rs active");
    let ed = buf.editor.clone();

    let retrigger_count = Rc::new(Cell::new(0_usize));
    let rc_hook = Rc::clone(&retrigger_count);
    ed.set_completion_trigger(move |trig| {
        if trig == CompletionTrigger::PostAccept {
            rc_hook.set(rc_hook.get() + 1);
        }
    });

    // 1. Tab while completion popup is open MUST dismiss popup and indent normally (NOT accept!).
    ed.jump_to_utf16(2, 8); // end of `    v.le`
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("len"),
            kind: CompletionKind::Method,
            detail: Some(String::from("pub fn len(&self) -> usize")),
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.render_frame().expect("popup shown before Tab");
    app.press_key(Key::Tab, Modifiers::default(), None);
    app.render_frame().expect("after Tab");
    assert!(!ed.completion.with_untracked(|c| c.open));
    assert!(
        ed.text().contains("v.le    "),
        "Tab must perform normal indentation instead of accepting completion, got:\n{}",
        ed.text()
    );

    // 2. Enter on a ZERO-ARG method (`len(&self)`) inserts `len()|` with cursor AFTER `)`!
    ed.set_text("fn main() {\n    v.le\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 8);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("len"),
            kind: CompletionKind::Method,
            detail: Some(String::from("pub fn len(&self) -> usize")),
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert!(ed.text().contains("    v.len()\n"));
    assert_eq!(
        ed.primary_cursor_utf16(),
        (1, 11),
        "zero-arg method must place cursor AFTER `()` for easy `.` chaining"
    );

    // 3. Enter on a method WITH PARAMETERS (`push(&mut self, value: i32)`) inserts synthesized
    //    placeholder `push(value)` with `value` selected, fires `CompletionTrigger::PostAccept`,
    //    and typing + Tab exits cleanly after `)`!
    retrigger_count.set(0);
    ed.set_text("fn main() {\n    v.pu\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 8);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("push"),
            kind: CompletionKind::Method,
            detail: Some(String::from("pub fn push(&mut self, value: i32)")),
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert!(
        ed.text().contains("    v.push(value)\n"),
        "method with parameters must synthesize argument placeholder, got:\n{}",
        ed.text()
    );
    assert_eq!(ed.selected_text(), "value");
    assert!(ed.has_active_snippet());
    assert_eq!(
        retrigger_count.get(),
        1,
        "accepting method with parameters must auto-retrigger completions inside `()`"
    );
    app.press_key(Key::Character('4'), Modifiers::default(), Some("42"));
    app.press_key(Key::Tab, Modifiers::default(), None);
    assert!(ed.text().contains("    v.push(42)\n"));
    assert_eq!(
        ed.primary_cursor_utf16(),
        (1, 14),
        "Tab after last placeholder must land cursor right after `)`"
    );
    assert!(!ed.has_active_snippet());

    // 4. Enter on a Rust Module (`std`) appends `::` and auto-retriggers completions!
    retrigger_count.set(0);
    ed.set_text("fn main() {\n    st\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 6);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("std"),
            kind: CompletionKind::Module,
            detail: None,
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert!(ed.text().contains("    std::\n"));
    assert_eq!(retrigger_count.get(), 1);

    // 5. Accepting a completion with `additional_text_edits` (auto-import) applies the import
    //    at top of file AND keeps cursor position exact!
    ed.set_text("fn main() {\n    let m = HashM\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 17);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("HashMap"),
            kind: CompletionKind::Struct,
            detail: Some(String::from("std::collections::HashMap")),
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: vec![CompletionEdit {
                start_line: 0,
                start_col_utf16: 0,
                end_line: 0,
                end_col_utf16: 0,
                new_text: String::from("use std::collections::HashMap;\n\n"),
            }],
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert!(
        ed.text()
            .starts_with("use std::collections::HashMap;\n\nfn main() {\n    let m = HashMap\n"),
        "additionalTextEdits auto-import must apply cleanly, got:\n{}",
        ed.text()
    );
    assert_eq!(ed.primary_cursor_utf16(), (3, 19));
}

#[test]
fn ide_lsp_snippet_placeholders_tabstop_navigation_and_nested_calls() {
    let proj = TempProject::new("snippet_placeholders");
    let rs_file = proj.dir.join("main.rs");
    fs::write(&rs_file, "fn main() {\n    fo\n}\n").expect("write main.rs");

    let mut app = build_app(Some(proj.dir.clone()), vec![rs_file.clone()], true)
        .into_headless_view(1280, 760, build_ide_workspace)
        .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let _ = ws.ext_plugins.set_enabled("lsp-bridge", false);
    let buf = ws.active_buffer().expect("main.rs active");
    let ed = buf.editor.clone();
    let none = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // 1. Multi-argument function synthesized from signature: `foo(1, 2)|` via Tab jumping!
    ed.jump_to_utf16(1, 6);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("foo"),
            kind: CompletionKind::Function,
            detail: Some(String::from("fn foo(first: i32, second: i32) -> i32")),
            documentation: None,
            insert_text: None,
            is_snippet: false,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, none, None);
    assert!(ed.text().contains("    foo(first, second)\n"));
    assert_eq!(ed.selected_text(), "first");

    app.press_key(Key::Character('1'), none, Some("1"));
    app.press_key(Key::Tab, none, None);
    assert_eq!(ed.selected_text(), "second");

    // Shift+Tab jumps back to previous placeholder (`1`), then Tab returns to `second`.
    app.press_key(Key::Tab, shift, None);
    assert_eq!(ed.selected_text(), "1");
    app.press_key(Key::Tab, none, None);
    assert_eq!(ed.selected_text(), "second");

    app.press_key(Key::Character('2'), none, Some("2"));
    app.press_key(Key::Tab, none, None);
    assert!(ed.text().contains("    foo(1, 2)\n"));
    assert_eq!(
        ed.primary_cursor_utf16(),
        (1, 13),
        "Tab after last argument must exit past `)` to `foo(1, 2)|`"
    );
    assert!(!ed.has_active_snippet());

    // 2. Raw multi-line LSP snippet construct (`if ${1:cond} {\n    ${2:body}\n}$0`) across languages!
    ed.set_text("fn main() {\n    if\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 6);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("if"),
            kind: CompletionKind::Snippet,
            detail: Some(String::from("if expression")),
            documentation: None,
            insert_text: Some(String::from("if ${1:cond} {\n    ${2:body}\n}$0")),
            is_snippet: true,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, none, None);
    assert_eq!(ed.selected_text(), "cond");
    app.press_key(Key::Character('r'), none, Some("ready"));
    app.press_key(Key::Tab, none, None);
    assert_eq!(ed.selected_text(), "body");
    app.press_key(Key::Character('g'), none, Some("go();"));
    app.press_key(Key::Tab, none, None);
    assert!(!ed.has_active_snippet());
    assert!(
        ed.text().contains("    if ready {\n        go();\n    }\n"),
        "multiline LSP snippet must preserve line indentation and replace placeholders, got:\n{}",
        ed.text()
    );
    assert_eq!(ed.primary_cursor_utf16(), (3, 5));

    // 3. Nested snippets: `outer(inner(42), 99)|` via stacked snippet sessions!
    ed.set_text("fn main() {\n    ou\n}\n", SyntaxLanguage::Rust);
    ed.jump_to_utf16(1, 6);
    let (ln, col_c, start_b, pref) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("outer"),
            kind: CompletionKind::Function,
            detail: None,
            documentation: None,
            insert_text: Some(String::from("outer(${1:a}, ${2:b})$0")),
            is_snippet: true,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln,
        col_c,
        start_b,
        pref,
    );
    app.press_key(Key::Enter, none, None);
    assert_eq!(ed.selected_text(), "a");

    // Replace `a` by accepting nested snippet `inner(${1:x})$0`!
    app.press_key(Key::Character('i'), none, Some("in"));
    let (ln2, col_c2, start_b2, pref2) = ed.identifier_prefix_at_cursor();
    ed.show_completions(
        vec![CompletionItem {
            label: String::from("inner"),
            kind: CompletionKind::Function,
            detail: None,
            documentation: None,
            insert_text: Some(String::from("inner(${1:x})$0")),
            is_snippet: true,
            filter_text: None,
            sort_text: None,
            text_edit: None,
            additional_text_edits: Vec::new(),
        }],
        ln2,
        col_c2,
        start_b2,
        pref2,
    );
    app.press_key(Key::Enter, none, None);
    assert_eq!(ed.selected_text(), "x");
    app.press_key(Key::Character('4'), none, Some("42"));
    app.press_key(Key::Tab, none, None); // finishes inner -> lands after `inner(42)|`
    app.press_key(Key::Tab, none, None); // resumes outer -> selects `b`!
    assert_eq!(ed.selected_text(), "b");
    app.press_key(Key::Character('9'), none, Some("99"));
    app.press_key(Key::Tab, none, None); // finishes outer -> lands after `outer(inner(42), 99)|`
    assert!(ed.text().contains("    outer(inner(42), 99)\n"));
    assert_eq!(ed.primary_cursor_utf16(), (1, 24));
    assert!(!ed.has_active_snippet());
}

#[test]
fn ide_neovim_layout_independent_controls_tabs_discard_confirm_and_normal_only_ctrl_arrows() {
    use crate::workspace::WorkspacePane;

    let proj = TempProject::new("neovim_workflow");
    let file_a = proj.dir.join("alpha.rs");
    let file_b = proj.dir.join("beta.rs");
    fs::write(&file_a, "fn alpha() {\n    let x = 1;\n}\n").expect("write alpha.rs");
    fs::write(&file_b, "fn beta() {\n    let y = 2;\n}\n").expect("write beta.rs");

    let mut app = build_app(
        Some(proj.dir.clone()),
        vec![file_a.clone(), file_b.clone()],
        true,
    )
    .into_headless_view(1280, 780, build_ide_workspace)
    .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let _ = ws.ext_plugins.set_enabled("lsp-bridge", false);
    let _ = ws.open_path(&file_a).expect("focus alpha");
    ws.focus_editor();
    app.render_frame().expect("alpha focused");

    let none = Modifiers::default();
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // 1. With Vim OFF, `Ctrl+ArrowLeft/Down` MUST NOT switch panes!
    assert!(!ws.vim_mode.get_untracked());
    app.press_key(Key::ArrowLeft, ctrl, None);
    app.press_key(Key::ArrowDown, ctrl, None);
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Editor);

    // 2. Toggle Vim mode on Russian layout (`Alt+м`) -> enables Vim Normal mode!
    app.press_key(Key::Character('м'), alt, None);
    app.render_frame().expect("vim toggled via Alt+м");
    assert!(ws.vim_mode.get_untracked());
    let buf_a = ws.active_buffer().expect("alpha buf");
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Normal);

    // 3. Russian layout Normal commands: `ш` (i) enters Insert mode, where `Ctrl+Arrow` MUST NOT
    //    switch panes; `Esc` returns to Normal where `Ctrl+ArrowLeft` DOES switch to Sidebar!
    app.press_key(Key::Character('ш'), none, Some("ш"));
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Insert);
    app.press_key(Key::ArrowLeft, ctrl, None);
    app.press_key(Key::ArrowDown, ctrl, None);
    assert_eq!(
        ws.active_pane.get_untracked(),
        WorkspacePane::Editor,
        "Ctrl+Arrows in Vim Insert mode must NOT switch panes"
    );
    app.press_key(Key::Escape, none, None);
    assert_eq!(buf_a.editor.vim_mode.get_untracked(), VimMode::Normal);

    app.press_key(Key::ArrowLeft, ctrl, None);
    app.render_frame().expect("Ctrl+Left in Normal -> Sidebar");
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Sidebar);
    app.press_key(Key::ArrowRight, ctrl, None);
    app.render_frame().expect("Ctrl+Right -> Editor");
    assert_eq!(ws.active_pane.get_untracked(), WorkspacePane::Editor);

    // 4. Normal mode `Tab` & `Shift+Tab` cycle open tabs (`alpha.rs` <-> `beta.rs`).
    assert_eq!(ws.active_buffer().expect("cur").title, "alpha.rs");
    app.press_key(Key::Tab, none, None);
    app.render_frame().expect("Tab -> beta.rs");
    assert_eq!(ws.active_buffer().expect("next").title, "beta.rs");
    app.press_key(Key::Tab, shift, None);
    app.render_frame().expect("Shift+Tab -> alpha.rs");
    assert_eq!(ws.active_buffer().expect("prev").title, "alpha.rs");

    // 5. Russian Normal mode `о` (`j`) moves cursor down; `л` (`k`) moves up; `Ж` (`:`) + `ц` (`w`) saves!
    let start_line = buf_a.editor.cursor_line_col.get_untracked().0;
    app.press_key(Key::Character('о'), none, Some("о"));
    assert_eq!(
        buf_a.editor.cursor_line_col.get_untracked().0,
        start_line + 1
    );
    app.press_key(Key::Character('л'), none, Some("л"));
    assert_eq!(buf_a.editor.cursor_line_col.get_untracked().0, start_line);

    buf_a.editor.insert_text("// saved_via_ru_ex\n");
    assert!(buf_a.editor.dirty.get_untracked());
    app.press_key(Key::Character('Ж'), shift, Some("Ж"));
    app.render_frame().expect("palette opened via Russian Ж");
    assert!(ws.palette_open.get_untracked());
    app.press_key(Key::Character('ц'), none, Some("ц"));
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("saved via Russian :ц");
    assert!(
        !buf_a.editor.dirty.get_untracked(),
        ":ц on Russian layout must save like :w"
    );

    // Dirty the buffer, then test `<Space>x` (and Russian `<Space>ч`) discard confirmation modal
    // with Yes/Discard focused by default!
    buf_a.editor.insert_text("// unsaved_edit\n");
    assert!(buf_a.editor.dirty.get_untracked());

    // `<Space>` + `ч` (Russian `x`) opens the unsaved-changes confirmation modal.
    app.press_key(Key::Space, none, Some(" "));
    app.press_key(Key::Character('ч'), none, Some("ч"));
    app.render_frame().expect("discard modal open");
    assert!(ws.prompt_open.get_untracked());
    assert!(app.has_text("Unsaved Changes"));
    assert!(app.has_text("Yes, Discard"));

    // Pressing `Escape` cancels and preserves the dirty buffer!
    app.press_key(Key::Escape, none, None);
    app.render_frame().expect("discard modal cancelled");
    assert!(!ws.prompt_open.get_untracked());
    assert_eq!(ws.tabs.get_untracked().len(), 2);
    assert_eq!(ws.active_buffer().expect("still open").title, "alpha.rs");

    // Trigger `<Space>x` again and press `Enter` immediately -> Yes is default, so it discards & closes!
    app.press_key(Key::Space, none, Some(" "));
    app.press_key(Key::Character('x'), none, Some("x"));
    app.render_frame().expect("discard modal reopened");
    assert!(ws.prompt_open.get_untracked());
    app.press_key(Key::Enter, none, None);
    app.render_frame().expect("discard confirmed via Enter");
    assert!(!ws.prompt_open.get_untracked());
    assert_eq!(ws.tabs.get_untracked().len(), 1);
    assert_eq!(ws.active_buffer().expect("remaining").title, "beta.rs");

    // Clean buffer `beta.rs` closes immediately on `<Space>x` without a prompt!
    app.press_key(Key::Space, none, Some(" "));
    app.press_key(Key::Character('x'), none, Some("x"));
    app.render_frame().expect("clean tab closed immediately");
    assert!(!ws.prompt_open.get_untracked());
    assert_eq!(ws.tabs.get_untracked().len(), 0);
}

#[test]
fn ide_lsp_rename_format_code_actions_hover_k_and_after_save_hooks() {
    use std::time::{Duration, Instant};

    let proj = TempProject::new("lsp_neovim_full");
    let main_file = proj.dir.join("main.xyz");
    let helper_file = proj.dir.join("helper.xyz");
    fs::write(&main_file, "fn main() {\n    old_fn();\n}\n").expect("write main.xyz");
    fs::write(&helper_file, "fn old_fn() {}\n").expect("write helper.xyz");

    let mut app = build_app(Some(proj.dir.clone()), vec![], true)
        .into_headless_view(1280, 760, build_ide_workspace)
        .expect("boot IDE");
    app.render_frame().expect("frame 0");

    let ws = app.use_context::<Workspace>();
    let user_dir = ws.ext_plugins.user_dir().expect("user plugins dir").clone();

    // 1. Install mock LSP plugin supporting hover, rename (cross-file), formatting, codeAction!
    let lsp_dir = user_dir.join("mock-nvim-lsp");
    fs::create_dir_all(&lsp_dir).expect("mkdir mock-nvim-lsp");
    let mock_py = lsp_dir.join("server.py");
    let main_uri = format!("file://{}", main_file.to_string_lossy());
    let helper_uri = format!("file://{}", helper_file.to_string_lossy());
    fs::write(
        &mock_py,
        format!(
            r#"#!/usr/bin/env python3
import sys, json

MAIN_URI = {main_uri:?}
HELPER_URI = {helper_uri:?}

def read_msg():
    headers = {{}}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b'\r\n', b'\n'):
            break
        k, v = line.decode('utf-8').split(':', 1)
        headers[k.strip().lower()] = v.strip()
    n = int(headers.get('content-length', '0'))
    return json.loads(sys.stdin.buffer.read(n).decode('utf-8'))

def send_msg(obj):
    data = json.dumps(obj).encode('utf-8')
    sys.stdout.buffer.write(f"Content-Length: {{len(data)}}\r\n\r\n".encode('ascii') + data)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    m = msg.get('method')
    if m == 'initialize':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'capabilities': {{
                'hoverProvider': True,
                'renameProvider': True,
                'documentFormattingProvider': True,
                'codeActionProvider': True
            }}
        }}}})
    elif m == 'textDocument/hover':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'contents': {{'kind': 'markdown', 'value': 'Hover via Shift+K works!'}}
        }}}})
    elif m == 'textDocument/rename':
        new_name = msg['params']['newName']
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{
            'changes': {{
                MAIN_URI: [{{'range': {{'start': {{'line': 1, 'character': 4}}, 'end': {{'line': 1, 'character': 10}}}}, 'newText': new_name}}],
                HELPER_URI: [{{'range': {{'start': {{'line': 0, 'character': 3}}, 'end': {{'line': 0, 'character': 9}}}}, 'newText': new_name}}]
            }}
        }}}})
    elif m == 'textDocument/formatting':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': [{{
            'range': {{'start': {{'line': 0, 'character': 0}}, 'end': {{'line': 0, 'character': 0}}}},
            'newText': '// formatted\n'
        }}]}})
    elif m == 'textDocument/codeAction':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': [{{
            'title': 'Add doc comment',
            'isPreferred': True,
            'edit': {{
                'changes': {{
                    MAIN_URI: [{{'range': {{'start': {{'line': 0, 'character': 0}}, 'end': {{'line': 0, 'character': 0}}}}, 'newText': '/// main doc\n'}}]
                }}
            }}
        }}]}})
    elif m == 'shutdown':
        send_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': None}})
    elif m == 'exit':
        break
"#
        ),
    )
    .expect("write mock server.py");

    fs::write(
        lsp_dir.join("plugin.toml"),
        format!(
            r#"[plugin]
id = "mock-nvim-lsp"
name = "Mock Nvim LSP"
version = "0.1.0"
default_enabled = true

[permissions]
exec_lsp = true

[[lsp]]
id = "mock-nvim"
command = "python3"
args = [{:?}]
language_ids = ["xyz"]
extensions = ["xyz"]
"#,
            mock_py.to_string_lossy()
        ),
    )
    .expect("write lsp plugin.toml");

    // 2. Install a Rhai plugin implementing `on_after_save`!
    let hook_dir = user_dir.join("after-save-hook");
    fs::create_dir_all(&hook_dir).expect("mkdir after-save-hook");
    fs::write(
        hook_dir.join("plugin.toml"),
        r#"[plugin]
id = "after-save-hook"
name = "After Save Hook"
version = "0.1.0"
default_enabled = true
script = "main.rhai"

[permissions]
read_workspace = true
"#,
    )
    .expect("write hook plugin.toml");
    fs::write(
        hook_dir.join("main.rhai"),
        r#"
fn on_after_save(text, path) {
    log("AFTER_SAVE_FIRED:" + path);
}
"#,
    )
    .expect("write main.rhai");

    ws.ext_plugins.reload_all();
    let main_id = ws.open_path(&main_file).expect("open main.xyz");
    ws.vim_mode.set(true);
    ws.focus_editor();
    app.render_frame().expect("opened main.xyz");
    let buf = ws
        .buffers
        .borrow()
        .get(&main_id)
        .cloned()
        .expect("main buf");

    let wait_until = |cond: &dyn Fn() -> bool| -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            iney::reactive::drain_cross_thread_updates();
            iney::runtime::tick_local();
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    };

    let none = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // A. `Shift+K` (`K` AND Russian `Л`) in Vim Normal mode opens LSP Hover popup!
    buf.editor.jump_to_utf16(1, 5);
    app.press_key(Key::Character('Л'), shift, Some("Л"));
    assert!(
        wait_until(&|| buf.editor.hover.with_untracked(Option::is_some)),
        "Shift+K (Russian Л) in Normal mode must trigger LSP hover"
    );
    app.render_frame().expect("hover rendered");
    assert!(app.has_text("Hover via Shift+K works!"));

    // B. `F2` opens Rename Symbol prompt prefilled with `old_fn`, submitting renames BOTH
    //    open `main.xyz` AND closed `helper.xyz` on disk!
    app.press_key(Key::F(2), none, None);
    app.render_frame().expect("rename prompt open");
    assert!(ws.prompt_open.get_untracked());
    assert_eq!(ws.prompt_input.get_untracked(), "old_fn");
    ws.prompt_input.set(String::from("new_fn"));
    app.press_key(Key::Enter, none, None);
    assert!(
        wait_until(&|| buf.editor.text().contains("new_fn();")),
        "LSP rename must update open buffer `main.xyz`"
    );
    assert!(
        fs::read_to_string(&helper_file)
            .expect("read helper.xyz")
            .contains("fn new_fn() {}"),
        "LSP rename must also update closed workspace file `helper.xyz` on disk"
    );

    // C. `<Space>ca` (`Ctrl+.`) fetches LSP Code Actions and populates the context menu!
    ws.focus_editor();
    app.render_frame().expect("focused for code actions");
    app.press_key(Key::Space, none, Some(" "));
    app.press_key(Key::Character('c'), none, Some("c"));
    app.press_key(Key::Character('a'), none, Some("a"));
    assert!(
        wait_until(&|| ws.context_menu.open.get_untracked()),
        "<Space>ca must open LSP Code Actions menu"
    );
    app.render_frame().expect("code action menu visible");
    assert!(app.has_text("Add doc comment"));
    ws.context_menu.close();

    // D. Post-save actions: enable `format_on_save` and press `<Space>w` -> runs `on_after_save`
    //    Rhai hook AND triggers LSP formatting + atomic disk persistence!
    ws.format_on_save.set(true);
    ws.focus_editor();
    app.render_frame()
        .expect("editor refocused after code action menu");
    app.press_key(Key::Space, none, Some(" "));
    app.press_key(Key::Character('w'), none, Some("w"));
    assert!(
        ws.output_log
            .get_untracked()
            .iter()
            .any(|line| line.contains("AFTER_SAVE_FIRED:")),
        "saving a file must invoke Rhai `on_after_save` post-save hooks"
    );
    assert!(
        wait_until(&|| buf.editor.text().starts_with("// formatted\n")
            && !buf.editor.dirty.get_untracked()),
        "format_on_save must format via LSP and persist cleanly without dirty state"
    );
    assert!(
        fs::read_to_string(&main_file)
            .expect("read formatted main.xyz")
            .starts_with("// formatted\n")
    );

    ws.ext_plugins.lsp.shutdown_all();
    let _ = fs::remove_dir_all(&user_dir);
}
