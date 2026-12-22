//! Flexible, virtualized, cross-platform native File & Folder Picker modal dialog.
//!
//! Supports:
//! - Single file, multiple files, single folder, multiple folders, mixed files+folders, and save-file mode
//! - Composable filters: extensions, exact filenames, wildcard globs (`*`, `?`), and custom Rust predicates
//! - Live search (substring or glob), show/hide hidden dotfiles, sorting (Name / Kind / Size / Date)
//! - Quick-access places sidebar, clickable breadcrumb path bar, Back / Forward / Up history, inline `+ Folder`
//! - `O(visible)` virtualized directory listing (`virtual_list`) so 10,000+ file directories stay instant

mod chrome;
mod footer;
mod list;
pub mod model;
pub mod state;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{SpringConfig, View, modal_dialog, row, scoped_view, use_entry_spring};
use iney_math::{Color, Transform2D};
use iney_platform::Key;
use iney_reactive::{Signal, create_effect};

use crate::theme::Theme;

pub use model::{
    FileDialogConfig, FileDialogResult, FileEntry, FileFilter, FilePredicate, FileSelectionMode,
    FileSortKey, QuickPlace, SortOrder, discover_quick_places, format_bytes, glob_matches,
    scan_directory, sort_entries,
};
pub use state::FileDialogState;

/// Flexible top-layer File & Folder Picker modal dialog styled in a modern IDE aesthetic.
///
/// Pass a reactive `Signal<FileDialogConfig>` so a single mounted dialog can dynamically switch
/// modes (Single/Multiple Files, Single/Multiple Folders, Mixed, Save) and filters each time `open`
/// transitions to `true`.
pub fn file_dialog(
    theme: Theme,
    config: Signal<FileDialogConfig>,
    open: Signal<bool>,
    on_result: impl Fn(FileDialogResult) + 'static,
) -> View {
    scoped_view(move |_| {
        let state = if open.get_untracked() {
            FileDialogState::new(config)
        } else {
            FileDialogState::new_deferred(config)
        };
        let on_result: Rc<dyn Fn(FileDialogResult)> = Rc::new(on_result);

        // Refresh directory on open and cancel any in-flight scan when closing.
        let was_open = Rc::new(Cell::new(open.get_untracked()));
        {
            let st = state.clone();
            let prev = Rc::clone(&was_open);
            create_effect(move || {
                let is_open = open.get();
                if is_open && !prev.get() {
                    st.reset_from_config();
                    if st.config.get_untracked().mode.is_save() {
                        st.save_focus.focus();
                    } else {
                        st.list_focus.focus();
                    }
                } else if !is_open && prev.get() {
                    st.cancel_active_scan();
                }
                prev.set(is_open);
            });
        }

        // Re-filter in-memory listing live whenever the search box query changes.
        {
            let st = state.clone();
            let initial_seen = Rc::new(Cell::new(false));
            create_effect(move || {
                let _ = st.search_query.get();
                if initial_seen.get() {
                    st.recompute_filtered();
                } else {
                    initial_seen.set(true);
                }
            });
        }

        let entry = use_entry_spring(
            SpringConfig::POPOVER,
            move || open.get(),
            move || theme.get().reduced_motion,
        );

        let emit_cancel: Rc<dyn Fn()> = {
            let cb = Rc::clone(&on_result);
            Rc::new(move || {
                open.set(false);
                cb(FileDialogResult::Cancelled);
            })
        };
        let emit_result: Rc<dyn Fn(FileDialogResult)> = {
            let cb = Rc::clone(&on_result);
            Rc::new(move |res: FileDialogResult| {
                open.set(false);
                cb(res);
            })
        };

        let top_bar = chrome::build_top_bar(theme, &state, Rc::clone(&emit_result));
        let new_folder_bar = chrome::build_new_folder_bar(theme, &state);
        let error_bar = chrome::build_error_bar(theme, &state);
        let body = list::build_body(theme, &state, Rc::clone(&emit_result));
        let save_bar = footer::build_save_bar(theme, &state, Rc::clone(&emit_result));
        let filter_bar = footer::build_filter_bar(theme, &state);
        let footer_bar = footer::build_footer(
            theme,
            &state,
            Rc::clone(&emit_cancel),
            Rc::clone(&emit_result),
        );

        let st_sc = state.clone();
        let emit_sc = Rc::clone(&emit_result);

        modal_dialog(true, theme.get_untracked().scrim)
            .visible_when(move || open.get())
            .bind_modal_scrim(move || {
                let scrim = theme.get().scrim;
                let p = entry.get().clamp(0.0, 1.0);
                scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
            })
            .bind_opacity(move || 0.85 + 0.15 * entry.get().clamp(0.0, 1.0))
            .bind_transform(move || {
                if theme.get().reduced_motion {
                    Transform2D::IDENTITY
                } else {
                    let p = entry.get().clamp(0.0, 1.0);
                    Transform2D::translate(0.0, (1.0 - p) * 6.0)
                }
            })
            .on_dismiss(move || emit_cancel())
            .on_shortcut(move |key, mods| match key {
                Key::Escape => {
                    if st_sc.new_folder_open.get_untracked() {
                        st_sc.new_folder_open.set(false);
                        st_sc.new_folder_name.set(String::new());
                        true
                    } else if !st_sc.selected.with_untracked(Vec::is_empty) {
                        st_sc.clear_selection();
                        true
                    } else if st_sc.search_open.get_untracked() {
                        st_sc.close_search();
                        true
                    } else {
                        false
                    }
                }
                Key::Character('a' | 'A') if mods.ctrl && !mods.alt => {
                    if st_sc.config.get_untracked().mode.allows_multiple() {
                        st_sc.select_all_visible();
                        true
                    } else {
                        false
                    }
                }
                Key::Character('f' | 'F') if mods.ctrl && !mods.alt => {
                    st_sc.open_search();
                    true
                }
                Key::Character('h' | 'H') if mods.ctrl && !mods.alt => {
                    st_sc.toggle_hidden();
                    true
                }
                Key::ArrowDown if !mods.ctrl && !mods.alt => st_sc.move_focus_by(1),
                Key::ArrowUp if !mods.ctrl && !mods.alt => st_sc.move_focus_by(-1),
                Key::PageDown if !mods.ctrl && !mods.alt => st_sc.move_focus_by(8),
                Key::PageUp if !mods.ctrl && !mods.alt => st_sc.move_focus_by(-8),
                Key::Home if !mods.ctrl && !mods.alt => st_sc.move_focus_to(0),
                Key::End if !mods.ctrl && !mods.alt => {
                    let count = st_sc.filtered_count.get_untracked();
                    count > 0 && st_sc.move_focus_to(count - 1)
                }
                Key::Space if !mods.ctrl && !mods.alt => st_sc.toggle_focused_selection(),
                Key::Enter if !mods.ctrl && !mods.alt => {
                    if let Some(res) = st_sc.activate_or_confirm_async() {
                        emit_sc(res);
                        true
                    } else {
                        st_sc.keyboard_nav_active.get_untracked()
                    }
                }
                Key::Backspace if !mods.ctrl && !mods.alt => {
                    st_sc.go_up_async();
                    true
                }
                _ => false,
            })
            .w(840.0)
            .max_w(920.0)
            .p(12.0)
            .gap(10.0)
            .rounded(12.0)
            .bind_style_from(
                move || {
                    let t = theme.get();
                    (
                        theme.surface_recipe(crate::skin::SurfaceRole::Modal),
                        t.surface,
                        (1.0, t.border),
                        iney_core::ShadowStyle {
                            color: Color::BLACK.with_alpha(0.50),
                            blur_radius: 32.0,
                            spread: 0.0,
                            offset: iney_math::Point::new(0.0, 12.0),
                        },
                    )
                },
                |(recipe, bg, border, shadow), s| {
                    if let Some(r) = recipe {
                        r.apply_to_style(s, bg, border, Some(12.0), Some(shadow));
                    } else {
                        s.set_bg_color(bg);
                        s.set_backdrop_blur(None);
                        s.border_width = border.0;
                        s.border_color = border.1;
                        s.corners = iney_math::Corners::all(12.0);
                        s.set_shadow(Some(shadow));
                    }
                },
            )
            .child(top_bar)
            .child(new_folder_bar)
            .child(error_bar)
            .child(body)
            .child(save_bar)
            .child(filter_bar)
            .child(
                row()
                    .w_full()
                    .h(1.0)
                    .bind_bg(move || theme.get().border_subtle),
            )
            .child(footer_bar)
    })
}
