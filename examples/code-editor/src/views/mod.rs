//! Modular IDE screen views combining `.iney` templates with reactive `Workspace` controllers.

mod bottom_panel;
mod editor_pane;
mod file_prompts;
mod settings;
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
    let sidebar = sidebar::build_sidebar(&ws, ctx);
    let editor_and_bottom = editor_pane::build_center_stack(theme, &ws, ctx);
    let settings_modal = settings::build_settings_modal(theme, &ws, ctx);
    let file_prompt_modal = file_prompts::build_file_prompt_modal(theme, &ws, ctx);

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

    ui! {
        let ws = ws.clone()
        let ctx = ctx.clone()
        row(
            full, grow, min_h = 0px, clip,
            @shortcut(key, mods) = handle_global_shortcut(&ws, &ctx, key, mods),
            @file_drop(paths, _) = ws.handle_dropped_paths(paths, &ctx),
        )
            @view activity_bar
            col(grow, min_w = 0px, h = 100%, clip)
                split(
                    orientation = horizontal,
                    size = ws.sidebar_width,
                    first_open = ws.sidebar_open,
                    min_first = 185px, max_first = 440px, min_second = 380px,
                    default_first = 248px, handle_size = 1px, size_second = false,
                )
                    @view sidebar
                    @view editor_and_bottom
            command_palette(open = ws.palette_open, items = commands_sig, labels = palette_labels)
            file_dialog(
                config = ws.dialog_config,
                open = ws.dialog_open,
                @result(res) = ws.handle_file_dialog_result(res, &ctx),
            )
            @view settings_modal
            @view file_prompt_modal
            context_menu(state = ws.context_menu)
    }
}
