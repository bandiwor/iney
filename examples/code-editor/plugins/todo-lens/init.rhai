// Pure-Rust Rhai plugin driving a live runtime .iney sidebar panel and status bar badge.
fn on_load(ctx) {
    state_set("summary", "Click Scan to inspect active file");
    state_set("status_text", "TODO: 0");
    state_set("todos", []);
}

fn scan_buffer(ctx) {
    let text = if "active_text" in ctx { ctx.active_text } else { "" };
    let file = if "active_file" in ctx { ctx.active_file } else { "" };
    let found = [];
    let line_num = 1;
    for raw in text.split("\n") {
        let trimmed = raw;
        trimmed.trim();
        let tag = "";
        if trimmed.contains("FIXME") {
            tag = "FIXME";
        } else if trimmed.contains("TODO") {
            tag = "TODO";
        } else if trimmed.contains("NOTE") {
            tag = "NOTE";
        }
        if tag != "" {
            found.push(#{
                tag: tag,
                line: line_num,
                file: file,
                preview: trimmed
            });
        }
        line_num += 1;
    }
    let count = found.len();
    state_set("todos", found);
    state_set("status_text", "TODO: " + count);
    if count == 0 {
        state_set("summary", "No TODO / FIXME / NOTE markers found");
    } else {
        state_set("summary", "Found " + count + " marker(s) in active buffer");
    }
    toast_info("TODO Lens scanned active file: " + count + " marker(s)");
}

fn insert_todo(ctx) {
    let tag = setting_get("tag_prefix");
    if type_of(tag) != "string" || tag == "" {
        tag = "TODO";
    }
    insert_editor_text("// " + tag + ": ");
    toast_info("Inserted " + tag + " marker");
}

fn on_action(action, arg, ctx) {
    if action == "scan" {
        scan_buffer(ctx);
    } else if action == "insert" {
        insert_todo(ctx);
    } else if action == "jump" {
        let file = if "active_file" in ctx { ctx.active_file } else { "" };
        if file != "" && arg != "" {
            let ln = parse_int(arg);
            open_file(file, ln);
        }
    }
}
