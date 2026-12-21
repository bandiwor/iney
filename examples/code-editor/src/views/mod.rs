//! Modular IDE screen views combining `.iney` templates with reactive `Workspace` controllers.

mod bottom_panel;
mod editor_pane;
mod sidebar;
mod status_bar;
mod titlebar;

use iney::prelude::*;

use crate::actions::{build_command_items, handle_global_shortcut};
use crate::components::ActivityBtn;
use crate::workspace::{SidebarMode, Workspace};

pub use status_bar::build_status_bar;
pub use titlebar::{build_titlebar_center, build_titlebar_right};

pub fn build_ide_workspace(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();

    let activity_bar = include_ui!("../../ui/activity_bar.iney");
    let sidebar = sidebar::build_sidebar(theme, &ws, ctx);
    let editor_and_bottom = editor_pane::build_center_stack(theme, &ws, ctx);

    let always_open = create_signal(true);
    let split = resizable_split_collapsible(
        theme,
        SplitOrientation::Horizontal,
        ws.sidebar_width,
        ws.sidebar_open,
        always_open,
        SplitConfig {
            min_first: 185.0,
            max_first: 440.0,
            min_second: 380.0,
            default_first: 248.0,
            handle_size: 1.0,
            size_second: false,
        },
        sidebar,
        editor_and_bottom,
    );

    let commands_sig = create_signal(Vec::<CommandItem>::new());
    let palette_labels = create_signal(CommandPaletteLabels::default());
    let ws_cmds = ws.clone();
    let ctx_cmds = ctx.clone();
    let i18n_watch = ctx.i18n().cloned();
    create_effect(move || {
        let _ = ws_cmds.tabs_revision.get();
        let _ = ws_cmds.active_id.get();
        if let Some(ref i18n) = i18n_watch {
            let _ = i18n.locale();
        }
        commands_sig.set(build_command_items(&ws_cmds, &ctx_cmds));
        palette_labels.set(CommandPaletteLabels {
            title: t("palette.title"),
            placeholder: t("palette.placeholder"),
            empty: t("palette.empty"),
        });
    });
    let palette = command_palette_dynamic_localized(
        theme,
        ws.palette_open,
        commands_sig,
        Some(palette_labels),
    );

    let ws_dialog = ws.clone();
    let ctx_dialog = ctx.clone();
    let picker_modal = file_dialog(theme, ws.dialog_config, ws.dialog_open, move |result| {
        ws_dialog.handle_file_dialog_result(result, &ctx_dialog);
    });

    let ws_sc = ws.clone();
    let ctx_sc = ctx.clone();
    let ws_drop = ws.clone();
    let ctx_drop = ctx.clone();

    row()
        .w_full()
        .h_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .clip()
        .on_shortcut(move |key, mods| handle_global_shortcut(&ws_sc, &ctx_sc, key, mods))
        .on_file_drop(move |paths, _| ws_drop.handle_dropped_paths(paths, &ctx_drop))
        .child(activity_bar)
        .child(col().flex_grow(1.0).min_w(0.0).h_full().clip().child(split))
        .child(palette)
        .child(picker_modal)
}
