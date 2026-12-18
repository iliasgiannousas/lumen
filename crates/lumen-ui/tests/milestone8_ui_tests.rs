use std::fs;
use std::path::PathBuf;

use lumen_core::{Document, SplitAxis};
use lumen_term::{TermInputMode, TerminalScreen};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, GUTTER_DIFF_STRIP_W_LOGICAL, LspStatus,
    TERMINAL_HEADER_HEIGHT_LOGICAL, TERMINAL_MIN_HEIGHT_LOGICAL, format_diff_summary,
    format_status_bar_with_git_diff,
};
use lumen_ui::terminal_view::{
    TerminalGridMetrics, TerminalSelection, is_terminal_toggle_shortcut, winit_key_to_term_bytes,
};
use lumen_ui::theme::{DIFF_ADDED, DIFF_DELETED, DIFF_MODIFIED, TERMINAL_BG, TERMINAL_DEFAULT_FG};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

#[test]
fn layout_metrics_terminal_geometry_sidebar_splits_diff_strip_and_clamping() {
    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 240.0);

    // Terminal hidden: panes extend down to editor_bottom_y_px; diff_strip reserved in gutter.
    let hidden = view.metrics(120);
    assert!(!hidden.terminal_visible);
    assert_eq!(hidden.panes_bottom_y_px, hidden.editor_bottom_y_px);
    assert_eq!(hidden.terminal_rect_px[3], 0.0);
    assert_eq!(hidden.panes[0].editor_bottom_y_px, hidden.editor_bottom_y_px);
    assert_eq!(
        hidden.panes[0].diff_strip[2],
        GUTTER_DIFF_STRIP_W_LOGICAL
    );
    assert_eq!(
        hidden.panes[0].diff_strip[0] + hidden.panes[0].diff_strip[2],
        hidden.panes[0].gutter_border[0]
    );
    assert!(hidden.panes[0].text_origin_x_px > hidden.panes[0].gutter_border[0]);

    let full_editor_h = view.editor_height_logical();
    assert!((full_editor_h - view.editor_height_logical_for_pane(&hidden.panes[0])).abs() < 1e-4);

    // Terminal visible: sidebar keeps full height down to status bar; single pane shrinks cleanly.
    view.set_terminal(true, 220.0);
    let visible = view.metrics(120);
    assert!(visible.terminal_visible);
    assert_eq!(
        visible.sidebar_rect_px[1] + visible.sidebar_rect_px[3],
        visible.editor_bottom_y_px
    );
    assert_eq!(
        visible.panes_bottom_y_px,
        visible.editor_bottom_y_px - 220.0
    );
    assert_eq!(visible.panes[0].editor_bottom_y_px, visible.panes_bottom_y_px);
    assert_eq!(visible.terminal_rect_px[0], visible.sidebar_w_px + 1.0);
    assert_eq!(visible.terminal_rect_px[1], visible.panes_bottom_y_px);
    assert_eq!(visible.terminal_rect_px[3], 220.0);
    assert_eq!(visible.terminal_border_rect_px[3], 1.0);
    assert_eq!(
        visible.terminal_header_rect_px[3],
        TERMINAL_HEADER_HEIGHT_LOGICAL
    );
    assert_eq!(
        visible.terminal_body_rect_px[3],
        220.0 - 1.0 - TERMINAL_HEADER_HEIGHT_LOGICAL
    );

    let shrunk_editor_h = view.editor_height_logical();
    assert!((shrunk_editor_h - view.editor_height_logical_for_pane(&visible.panes[0])).abs() < 1e-4);
    assert!((full_editor_h - shrunk_editor_h - 220.0).abs() < 1e-4);

    // Split panes (Vertical and Horizontal) both shrink cleanly above terminal.
    for axis in [SplitAxis::Vertical, SplitAxis::Horizontal] {
        let split_m = view.metrics_for_panes(Some((axis, 0.5, 1)), [120, 120]);
        assert_eq!(split_m.pane_count, 2);
        assert_eq!(
            split_m.sidebar_rect_px[1] + split_m.sidebar_rect_px[3],
            split_m.editor_bottom_y_px
        );
        for p in &split_m.panes {
            assert!(p.editor_bottom_y_px <= split_m.panes_bottom_y_px);
            assert!(p.diff_strip[2] > 0.0);
        }
        assert_eq!(split_m.panes[1].editor_bottom_y_px, split_m.panes_bottom_y_px);
        let div = split_m.split_divider.expect("split divider");
        assert!(div.line_rect_px[1] + div.line_rect_px[3] <= split_m.panes_bottom_y_px);
    }

    // Hiding line numbers zeros out diff_strip cleanly.
    view.set_show_line_numbers(false);
    let no_nums = view.metrics(120);
    assert_eq!(no_nums.panes[0].diff_strip, [0.0; 4]);
    view.set_show_line_numbers(true);

    // Hit-testing & terminal_height_from_cursor clamping (100..=0.55*screen_h).
    let max_allowed = 720.0 * 0.55;
    assert_eq!(visible.terminal_height_from_cursor(0.0), Some(max_allowed));
    assert_eq!(
        visible.terminal_height_from_cursor(visible.editor_bottom_y_px - 10.0),
        Some(TERMINAL_MIN_HEIGHT_LOGICAL)
    );
    assert!(visible.contains_terminal(
        visible.terminal_rect_px[0] + 10.0,
        visible.terminal_rect_px[1] + 5.0
    ));
    assert!(visible.contains_terminal_body(
        visible.terminal_body_rect_px[0] + 10.0,
        visible.terminal_body_rect_px[1] + 5.0
    ));
    assert!(!visible.contains_terminal_body(
        visible.terminal_header_rect_px[0] + 10.0,
        visible.terminal_header_rect_px[1] + 5.0
    ));
    assert!(visible.contains_terminal_resize_handle(
        visible.terminal_rect_px[0] + 10.0,
        visible.panes_bottom_y_px
    ));
    assert!(visible.contains_editor_area(
        visible.panes[0].editor[0] + 10.0,
        visible.panes[0].editor_top_y_px + 10.0
    ));
    assert!(!visible.contains_editor_area(
        visible.terminal_body_rect_px[0] + 10.0,
        visible.terminal_body_rect_px[1] + 10.0
    ));

    // Tiny viewports never produce negative dimensions or underflowed pane bounds.
    for (w, h) in [(0u32, 0u32), (1, 1), (100, 80)] {
        view.resize(w, h, 1.0, 50);
        let tiny = view.metrics(50);
        assert!(tiny.panes_bottom_y_px >= tiny.editor_top_y_px);
        assert!(tiny.panes[0].editor[2] >= 0.0 && tiny.panes[0].editor[3] >= 0.0);
        assert!(tiny.terminal_rect_px[2] >= 0.0 && tiny.terminal_rect_px[3] >= 0.0);
        assert!(tiny.terminal_header_rect_px[3] >= 0.0);
        assert!(tiny.terminal_body_rect_px[3] >= 0.0);
    }

    assert_ne!(FocusTarget::Terminal, FocusTarget::Editor);
}

#[test]
fn terminal_grid_metrics_and_selection_extraction() {
    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_terminal(true, 220.0);
    let m_full = view.metrics(10);
    let grid_full = TerminalGridMetrics::compute(
        m_full.terminal_body_rect_px,
        14.0,
        20.0,
        None,
        1.0,
    );
    assert!(grid_full.rows >= 8);
    assert!(grid_full.cols >= 80);

    // Toggling sidebar reduces available terminal width & cols without changing rows.
    view.set_sidebar(true, 240.0);
    let m_sb = view.metrics(10);
    let grid_sb = TerminalGridMetrics::compute(
        m_sb.terminal_body_rect_px,
        14.0,
        20.0,
        None,
        1.0,
    );
    assert_eq!(grid_sb.rows, grid_full.rows);
    assert!(grid_sb.cols < grid_full.cols);

    // pixel_to_cell excludes padding while pixel_to_cell_clamped includes padding inside body.
    let [bx, by, _, _] = grid_sb.body_rect_px;
    assert_eq!(grid_sb.pixel_to_cell(bx + 1.0, by + 1.0), None);
    assert_eq!(
        grid_sb.pixel_to_cell_clamped(bx + 1.0, by + 1.0),
        Some((0, 0))
    );
    assert_eq!(grid_sb.pixel_to_cell_clamped(bx - 1.0, by + 1.0), None);
    assert_eq!(
        grid_sb.pixel_to_cell(
            grid_sb.origin_x_px + 2.5 * grid_sb.cell_w_px,
            grid_sb.origin_y_px + 1.5 * grid_sb.cell_h_px
        ),
        Some((1, 2))
    );

    // Drag selection (reverse drag), quad generation, and extracted text trimming.
    let mut sel = TerminalSelection::new();
    sel.start(1, 5);
    assert!(!sel.is_active());
    sel.update(0, 3);
    assert!(sel.is_active());
    assert_eq!(sel.normalized_range(), Some(((0, 3), (1, 5))));
    let quads = sel.selection_quads(&grid_sb);
    assert_eq!(quads.len(), 2);
    for q in &quads {
        assert!(q[2] > 0.0 && q[3] > 0.0);
        assert!(q[0] >= bx && q[1] >= by);
    }

    let mut screen = TerminalScreen::new(4, 24, 50);
    screen.process_bytes(b"012hello world   \r\nABCDE");
    let snap = screen.snapshot_visible_rows();
    let extracted = TerminalSelection::extract_selected_text(&snap, ((0, 3), (1, 4)));
    assert_eq!(extracted, "hello world\nABCD");
}

#[test]
fn terminal_key_translation_and_toggle_shortcut() {
    let ctrl = ModifiersState::CONTROL;
    let alt = ModifiersState::ALT;
    let shift = ModifiersState::SHIFT;
    let none = ModifiersState::empty();

    // Toggle shortcut Ctrl+` via physical Backquote or character "`"
    assert!(is_terminal_toggle_shortcut(
        &Key::Character("`".into()),
        Some(PhysicalKey::Code(KeyCode::Backquote)),
        ctrl
    ));
    assert!(is_terminal_toggle_shortcut(
        &Key::Character("a".into()),
        Some(PhysicalKey::Code(KeyCode::Backquote)),
        ctrl
    ));
    assert!(is_terminal_toggle_shortcut(
        &Key::Character("`".into()),
        None,
        ctrl
    ));
    assert!(!is_terminal_toggle_shortcut(
        &Key::Character("`".into()),
        Some(PhysicalKey::Code(KeyCode::Backquote)),
        ctrl | shift
    ));
    assert!(!is_terminal_toggle_shortcut(
        &Key::Character("`".into()),
        Some(PhysicalKey::Code(KeyCode::Backquote)),
        ctrl | alt
    ));

    let normal = TermInputMode::default();
    let app = TermInputMode {
        application_cursor: true,
        bracketed_paste: false,
    };

    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::Space), None, Some(" "), ctrl, normal),
        Some(vec![0x00])
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::Space), None, Some(" "), alt, normal),
        Some(b"\x1b ".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Character("f".into()), None, None, alt, normal),
        Some(b"\x1bf".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Character("c".into()), None, None, ctrl, normal),
        Some(vec![0x03])
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Character("d".into()), None, None, ctrl, normal),
        Some(vec![0x04])
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::ArrowUp), None, None, none, normal),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::ArrowUp), None, None, none, app),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(&Key::Named(NamedKey::Tab), None, None, shift, normal),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        winit_key_to_term_bytes(
            &Key::Character("a".into()),
            None,
            Some("a"),
            ModifiersState::SUPER,
            normal
        ),
        None
    );
}

#[test]
fn status_bar_diff_summary_formatting_and_theme_tokens() {
    assert_eq!(format_diff_summary(0, 0, 0), None);
    assert_eq!(format_diff_summary(3, 0, 0), Some("+3".to_string()));
    assert_eq!(format_diff_summary(0, 2, 1), Some("~2 -1".to_string()));
    assert_eq!(format_diff_summary(4, 2, 1), Some("+4 ~2 -1".to_string()));

    let doc = Document::from_text("fn main() {}\n");
    let lsp = LspStatus::Off;

    let with_diff =
        format_status_bar_with_git_diff(&doc, Some("main"), Some((2, 1, 3)), &lsp, None);
    assert!(with_diff.contains("LUMEN | main +2 ~1 -3 | untitled"));

    let zero_diff =
        format_status_bar_with_git_diff(&doc, Some("main"), Some((0, 0, 0)), &lsp, None);
    assert!(zero_diff.contains("LUMEN | main | untitled"));
    assert!(!zero_diff.contains("+0"));

    let no_branch =
        format_status_bar_with_git_diff(&doc, None, Some((5, 0, 0)), &lsp, None);
    assert!(!no_branch.contains("+5"));

    assert_eq!(DIFF_ADDED.to_srgb_bytes(), [0x4A, 0xDE, 0x80]);
    assert_eq!(DIFF_MODIFIED.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]);
    assert_eq!(DIFF_DELETED.to_srgb_bytes(), [0xEF, 0x44, 0x44]);
    assert_eq!(TERMINAL_BG.to_srgb_bytes(), [0x0E, 0x10, 0x15]);
    assert_eq!(TERMINAL_DEFAULT_FG.to_srgb_bytes(), [0xE2, 0xE8, 0xF0]);
}

#[test]
fn control_flow_wait_invariant_and_readme_milestone8_docs() {
    let root = workspace_root();
    let main_rs = fs::read_to_string(root.join("crates/lumen-ui/src/main.rs")).unwrap();
    assert!(main_rs.contains("ControlFlow::Wait"));
    for entry in fs::read_dir(root.join("crates/lumen-ui/src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let src = fs::read_to_string(&path).unwrap();
            assert!(
                !src.contains("ControlFlow::WaitUntil"),
                "WaitUntil polling forbidden in {}",
                path.display()
            );
        }
    }

    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    for needle in [
        "Ctrl+`",
        "Ctrl+Shift+C",
        "Ctrl+Shift+V",
        "[terminal]",
        "[git]",
        "diff_markers = true",
        "git",
    ] {
        assert!(
            readme.contains(needle),
            "README.md missing Milestone 8 documentation for `{needle}`"
        );
    }
}
