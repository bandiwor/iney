//! Direct zero-dependency Vulkan 1.3+ C ABI bindings & dynamic `dlopen("libvulkan.so.1")` loader.

#![allow(
    dead_code,
    non_camel_case_types,
    clippy::too_many_arguments,
    clippy::struct_field_names,
    clippy::wildcard_imports
)]

mod loader;
mod types;

pub use loader::*;
pub use types::*;
