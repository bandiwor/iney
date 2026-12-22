//! Bottom IDE status bar compiled from `ui/status_bar.iney` using reusable `StatusCounter`.

use iney::prelude::*;

use crate::components::StatusCounter;
use crate::workspace::{BottomTab, Workspace};

pub fn build_status_bar(ctx: &AppContext) -> View {
    let theme = ctx.theme();
    let ws = use_context::<Workspace>();
    let ws_dep = ws.clone();
    let ws_render = ws.clone();
    let ctx_render = ctx.clone();

    let plugin_status_items = dynamic_view(
        move || ws_dep.ext_plugins.active_status_items(),
        move |items| {
            let mut strip = row().gap(8.0).align_center();
            for (plugin_id, item, store) in items {
                let ws_c = ws_render.clone();
                let ctx_c = ctx_render.clone();
                let pid = plugin_id.clone();
                let cmd = item.command.clone();
                let state_key = item.state_key.clone();
                let fallback = item.fallback_text.clone();
                let mut pill = row()
                    .px(6.0)
                    .h(20.0)
                    .gap(4.0)
                    .rounded(4.0)
                    .align_center()
                    .cursor(CursorShape::Pointer)
                    .role(Role::Button)
                    .aria_label(item.tooltip.clone())
                    .bind_hover_bg(move || theme.get().surface_hover)
                    .on_click(move || {
                        if let Some(ref handler) = cmd {
                            ws_c.invoke_plugin_command(&pid, handler, None, &ctx_c);
                        }
                    });
                if let Some(ref ico_name) = item.icon {
                    pill = pill.child(icon_by_name(
                        theme,
                        ico_name.clone(),
                        Icon::Puzzle,
                        11.5,
                        move || theme.get().accent,
                    ));
                }
                pill = pill.child(
                    text_reactive(move || {
                        let v = store.get(&state_key).to_display_string();
                        if v.is_empty() { fallback.clone() } else { v }
                    })
                    .font_size(11.0)
                    .font_family("monospace")
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
                );
                strip = strip.child(with_tooltip_config(
                    theme,
                    pill,
                    item.tooltip,
                    TooltipConfig::new().top(),
                ));
            }
            strip
        },
    );

    let bar = include_ui!("../../ui/status_bar.iney");
    bind_skin_surface(
        bar,
        theme,
        SurfaceRole::Panel,
        |t| t.surface,
        |_| (0.0, Color::TRANSPARENT),
        None,
        |_| None,
    )
}
