//! Ready-to-use component catalog translating Modern Web Guidance UX patterns
//! into fast, accessible, reactive Rust UI primitives.

pub mod buttons;
pub mod code_editor;
pub mod context_menu;
pub mod data_table;
pub mod dnd;
pub mod extras;
pub mod feedback;
pub mod file_dialog;
pub mod forms;
pub mod markdown;
pub mod navigation;
pub mod overlays;
pub mod split;
pub mod tab_bar;
pub mod tree_view;

pub use buttons::{
    ButtonSize, ButtonVariant, action_button, async_button, badge, button, icon_button,
    tool_button, tool_button_reactive, tool_button_toggle,
};
pub use code_editor::{
    AutoClosePairsPlugin, CodeEditorConfig, CodeEditorContextHandler, CodeEditorPlugin,
    CodeEditorState, CompletionEdit, CompletionItem, CompletionKind, CompletionPopupState,
    CompletionTrigger, DEFAULT_EDITOR_FONT_SIZE, EDITOR_FONT_ZOOM_STEP, HoverPopupState,
    MAX_EDITOR_FONT_SIZE, MIN_EDITOR_FONT_SIZE, PluginAction, VimHostAction, VimMode, VimPaneDir,
    code_editor, code_editor_with_context, syntax_palette_for_theme,
};
pub use context_menu::{ContextMenuItem, ContextMenuState, context_menu};
pub use data_table::{ColumnSort, DataTableState, TableColumn, data_table, data_table_async};
pub use dnd::file_drop_zone;
pub use extras::{
    AvatarStatus, CommandItem, CommandPaletteLabels, alert_banner, avatar, breadcrumb, chip,
    command_palette, command_palette_dynamic, command_palette_dynamic_localized,
    command_palette_with_query, divider, kbd, number_stepper, pagination, rating, search_input,
    segmented_control, stat_card,
};
pub use feedback::{
    ToastItem, ToastTone, progress, progress_ring, scroll_area, skeleton, skeleton_shimmer,
    spinner, spinner_animated, toast_banner, toast_layer,
};
pub use file_dialog::{
    FileDialogConfig, FileDialogResult, FileDialogState, FileEntry, FileFilter, FilePredicate,
    FileSelectionMode, FileSortKey, QuickPlace, SortOrder, file_dialog, glob_matches,
};
pub use forms::{
    checkbox, field_input, radio_group, select, slider, slider_with_format, switch, text_area,
};
pub use markdown::{markdown_view, markdown_view_with_limits, rich_palette, rich_text_view};
pub use navigation::{accordion_item, adaptive_split, card, navigation_drawer, tabs};
pub use overlays::{
    MenuEntry, TooltipConfig, anchored_popover, confirm_dialog_async, dialog, menu,
    with_hover_card, with_tooltip, with_tooltip_config, with_tooltip_reactive,
    with_tooltip_shortcut,
};
pub use split::{SplitConfig, SplitOrientation, resizable_split, resizable_split_collapsible};
pub use tab_bar::{TabContextHandler, TabDetachHandler, TabItem, tab_bar, tab_bar_with_context};
pub use tree_view::{
    FlatTreeRow, TreeContextHandler, TreeDropHandler, TreeNode, TreeViewState, tree_view,
    tree_view_flat, tree_view_flat_with_context, tree_view_with_context,
};
