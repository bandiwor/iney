//! Unit and Headless UI visual integration tests for [`super::file_dialog`].

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use iney_core::{HeadlessApp, Role, col, reset_animations};
use iney_reactive::{create_signal, reset_runtime};

use super::{
    FileDialogConfig, FileDialogResult, FileDialogState, FileFilter, FileSelectionMode,
    FileSortKey, SortOrder, file_dialog, format_bytes, glob_matches,
};
use crate::theme::{Theme, ThemeTokens};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new(tag: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "iney-file-dialog-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("crates_src")).expect("create crates_src");
        fs::create_dir_all(root.join("assets_dir")).expect("create assets_dir");

        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .expect("write Cargo.toml");
        fs::write(root.join("README.md"), "# iney UI framework\n").expect("write README.md");
        fs::write(root.join("test_alpha.dsl"), "screen main { row {} }\n")
            .expect("write test_alpha.dsl");
        fs::write(root.join("logo.png"), vec![0x89_u8; 2048]).expect("write logo.png");
        fs::write(
            root.join("very_long_filename_that_should_clip_gracefully_without_bleeding.rs"),
            "pub fn ok() {}\n",
        )
        .expect("write long rs");
        fs::write(root.join(".hidden_env"), "SECRET=1\n").expect("write hidden");
        fs::write(root.join("crates_src/lib.rs"), "pub mod ui;\n").expect("write lib.rs");
        fs::write(root.join("crates_src/mod.rs"), "pub fn init() {}\n").expect("write mod.rs");
        fs::write(root.join("assets_dir/banner.png"), vec![0xFF_u8; 4096])
            .expect("write banner.png");

        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn glob_matcher_handles_wildcards_and_case_sensitivity() {
    assert!(glob_matches("*.rs", "main.rs", false));
    assert!(glob_matches("*.RS", "main.rs", false));
    assert!(!glob_matches("*.RS", "main.rs", true));
    assert!(glob_matches("test_*.dsl", "test_alpha.dsl", false));
    assert!(glob_matches("lib.?s", "lib.rs", true));
    assert!(!glob_matches("lib.?s", "lib.toml", true));
    assert!(glob_matches("*alpha*dsl", "test_alpha.dsl", false));
    assert!(glob_matches("*", "", true));
    assert!(!glob_matches("Cargo.toml", "Cargo.lock", false));
}

#[test]
fn filters_match_extensions_exact_names_globs_and_custom_predicates() {
    let tree = TempTree::new("filters");
    let entries = super::scan_directory(tree.path()).expect("scan temp dir");

    let by_name = |name: &str| {
        entries
            .iter()
            .find(|e| e.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("missing entry {name}"))
    };

    let ext_filter = FileFilter::extensions("Rust & TOML", [".rs", "toml"]);
    assert!(ext_filter.matches(&by_name("Cargo.toml")));
    assert!(ext_filter.matches(&by_name(
        "very_long_filename_that_should_clip_gracefully_without_bleeding.rs"
    )));
    assert!(!ext_filter.matches(&by_name("logo.png")));
    assert_eq!(ext_filter.primary_extension(), Some("rs"));

    let exact_filter = FileFilter::exact_names("Manifests", ["Cargo.toml", "README.md"]);
    assert!(exact_filter.matches(&by_name("Cargo.toml")));
    assert!(exact_filter.matches(&by_name("README.md")));
    assert!(!exact_filter.matches(&by_name("test_alpha.dsl")));

    let glob_filter = FileFilter::globs("DSL", ["test_*.dsl"]);
    assert!(glob_filter.matches(&by_name("test_alpha.dsl")));
    assert!(!glob_filter.matches(&by_name("Cargo.toml")));

    let combined = FileFilter::extensions("Large PNG", ["png"])
        .with_exact_names(["Cargo.toml"])
        .with_predicate(|e| e.size_bytes >= 1024);
    assert!(combined.matches(&by_name("logo.png")));
    assert!(!combined.matches(&by_name("Cargo.toml"))); // fails size predicate
    assert_eq!(format_bytes(2048), "2.0 KB");

    // Multi-byte UTF-8 extension longer than 5 bytes must truncate by char, never panic on byte slice.
    let mut utf8_entry = by_name("logo.png");
    utf8_entry.extension = Some(String::from("текстфайл"));
    assert_eq!(utf8_entry.kind_badge(), "текст");
}

#[test]
fn state_supports_all_six_selection_modes_navigation_search_hidden_and_sorting() {
    reset_runtime();
    let tree = TempTree::new("state-modes");

    // 1. SingleFile: filters, live search (substring + glob), hidden files, sorting, history.
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::SingleFile)
            .initial_dir(tree.path())
            .filters([
                FileFilter::extensions("Rust & TOML", ["rs", "toml"]),
                FileFilter::exact_names("Manifests", ["Cargo.toml"]),
                FileFilter::all(),
            ]),
    );
    let state = FileDialogState::new(cfg);

    // Filter 0 ("Rust & TOML"): directories always shown + Cargo.toml + *.rs (hidden excluded).
    let names: Vec<String> = state
        .filtered_entries
        .get_untracked()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    assert!(names.contains(&String::from("crates_src")));
    assert!(names.contains(&String::from("Cargo.toml")));
    assert!(!names.contains(&String::from("logo.png")));
    assert!(!names.contains(&String::from(".hidden_env")));

    // Switch to All Files + enable hidden files.
    state.set_filter_index(2);
    state.toggle_hidden();
    assert!(
        state
            .filtered_entries
            .get_untracked()
            .iter()
            .any(|e| e.name == ".hidden_env")
    );

    // Live glob search `*.dsl`.
    state.search_query.set(String::from("*.dsl"));
    state.recompute_filtered();
    assert_eq!(state.filtered_entries.get_untracked().len(), 1);
    assert_eq!(
        state.filtered_entries.get_untracked()[0].name,
        "test_alpha.dsl"
    );
    state.search_query.set(String::new());
    state.recompute_filtered();

    // Sort by Size Desc: largest file first among files (dirs remain first).
    state.set_sort(FileSortKey::Size);
    state.set_sort(FileSortKey::Size);
    assert_eq!(state.sort_key.get_untracked(), FileSortKey::Size);
    assert_eq!(state.sort_order.get_untracked(), SortOrder::Desc);
    let first_file = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| !e.is_dir)
        .expect("at least one file");
    assert_eq!(first_file.name, "logo.png");

    // Navigate into `crates_src` -> back -> forward -> up.
    state.navigate_to(tree.path().join("crates_src"));
    assert_eq!(
        state.current_dir.get_untracked(),
        tree.path().join("crates_src")
    );
    assert_eq!(state.history_back_len.get_untracked(), 1);
    state.go_back();
    assert_eq!(state.current_dir.get_untracked(), tree.path());
    assert_eq!(state.history_fwd_len.get_untracked(), 1);
    state.go_forward();
    assert_eq!(
        state.current_dir.get_untracked(),
        tree.path().join("crates_src")
    );
    state.go_up();
    assert_eq!(state.current_dir.get_untracked(), tree.path());

    // 2. MultipleFiles across TWO subdirectories!
    cfg.set(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .initial_dir(tree.path())
            .filter(FileFilter::all()),
    );
    state.reset_from_config();
    let cargo_entry = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| e.name == "Cargo.toml")
        .expect("Cargo.toml");
    state.toggle_path_selection(&cargo_entry);
    state.navigate_to(tree.path().join("crates_src"));
    let lib_entry = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| e.name == "lib.rs")
        .expect("lib.rs");
    state.toggle_path_selection(&lib_entry);
    assert_eq!(
        state.try_confirm(),
        Some(FileDialogResult::Selected(vec![
            tree.path().join("Cargo.toml"),
            tree.path().join("crates_src/lib.rs"),
        ]))
    );

    // 3. SingleFolder: confirms current_dir when nothing explicitly selected.
    cfg.set(FileDialogConfig::new(FileSelectionMode::SingleFolder).initial_dir(tree.path()));
    state.reset_from_config();
    assert_eq!(
        state.try_confirm(),
        Some(FileDialogResult::Selected(vec![tree.path().to_path_buf()]))
    );

    // 4. MultipleFolders: select both `assets_dir` and `crates_src`.
    cfg.set(FileDialogConfig::new(FileSelectionMode::MultipleFolders).initial_dir(tree.path()));
    state.reset_from_config();
    state.select_all_visible();
    let Some(FileDialogResult::Selected(dirs)) = state.try_confirm() else {
        panic!("expected selected folders");
    };
    assert_eq!(dirs.len(), 2);
    assert!(dirs.iter().all(|p| p.is_dir()));

    // 5. FilesAndFolders: select one folder AND one file together.
    cfg.set(FileDialogConfig::new(FileSelectionMode::FilesAndFolders).initial_dir(tree.path()));
    state.reset_from_config();
    let entries = state.filtered_entries.get_untracked();
    let dir_entry = entries.iter().find(|e| e.is_dir).expect("dir");
    let file_entry = entries
        .iter()
        .find(|e| e.name == "README.md")
        .expect("file");
    state.toggle_path_selection(dir_entry);
    state.toggle_path_selection(file_entry);
    let Some(FileDialogResult::Selected(mixed)) = state.try_confirm() else {
        panic!("expected mixed selection");
    };
    assert_eq!(mixed.len(), 2);
    assert!(mixed.iter().any(|p| p.is_dir()));
    assert!(mixed.iter().any(|p| p.is_file()));

    // 6. SaveFile: auto-appends filter extension reactively + reports folder creation errors.
    cfg.set(
        FileDialogConfig::new(FileSelectionMode::SaveFile)
            .initial_dir(tree.path())
            .default_file_name("report")
            .filters([
                FileFilter::extensions("PNG Image", ["png"]),
                FileFilter::extensions("JSON", ["json"]),
            ]),
    );
    state.reset_from_config();
    let reactive_save = create_signal(None::<PathBuf>);
    {
        let st_eff = state.clone();
        iney_reactive::create_effect(move || {
            reactive_save.set(st_eff.resolved_save_path());
        });
    }
    assert_eq!(
        reactive_save.get_untracked(),
        Some(tree.path().join("report.png"))
    );
    state.set_filter_index(1);
    assert_eq!(
        reactive_save.get_untracked(),
        Some(tree.path().join("report.json"))
    );
    state.new_folder_name.set(String::from("exports"));
    assert!(state.create_new_folder().is_ok());
    assert!(tree.path().join("exports").is_dir());
    // Creating an already-existing folder must populate `error_message` for the UI banner.
    state.new_folder_name.set(String::from("exports"));
    assert!(state.create_new_folder().is_err());
    assert!(state.error_message.get_untracked().is_some());
}

#[test]
fn file_dialog_ui_renders_and_handles_clicks_across_themes_modes_and_widths() {
    let tree = TempTree::new("ui-visual");

    // 1. Dark theme: MultipleFiles + clicking rows + confirming via real UI clicks.
    {
        reset_runtime();
        reset_animations();
        let captured: Rc<RefCell<Option<FileDialogResult>>> = Rc::new(RefCell::new(None));
        let captured_cb = Rc::clone(&captured);
        let dir = tree.path().to_path_buf();

        let mut app = HeadlessApp::new(1024, 680, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
            let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
            let open = create_signal(true);
            let cfg = create_signal(
                FileDialogConfig::new(FileSelectionMode::MultipleFiles)
                    .title("Open Project Files")
                    .initial_dir(dir.clone())
                    .place("Workspace", dir.clone())
                    .filters([
                        FileFilter::all(),
                        FileFilter::extensions("Rust & TOML", ["rs", "toml"]),
                        FileFilter::exact_names("Manifests", ["Cargo.toml", "README.md"]),
                        FileFilter::globs("DSL", ["*.dsl"]),
                    ]),
            );
            let cb = Rc::clone(&captured_cb);
            col()
                .w_full()
                .h_full()
                .bind_bg(move || theme.get().bg)
                .child(file_dialog(theme, cfg, open, move |res| {
                    *cb.borrow_mut() = Some(res);
                }))
        });

        for _ in 0..30 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("dark file dialog frame 0");

        // Click two file rows ("Cargo.toml" and "README.md") via accessibility labels.
        for target in ["File Cargo.toml", "File README.md"] {
            let id = app
                .scene()
                .iter_nodes()
                .find(|(_, n)| {
                    n.is_visible()
                        && n.semantics.role == Role::ListItem
                        && n.semantics.label() == Some(target)
                })
                .map_or_else(|| panic!("missing row {target}"), |(id, _)| id);
            let rect = app.scene().node_rect(id);
            app.click(rect.center());
            app.render_frame().expect("after row click");
        }

        let dark_png = std::env::temp_dir().join("iney-file-dialog-dark.png");
        app.save_png(&dark_png).expect("save dark file dialog png");
        assert!(dark_png.exists());

        // Click Confirm button and verify callback received BOTH selected files!
        let confirm_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Confirm file selection")
            })
            .map(|(id, _)| id)
            .expect("confirm button");
        let confirm_rect = app.scene().node_rect(confirm_id);
        app.click(confirm_rect.center());
        app.render_frame().expect("after confirm");

        assert_eq!(
            *captured.borrow(),
            Some(FileDialogResult::Selected(vec![
                tree.path().join("Cargo.toml"),
                tree.path().join("README.md"),
            ]))
        );
    }

    // 2. Light theme: FilesAndFolders (shows checkboxes + "Open ▸" buttons on folders).
    {
        reset_runtime();
        reset_animations();
        let dir = tree.path().to_path_buf();
        let mut app =
            HeadlessApp::new(1024, 680, 1.0, ThemeTokens::light(false).bg, move |_, _| {
                let theme = Theme::new(ThemeTokens::light_with_hue(255.0, false));
                let open = create_signal(true);
                let cfg = create_signal(
                    FileDialogConfig::new(FileSelectionMode::FilesAndFolders)
                        .title("Attach Files & Folders")
                        .initial_dir(dir.clone())
                        .place("Workspace", dir.clone())
                        .filters([
                            FileFilter::all(),
                            FileFilter::extensions("Rust", ["rs", "toml"]),
                        ])
                        .confirm_label("Attach"),
                );
                col()
                    .w_full()
                    .h_full()
                    .bind_bg(move || theme.get().bg)
                    .child(file_dialog(theme, cfg, open, |_| {}))
            });

        for _ in 0..30 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("light frame 0");

        // Select one folder AND one file!
        for target in ["Folder crates_src", "File logo.png"] {
            let id = app
                .scene()
                .iter_nodes()
                .find(|(_, n)| {
                    n.is_visible()
                        && n.semantics.role == Role::ListItem
                        && n.semantics.label() == Some(target)
                })
                .map_or_else(|| panic!("missing row {target}"), |(id, _)| id);
            let rect = app.scene().node_rect(id);
            // Click toward the left/checkbox area so we select the folder instead of "Open ▸".
            app.click(iney_math::Point::new(rect.left() + 40.0, rect.center().y));
            app.render_frame().expect("after mixed select");
        }

        let light_png = std::env::temp_dir().join("iney-file-dialog-light.png");
        app.save_png(&light_png).expect("save light png");
    }

    // 3. SaveFile mode with existing filename (`logo.png`) so overwrite warning renders!
    {
        reset_runtime();
        reset_animations();
        let dir = tree.path().to_path_buf();
        let mut app = HeadlessApp::new(1024, 680, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
            let theme = Theme::new(ThemeTokens::dark_with_hue(165.0, false));
            let open = create_signal(true);
            let cfg = create_signal(
                FileDialogConfig::new(FileSelectionMode::SaveFile)
                    .title("Export Image As")
                    .initial_dir(dir.clone())
                    .default_file_name("logo.png")
                    .filters([
                        FileFilter::extensions("PNG Image", ["png"]),
                        FileFilter::extensions("JSON", ["json"]),
                        FileFilter::all(),
                    ])
                    .confirm_label("Save File"),
            );
            col()
                .w_full()
                .h_full()
                .bind_bg(move || theme.get().bg)
                .child(file_dialog(theme, cfg, open, |_| {}))
        });

        for _ in 0..30 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("save dialog frame");
        let save_png = std::env::temp_dir().join("iney-file-dialog-save.png");
        app.save_png(&save_png).expect("save mode png");
    }

    // 4. Narrow viewport (440x680): Places sidebar auto-hides via container query.
    {
        reset_runtime();
        reset_animations();
        let dir = tree.path().to_path_buf();
        let mut app = HeadlessApp::new(440, 680, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
            let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
            let open = create_signal(true);
            let cfg = create_signal(
                FileDialogConfig::new(FileSelectionMode::MultipleFolders)
                    .title("Pick Folders")
                    .initial_dir(dir.clone()),
            );
            col()
                .w_full()
                .h_full()
                .bind_bg(move || theme.get().bg)
                .child(file_dialog(theme, cfg, open, |_| {}))
        });

        for _ in 0..30 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("narrow dialog frame");
        let narrow_png = std::env::temp_dir().join("iney-file-dialog-narrow.png");
        app.save_png(&narrow_png).expect("save narrow png");
    }
}

#[test]
fn file_dialog_back_forward_clears_single_selection_checks_existence_and_scans_async() {
    use iney_runtime::{reset_local_executor, tick_local};
    use std::time::{Duration, Instant};

    reset_runtime();
    reset_local_executor();
    let tree = TempTree::new("phase2-nav-async");

    // 1. R1-9: SingleFile selection is cleared on go_back / go_forward just like navigate_to,
    //    and confirming a file deleted externally returns None + error message.
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::SingleFile)
            .initial_dir(tree.path())
            .filter(FileFilter::all()),
    );
    let state = FileDialogState::new(cfg);

    let sub = tree.path().join("crates_src");
    state.navigate_to(sub.clone());
    let lib_entry = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| e.name == "lib.rs")
        .expect("lib.rs");
    state.toggle_path_selection(&lib_entry);
    assert_eq!(state.selected.get_untracked(), vec![sub.join("lib.rs")]);

    // Going back in SingleFile mode must clear stale selection from previous directory.
    state.go_back();
    assert!(
        state.selected.get_untracked().is_empty(),
        "go_back must clear selection in SingleFile mode"
    );

    // Select Cargo.toml, then go forward -> selection must clear again.
    let cargo_entry = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| e.name == "Cargo.toml")
        .expect("Cargo.toml");
    state.toggle_path_selection(&cargo_entry);
    assert_eq!(state.selected.get_untracked().len(), 1);
    state.go_forward();
    assert!(
        state.selected.get_untracked().is_empty(),
        "go_forward must clear selection in SingleFile mode"
    );

    // Select a file, delete it externally, then try_confirm -> must fail gracefully.
    let mod_entry = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .find(|e| e.name == "mod.rs")
        .expect("mod.rs");
    state.toggle_path_selection(&mod_entry);
    fs::remove_file(sub.join("mod.rs")).expect("remove mod.rs");
    assert!(
        state.try_confirm().is_none(),
        "try_confirm must reject files deleted on disk"
    );
    assert!(
        state.error_message.get_untracked().is_some(),
        "try_confirm must report missing path error"
    );

    // 2. R1-Perf-1 + Report #06: rapid navigate_to_async clears stale entries immediately while
    // loading, cancels superseded scan, and applies only the latest directory cleanly.
    let assets = tree.path().join("assets_dir");
    state.navigate_to_async(tree.path().to_path_buf());
    state.navigate_to_async(assets.clone());
    assert!(state.is_loading.get_untracked());
    assert_eq!(
        state.filtered_count.get_untracked(),
        0,
        "stale directory entries must be cleared immediately while loading the new folder"
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while state.is_loading.get_untracked() && Instant::now() < deadline {
        let _ = tick_local();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!state.is_loading.get_untracked(), "async scan must finish");
    assert_eq!(state.current_dir.get_untracked(), assets);
    let names: Vec<String> = state
        .filtered_entries
        .get_untracked()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(
        names,
        vec![String::from("banner.png")],
        "latest async directory scan must win cleanly without stale overwrite"
    );
}

#[test]
fn file_dialog_keeps_confirm_footer_full_height_in_short_680x480_window() {
    let tree = TempTree::new("short_win");
    reset_runtime();
    iney_core::reset_animations();

    let theme = Theme::new(ThemeTokens::dark(false));
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .initial_dir(tree.path().to_path_buf()),
    );
    let open = create_signal(true);

    let mut app = HeadlessApp::new(680, 480, 1.0, iney_math::Color::BLACK, move |_, _| {
        iney_core::col()
            .w_full()
            .h_full()
            .child(file_dialog(theme, cfg, open, |_| {}))
    });
    app.render_frame().expect("short window render");

    let confirm_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Confirm file selection"))
        .map(|(id, _)| id)
        .expect("Confirm file selection button");
    let confirm_rect = app.scene().node_rect(confirm_id);
    assert!(
        confirm_rect.height() >= 30.0 && confirm_rect.bottom() <= 480.0,
        "file_dialog confirm button must keep full height inside 680x480 window, got {confirm_rect:?}"
    );
}

#[test]
fn file_dialog_modern_ide_shortcuts_collapsible_search_hidden_toggle_and_empty_dir_confirm() {
    use iney_platform::{Key, Modifiers};

    let tree = TempTree::new("modern-ide-dialog");
    reset_runtime();
    reset_animations();

    let captured: Rc<RefCell<Option<FileDialogResult>>> = Rc::new(RefCell::new(None));
    let captured_cb = Rc::clone(&captured);
    let dir = tree.path().to_path_buf();
    let open = create_signal(true);
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .initial_dir(dir.clone())
            .place("Workspace", dir.clone())
            .allow_empty_dir_confirm(true),
    );

    let mut app = HeadlessApp::new(980, 620, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
        let cb = Rc::clone(&captured_cb);
        col()
            .w_full()
            .h_full()
            .bind_bg(move || theme.get().bg)
            .child(file_dialog(theme, cfg, open, move |res| {
                *cb.borrow_mut() = Some(res);
            }))
    });

    for _ in 0..30 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("initial modern dialog frame");

    // 1. No title header close button, no Select All / Clear buttons, no single-filter clutter,
    //    and search input starts collapsed into its icon button.
    let visible_button_labels: Vec<String> = app
        .scene()
        .iter_nodes()
        .filter(|(id, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && !app.scene().node_rect(*id).is_empty()
        })
        .filter_map(|(_, n)| n.semantics.label().map(str::to_owned))
        .collect();
    assert!(
        !visible_button_labels
            .iter()
            .any(|l| l == "Cancel file dialog")
    );
    assert!(!visible_button_labels.iter().any(|l| l == "Select All"));
    assert!(!visible_button_labels.iter().any(|l| l == "Clear"));
    assert!(visible_button_labels.iter().any(|l| l == "Open search"));

    // Confirm button is ACTIVE (opacity == 1.0) even with empty selection because current_dir is valid!
    let confirm_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Confirm file selection"))
        .map(|(id, _)| id)
        .expect("confirm button");
    assert!(
        (app.scene()
            .node(confirm_id)
            .expect("confirm node")
            .style
            .opacity
            - 1.0)
            .abs()
            < 0.01,
        "Open button must be active when empty selection confirms current folder"
    );

    // 2. Ctrl+H toggles hidden files on (showing `.hidden_env`), Ctrl+F opens & focuses search!
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    app.press_key(Key::Character('h'), ctrl, None);
    app.render_frame().expect("after Ctrl+H");
    assert!(
        app.scene().iter_nodes().any(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::ListItem
                && n.semantics.label() == Some("File .hidden_env")
        }),
        "Ctrl+H must reveal hidden dotfiles"
    );

    app.press_key(Key::Character('f'), ctrl, None);
    app.render_frame().expect("after Ctrl+F");
    let focused_label = app
        .scene()
        .focused_node()
        .and_then(|fid| app.scene().node(fid)?.semantics.label().map(str::to_owned));
    assert_eq!(
        focused_label.as_deref(),
        Some("Search"),
        "Ctrl+F must expand and focus the search input"
    );

    if let Ok(preview_dir) = std::env::var("INEY_PREVIEW_DIR") {
        let _ = fs::create_dir_all(&preview_dir);
        let _ = app.save_png(format!("{preview_dir}/file_dialog_search_expanded.png"));
    }

    // First Esc collapses the expanded search box without closing the dialog!
    app.press_key(Key::Escape, Modifiers::default(), None);
    app.render_frame().expect("Esc collapses search");
    assert!(
        open.get_untracked(),
        "Esc with search open must not close dialog"
    );

    // 3. Ctrl+A selects all visible files; Esc clears selection WITHOUT closing; next Esc closes!
    app.scene_mut().set_focus(None, false);
    app.press_key(Key::Character('a'), ctrl, None);
    app.render_frame().expect("after Ctrl+A");
    assert!(
        app.scene().iter_nodes().any(|(_, n)| {
            n.is_visible()
                && matches!(
                    &n.content,
                    iney_core::scene::NodeContent::Text(t) if t.text.starts_with("Open (")
                )
        }),
        "Ctrl+A must select all visible files"
    );

    app.press_key(Key::Escape, Modifiers::default(), None);
    app.render_frame().expect("first Esc clears selection");
    assert!(
        open.get_untracked(),
        "Esc with active selection must clear selection rather than closing dialog"
    );
    assert!(
        !app.scene().iter_nodes().any(|(_, n)| {
            n.is_visible()
                && matches!(
                    &n.content,
                    iney_core::scene::NodeContent::Text(t) if t.text.starts_with("Open (")
                )
        }),
        "selection count must be cleared after first Esc"
    );

    // 4. Enter with nothing selected opens the current directory directly!
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("Enter opens current dir");
    assert!(!open.get_untracked());
    assert_eq!(
        *captured.borrow(),
        Some(FileDialogResult::Selected(vec![dir.clone()]))
    );

    // 5. Reopen in SingleFolder (Open Workspace) mode: NO `Open ▸` row buttons on folders,
    //    and Esc with empty selection closes immediately!
    *captured.borrow_mut() = None;
    cfg.set(FileDialogConfig::new(FileSelectionMode::SingleFolder).initial_dir(dir));
    open.set(true);
    app.render_frame().expect("reopen SingleFolder");
    assert!(
        !app.scene().iter_nodes().any(|(_, n)| {
            n.is_visible()
                && n.semantics
                    .label()
                    .is_some_and(|l| l.starts_with("Open folder "))
        }),
        "SingleFolder (Open Workspace) dialog must not render per-row Open buttons"
    );

    app.press_key(Key::Escape, Modifiers::default(), None);
    app.render_frame().expect("Esc closes when empty");
    assert!(!open.get_untracked());
    assert_eq!(*captured.borrow(), Some(FileDialogResult::Cancelled));
}

#[test]
fn file_dialog_arrow_navigation_and_space_toggle_selection() {
    use iney_platform::{Key, Modifiers};

    let tree = TempTree::new("arrow-space-nav");
    reset_runtime();
    reset_animations();

    let captured: Rc<RefCell<Option<FileDialogResult>>> = Rc::new(RefCell::new(None));
    let captured_cb = Rc::clone(&captured);
    let dir = tree.path().to_path_buf();
    let open = create_signal(true);
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .initial_dir(dir.clone())
            .filter(FileFilter::all()),
    );

    let mut app = HeadlessApp::new(980, 620, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark(false));
        let cb = Rc::clone(&captured_cb);
        col()
            .w_full()
            .h_full()
            .bind_bg(move || theme.get().bg)
            .child(file_dialog(theme, cfg, open, move |res| {
                *cb.borrow_mut() = Some(res);
            }))
    });
    app.render_frame().expect("initial frame");

    // Sorted order (dirs first, then files alphabetically):
    // 0: assets_dir, 1: crates_src, 2: Cargo.toml, 3: logo.png, 4: README.md, ...
    // ArrowDown 3 times -> focuses index 2 ("Cargo.toml"):
    // 1st ArrowDown activates index 0, 2nd -> 1, 3rd -> 2!
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    app.press_key(Key::Space, Modifiers::default(), None); // toggle Cargo.toml ON
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // index 3 (logo.png)
    app.press_key(Key::Space, Modifiers::default(), None); // toggle logo.png ON
    app.press_key(Key::Space, Modifiers::default(), None); // toggle logo.png OFF
    app.press_key(Key::ArrowDown, Modifiers::default(), None); // index 4 (README.md)
    app.press_key(Key::Space, Modifiers::default(), None); // toggle README.md ON
    app.render_frame().expect("after arrow + space selection");

    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("after Enter confirm");
    assert!(!open.get_untracked());
    assert_eq!(
        *captured.borrow(),
        Some(FileDialogResult::Selected(vec![
            dir.join("Cargo.toml"),
            dir.join("README.md"),
        ]))
    );
}

#[test]
fn file_dialog_immediate_enter_opens_current_folder_and_dividers_match_border_subtle() {
    use iney_platform::{Key, Modifiers};

    let tree = TempTree::new("immediate-enter");
    reset_runtime();
    reset_animations();

    let captured: Rc<RefCell<Option<FileDialogResult>>> = Rc::new(RefCell::new(None));
    let captured_cb = Rc::clone(&captured);
    let dir = tree.path().to_path_buf();
    let open = create_signal(false);
    let cfg = create_signal(
        FileDialogConfig::new(FileSelectionMode::MultipleFiles)
            .initial_dir(dir.clone())
            .allow_empty_dir_confirm(true),
    );
    let expected_border = ThemeTokens::dark(false).border_subtle;

    let mut app = HeadlessApp::new(980, 620, 1.0, ThemeTokens::dark(false).bg, move |_, _| {
        let theme = Theme::new(ThemeTokens::dark(false));
        let cb = Rc::clone(&captured_cb);
        col()
            .w_full()
            .h_full()
            .bind_bg(move || theme.get().bg)
            .child(file_dialog(theme, cfg, open, move |res| {
                *cb.borrow_mut() = Some(res);
            }))
    });
    app.render_frame().expect("closed initial frame");

    // 1. Open dialog dynamically (same transition as Ctrl+O in IDE) and press Enter IMMEDIATELY!
    open.set(true);
    app.render_frame().expect("opened frame");

    // Verify all 1px horizontal dividers use `theme.border_subtle` (never brighter alpha 0.75).
    let bright_dividers: Vec<_> = app
        .scene()
        .iter_nodes()
        .filter(|(id, n)| {
            let r = app.scene().node_rect(*id);
            n.is_visible()
                && (r.height() - 1.0).abs() < 0.25
                && r.width() > 200.0
                && (n.style.bg_color.a - expected_border.a).abs() > 0.05
        })
        .map(|(_, n)| n.style.bg_color)
        .collect();
    assert!(
        bright_dividers.is_empty(),
        "file dialog horizontal dividers must match border_subtle ({expected_border:?}), found mismatches: {bright_dividers:?}"
    );

    // Pressing Enter immediately with zero prior focus manipulation must confirm current folder!
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("immediate Enter confirm");
    assert!(
        !open.get_untracked(),
        "immediate Enter after opening file dialog must confirm and close"
    );
    assert_eq!(
        *captured.borrow(),
        Some(FileDialogResult::Selected(vec![dir.clone()])),
        "immediate Enter must open the current folder rather than clicking Back"
    );

    // 2. Also verify SingleFolder mode (Open Folder) confirms immediately on Enter!
    *captured.borrow_mut() = None;
    cfg.set(FileDialogConfig::new(FileSelectionMode::SingleFolder).initial_dir(dir.clone()));
    open.set(true);
    app.render_frame().expect("opened SingleFolder frame");
    app.press_key(Key::Enter, Modifiers::default(), None);
    app.render_frame().expect("SingleFolder immediate Enter");
    assert!(!open.get_untracked());
    assert_eq!(
        *captured.borrow(),
        Some(FileDialogResult::Selected(vec![dir]))
    );
}
