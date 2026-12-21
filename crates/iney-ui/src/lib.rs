//! Modern ready-to-use component library & OKLCH design system built atop `iney-core`.
//!
//! Translates Modern Web Guidance UX patterns (top-layer dialogs, light-dismiss popovers,
//! anchor positioning, container-query adaptive cards, WCAG AA contrast tokens, `:user-invalid`
//! form validation, focus-visible rings, and reduced-motion safety) into native Rust primitives.

pub mod chrome;
pub mod components;
pub mod icons;
pub mod theme;

pub use chrome::titlebar;
pub use components::{
    AvatarStatus, ButtonSize, ButtonVariant, CodeEditorConfig, CodeEditorState, ColumnSort,
    CommandItem, DataTableState, FileDialogConfig, FileDialogResult, FileDialogState, FileEntry,
    FileFilter, FilePredicate, FileSelectionMode, FileSortKey, FlatTreeRow, MenuEntry, QuickPlace,
    SortOrder, SplitConfig, SplitOrientation, TabDetachHandler, TabItem, TableColumn, ToastItem,
    ToastTone, TreeDropHandler, TreeNode, TreeViewState, accordion_item, action_button,
    adaptive_split, alert_banner, anchored_popover, async_button, avatar, badge, breadcrumb,
    button, card, checkbox, chip, code_editor, command_palette, command_palette_dynamic,
    confirm_dialog_async, data_table, data_table_async, dialog, divider, field_input, file_dialog,
    file_drop_zone, glob_matches, icon_button, kbd, markdown_view, markdown_view_with_limits, menu,
    navigation_drawer, number_stepper, pagination, progress, progress_ring, radio_group, rating,
    resizable_split, resizable_split_collapsible, rich_palette, rich_text_view, scroll_area,
    search_input, segmented_control, select, skeleton, skeleton_shimmer, slider,
    slider_with_format, spinner, spinner_animated, stat_card, switch, syntax_palette_for_theme,
    tab_bar, tabs, text_area, toast_banner, toast_layer, tool_button, tool_button_toggle,
    tree_view, tree_view_flat, with_hover_card, with_tooltip,
};
pub use icons::{Icon, icon, icon_colored, icon_muted, icon_reactive};
pub use theme::{Theme, ThemeMode, ThemeTokens};

#[cfg(test)]
mod tests {
    use super::*;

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
            .find(|(_, n)| {
                n.semantics.role == Role::Button && n.semantics.label() == Some("Secondary")
            })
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
    fn spring_animations_and_extended_widgets_work_and_settle_to_idle() {
        use iney_core::{HeadlessApp, Role, col, has_active_animations, reset_animations};
        use iney_reactive::{create_signal, reset_runtime};
        use std::rc::Rc;

        reset_runtime();
        reset_animations();
        let theme = Theme::new(ThemeTokens::dark(false));
        let sw = create_signal(false);
        let seg = create_signal(0_usize);
        let chip_sel = create_signal(false);
        let count = create_signal(5_i32);
        let page = create_signal(1_usize);
        let stars = create_signal(3_u8);
        let pal_open = create_signal(false);
        let cmd_ran = create_signal(false);

        let mut app = HeadlessApp::new(900, 720, 1.0, theme.get_untracked().bg, move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(10.0)
                .child(switch(theme, "Spring Switch", sw))
                .child(segmented_control(theme, &["One", "Two", "Three"], seg))
                .child(chip(theme, "Vulkan", chip_sel, None))
                .child(number_stepper(theme, "Workers", count, 1, 10, 1))
                .child(pagination(theme, page, 4))
                .child(rating(theme, "Score", stars, 5))
                .child(command_palette(
                    theme,
                    pal_open,
                    vec![CommandItem {
                        title: String::from("Run Quick Action"),
                        category: String::from("Actions"),
                        shortcut: Some(String::from("Ctrl+R")),
                        on_run: Rc::new(move || cmd_ran.set(true)),
                    }],
                ))
        });
        app.render_frame().expect("frame 0");
        assert!(
            !has_active_animations(),
            "settled UI must start with zero active animations (0.0% idle CPU)"
        );

        // Toggle switch -> activates spring -> steps to settlement -> returns to idle.
        sw.set(true);
        assert!(
            has_active_animations(),
            "toggling switch must trigger spring"
        );
        let mut steps = 0;
        while app.step_animations(1.0 / 60.0) && steps < 240 {
            steps += 1;
        }
        assert!(steps > 3, "spring should animate over multiple frames");
        assert!(
            !has_active_animations(),
            "spring must settle cleanly back to zero idle CPU"
        );

        // Click Increase value on number_stepper, Page 3 on pagination, and 5 stars on rating.
        for (label, check_fn) in [
            (
                "Increase value",
                Box::new(move || count.get() == 6) as Box<dyn Fn() -> bool>,
            ),
            ("Page 3", Box::new(move || page.get() == 3)),
            ("5 of 5 stars", Box::new(move || stars.get() == 5)),
            ("Vulkan", Box::new(move || chip_sel.get())),
        ] {
            let id = app
                .scene()
                .iter_nodes()
                .find(|(_, n)| n.is_visible() && n.semantics.label() == Some(label))
                .map_or_else(|| panic!("missing widget labeled {label}"), |(id, _)| id);
            let r = app.scene().node_rect(id);
            app.click(r.center());
            app.render_frame().expect("click frame");
            assert!(check_fn(), "widget {label} did not update state on click");
        }

        // Open command palette and execute command.
        pal_open.set(true);
        for _ in 0..45 {
            app.step_animations(1.0 / 60.0);
        }
        app.render_frame().expect("palette frame");
        let cmd_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::MenuItem
                    && n.semantics.label() == Some("Run Quick Action")
            })
            .map(|(id, _)| id)
            .expect("command palette item");
        let cmd_rect = app.scene().node_rect(cmd_id);
        app.click(cmd_rect.center());
        app.render_frame().expect("after palette click");
        assert!(cmd_ran.get(), "command item action must execute");
        assert!(
            !pal_open.get(),
            "command palette must auto-close on execute"
        );
    }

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

        // 5. Tree view keyboard navigation & collapse.
        let tree_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.semantics.role == Role::Tree)
            .map(|(id, _)| id)
            .expect("tree node");
        app.scene_mut().set_focus(Some(tree_id), true);
        app.press_key(Key::ArrowDown, Modifiers::default(), None);
        assert_eq!(selected_tree.get(), "core");
        app.press_key(Key::ArrowLeft, Modifiers::default(), None);
        assert_eq!(selected_tree.get(), "crates");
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
        let cols = vec![
            TableColumn::new("id", "ID", 120.0, |v: &usize| v.to_string()).sort_by(usize::cmp),
        ];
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
    fn async_button_action_button_and_confirm_dialog_async_loading_states() {
        use iney_core::{HeadlessApp, Role, col};
        use iney_math::Color;
        use iney_reactive::{ActionState, create_async_action, create_signal, reset_runtime};
        use iney_runtime::{reset_local_executor, sleep};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        struct DialogDropFlag(Arc<AtomicUsize>);
        impl Drop for DialogDropFlag {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        reset_runtime();
        reset_local_executor();

        let theme = Theme::new(ThemeTokens::dark(false));
        let btn_runs = create_signal(0_u32);
        let dialog_open = create_signal(true);
        let attempt = create_signal(0_u32);

        let save_action = create_async_action(move |()| async move {
            sleep(Duration::from_millis(15)).await;
            Ok::<_, String>(String::from("saved"))
        });
        let save_action_check = save_action.clone();

        let mut app = HeadlessApp::new(720, 480, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(12.0)
                .child(async_button(
                    theme,
                    "Load Data",
                    Some(String::from("Loading…")),
                    ButtonVariant::Primary,
                    ButtonSize::Md,
                    move || async move {
                        btn_runs.update(|n| *n += 1);
                        sleep(Duration::from_millis(20)).await;
                    },
                ))
                .child(action_button(
                    theme,
                    "Save Action",
                    Some(String::from("Saving…")),
                    ButtonVariant::Secondary,
                    ButtonSize::Md,
                    save_action,
                ))
                .child(confirm_dialog_async(
                    theme,
                    dialog_open,
                    "Delete Account",
                    "This action cannot be undone.",
                    "Delete",
                    "Cancel",
                    ButtonVariant::Danger,
                    move || async move {
                        let n = attempt.get_untracked() + 1;
                        attempt.set(n);
                        sleep(Duration::from_millis(12)).await;
                        if n == 1 {
                            Err(String::from("Network timeout, retry"))
                        } else {
                            Ok(())
                        }
                    },
                ))
        });

        app.render_frame().expect("frame 1");

        // 1. Confirm dialog first attempt fails -> stays open and renders error!
        let del_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Delete")
            })
            .map(|(id, _)| id)
            .expect("Delete confirm button");
        let del_rect = app.scene().node_rect(del_id);
        app.click(del_rect.center());
        app.render_frame().expect("pending frame");
        assert!(
            app.scene().node(del_id).expect("del").semantics.disabled(),
            "confirm button must be disabled while async handler runs"
        );
        // Second click during pending must be ignored.
        app.click(del_rect.center());
        app.wait_async(Duration::from_millis(200));
        app.render_frame().expect("after first attempt failed");
        assert!(
            !app.scene().node(del_id).expect("del").semantics.disabled(),
            "confirm button must re-enable after Err so user can retry"
        );
        assert!(dialog_open.get(), "dialog must stay open on Err");
        assert_eq!(
            attempt.get(),
            1,
            "double click during pending must be ignored"
        );

        // 2. Retry succeeds -> dialog closes automatically! (Re-fetch rect since error banner shifted footer down.)
        let del_rect_retry = app.scene().node_rect(del_id);
        app.click(del_rect_retry.center());
        assert!(app.wait_until(Duration::from_millis(200), || !dialog_open.get()));
        app.render_frame().expect("after dialog closed");

        // 3. Click async_button twice quickly -> disabled while loading, only 1 run executes!
        let load_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Load Data")
            })
            .map(|(id, _)| id)
            .expect("Load Data button");
        let load_rect = app.scene().node_rect(load_id);
        app.click(load_rect.center());
        app.render_frame().expect("async_button loading frame");
        assert!(
            app.scene()
                .node(load_id)
                .expect("load")
                .semantics
                .disabled()
        );
        app.click(load_rect.center());
        assert_eq!(
            btn_runs.get(),
            1,
            "double-click while loading must be ignored"
        );
        app.wait_async(Duration::from_millis(200));
        app.render_frame().expect("async_button settled");
        assert!(
            !app.scene()
                .node(load_id)
                .expect("load")
                .semantics
                .disabled()
        );

        // 4. action_button dispatches AsyncAction and settles to Success("saved").
        let save_id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Save Action")
            })
            .map(|(id, _)| id)
            .expect("Save Action button");
        let save_rect = app.scene().node_rect(save_id);
        app.click(save_rect.center());
        app.render_frame().expect("action_button pending");
        assert!(save_action_check.is_pending());
        assert!(app.wait_until(Duration::from_millis(200), || {
            matches!(save_action_check.get(), ActionState::Success(ref s) if s == "saved")
        }));

        // 5. Unmounting an in-flight `confirm_dialog_async` mid-load must cancel cleanly without RefCell panic!
        let dlg_dropped = Arc::new(AtomicUsize::new(0));
        let dlg_dropped_cap = Arc::clone(&dlg_dropped);
        let dlg_open2 = create_signal(true);
        let mut app2 = HeadlessApp::new(640, 360, 1.0, Color::BLACK, move |_, _| {
            col().w_full().h_full().child(confirm_dialog_async(
                theme,
                dlg_open2,
                "Long Op",
                "Working...",
                "Confirm",
                "Cancel",
                ButtonVariant::Danger,
                move || {
                    let guard = DialogDropFlag(Arc::clone(&dlg_dropped_cap));
                    async move {
                        let _guard = guard;
                        sleep(Duration::from_secs(60)).await;
                        Ok(())
                    }
                },
            ))
        });
        app2.render_frame().expect("dlg2 frame");
        let confirm_id = app2
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Confirm")
            })
            .map(|(id, _)| id)
            .expect("Confirm button");
        app2.click(app2.scene().node_rect(confirm_id).center());
        app2.render_frame().expect("dlg2 pending");
        assert!(
            app2.scene()
                .node(confirm_id)
                .expect("confirm")
                .semantics
                .disabled()
        );
        let root2 = app2.scene().root().expect("root2");
        let dlg_node = app2.scene().node(root2).expect("r2").children[0];
        app2.scene_mut().remove_subtree(dlg_node);
        app2.tick_async();
        assert_eq!(
            dlg_dropped.load(Ordering::SeqCst),
            1,
            "unmounting pending confirm_dialog_async must cancel task without RefCell panic"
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
        let cols = vec![
            TableColumn::new("id", "ID", 100.0, |v: &usize| v.to_string()).sort_by_key(|v| *v),
        ];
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

        // Click the first visible tree_view row (Role::TreeItem) -> then press ArrowDown!
        let first_tree_row = app2
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.role == Role::TreeItem)
            .map(|(id, _)| id)
            .expect("visible tree row");
        let tree_row_rect = app2.scene().node_rect(first_tree_row);
        app2.click(tree_row_rect.center());
        app2.render_frame().expect("after tree row click");
        assert_eq!(selected_tree.get(), "root");
        app2.press_key(Key::ArrowDown, Modifiers::default(), None);
        app2.render_frame().expect("after tree ArrowDown");
        assert_eq!(
            selected_tree.get(),
            "child-a",
            "ArrowDown immediately after clicking a tree row must advance selection"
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
}
