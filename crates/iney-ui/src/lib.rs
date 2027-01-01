//! Modern ready-to-use component library & OKLCH design system built atop `iney-core`.
//!
//! Translates Modern Web Guidance UX patterns (top-layer dialogs, light-dismiss popovers,
//! anchor positioning, container-query adaptive cards, WCAG AA contrast tokens, `:user-invalid`
//! form validation, focus-visible rings, and reduced-motion safety) into native Rust primitives.

pub mod chrome;
pub mod components;
pub mod icons;
pub mod skin;
pub mod theme;
pub mod widgets;

#[cfg(test)]
mod tests;

pub use chrome::titlebar;
pub use components::{
    AutoClosePairsPlugin, AvatarStatus, ButtonSize, ButtonVariant, CodeEditorConfig,
    CodeEditorContextHandler, CodeEditorPlugin, CodeEditorState, ColumnSort, CommandItem,
    CommandPaletteLabels, CompletionEdit, CompletionItem, CompletionKind, CompletionPopupState,
    CompletionTrigger, ContextMenuItem, ContextMenuState, DEFAULT_EDITOR_FONT_SIZE, DataTableState,
    EDITOR_FONT_ZOOM_STEP, FileDialogConfig, FileDialogResult, FileDialogState, FileEntry,
    FileFilter, FilePredicate, FileSelectionMode, FileSortKey, FlatTreeRow, HoverPopupState,
    MAX_EDITOR_FONT_SIZE, MIN_EDITOR_FONT_SIZE, MenuEntry, PluginAction, QuickPlace, SortOrder,
    SplitConfig, SplitOrientation, TabContextHandler, TabDetachHandler, TabItem, TableColumn,
    ToastItem, ToastTone, TooltipConfig, TreeContextHandler, TreeDropHandler, TreeNode,
    TreeViewState, VimHostAction, VimMode, VimPaneDir, accordion_item, action_button,
    adaptive_split, alert_banner, anchored_popover, async_button, avatar, badge, breadcrumb,
    button, card, checkbox, chip, code_editor, code_editor_with_context, command_palette,
    command_palette_dynamic, command_palette_dynamic_localized, command_palette_with_query,
    confirm_dialog_async, context_menu, data_table, data_table_async, dialog, divider, field_input,
    file_dialog, file_drop_zone, glob_matches, icon_button, kbd, markdown_view,
    markdown_view_with_limits, menu, navigation_drawer, number_stepper, pagination, progress,
    progress_ring, radio_group, rating, resizable_split, resizable_split_collapsible, rich_palette,
    rich_text_view, scroll_area, search_input, segmented_control, select, skeleton,
    skeleton_shimmer, slider, slider_with_format, spinner, spinner_animated, stat_card, switch,
    syntax_palette_for_theme, tab_bar, tab_bar_with_context, tabs, text_area, toast_banner,
    toast_layer, tool_button, tool_button_reactive, tool_button_toggle, tree_view, tree_view_flat,
    tree_view_flat_with_context, tree_view_with_context, with_hover_card, with_tooltip,
    with_tooltip_config, with_tooltip_reactive, with_tooltip_shortcut,
};
pub use icons::{
    Icon, IconRegistry, SvgCmd, SvgIcon, SvgLayer, icon, icon_by_name, icon_colored, icon_for_file,
    icon_muted, icon_reactive, paint_svg_icon, parse_svg_path,
};
pub use skin::{SurfaceRecipe, SurfaceRole, ThemeTokenOverrides, UiSkin, bind_skin_surface};
pub use theme::{Theme, ThemeMode, ThemeTokens};
pub use widgets::{WidgetOverrideFn, WidgetRegistry, WidgetSlotProps};
