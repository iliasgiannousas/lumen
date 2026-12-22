use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::Document;
use lumen_ui::editor_view::{
    EditorView, LINE_HEIGHT_LOGICAL, STATUS_BAR_HEIGHT_LOGICAL, TAB_BAR_HEIGHT_LOGICAL,
    TEXT_PAD_X_LOGICAL, TOP_PAD_LOGICAL, format_status_bar, line_local_byte_offset,
    slice_visible_strings,
};
use lumen_ui::theme::{
    ACCENT, ACCENT_SOFT, BORDER, CANVAS_BG, SURFACE, TEXT_MUTED, TEXT_PRIMARY, ThemeColor,
    linear_to_srgb_channel, srgb_channel_to_linear,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lumen_ui_{prefix}_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn expected_iec_srgb_to_linear(byte: u8) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn warm_amber_tokens_hex_glyphon_and_iec_conversion() {
    let cases: [(&str, ThemeColor, [u8; 3]); 7] = [
        ("CANVAS_BG", CANVAS_BG, [0x0E, 0x10, 0x15]),
        ("SURFACE", SURFACE, [0x16, 0x19, 0x22]),
        ("BORDER", BORDER, [0x24, 0x29, 0x38]),
        ("TEXT_PRIMARY", TEXT_PRIMARY, [0xE2, 0xE8, 0xF0]),
        ("TEXT_MUTED", TEXT_MUTED, [0x64, 0x74, 0x8B]),
        ("ACCENT", ACCENT, [0xF5, 0x9E, 0x0B]),
        ("ACCENT_SOFT", ACCENT_SOFT, [0xFD, 0xE6, 0x8A]),
    ];

    for (name, token, [r, g, b]) in cases {
        assert_eq!(token.to_srgb_bytes(), [r, g, b], "{name} sRGB bytes");
        assert_eq!(
            token.to_glyphon(),
            glyphon::Color::rgba(r, g, b, 255),
            "{name} glyphon color parity"
        );

        // sRGB surface converts via IEC 61966-2-1 transfer function.
        let srgb_gpu = token.to_gpu_rgba(true);
        let srgb_wgpu = token.to_wgpu_color(true);
        let exp_r = expected_iec_srgb_to_linear(r);
        let exp_g = expected_iec_srgb_to_linear(g);
        let exp_b = expected_iec_srgb_to_linear(b);
        assert!((srgb_gpu[0] - exp_r).abs() < 1e-6, "{name} sRGB R");
        assert!((srgb_gpu[1] - exp_g).abs() < 1e-6, "{name} sRGB G");
        assert!((srgb_gpu[2] - exp_b).abs() < 1e-6, "{name} sRGB B");
        assert!((srgb_gpu[3] - 1.0).abs() < 1e-6, "{name} sRGB A");
        assert!((srgb_wgpu.r as f32 - srgb_gpu[0]).abs() < 1e-6);
        assert!((srgb_wgpu.g as f32 - srgb_gpu[1]).abs() < 1e-6);
        assert!((srgb_wgpu.b as f32 - srgb_gpu[2]).abs() < 1e-6);
        assert!((srgb_wgpu.a as f32 - 1.0).abs() < 1e-6);

        // Non-sRGB surface passes normalized un-gamma-converted channels.
        let lin_gpu = token.to_gpu_rgba(false);
        let lin_wgpu = token.to_wgpu_color(false);
        assert!(
            (lin_gpu[0] - r as f32 / 255.0).abs() < 1e-6,
            "{name} linear R"
        );
        assert!(
            (lin_gpu[1] - g as f32 / 255.0).abs() < 1e-6,
            "{name} linear G"
        );
        assert!(
            (lin_gpu[2] - b as f32 / 255.0).abs() < 1e-6,
            "{name} linear B"
        );
        assert!((lin_gpu[3] - 1.0).abs() < 1e-6, "{name} linear A");
        assert!((lin_wgpu.r as f32 - lin_gpu[0]).abs() < 1e-6);
        assert!((lin_wgpu.g as f32 - lin_gpu[1]).abs() < 1e-6);
        assert!((lin_wgpu.b as f32 - lin_gpu[2]).abs() < 1e-6);
    }

    // Verify both branches of IEC 61966-2-1 (linear segment <= 0.04045 i.e. byte <= 10, gamma segment >= 11)
    assert!((srgb_channel_to_linear(10) - (10.0_f32 / 255.0) / 12.92).abs() < 1e-7);
    assert!(
        (srgb_channel_to_linear(11) - ((11.0_f32 / 255.0 + 0.055) / 1.055).powf(2.4)).abs() < 1e-7
    );

    for byte in 0..=255u8 {
        assert_eq!(linear_to_srgb_channel(srgb_channel_to_linear(byte)), byte);
    }
    assert_eq!(linear_to_srgb_channel(-0.5), 0);
    assert_eq!(linear_to_srgb_channel(1.5), 255);
}

#[test]
fn gutter_width_and_layout_metrics_scale_with_digits_and_dpi() {
    assert_eq!(EditorView::gutter_digits(1), 3);
    assert_eq!(EditorView::gutter_digits(9), 3);
    assert_eq!(EditorView::gutter_digits(10), 3);
    assert_eq!(EditorView::gutter_digits(999), 3);
    assert_eq!(EditorView::gutter_digits(1000), 4);
    assert_eq!(EditorView::gutter_digits(9999), 4);
    assert_eq!(EditorView::gutter_digits(10_000), 5);

    let w9 = EditorView::gutter_width_logical(9);
    let w10 = EditorView::gutter_width_logical(10);
    let w999 = EditorView::gutter_width_logical(999);
    let w1000 = EditorView::gutter_width_logical(1000);
    assert_eq!(w9, w10);
    assert_eq!(w10, w999);
    assert!(w1000 > w999);

    let view_1x = EditorView::new(1280, 720, 1.0);
    let m1 = view_1x.metrics(1000);
    assert_eq!(m1.tab_bar_h_px, TAB_BAR_HEIGHT_LOGICAL);
    assert_eq!(m1.editor_top_y_px, TAB_BAR_HEIGHT_LOGICAL);
    assert_eq!(m1.status_h_px, STATUS_BAR_HEIGHT_LOGICAL);
    assert_eq!(m1.editor_bottom_y_px, 720.0 - STATUS_BAR_HEIGHT_LOGICAL);
    assert_eq!(
        m1.text_origin_x_px,
        m1.gutter_w_px + 1.0 + TEXT_PAD_X_LOGICAL
    );

    let view_2x = EditorView::new(2560, 1440, 2.0);
    let m2 = view_2x.metrics(1000);
    assert_eq!(m2.tab_bar_h_px, TAB_BAR_HEIGHT_LOGICAL * 2.0);
    assert_eq!(m2.editor_top_y_px, TAB_BAR_HEIGHT_LOGICAL * 2.0);
    assert_eq!(m2.status_h_px, STATUS_BAR_HEIGHT_LOGICAL * 2.0);
    assert_eq!(m2.gutter_w_px, (w1000 * 2.0).round());
    assert_eq!(
        m2.text_origin_x_px,
        m2.gutter_w_px + 1.0 + (TEXT_PAD_X_LOGICAL * 2.0).round()
    );
}

#[test]
fn visible_line_slicing_and_string_formatting() {
    let text = (1..=25)
        .map(|i| format!("line-{i}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let doc = Document::from_text(&text);

    // Viewport height 154px at 1x -> 28 tab + 100 editor + 26 status -> lines 0..5 fit in (TOP_PAD=8 + 5*20 = 108).
    let mut view = EditorView::new(800, 154, 1.0);
    let range = view.visible_line_range(doc.len_lines());
    assert_eq!(range, 0..5);
    let (gutter, body) = slice_visible_strings(&doc, range.clone());
    assert_eq!(gutter, "  1\n  2\n  3\n  4\n  5");
    assert_eq!(body, "line-1\nline-2\nline-3\nline-4\nline-5");

    // Empty range returns empty strings.
    assert_eq!(
        slice_visible_strings(&doc, 5..5),
        (String::new(), String::new())
    );

    // Scroll down and verify visible slice advances without trailing CR characters.
    view.scroll_by_logical(100.0, doc.len_lines());
    let scrolled_range = view.visible_line_range(doc.len_lines());
    assert!(scrolled_range.start >= 4);
    assert!(scrolled_range.end <= doc.len_lines());
    let (_, scrolled_body) = slice_visible_strings(&doc, scrolled_range);
    assert!(!scrolled_body.contains('\r'));

    // Zero-height viewport produces empty visible range.
    let zero_view = EditorView::new(800, 0, 1.0);
    assert_eq!(zero_view.visible_line_range(doc.len_lines()), 0..0);
}

#[test]
fn scroll_clamping_wheel_and_resize_behavior() {
    // 10 lines -> content height = 8 + 10*20 + 8 = 216.
    // Viewport 800x454 at 1x -> 28 tab + 400 editor + 26 status -> max_scroll = 0.
    let mut view = EditorView::new(800, 454, 1.0);
    assert_eq!(view.max_scroll_logical(10), 0.0);
    view.scroll_wheel_lines(-5.0, 10);
    assert_eq!(view.scroll_y_logical(), 0.0);

    // 100 lines -> content height = 8 + 2000 + 8 = 2016; editor_height = 200 -> max_scroll = 1816.
    let mut view = EditorView::new(800, 254, 1.0);
    let max_scroll = view.max_scroll_logical(100);
    assert!((max_scroll - 1816.0).abs() < 1e-4);

    // Negative wheel delta scrolls down (3 * LINE_HEIGHT per wheel notch).
    view.scroll_wheel_lines(-1.0, 100);
    assert!((view.scroll_y_logical() - 3.0 * LINE_HEIGHT_LOGICAL).abs() < 1e-4);

    // Positive wheel delta past top clamps to 0.
    view.scroll_wheel_lines(10.0, 100);
    assert_eq!(view.scroll_y_logical(), 0.0);

    // Pixel wheel delta scales by scale_factor.
    let mut hidpi_view = EditorView::new(1600, 508, 2.0); // editor_height = (508 - 56 - 52)/2 = 200 logical
    hidpi_view.scroll_wheel_pixels(-120.0, 100);
    assert!((hidpi_view.scroll_y_logical() - 60.0).abs() < 1e-4);

    // Scrolling to bottom then resizing viewport taller clamps scroll down to new max_scroll.
    hidpi_view.scroll_by_logical(10_000.0, 100);
    assert_eq!(
        hidpi_view.scroll_y_logical(),
        hidpi_view.max_scroll_logical(100)
    );
    hidpi_view.resize(1600, 1308, 2.0, 100); // editor_height = 600 logical
    assert_eq!(
        hidpi_view.scroll_y_logical(),
        hidpi_view.max_scroll_logical(100)
    );

    // Changing scale factor to invalid values sanitizes to 1.0 without NaN.
    hidpi_view.set_scale_factor(0.0, 100);
    assert_eq!(hidpi_view.scale_factor_f32(), 1.0);
    hidpi_view.set_scale_factor(f64::NAN, 100);
    assert_eq!(hidpi_view.scale_factor_f32(), 1.0);
}

#[test]
fn ensure_cursor_visible_tracks_bidirectional_navigation() {
    let mut view = EditorView::new(800, 254, 1.0); // editor_height = 200 logical
    let total_lines = 100;

    // Jump below viewport to line 30.
    view.ensure_cursor_visible(30, total_lines);
    assert!(view.visible_line_range(total_lines).contains(&30));
    let scroll_at_30 = view.scroll_y_logical();
    assert!(scroll_at_30 > 0.0);

    // Moving to a line already inside the viewport should not change scroll.
    view.ensure_cursor_visible(28, total_lines);
    assert_eq!(view.scroll_y_logical(), scroll_at_30);

    // Jumping above viewport to line 5 scrolls up so line 5 is visible at top.
    view.ensure_cursor_visible(5, total_lines);
    assert!(view.scroll_y_logical() < scroll_at_30);
    assert!(view.visible_line_range(total_lines).contains(&5));

    // Jumping to line 0 resets scroll to 0.0.
    view.ensure_cursor_visible(0, total_lines);
    assert_eq!(view.scroll_y_logical(), 0.0);
}

#[test]
fn caret_rect_bounds_clipping_and_hidpi_scaling() {
    // 1.5x scale factor: tab_bar_h = 42px, status_h = 39px, editor_h = 300px.
    let mut view = EditorView::new(900, 381, 1.5);
    let metrics = view.metrics(10);

    let rect = view.caret_rect_px(0, 12.0, 10).expect("caret visible");
    assert_eq!(rect[0], metrics.text_origin_x_px + 12.0 * 1.5);
    assert_eq!(rect[1], metrics.editor_top_y_px + TOP_PAD_LOGICAL * 1.5);
    assert_eq!(rect[2], 3.0); // (2.0 * 1.5).round()
    assert_eq!(rect[3], LINE_HEIGHT_LOGICAL * 1.5);

    // Caret positioned beyond screen width returns None.
    assert!(view.caret_rect_px(0, 2000.0, 10).is_none());

    // Caret partially scrolled above editor top edge clips y to editor_top_y_px and reduces height.
    view.scroll_by_logical(TOP_PAD_LOGICAL + 5.0, 50);
    let clipped_top = view
        .caret_rect_px(0, 0.0, 50)
        .expect("partially visible at top");
    assert_eq!(clipped_top[1], metrics.editor_top_y_px);
    assert!((clipped_top[3] - (LINE_HEIGHT_LOGICAL - 5.0) * 1.5).abs() < 1e-4);

    // Caret completely offscreen above or below returns None.
    view.scroll_by_logical(200.0, 50);
    assert!(view.caret_rect_px(0, 0.0, 50).is_none());
    assert!(view.caret_rect_px(49, 0.0, 50).is_none());

    // Zero-size viewport returns None.
    let tiny = EditorView::new(10, 10, 1.0);
    assert!(tiny.caret_rect_px(0, 0.0, 1).is_none());
}

#[test]
fn line_local_byte_offset_with_utf8_and_emoji() {
    let line = "aé中🦀👨‍👩‍👧‍👦z";
    // Byte sizes: 'a'(1), 'é'(2), '中'(3), '🦀'(4), '👨‍👩‍👧‍👦'(25 = 4+3+4+3+4+3+4), 'z'(1)
    assert_eq!(line_local_byte_offset(line, 0), 0);
    assert_eq!(line_local_byte_offset(line, 1), 1);
    assert_eq!(line_local_byte_offset(line, 2), 3);
    assert_eq!(line_local_byte_offset(line, 3), 6);
    assert_eq!(line_local_byte_offset(line, 4), 10);
    // All 7 scalars of ZWJ emoji sequence end at byte 35.
    assert_eq!(line_local_byte_offset(line, 11), 35);
    assert_eq!(line_local_byte_offset(line, 12), 36);
    // Out-of-range column clamps to byte length.
    assert_eq!(line_local_byte_offset(line, 999), line.len());
    assert_eq!(line_local_byte_offset("", 5), 0);
}

#[test]
fn status_bar_formats_untitled_and_file_backed_documents() {
    let mut doc = Document::from_text("hello\n🦀world");
    assert_eq!(
        format_status_bar(&doc),
        "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8"
    );

    doc.set_cursor_line_col(1, 3);
    assert_eq!(
        format_status_bar(&doc),
        "LUMEN | untitled | Plain Text | Ln 2, Col 4 | UTF-8"
    );

    let temp = TempDirGuard::new("status_bar");
    let file_path = temp.path.join("main.rs");
    fs::write(&file_path, "fn main() {}\n").unwrap();
    let mut opened = Document::open_file(&file_path).unwrap();
    assert_eq!(
        format_status_bar(&opened),
        "LUMEN | main.rs | Rust | Ln 1, Col 1 | UTF-8"
    );

    opened.set_cursor_line_col(0, 9);
    assert_eq!(
        format_status_bar(&opened),
        "LUMEN | main.rs | Rust | Ln 1, Col 10 | UTF-8"
    );
}
