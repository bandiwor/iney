//! Milestone 1 Showcase — Telegram-grade 100,000-message virtualized chat demo running natively
//! on Wayland + Vulkan 1.3+ (with automatic CPU `wl_shm` fallback) and a live RAM/FPS HUD.
//!
//! Run live:
//!   `cargo run --release -p iney-showcase`
//! Force CPU `wl_shm` fallback:
//!   `INEY_BACKEND=cpu cargo run --release -p iney-showcase`
//! Automated N-frame benchmark:
//!   `INEY_MAX_FRAMES=15 cargo run --release -p iney-showcase`

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{
    Align, AnchorPlacement, NodePatch, PerfTelemetry, Role, Scene, View, col, modal_dialog,
    popover, row, stack, text, text_input, text_reactive, virtual_list,
};
use iney_math::{Color, Corners, Edges, Point, Size};
use iney_platform::WindowConfig;
use iney_reactive::{Signal, create_signal};
use iney_text::TextWrap;
use iney_ui::ThemeTokens;

const BASE_HISTORY_COUNT: usize = 100_000;

fn build_showcase(telemetry: Signal<PerfTelemetry>, scene: &Scene) -> View {
    let dark_mode = create_signal(true);
    let sent_messages: Signal<Vec<String>> = create_signal(Vec::new());
    let total_count = create_signal(BASE_HISTORY_COUNT);
    let draft_text = create_signal(String::new());
    let distance_from_bottom = create_signal(0.0_f32);
    let modal_open = create_signal(false);
    let ctx_menu_open = create_signal(false);
    let ctx_menu_pos = create_signal(Point::new(240.0, 200.0));

    let patches = scene.patches();
    let vlist_id = Rc::new(Cell::new(None));
    let input_id = Rc::new(Cell::new(None));

    let theme = move || {
        if dark_mode.get() {
            ThemeTokens::dark(false)
        } else {
            ThemeTokens::light(false)
        }
    };

    let patches_send = patches.clone();
    let input_id_send = Rc::clone(&input_id);
    let vlist_id_send = Rc::clone(&vlist_id);
    let send_message = Rc::new(move || {
        let body = draft_text.get_untracked().trim().to_owned();
        if body.is_empty() {
            return;
        }
        sent_messages.update(|list| list.push(body));
        total_count.set(BASE_HISTORY_COUNT + sent_messages.with_untracked(Vec::len));
        draft_text.set(String::new());
        if let Some(iid) = input_id_send.get() {
            patches_send.push(NodePatch::ClearTextInput(iid));
        }
        if let Some(vid) = vlist_id_send.get() {
            patches_send.push(NodePatch::ScrollVirtualToBottom(vid));
        }
    });

    let vlist_id_cap = Rc::clone(&vlist_id);
    let input_id_cap = Rc::clone(&input_id);
    let send_on_enter = Rc::clone(&send_message);
    let send_on_click = Rc::clone(&send_message);

    let patches_fab = patches.clone();
    let vlist_id_fab = Rc::clone(&vlist_id);

    col()
        .w_full()
        .h_full()
        .bind_bg(move || theme().bg)
        .on_right_click(move |pos| {
            ctx_menu_pos.set(pos);
            ctx_menu_open.set(true);
        })
        // Frosted-glass top header with live RAM/FPS HUD & theme/info actions.
        .child(
            row()
                .w_full()
                .h(58.0)
                .px(16.0)
                .gap(12.0)
                .align_center()
                .justify_between()
                .backdrop_blur(14.0, Color::oklch(0.18, 0.015, 255.0).with_alpha(0.75))
                .bind_bg(move || theme().surface.with_alpha(0.86))
                .bind_border(1.0, move || theme().border.with_alpha(0.35))
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text("iney • 100k Virtual Chat Showcase")
                                .font_size(16.0)
                                .font_weight(650)
                                .text_wrap(TextWrap::Balance)
                                .bind_text_color(move || theme().text),
                        )
                        .child(
                            text_reactive(move || {
                                let t = telemetry.get();
                                format!(
                                    "{} | RAM: {:.1} MB | {:.1} ms ({:.0} FPS) | {} draws, {} inst | {} live nodes",
                                    t.backend,
                                    t.rss_mb,
                                    t.frame_ms,
                                    t.fps,
                                    t.draw_calls,
                                    t.instances,
                                    t.live_nodes,
                                )
                            })
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme().text_muted),
                        ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .align_center()
                        .child(
                            row()
                                .px(12.0)
                                .py(6.0)
                                .rounded(8.0)
                                .role(Role::Button)
                                .aria_label("Toggle color scheme")
                                .bind_bg(move || theme().surface_elevated)
                                .bind_border(1.0, move || theme().border.with_alpha(0.5))
                                .on_click(move || dark_mode.update(|d| *d = !*d))
                                .child(
                                    text_reactive(move || {
                                        if dark_mode.get() {
                                            String::from("Light")
                                        } else {
                                            String::from("Dark")
                                        }
                                    })
                                    .font_size(13.0)
                                    .bind_text_color(move || theme().text),
                                ),
                        )
                        .child(
                            row()
                                .px(12.0)
                                .py(6.0)
                                .rounded(8.0)
                                .role(Role::Button)
                                .aria_label("Open framework info dialog")
                                .bind_bg(move || theme().accent)
                                .on_click(move || modal_open.set(true))
                                .child(
                                    text("About")
                                        .font_size(13.0)
                                        .font_weight(600)
                                        .bind_text_color(move || theme().accent_fg),
                                ),
                        ),
                ),
        )
        // Main chat area: 100k reverse-anchored VirtualList + floating scroll-to-bottom FAB.
        .child(
            stack()
                .flex_grow(1.0)
                .w_full()
                .child(
                    virtual_list(BASE_HISTORY_COUNT, 74.0, true, move |idx| {
                        let is_self = idx >= BASE_HISTORY_COUNT || idx % 3 == 0;
                        let t = theme();
                        let (author, body) = if idx >= BASE_HISTORY_COUNT {
                            let local = idx - BASE_HISTORY_COUNT;
                            let text_val = sent_messages
                                .with_untracked(|v| v.get(local).cloned().unwrap_or_default());
                            (String::from("You"), text_val)
                        } else {
                            let authors = ["Kirill", "Alina", "Dmitry", "Samira (مرحبا)"];
                            let samples = [
                                "Привет! Проверяем скролл 100 000 сообщений в плоской арене iney — 0% CPU в простое.",
                                "Vulkan 1.3+ dynamic rendering + instanced SDF + pure-Rust Wayland wire protocol without libwayland.",
                                "Поддержка RTL и смешанных шрифтов: مرحبا بالعالم • OKLCH линейный рендер.",
                                "Dual-Kawase backdrop blur + zero-copy DMA-BUF presentation directly into Wayland compositor.",
                            ];
                            (
                                format!("{}  •  #{}", authors[idx % authors.len()], idx + 1),
                                String::from(samples[idx % samples.len()]),
                            )
                        };

                        let bubble_bg = if is_self {
                            t.accent.mix_oklab(t.surface_elevated, 0.72)
                        } else {
                            t.surface
                        };
                        let align_row = if is_self {
                            iney_core::Justify::End
                        } else {
                            iney_core::Justify::Start
                        };

                        row()
                            .w_full()
                            .px(16.0)
                            .py(3.0)
                            .justify(align_row)
                            .child(
                                col()
                                    .max_w(560.0)
                                    .px(14.0)
                                    .py(10.0)
                                    .gap(4.0)
                                    .corners(Corners::new(
                                        14.0,
                                        14.0,
                                        if is_self { 4.0 } else { 14.0 },
                                        if is_self { 14.0 } else { 4.0 },
                                    ))
                                    .bg(bubble_bg)
                                    .border(1.0, t.border.with_alpha(0.28))
                                    .child(
                                        text(author)
                                            .font_size(12.0)
                                            .font_weight(650)
                                            .text_color(t.accent),
                                    )
                                    .child(
                                        text(body)
                                            .font_size(14.5)
                                            .text_wrap(TextWrap::Pretty)
                                            .text_color(t.text),
                                    ),
                            )
                    })
                    .capture_id(move |id| vlist_id_cap.set(Some(id)))
                    .bind_virtual_count(total_count.read_only())
                    .bind_virtual_rebuild(dark_mode)
                    .bind_scroll_bottom_signal(distance_from_bottom)
                    .w_full()
                    .h_full()
                    .py(10.0),
                )
                // Scroll-position-aware FAB: appears only when user scrolled away from bottom!
                .child(
                    row()
                        .visible_when(move || distance_from_bottom.get() > 140.0)
                        .margin(Edges::new(0.0, 20.0, 16.0, 0.0))
                        .px(14.0)
                        .py(8.0)
                        .rounded(20.0)
                        .role(Role::Button)
                        .aria_label("Scroll to newest messages")
                        .shadow(12.0, 4.0, Color::BLACK.with_alpha(0.35))
                        .bind_bg(move || theme().accent)
                        .on_click(move || {
                            if let Some(vid) = vlist_id_fab.get() {
                                patches_fab.push(NodePatch::ScrollVirtualToBottom(vid));
                            }
                        })
                        .child(
                            text("↓ Latest")
                                .font_size(13.0)
                                .font_weight(650)
                                .bind_text_color(move || theme().accent_fg),
                        ),
                )
                .align(Align::End)
                .justify(iney_core::Justify::End),
        )
        // Bottom message composer bar.
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(10.0)
                .align_center()
                .bind_bg(move || theme().surface)
                .bind_border(1.0, move || theme().border.with_alpha(0.35))
                .child(
                    text_input("Напиши сообщение... (Enter — отправить, ПКМ — контекстное меню)")
                        .capture_id(move |id| input_id_cap.set(Some(id)))
                        .flex_grow(1.0)
                        .px(14.0)
                        .py(10.0)
                        .rounded(12.0)
                        .font_size(14.5)
                        .bind_bg(move || theme().surface_elevated)
                        .bind_border(1.0, move || theme().border.with_alpha(0.45))
                        .bind_text_color(move || theme().text)
                        .on_text_change(move |val| draft_text.set(val.to_owned()))
                        .on_submit(move |_| send_on_enter()),
                )
                .child(
                    row()
                        .px(18.0)
                        .py(10.0)
                        .rounded(12.0)
                        .role(Role::Button)
                        .aria_label("Send message")
                        .bind_bg(move || theme().accent)
                        .on_click(move || send_on_click())
                        .child(
                            text("Send")
                                .font_size(14.0)
                                .font_weight(650)
                                .bind_text_color(move || theme().accent_fg),
                        ),
                ),
        )
        // Top-layer Modal Dialog (`inert` base tree + Esc / outside click light-dismiss).
        .child(
            modal_dialog(true, Color::BLACK.with_alpha(0.55))
                .visible_when(move || modal_open.get())
                .on_dismiss(move || modal_open.set(false))
                .w(420.0)
                .p(22.0)
                .gap(12.0)
                .rounded(16.0)
                .shadow(24.0, 10.0, Color::BLACK.with_alpha(0.45))
                .bind_bg(move || theme().surface_elevated)
                .bind_border(1.0, move || theme().border.with_alpha(0.55))
                .child(
                    text("iney Native Rust UI Framework")
                        .font_size(18.0)
                        .font_weight(700)
                        .text_wrap(TextWrap::Balance)
                        .bind_text_color(move || theme().text),
                )
                .child(
                    text("Zero legacy: pure-Rust Wayland wire protocol, direct Vulkan 1.3+ dynamic rendering with SDF & Dual-Kawase blur, parley/swash text, flat arena scene graph, and O(visible) 100k VirtualList.")
                        .font_size(14.0)
                        .text_wrap(TextWrap::Pretty)
                        .bind_text_color(move || theme().text_muted),
                )
                .child(
                    row()
                        .w_full()
                        .justify(iney_core::Justify::End)
                        .child(
                            row()
                                .px(16.0)
                                .py(8.0)
                                .rounded(10.0)
                                .role(Role::Button)
                                .aria_label("Close dialog")
                                .bind_bg(move || theme().accent)
                                .on_click(move || modal_open.set(false))
                                .child(
                                    text("Close")
                                        .font_size(14.0)
                                        .font_weight(600)
                                        .bind_text_color(move || theme().accent_fg),
                                ),
                        ),
                ),
        )
        // Top-layer Anchor-Positioned Context Menu (auto-flips at window borders).
        .child(
            popover(None, AnchorPlacement::BottomStart, 4.0, true)
                .visible_when(move || ctx_menu_open.get())
                .bind_anchor_point(ctx_menu_pos)
                .on_dismiss(move || ctx_menu_open.set(false))
                .w(210.0)
                .p(6.0)
                .gap(4.0)
                .rounded(12.0)
                .shadow(18.0, 6.0, Color::BLACK.with_alpha(0.4))
                .bind_bg(move || theme().surface_elevated)
                .bind_border(1.0, move || theme().border.with_alpha(0.5))
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(8.0)
                        .rounded(8.0)
                        .role(Role::MenuItem)
                        .hover_bg(Color::oklch(0.55, 0.14, 255.0).with_alpha(0.25))
                        .on_click(move || {
                            dark_mode.update(|d| *d = !*d);
                            ctx_menu_open.set(false);
                        })
                        .child(
                            text("Toggle Light / Dark")
                                .font_size(13.5)
                                .bind_text_color(move || theme().text),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(8.0)
                        .rounded(8.0)
                        .role(Role::MenuItem)
                        .hover_bg(Color::oklch(0.55, 0.14, 255.0).with_alpha(0.25))
                        .on_click(move || {
                            ctx_menu_open.set(false);
                            modal_open.set(true);
                        })
                        .child(
                            text("About iney...")
                                .font_size(13.5)
                                .bind_text_color(move || theme().text),
                        ),
                ),
        )
}

fn main() -> std::io::Result<()> {
    let config = WindowConfig {
        title: String::from("iney — 100k Virtual Chat Showcase"),
        app_id: String::from("dev.iney.showcase"),
        size: Size::new(1040.0, 720.0),
        min_size: Some(Size::new(380.0, 480.0)),
        prefer_client_decorations: true,
        transparent: false,
    };

    #[cfg(target_os = "linux")]
    {
        let final_stats = iney_core::app::desktop::run_window(
            config,
            ThemeTokens::dark(false).bg,
            build_showcase,
        )?;
        println!(
            "[iney-showcase] backend={} | RSS={:.2} MB | frame={:.2} ms ({:.0} FPS) | draws={} | instances={} | live_nodes={}",
            final_stats.backend,
            final_stats.rss_mb,
            final_stats.frame_ms,
            final_stats.fps,
            final_stats.draw_calls,
            final_stats.instances,
            final_stats.live_nodes,
        );
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Desktop runner currently implemented for Linux Wayland",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_core::HeadlessApp;
    use iney_reactive::reset_runtime;

    #[test]
    fn showcase_renders_100k_chat_and_saves_headless_snapshot() {
        reset_runtime();
        let mut app = HeadlessApp::new(960, 640, 1.0, ThemeTokens::dark(false).bg, build_showcase);
        let stats = app.render_frame().expect("render showcase");
        assert!(stats.instances > 20);
        assert!(
            app.scene().live_node_count() < 150,
            "100k virtual chat must materialize < 150 live nodes, got {}",
            app.scene().live_node_count()
        );
        let out_png = std::env::temp_dir().join("iney-showcase-snapshot.png");
        app.save_png(&out_png).expect("write PNG snapshot");
        assert!(out_png.exists());
    }
}
