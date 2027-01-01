//! Modular IDE screen views combining `.iney` templates with reactive `Workspace` controllers.

mod bottom_panel;
mod editor_pane;
mod extensions;
mod file_prompts;
mod settings;
mod sidebar;
mod status_bar;
mod titlebar;

use iney::prelude::*;

use crate::actions::{build_command_items, execute_vim_ex_command, handle_global_shortcut};
use crate::components::ActivityBtn;
use crate::workspace::{SidebarMode, Workspace, WorkspacePane};

pub use status_bar::build_status_bar;
pub use titlebar::{build_titlebar_center, build_titlebar_right};

pub fn build_ide_workspace(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();

    let plugin_activity_btns = build_plugin_activity_buttons(theme, &ws);
    let activity_bar = include_ui!("../../ui/activity_bar.iney");
    let sidebar = sidebar::build_sidebar(&ws, ctx);
    let editor_and_bottom = editor_pane::build_center_stack(theme, &ws, ctx);
    let settings_modal = settings::build_settings_modal(theme, &ws, ctx);
    let file_prompt_modal = file_prompts::build_file_prompt_modal(theme, &ws, ctx);

    let commands_sig = create_signal(Vec::<CommandItem>::new());
    let palette_labels = create_signal(CommandPaletteLabels::default());
    let ws_cmds = ws.clone();
    let ctx_cmds = ctx.clone();
    let i18n_cmds = ctx.i18n().cloned();
    create_effect(move || {
        // Defer rebuilding the command list until the Command Palette is actually open!
        if !ws_cmds.palette_open.get() {
            return;
        }
        let _ = ws_cmds.tabs_revision.get();
        let _ = ws_cmds.ext_plugins.revision.get();
        if let Some(ref i18n) = i18n_cmds {
            let _ = i18n.locale();
        }
        commands_sig.set(build_command_items(&ws_cmds, &ctx_cmds));
    });
    let i18n_labels = ctx.i18n().cloned();
    create_effect(move || {
        if let Some(ref i18n) = i18n_labels {
            let _ = i18n.locale();
        }
        palette_labels.set(CommandPaletteLabels {
            title: t("palette.title"),
            placeholder: t("palette.placeholder"),
            empty: t("palette.empty"),
        });
    });

    let ws_ex = ws.clone();
    let ctx_ex = ctx.clone();
    let palette_view = command_palette_with_query(
        theme,
        ws.palette_open,
        commands_sig,
        Some(palette_labels),
        ws.palette_query,
        move |q| execute_vim_ex_command(&ws_ex, &ctx_ex, q),
    );

    // Return focus smoothly to the active editor when closing the Command Palette via Escape.
    {
        let ws_ret = ws.clone();
        let open_sig = ws.palette_open;
        watch(
            move || open_sig.get(),
            move |is_open| {
                if !is_open
                    && !ws_ret.settings_open.get_untracked()
                    && !ws_ret.dialog_open.get_untracked()
                    && !ws_ret.prompt_open.get_untracked()
                    && !ws_ret.find_open.get_untracked()
                    && ws_ret.active_pane.get_untracked() == WorkspacePane::Editor
                {
                    ws_ret.focus_editor();
                }
            },
        );
    }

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
            @view palette_view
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

fn build_plugin_activity_buttons(theme: Theme, ws: &Workspace) -> View {
    let ws_dep = ws.clone();
    let ws_render = ws.clone();
    dynamic_view(
        move || ws_dep.ext_plugins.active_sidebar_panels(),
        move |panels| {
            let mut rail = col().gap(4.0).align_center();
            for (plugin_id, panel) in panels {
                let ws_click = ws_render.clone();
                let ws_active = ws_render.clone();
                let pid_click = plugin_id.clone();
                let pan_click = panel.id.clone();
                let pid_act = plugin_id.clone();
                let pan_act = panel.id.clone();
                let is_active = std::rc::Rc::new(move || {
                    ws_active.sidebar_open.get()
                        && ws_active.sidebar_mode.get() == SidebarMode::PluginPanel
                        && ws_active
                            .active_plugin_panel
                            .with(|opt| opt.as_ref() == Some(&(pid_act.clone(), pan_act.clone())))
                });
                let a1 = std::rc::Rc::clone(&is_active);
                let a2 = std::rc::Rc::clone(&is_active);
                let a3 = is_active;
                let btn = row()
                    .w(43.0)
                    .h(38.0)
                    .align_center()
                    .justify_between()
                    .cursor(CursorShape::Pointer)
                    .role(Role::Button)
                    .aria_label(panel.title.clone())
                    .bind_focus_ring(move || theme.get().focus_ring)
                    .on_click(move || {
                        if ws_click.sidebar_open.get_untracked()
                            && ws_click.sidebar_mode.get_untracked() == SidebarMode::PluginPanel
                            && ws_click.active_plugin_panel.with_untracked(|opt| {
                                opt.as_ref() == Some(&(pid_click.clone(), pan_click.clone()))
                            })
                        {
                            ws_click.sidebar_open.set(false);
                        } else {
                            ws_click.open_plugin_panel(&pid_click, &pan_click);
                        }
                    })
                    .child(row().w(2.0).h(20.0).rounded(1.0).bind_bg(move || {
                        if a1() {
                            theme.get().accent
                        } else {
                            Color::TRANSPARENT
                        }
                    }))
                    .child(
                        row()
                            .w(32.0)
                            .h(32.0)
                            .rounded(7.0)
                            .align_center()
                            .justify_center()
                            .bind_bg(move || {
                                let t = theme.get();
                                if a2() {
                                    t.accent.with_alpha(0.16)
                                } else {
                                    Color::TRANSPARENT
                                }
                            })
                            .bind_hover_bg(move || theme.get().surface_hover)
                            .child(icon_by_name(
                                theme,
                                panel.icon.clone(),
                                Icon::Puzzle,
                                17.0,
                                move || {
                                    let t = theme.get();
                                    if a3() { t.accent } else { t.text_muted }
                                },
                            )),
                    )
                    .child(row().w(2.0).h(1.0));
                rail = rail.child(with_tooltip_config(
                    theme,
                    btn,
                    panel.title,
                    TooltipConfig::new().right(),
                ));
            }
            rail
        },
    )
}
