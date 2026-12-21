//! Bottom IDE status bar compiled from `ui/status_bar.iney` using reusable `StatusCounter`.

use iney::prelude::*;

use crate::components::StatusCounter;
use crate::workspace::{BottomTab, Workspace};

pub fn build_status_bar(ctx: &AppContext) -> View {
    include_ui!("../../ui/status_bar.iney")
}
