//! Ready-to-use component catalog translating Modern Web Guidance UX patterns
//! into fast, accessible, reactive Rust UI primitives.

pub mod buttons;
pub mod extras;
pub mod feedback;
pub mod file_dialog;
pub mod forms;
pub mod navigation;
pub mod overlays;

pub use buttons::{ButtonSize, ButtonVariant, badge, button, icon_button};
pub use extras::{
    AvatarStatus, CommandItem, alert_banner, avatar, breadcrumb, chip, command_palette, divider,
    kbd, number_stepper, pagination, rating, search_input, segmented_control, stat_card,
};
pub use feedback::{
    ToastItem, ToastTone, progress, progress_ring, scroll_area, skeleton, skeleton_shimmer,
    spinner, spinner_animated, toast_banner, toast_layer,
};
pub use file_dialog::{
    FileDialogConfig, FileDialogResult, FileDialogState, FileEntry, FileFilter, FilePredicate,
    FileSelectionMode, FileSortKey, QuickPlace, SortOrder, file_dialog, glob_matches,
};
pub use forms::{checkbox, field_input, radio_group, select, slider, switch, text_area};
pub use navigation::{accordion_item, adaptive_split, card, navigation_drawer, tabs};
pub use overlays::{MenuEntry, anchored_popover, dialog, menu, with_hover_card, with_tooltip};
