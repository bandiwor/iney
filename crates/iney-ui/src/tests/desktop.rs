//! Desktop control integration tests: resizable split panes, virtualized data tables,
//! collapsible tree views, markdown, OS file drops, bound forms, and async sorting.

use crate::*;

#[test]
fn desktop_controls_split_virtual_data_table_tree_view_markdown_and_dnd() {
    #[derive(Clone)]
    struct RowItem {
        id: usize,
        name: String,
        ms: u32,
    }

    use iney_core::{HeadlessApp, Role, col};
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use std::path::PathBuf;
    use std::rc::Rc;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let split_w = create_signal(220.0_f32);
    let clicked_link = create_signal(String::new());
    let selected_tree = create_signal(String::new());
    let moved_tree = create_signal(String::new());
    let selected_row_id = create_signal(usize::MAX);
    let dropped_files = create_signal(Vec::<PathBuf>::new());

    // 10,000 rows in virtualized data_table to prove O(visible) memory & instant sorting!
    let rows: Vec<RowItem> = (0..10_000_usize)
        .map(|i| RowItem {
            id: i,
            name: format!("task-{:05}", 10_000 - i),
            ms: ((i * 37) % 997) as u32,
        })
        .collect();
    let cols = vec![
        TableColumn::new("id", "ID", 76.0, |r: &RowItem| r.id.to_string())
            .sort_by(|a, b| a.id.cmp(&b.id)),
        TableColumn::new("name", "Name", 160.0, |r: &RowItem| r.name.clone())
            .sort_by(|a, b| a.name.cmp(&b.name)),
        TableColumn::new("ms", "Latency", 100.0, |r: &RowItem| format!("{} ms", r.ms))
            .sort_by(|a, b| a.ms.cmp(&b.ms)),
    ];
    let table_state = DataTableState::new(rows, &cols);
    let table_state_check = table_state.clone();

    let tree_roots = create_signal(vec![TreeNode::branch(
        "crates",
        "crates",
        vec![
            TreeNode::leaf("core", "iney-core"),
            TreeNode::leaf("ui", "iney-ui"),
        ],
    )]);
    let tree_state = TreeViewState::with_expanded(["crates"]);
    let tree_state_check = tree_state.clone();

    let mut app = HeadlessApp::new(980, 620, 1.0, Color::BLACK, move |_, _| {
        let left_tree = tree_view(
            theme,
            tree_roots,
            tree_state,
            move |id| selected_tree.set(id.to_owned()),
            Some(Rc::new(move |src, dst| {
                moved_tree.set(format!("{src}->{dst}"));
            })),
        );
        let right_table = data_table(theme, table_state, cols, 30.0, move |raw_idx| {
            selected_row_id.set(raw_idx);
        });
        col()
            .w_full()
            .h_full()
            .p(12.0)
            .gap(12.0)
            .child(
                col().w_full().h(280.0).child(resizable_split(
                    theme,
                    SplitOrientation::Horizontal,
                    split_w,
                    SplitConfig::default(),
                    left_tree,
                    right_table,
                )),
            )
            .child(markdown_view(
                theme,
                "## Notes\nRead **bold**, `code`, [docs](https://iney.dev), and ||spoiler||.\n> Quoted line",
                move |u| clicked_link.set(u.to_owned()),
            ))
            .child(file_drop_zone(
                theme,
                "Drop files",
                "Wayland wl_data_device",
                move |paths| dropped_files.set(paths.to_vec()),
            ))
    });

    app.render_frame().expect("desktop controls frame 1");

    // 1. Virtualized 10k-row data_table MUST materialize only visible rows (not 10,000!).
    assert!(
        app.scene().live_node_count() < 500,
        "10,000-row virtualized data_table must stay O(visible), got {} nodes",
        app.scene().live_node_count()
    );

    // 2. Drag the resizable_split handle by +60px and verify pane width updates smoothly.
    let split_handle = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Resize split pane"))
        .map(|(id, _)| id)
        .expect("split handle");
    let sh_rect = app.scene().node_rect(split_handle);
    app.drag(
        sh_rect.center(),
        Point::new(sh_rect.center().x + 60.0, sh_rect.center().y),
    );
    app.render_frame().expect("after split drag");
    assert!(
        (split_w.get() - 280.0).abs() < 4.0,
        "expected split width ~280, got {}",
        split_w.get()
    );

    // 3. Click "Sort by Name" header in data_table -> sorts ascending (`task-00001` first, raw idx 9999).
    let sort_name_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Sort by Name"))
        .map(|(id, _)| id)
        .expect("sort name header");
    let sort_rect = app.scene().node_rect(sort_name_btn);
    app.click(sort_rect.center());
    app.render_frame().expect("after sort");
    assert_eq!(table_state_check.raw_index_at(0), Some(9999));

    // 4. Drag "Resize Name column" by +40px -> column width grows smoothly.
    let col_resizer = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.label() == Some("Resize Name column"))
        .map(|(id, _)| id)
        .expect("column resizer");
    let cr_rect = app.scene().node_rect(col_resizer);
    app.drag(
        cr_rect.center(),
        Point::new(cr_rect.center().x + 40.0, cr_rect.center().y),
    );
    app.render_frame().expect("after col resize");
    let name_w = table_state_check.column_width(1).expect("col 1").get();
    assert!(
        (name_w - 200.0).abs() < 4.0,
        "expected Name col width ~200, got {name_w}"
    );

    // 5. Tree view keyboard navigation moves highlight without auto-opening; Enter activates files.
    let tree_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Tree)
        .map(|(id, _)| id)
        .expect("tree node");
    app.scene_mut().set_focus(Some(tree_id), true);
    app.press_key(Key::ArrowDown, Modifiers::default(), None);
    assert_eq!(tree_state_check.selected.get().as_deref(), Some("core"));
    assert_eq!(selected_tree.get(), "");
    app.press_key(Key::Enter, Modifiers::default(), None);
    assert_eq!(selected_tree.get(), "core");
    app.press_key(Key::ArrowLeft, Modifiers::default(), None);
    assert_eq!(tree_state_check.selected.get().as_deref(), Some("crates"));
    app.press_key(Key::ArrowLeft, Modifiers::default(), None);
    assert!(!tree_state_check.expanded.get().contains("crates"));

    // 6. OS file drop onto file_drop_zone.
    let drop_zone_rect = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.rare.as_deref().is_some_and(|r| r.on_file_drop.is_some()))
        .map(|(id, _)| app.scene().node_rect(id))
        .expect("file_drop_zone");
    app.drop_files(drop_zone_rect.center(), &[PathBuf::from("/tmp/readme.md")]);
    assert_eq!(dropped_files.get().len(), 1);
}

#[test]
fn desktop_controls_vertical_split_clamp_table_sort_selection_and_keyboard_scroll() {
    use iney_core::{Scene, col, scene::NodeContent};
    use iney_math::Size;
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use iney_text::TextEngine;

    reset_runtime();
    let theme = Theme::new(ThemeTokens::dark(false));
    let mut engine = TextEngine::new();

    // 1. Both Horizontal and Vertical splits clamp End cleanly to 292px (handle=8, second=200).
    for axis in [SplitOrientation::Horizontal, SplitOrientation::Vertical] {
        let mut scene = Scene::new(Size::new(500.0, 500.0), 1.0);
        let first = create_signal(200.0_f32);
        let root = resizable_split(theme, axis, first, SplitConfig::default(), col(), col())
            .mount(&mut scene);
        scene.set_root(root);
        scene.layout(&mut engine);
        let ids = scene.node(root).expect("root").children.clone();
        scene.set_focus(Some(ids[1]), true);
        scene.handle_key(Key::End, true, Modifiers::default(), None, None);
        scene.layout(&mut engine);
        assert!((first.get() - 292.0).abs() < 0.5, "axis={axis:?}");
        let lens: Vec<f32> = ids
            .iter()
            .map(|&id| {
                let r = scene.node_rect(id);
                if axis == SplitOrientation::Horizontal {
                    r.width()
                } else {
                    r.height()
                }
            })
            .collect();
        assert_eq!(lens, vec![292.0, 8.0, 200.0], "axis={axis:?}");

        // Shrinking container below previous first_size re-clamps immediately.
        scene.set_viewport(Size::new(380.0, 380.0), 1.0);
        scene.layout(&mut engine);
        assert!(
            first.get() <= 172.5,
            "must clamp on shrink: {}",
            first.get()
        );
    }

    // 2. DataTable preserves selected raw entity across sort AND scrolls End row into view.
    let cols =
        vec![TableColumn::new("id", "ID", 120.0, |v: &usize| v.to_string()).sort_by(usize::cmp)];
    let state = DataTableState::new((0_usize..1000).rev().collect(), &cols);
    state.selected_visual_row.set(Some(0));
    let before_raw = state.raw_index_at(0);
    state.toggle_sort(0, &cols);
    let after_raw = state
        .selected_visual_row
        .get()
        .and_then(|i| state.raw_index_at(i));
    assert_eq!(before_raw, after_raw);

    let mut scene = Scene::new(Size::new(480.0, 300.0), 1.0);
    let root = data_table(theme, state.clone(), cols, 30.0, |_| {}).mount(&mut scene);
    scene.set_root(root);
    scene.layout(&mut engine);
    scene.set_focus(Some(root), true);
    scene.handle_key(Key::End, true, Modifiers::default(), None, None);
    scene.layout(&mut engine);
    let mounted_last = scene.iter_nodes().any(|(_, n)| match &n.content {
        NodeContent::VirtualList(v) => v.visible_slots.contains_key(&999),
        _ => false,
    });
    assert!(mounted_last, "pressing End must scroll row 999 into view");

    // 3. TreeView scrolls End item into view via keyboard navigation.
    let roots = create_signal(
        (0_usize..200)
            .map(|i| TreeNode::leaf(format!("n-{i}"), format!("Node {i}")))
            .collect(),
    );
    let tv_state = TreeViewState::new();
    let mut tscene = Scene::new(Size::new(360.0, 240.0), 1.0);
    let troot = tree_view(theme, roots, tv_state.clone(), |_| {}, None).mount(&mut tscene);
    tscene.set_root(troot);
    tscene.layout(&mut engine);
    tscene.set_focus(Some(troot), true);
    tscene.handle_key(Key::End, true, Modifiers::default(), None, None);
    tscene.layout(&mut engine);
    assert_eq!(tv_state.selected.get().as_deref(), Some("n-199"));
    let mounted_tree_last = tscene.iter_nodes().any(|(_, n)| match &n.content {
        NodeContent::VirtualList(v) => v.visible_slots.contains_key(&199),
        _ => false,
    });
    assert!(
        mounted_tree_last,
        "pressing End in tree_view must scroll node 199 into view"
    );
}

#[test]
fn phase2_ui_bound_forms_decimal_slider_table_tree_keyboard_and_async_sort() {
    use iney_core::scene::NodeContent;
    use iney_core::{HeadlessApp, Role, col};
    use iney_math::Color;
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use iney_runtime::reset_local_executor;
    use std::time::Duration;

    reset_runtime();
    reset_local_executor();
    let theme = Theme::new(ThemeTokens::dark(false));

    // 1. R2-1: field_input & text_area display initial signal values, reflect external updates,
    //    and preserve cursor + undo stack while typing.
    let name = create_signal(String::from("Alice"));
    let bio = create_signal(String::from("Hello\nWorld"));
    let frac = create_signal(0.25_f32);
    let pct = create_signal(0.5_f32);

    let mut app = HeadlessApp::new(720, 560, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(16.0)
            .gap(12.0)
            .child(field_input(theme, "Name", None, "name", name, |_| None))
            .child(text_area(theme, "Bio", None, "bio", bio))
            .child(slider(theme, "Gain", 0.0, 1.0, 0.01, frac))
            .child(slider_with_format(
                theme,
                "Percent",
                0.0,
                1.0,
                0.05,
                pct,
                |v| format!("{:.1}%", v * 100.0),
            ))
    });
    app.render_frame().expect("forms initial frame");

    let inputs: Vec<_> = app
        .scene()
        .iter_nodes()
        .filter_map(|(id, n)| match &n.content {
            NodeContent::TextInput(d) => Some((id, d.editor.text().to_owned())),
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].1, "Alice");
    assert_eq!(inputs[1].1, "Hello\nWorld");

    // External signal updates must push into the TextInput editors.
    name.set(String::from("Bob"));
    bio.set(String::from("Updated bio"));
    app.render_frame().expect("after external signal set");
    let name_id = inputs[0].0;
    let bio_id = inputs[1].0;
    let current_text = |app: &HeadlessApp, id| match &app.scene().node(id).expect("n").content {
        NodeContent::TextInput(d) => d.editor.text().to_owned(),
        _ => panic!("not TextInput"),
    };
    assert_eq!(current_text(&app, name_id), "Bob");
    assert_eq!(current_text(&app, bio_id), "Updated bio");

    // Typing into field_input preserves cursor (appends cleanly) and undo stack.
    let name_rect = app.scene().node_rect(name_id);
    app.click(name_rect.center());
    app.press_key(Key::End, Modifiers::default(), None);
    app.type_text("!");
    app.render_frame().expect("after typing");
    assert_eq!(name.get(), "Bob!");
    assert_eq!(current_text(&app, name_id), "Bob!");
    app.press_key(
        Key::Character('z'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        None,
    );
    app.render_frame().expect("after undo");
    assert_eq!(current_text(&app, name_id), "Bob");

    // 2. R2-12: fractional slider displays "0.25" (not "0") and custom formatter displays "50.0%".
    let texts: Vec<String> = app
        .scene()
        .iter_nodes()
        .filter_map(|(_, n)| match &n.content {
            NodeContent::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "0.25"),
        "decimal slider must display 0.25, texts={texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "50.0%"),
        "slider_with_format must display 50.0%, texts={texts:?}"
    );

    // 3. R2-8: clicking a row in data_table or tree_view allows immediate ArrowDown/End/ArrowUp!
    let rows: Vec<usize> = (0..5_000_usize).rev().collect();
    let cols =
        vec![TableColumn::new("id", "ID", 100.0, |v: &usize| v.to_string()).sort_by_key(|v| *v)];
    let table_state = DataTableState::new(rows, &cols);
    let table_state_check = table_state.clone();
    let cols_check = cols.clone();
    let selected_row = create_signal(usize::MAX);

    let tree_roots = create_signal(vec![TreeNode::branch(
        "root",
        "Root",
        vec![
            TreeNode::leaf("child-a", "Child A"),
            TreeNode::leaf("child-b", "Child B"),
        ],
    )]);
    let tree_state = TreeViewState::with_expanded(["root"]);
    let tree_state_check = tree_state.clone();
    let selected_tree = create_signal(String::new());

    let mut app2 = HeadlessApp::new(900, 520, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(12.0)
            .gap(12.0)
            .child(col().w_full().h(200.0).child(data_table_async(
                theme,
                table_state,
                cols,
                30.0,
                move |raw| selected_row.set(raw),
            )))
            .child(col().w_full().h(200.0).child(tree_view(
                theme,
                tree_roots,
                tree_state,
                move |id| selected_tree.set(id.to_owned()),
                None,
            )))
    });
    app2.render_frame().expect("table+tree frame");

    // Click the first visible data_table row (Role::ListItem) -> then press ArrowDown & End & ArrowUp!
    let first_row_id = app2
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.role == Role::ListItem)
        .map(|(id, _)| id)
        .expect("visible table row");
    let first_row_rect = app2.scene().node_rect(first_row_id);
    app2.click(first_row_rect.center());
    app2.render_frame().expect("after table row click");
    assert_eq!(table_state_check.selected_visual_row.get(), Some(0));

    app2.press_key(Key::ArrowDown, Modifiers::default(), None);
    app2.render_frame().expect("after ArrowDown");
    assert_eq!(
        table_state_check.selected_visual_row.get(),
        Some(1),
        "ArrowDown immediately after clicking a table row must advance selection"
    );
    app2.press_key(Key::End, Modifiers::default(), None);
    app2.render_frame().expect("after End");
    assert_eq!(table_state_check.selected_visual_row.get(), Some(4_999));
    app2.press_key(Key::ArrowUp, Modifiers::default(), None);
    app2.render_frame().expect("after ArrowUp from End");
    assert_eq!(table_state_check.selected_visual_row.get(), Some(4_998));

    // Click the first visible tree_view folder row ("root") anywhere on its label:
    // clicking an expanded folder toggles it collapsed, clicking again expands it,
    // and ArrowDown immediately advances selection to "child-a"!
    let find_first_tree_row = |app: &HeadlessApp| {
        app.scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.role == Role::TreeItem)
            .map(|(id, _)| app.scene().node_rect(id))
            .expect("visible tree row")
    };
    let tree_row_rect = find_first_tree_row(&app2);
    assert!(
        tree_row_rect.height() >= 31.5,
        "tree_view rows should be comfortably sized (>= 32px), got {}px",
        tree_row_rect.height()
    );
    // Click near the right half (far away from chevron) -> collapses expanded "root".
    let right_half_pt = iney_math::Point::new(
        tree_row_rect.left() + tree_row_rect.width() * 0.65,
        tree_row_rect.center().y,
    );
    app2.click(right_half_pt);
    app2.render_frame().expect("after tree row collapse click");
    assert_eq!(selected_tree.get(), "root");
    assert!(
        !app2.scene().iter_nodes().any(|(_, n)| {
            n.is_visible()
                && matches!(&n.content, iney_core::scene::NodeContent::Text(t) if t.text == "child-a")
        }),
        "clicking anywhere on an expanded folder row must collapse it"
    );

    // Click again -> expands "root", then ArrowDown moves tree highlight to "child-a" WITHOUT
    // firing on_select until Enter is pressed!
    let tree_row_rect2 = find_first_tree_row(&app2);
    app2.click(tree_row_rect2.center());
    app2.render_frame().expect("after tree row expand click");
    app2.press_key(Key::ArrowDown, Modifiers::default(), None);
    app2.render_frame().expect("after tree ArrowDown");
    assert_eq!(
        tree_state_check.selected.get().as_deref(),
        Some("child-a"),
        "ArrowDown immediately after clicking a tree row must advance highlighted selection"
    );
    assert_eq!(
        selected_tree.get(),
        "root",
        "ArrowDown must NOT auto-open/activate a file before Enter is pressed"
    );
    app2.press_key(Key::Enter, Modifiers::default(), None);
    app2.render_frame().expect("after tree Enter");
    assert_eq!(
        selected_tree.get(),
        "child-a",
        "Enter on highlighted tree file must activate/open it"
    );

    // 4. R1-Perf-2: async sort on 5,000 rows offloads to worker thread and rejects stale sorts.
    table_state_check.toggle_sort_async(0, &cols_check); // Asc (superseded immediately)
    table_state_check.toggle_sort_async(0, &cols_check); // Desc (final expected!)
    assert!(
        table_state_check.is_sorting.get(),
        "async sort of >= 4,096 rows must enter is_sorting state"
    );
    assert!(
        app2.wait_until(Duration::from_secs(2), || !table_state_check
            .is_sorting
            .get()),
        "async sort must complete cleanly"
    );
    assert_eq!(table_state_check.sort.get(), Some((0, ColumnSort::Desc)));
    // Largest value (4999, which sits at raw index 0 in the reversed input) must be first in Desc.
    assert_eq!(table_state_check.raw_index_at(0), Some(0));
    assert_eq!(table_state_check.raw_index_at(4_999), Some(4_999));

    // Now sort Asc and confirm raw index 4999 (value 0) becomes visual row 0.
    table_state_check.toggle_sort_async(0, &cols_check); // None
    assert!(!table_state_check.is_sorting.get());
    table_state_check.toggle_sort_async(0, &cols_check); // Asc
    assert!(app2.wait_until(Duration::from_secs(2), || {
        !table_state_check.is_sorting.get()
    }));
    assert_eq!(table_state_check.raw_index_at(0), Some(4_999));
}
