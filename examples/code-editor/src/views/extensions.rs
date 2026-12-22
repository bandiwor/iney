//! VS Code–style **Extensions Manager** sidebar panel + runtime `.iney` plugin panel host.
//!
//! Lets users search, filter, enable/disable, configure settings, hot-reload, install from folder,
//! scaffold starter plugins, open plugin source files live, uninstall user plugins, and inspect
//! connected stdio LSP servers — all with zero IDE recompilation.

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use iney::prelude::*;
use iney::ui::icon_by_name;

use crate::workspace::Workspace;

static STARTER_SEQ: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtFilter {
    All,
    Active,
    Themes,
    Tools,
}

fn filter_pill(
    theme: Theme,
    label_key: &'static str,
    target: ExtFilter,
    active: Signal<ExtFilter>,
    i18n_opt: Option<I18n>,
) -> View {
    row()
        .h(22.0)
        .px(8.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(label_key)
        .bind_bg(move || {
            let t = theme.get();
            if active.get() == target {
                t.accent.with_alpha(0.18)
            } else {
                t.bg
            }
        })
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_border(1.0, move || {
            let t = theme.get();
            if active.get() == target {
                t.accent.with_alpha(0.55)
            } else {
                t.border_subtle
            }
        })
        .on_click(move || active.set(target))
        .child(
            text_reactive(move || {
                if let Some(ref i) = i18n_opt {
                    let _ = i.locale();
                }
                t(label_key)
            })
            .font_size(11.0)
            .font_weight(600)
            .trim_text_box()
            .bind_text_color(move || {
                let t = theme.get();
                if active.get() == target {
                    t.accent
                } else {
                    t.text_muted
                }
            }),
        )
}

fn toolbar_action_btn(
    theme: Theme,
    ico: Icon,
    label_key: &'static str,
    aria: &'static str,
    i18n_opt: Option<I18n>,
    on_click: impl Fn() + 'static,
) -> View {
    row()
        .flex_grow(1.0)
        .min_w(0.0)
        .h(26.0)
        .px(7.0)
        .gap(5.0)
        .rounded(6.0)
        .align_center()
        .justify_center()
        .cursor(CursorShape::Pointer)
        .role(Role::Button)
        .aria_label(aria)
        .bind_bg(move || theme.get().surface_elevated)
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_border(1.0, move || theme.get().border_subtle)
        .bind_focus_ring(move || theme.get().focus_ring)
        .on_click(on_click)
        .child(icon_muted(theme, ico, 12.5))
        .child(
            text_reactive(move || {
                if let Some(ref i) = i18n_opt {
                    let _ = i.locale();
                }
                t(label_key)
            })
            .font_size(11.0)
            .font_weight(600)
            .text_wrap(iney::text::TextWrap::Ellipsis)
            .trim_text_box()
            .bind_text_color(move || theme.get().text),
        )
}

/// Builds the VS Code–style Extensions Manager panel mounted inside the left sidebar.
#[allow(clippy::too_many_lines)]
pub fn build_extensions_pane(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let query = create_signal(String::new());
    let filter = create_signal(ExtFilter::All);
    let i18n_opt = ctx.i18n().cloned();

    let ws_install = ws.clone();
    let ws_new = ws.clone();
    let ctx_new = ctx.clone();
    let ws_reload = ws.clone();
    let ctx_reload = ctx.clone();

    let actions_row = row()
        .w_full()
        .gap(5.0)
        .align_center()
        .child(toolbar_action_btn(
            theme,
            Icon::FolderPlus,
            "ext.install_folder",
            "Install plugin from folder",
            i18n_opt.clone(),
            move || ws_install.open_install_plugin_picker(),
        ))
        .child(toolbar_action_btn(
            theme,
            Icon::Plus,
            "ext.new_plugin",
            "Create starter plugin",
            i18n_opt.clone(),
            move || {
                let n = STARTER_SEQ.fetch_add(1, Ordering::Relaxed);
                let id = format!("custom-plugin-{n}");
                let name = format!("Custom Plugin {n}");
                match ws_new.ext_plugins.scaffold_starter_plugin(
                    &id,
                    &name,
                    StarterTemplate::RhaiPanel,
                ) {
                    Ok(dir) => {
                        let script_path = dir.join("init.rhai");
                        if script_path.is_file() {
                            let _ = ws_new.open_path(&script_path);
                        }
                        if let Some(toasts) = ctx_new.toasts() {
                            toasts.success(format!("{}: {name}", t("ext.scaffolded_ok")));
                        }
                    }
                    Err(err) => {
                        if let Some(toasts) = ctx_new.toasts() {
                            toasts.danger(err);
                        }
                    }
                }
            },
        ))
        .child(toolbar_action_btn(
            theme,
            Icon::Refresh,
            "ext.reload_all",
            "Reload all plugins",
            i18n_opt.clone(),
            move || {
                ws_reload.ext_plugins.reload_all();
                if let Some(toasts) = ctx_reload.toasts() {
                    toasts.info(t("ext.reloaded"));
                }
            },
        ));

    let filters_row = row()
        .w_full()
        .gap(4.0)
        .flex_wrap()
        .align_center()
        .child(filter_pill(
            theme,
            "ext.filter_all",
            ExtFilter::All,
            filter,
            i18n_opt.clone(),
        ))
        .child(filter_pill(
            theme,
            "ext.filter_active",
            ExtFilter::Active,
            filter,
            i18n_opt.clone(),
        ))
        .child(filter_pill(
            theme,
            "ext.filter_themes",
            ExtFilter::Themes,
            filter,
            i18n_opt.clone(),
        ))
        .child(filter_pill(
            theme,
            "ext.filter_tools",
            ExtFilter::Tools,
            filter,
            i18n_opt.clone(),
        ));

    // Reactive list of plugin cards
    let ws_list = ws.clone();
    let ctx_list = ctx.clone();
    let i18n_list = i18n_opt.clone();
    let list_view = dynamic_view(
        move || {
            let rev = ws_list.ext_plugins.revision.get();
            let q = query.get();
            let f = filter.get();
            let loc = i18n_list
                .as_ref()
                .map_or_else(String::new, |i| i.locale().as_str().to_owned());
            (rev, q, f, loc)
        },
        {
            let ws_r = ws.clone();
            let ctx_r = ctx_list;
            move |(_, q, f, _): (u64, String, ExtFilter, String)| {
                let q_low = q.trim().to_ascii_lowercase();
                let all = ws_r.ext_plugins.plugins();
                let mut filtered = Vec::new();
                for info in all {
                    let enabled = info.enabled.get_untracked();
                    let cat_ok = match f {
                        ExtFilter::All => true,
                        ExtFilter::Active => enabled,
                        ExtFilter::Themes => matches!(
                            info.manifest.category,
                            PluginCategory::Theme | PluginCategory::Icons | PluginCategory::Locale
                        ),
                        ExtFilter::Tools => matches!(
                            info.manifest.category,
                            PluginCategory::Tool | PluginCategory::Language
                        ),
                    };
                    if !cat_ok {
                        continue;
                    }
                    if !q_low.is_empty() {
                        let hay = format!(
                            "{} {} {} {}",
                            info.manifest.id,
                            info.manifest.name,
                            info.manifest.description,
                            info.manifest.category.as_str()
                        )
                        .to_ascii_lowercase();
                        if !hay.contains(&q_low) {
                            continue;
                        }
                    }
                    filtered.push(info);
                }

                if filtered.is_empty() {
                    return row().w_full().py(20.0).justify(Justify::Center).child(
                        text(t("ext.no_plugins"))
                            .font_size(12.0)
                            .bind_text_color(move || theme.get().text_muted),
                    );
                }

                let mut cards = col().w_full().gap(7.0);
                for info in filtered {
                    cards = cards.child(build_plugin_card(theme, &ws_r, &ctx_r, &info));
                }
                cards
            }
        },
    )
    .w_full();

    // Live Stdio LSP server status footer
    let ws_lsp = ws.clone();
    let i18n_lsp = i18n_opt;
    let lsp_section = dynamic_view(
        move || {
            let rev = ws_lsp.ext_plugins.lsp.revision.get();
            let loc = i18n_lsp
                .as_ref()
                .map_or_else(String::new, |i| i.locale().as_str().to_owned());
            (rev, loc)
        },
        {
            let ws_l = ws.clone();
            move |_| {
                let statuses = ws_l.ext_plugins.lsp.server_statuses();
                if statuses.is_empty() {
                    return col().w_full();
                }
                let mut sec = col()
                    .w_full()
                    .p(8.0)
                    .gap(5.0)
                    .rounded(8.0)
                    .bind_bg(move || theme.get().bg)
                    .bind_border(1.0, move || theme.get().border_subtle)
                    .child(
                        text(t("ext.lsp_section"))
                            .font_size(10.0)
                            .font_weight(700)
                            .bind_text_color(move || theme.get().text_muted),
                    );
                for (id, cmd, status) in statuses {
                    let (status_lbl, tone) = match status {
                        LspStatus::Ready { server_name } => (server_name, 1_u8),
                        LspStatus::Starting => (String::from("Starting..."), 2_u8),
                        LspStatus::Error(e) => (e, 3_u8),
                        LspStatus::Stopped => (String::from("Ready (lazy)"), 0_u8),
                    };
                    sec = sec.child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .align_center()
                            .justify_between()
                            .child(
                                row()
                                    .flex_grow(1.0)
                                    .min_w(0.0)
                                    .gap(6.0)
                                    .align_center()
                                    .child(row().w(6.0).h(6.0).rounded(3.0).bind_bg(move || {
                                        let t = theme.get();
                                        match tone {
                                            1 => t.success,
                                            2 => t.warning,
                                            3 => t.danger,
                                            _ => t.text_muted.with_alpha(0.55),
                                        }
                                    }))
                                    .child(
                                        text(format!("{id} ({cmd})"))
                                            .flex_grow(1.0)
                                            .min_w(0.0)
                                            .font_size(11.0)
                                            .font_family("monospace")
                                            .text_wrap(iney::text::TextWrap::Ellipsis)
                                            .bind_text_color(move || theme.get().text),
                                    ),
                            )
                            .child(
                                text(status_lbl)
                                    .font_size(10.0)
                                    .font_family("monospace")
                                    .text_wrap(iney::text::TextWrap::NoWrap)
                                    .bind_text_color(move || theme.get().text_muted),
                            ),
                    );
                }
                sec
            }
        },
    )
    .w_full();

    col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(8.0)
        .child(search_input(theme, t("ext.search_placeholder"), query))
        .child(actions_row)
        .child(filters_row)
        .child(
            scroll_y()
                .w_full()
                .flex_grow(1.0)
                .min_h(0.0)
                .padding(Edges {
                    top: 0.0,
                    right: 10.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .gap(8.0)
                .child(list_view)
                .child(lsp_section),
        )
}

fn build_plugin_card(theme: Theme, ws: &Workspace, ctx: &AppContext, info: &PluginInfo) -> View {
    let m = &info.manifest;
    let is_enabled = info.enabled.get_untracked();
    let pid = m.id.clone();

    // Local toggle signal synced to `PluginManager::set_enabled`
    let toggle_sig = create_signal(is_enabled);
    {
        let ws_tog = ws.clone();
        let ctx_tog = ctx.clone();
        let pid_tog = pid.clone();
        watch(
            move || toggle_sig.get(),
            move |next| {
                if let Ok(eff) = ws_tog.ext_plugins.set_enabled(&pid_tog, next) {
                    ws_tog.apply_script_effects(eff, &ctx_tog);
                }
            },
        );
    }

    let mut caps_row = row().w_full().gap(4.0).flex_wrap().align_center();
    let src_label = match info.source {
        PluginSource::Bundled => t("ext.bundled"),
        PluginSource::UserInstalled => t("ext.installed"),
    };
    caps_row = caps_row.child(badge(theme, src_label, false));
    for cap in m.capability_badges() {
        caps_row = caps_row.child(badge(theme, cap, is_enabled));
    }

    let mut card_col = col()
        .w_full()
        .p(9.0)
        .gap(6.0)
        .rounded(9.0)
        .bind_bg(move || theme.get().bg)
        .bind_border(1.0, move || {
            let t = theme.get();
            if is_enabled {
                t.accent.with_alpha(0.35)
            } else {
                t.border_subtle
            }
        })
        .child(
            row()
                .w_full()
                .gap(8.0)
                .align_center()
                .justify_between()
                .child(
                    row()
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .gap(8.0)
                        .align_center()
                        .child(
                            row()
                                .w(28.0)
                                .h(28.0)
                                .rounded(7.0)
                                .align_center()
                                .justify_center()
                                .bind_bg(move || theme.get().surface_elevated)
                                .child(icon_by_name(
                                    theme,
                                    m.icon.clone(),
                                    Icon::Puzzle,
                                    14.5,
                                    move || {
                                        let t = theme.get();
                                        if is_enabled { t.accent } else { t.text_muted }
                                    },
                                )),
                        )
                        .child(
                            col()
                                .flex_grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(m.name.clone())
                                        .font_size(12.5)
                                        .font_weight(650)
                                        .text_wrap(iney::text::TextWrap::Ellipsis)
                                        .bind_text_color(move || theme.get().text),
                                )
                                .child(
                                    text(format!("v{} · {}", m.version, m.author))
                                        .font_size(10.5)
                                        .text_wrap(iney::text::TextWrap::Ellipsis)
                                        .bind_text_color(move || theme.get().text_muted),
                                ),
                        ),
                )
                .child(switch(theme, "", toggle_sig).aria_label(format!("Toggle {}", m.name))),
        )
        .child(
            text(m.description.clone())
                .font_size(11.5)
                .bind_text_color(move || theme.get().text_muted),
        )
        .child(caps_row);

    if let Some(ref err_msg) = info.error {
        card_col = card_col.child(
            text(format!("Error: {err_msg}"))
                .font_size(11.0)
                .bind_text_color(move || theme.get().danger),
        );
    }

    // Inline auto-generated settings from `manifest.settings` when enabled
    if is_enabled && !m.settings.is_empty() {
        let mut settings_box = col()
            .w_full()
            .p(7.0)
            .gap(6.0)
            .rounded(7.0)
            .bind_bg(move || theme.get().surface);
        for schema in &m.settings {
            if let Some(sig) = ws.ext_plugins.setting_signal(&m.id, &schema.key) {
                settings_box = settings_box.child(build_plugin_setting_row(theme, schema, sig));
            }
        }
        card_col = card_col.child(settings_box);
    }

    // Card footer: Edit Source + optional Open Panel + optional Uninstall
    let entry_path = m
        .entry_script
        .as_deref()
        .or(m.skin_file.as_deref())
        .or(m.icons_file.as_deref())
        .map(|rel| info.root_dir.join(rel))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| info.root_dir.join("plugin.toml"));
    let ws_edit = ws.clone();
    let mut footer = row().w_full().gap(6.0).align_center().child(
        row()
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .rounded(5.0)
            .align_center()
            .cursor(CursorShape::Pointer)
            .role(Role::Button)
            .aria_label(format!("Edit {}", m.name))
            .bind_bg(move || theme.get().surface_elevated)
            .bind_hover_bg(move || theme.get().surface_hover)
            .on_click(move || {
                let _ = ws_edit.open_path(&entry_path);
            })
            .child(icon_muted(theme, Icon::Edit, 11.0))
            .child(
                text(t("ext.open_folder"))
                    .font_size(10.5)
                    .font_weight(600)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text),
            ),
    );

    if is_enabled && let Some(panel) = m.sidebar_panels.first() {
        let ws_open = ws.clone();
        let open_pid = m.id.clone();
        let panel_id = panel.id.clone();
        let panel_title = panel.title.clone();
        footer = footer.child(
            row()
                .h(22.0)
                .px(8.0)
                .gap(4.0)
                .rounded(5.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Open {panel_title}"))
                .bind_bg(move || theme.get().accent.with_alpha(0.16))
                .bind_hover_bg(move || theme.get().accent.with_alpha(0.26))
                .on_click(move || ws_open.open_plugin_panel(&open_pid, &panel_id))
                .child(
                    text(panel_title)
                        .font_size(10.5)
                        .font_weight(600)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().accent),
                ),
        );
    }

    if info.source == PluginSource::UserInstalled {
        let ws_un = ws.clone();
        let ctx_un = ctx.clone();
        let pid_un = pid;
        footer = footer.child(
            row()
                .h(22.0)
                .px(8.0)
                .gap(4.0)
                .rounded(5.0)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Uninstall {pid_un}"))
                .bind_bg(move || theme.get().danger.with_alpha(0.14))
                .bind_hover_bg(move || theme.get().danger.with_alpha(0.24))
                .on_click(move || match ws_un.ext_plugins.uninstall(&pid_un) {
                    Ok(()) => {
                        if let Some(toasts) = ctx_un.toasts() {
                            toasts.info(format!("{}: {pid_un}", t("ext.uninstalled_ok")));
                        }
                    }
                    Err(err) => {
                        if let Some(toasts) = ctx_un.toasts() {
                            toasts.danger(err);
                        }
                    }
                })
                .child(icon_colored(Icon::Trash, 11.0, move || theme.get().danger))
                .child(
                    text(t("ext.uninstall"))
                        .font_size(10.5)
                        .font_weight(600)
                        .trim_text_box()
                        .bind_text_color(move || theme.get().danger),
                ),
        );
    }

    card_col.child(footer)
}

fn build_plugin_setting_row(
    theme: Theme,
    schema: &SettingSchema,
    sig: Signal<PluginValue>,
) -> View {
    let mut r = col().w_full().gap(4.0).child(
        text(schema.label.clone())
            .font_size(11.0)
            .font_weight(600)
            .bind_text_color(move || theme.get().text),
    );
    match &schema.kind {
        SettingKind::Bool => {
            let b_sig = create_signal(sig.get_untracked().as_bool().unwrap_or(false));
            watch(move || b_sig.get(), move |v| sig.set(PluginValue::Bool(v)));
            r = r.child(switch(theme, "", b_sig));
        }
        SettingKind::Choice(opts) => {
            let mut pills = row().w_full().gap(4.0).flex_wrap().align_center();
            for opt in opts {
                let opt_val = opt.clone();
                let opt_chk = opt.clone();
                let opt_lbl = opt.clone();
                pills = pills.child(
                    row()
                        .h(21.0)
                        .px(7.0)
                        .rounded(5.0)
                        .align_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label(opt.clone())
                        .bind_bg(move || {
                            let t = theme.get();
                            if sig.get().as_str() == Some(opt_chk.as_str()) {
                                t.accent
                            } else {
                                t.surface_elevated
                            }
                        })
                        .on_click(move || sig.set(PluginValue::Str(opt_val.clone())))
                        .child(
                            text(opt_lbl.clone())
                                .font_size(10.5)
                                .font_weight(600)
                                .trim_text_box()
                                .bind_text_color(move || {
                                    let t = theme.get();
                                    if sig.get().as_str() == Some(opt_lbl.as_str()) {
                                        t.accent_fg
                                    } else {
                                        t.text
                                    }
                                }),
                        ),
                );
            }
            r = r.child(pills);
        }
        SettingKind::Number { min, max, step } => {
            let (min_v, max_v, step_v) = (*min, *max, *step);
            r = r.child(
                row()
                    .gap(6.0)
                    .align_center()
                    .child(
                        row()
                            .w(22.0)
                            .h(22.0)
                            .rounded(5.0)
                            .align_center()
                            .justify_center()
                            .cursor(CursorShape::Pointer)
                            .role(Role::Button)
                            .bind_bg(move || theme.get().surface_elevated)
                            .on_click(move || {
                                let cur = sig.get_untracked().as_f64().unwrap_or(min_v);
                                sig.set(PluginValue::Float((cur - step_v).clamp(min_v, max_v)));
                            })
                            .child(icon_muted(theme, Icon::Minus, 11.0)),
                    )
                    .child(
                        text_reactive(move || sig.get().to_display_string())
                            .font_size(11.5)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text),
                    )
                    .child(
                        row()
                            .w(22.0)
                            .h(22.0)
                            .rounded(5.0)
                            .align_center()
                            .justify_center()
                            .cursor(CursorShape::Pointer)
                            .role(Role::Button)
                            .bind_bg(move || theme.get().surface_elevated)
                            .on_click(move || {
                                let cur = sig.get_untracked().as_f64().unwrap_or(min_v);
                                sig.set(PluginValue::Float((cur + step_v).clamp(min_v, max_v)));
                            })
                            .child(icon_muted(theme, Icon::Plus, 11.0)),
                    ),
            );
        }
        SettingKind::Text => {
            r = r.child(
                text_input(&schema.label)
                    .w_full()
                    .h(26.0)
                    .px(7.0)
                    .rounded(5.0)
                    .font_size(11.5)
                    .bind_text(move || sig.get().to_display_string())
                    .bind_bg(move || theme.get().bg)
                    .bind_text_color(move || theme.get().text)
                    .on_text_change(move |txt| sig.set(PluginValue::Str(txt.to_owned()))),
            );
        }
    }
    r
}

/// Renders the currently selected runtime `.iney` plugin sidebar panel.
pub fn build_active_plugin_panel(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let ws_dep = ws.clone();
    let ws_render = ws.clone();
    let ctx_render = ctx.clone();

    dynamic_view(
        move || {
            let rev = ws_dep.ext_plugins.revision.get();
            let active = ws_dep.active_plugin_panel.get();
            (rev, active)
        },
        move |(_, active)| {
            let Some((pid, panel_id)) = active else {
                return col().w_full();
            };
            let ws_act = ws_render.clone();
            let ctx_act = ctx_render.clone();
            let pid_act = pid.clone();
            let disp: ActionDispatcher = Rc::new(move |action, arg| {
                ws_act.invoke_plugin_action(&pid_act, action, arg, &ctx_act);
            });
            ws_render
                .ext_plugins
                .render_sidebar_panel(&pid, &panel_id, theme, &disp)
                .unwrap_or_else(|| {
                    col().w_full().p(12.0).child(
                        text("Plugin panel unavailable")
                            .font_size(12.0)
                            .bind_text_color(move || theme.get().text_muted),
                    )
                })
        },
    )
    .w_full()
    .flex_grow(1.0)
    .min_h(0.0)
}
