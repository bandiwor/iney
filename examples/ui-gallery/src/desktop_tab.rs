//! Tab 4 ("Desktop & Rich"): Rich Text / Markdown viewer with selection & spoilers,
//! `resizable_split` IDE/Telegram pane with `tree_view` + 10,000-row virtualized `data_table`,
//! internal Kanban UI Drag & Drop, and Wayland `wl_data_device` OS File Drop Zone.

use std::rc::Rc;

use iney::core::{View, col, grid, row, text, text_reactive};
use iney::platform::CursorShape;
use iney::reactive::create_signal;
use iney::text::TextAlign;
use iney::ui::{
    DataTableState, SplitConfig, SplitOrientation, TableColumn, Theme, ToastTone, TreeNode,
    TreeViewState, badge, card, data_table, file_drop_zone, markdown_view, resizable_split,
    tree_view,
};

use crate::motion_tab::ToastFn;

#[derive(Clone)]
struct BenchRow {
    id: usize,
    module: &'static str,
    event: String,
    latency_us: u32,
    mem_kb: u32,
}

#[derive(Clone)]
struct KanbanTask {
    id: &'static str,
    title: &'static str,
    tag: &'static str,
    in_progress: bool,
}

const SAMPLE_MARKDOWN: &str = "\
# iney Desktop Engine v0.1

Select any text here with your **mouse** (or *double-click* a word) and press `Ctrl+C` to copy directly to Wayland clipboard! Check ~~legacy wrappers~~ pure Rust primitives at [iney.dev](https://iney.dev) or [Wayland spec](https://wayland.freedesktop.org).

Hidden token test: click this spoiler -> ||iney-zero-legacy-2026|| (unrevealed spoilers copy safely as `•••`).

> **Tip:** Drag the split handle below to resize the sidebar, click table headers to sort **10,000** virtual rows, or drag files straight from your file manager into the drop zone!

```rust
let ui = resizable_split(theme, SplitOrientation::Horizontal, split_w, cfg, tree, table);
```

- Clickable links with pointer hover & underline
- Interactive Telegram-style `||spoilers||`
- Zero-dep Markdown parser + `parley` BiDi shaping";

pub fn build_desktop_and_rich_tab(theme: Theme, push_toast: &ToastFn) -> View {
    let last_link = create_signal(String::from("Click any link above to test callback"));
    let toast_link = Rc::clone(push_toast);

    // ---- 1. Rich Text & Markdown Viewer Card ----
    let markdown_card = card(
        theme,
        Some("Rich Text / Markdown Viewer (Selectable + Links + Spoilers)"),
        col()
            .w_full()
            .gap(10.0)
            .child(markdown_view(theme, SAMPLE_MARKDOWN, move |url| {
                last_link.set(format!("Opened link: {url}"));
                toast_link(&format!("Link clicked: {url}"), ToastTone::Info);
            }))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .align_center()
                    .flex_wrap()
                    .child(badge(theme, "Ctrl+C / Ctrl+A", true))
                    .child(
                        text_reactive(move || last_link.get())
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted),
                    ),
            ),
    );

    // ---- 2. Resizable Split Workspace: Tree View + Virtualized 10,000-Row Data Table ----
    let split_width = create_signal(240.0_f32);
    let selected_tree_label = create_signal(String::from("Selected: crates/iney-ui"));
    let toast_tree = Rc::clone(push_toast);

    let initial_tree = vec![
        TreeNode::branch(
            "crates",
            "crates",
            vec![
                TreeNode::branch(
                    "iney-core",
                    "iney-core",
                    vec![
                        TreeNode::leaf("scene", "scene/input.rs").icon("📄"),
                        TreeNode::leaf("layout", "scene/layout.rs").icon("📄"),
                        TreeNode::leaf("paint", "scene/paint.rs").icon("📄"),
                    ],
                )
                .icon("📁")
                .badge("3"),
                TreeNode::branch(
                    "iney-ui",
                    "iney-ui",
                    vec![
                        TreeNode::leaf("markdown", "markdown.rs").icon("📄"),
                        TreeNode::leaf("split", "split.rs").icon("📄"),
                        TreeNode::leaf("table", "data_table.rs").icon("📄"),
                        TreeNode::leaf("tree", "tree_view.rs").icon("📄"),
                    ],
                )
                .icon("📁")
                .badge("4"),
                TreeNode::branch(
                    "iney-platform",
                    "iney-platform",
                    vec![
                        TreeNode::leaf("wl-dnd", "wayland/clipboard.rs").icon("📄"),
                        TreeNode::leaf("wl-ev", "wayland/events.rs").icon("📄"),
                    ],
                )
                .icon("📁")
                .badge("2"),
            ],
        )
        .icon("📦")
        .badge("workspace"),
        TreeNode::branch(
            "examples",
            "examples",
            vec![
                TreeNode::leaf("gallery", "ui-gallery").icon("⚡"),
                TreeNode::leaf("dsl", "dsl-demo").icon("⚡"),
                TreeNode::leaf("media", "media-demo").icon("⚡"),
            ],
        )
        .icon("📁")
        .badge("3"),
    ];
    let tree_roots = create_signal(initial_tree);
    let tree_state = TreeViewState::with_expanded(["crates", "iney-ui", "examples"]);
    tree_state.selected.set(Some(String::from("iney-ui")));

    let left_tree = tree_view(
        theme,
        tree_roots,
        tree_state,
        move |id| {
            selected_tree_label.set(format!("Selected: {id}"));
        },
        Some(Rc::new(move |src, dst| {
            selected_tree_label.set(format!("Moved `{src}` -> `{dst}`"));
            toast_tree(&format!("Dropped `{src}` onto `{dst}`"), ToastTone::Success);
        })),
    );

    // 10,000 virtualized telemetry rows
    let modules = [
        "iney-core",
        "iney-render",
        "iney-text",
        "iney-platform",
        "iney-ui",
        "iney-router",
    ];
    let bench_rows: Vec<BenchRow> = (0..10_000_usize)
        .map(|i| BenchRow {
            id: i + 1,
            module: modules[i % modules.len()],
            event: format!("frame_pass_{:05}", (i * 19 + 7) % 10_000),
            latency_us: ((i * 73 + 120) % 1850) as u32 + 45,
            mem_kb: ((i * 29 + 64) % 512) as u32 + 16,
        })
        .collect();
    let table_cols = vec![
        TableColumn::new("id", "#", 62.0, |r: &BenchRow| r.id.to_string())
            .min_max(48.0, 120.0)
            .align(TextAlign::End)
            .sort_by(|a, b| a.id.cmp(&b.id)),
        TableColumn::new("mod", "Crate", 124.0, |r: &BenchRow| r.module.to_owned())
            .min_max(84.0, 240.0)
            .sort_by(|a, b| a.module.cmp(b.module)),
        TableColumn::new("ev", "Span Event", 164.0, |r: &BenchRow| r.event.clone())
            .min_max(100.0, 320.0)
            .sort_by(|a, b| a.event.cmp(&b.event)),
        TableColumn::new("lat", "Latency", 96.0, |r: &BenchRow| {
            format!("{} µs", r.latency_us)
        })
        .min_max(72.0, 180.0)
        .align(TextAlign::End)
        .sort_by(|a, b| a.latency_us.cmp(&b.latency_us)),
        TableColumn::new("mem", "Alloc", 84.0, |r: &BenchRow| {
            format!("{} KB", r.mem_kb)
        })
        .min_max(68.0, 160.0)
        .align(TextAlign::End)
        .sort_by(|a, b| a.mem_kb.cmp(&b.mem_kb)),
    ];
    let table_state = DataTableState::new(bench_rows, &table_cols);
    let selected_row_summary = create_signal(String::from("10,000 virtual rows (click to select)"));

    let right_table = data_table(theme, table_state, table_cols, 30.0, move |raw_idx| {
        selected_row_summary.set(format!("Active row #{}", raw_idx + 1));
    });

    let workspace_card = card(
        theme,
        Some("Resizable Split Pane • Collapsible Tree View • 10,000-Row Virtual Data Table"),
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .align_center()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        text_reactive(move || selected_tree_label.get())
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted),
                    )
                    .child(
                        text_reactive(move || {
                            format!(
                                "Split: {:.0}px (dbl-click handle to reset) | {}",
                                split_width.get(),
                                selected_row_summary.get()
                            )
                        })
                        .font_size(12.0)
                        .font_family("monospace")
                        .bind_text_color(move || theme.get().text_muted),
                    ),
            )
            .child(col().w_full().h(320.0).child(resizable_split(
                theme,
                SplitOrientation::Horizontal,
                split_width,
                SplitConfig {
                    min_first: 150.0,
                    max_first: 420.0,
                    min_second: 260.0,
                    default_first: 240.0,
                    handle_size: 8.0,
                    ..SplitConfig::default()
                },
                left_tree,
                right_table,
            ))),
    );

    // ---- 3. Drag & Drop Studio (Internal UI Cards + Wayland OS File Drop) ----
    let tasks = create_signal(vec![
        KanbanTask {
            id: "k1",
            title: "Markdown spoiler shimmer",
            tag: "iney-text",
            in_progress: false,
        },
        KanbanTask {
            id: "k2",
            title: "Wayland wl_data_device drop",
            tag: "iney-platform",
            in_progress: false,
        },
        KanbanTask {
            id: "k3",
            title: "10k virtual data_table",
            tag: "iney-ui",
            in_progress: true,
        },
        KanbanTask {
            id: "k4",
            title: "Resizable IDE split pane",
            tag: "iney-ui",
            in_progress: true,
        },
    ]);

    let make_kanban_column = |col_title: &'static str, target_in_progress: bool| {
        let toast_drop = Rc::clone(push_toast);
        let mut column_view = col()
            .w_full()
            .min_h(168.0)
            .p(10.0)
            .gap(8.0)
            .rounded(theme.get_untracked().radius_md)
            .bind_bg(move || theme.get().bg)
            .bind_drop_bg(move || theme.get().accent.with_alpha(0.16))
            .bind_border(1.0, move || theme.get().border_subtle)
            .drop_target("kanban/task", move |payload, _, _| {
                let id = payload.data.clone();
                let label = payload.label.clone();
                tasks.update(|list| {
                    if let Some(item) = list.iter_mut().find(|t| t.id == id) {
                        item.in_progress = target_in_progress;
                    }
                });
                toast_drop(
                    &format!("Moved \"{label}\" to {col_title}"),
                    ToastTone::Success,
                );
            })
            .child(
                text(col_title)
                    .font_size(12.5)
                    .font_weight(700)
                    .bind_text_color(move || theme.get().text_muted),
            );

        for t_item in tasks.get_untracked() {
            let tid = t_item.id;
            let title = t_item.title;
            let tag = t_item.tag;
            column_view = column_view.child(
                col()
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(6.0)
                    .rounded(8.0)
                    .cursor(CursorShape::Grab)
                    .bind_bg(move || theme.get().surface_elevated)
                    .bind_hover_bg(move || theme.get().surface_hover)
                    .bind_border(1.0, move || theme.get().border_subtle)
                    .visible_when(move || {
                        tasks
                            .get()
                            .iter()
                            .any(|x| x.id == tid && x.in_progress == target_in_progress)
                    })
                    .draggable("kanban/task", tid, title)
                    .child(
                        text(title)
                            .w_full()
                            .font_size(13.0)
                            .font_weight(550)
                            .bind_text_color(move || theme.get().text),
                    )
                    .child(row().child(badge(theme, tag, target_in_progress))),
            );
        }
        column_view
    };

    let internal_dnd_card = card(
        theme,
        Some("Internal UI Drag & Drop (Drag Cards Between Columns)"),
        grid()
            .w_full()
            .grid_auto_fit(240.0)
            .gap(12.0)
            .child(make_kanban_column("Backlog", false))
            .child(make_kanban_column("In Progress", true)),
    );

    let dropped_summary = create_signal(String::from(
        "No OS files dropped yet — drag files from Dolphin/Nautilus here.",
    ));
    let toast_os_drop = Rc::clone(push_toast);
    let os_drop_card = card(
        theme,
        Some("OS File Drag & Drop (Wayland wl_data_device text/uri-list)"),
        col()
            .w_full()
            .gap(10.0)
            .child(file_drop_zone(
                theme,
                "Drag & Drop Files From OS Here",
                "Handles RFC 2483 file:// URIs with spaces & Unicode over native Wayland wire protocol",
                move |paths| {
                    let names: Vec<String> = paths
                        .iter()
                        .map(|p| {
                            p.file_name().map_or_else(
                                || p.display().to_string(),
                                |n| n.to_string_lossy().into_owned(),
                            )
                        })
                        .collect();
                    let msg = format!("Dropped {} file(s): {}", names.len(), names.join(", "));
                    dropped_summary.set(msg.clone());
                    toast_os_drop(&msg, ToastTone::Success);
                },
            ))
            .child(
                text_reactive(move || dropped_summary.get())
                    .font_size(12.0)
                    .font_family("monospace")
                    .selectable()
                    .bind_text_color(move || theme.get().text_muted),
            ),
    );

    col()
        .w_full()
        .gap(14.0)
        .child(markdown_card)
        .child(workspace_card)
        .child(
            grid()
                .w_full()
                .grid_auto_fit(340.0)
                .gap(14.0)
                .child(internal_dnd_card)
                .child(os_drop_card),
        )
}
