//! Curated, conflict-free prelude for `iney` applications.
//!
//! `use iney::prelude::*;` imports the core reactive, layout, math, component, and application
//! types along with whichever optional subsystems (`ui`, `dsl`, `router`, `i18n`, `storage`) are
//! enabled in `Cargo.toml`.

pub use crate::app::{
    App, AppContext, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, PerfTelemetry, Shell,
    WindowConfig, WindowHandle, WindowId, WindowKind, WindowManager,
};

pub use iney_core::headless::{
    Disclosure, FieldValidation, NavOrientation, RovingAction, RovingNav, SelectionKind,
    SelectionState,
};
pub use iney_core::{
    A11yAction, A11yTree, Align, AnchorPlacement, Brush, CanvasContext, Component, DisplayMode,
    DockNode, DockTab, DockTree, DropZone, FocusHandle, GridTrack, ImageFrame, IntoReactive,
    Justify, KeyContext, KeyEvent, Length, LineCap, NodeId, Overflow, PaneId, PointerDownEvent,
    Role, Scene, SplitAxis, SplitId, StrokeStyle, VectorPath, View, WheelEvent, canvas, col,
    context_provider, dynamic_view, dynamic_view_eq, grid, image_canvas, modal_dialog, popover,
    render_component, rich_text, row, scoped_view, scroll_x, scroll_y, stack, text, text_input,
    text_reactive, virtual_list,
};

pub use iney_math::{Color, Corners, Edges, Point, Rect, Size, Transform2D, Vec2};
pub use iney_platform::{ColorScheme, CursorShape, Key, Modifiers, SystemPreferences};
pub use iney_reactive::{
    ActionState, AsyncAction, Memo, ReadSignal, Resource, ResourceState, ScopeId, Signal, batch,
    create_async_action, create_effect, create_memo, create_resource, create_scope, create_signal,
    current_scope, dispose_scope, on_cleanup, provide_context, try_use_context, untrack,
    use_context, watch, with_scope,
};
pub use iney_text::{
    CodeDocument, Cursor, Diagnostic, DiagnosticSeverity, MoveDir, SyntaxKind, SyntaxLanguage,
    SyntaxPalette,
};

#[cfg(feature = "ui")]
pub use crate::app::ToastController;
#[cfg(feature = "ui")]
pub use iney_ui::{
    ButtonSize, ButtonVariant, CodeEditorConfig, CodeEditorContextHandler, CodeEditorState,
    CommandItem, CommandPaletteLabels, CompletionEdit, CompletionItem, CompletionKind,
    CompletionPopupState, CompletionTrigger, ContextMenuItem, ContextMenuState, FileDialogConfig,
    FileDialogResult, FileFilter, FileSelectionMode, HoverPopupState, Icon, IconRegistry,
    SplitConfig, SplitOrientation, SurfaceRecipe, SurfaceRole, SvgIcon, TabContextHandler,
    TabDetachHandler, TabItem, Theme, ThemeMode, ThemeTokenOverrides, ThemeTokens, ToastItem,
    ToastTone, TooltipConfig, TreeContextHandler, TreeNode, TreeViewState, UiSkin, VimHostAction,
    VimMode, VimPaneDir, WidgetRegistry, WidgetSlotProps, badge, bind_skin_surface, breadcrumb,
    button, card, checkbox, chip, code_editor, code_editor_with_context, command_palette,
    command_palette_dynamic, command_palette_dynamic_localized, command_palette_with_query,
    context_menu, divider, file_dialog, icon, icon_button, icon_by_name, icon_colored,
    icon_for_file, icon_muted, icon_reactive, kbd, progress, resizable_split,
    resizable_split_collapsible, search_input, slider, switch, syntax_palette_for_theme, tab_bar,
    tab_bar_with_context, titlebar, tool_button, tool_button_reactive, tool_button_toggle,
    tree_view, tree_view_flat, tree_view_flat_with_context, tree_view_with_context,
    with_hover_card, with_tooltip, with_tooltip_config, with_tooltip_reactive,
    with_tooltip_shortcut,
};

#[cfg(all(feature = "dsl", feature = "i18n"))]
pub use crate::include_locales;
#[cfg(feature = "dsl")]
pub use crate::{component, include_component, include_ui, ui};

#[cfg(feature = "router")]
pub use iney_router::{
    DeepLinkPolicy, NavDirection, NavOutcome, RouteLocation, RoutePanel, Router, RouterSnapshot,
    TransitionKind, TransitionSpec, TypedRoute, TypedRouter, router_outlet, router_outlet_dynamic,
};

#[cfg(feature = "i18n")]
pub use crate::app::t;
#[cfg(feature = "i18n")]
pub use iney_i18n::{
    ArgValue, Args, Catalog, I18n, LocaleId, ScopedI18n, TextDirection, i18n_args,
};

#[cfg(feature = "storage")]
pub use iney_storage::{AppDirs, DiskCache, KvStore, persisted_signal};

#[cfg(feature = "db")]
pub use iney_db::{
    Database, DbConfig, DbError, DbResult, DbRow, DeleteQuery, FromRow, Fts5Table, FtsHit,
    InsertQuery, LiveQuery, Migration, OrderDir, SelectQuery, SqlValue, UpdateQuery, sql_params,
};

#[cfg(feature = "plugins")]
pub use iney_plugins::{
    ActionDispatcher, CommandContribution, ContextMenuContribution, ContextMenuTarget,
    LocaleContribution, LspClient, LspCodeAction, LspCompletionItem, LspDiagnostic, LspManager,
    LspServerSpec, LspStatus, LspWorkspaceEdit, PluginCategory, PluginInfo, PluginManager,
    PluginManifest, PluginPermissions, PluginSource, PluginStateStore, PluginValue, RhaiScript,
    RuntimeTemplate, ScriptContext, ScriptDiagnostic, ScriptEffects, ScriptToast, SettingKind,
    SettingSchema, SidebarPanelContribution, StarterTemplate, StatusItemContribution,
    WidgetOverrideContribution,
};
