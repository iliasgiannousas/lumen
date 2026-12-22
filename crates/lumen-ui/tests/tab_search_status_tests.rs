use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{Document, TabInfo};
use lumen_ui::editor_view::{
    EditorView, LINE_HEIGHT_LOGICAL, LspStatus, MONO_CELL_WIDTH_LOGICAL, STATUS_BAR_HEIGHT_LOGICAL,
    TAB_BAR_HEIGHT_LOGICAL, TOP_PAD_LOGICAL, compute_highlight_rect_px, compute_underline_rect_px,
    format_status_bar_full, format_status_bar_with_lsp,
};
use lumen_ui::search_overlay::{SearchOverlayAction, SearchOverlayState};
use lumen_ui::tabs::{MIN_TAB_W_LOGICAL, TabBarLayout};
use lumen_ui::theme::{
    ACCENT, ACCENT_SOFT, BORDER, SEARCH_ACTIVE_MATCH_BG, SEARCH_MATCH_BG, SURFACE, TEXT_MUTED,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lumen_ui_m4_{prefix}_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_tab(index: usize, name: &str, is_dirty: bool, is_active: bool) -> TabInfo {
    TabInfo {
        index,
        tab_id: (index + 1) as u64,
        file_name: name.to_string(),
        is_dirty,
        is_active,
    }
}

#[test]
fn tab_bar_layout_geometry_hidpi_and_hit_testing() {
    let tabs = vec![
        make_tab(0, "main.rs", false, false),
        make_tab(1, "lib.rs", true, true),
        make_tab(2, "Cargo.toml", false, false),
    ];

    for (scale, expected_h, expected_underline_h) in [
        (1.0_f32, 28.0_f32, 2.0_f32),
        (1.5_f32, 42.0_f32, 3.0_f32),
        (2.0_f32, 56.0_f32, 4.0_f32),
    ] {
        let screen_w = 1280.0 * scale;
        let layout = TabBarLayout::compute(&tabs, screen_w, scale);

        assert_eq!(layout.bar_rect_px, [0.0, 0.0, screen_w, expected_h]);
        assert_eq!(
            layout.bottom_border_rect_px,
            [0.0, expected_h - 1.0, screen_w, 1.0]
        );
        assert_eq!(layout.items.len(), 3);

        for (idx, item) in layout.items.iter().enumerate() {
            assert_eq!(item.index, idx);
            assert_eq!(item.rect_px[1], 0.0);
            assert_eq!(item.rect_px[3], expected_h);
            assert_eq!(item.separator_rect_px[2], 1.0);
            assert_eq!(item.separator_rect_px[3], expected_h);
            if idx == 1 {
                let underline = item.underline_rect_px.expect("active tab underline");
                assert_eq!(underline[0], item.rect_px[0]);
                assert_eq!(underline[1], expected_h - expected_underline_h);
                assert_eq!(underline[2], item.rect_px[2]);
                assert_eq!(underline[3], expected_underline_h);
            } else {
                assert_eq!(item.underline_rect_px, None);
            }

            // Clicking inside the middle of each tab hits its index.
            let mid_x = item.rect_px[0] + item.rect_px[2] * 0.5;
            let mid_y = expected_h * 0.5;
            assert_eq!(layout.hit_test(mid_x, mid_y), Some(idx));
        }

        // Below tab bar or outside bounds returns None.
        assert_eq!(layout.hit_test(10.0, expected_h), None);
        assert_eq!(layout.hit_test(10.0, expected_h + 10.0), None);
        assert_eq!(layout.hit_test(10.0, -1.0), None);
        assert_eq!(layout.hit_test(-1.0, 5.0), None);
        assert_eq!(layout.hit_test(screen_w + 1.0, 5.0), None);
        assert_eq!(layout.hit_test(f32::NAN, 5.0), None);
        assert_eq!(layout.hit_test(10.0, f32::INFINITY), None);
    }
}

#[test]
fn tab_bar_dirty_indicator_reservation_and_utf8_truncation() {
    // Mix multi-byte UTF-8 scalars (accented, CJK, 4-byte emoji) so truncation must
    // split strictly on scalar boundaries without panicking.
    let utf8_name = "café_日本語_🦀_very_long_module_name_implementation.rs";
    let tabs = vec![
        make_tab(0, utf8_name, true, true),
        make_tab(1, utf8_name, false, false),
    ];

    for scale in [1.0_f32, 1.5_f32] {
        let layout = TabBarLayout::compute(&tabs, 1280.0 * scale, scale);
        assert_eq!(layout.items.len(), 2);

        let dirty_item = &layout.items[0];
        let clean_item = &layout.items[1];
        assert!(dirty_item.is_dirty);
        assert!(dirty_item.truncated_name.ends_with("..."));
        assert!(clean_item.truncated_name.ends_with("..."));

        // Dirty tab reserves 2 cells for " •" before truncating file_name.
        assert!(
            dirty_item.truncated_name.chars().count() < clean_item.truncated_name.chars().count(),
            "dirty tab should reserve space for ' •' before truncation"
        );

        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let total_dirty_chars = dirty_item.truncated_name.chars().count() + 2; // " •"
        let avail_px = (dirty_item.bounds_px[2] - dirty_item.bounds_px[0]) as f32;
        assert!(
            total_dirty_chars as f32 * cell_w <= avail_px + 1.0,
            "dirty indicator overflowed bounds: total_chars={total_dirty_chars}, avail_px={avail_px}"
        );
    }
}

#[test]
fn tab_bar_narrow_320x200_windows_around_active_tab() {
    for active_idx in [0usize, 5, 9] {
        let tabs: Vec<TabInfo> = (0..10)
            .map(|i| make_tab(i, &format!("tab_{i}.rs"), i % 2 == 0, i == active_idx))
            .collect();

        let layout = TabBarLayout::compute(&tabs, 320.0, 1.0);
        // 320 / MIN_TAB_W_LOGICAL (64) = 5 visible tabs max.
        assert_eq!(layout.items.len(), (320.0 / MIN_TAB_W_LOGICAL) as usize);

        let active_item = layout
            .items
            .iter()
            .find(|item| item.index == active_idx && item.is_active)
            .expect("active tab must stay visible inside narrow window");
        assert!(active_item.underline_rect_px.is_some());

        for item in &layout.items {
            assert!(item.rect_px[0] >= 0.0);
            assert!(item.rect_px[0] + item.rect_px[2] <= 320.0);
            assert!(item.rect_px[2] >= MIN_TAB_W_LOGICAL - 1.0);
        }

        let click_x = active_item.rect_px[0] + active_item.rect_px[2] * 0.5;
        assert_eq!(layout.hit_test(click_x, 14.0), Some(active_idx));
    }
}

#[test]
fn editor_view_top_offset_scroll_and_highlight_clipping() {
    // 1.0x and 2.0x top offset + preserved editor_bottom_logical().
    let view_1x = EditorView::new(1280, 720, 1.0);
    let m1 = view_1x.metrics(50);
    assert_eq!(m1.tab_bar_h_px, TAB_BAR_HEIGHT_LOGICAL);
    assert_eq!(m1.editor_top_y_px, 28.0);
    assert_eq!(m1.editor_bottom_y_px, 720.0 - STATUS_BAR_HEIGHT_LOGICAL);
    assert_eq!(
        view_1x.editor_bottom_logical(),
        720.0 - STATUS_BAR_HEIGHT_LOGICAL
    );
    assert_eq!(
        view_1x.editor_height_logical(),
        720.0 - TAB_BAR_HEIGHT_LOGICAL - STATUS_BAR_HEIGHT_LOGICAL
    );
    assert_eq!(view_1x.text_area_top_px(0), 28.0 + TOP_PAD_LOGICAL);

    let view_2x = EditorView::new(2560, 1440, 2.0);
    let m2 = view_2x.metrics(50);
    assert_eq!(m2.editor_top_y_px, 56.0);
    assert_eq!(
        view_2x.editor_bottom_logical(),
        720.0 - STATUS_BAR_HEIGHT_LOGICAL
    );

    // set_scroll_y_logical sanitizes NaN / inf / negative / over-max.
    let mut view = EditorView::new(800, 254, 1.0); // 28 tab + 200 editor + 26 status
    let total_lines = 40;
    view.set_scroll_y_logical(f32::NAN, total_lines);
    assert_eq!(view.scroll_y_logical(), 0.0);
    view.set_scroll_y_logical(f32::INFINITY, total_lines);
    assert_eq!(view.scroll_y_logical(), 0.0);
    view.set_scroll_y_logical(-25.0, total_lines);
    assert_eq!(view.scroll_y_logical(), 0.0);
    view.set_scroll_y_logical(99_999.0, total_lines);
    assert_eq!(
        view.scroll_y_logical(),
        view.max_scroll_logical(total_lines)
    );

    // Caret and search highlight geometry + clipping against [editor_top_y_px, editor_bottom_y_px]
    // and [text_origin_x_px, screen_w_px].
    let mut clip_view = EditorView::new(600, 254, 1.5); // tab=42px, status=39px, bottom=215px
    let cm = clip_view.metrics(total_lines);

    // Scroll so line 0 is partially above editor_top_y_px (5 logical px clipped off top).
    clip_view.set_scroll_y_logical(TOP_PAD_LOGICAL + 5.0, total_lines);
    let caret_top = clip_view.caret_rect_px(0, 16.0, total_lines).unwrap();
    assert_eq!(caret_top[1], cm.editor_top_y_px);
    assert!((caret_top[3] - (LINE_HEIGHT_LOGICAL - 5.0) * 1.5).abs() < 1e-4);

    let hl_top = compute_highlight_rect_px(&clip_view, 0, 10.0, 40.0, total_lines).unwrap();
    assert_eq!(hl_top[0], cm.text_origin_x_px + 10.0 * 1.5);
    assert_eq!(hl_top[1], cm.editor_top_y_px);
    assert!((hl_top[2] - 30.0 * 1.5).abs() < 1e-4);
    assert!((hl_top[3] - (LINE_HEIGHT_LOGICAL - 5.0) * 1.5).abs() < 1e-4);

    // Horizontal clipping against screen_w_px.
    let wide_hl = compute_highlight_rect_px(&clip_view, 1, 20.0, 2000.0, total_lines).unwrap();
    assert_eq!(wide_hl[0], cm.text_origin_x_px + 20.0 * 1.5);
    assert_eq!(wide_hl[0] + wide_hl[2], cm.screen_w_px);
    assert!(wide_hl[1] >= cm.editor_top_y_px);
    assert!(wide_hl[1] + wide_hl[3] <= cm.editor_bottom_y_px);

    // Diagnostic underline also respects editor_top_y_px offset and clipping.
    let ul = compute_underline_rect_px(&clip_view, 2, 0.0, 25.0, total_lines).unwrap();
    assert!(ul[1] >= cm.editor_top_y_px);
    assert!(ul[1] + ul[3] <= cm.editor_bottom_y_px);

    // Invalid / zero-width / offscreen highlights return None.
    assert!(compute_highlight_rect_px(&clip_view, 1, 10.0, 10.0, total_lines).is_none());
    assert!(compute_highlight_rect_px(&clip_view, 1, 20.0, 10.0, total_lines).is_none());
    assert!(compute_highlight_rect_px(&clip_view, 1, f32::NAN, 10.0, total_lines).is_none());
    assert!(compute_highlight_rect_px(&clip_view, 1, 2000.0, 2100.0, total_lines).is_none());
    assert!(compute_highlight_rect_px(&clip_view, 35, 0.0, 20.0, total_lines).is_none());
    assert!(clip_view.caret_rect_px(35, 0.0, total_lines).is_none());
}

#[test]
fn search_overlay_state_lifecycle_editing_cycling_and_layout() {
    let mut text = String::new();
    for i in 0..14 {
        text.push_str(&format!("line {i}: needle\n"));
    }
    let mut doc = Document::from_text(&text);
    let mut overlay = SearchOverlayState::new();

    assert!(!overlay.is_open());
    assert_eq!(overlay.counter_label(), "0/0");
    assert_eq!(
        overlay.layout(&EditorView::new(1280, 720, 1.0).metrics(15)),
        None
    );

    // Open with empty query.
    assert_eq!(overlay.open(&doc), None);
    assert!(overlay.is_open());
    assert_eq!(overlay.counter_label(), "0/0");

    // Control characters and newlines are ignored without dirtying query.
    assert_eq!(
        overlay.handle_text("\n\r\t\x00\x1b\x7f\u{2028}\u{2029}", &doc),
        SearchOverlayAction::None
    );
    assert_eq!(overlay.query(), "");

    // Typing "needle" populates 14 matches and selects match 0.
    let action = overlay.handle_text("needle", &doc);
    let first = match action {
        SearchOverlayAction::JumpTo(span) => span,
        other => panic!("expected JumpTo, got {other:?}"),
    };
    assert_eq!(first.line, 0);
    assert_eq!(overlay.matches().len(), 14);
    assert_eq!(overlay.counter_label(), "1/14");

    // next_match / prev_match cycle cleanly with wrap-around.
    let second = overlay.next_match().unwrap();
    assert_eq!(second.line, 1);
    assert_eq!(overlay.counter_label(), "2/14");

    assert_eq!(overlay.prev_match().unwrap().line, 0);
    assert_eq!(overlay.counter_label(), "1/14");
    assert_eq!(overlay.prev_match().unwrap().line, 13);
    assert_eq!(overlay.counter_label(), "14/14");
    assert_eq!(overlay.next_match().unwrap().line, 0);
    assert_eq!(overlay.counter_label(), "1/14");

    // Backspace down to zero-match query, then recover via backspace.
    assert_eq!(overlay.handle_text("Z", &doc), SearchOverlayAction::Redraw);
    assert_eq!(overlay.counter_label(), "0/0");
    assert!(matches!(
        overlay.handle_backspace(&doc),
        SearchOverlayAction::JumpTo(_)
    ));
    assert_eq!(overlay.query(), "needle");
    assert_eq!(overlay.counter_label(), "1/14");

    // Close via Esc preserves query; reopening selects at or after cursor.
    assert_eq!(overlay.handle_escape(), SearchOverlayAction::Closed);
    assert!(!overlay.is_open());
    assert_eq!(overlay.query(), "needle");

    doc.set_cursor_line_col(5, 0);
    let reopened = overlay.open(&doc).unwrap();
    assert!(overlay.is_open());
    assert_eq!(reopened.line, 5);
    assert_eq!(overlay.counter_label(), "6/14");

    // Editing document and calling refresh updates match list.
    doc.set_cursor_line_col(14, 0);
    doc.insert_str("line 14: NEEDLE\n");
    overlay.refresh(&doc);
    assert_eq!(overlay.matches().len(), 15);
    assert_eq!(overlay.counter_label(), "6/15");

    // Layout at 1280x720 (1x and 2x) and 320x200.
    for (w, h, scale) in [(1280, 720, 1.0), (2560, 1440, 2.0), (320, 200, 1.0)] {
        let view = EditorView::new(w, h, scale);
        let metrics = view.metrics(doc.len_lines());
        let l = overlay.layout(&metrics).expect("overlay layout when open");

        assert!(l.panel_rect_px[0] >= 0.0);
        assert!(l.panel_rect_px[0] + l.panel_rect_px[2] <= metrics.screen_w_px);
        assert!(l.panel_rect_px[1] >= metrics.editor_top_y_px);
        assert_eq!(l.border_rect_px[0], l.panel_rect_px[0] - 1.0);
        assert_eq!(l.border_rect_px[1], l.panel_rect_px[1] - 1.0);
        assert_eq!(l.border_rect_px[2], l.panel_rect_px[2] + 2.0);
        assert_eq!(l.border_rect_px[3], l.panel_rect_px[3] + 2.0);
        assert!(
            l.input_bounds_px[2] <= l.counter_bounds_px[0],
            "input bounds overlapped counter bounds at {w}x{h}@{scale}"
        );
        assert!(l.counter_bounds_px[2] <= l.panel_bounds_px[2]);
    }

    // Backspace down to empty returns Redraw on last char, then None on empty.
    for _ in 0..5 {
        assert!(matches!(
            overlay.handle_backspace(&doc),
            SearchOverlayAction::JumpTo(_)
        ));
    }
    assert_eq!(overlay.handle_backspace(&doc), SearchOverlayAction::Redraw);
    assert_eq!(overlay.query(), "");
    assert_eq!(overlay.handle_backspace(&doc), SearchOverlayAction::None);
}

#[test]
fn format_status_bar_full_with_and_without_git_branch() {
    let dir = TempDirGuard::new("status_full");
    let main_rs = dir.path.join("main.rs");
    fs::write(&main_rs, "fn main() {}\n").unwrap();

    let mut doc = Document::open_file(&main_rs).unwrap();
    doc.set_cursor_line_col(0, 3);
    let ready = LspStatus::Ready { error_count: 0 };
    let err_status = LspStatus::Ready { error_count: 2 };

    // Branch present: main and slashed branch name.
    assert_eq!(
        format_status_bar_full(&doc, Some("main"), &ready, None),
        "LUMEN | main | main.rs | Rust | Ln 1, Col 4 | UTF-8 | LSP: ready"
    );
    assert_eq!(
        format_status_bar_full(
            &doc,
            Some("feat/milestone-4"),
            &err_status,
            Some("unused\nvar")
        ),
        "LUMEN | feat/milestone-4 | main.rs | Rust | Ln 1, Col 4 | UTF-8 | LSP: err (2) | unused var"
    );

    // Branch None, empty, or whitespace-only falls back identically to format_status_bar_with_lsp.
    let expected_no_branch = format_status_bar_with_lsp(&doc, &ready, Some("note"));
    assert_eq!(
        format_status_bar_full(&doc, None, &ready, Some("note")),
        expected_no_branch
    );
    assert_eq!(
        format_status_bar_full(&doc, Some(""), &ready, Some("note")),
        expected_no_branch
    );
    assert_eq!(
        format_status_bar_full(&doc, Some("   \t\n "), &ready, Some("note")),
        expected_no_branch
    );
    assert!(!expected_no_branch.contains("LUMEN |  |"));
}

#[test]
fn theme_milestone4_minimal_amber_tokens_match_spec() {
    assert_eq!(SURFACE.to_srgb_bytes(), [0x16, 0x19, 0x22]); // #161922
    assert_eq!(BORDER.to_srgb_bytes(), [0x24, 0x29, 0x38]); // #242938
    assert_eq!(ACCENT.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]); // #F59E0B
    assert_eq!(ACCENT_SOFT.to_srgb_bytes(), [0xFD, 0xE6, 0x8A]); // #FDE68A
    assert_eq!(TEXT_MUTED.to_srgb_bytes(), [0x64, 0x74, 0x8B]); // #64748B

    // Search match highlight: #F59E0B at 20% alpha (51/255 = 0.20)
    assert_eq!(SEARCH_MATCH_BG.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]);
    assert_eq!(SEARCH_MATCH_BG.a, 51);
    assert!((SEARCH_MATCH_BG.to_gpu_rgba(false)[3] - 0.20).abs() < 0.005);

    // Search active match highlight: #F59E0B at 45% alpha (115/255 ≈ 0.451)
    assert_eq!(SEARCH_ACTIVE_MATCH_BG.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]);
    assert_eq!(SEARCH_ACTIVE_MATCH_BG.a, 115);
    assert!((SEARCH_ACTIVE_MATCH_BG.to_gpu_rgba(false)[3] - 0.45).abs() < 0.005);
}
