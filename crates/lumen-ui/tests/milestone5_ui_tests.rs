use lumen_core::Document;
use lumen_ui::editor_view::{
    EditorView, LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL, SelectionLineSegment,
    TOP_PAD_LOGICAL, compute_highlight_rect_px, compute_selection_line_segments,
};
use lumen_ui::theme::{SELECTION_ACTIVE_BG, SELECTION_INACTIVE_BG};

#[test]
fn pixel_to_line_col_accounts_for_dpi_gutter_tabbar_and_scroll() {
    let mut text = String::from("hello world\nsecond line\nthird line\nfourth line");
    for i in 4..40 {
        text.push_str(&format!("\nline {i}"));
    }
    let doc = Document::from_text(&text);
    let mut view = EditorView::new(1280, 720, 2.0);
    let metrics = view.metrics(doc.len_lines());

    // Click at exact origin of line 0, col 0
    let x0 = metrics.text_origin_x_px as f64;
    let y0 = (metrics.editor_top_y_px + TOP_PAD_LOGICAL * metrics.scale_factor + 1.0) as f64;
    assert_eq!(view.pixel_to_line_col(&doc, x0, y0), (0, 0));
    assert_eq!(view.pixel_to_char_index(&doc, x0, y0), 0);

    // Click at line 1, col 3
    let x3 =
        (metrics.text_origin_x_px + 3.0 * MONO_CELL_WIDTH_LOGICAL * metrics.scale_factor) as f64;
    let y1 = (metrics.editor_top_y_px
        + (TOP_PAD_LOGICAL + 1.5 * LINE_HEIGHT_LOGICAL) * metrics.scale_factor) as f64;
    assert_eq!(view.pixel_to_line_col(&doc, x3, y1), (1, 3));
    assert_eq!(view.pixel_to_char_index(&doc, x3, y1), 12 + 3);

    // Scroll down by 1 line -> same y1 now maps to line 2
    view.set_scroll_y_logical(LINE_HEIGHT_LOGICAL, doc.len_lines());
    assert_eq!(view.pixel_to_line_col(&doc, x3, y1), (2, 3));

    // Clicking inside gutter clamps col to 0
    assert_eq!(view.pixel_to_line_col(&doc, 4.0, y1), (2, 0));
}

#[test]
fn selection_line_segments_cover_multiline_and_clip_to_visible_range() {
    let mut doc = Document::from_text("alpha\nbeta\ngamma\ndelta");
    doc.set_cursor_char(2, false); // line 0, col 2 ('p')
    doc.set_cursor_char(14, true); // line 2, col 3 ('m')

    let all_segs = compute_selection_line_segments(&doc, 0..4);
    assert_eq!(
        all_segs,
        vec![
            SelectionLineSegment {
                line: 0,
                col_start: 2,
                col_end: 5,
                extends_past_eol: true,
            },
            SelectionLineSegment {
                line: 1,
                col_start: 0,
                col_end: 4,
                extends_past_eol: true,
            },
            SelectionLineSegment {
                line: 2,
                col_start: 0,
                col_end: 3,
                extends_past_eol: false,
            },
        ]
    );

    // Clipped to visible range 1..2
    let clipped = compute_selection_line_segments(&doc, 1..2);
    assert_eq!(
        clipped,
        vec![SelectionLineSegment {
            line: 1,
            col_start: 0,
            col_end: 4,
            extends_past_eol: true,
        }]
    );
}

#[test]
fn selection_quad_clips_to_editor_canvas_bounds() {
    let view = EditorView::new(400, 200, 1.0);
    let metrics = view.metrics(10);
    let rect = compute_highlight_rect_px(&view, 0, 0.0, 5000.0, 10).unwrap();
    assert!((rect[0] - metrics.text_origin_x_px).abs() < 1e-4);
    assert!(rect[1] >= metrics.editor_top_y_px);
    assert!((rect[0] + rect[2] - metrics.screen_w_px).abs() < 1e-4);
    assert!(rect[1] + rect[3] <= metrics.editor_bottom_y_px);
}

#[test]
fn selection_theme_tokens_match_warm_amber_additions() {
    assert_eq!(SELECTION_ACTIVE_BG.to_srgb_bytes(), [0x38, 0xBD, 0xF8]);
    assert_eq!(SELECTION_ACTIVE_BG.a, 56);
    assert_eq!(SELECTION_INACTIVE_BG.to_srgb_bytes(), [0x24, 0x29, 0x38]);
    assert_eq!(SELECTION_INACTIVE_BG.a, 204);
}
