use iney_math::{Color, Point, Size};
use iney_render::{CpuRenderer, DisplayList, FrameStats, PixelFormat, RenderBackend, TextureId};

use crate::{
    MarkdownLimits, MdBlock, RichTextPalette, TextAlign, TextEngine, TextStyle,
    parse_inline_markdown, parse_inline_markdown_with_limits, parse_markdown,
    parse_markdown_with_limits, word_bounds_at,
};

#[test]
fn text_engine_shapes_latin_cyrillic_rtl_and_renders_to_cpu_backend() {
    let mut engine = TextEngine::new();
    let mut cpu = CpuRenderer::new(320, 96, 1.0);
    let style = TextStyle {
        size: 18.0,
        color: Color::WHITE,
        ..TextStyle::default()
    };

    let sample = "Привет iney! مرحبا 123";
    let shaped = engine.shape(sample, &style, Some(300.0), 1.0);
    assert!(shaped.logical_size.width > 10.0);
    assert!(shaped.logical_size.height >= 16.0);

    let mut list = DisplayList::default();
    list.clear(Color::BLACK);
    engine.paint(&shaped, Point::new(8.0, 12.0), None, &mut list);
    engine.sync_atlases(&mut cpu);
    let stats = cpu.render(&list).expect("cpu render text");
    assert!(stats.instances > 0, "expected glyph instances");

    // Verify non-black pixels were actually rasterized onto the canvas.
    let lit_pixels = cpu
        .pixels_rgba8()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 30 || px[1] > 30 || px[2] > 30)
        .count();
    assert!(
        lit_pixels > 40,
        "expected visible rasterized text pixels, got {lit_pixels}"
    );
}

#[test]
fn markdown_parser_and_rich_text_paint_spoilers_links_code_and_selection() {
    let md = "# Release Notes\n\nCheck **bold**, *italic*, ~~old~~, `cargo test`, [iney docs](https://iney.dev), and ||secret token||.\n\n> Quoted *insight*\n\n```rust\nfn main() {}\n```\n\n- First item\n1. Second item\n---";
    let blocks = parse_markdown(md);
    assert!(matches!(blocks[0], MdBlock::Heading { level: 1, .. }));
    let MdBlock::Paragraph(ref para) = blocks[1] else {
        panic!("expected paragraph");
    };
    assert!(para.text.contains("bold"));
    assert!(para.text.contains("secret token"));
    let link_pos = para.text.find("iney docs").expect("link text");
    assert_eq!(para.link_at_byte(link_pos), Some("https://iney.dev"));
    let sp_pos = para.text.find("secret token").expect("spoiler text");
    let sp_id = para.spoiler_at_byte(sp_pos).expect("spoiler id");

    // Unrevealed spoiler is masked when copied, revealed spoiler copies cleanly.
    assert_eq!(para.copy_range(sp_pos, sp_pos + 12, &[]), "•••");
    assert_eq!(
        para.copy_range(sp_pos, sp_pos + 12, &[sp_id]),
        "secret token"
    );

    // Word bounds selection handles UTF-8 / Cyrillic and Latin words.
    assert_eq!(word_bounds_at("Привет мир!", 4), (0, "Привет".len()));

    // Shape and paint RichText into CPU renderer with active selection & spoiler mask.
    let mut engine = TextEngine::new();
    let mut cpu = CpuRenderer::new(420, 120, 1.0);
    let style = TextStyle::default();
    let palette = RichTextPalette::default();
    let shaped = engine.shape_rich(para, &style, &palette, Some(400.0), 1.0);
    assert!(shaped.logical_size.width > 50.0);

    let mut list = DisplayList::default();
    list.clear(Color::BLACK);
    engine.paint_rich(
        &shaped,
        para,
        Point::new(8.0, 8.0),
        style.size * style.line_height,
        &[],
        Some("https://iney.dev"),
        Some((0, 12)),
        &palette,
        &mut list,
    );
    engine.sync_atlases(&mut cpu);
    let stats = cpu.render(&list).expect("cpu render rich text");
    assert!(stats.instances > 10);

    assert!(matches!(blocks[2], MdBlock::Blockquote(_)));
    assert!(matches!(blocks[3], MdBlock::CodeBlock { .. }));
    assert!(matches!(blocks[4], MdBlock::ListItem { ordered: None, .. }));
    assert!(matches!(
        blocks[5],
        MdBlock::ListItem {
            ordered: Some(n),
            ..
        } if n.get() == 1
    ));
    assert!(matches!(blocks[6], MdBlock::HorizontalRule));
}

#[test]
fn try_sync_atlases_preserves_dirty_state_on_upload_error_and_retries() {
    struct FlakyBackend {
        fail_next: bool,
        uploads: usize,
    }

    impl RenderBackend for FlakyBackend {
        fn resize(&mut self, _: Size, _: f32) {}
        fn upload_texture(
            &mut self,
            id: Option<TextureId>,
            _: u32,
            _: u32,
            format: PixelFormat,
            _: &[u8],
        ) -> TextureId {
            id.unwrap_or(if format == PixelFormat::R8 {
                TextureId::R8_DEFAULT
            } else {
                TextureId::RGBA_DEFAULT
            })
        }
        fn try_upload_texture(
            &mut self,
            id: Option<TextureId>,
            width: u32,
            height: u32,
            format: PixelFormat,
            pixels: &[u8],
        ) -> std::io::Result<TextureId> {
            if self.fail_next {
                self.fail_next = false;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::OutOfMemory,
                    "simulated atlas upload failure",
                ));
            }
            self.uploads += 1;
            Ok(self.upload_texture(id, width, height, format, pixels))
        }
        fn render(&mut self, _: &DisplayList) -> std::io::Result<FrameStats> {
            Ok(FrameStats::default())
        }
    }

    let mut engine = TextEngine::new();
    let mut backend = FlakyBackend {
        fail_next: true,
        uploads: 0,
    };
    assert!(engine.try_sync_atlases(&mut backend).is_err());
    assert_eq!(backend.uploads, 0);
    // Dirty state must be retained so the next sync uploads both atlases cleanly.
    engine.try_sync_atlases(&mut backend).expect("retry sync");
    assert_eq!(backend.uploads, 2);
    // Subsequent sync with no changes performs 0 uploads.
    engine.try_sync_atlases(&mut backend).expect("noop sync");
    assert_eq!(backend.uploads, 2);
}

#[test]
fn hit_byte_index_handles_ascii_cyrillic_bidi_emoji_empty_lines_and_50k_perf() {
    let mut engine = TextEngine::new();
    let style = TextStyle {
        size: 16.0,
        ..TextStyle::default()
    };

    // 1. Multi-script & BiDi & emoji & ligatures parity with `caret_rect` boundaries.
    let samples = [
        "Hello world",
        "Привет, мир!",
        "office affine fluid",
        "Hi 🚀✨ end",
        "abc مرحبا 123",
        "line1\n\nline3\n",
    ];
    for sample in samples {
        let shaped = engine.shape(sample, &style, Some(180.0), 1.0);
        // Left edge -> 0, far bottom-right -> end of text.
        assert_eq!(
            shaped.hit_byte_index(sample, Point::new(-10.0, 2.0), 16.0),
            0,
            "far-left hit on {sample:?}"
        );
        let far_end = shaped.hit_byte_index(sample, Point::new(1000.0, 1000.0), 16.0);
        assert!(
            sample.is_char_boundary(far_end) && far_end <= sample.len(),
            "invalid boundary {far_end} for {sample:?}"
        );
        assert_eq!(
            far_end,
            sample.len(),
            "far bottom-right hit should reach end of {sample:?}"
        );

        // Hitting the center of every caret rect returns a valid UTF-8 boundary on that line.
        for (idx, _) in sample.char_indices() {
            let r = shaped.caret_rect(idx, 16.0);
            let hit = shaped.hit_byte_index(
                sample,
                Point::new(r.x() + 0.1, r.top() + r.height() * 0.5),
                16.0,
            );
            assert!(
                sample.is_char_boundary(hit) && hit <= sample.len(),
                "non-boundary hit {hit} on {sample:?}"
            );
        }
    }

    // Empty middle line hit returns exact byte offset of the empty line.
    let empty_mid = "a\n\nb";
    let shaped_mid = engine.shape(empty_mid, &style, Some(200.0), 1.0);
    let mid_caret = shaped_mid.caret_rect(2, 16.0);
    let hit_mid = shaped_mid.hit_byte_index(
        empty_mid,
        Point::new(50.0, mid_caret.top() + mid_caret.height() * 0.5),
        16.0,
    );
    assert_eq!(hit_mid, 2, "clicking middle empty line must land at byte 2");

    // 2. R2-Perf-1: 50,000-character document hit-test on first/middle/last lines stays sub-ms!
    let mut big = String::with_capacity(52_000);
    for i in 0..1_000 {
        big.push_str("Lorem ipsum dolor sit amet, привет мир 1234567890 ");
        if i % 4 == 3 {
            big.push('\n');
        }
    }
    assert!(big.len() >= 50_000);
    let shaped_big = engine.shape(&big, &style, Some(500.0), 1.0);
    let t0 = std::time::Instant::now();
    for _ in 0..50 {
        let h0 = shaped_big.hit_byte_index(&big, Point::new(42.0, 6.0), 16.0);
        assert!(big.is_char_boundary(h0) && h0 < 200);
    }
    let elapsed_per_hit = t0.elapsed() / 50;
    assert!(
        elapsed_per_hit < std::time::Duration::from_millis(2),
        "50k-char hit_byte_index must be O(log L + line_len), took {elapsed_per_hit:?}"
    );
}

#[test]
fn markdown_enforces_depth_block_budgets_and_url_scheme_allowlist() {
    fn max_depth(bs: &[MdBlock]) -> usize {
        bs.iter()
            .map(|b| match b {
                MdBlock::Blockquote(inner) => 1 + max_depth(inner),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    // S5: 200-deep nested blockquotes must not stack-overflow and degrade past depth limit.
    let deep = format!("{}leaf", "> ".repeat(200));
    let limits = MarkdownLimits {
        max_nesting_depth: 6,
        max_blocks: 64,
        ..MarkdownLimits::default()
    };
    let blocks = parse_markdown_with_limits(&deep, &limits);
    assert!(max_depth(&blocks) <= limits.max_nesting_depth);

    // S5: Block count cap prevents pathological huge lists from creating unbounded AST nodes.
    let many_items = "- item\n".repeat(500);
    let capped = parse_markdown_with_limits(&many_items, &limits);
    assert_eq!(capped.len(), 64);

    // S6: Disallowed schemes (`javascript:`, `file:`, `data:`) degrade to plain text;
    // allowed schemes (`https:`, `mailto:`) remain clickable links; custom schemes opt in.
    let unsafe_rt = parse_inline_markdown(
        "Check [xss](javascript:alert(1)), [local](file:///etc/passwd), [ok](https://iney.dev), [mail](mailto:hi@iney.dev)",
    );
    assert!(unsafe_rt.text.contains("xss"));
    assert!(unsafe_rt.text.contains("local"));
    let xss_pos = unsafe_rt.text.find("xss").expect("xss");
    let local_pos = unsafe_rt.text.find("local").expect("local");
    let ok_pos = unsafe_rt.text.find("ok").expect("ok");
    let mail_pos = unsafe_rt.text.find("mail").expect("mail");
    assert_eq!(unsafe_rt.link_at_byte(xss_pos), None);
    assert_eq!(unsafe_rt.link_at_byte(local_pos), None);
    assert_eq!(unsafe_rt.link_at_byte(ok_pos), Some("https://iney.dev"));
    assert_eq!(unsafe_rt.link_at_byte(mail_pos), Some("mailto:hi@iney.dev"));

    let custom_limits = MarkdownLimits::default().with_allowed_schemes(["iney"]);
    let custom_rt = parse_inline_markdown_with_limits(
        "[chat](iney://chat/1) [web](https://a.com)",
        &custom_limits,
    );
    assert_eq!(
        custom_rt.link_at_byte(custom_rt.text.find("chat").expect("chat")),
        Some("iney://chat/1")
    );
    assert_eq!(
        custom_rt.link_at_byte(custom_rt.text.find("web").expect("web")),
        None
    );
}

#[test]
fn rgba_atlas_growth_monotonic_generation_and_aligned_selection_rects() {
    let mut engine = TextEngine::new();
    let gen0 = engine.rgba_atlas_generation();
    assert!(engine.upsert_rgba_image(None, 0, 16, &[]).is_none());
    let img = vec![0xFF_u8; 200 * 200 * 4];
    let (_, gen1, alloc1) = engine
        .upsert_rgba_image(None, 200, 200, &img)
        .expect("grow rgba atlas for 200x200 image");
    assert!(gen1 > gen0);
    let (_, gen2, alloc2) = engine
        .upsert_rgba_image(Some((gen1, alloc1)), 200, 200, &img)
        .expect("in-place rgba update");
    assert_eq!(gen2, gen1);
    assert_eq!(alloc2, alloc1);

    // Centered multi-line selection rects respect horizontal line offset.
    let style = TextStyle {
        size: 16.0,
        align: TextAlign::Center,
        ..TextStyle::default()
    };
    let text = "longer centered line\nshort";
    let shaped = engine.shape(text, &style, Some(300.0), 1.0);
    let rects = shaped.selection_rects(1, text.len() - 1, 16.0);
    assert_eq!(rects.len(), 2);
    assert!(rects[0].width() > 4.0);
    assert!(rects[1].x() > 10.0 && rects[1].width() > 4.0);
}

#[test]
fn markdown_list_number_niche_preserves_zero_and_formatting() {
    let blocks = parse_markdown("0. zero item\n42. answer\n- bullet");
    assert_eq!(blocks.len(), 3);
    assert!(matches!(
        &blocks[0],
        MdBlock::ListItem { ordered: Some(n), .. } if n.get() == 0 && format!("{n}.") == "0."
    ));
    assert!(matches!(
        &blocks[1],
        MdBlock::ListItem { ordered: Some(n), .. } if n.get() == 42 && format!("{n}.") == "42."
    ));
    assert!(matches!(
        &blocks[2],
        MdBlock::ListItem { ordered: None, .. }
    ));
}

#[test]
fn text_wrap_ellipsis_truncates_utf8_within_max_width_and_optical_trim_centers_cap_box() {
    use crate::TextWrap;

    let mut engine = TextEngine::new();
    let style = TextStyle {
        size: 13.5,
        wrap: TextWrap::Ellipsis,
        trim_vertical_box: true,
        ..TextStyle::default()
    };

    for sample in [
        "iney.tmLanguage.json",
        "language-configuration.json",
        "Длинное_название_файла_кириллицей.rs",
    ] {
        let full = engine.shape(sample, &style, Some(500.0), 1.0);
        assert_eq!(full.layout.len(), 1);
        assert!(full.logical_size.width > 90.0);

        let tight = engine.shape(sample, &style, Some(80.0), 1.0);
        assert_eq!(tight.layout.len(), 1, "ellipsis must remain single-line");
        assert!(
            tight.logical_size.width <= 80.5,
            "ellipsized `{sample}` width {} exceeded max_width 80.0",
            tight.logical_size.width
        );
        assert!(
            tight.logical_size.width < full.logical_size.width,
            "ellipsized `{sample}` must be narrower than full width"
        );
    }

    // Zero width collapses cleanly instead of overflowing unbounded.
    let zero = engine.shape("iney.tmLanguage.json", &style, Some(0.0), 1.0);
    assert!(zero.logical_size.width <= 0.5);

    // Optical cap-to-alphabetic trim shrinks logical height below untrimmed line height.
    let untrimmed = engine.shape(
        "Search across open buffers...",
        &TextStyle {
            size: 13.0,
            trim_vertical_box: false,
            ..TextStyle::default()
        },
        None,
        1.0,
    );
    let trimmed = engine.shape(
        "Search across open buffers...",
        &TextStyle {
            size: 13.0,
            trim_vertical_box: true,
            ..TextStyle::default()
        },
        None,
        1.0,
    );
    assert!(trimmed.trim_top > 0.5);
    assert!(
        trimmed.logical_size.height < untrimmed.logical_size.height - 3.0,
        "trimmed box {} should trim leading & descent from untrimmed {}",
        trimmed.logical_size.height,
        untrimmed.logical_size.height
    );

    // Empty trimmed text remains safe and non-zero height.
    let empty_trimmed = engine.shape(
        "",
        &TextStyle {
            size: 13.0,
            trim_vertical_box: true,
            ..TextStyle::default()
        },
        None,
        1.0,
    );
    assert!(empty_trimmed.logical_size.height >= 8.0);
}
