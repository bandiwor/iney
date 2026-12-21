//! Tab 1 of `iney-ui-gallery`: Overlays, Anchor Popovers, Nested Menus, File Picker,
//! and the shared top-layer overlay stack attached to the gallery root.

use std::rc::Rc;

use iney::core::{AnchorPlacement, Justify, NodeId, View, col, row, text};
use iney::reactive::Signal;
use iney::ui::{
    ButtonSize, ButtonVariant, CommandItem, FileDialogConfig, FileDialogResult, MenuEntry, Theme,
    ToastTone, accordion_item, anchored_popover, button, card, command_palette, dialog,
    file_dialog, menu, navigation_drawer, with_hover_card,
};

use crate::file_picker_demo;
use crate::motion_tab::ToastFn;

#[derive(Clone, Copy)]
pub struct OverlaySignals {
    pub active_tab: Signal<usize>,
    pub hue: Signal<f32>,
    pub drawer_open: Signal<bool>,
    pub dialog_open: Signal<bool>,
    pub file_dialog_open: Signal<bool>,
    pub file_dialog_cfg: Signal<FileDialogConfig>,
    pub last_file_result: Signal<String>,
    pub palette_open: Signal<bool>,
    pub popover_open: Signal<bool>,
    pub popover_anchor: Signal<Option<NodeId>>,
    pub menu_open: Signal<bool>,
    pub menu_anchor: Signal<Option<NodeId>>,
}

pub fn cycle_hue(theme: Theme, hue: Signal<f32>) {
    let next = match hue.get_untracked() as u32 {
        255 => 165.0,
        165 => 350.0,
        350 => 45.0,
        _ => 255.0,
    };
    hue.set(next);
    theme.set_accent_hue(next);
}

pub fn build_overlays_tab(theme: Theme, s: OverlaySignals) -> View {
    let file_picker_card = file_picker_demo::build_file_picker_card(
        theme,
        s.file_dialog_cfg,
        s.file_dialog_open,
        s.last_file_result,
    );

    col()
        .w_full()
        .gap(14.0)
        .child(file_picker_card)
        .child(card(
            theme,
            Some("Top-Layer Dialogs, Anchor Popovers, HoverCard & Nested Menus"),
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .flex_wrap()
                        .align_center()
                        .child(button(
                            theme,
                            "Open Modal Dialog (inert)",
                            ButtonVariant::Primary,
                            ButtonSize::Md,
                            move || s.dialog_open.set(true),
                        ))
                        .child(
                            button(
                                theme,
                                "Anchored Popover ▾",
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                move || s.popover_open.update(|v| *v = !*v),
                            )
                            .capture_id(move |id| s.popover_anchor.set(Some(id))),
                        )
                        .child(
                            button(
                                theme,
                                "Nested Menu ▾",
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                move || s.menu_open.update(|v| *v = !*v),
                            )
                            .capture_id(move |id| s.menu_anchor.set(Some(id))),
                        )
                        .child(with_hover_card(
                            theme,
                            button(
                                theme,
                                "Hover Card Preview",
                                ButtonVariant::Ghost,
                                ButtonSize::Md,
                                || {},
                            ),
                            col()
                                .gap(6.0)
                                .child(
                                    text("iney-render • Vulkan 1.3+")
                                        .font_size(14.0)
                                        .font_weight(650)
                                        .bind_text_color(move || theme.get().text),
                                )
                                .child(
                                    text("Instanced SDF uber-shader, OKLab gradients, Dual-Kawase blur, and zero-copy DMA-BUF.")
                                        .font_size(12.0)
                                        .bind_text_color(move || theme.get().text_muted),
                                ),
                        )),
                )
                .child(accordion_item(
                    theme,
                    "How does Top-Layer Modal `inert` work?",
                    true,
                    text("Opening a Dialog places it in the viewport top layer, blocks pointer/Tab input on the underlying scene tree, and restores focus to the trigger upon Escape or outside click.")
                        .font_size(13.0)
                        .bind_text_color(move || theme.get().text_muted),
                ))
                .child(accordion_item(
                    theme,
                    "How does Anchor Positioning avoid clipping?",
                    false,
                    text("Popovers and nested submenus inspect their anchor rect and flip vertically or horizontally automatically whenever they approach any window boundary.")
                        .font_size(13.0)
                        .bind_text_color(move || theme.get().text_muted),
                )),
        ))
}

pub fn attach_overlays(root: View, theme: Theme, s: OverlaySignals, push_toast: &ToastFn) -> View {
    let toast_confirm = Rc::clone(push_toast);
    let toast_menu_copy = Rc::clone(push_toast);
    let toast_menu_export = Rc::clone(push_toast);
    let toast_palette_theme = Rc::clone(push_toast);
    let toast_palette_hue = Rc::clone(push_toast);
    let toast_palette_rm = Rc::clone(push_toast);
    let toast_file_picker = Rc::clone(push_toast);

    root.child(dialog(
        theme,
        s.dialog_open,
        "Top-Layer Modal Dialog",
        text("Underlying controls are marked `inert` automatically. Press Escape or click outside to light-dismiss and restore keyboard focus.")
            .font_size(14.0)
            .bind_text_color(move || theme.get().text_muted),
        row()
            .w_full()
            .gap(8.0)
            .justify(Justify::End)
            .child(button(
                theme,
                "Cancel",
                ButtonVariant::Secondary,
                ButtonSize::Md,
                move || s.dialog_open.set(false),
            ))
            .child(button(
                theme,
                "Confirm",
                ButtonVariant::Primary,
                ButtonSize::Md,
                move || {
                    s.dialog_open.set(false);
                    toast_confirm("Modal confirmed!", ToastTone::Success);
                },
            )),
    ))
    .child(anchored_popover(
        theme,
        s.popover_anchor,
        s.popover_open,
        AnchorPlacement::BottomStart,
        col()
            .w(240.0)
            .gap(8.0)
            .child(
                text("Anchor-Positioned Popover")
                    .font_size(14.0)
                    .font_weight(650)
                    .bind_text_color(move || theme.get().text),
            )
            .child(
                text("Flips automatically at viewport boundaries and supports light-dismiss.")
                    .font_size(12.0)
                    .bind_text_color(move || theme.get().text_muted),
            ),
    ))
    .child(menu(
        theme,
        s.menu_anchor,
        s.menu_open,
        vec![
            MenuEntry::Action {
                label: String::from("Copy Theme Tokens"),
                shortcut: Some(String::from("Ctrl+C")),
                on_select: Rc::new(move || {
                    toast_menu_copy("Copied OKLCH tokens", ToastTone::Info);
                }),
            },
            MenuEntry::Submenu {
                label: String::from("Export Snapshot"),
                items: vec![
                    MenuEntry::Action {
                        label: String::from("PNG (Lossless)"),
                        shortcut: None,
                        on_select: Rc::new(move || {
                            toast_menu_export("Exported PNG snapshot", ToastTone::Success);
                        }),
                    },
                    MenuEntry::Action {
                        label: String::from("Toggle Reduced Motion"),
                        shortcut: None,
                        on_select: Rc::new(move || {
                            theme.update(|t| t.reduced_motion = !t.reduced_motion);
                        }),
                    },
                ],
            },
            MenuEntry::Separator,
            MenuEntry::Action {
                label: String::from("Switch Light / Dark"),
                shortcut: Some(String::from("Alt+T")),
                on_select: Rc::new(move || {
                    theme.toggle_scheme(s.hue.get_untracked());
                }),
            },
        ],
    ))
    .child(navigation_drawer(
        theme,
        s.drawer_open,
        "Navigation",
        vec![
            (
                String::from("Controls & Forms"),
                Rc::new(move || s.active_tab.set(0)),
            ),
            (
                String::from("Overlays & Menus"),
                Rc::new(move || s.active_tab.set(1)),
            ),
            (
                String::from("Adaptive & Status"),
                Rc::new(move || s.active_tab.set(2)),
            ),
            (
                String::from("Motion & Extras"),
                Rc::new(move || s.active_tab.set(3)),
            ),
            (
                String::from("Desktop & Rich"),
                Rc::new(move || s.active_tab.set(4)),
            ),
        ],
    ))
    .child(command_palette(
        theme,
        s.palette_open,
        vec![
            CommandItem {
                title: String::from("Switch Light / Dark Theme"),
                category: String::from("Appearance"),
                shortcut: Some(String::from("Alt+T")),
                on_run: Rc::new(move || {
                    theme.toggle_scheme(s.hue.get_untracked());
                    toast_palette_theme("Switched color scheme", ToastTone::Info);
                }),
            },
            CommandItem {
                title: String::from("Cycle OKLCH Accent Hue"),
                category: String::from("Appearance"),
                shortcut: Some(String::from("Alt+H")),
                on_run: Rc::new(move || {
                    cycle_hue(theme, s.hue);
                    toast_palette_hue("Updated OKLCH accent hue", ToastTone::Success);
                }),
            },
            CommandItem {
                title: String::from("Toggle Reduced Motion"),
                category: String::from("Accessibility"),
                shortcut: None,
                on_run: Rc::new(move || {
                    theme.update(|t| t.reduced_motion = !t.reduced_motion);
                    toast_palette_rm("Toggled reduced motion preference", ToastTone::Info);
                }),
            },
            CommandItem {
                title: String::from("Jump to Motion & Extras"),
                category: String::from("Navigation"),
                shortcut: Some(String::from("4")),
                on_run: Rc::new(move || s.active_tab.set(3)),
            },
            CommandItem {
                title: String::from("Jump to Desktop & Rich"),
                category: String::from("Navigation"),
                shortcut: Some(String::from("5")),
                on_run: Rc::new(move || s.active_tab.set(4)),
            },
            CommandItem {
                title: String::from("Open Modal Dialog"),
                category: String::from("Overlays"),
                shortcut: None,
                on_run: Rc::new(move || s.dialog_open.set(true)),
            },
            CommandItem {
                title: String::from("Open File & Folder Picker"),
                category: String::from("Files"),
                shortcut: Some(String::from("Ctrl+O")),
                on_run: Rc::new(move || {
                    s.file_dialog_cfg.set(file_picker_demo::default_picker_config());
                    s.file_dialog_open.set(true);
                }),
            },
        ],
    ))
    .child(file_dialog(
        theme,
        s.file_dialog_cfg,
        s.file_dialog_open,
        move |result| match result {
            FileDialogResult::Selected(paths) => {
                let formatted = paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                let count = paths.len();
                s.last_file_result
                    .set(format!("Selected ({count}):\n{formatted}"));
                toast_file_picker(
                    &format!(
                        "Selected {count} {}",
                        if count == 1 { "item" } else { "items" }
                    ),
                    ToastTone::Success,
                );
            }
            FileDialogResult::Cancelled => {
                s.last_file_result.set(String::from("Cancelled"));
                toast_file_picker("File selection cancelled", ToastTone::Info);
            }
        },
    ))
}
