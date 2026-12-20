//! Interactive showcase card for the flexible `iney-ui` File & Folder Picker.

use iney::core::{View, col, row, text, text_reactive};
use iney::reactive::Signal;
use iney::ui::{
    ButtonSize, ButtonVariant, FileDialogConfig, FileFilter, FileSelectionMode, Theme, button, card,
};

/// Shared set of rich filters demonstrating extensions, exact filenames, globs, and custom predicates.
pub fn rich_file_filters() -> Vec<FileFilter> {
    vec![
        FileFilter::extensions("Rust & TOML", ["rs", "toml"]),
        FileFilter::exact_names(
            "Project Manifests",
            ["Cargo.toml", "Cargo.lock", "README.md"],
        ),
        FileFilter::globs("DSL & Test Globs", ["*.dsl", "test*", "*_demo*"]),
        FileFilter::custom("Small Files (< 10 KB)", |entry| {
            !entry.is_dir && entry.size_bytes < 10_240
        }),
        FileFilter::all(),
    ]
}

/// Builds the default configuration used when launching the picker from the Command Palette.
pub fn default_picker_config() -> FileDialogConfig {
    FileDialogConfig::new(FileSelectionMode::MultipleFiles)
        .title("Select Project Files")
        .filters(rich_file_filters())
        .confirm_label("Open Selected")
}

/// Builds the interactive File & Folder Picker demo card for Tab 1 (`Overlays & Menus`).
pub fn build_file_picker_card(
    theme: Theme,
    dialog_cfg: Signal<FileDialogConfig>,
    dialog_open: Signal<bool>,
    last_result: Signal<String>,
) -> View {
    let open_with = move |cfg: FileDialogConfig| {
        dialog_cfg.set(cfg);
        dialog_open.set(true);
    };

    card(
        theme,
        Some("Flexible File & Folder Picker (Virtualized • Composable Filters)"),
        col()
            .w_full()
            .gap(12.0)
            .child(
                text("Supports single/multi files, single/multi folders, mixed selection, and save-as — with extension, exact filename, glob wildcard, and custom predicate filters.")
                    .font_size(13.0)
                    .bind_text_color(move || theme.get().text_muted),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .flex_wrap()
                    .align_center()
                    .child(button(
                        theme,
                        "Open 1 File",
                        ButtonVariant::Primary,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::SingleFile)
                                    .title("Open Single File")
                                    .filters(rich_file_filters()),
                            );
                        },
                    ))
                    .child(button(
                        theme,
                        "Open Multi Files",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::MultipleFiles)
                                    .title("Open Multiple Files")
                                    .filters(rich_file_filters()),
                            );
                        },
                    ))
                    .child(button(
                        theme,
                        "Select 1 Folder",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::SingleFolder)
                                    .title("Choose Target Folder")
                                    .confirm_label("Use Folder"),
                            );
                        },
                    ))
                    .child(button(
                        theme,
                        "Select Multi Folders",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::MultipleFolders)
                                    .title("Choose Multiple Workspace Folders")
                                    .confirm_label("Add Folders"),
                            );
                        },
                    ))
                    .child(button(
                        theme,
                        "Files + Folders",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::FilesAndFolders)
                                    .title("Attach Files & Folders")
                                    .filters(vec![
                                        FileFilter::all(),
                                        FileFilter::extensions("Source Code", ["rs", "toml", "md"]),
                                    ])
                                    .confirm_label("Attach"),
                            );
                        },
                    ))
                    .child(button(
                        theme,
                        "Save File As",
                        ButtonVariant::Ghost,
                        ButtonSize::Md,
                        move || {
                            open_with(
                                FileDialogConfig::new(FileSelectionMode::SaveFile)
                                    .title("Export Snapshot As")
                                    .default_file_name("snapshot.png")
                                    .filters(vec![
                                        FileFilter::extensions("PNG Image", ["png"]),
                                        FileFilter::extensions("JSON Document", ["json"]),
                                        FileFilter::all(),
                                    ])
                                    .confirm_label("Save File"),
                            );
                        },
                    )),
            )
            .child(
                col()
                    .w_full()
                    .p(10.0)
                    .gap(4.0)
                    .rounded(9.0)
                    .bind_bg(move || theme.get().surface)
                    .bind_border(1.0, move || theme.get().border_subtle)
                    .child(
                        text("Last Picker Result")
                            .font_size(11.0)
                            .font_weight(700)
                            .bind_text_color(move || theme.get().text_muted),
                    )
                    .child(
                        text_reactive(move || last_result.get())
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text),
                    ),
            ),
    )
}
