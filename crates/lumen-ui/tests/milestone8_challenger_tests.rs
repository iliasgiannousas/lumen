use lumen_core::{Document, SplitAxis};
use lumen_term::{TermInputMode, TerminalScreen};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, LspStatus, TERMINAL_MIN_HEIGHT_LOGICAL,
    compute_highlight_rect_px_in_pane, compute_underline_rect_px_in_pane,
    format_status_bar_with_git_diff,
};
use lumen_ui::terminal_view::{
    TerminalGridMetrics, TerminalSelection, is_terminal_toggle_shortcut, winit_key_to_term_bytes,
};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

fn assert_rect_valid(rect: [f32; 4], name: &str) {
    for (i, v) in rect.iter().enumerate() {
        assert!(v.is_finite(), "{name}[{i}] is not finite: {v}");
    }
    assert!(rect[2] >= 0.0, "{name} width negative: {}", rect[2]);
    assert!(rect[3] >= 0.0, "{name} height negative: {}", rect[3]);
}

#[test]
fn terminal_layout_split_panes_extreme_viewports_and_clipping() {
    for &(w, h) in &[(0u32, 0u32), (1, 1), (100, 80), (320, 200), (1280, 720)] {
        for &scale in &[1.0f64, 2.0, 3.0] {
            for &sidebar in &[false, true] {
                for &axis in &[SplitAxis::Vertical, SplitAxis::Horizontal] {
                    let mut view = EditorView::new(w, h, scale);
                    view.set_sidebar(sidebar, 240.0);
                    view.set_terminal(true, 220.0);

                    // Single pane consistency between editor_height_logical() and pane[0]
                    let single = view.metrics(200);
                    assert!(single.terminal_visible);
                    assert!(single.panes_bottom_y_px >= single.editor_top_y_px);
                    assert_eq!(single.panes[0].editor_bottom_y_px, single.panes_bottom_y_px);
                    assert!(
                        (view.editor_height_logical()
                            - view.editor_height_logical_for_pane(&single.panes[0]))
                        .abs()
                            < 1e-3,
                        "single-pane height mismatch at ({w},{h}) scale={scale}"
                    );

                    let split = view.metrics_for_panes(Some((axis, 0.5, 1)), [200, 12000]);
                    assert_rect_valid(split.sidebar_rect_px, "sidebar_rect_px");
                    assert_rect_valid(split.terminal_rect_px, "terminal_rect_px");
                    assert_rect_valid(split.terminal_border_rect_px, "terminal_border_rect_px");
                    assert_rect_valid(split.terminal_header_rect_px, "terminal_header_rect_px");
                    assert_rect_valid(split.terminal_body_rect_px, "terminal_body_rect_px");
                    assert_rect_valid(
                        split.terminal_resize_handle_rect_px,
                        "terminal_resize_handle_rect_px",
                    );

                    // Sidebar extends full height down to status bar even when terminal is visible
                    if sidebar && split.sidebar_w_px > 0.0 {
                        assert_eq!(
                            split.sidebar_rect_px[1] + split.sidebar_rect_px[3],
                            split.editor_bottom_y_px
                        );
                        assert!(split.terminal_rect_px[0] >= split.sidebar_w_px);
                    }

                    for (idx, p) in split.panes.iter().enumerate() {
                        assert_rect_valid(p.pane_rect_px, &format!("pane[{idx}]"));
                        assert_rect_valid(p.diff_strip, &format!("pane[{idx}].diff_strip"));
                        assert!(p.editor_bottom_y_px <= split.panes_bottom_y_px + 0.01);
                        if p.gutter_w_px > 0.0 {
                            assert_eq!(p.diff_strip[0] + p.diff_strip[2], p.gutter_border[0]);
                            assert!(p.text_origin_x_px >= p.gutter_border[0]);
                        }
                        if let Some(hl) =
                            compute_highlight_rect_px_in_pane(&view, p, 0.0, 0, 0.0, 9999.0)
                        {
                            assert!(hl[1] + hl[3] <= split.panes_bottom_y_px + 0.01);
                        }
                        if let Some(ul) =
                            compute_underline_rect_px_in_pane(&view, p, 0.0, 0, 0.0, 9999.0)
                        {
                            assert!(ul[1] + ul[3] <= split.panes_bottom_y_px + 0.01);
                        }
                        if let Some(caret) = view.caret_rect_px_in_pane(0.0, p, 0, 0.0, 2.0) {
                            assert!(caret[1] + caret[3] <= split.panes_bottom_y_px + 0.01);
                        }
                    }

                    let grid = TerminalGridMetrics::compute(
                        split.terminal_body_rect_px,
                        14.0,
                        20.0,
                        None,
                        scale as f32,
                    );
                    assert!(grid.rows >= 1);
                    assert!(grid.cols >= 1);
                    assert!(grid.body_bounds_px[0] <= grid.body_bounds_px[2]);
                    assert!(grid.body_bounds_px[1] <= grid.body_bounds_px[3]);
                }
            }
        }
    }

    // Horizontal split ratio calculation uses panes_bottom_y_px (above terminal), not full screen height
    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_terminal(true, 220.0);
    let m = view.metrics_for_panes(Some((SplitAxis::Horizontal, 0.5, 0)), [50, 50]);
    let at_half = m
        .split_ratio_from_cursor(500.0, m.panes_bottom_y_px * 0.5)
        .unwrap();
    assert!((at_half - 0.5).abs() < 1e-4);
    assert!(m.terminal_height_from_cursor(f32::NAN).is_none());
    assert!(m.terminal_height_from_cursor(f32::INFINITY).is_none());
    assert_eq!(
        m.terminal_height_from_cursor(m.editor_bottom_y_px + 50.0),
        Some(TERMINAL_MIN_HEIGHT_LOGICAL)
    );
}

#[test]
fn terminal_grid_metrics_nonfinite_sanitization_and_hit_testing() {
    let grid = TerminalGridMetrics::compute(
        [f32::NAN, -10.0, 0.0, f32::INFINITY],
        f32::NAN,
        -5.0,
        Some(f32::INFINITY),
        0.0,
    );
    assert_eq!(grid.rows, 1);
    assert_eq!(grid.cols, 1);
    assert!(grid.cell_w_px.is_finite() && grid.cell_w_px >= 1.0);
    assert!(grid.cell_h_px.is_finite() && grid.cell_h_px >= 1.0);
    assert_eq!(grid.pixel_to_cell(f32::NAN, 10.0), None);
    assert_eq!(grid.pixel_to_cell_clamped(10.0, f32::INFINITY), None);
    assert_eq!(grid.pixel_to_cell_clamped(0.0, 0.0), None);

    let normal = TerminalGridMetrics::compute([10.0, 20.0, 300.0, 200.0], 14.0, 20.0, None, 1.0);
    assert_eq!(normal.pixel_to_cell(10.0 + 300.0, 20.0 + 50.0), None);
    assert_eq!(
        normal.pixel_to_cell_clamped(10.0 + 300.0, 20.0 + 50.0),
        None
    );
    assert!(
        normal
            .pixel_to_cell_clamped(10.0 + 299.5, 20.0 + 199.5)
            .is_some()
    );
}

#[test]
fn terminal_selection_wide_chars_and_partial_ranges() {
    // Wide CJK characters + gaps + reverse selection
    let mut screen = TerminalScreen::new(4, 24, 50);
    screen.process_bytes("a中文b   end".as_bytes());
    let snap = screen.snapshot_visible_rows();

    // Selecting "中文b" (cols 1..6)
    let full_wide = TerminalSelection::extract_selected_text(&snap, ((0, 1), (0, 6)));
    assert_eq!(full_wide, "中文b");

    // Empty/degenerate ranges and out-of-bounds rows
    assert_eq!(
        TerminalSelection::extract_selected_text(&snap, ((0, 2), (0, 2))),
        ""
    );
    assert_eq!(
        TerminalSelection::extract_selected_text(&snap, ((99, 0), (100, 5))),
        ""
    );
}

#[test]
fn terminal_selection_emoji_wide_and_combining_mark_column_alignment() {
    // Non-CJK wide symbol/emoji (e.g., U+231A '⌚' or U+2705 '✅') and combining mark ('e\u{0301}')
    let mut edge_screen = TerminalScreen::new(2, 20, 10);
    edge_screen.process_bytes("⌚xy\r\ne\u{0301}ab".as_bytes());
    let edge_snap = edge_screen.snapshot_visible_rows();

    // Row 0: '⌚' occupies cols 0..2 in vt100, 'x' at col 2, 'y' at col 3 -> cols 2..4 must be "xy"
    let watch_after = TerminalSelection::extract_selected_text(&edge_snap, ((0, 2), (0, 4)));
    // Row 1: "e\u{0301}" occupies col 0, 'a' at col 1, 'b' at col 2 -> cols 1..3 must be "ab"
    let combining_after = TerminalSelection::extract_selected_text(&edge_snap, ((1, 1), (1, 3)));

    assert_eq!(
        (watch_after.as_str(), combining_after.as_str()),
        ("xy", "ab"),
        "column alignment drifted for non-CJK wide char or combining mark"
    );
}

#[test]
fn terminal_selection_tricky_slice_columns_edge_cases() {
    // 1. Partial selection splitting a wide emoji at col 1 of 2 (and col 0 of 2)
    let mut split_screen = TerminalScreen::new(2, 20, 10);
    split_screen.process_bytes("⌚xy".as_bytes());
    let split_snap = split_screen.snapshot_visible_rows();
    // Wide char '⌚' occupies cols 0..2; starting at col 1 includes the split glyph + 'x'
    assert_eq!(
        TerminalSelection::extract_selected_text(&split_snap, ((0, 1), (0, 3))),
        "⌚x"
    );
    assert_eq!(
        TerminalSelection::extract_selected_text(&split_snap, ((0, 0), (0, 1))),
        "⌚"
    );
    assert_eq!(
        TerminalSelection::extract_selected_text(&split_snap, ((0, 1), (0, 2))),
        "⌚"
    );

    // 2. Variation selector & ZWJ clusters
    let mut cluster_screen = TerminalScreen::new(3, 24, 10);
    cluster_screen.process_bytes("👍\u{FE0F}z\r\na\u{200D}bz\r\n👩\u{200D}🔬q".as_bytes());
    let cluster_snap = cluster_screen.snapshot_visible_rows();
    let r0_full = TerminalSelection::extract_selected_text(&cluster_snap, ((0, 0), (0, 24)));
    assert!(
        r0_full.ends_with('z') && r0_full.contains('👍'),
        "row0={r0_full:?}"
    );
    let r1_full = TerminalSelection::extract_selected_text(&cluster_snap, ((1, 0), (1, 24)));
    assert!(r1_full.ends_with('z'), "row1={r1_full:?}");
    let r2_full = TerminalSelection::extract_selected_text(&cluster_snap, ((2, 0), (2, 24)));
    assert!(r2_full.ends_with('q'), "row2={r2_full:?}");

    // 3. Styled trailing spaces are trimmed cleanly by extract_selected_text
    let mut styled_screen = TerminalScreen::new(2, 20, 10);
    styled_screen.process_bytes(b"\x1b[32mhi   \x1b[0m   ");
    let styled_snap = styled_screen.snapshot_visible_rows();
    assert_eq!(
        TerminalSelection::extract_selected_text(&styled_snap, ((0, 0), (0, 10))),
        "hi"
    );

    // 4. Multi-row selection across blank row & cursor-positioned gap, plus reverse selection
    let mut multi_screen = TerminalScreen::new(4, 20, 10);
    multi_screen.process_bytes(b"top  mid\r\n\r\n\x1b[3;3Hbot");
    let multi_snap = multi_screen.snapshot_visible_rows();
    let forward = TerminalSelection::extract_selected_text(&multi_snap, ((0, 0), (2, 5)));
    let reverse = TerminalSelection::extract_selected_text(&multi_snap, ((2, 5), (0, 0)));
    assert_eq!(forward, "top  mid\n\n  bot");
    assert_eq!(reverse, forward);

    // Selection starting mid-gap before a run preserves remaining gap spaces
    assert_eq!(
        TerminalSelection::extract_selected_text(&multi_snap, ((2, 1), (2, 5))),
        " bot"
    );
}

#[test]
fn winit_key_translation_edge_cases_and_status_bar_sanitization() {
    let ctrl = ModifiersState::CONTROL;
    let shift = ModifiersState::SHIFT;
    let alt = ModifiersState::ALT;
    let normal = TermInputMode::default();
    let app = TermInputMode {
        application_cursor: true,
        bracketed_paste: true,
    };

    // Ctrl+C emits 0x03 even if text is None or "\x03"
    assert_eq!(
        winit_key_to_term_bytes(&Key::Character("c".into()), None, None, ctrl, normal),
        Some(vec![0x03])
    );
    assert_eq!(
        winit_key_to_term_bytes(
            &Key::Character("C".into()),
            None,
            Some("\x03"),
            ctrl,
            normal
        ),
        Some(vec![0x03])
    );
    // Ctrl+Alt+C emits ESC + 0x03
    assert_eq!(
        winit_key_to_term_bytes(&Key::Character("c".into()), None, None, ctrl | alt, normal),
        Some(vec![0x1B, 0x03])
    );
    // Modified arrow under application_cursor uses CSI 1;{m} rather than SS3
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::ArrowUp), None, None, shift, app),
        Some(b"\x1b[1;2A".to_vec())
    );
    // Alt+Enter and Alt+Backspace
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::Enter), None, None, alt, normal),
        Some(b"\x1b\r".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::Backspace), None, None, alt, normal),
        Some(b"\x1b\x7f".to_vec())
    );
    // Toggle shortcut rejects Super+`
    assert!(!is_terminal_toggle_shortcut(
        &Key::Character("`".into()),
        Some(PhysicalKey::Code(KeyCode::Backquote)),
        ctrl | ModifiersState::SUPER
    ));

    // Status bar sanitizes control characters in git branch and hides empty diff summary
    let doc = Document::from_text("fn main() {}\n");
    let bar = format_status_bar_with_git_diff(
        &doc,
        Some("feat/\nbad\rbranch"),
        Some((1, 0, 2)),
        &LspStatus::Off,
        None,
    );
    assert!(!bar.contains('\n') && !bar.contains('\r'));
    assert!(bar.contains("+1 -2"));
    assert_ne!(FocusTarget::Terminal, FocusTarget::Search);
}
