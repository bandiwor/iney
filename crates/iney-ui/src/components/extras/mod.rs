//! Extended rich UI components: segmented controls, filter chips, search inputs, number steppers,
//! avatars with status badges, inline alert callouts, breadcrumbs, pagination, star ratings,
//! stat cards, dividers, keyboard keycaps, and a top-layer `Ctrl+K` command palette.

mod command_palette;
mod controls;
mod display;

pub use command_palette::{
    CommandItem, CommandPaletteLabels, command_palette, command_palette_dynamic,
    command_palette_dynamic_localized, command_palette_with_query,
};
pub use controls::{chip, number_stepper, pagination, rating, search_input, segmented_control};
pub use display::{AvatarStatus, alert_banner, avatar, breadcrumb, divider, kbd, stat_card};
