//! Reusable custom UI components compiled directly from `ui/components.iney` into zero-cost
//! static `Component` builders (`ActivityBtn`, `PanelTab`, `StatusCounter`, `PanelHeader`,
//! `QuickOpenPill`).

use iney::prelude::*;

use crate::workspace::{BottomTab, SidebarMode, Workspace};

include_component!("../ui/components.iney");
