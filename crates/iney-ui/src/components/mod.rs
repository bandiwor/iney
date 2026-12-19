//! Ready-to-use component catalog translating Modern Web Guidance UX patterns
//! into fast, accessible, reactive Rust UI primitives.

pub mod buttons;
pub mod feedback;
pub mod forms;
pub mod navigation;
pub mod overlays;

pub use buttons::{ButtonSize, ButtonVariant, badge, button, icon_button};
pub use feedback::{
    ToastItem, ToastTone, progress, progress_ring, scroll_area, skeleton, spinner, toast_banner,
    toast_layer,
};
pub use forms::{checkbox, field_input, radio_group, select, slider, switch, text_area};
pub use navigation::{accordion_item, adaptive_split, card, navigation_drawer, tabs};
pub use overlays::{MenuEntry, anchored_popover, dialog, menu, with_hover_card, with_tooltip};
