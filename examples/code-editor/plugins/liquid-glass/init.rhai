// Pure-Rust Rhai script for Liquid Glass UI skin.
fn on_load(ctx) {
    let preset = setting_get("blur_intensity");
    if type_of(preset) == "string" {
        state_set("pill", "Glass · " + preset);
    } else {
        state_set("pill", "Liquid Glass");
    }
}

fn on_inspect(ctx) {
    let preset = setting_get("blur_intensity");
    toast_info("Liquid Glass active (Vulkan Dual-Kawase blur · " + preset + ")");
}
