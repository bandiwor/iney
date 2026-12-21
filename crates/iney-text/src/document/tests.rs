use super::*;

#[test]
fn multi_cursor_editing_undo_redo_and_incremental_shaping() {
    let mut doc = CodeDocument::new("let alpha = 1;\nlet beta = 2;\nlet gamma = 3;");
    assert_eq!(doc.line_count(), 3);
    assert_eq!(doc.line_str(1), Some("let beta = 2;"));
    assert_eq!(doc.byte_to_line_col(doc.line_col_to_byte(2, 4)), (2, 4));

    // Place 3 simultaneous cursors right after `let ` on all 3 lines!
    doc.set_cursor(4);
    doc.add_cursor_at_line_col(1, 4);
    doc.add_cursor_at_line_col(2, 4);
    assert_eq!(doc.cursors().len(), 3);

    doc.insert_all("mut ");
    assert_eq!(
        doc.text(),
        "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
    );

    // Atomic backspace across all 3 cursors removes the space after `mut`.
    doc.backspace_all();
    assert_eq!(
        doc.text(),
        "let mutalpha = 1;\nlet mutbeta = 2;\nlet mutgamma = 3;"
    );

    // Atomic undo restores both edits cleanly!
    assert!(doc.undo());
    assert_eq!(
        doc.text(),
        "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
    );
    assert!(doc.undo());
    assert_eq!(doc.text(), "let alpha = 1;\nlet beta = 2;\nlet gamma = 3;");
    assert!(doc.redo());
    assert_eq!(
        doc.text(),
        "let mut alpha = 1;\nlet mut beta = 2;\nlet mut gamma = 3;"
    );

    // Incremental shaping shapes visible lines once, then reuses cache on unchanged lines!
    let mut engine = TextEngine::new();
    let style = TextStyle::default();
    assert_eq!(
        doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
        3
    );
    assert_eq!(
        doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
        0
    );

    // Mutating ONLY line 2 keeps lines 0 & 1 cached and re-shapes ONLY line 2!
    let _ = doc.take_dirty_lines();
    doc.set_cursor(doc.line_col_to_byte(2, 0));
    doc.insert_all("// ");
    assert_eq!(doc.take_dirty_lines(), Some(2..3));
    assert_eq!(
        doc.shape_visible_lines(&mut engine, &style, Some(400.0), 1.0, 0..3),
        1
    );

    // Zooming / changing DPI scale invalidates the shaped line cache cleanly.
    assert_eq!(
        doc.shape_visible_lines(&mut engine, &style, Some(400.0), 2.0, 0..3),
        3
    );
}

#[test]
fn syntax_highlighting_and_diagnostics_work_for_rust_and_iney() {
    let rust_spans = highlight_rust_line("pub fn draw(n: u32) { println!(\"hi\"); // ok", 0);
    assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Keyword));
    assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Macro));
    assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::String));
    assert!(rust_spans.iter().any(|s| s.kind == SyntaxKind::Comment));

    let iney_tag = highlight_iney_line("  button \"Save\"", 0);
    assert!(iney_tag.iter().any(|s| s.kind == SyntaxKind::Tag));
    assert!(iney_tag.iter().any(|s| s.kind == SyntaxKind::String));

    let iney_prop = highlight_iney_line("    p: 16px", 0);
    assert!(iney_prop.iter().any(|s| s.kind == SyntaxKind::Property));
    assert!(iney_prop.iter().any(|s| s.kind == SyntaxKind::Number));

    let mut doc = CodeDocument::new("col\n  unknown_prop: 12\n");
    doc.set_diagnostics(vec![Diagnostic {
        range: 6..18,
        severity: DiagnosticSeverity::Error,
        message: String::from("unknown property"),
    }]);
    assert_eq!(doc.diagnostics_for_line(0).len(), 0);
    assert_eq!(doc.diagnostics_for_line(1).len(), 1);
}

#[test]
fn ide_navigation_ctrl_d_indent_comment_and_find_replace() {
    let mut doc = CodeDocument::new("fn main() {\n    let foo = 1;\n    let bar = foo + foo;\n}");
    // Jump to `foo` on line 1 (`col = 8`), select word & add next 2 occurrences with Ctrl+D!
    let foo_pos = doc.line_col_to_byte(1, 8);
    doc.set_cursor(foo_pos);
    assert!(doc.add_cursor_next_occurrence()); // selects first `foo`
    assert_eq!(doc.selected_text(), "foo");
    assert!(doc.add_cursor_next_occurrence()); // adds second `foo`
    assert!(doc.add_cursor_next_occurrence()); // adds third `foo`
    assert_eq!(doc.cursors().len(), 3);

    doc.insert_all("value");
    assert!(doc.text().contains("let value = 1;"));
    assert!(doc.text().contains("let bar = value + value;"));

    // Toggle line comment on line 1 & undo cleanly.
    doc.set_cursor(doc.line_col_to_byte(1, 4));
    doc.toggle_line_comment("//");
    assert_eq!(doc.line_str(1), Some("    // let value = 1;"));
    doc.toggle_line_comment("//");
    assert_eq!(doc.line_str(1), Some("    let value = 1;"));

    // Case-insensitive search & replace_all.
    let hits = doc.find_all("VALUE", false);
    assert_eq!(hits.len(), 3);
    assert_eq!(doc.replace_all("value", "num", true), 3);
    assert!(doc.text().contains("let bar = num + num;"));

    // Auto-indent after `{`
    let brace_end = doc.line_range(0).unwrap().end;
    doc.set_cursor(brace_end);
    doc.insert_newline_auto_indent();
    assert_eq!(doc.line_str(1), Some("    "));

    // JSON & TOML highlighters + line_to_rich_text
    let json_spans = highlight_json_line("  \"theme\": \"dark\", \"size\": 14", 0);
    assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::Property));
    assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::String));
    assert!(json_spans.iter().any(|s| s.kind == SyntaxKind::Number));

    let toml_spans = highlight_toml_line("edition = \"2024\" # latest", 0);
    assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::Property));
    assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::String));
    assert!(toml_spans.iter().any(|s| s.kind == SyntaxKind::Comment));

    let palette = SyntaxPalette::dark();
    let sel_range = 0..3;
    let search_range = 7..11;
    let rich = line_to_rich_text(
        "pub fn test() {}",
        SyntaxLanguage::Rust,
        &palette,
        std::slice::from_ref(&sel_range),
        std::slice::from_ref(&search_range),
        Some(&search_range),
        &[(7..11, DiagnosticSeverity::Warning)],
    );
    assert!(rich.spans.iter().any(|s| s.bg_color().is_some()));
    assert!(rich.spans.iter().any(|s| s.underline_color().is_some()));
}

#[test]
fn edge_cases_backspace_line_merge_ctrl_d_wrap_unicode_find_and_toml_hex() {
    // 1. Backspacing across a newline at column 0 marks the preceding merged line dirty.
    let mut doc = CodeDocument::new("aaa\nbbb\nccc");
    let _ = doc.take_dirty_lines();
    doc.set_cursor(doc.line_col_to_byte(2, 0));
    doc.backspace_all();
    assert_eq!(doc.text(), "aaa\nbbbccc");
    assert_eq!(doc.take_dirty_lines(), Some(1..2));

    // 2. Ctrl+D starting on the last occurrence wraps around and still selects middle occurrences.
    let mut wrap_doc = CodeDocument::new("foo bar foo baz foo");
    wrap_doc.set_cursor(16);
    assert!(wrap_doc.add_cursor_next_occurrence()); // 16..19
    assert!(wrap_doc.add_cursor_next_occurrence()); // wraps to 0..3
    assert!(wrap_doc.add_cursor_next_occurrence()); // skips 0..3, selects 8..11
    assert!(!wrap_doc.add_cursor_next_occurrence()); // all 3 already selected
    assert_eq!(wrap_doc.cursors().len(), 3);

    // 3. Case-insensitive search does not return a truncated match across multi-char lowercase `İ`.
    let uni_doc = CodeDocument::new("a\u{0130} ai");
    let hits = uni_doc.find_all("ai", false);
    assert_eq!(hits.len(), 1);
    assert_eq!(&uni_doc.text()[hits[0].clone()], "ai");

    // 4. TOML highlighter ignores `#` inside string literals while highlighting trailing comments.
    let toml_line = "accent = \"#ff00aa\" # brand";
    let spans = highlight_toml_line(toml_line, 0);
    let str_span = spans
        .iter()
        .find(|s| s.kind == SyntaxKind::String)
        .expect("string span");
    assert_eq!(&toml_line[str_span.range.clone()], "\"#ff00aa\"");
    let cmt_span = spans
        .iter()
        .find(|s| s.kind == SyntaxKind::Comment)
        .expect("comment span");
    assert_eq!(&toml_line[cmt_span.range.clone()], "# brand");
}

#[test]
fn compact_rich_span_delta_undo_redo_all_ops_ascii_utf8_search_and_first_token_kind() {
    assert_eq!(std::mem::size_of::<crate::RichSpan>(), 48);

    // 1. Delta-compressed Undo/Redo must round-trip bit-for-bit across EVERY editing operation
    // on a UTF-8 buffer containing Cyrillic and em-dashes.
    let initial =
        "/// Заголовок — test\nfn demo() {\n    let alpha = 1;\n    let alpha_two = alpha;\n}\n";
    let mut doc = CodeDocument::new(initial);
    let mut history = vec![initial.to_owned()];

    // Single-cursor insert
    doc.set_cursor(doc.line_col_to_byte(2, 4));
    doc.insert_all("/*ok*/ ");
    history.push(doc.text().to_owned());

    // Auto-indent newline
    doc.set_cursor(doc.line_range(1).unwrap().end);
    doc.insert_newline_auto_indent();
    history.push(doc.text().to_owned());

    // Multi-line indent + outdent
    doc.set_selection(doc.line_col_to_byte(2, 0), doc.line_col_to_byte(4, 10));
    doc.indent_lines(4);
    history.push(doc.text().to_owned());
    doc.outdent_lines(4);
    history.push(doc.text().to_owned());

    // Toggle line comment on/off
    doc.toggle_line_comment("//");
    history.push(doc.text().to_owned());
    doc.toggle_line_comment("//");
    history.push(doc.text().to_owned());

    // Duplicate lines
    doc.set_cursor(doc.line_col_to_byte(3, 2));
    doc.duplicate_lines();
    history.push(doc.text().to_owned());

    // Replace all (ASCII case-insensitive on UTF-8 buffer with Cyrillic & em-dash!)
    let hits = doc.find_all("ALPHA", false);
    assert!(hits.len() >= 3);
    assert!(doc.replace_all("ALPHA", "beta", false) >= 3);
    history.push(doc.text().to_owned());

    // Backspace & delete
    doc.set_cursor(doc.line_col_to_byte(3, 6));
    doc.backspace_all();
    history.push(doc.text().to_owned());
    doc.delete_all();
    history.push(doc.text().to_owned());

    // Undo ALL steps back to exact initial text, verifying every intermediate snapshot!
    for expected in history.iter().rev().skip(1) {
        assert!(doc.undo());
        assert_eq!(doc.text(), expected.as_str());
    }
    assert!(!doc.undo());

    // Redo ALL steps back to final text, verifying every snapshot again!
    for expected in history.iter().skip(1) {
        assert!(doc.redo());
        assert_eq!(doc.text(), expected.as_str());
    }
    assert!(!doc.redo());

    // 2. Zero-alloc `first_token_kind` matches leading tokens across all supported languages.
    assert_eq!(
        first_token_kind(SyntaxLanguage::Rust, "  // comment"),
        Some(SyntaxKind::Comment)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::Rust, "  pub fn main() {}"),
        Some(SyntaxKind::Keyword)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::Rust, "  println!(\"hi\");"),
        Some(SyntaxKind::Macro)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::C, "  #include <stdio.h>"),
        Some(SyntaxKind::Attribute)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::C, "  static size_t len = 0;"),
        Some(SyntaxKind::Keyword)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::C, "  uint32_t mask = 0xFF;"),
        Some(SyntaxKind::Type)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::Iney, "  gap: 8px"),
        Some(SyntaxKind::Property)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::Json, "  \"key\": 1"),
        Some(SyntaxKind::Property)
    );
    assert_eq!(
        first_token_kind(SyntaxLanguage::Toml, "[package]"),
        Some(SyntaxKind::Type)
    );
}

#[test]
fn grouped_undo_redo_coalesces_words_punctuation_backspace_delete_and_multicursor() {
    // 1. Typing character-by-character coalesces into logical word/token chunks (like VS Code).
    let mut doc = CodeDocument::new("");
    for ch in "let count = 42;".chars() {
        let mut buf = [0_u8; 4];
        doc.insert_all(ch.encode_utf8(&mut buf));
    }
    assert_eq!(doc.text(), "let count = 42;");

    // Undo steps back one word/operator chunk at a time instead of one character!
    assert!(doc.undo());
    assert_eq!(doc.text(), "let count = 42");
    assert!(doc.undo());
    assert_eq!(doc.text(), "let count = ");
    assert!(doc.undo());
    assert_eq!(doc.text(), "let count ");
    assert!(doc.undo());
    assert_eq!(doc.text(), "let ");
    assert!(doc.undo());
    assert_eq!(doc.text(), "");
    assert!(!doc.undo());

    // Redo replays every grouped chunk cleanly back to full text.
    let expected_redo = [
        "let ",
        "let count ",
        "let count = ",
        "let count = 42",
        "let count = 42;",
    ];
    for expected in expected_redo {
        assert!(doc.redo());
        assert_eq!(doc.text(), expected);
    }
    assert!(!doc.redo());

    // 2. Explicit break_undo_group() (e.g. save checkpoint) splits otherwise-contiguous words.
    let mut doc_break = CodeDocument::new("");
    for ch in "abc".chars() {
        let mut buf = [0_u8; 4];
        doc_break.insert_all(ch.encode_utf8(&mut buf));
    }
    doc_break.break_undo_group();
    for ch in "def".chars() {
        let mut buf = [0_u8; 4];
        doc_break.insert_all(ch.encode_utf8(&mut buf));
    }
    assert_eq!(doc_break.text(), "abcdef");
    assert!(doc_break.undo());
    assert_eq!(doc_break.text(), "abc");
    assert!(doc_break.undo());
    assert_eq!(doc_break.text(), "");

    // 3. Consecutive Backspaces coalesce word+space and split when crossing into the prior word.
    let mut doc_bs = CodeDocument::new("hello foo");
    doc_bs.set_cursor(doc_bs.text().len());
    for _ in 0..9 {
        doc_bs.backspace_all();
    }
    assert_eq!(doc_bs.text(), "");
    assert!(doc_bs.undo());
    assert_eq!(doc_bs.text(), "hello");
    assert!(doc_bs.undo());
    assert_eq!(doc_bs.text(), "hello foo");
    assert!(!doc_bs.undo());
    assert!(doc_bs.redo());
    assert_eq!(doc_bs.text(), "hello");
    assert!(doc_bs.redo());
    assert_eq!(doc_bs.text(), "");

    // 4. Consecutive forward Deletes coalesce word+space cleanly.
    let mut doc_del = CodeDocument::new("alpha beta");
    doc_del.set_cursor(0);
    for _ in 0..10 {
        doc_del.delete_all();
    }
    assert_eq!(doc_del.text(), "");
    assert!(doc_del.undo());
    assert_eq!(doc_del.text(), "beta");
    assert!(doc_del.undo());
    assert_eq!(doc_del.text(), "alpha beta");
    assert!(doc_del.redo());
    assert_eq!(doc_del.text(), "beta");
    assert!(doc_del.redo());
    assert_eq!(doc_del.text(), "");

    // 5. Multi-cursor single-char typing, Backspace, and Delete all coalesce & roundtrip cleanly!
    let mut mc = CodeDocument::new("fn a()\nfn b()");
    mc.set_cursor(4); // right after `a`
    mc.add_cursor(Cursor::caret(11)); // right after `b`
    for ch in "_val".chars() {
        let mut buf = [0_u8; 4];
        mc.insert_all(ch.encode_utf8(&mut buf));
    }
    assert_eq!(mc.text(), "fn a_val()\nfn b_val()");
    assert!(mc.undo());
    assert_eq!(mc.text(), "fn a()\nfn b()");
    assert!(mc.redo());
    assert_eq!(mc.text(), "fn a_val()\nfn b_val()");

    // Multi-cursor Backspace 4 chars (`_val`) coalesces into 1 undo step!
    for _ in 0..4 {
        mc.backspace_all();
    }
    assert_eq!(mc.text(), "fn a()\nfn b()");
    assert!(mc.undo());
    assert_eq!(mc.text(), "fn a_val()\nfn b_val()");
    assert!(mc.redo());
    assert_eq!(mc.text(), "fn a()\nfn b()");
}

#[test]
fn smart_indent_backspace_dedents_code_languages_only_and_preserves_midline_spaces() {
    // 1. Language gating: code/config languages use smart soft-tab Backspace; Plain text does not.
    assert!(SyntaxLanguage::Rust.uses_smart_indent_backspace());
    assert!(SyntaxLanguage::C.uses_smart_indent_backspace());
    assert!(SyntaxLanguage::Iney.uses_smart_indent_backspace());
    assert!(SyntaxLanguage::Json.uses_smart_indent_backspace());
    assert!(SyntaxLanguage::Toml.uses_smart_indent_backspace());
    assert!(!SyntaxLanguage::Plain.uses_smart_indent_backspace());

    // 2. Leading spaces snap cleanly back to previous 4-space tab stops (8 -> 4 -> 0; 6 -> 4 -> 0).
    let mut doc = CodeDocument::new("        let a = 1;\n      let b = 2;\n  let c = 3;");
    doc.set_cursor(8); // after 8 leading spaces on line 0
    doc.backspace_indent_aware(4);
    assert_eq!(doc.line_str(0), Some("    let a = 1;"));
    doc.backspace_indent_aware(4);
    assert_eq!(doc.line_str(0), Some("let a = 1;"));
    // Each smart dedent is a distinct clean undo step.
    assert!(doc.undo());
    assert_eq!(doc.line_str(0), Some("    let a = 1;"));
    assert!(doc.undo());
    assert_eq!(doc.line_str(0), Some("        let a = 1;"));

    // 6 spaces snaps to 4 spaces (removes 2), then next Backspace removes 4 -> 0.
    let line1_col6 = doc.line_col_to_byte(1, 6);
    doc.set_cursor(line1_col6);
    doc.backspace_indent_aware(4);
    assert_eq!(doc.line_str(1), Some("    let b = 2;"));
    doc.backspace_indent_aware(4);
    assert_eq!(doc.line_str(1), Some("let b = 2;"));

    // 2 spaces snaps to 0.
    let line2_col2 = doc.line_col_to_byte(2, 2);
    doc.set_cursor(line2_col2);
    doc.backspace_indent_aware(4);
    assert_eq!(doc.line_str(2), Some("let c = 3;"));

    // 3. Mid-line spaces NEVER eat multiple spaces (only removes 1 space!).
    let mut mid = CodeDocument::new("let x =     1;");
    mid.set_cursor(12); // after 5 mid-line spaces
    mid.backspace_indent_aware(4);
    assert_eq!(mid.text(), "let x =    1;");

    // 4. Leading tab deletes just 1 tab, and column 0 merges with previous line.
    let mut tab_doc = CodeDocument::new("a\n\t    b");
    tab_doc.set_cursor(3); // right after `\t`
    tab_doc.backspace_indent_aware(4);
    assert_eq!(tab_doc.text(), "a\n    b");
    tab_doc.set_cursor(2); // column 0 of line 1
    tab_doc.backspace_indent_aware(4);
    assert_eq!(tab_doc.text(), "a    b");

    // 5. Multi-cursor: leading-indent cursor dedents 4 spaces while mid-line cursor deletes 1 char.
    let mut mc = CodeDocument::new("        fn a()\nlet x =     1;");
    mc.set_cursor(8); // 8 leading spaces on line 0
    let l1_c12 = mc.line_col_to_byte(1, 12);
    mc.add_cursor(Cursor::caret(l1_c12)); // mid-line spaces on line 1
    mc.backspace_indent_aware(4);
    assert_eq!(mc.text(), "    fn a()\nlet x =    1;");
    assert!(mc.undo());
    assert_eq!(mc.text(), "        fn a()\nlet x =     1;");
}

#[test]
fn c_and_h_syntax_highlighting_covers_preprocessor_keywords_types_literals_and_comments() {
    use super::highlight::{C_KEYWORDS, C_STD_TYPES};

    // Binary search tables MUST stay strictly sorted in ASCII order.
    assert!(C_KEYWORDS.windows(2).all(|w| w[0] < w[1]));
    assert!(C_STD_TYPES.windows(2).all(|w| w[0] < w[1]));

    assert_eq!(SyntaxLanguage::from_path("src/main.c"), SyntaxLanguage::C);
    assert_eq!(
        SyntaxLanguage::from_path("include/api.h"),
        SyntaxLanguage::C
    );
    assert_eq!(SyntaxLanguage::from_extension(".H"), SyntaxLanguage::C);
    assert_eq!(SyntaxLanguage::C.label(), "C");
    assert_eq!(SyntaxLanguage::C.comment_prefix(), "//");

    let inc = highlight_line(SyntaxLanguage::C, "#include <stdio.h> /* header */", 0);
    assert_eq!(
        inc.iter().map(|s| s.kind).collect::<Vec<_>>(),
        vec![
            SyntaxKind::Attribute,
            SyntaxKind::String,
            SyntaxKind::Comment
        ]
    );

    let def = highlight_line(SyntaxLanguage::C, "#define MAX_LEN 0x400u // cap", 0);
    assert_eq!(
        def.iter().map(|s| s.kind).collect::<Vec<_>>(),
        vec![
            SyntaxKind::Attribute,
            SyntaxKind::Macro,
            SyntaxKind::Number,
            SyntaxKind::Comment,
        ]
    );

    let line = "static size_t render(const char *s, my_ctx_t *ctx) { printf(\"%s\\n\", s); return '\\0'; }";
    let spans = highlight_line(SyntaxLanguage::C, line, 0);
    let tokens: Vec<(&str, SyntaxKind)> = spans
        .iter()
        .map(|s| (&line[s.range.clone()], s.kind))
        .collect();
    assert!(tokens.contains(&("static", SyntaxKind::Keyword)));
    assert!(tokens.contains(&("size_t", SyntaxKind::Type)));
    assert!(tokens.contains(&("render", SyntaxKind::Tag)));
    assert!(tokens.contains(&("const", SyntaxKind::Keyword)));
    assert!(tokens.contains(&("char", SyntaxKind::Keyword)));
    assert!(tokens.contains(&("my_ctx_t", SyntaxKind::Type)));
    assert!(tokens.contains(&("printf", SyntaxKind::Tag)));
    assert!(tokens.contains(&("\"%s\\n\"", SyntaxKind::String)));
    assert!(tokens.contains(&("return", SyntaxKind::Keyword)));
    assert!(tokens.contains(&("'\\0'", SyntaxKind::String)));
}
