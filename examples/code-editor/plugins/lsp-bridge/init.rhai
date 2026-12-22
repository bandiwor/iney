// Optional Rhai lifecycle hooks for configuring stdio LSP servers.
fn on_load(ctx) {
    log("LSP Bridge loaded: iney-lsp, rust-analyzer, clangd, pyright");
}

fn on_lsp_info(ctx) {
    toast_info("LSP Bridge active: iney-lsp (.iney), rust-analyzer (.rs), clangd (.c/.h), pyright (.py)");
}
