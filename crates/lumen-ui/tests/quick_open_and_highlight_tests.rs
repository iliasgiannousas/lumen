use std::fs;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{Document, HighlightKind, Language, SyntaxHighlighter, WorkspaceIndex};
use lumen_ui::editor_view::{
    EditorView, LINE_HEIGHT_LOGICAL, SCROLL_BUFFER_LINES, buffered_line_range,
    build_visible_rich_spans, format_status_bar, slice_visible_strings,
};
use lumen_ui::quick_open::{MAX_PALETTE_RESULTS, QuickOpenAction, QuickOpenState};
use lumen_ui::theme;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lumen_ui_m2_{prefix}_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assert_rich_spans_valid(body: &str, spans: &[(Range<usize>, HighlightKind)]) {
    if body.is_empty() {
        assert!(spans.is_empty(), "empty body must produce empty spans");
        return;
    }
    assert!(!spans.is_empty());
    let mut expected_pos = 0usize;
    for (r, _) in spans {
        assert_eq!(
            r.start, expected_pos,
            "spans must be sorted, non-overlapping, and gapless"
        );
        assert!(r.start < r.end, "span must be non-empty: {r:?}");
        assert!(
            body.is_char_boundary(r.start),
            "span start {} not on UTF-8 char boundary",
            r.start
        );
        assert!(
            body.is_char_boundary(r.end),
            "span end {} not on UTF-8 char boundary",
            r.end
        );
        expected_pos = r.end;
    }
    assert_eq!(expected_pos, body.len());

    // Every newline byte must be covered so Buffer::set_rich_text never collapses empty lines.
    for (idx, b) in body.bytes().enumerate() {
        if b == b'\n' {
            let covering = spans.iter().find(|(r, _)| r.start <= idx && idx < r.end);
            assert!(covering.is_some(), "newline at byte {idx} must be covered");
        }
    }
}

#[test]
fn theme_highlight_color_warm_amber_parity() {
    let expected: [(HighlightKind, [u8; 3]); 8] = [
        (HighlightKind::Keyword, [0xF5, 0x9E, 0x0B]),  // #F59E0B
        (HighlightKind::String, [0xA3, 0xE6, 0x35]),   // #A3E635
        (HighlightKind::Comment, [0x64, 0x74, 0x8B]),  // #64748B
        (HighlightKind::Function, [0x38, 0xBD, 0xF8]), // #38BDF8
        (HighlightKind::Type, [0xFD, 0xE6, 0x8A]),     // #FDE68A
        (HighlightKind::NumberConstant, [0xFB, 0x92, 0x3C]), // #FB923C
        (HighlightKind::Variable, [0xE2, 0xE8, 0xF0]), // #E2E8F0
        (HighlightKind::Punctuation, [0x94, 0xA3, 0xB8]), // #94A3B8
    ];

    for (kind, rgb) in expected {
        let color = theme::highlight_color(kind);
        assert_eq!(color.to_srgb_bytes(), rgb, "theme mismatch for {kind:?}");
        assert_eq!(color.to_srgb_bytes(), kind.to_rgb());
        assert_eq!(
            color.to_glyphon(),
            glyphon::Color::rgba(rgb[0], rgb[1], rgb[2], 255)
        );
    }
}

#[test]
fn buffered_line_range_and_visible_rich_spans_invariants() {
    assert_eq!(SCROLL_BUFFER_LINES, 8);
    assert_eq!(buffered_line_range(0..0, 100, SCROLL_BUFFER_LINES), 0..0);
    assert_eq!(buffered_line_range(0..10, 0, SCROLL_BUFFER_LINES), 0..0);
    assert_eq!(buffered_line_range(3..12, 100, SCROLL_BUFFER_LINES), 0..20);
    assert_eq!(
        buffered_line_range(20..40, 100, SCROLL_BUFFER_LINES),
        12..48
    );
    assert_eq!(
        buffered_line_range(90..100, 100, SCROLL_BUFFER_LINES),
        82..100
    );

    let mut hl = SyntaxHighlighter::new();

    // Empty document and empty line range.
    let empty_doc = Document::new();
    let (_, empty_body, empty_spans) = build_visible_rich_spans(&empty_doc, 0..1, &mut hl);
    assert!(empty_body.is_empty());
    assert!(empty_spans.is_empty());
    let (_, oob_body, oob_spans) = build_visible_rich_spans(&empty_doc, 5..5, &mut hl);
    assert!(oob_body.is_empty());
    assert!(oob_spans.is_empty());

    // Rust with CRLF, empty lines, and multi-byte UTF-8 ('é', '中', '🦀').
    let rust_doc = Document::from_text_with_language(
        "// café 中 🦀\r\n\r\nfn greet() -> i32 {\r\n    let s = \"é中🦀\";\r\n    42\r\n}\r\n",
        Language::Rust,
    );
    let (gutter, body, spans) =
        build_visible_rich_spans(&rust_doc, 0..rust_doc.len_lines(), &mut hl);
    let (legacy_gutter, legacy_body) = slice_visible_strings(&rust_doc, 0..rust_doc.len_lines());
    assert_eq!(gutter, legacy_gutter);
    assert_eq!(body, legacy_body);
    assert_rich_spans_valid(&body, &spans);
    assert!(
        spans
            .iter()
            .any(|(r, k)| &body[r.clone()] == "fn" && *k == HighlightKind::Keyword)
    );
    assert!(
        spans
            .iter()
            .any(|(r, k)| &body[r.clone()] == "\"é中🦀\"" && *k == HighlightKind::String)
    );
    assert!(
        spans
            .iter()
            .any(|(r, k)| &body[r.clone()] == "42" && *k == HighlightKind::NumberConstant)
    );

    // JSON & TOML rich spans.
    let json_doc =
        Document::from_text_with_language("{\"k\": \"é🦀\",\n\"n\": 9}\n", Language::Json);
    let (_, json_body, json_spans) =
        build_visible_rich_spans(&json_doc, 0..json_doc.len_lines(), &mut hl);
    assert_rich_spans_valid(&json_body, &json_spans);
    assert!(
        json_spans
            .iter()
            .any(|(r, k)| &json_body[r.clone()] == "\"k\"" && *k == HighlightKind::String)
    );
    assert!(
        json_spans
            .iter()
            .any(|(r, k)| &json_body[r.clone()] == "9" && *k == HighlightKind::NumberConstant)
    );

    let toml_doc =
        Document::from_text_with_language("[pkg]\nname = \"é中\"\ncount = 3\n", Language::Toml);
    let (_, toml_body, toml_spans) =
        build_visible_rich_spans(&toml_doc, 0..toml_doc.len_lines(), &mut hl);
    assert_rich_spans_valid(&toml_body, &toml_spans);
    assert!(
        toml_spans
            .iter()
            .any(|(r, k)| &toml_body[r.clone()] == "pkg" && *k == HighlightKind::Type)
    );
    assert!(
        toml_spans
            .iter()
            .any(|(r, k)| &toml_body[r.clone()] == "3" && *k == HighlightKind::NumberConstant)
    );

    // Large document viewport + SCROLL_BUFFER_LINES scoping.
    let mut big_src = String::new();
    for i in 0..2000 {
        big_src.push_str(&format!("fn f_{i}() -> i32 {{ {i} }}\n"));
    }
    let big_doc = Document::from_text_with_language(&big_src, Language::Rust);
    let mut view = EditorView::new(1024, 454, 1.0); // 28px tab + 400px editor + 26px status -> 20 visible lines
    view.ensure_cursor_visible(1000, big_doc.len_lines());
    let visible = view.visible_line_range(big_doc.len_lines());
    let buffered = buffered_line_range(visible.clone(), big_doc.len_lines(), SCROLL_BUFFER_LINES);
    assert!(buffered.start <= visible.start);
    assert!(buffered.end >= visible.end);
    assert!(buffered.len() <= visible.len() + 2 * SCROLL_BUFFER_LINES);

    let (big_gutter, big_body, big_spans) =
        build_visible_rich_spans(&big_doc, buffered.clone(), &mut hl);
    assert_eq!(big_gutter.lines().count(), buffered.len());
    assert_rich_spans_valid(&big_body, &big_spans);
}

#[test]
fn format_status_bar_includes_language_display_name() {
    let dir = TempDirGuard::new("status_bar");

    let mut untitled = Document::from_text("hello\nworld");
    assert_eq!(
        format_status_bar(&untitled),
        "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8"
    );
    untitled.set_cursor_line_col(1, 3);
    assert_eq!(
        format_status_bar(&untitled),
        "LUMEN | untitled | Plain Text | Ln 2, Col 4 | UTF-8"
    );

    let rs_path = dir.path.join("main.rs");
    let json_path = dir.path.join("settings.json");
    let toml_path = dir.path.join("Cargo.toml");
    fs::write(&rs_path, "fn main() {\n    let x = 1;\n}\n").unwrap();
    fs::write(&json_path, "{\"ok\": true}\n").unwrap();
    fs::write(&toml_path, "[package]\nname = \"lumen\"\n").unwrap();

    let mut rs_doc = Document::open_file(&rs_path).unwrap();
    rs_doc.set_cursor_line_col(1, 4);
    assert_eq!(
        format_status_bar(&rs_doc),
        "LUMEN | main.rs | Rust | Ln 2, Col 5 | UTF-8"
    );

    let json_doc = Document::open_file(&json_path).unwrap();
    assert_eq!(
        format_status_bar(&json_doc),
        "LUMEN | settings.json | JSON | Ln 1, Col 1 | UTF-8"
    );

    let toml_doc = Document::open_file(&toml_path).unwrap();
    assert_eq!(
        format_status_bar(&toml_doc),
        "LUMEN | Cargo.toml | TOML | Ln 1, Col 1 | UTF-8"
    );
}

#[test]
fn quick_open_state_interactions_and_palette_layout() {
    let dir = TempDirGuard::new("quick_open");
    fs::create_dir_all(dir.path.join("src")).unwrap();
    for i in 0..16 {
        fs::write(dir.path.join(format!("src/mod_{i:02}.rs")), "").unwrap();
    }
    fs::write(dir.path.join("Cargo.toml"), "[package]\n").unwrap();

    let mut index = WorkspaceIndex::new(&dir.path);
    let mut qo = QuickOpenState::new();
    assert!(!qo.is_open());
    assert!(qo.layout(1280.0, 800.0, 1.0).is_none());

    // Toggle open & verify initial population.
    assert_eq!(qo.toggle(&mut index), QuickOpenAction::Redraw);
    assert!(qo.is_open());
    assert_eq!(qo.matches().len(), 17);
    assert_eq!(qo.selected(), 0);
    assert_eq!(qo.scroll_offset(), 0);

    // Move up at index 0 stays clamped at 0.
    assert_eq!(qo.handle_move_up(), QuickOpenAction::Redraw);
    assert_eq!(qo.selected(), 0);

    // Move down past MAX_PALETTE_RESULTS to verify scroll windowing.
    for _ in 0..13 {
        assert_eq!(qo.handle_move_down(), QuickOpenAction::Redraw);
    }
    assert_eq!(qo.selected(), 13);
    assert_eq!(qo.scroll_offset(), 14 - MAX_PALETTE_RESULTS);
    let (win_start, win_slice) = qo.visible_window(MAX_PALETTE_RESULTS);
    assert_eq!(win_start, qo.scroll_offset());
    assert_eq!(win_slice.len(), MAX_PALETTE_RESULTS);
    assert_eq!(qo.visible_matches().len(), MAX_PALETTE_RESULTS);

    // Move down past end stays clamped at last item.
    for _ in 0..20 {
        assert_eq!(qo.handle_move_down(), QuickOpenAction::Redraw);
    }
    assert_eq!(qo.selected(), 16);

    // Move up back into earlier window.
    for _ in 0..10 {
        assert_eq!(qo.handle_move_up(), QuickOpenAction::Redraw);
    }
    assert_eq!(qo.selected(), 6);
    assert!(qo.scroll_offset() <= 6);

    // Non-matching query empties matches and activates empty-match guards.
    assert_eq!(
        qo.handle_text("no_such_file_xyz", &mut index),
        QuickOpenAction::Redraw
    );
    assert!(qo.matches().is_empty());
    assert_eq!(qo.handle_move_up(), QuickOpenAction::None);
    assert_eq!(qo.handle_move_down(), QuickOpenAction::None);

    let empty_layout = qo.layout(1280.0, 800.0, 1.0).expect("layout when open");
    assert!(empty_layout.selected_bar_rect_px.is_none());

    // Enter when matches are empty closes palette cleanly.
    assert_eq!(qo.handle_enter(), QuickOpenAction::Closed);
    assert!(!qo.is_open());

    // Reopen, filter with text + backspace, and open selected file with Enter.
    assert_eq!(qo.toggle(&mut index), QuickOpenAction::Redraw);
    assert_eq!(qo.handle_text("Cargo", &mut index), QuickOpenAction::Redraw);
    assert_eq!(qo.query(), "Cargo");
    assert_eq!(qo.matches()[0].relative_path, "Cargo.toml");
    assert_eq!(
        qo.handle_enter(),
        QuickOpenAction::OpenFile(dir.path.join("Cargo.toml"))
    );
    assert!(!qo.is_open());

    // Backspace filtering + Esc close.
    qo.open(&mut index);
    assert_eq!(
        qo.handle_text("mod_12", &mut index),
        QuickOpenAction::Redraw
    );
    assert_eq!(qo.matches()[0].relative_path, "src/mod_12.rs");
    assert_eq!(qo.handle_backspace(&mut index), QuickOpenAction::Redraw);
    assert_eq!(qo.query(), "mod_1");
    assert!(qo.matches().len() > 1);
    for _ in 0..5 {
        assert_eq!(qo.handle_backspace(&mut index), QuickOpenAction::Redraw);
    }
    assert_eq!(qo.handle_backspace(&mut index), QuickOpenAction::None);
    assert_eq!(qo.handle_escape(), QuickOpenAction::Closed);
    assert!(!qo.is_open());

    // Geometry verification across normal (1280x800 @ 1.0) and min (320x200 @ 1.0 & 2.0).
    qo.open(&mut index);
    let normal = qo.layout(1280.0, 800.0, 1.0).expect("normal layout");
    let [px, py, pw, ph] = normal.panel_rect_px;
    let [bx, by, bw, bh] = normal.border_rect_px;
    assert_eq!([bx, by, bw, bh], [px - 1.0, py - 1.0, pw + 2.0, ph + 2.0]);
    assert_eq!(normal.divider_rect_px[0], px);
    assert_eq!(normal.divider_rect_px[2], pw);
    assert_eq!(normal.divider_rect_px[3], 1.0);
    assert_eq!(normal.list_row_height_px, LINE_HEIGHT_LOGICAL);
    assert!(normal.selected_bar_rect_px.is_some());
    // Centered horizontally within 1px rounding tolerance.
    let left_margin = px;
    let right_margin = 1280.0 - (px + pw);
    assert!((left_margin - right_margin).abs() <= 1.0);

    // 320x200 @ 1.0x
    let min_rows_1x = QuickOpenState::max_visible_rows(200.0, 1.0);
    qo.set_visible_rows_limit(min_rows_1x);
    let min_1x = qo.layout(320.0, 200.0, 1.0).expect("320x200 @ 1x layout");
    assert!(min_1x.panel_rect_px[0] >= 0.0);
    assert!(min_1x.panel_rect_px[0] + min_1x.panel_rect_px[2] <= 320.0);
    assert!(min_1x.panel_rect_px[1] + min_1x.panel_rect_px[3] <= 200.0 - 16.0);
    assert_eq!(min_1x.list_row_height_px, LINE_HEIGHT_LOGICAL);

    // 320x200 logical @ 2.0x (640x400 px)
    let min_rows_2x = QuickOpenState::max_visible_rows(400.0, 2.0);
    qo.set_visible_rows_limit(min_rows_2x);
    let min_2x = qo.layout(640.0, 400.0, 2.0).expect("640x400 @ 2x layout");
    assert!(min_2x.panel_rect_px[0] >= 0.0);
    assert!(min_2x.panel_rect_px[0] + min_2x.panel_rect_px[2] <= 640.0);
    assert!(min_2x.panel_rect_px[1] + min_2x.panel_rect_px[3] <= 400.0 - 32.0);
    assert_eq!(min_2x.list_row_height_px, LINE_HEIGHT_LOGICAL * 2.0);
}
